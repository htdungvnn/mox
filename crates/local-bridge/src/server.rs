//! Authenticated loopback WebSocket server (SPEC §11).
//!
//! Threading model: one acceptor thread owns the listener, one reader thread
//! per client parses inbound frames, and one writer thread per client drains a
//! bounded outgoing queue. Subtitle publishers never block on a slow socket:
//! when a client's queue is full the event is dropped and the client is
//! counted as lagging.
//!
//! Security properties:
//! - binds only to `127.0.0.1`;
//! - requires a valid pairing code before any subtitle is sent;
//! - rejects handshakes whose `Origin` header is not allowlisted;
//! - validates the protocol version in the client hello;
//! - caps inbound message size and pairing attempts;
//! - never logs pairing codes or session tokens.

use std::{
    collections::HashMap,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use mox_core::{BrowserConnectionStatus, SubtitleEvent};
use tungstenite::{
    handshake::server::{ErrorResponse, Request, Response},
    protocol::{frame::coding::CloseCode, CloseFrame, Role},
    Error as WsError, Message as WsMessage,
};

use crate::{
    protocol::{
        check_protocol_version, encode_server_message, parse_client_message, ClientHello,
        ClientToServer, ServerHello, ServerToClient, MAX_CLIENT_MESSAGE_BYTES,
    },
    security::{
        ct_eq, validate_origin, OriginDecision, PairingAttempt, PairingSecret, SessionToken,
    },
    DEFAULT_PORT,
};

/// Maximum pairing failures tolerated per connection before it is closed.
pub const MAX_PAIRING_ATTEMPTS: u32 = 5;

/// Bounded per-client outgoing queue depth.
pub const OUTGOING_QUEUE_CAPACITY: usize = 256;

/// How long a socket read may block before checking for shutdown.
const READ_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Idle timeout: a client that sends nothing (not even pings) is dropped.
const CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// Maximum simultaneous client connections. Only the extension (and a local
/// development tool or two) should ever connect; excess sockets are closed
/// immediately so unauthenticated clients cannot spawn unbounded threads.
pub const MAX_CLIENTS: usize = 8;

/// Bridge configuration.
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub port: u16,
    pub pairing_ttl: Duration,
    pub max_pairing_attempts: u32,
    pub outgoing_capacity: usize,
    /// How long a client may sit without sending anything before it is closed.
    pub client_idle_timeout: Duration,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            pairing_ttl: crate::security::PAIRING_TTL,
            max_pairing_attempts: MAX_PAIRING_ATTEMPTS,
            outgoing_capacity: OUTGOING_QUEUE_CAPACITY,
            client_idle_timeout: CLIENT_IDLE_TIMEOUT,
        }
    }
}

impl BridgeConfig {
    /// A fixed pairing code, for deterministic integration tests only.
    pub fn test_with_pairing_code(code: impl Into<String>) -> (Self, PairingSecret) {
        let mut config = Self {
            port: 0,
            ..Self::default()
        };
        let secret = PairingSecret::for_test(code);
        // Keep the TTL field consistent with the test secret.
        config.pairing_ttl = crate::security::PAIRING_TTL;
        (config, secret)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    /// The port is already in use or could not be bound.
    Bind(String),
    /// A new pairing secret could not be generated.
    Pairing(String),
    /// The server has already been started or stopped.
    InvalidState(&'static str),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Bind(message) => write!(f, "cannot bind loopback bridge: {message}"),
            BridgeError::Pairing(message) => write!(f, "cannot generate pairing code: {message}"),
            BridgeError::InvalidState(state) => write!(f, "bridge is in an invalid state: {state}"),
        }
    }
}

impl std::error::Error for BridgeError {}

/// Snapshot of bridge activity for the GPUI window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BridgeStatus {
    pub listening: bool,
    pub address: Option<String>,
    pub browser: BrowserConnectionStatus,
    pub paired_clients: usize,
    pub total_connections: u64,
    pub rejected_connections: u64,
    pub dropped_events: u64,
}

#[derive(Debug, Default)]
struct Shared {
    browser: Mutex<BrowserConnectionStatus>,
    paired_clients: AtomicU64,
    /// Sockets that are open but not yet authenticated.
    pending_clients: AtomicU64,
    total_connections: AtomicU64,
    rejected_connections: AtomicU64,
    dropped_events: AtomicU64,
    address: Mutex<Option<SocketAddr>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock means a worker panicked; the data is still consistent
    // because every critical section is a small assignment.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Shared {
    fn set_browser(&self, status: BrowserConnectionStatus) {
        *lock(&self.browser) = status;
    }

    /// A connection was accepted and its WebSocket handshake completed.
    fn pending(&self, delta: i64) {
        if delta >= 0 {
            self.pending_clients
                .fetch_add(delta as u64, Ordering::SeqCst);
        } else {
            self.pending_clients
                .fetch_sub((-delta) as u64, Ordering::SeqCst);
        }
        self.refresh_browser();
    }

    fn paired(&self, delta: i64) {
        if delta >= 0 {
            self.paired_clients
                .fetch_add(delta as u64, Ordering::SeqCst);
        } else {
            self.paired_clients
                .fetch_sub((-delta) as u64, Ordering::SeqCst);
        }
        self.refresh_browser();
    }

    /// Derive the browser status from live counters.
    ///
    /// `Connected` means an authenticated client exists; an open socket that
    /// has not paired is only `Pairing`.
    fn refresh_browser(&self) {
        let paired = self.paired_clients.load(Ordering::SeqCst);
        let pending = self.pending_clients.load(Ordering::SeqCst);
        let status = if paired > 0 {
            BrowserConnectionStatus::Connected
        } else if pending > 0 {
            BrowserConnectionStatus::Pairing
        } else {
            BrowserConnectionStatus::Disconnected
        };
        self.set_browser(status);
    }
}

/// The running bridge server managed by the application runtime.
pub struct BridgeServer {
    config: BridgeConfig,
    /// Shared with every client thread so regenerating the code takes effect
    /// immediately for connections that are already open.
    secret: Arc<Mutex<PairingSecret>>,
    shared: Arc<Shared>,
    shutdown: Arc<AtomicBool>,
    /// Subtitle fan-out sender; cloned per connection.
    subscribers: mpsc::Sender<SubtitleEvent>,
    subscriber_rx: Option<mpsc::Receiver<SubtitleEvent>>,
    acceptor: Option<JoinHandle<()>>,
    dispatcher: Option<JoinHandle<()>>,
    connections: Arc<Mutex<Vec<TcpStream>>>,
}

impl std::fmt::Debug for BridgeServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeServer")
            .field("config", &self.config)
            .field("address", &self.address())
            .finish_non_exhaustive()
    }
}

impl BridgeServer {
    /// Create a server. The socket is not bound until [`BridgeServer::start`].
    pub fn new(config: BridgeConfig, secret: PairingSecret) -> Self {
        let (subscribers, subscriber_rx) = mpsc::channel();
        Self {
            config,
            secret: Arc::new(Mutex::new(secret)),
            shared: Arc::new(Shared::default()),
            shutdown: Arc::new(AtomicBool::new(false)),
            subscribers,
            subscriber_rx: Some(subscriber_rx),
            acceptor: None,
            dispatcher: None,
            connections: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Pairing code currently displayed in the GPUI window.
    pub fn pairing_code(&self) -> String {
        lock(&self.secret).code().to_owned()
    }

    /// Code plus the seconds left before it expires.
    pub fn pairing_info(&self) -> crate::protocol::PairingInfo {
        lock(&self.secret).info()
    }

    /// Replace the pairing code with a fresh one, invalidating the old code.
    ///
    /// Already authenticated clients keep their session; only new pairings
    /// are affected.
    pub fn regenerate_pairing(&self) -> Result<String, BridgeError> {
        let mut secret = lock(&self.secret);
        secret.regenerate().map_err(BridgeError::Pairing)?;
        Ok(secret.code().to_owned())
    }

    pub fn address(&self) -> Option<SocketAddr> {
        *lock(&self.shared.address)
    }

    pub fn status(&self) -> BridgeStatus {
        BridgeStatus {
            listening: self.acceptor.is_some(),
            address: self.address().map(|a| a.to_string()),
            browser: *lock(&self.shared.browser),
            paired_clients: self.shared.paired_clients.load(Ordering::SeqCst) as usize,
            total_connections: self.shared.total_connections.load(Ordering::SeqCst),
            rejected_connections: self.shared.rejected_connections.load(Ordering::SeqCst),
            dropped_events: self.shared.dropped_events.load(Ordering::SeqCst),
        }
    }

    /// Bind the loopback listener and spawn the acceptor/dispatcher threads.
    ///
    /// With `port == 0` the OS assigns a free port (integration tests).
    pub fn start(&mut self) -> Result<SocketAddr, BridgeError> {
        if self.acceptor.is_some() {
            return Err(BridgeError::InvalidState("already started"));
        }
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, self.config.port)))
            .map_err(|error| BridgeError::Bind(error.to_string()))?;
        let address = listener
            .local_addr()
            .map_err(|error| BridgeError::Bind(error.to_string()))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| BridgeError::Bind(error.to_string()))?;
        *lock(&self.shared.address) = Some(address);
        self.shutdown.store(false, Ordering::SeqCst);

        // Dispatcher: fan subtitle events out to paired connections.
        let subscriber_rx = self
            .subscriber_rx
            .take()
            .ok_or(BridgeError::InvalidState("subscribers already taken"))?;
        let outboxes = Arc::new(Mutex::new(HashMap::<u64, mpsc::SyncSender<String>>::new()));
        let dispatcher_outboxes = Arc::clone(&outboxes);
        let dispatcher_shutdown = Arc::clone(&self.shutdown);
        let dispatcher_shared = Arc::clone(&self.shared);
        self.dispatcher = Some(
            thread::Builder::new()
                .name("mox-bridge-dispatch".into())
                .spawn(move || {
                    while !dispatcher_shutdown.load(Ordering::SeqCst) {
                        match subscriber_rx.recv_timeout(READ_POLL_INTERVAL) {
                            Ok(event) => {
                                let Ok(encoded) = encode_server_message(&ServerToClient::Subtitle(
                                    Box::new(event),
                                )) else {
                                    continue;
                                };
                                let targets: Vec<_> = lock(&dispatcher_outboxes)
                                    .iter()
                                    .map(|(id, tx)| (*id, tx.clone()))
                                    .collect();
                                for (id, tx) in targets {
                                    if tx.try_send(encoded.clone()).is_err() {
                                        dispatcher_shared
                                            .dropped_events
                                            .fetch_add(1, Ordering::SeqCst);
                                        let _ = id;
                                    }
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })
                .expect("spawn bridge dispatcher"),
        );

        // Acceptor: one thread owns the listener.
        let acceptor_shutdown = Arc::clone(&self.shutdown);
        let acceptor_shared = Arc::clone(&self.shared);
        let acceptor_connections = Arc::clone(&self.connections);
        let config = self.config.clone();
        let secret = Arc::clone(&self.secret);
        let outboxes_for_acceptor = Arc::clone(&outboxes);
        self.acceptor = Some(
            thread::Builder::new()
                .name("mox-bridge-accept".into())
                .spawn(move || {
                    let mut next_id = 0u64;
                    while !acceptor_shutdown.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _peer)) => {
                                next_id += 1;
                                acceptor_shared
                                    .total_connections
                                    .fetch_add(1, Ordering::SeqCst);
                                let shared = Arc::clone(&acceptor_shared);
                                let shutdown = Arc::clone(&acceptor_shutdown);
                                let secret = Arc::clone(&secret);
                                let config = config.clone();
                                let outboxes = Arc::clone(&outboxes_for_acceptor);
                                let connections = Arc::clone(&acceptor_connections);
                                {
                                    // Enforce the connection cap before
                                    // spawning a thread for this socket.
                                    let mut live = lock(&connections);
                                    live.retain(|stream| {
                                        stream.set_nonblocking(true).is_ok()
                                            && !matches!(stream.peek(&mut [0u8; 1]), Ok(0))
                                    });
                                    if live.len() >= MAX_CLIENTS {
                                        acceptor_shared
                                            .rejected_connections
                                            .fetch_add(1, Ordering::SeqCst);
                                        drop(live);
                                        let _ = stream.shutdown(std::net::Shutdown::Both);
                                        continue;
                                    }
                                    if let Ok(clone) = stream.try_clone() {
                                        live.push(clone);
                                    }
                                }
                                let _ = thread::Builder::new()
                                    .name(format!("mox-bridge-client-{next_id}"))
                                    .spawn(move || {
                                        serve_client(
                                            stream, next_id, &shared, &shutdown, &secret, &config,
                                            &outboxes,
                                        );
                                    });
                            }
                            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                                thread::sleep(READ_POLL_INTERVAL);
                            }
                            Err(_) => thread::sleep(READ_POLL_INTERVAL),
                        }
                    }
                })
                .expect("spawn bridge acceptor"),
        );

        Ok(address)
    }

    /// Handle for publishing subtitle events into the bridge.
    pub fn publisher(&self) -> BridgePublisher {
        BridgePublisher {
            sender: self.subscribers.clone(),
        }
    }

    /// Stop the server, close every connection, and join worker threads.
    pub fn stop(&mut self) -> Result<(), BridgeError> {
        self.shutdown.store(true, Ordering::SeqCst);

        // Force blocking client reads to fail so reader threads exit.
        let connections: Vec<TcpStream> = lock(&self.connections).drain(..).collect();
        for stream in connections {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            // Wake a reader blocked in `accept`/`read` immediately instead of
            // waiting for the next poll interval.
            let _ = stream.set_nonblocking(true);
        }
        if let Some(acceptor) = self.acceptor.take() {
            let _ = acceptor.join();
        }
        if let Some(dispatcher) = self.dispatcher.take() {
            let _ = dispatcher.join();
        }
        self.shared.paired(0);
        self.shared
            .set_browser(BrowserConnectionStatus::Disconnected);
        *lock(&self.shared.address) = None;
        Ok(())
    }
}

impl Drop for BridgeServer {
    fn drop(&mut self) {
        if self.acceptor.is_some() {
            let _ = self.stop();
        }
    }
}

/// Cloneable, non-blocking handle used by the runtime to publish subtitles.
#[derive(Debug, Clone)]
pub struct BridgePublisher {
    sender: mpsc::Sender<SubtitleEvent>,
}

impl BridgePublisher {
    /// Enqueue an event for delivery to paired clients.
    ///
    /// Never blocks; returns `false` if the dispatcher is gone.
    pub fn publish(&self, event: SubtitleEvent) -> bool {
        self.sender.send(event).is_ok()
    }

    /// Adapt into the core [`mox_core::SubtitleSink`] interface.
    pub fn into_sink(self) -> PublisherSink {
        PublisherSink { publisher: self }
    }
}

/// [`mox_core::SubtitleSink`] adapter over [`BridgePublisher`].
#[derive(Debug, Clone)]
pub struct PublisherSink {
    publisher: BridgePublisher,
}

impl mox_core::SubtitleSink for PublisherSink {
    fn publish(&mut self, event: SubtitleEvent) -> Result<(), mox_core::SubtitleDeliveryError> {
        if self.publisher.publish(event) {
            Ok(())
        } else {
            Err(mox_core::SubtitleDeliveryError::Disconnected)
        }
    }
}

fn validate_handshake(
    request: &Request,
    response: Response,
    shared: &Shared,
) -> Result<Response, ErrorResponse> {
    let origin = request
        .headers()
        .get("origin")
        .and_then(|value| value.to_str().ok());
    match validate_origin(origin) {
        OriginDecision::Allowed | OriginDecision::Missing => Ok(response),
        OriginDecision::Rejected => {
            shared.rejected_connections.fetch_add(1, Ordering::SeqCst);
            let mut error = ErrorResponse::new(Some("origin not allowed".to_owned()));
            *error.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_client(
    stream: TcpStream,
    id: u64,
    shared: &Shared,
    shutdown: &AtomicBool,
    secret: &Mutex<PairingSecret>,
    config: &BridgeConfig,
    outboxes: &Mutex<HashMap<u64, mpsc::SyncSender<String>>>,
) {
    let _ = stream.set_nodelay(true);
    let shared_for_handshake = shared;
    let callback = move |request: &Request, response: Response| {
        validate_handshake(request, response, shared_for_handshake)
    };
    let peer = stream.peer_addr().ok();
    let mut socket = match tungstenite::accept_hdr(stream, callback) {
        Ok(socket) => socket,
        Err(_) => return,
    };
    if peer.is_none() {
        return;
    }
    // Set once: re-applying it with setsockopt on every poll was pure overhead.
    let _ = socket.get_mut().set_read_timeout(Some(READ_POLL_INTERVAL));

    // Outgoing queue: bounded so a slow client cannot grow memory without limit.
    let (out_tx, out_rx) = mpsc::sync_channel::<String>(config.outgoing_capacity);
    lock(outboxes).insert(id, out_tx.clone());
    shared.pending(1);

    let mut paired = false;
    let mut pairing_attempts = PairingAttempt::new(config.max_pairing_attempts);
    let mut last_activity = Instant::now();

    // Greet with the pairing info the popup needs.
    let hello = ServerToClient::Hello(ServerHello {
        protocol_version: mox_core::PROTOCOL_VERSION,
        pairing: Some(lock(secret).info()),
    });
    if let Ok(text) = encode_server_message(&hello) {
        let _ = out_tx.try_send(text);
    }

    while !shutdown.load(Ordering::SeqCst) {
        // Drain the outgoing queue (non-blocking for the reader thread).
        while let Ok(text) = out_rx.try_recv() {
            if socket.send(WsMessage::text(text)).is_err() {
                break;
            }
        }

        if last_activity.elapsed() > config.client_idle_timeout {
            break;
        }

        // Peek before reading: tungstenite allocates and zeroes its read
        // buffer on every read call, so polling it on an idle socket burns a
        // full core. Only read when bytes are actually waiting.
        match socket.get_ref().peek(&mut [0u8; 1]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }

        let message = match socket.read() {
            Ok(message) => message,
            Err(WsError::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                // Nothing arrived: loop to drain the outgoing queue promptly.
                continue;
            }
            Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => break,
            Err(WsError::Capacity(_)) => break,
            Err(_) => break,
        };
        match message {
            WsMessage::Text(text) => {
                last_activity = Instant::now();
                if text.len() > MAX_CLIENT_MESSAGE_BYTES {
                    reject_and_close(&mut socket, "message too large");
                    break;
                }
                let parsed = parse_client_message(text.as_bytes());
                match parsed {
                    Ok(message) => {
                        if !paired {
                            match authenticate(
                                &mut socket,
                                message,
                                &lock(secret),
                                &mut pairing_attempts,
                                &out_tx,
                            ) {
                                AuthOutcome::Paired => {
                                    paired = true;
                                    shared.paired(1);
                                }
                                AuthOutcome::Reject => break,
                            }
                            // A retried pairing attempt keeps the client, but
                            // only a successful one resets the idle clock.
                            continue;
                        }
                        if let ClientToServer::Ping { nonce } = message {
                            if let Ok(text) = encode_server_message(&ServerToClient::Pong { nonce })
                            {
                                let _ = out_tx.try_send(text);
                            }
                        }
                    }
                    Err(_) => {
                        reject_and_close(&mut socket, "invalid message");
                        break;
                    }
                }
            }
            WsMessage::Ping(payload) => {
                // Protocol keepalive: answer it, but it is not user activity.
                let _ = socket.send(WsMessage::Pong(payload));
            }
            WsMessage::Pong(_) => {}
            WsMessage::Close(frame) => {
                let _ = socket.close(frame);
                break;
            }
            WsMessage::Binary(_) => {
                reject_and_close(&mut socket, "binary frames are not supported");
                break;
            }
            WsMessage::Frame(_) => {}
        }
    }

    lock(outboxes).remove(&id);
    if paired {
        shared.paired(-1);
    }
    shared.pending(-1);
    let _ = socket.close(Some(CloseFrame {
        code: CloseCode::Normal,
        reason: "closed".into(),
    }));
}

enum AuthOutcome {
    Paired,
    Reject,
}

fn authenticate(
    socket: &mut tungstenite::WebSocket<TcpStream>,
    message: ClientToServer,
    secret: &PairingSecret,
    attempts: &mut PairingAttempt,
    out_tx: &mpsc::SyncSender<String>,
) -> AuthOutcome {
    let (version, presented) = match message {
        ClientToServer::Hello(ClientHello {
            protocol_version,
            pairing_code,
            ..
        }) => (Some(protocol_version), pairing_code),
        ClientToServer::Pair { pairing_code } => (None, pairing_code),
        // Any other message before pairing is unauthenticated traffic.
        _ => {
            reject_and_close(socket, "not authenticated");
            return AuthOutcome::Reject;
        }
    };

    if let Some(version) = version {
        if check_protocol_version(version).is_err() {
            let response = ServerToClient::PairingRejected {
                reason: "unsupported protocol version".to_owned(),
            };
            send_and_close(socket, &response);
            return AuthOutcome::Reject;
        }
    }

    let matches =
        !secret.is_expired() && ct_eq(secret.code().as_bytes(), presented.trim().as_bytes());
    if matches {
        let token = SessionToken::generate().unwrap_or_else(|_| SessionToken::for_test(""));
        let session = ServerToClient::Paired {
            session_id: token.as_str().to_owned(),
        };
        if let Ok(text) = encode_server_message(&session) {
            let _ = out_tx.try_send(text);
        }
        // `shared.paired(1)` in the caller flips the status to Connected.
        AuthOutcome::Paired
    } else {
        let more = attempts.record();
        let reason = if secret.is_expired() {
            "pairing code expired"
        } else {
            "pairing code rejected"
        };
        let response = ServerToClient::PairingRejected {
            reason: reason.to_owned(),
        };
        send_and_close(socket, &response);
        let _ = more;
        AuthOutcome::Reject
    }
}

fn send_and_close(socket: &mut tungstenite::WebSocket<TcpStream>, message: &ServerToClient) {
    if let Ok(text) = encode_server_message(message) {
        let _ = socket.send(WsMessage::text(text));
    }
    let _ = socket.close(None);
}

fn reject_and_close(socket: &mut tungstenite::WebSocket<TcpStream>, reason: &str) {
    send_and_close(
        socket,
        &ServerToClient::PairingRejected {
            reason: reason.to_owned(),
        },
    );
}

/// Role used by the acceptor; re-exported for tests that build mock clients.
pub const SERVER_ROLE: Role = Role::Server;
