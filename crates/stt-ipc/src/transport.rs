//! Local-only IPC transport.
//!
//! macOS and Linux use a Unix domain socket at the path the supervisor
//! passes. Windows uses a TCP listener bound to `127.0.0.1` and writes that
//! port into the same path, so the helper and the supervisor keep the
//! existing path-based API. The handshake token still authenticates the peer.
//!
//! Security properties enforced here:
//!
//! - The socket lives in a private per-user directory (`0700`) under the
//!   user's data directory, and the socket itself is `0600`.
//! - The directory is keyed by the main process id, so two Mox instances can
//!   never collide, and it is removed on exit.
//! - Peers are authenticated with a random token passed to the helper as an
//!   inherited argument (never written to disk), checked during the
//!   handshake before any audio is accepted.
//! - Every frame is length-prefixed and bounded (see [`mox_stt_ipc`]).

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::{decode_payload, encode_frame, frame_length, Envelope, FrameError};

/// Best-effort restriction of a directory/file to the current user.
pub fn restrict_permissions(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        // Windows relies on the per-user profile directory's ACLs.
        let _ = (path, mode);
        Ok(())
    }
}

/// Create (or recreate) the private directory that hosts the socket.
pub fn prepare_socket_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    restrict_permissions(dir, 0o700)
}

/// Socket path for a helper session owned by `pid` under `base_dir`.
pub fn socket_path(base_dir: &Path, pid: u32) -> PathBuf {
    base_dir.join(format!("stt-{pid}.sock"))
}

/// Largest socket path a Unix domain socket accepts (the platform's
/// `sun_path` minus the terminating NUL).
pub const MAX_SOCKET_PATH: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// Reject a socket path the OS cannot bind, with an actionable message.
pub fn validate_socket_path(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let len = path.as_os_str().as_bytes().len();
        if len > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "socket path is {len} bytes ({}) but the OS limit is {MAX_SOCKET_PATH}; \
                     set MOX_DATA_DIR to a shorter directory",
                    path.display()
                ),
            ));
        }
    }
    let _ = path;
    Ok(())
}

/// Reserved pipe name for a future named-pipe backend. The Windows transport
/// in this module is loopback TCP addressed by [`socket_path`].
pub fn pipe_name(pid: u32, token: &str) -> String {
    format!(r"\\.\pipe\mox-stt-{pid}-{}", token_suffix(token))
}

fn token_suffix(token: &str) -> &str {
    let keep = token.len().saturating_sub(8);
    &token[keep..]
}

/// Errors from framing or IO on the IPC channel.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("IPC IO failed: {0}")]
    Io(#[from] io::Error),
    #[error("IPC framing failed: {0}")]
    Frame(#[from] FrameError),
    #[error("the IPC peer closed the connection")]
    Closed,
    #[error("the IPC message was truncated: expected {expected} bytes, received {received}")]
    Truncated { expected: usize, received: usize },
    #[error("the IPC message took too long to arrive")]
    Timeout,
}

/// Read one length-prefixed envelope.
///
/// The 4-byte big-endian length is validated against [`MAX_FRAME_BYTES`]
/// *before* the payload buffer is allocated, so a corrupt or hostile prefix
/// can never trigger a huge allocation. A clean EOF before the first byte is
/// reported as [`TransportError::Closed`]; EOF in the middle of a prefix or
/// payload is a [`TransportError::Truncated`].
pub fn read_envelope<R: Read + ?Sized>(reader: &mut R) -> Result<Envelope, TransportError> {
    let mut prefix = [0u8; 4];
    read_prefix(reader, &mut prefix)?;
    let len = frame_length(prefix)?;
    let mut payload = vec![0u8; len];
    read_payload(reader, &mut payload, len)?;
    Ok(decode_payload(&payload)?)
}

/// Write one length-prefixed envelope and flush it.
///
/// A single call is atomic with respect to other writers only when the
/// underlying stream is shared through one [`FrameWriter`]; see its docs.
pub fn write_envelope<W: Write + ?Sized>(
    writer: &mut W,
    envelope: &Envelope,
) -> Result<(), TransportError> {
    let frame = encode_frame(envelope)?;
    // `write_all` loops over partial writes, so a short kernel write is
    // completed rather than truncating the frame.
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

/// Serialized writer for one socket shared by several threads.
///
/// The socket is cloned once per participant, but every clone refers to the
/// *same* kernel stream. `write_all` on a large frame can be split across
/// several kernel writes, so two threads writing concurrently interleave
/// their bytes and corrupt the length-prefixed framing (the reader then sees
/// one declared length followed by a mix of two JSON payloads and fails with
/// a JSON syntax error). Holding this lock for the whole frame guarantees
/// each frame is contiguous on the wire.
pub struct FrameWriter<W: Write> {
    inner: std::sync::Arc<Mutex<W>>,
}

impl<W: Write> Clone for FrameWriter<W> {
    fn clone(&self) -> Self {
        Self {
            inner: std::sync::Arc::clone(&self.inner),
        }
    }
}

impl<W: Write> FrameWriter<W> {
    pub fn new(writer: W) -> Self {
        Self {
            inner: std::sync::Arc::new(Mutex::new(writer)),
        }
    }

    /// Write one complete frame while holding the lock.
    pub fn write_envelope(&self, envelope: &Envelope) -> Result<(), TransportError> {
        let frame = encode_frame(envelope)?;
        // A poisoned lock means another writer panicked mid-frame; the
        // stream may hold a partial frame, so refuse rather than interleave.
        let mut writer = self
            .inner
            .lock()
            .map_err(|_| TransportError::Io(io::Error::other("IPC writer lock poisoned")))?;
        writer.write_all(&frame)?;
        writer.flush()?;
        Ok(())
    }
}

/// Read exactly the length prefix, distinguishing clean EOF from truncation.
fn read_prefix<R: Read + ?Sized>(
    reader: &mut R,
    prefix: &mut [u8; 4],
) -> Result<(), TransportError> {
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Err(TransportError::Closed),
            Ok(0) => {
                return Err(TransportError::Truncated {
                    expected: 4,
                    received: filled,
                })
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(TransportError::Io(error)),
        }
    }
    Ok(())
}

/// Read exactly `payload.len()` bytes, reporting a truncated frame on EOF.
fn read_payload<R: Read + ?Sized>(
    reader: &mut R,
    payload: &mut [u8],
    declared: usize,
) -> Result<(), TransportError> {
    match reader.read_exact(payload) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            Err(TransportError::Truncated {
                expected: declared,
                received: 0,
            })
        }
        Err(error) => Err(TransportError::Io(error)),
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        io,
        os::unix::net::{UnixListener, UnixStream},
        path::Path,
        time::Duration,
    };

    use super::{read_envelope, restrict_permissions, write_envelope, TransportError};
    use crate::Envelope;

    /// Owner-only socket.
    pub fn bind(path: &Path) -> io::Result<UnixListener> {
        // A stale socket from a crashed previous run must not block binding.
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        restrict_permissions(path, 0o600)?;
        listener.set_nonblocking(false)?;
        Ok(listener)
    }

    /// Connect with a bounded retry loop (the helper may not be listening yet).
    pub fn connect(path: &Path, timeout: Duration) -> Result<UnixStream, TransportError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => return Ok(stream),
                Err(error) if std::time::Instant::now() < deadline => {
                    let _ = error;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(TransportError::Io(error)),
            }
        }
    }

    /// Wait for one client within `timeout`.
    pub fn accept(
        listener: &UnixListener,
        timeout: Duration,
    ) -> Result<UnixStream, TransportError> {
        listener.set_nonblocking(true)?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(TransportError::Timeout);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(TransportError::Io(error)),
            }
        }
    }

    /// Blocking handshake exchange used by tests and simple peers.
    pub fn exchange(
        stream: &mut UnixStream,
        request: &Envelope,
    ) -> Result<Envelope, TransportError> {
        write_envelope(stream, request)?;
        read_envelope(stream)
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        io,
        net::{Ipv4Addr, TcpListener, TcpStream},
        path::Path,
        time::Duration,
    };

    use super::{read_envelope, restrict_permissions, write_envelope, TransportError};
    use crate::Envelope;

    /// Listen on loopback and publish the chosen port at `path`.
    pub fn bind(path: &Path) -> io::Result<TcpListener> {
        // A stale port file from a crashed previous run must not block binding.
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        write_port_file(path, port)?;
        listener.set_nonblocking(false)?;
        Ok(listener)
    }

    /// Connect with a bounded retry loop (the helper may not be listening yet).
    pub fn connect(path: &Path, timeout: Duration) -> Result<TcpStream, TransportError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match read_port(path).and_then(|port| TcpStream::connect((Ipv4Addr::LOCALHOST, port))) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    return Ok(stream);
                }
                Err(error) if std::time::Instant::now() < deadline => {
                    let _ = error;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(TransportError::Io(error)),
            }
        }
    }

    /// Wait for one loopback client within `timeout`.
    pub fn accept(listener: &TcpListener, timeout: Duration) -> Result<TcpStream, TransportError> {
        listener.set_nonblocking(true)?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match listener.accept() {
                Ok((stream, address)) => {
                    if !address.ip().is_loopback() {
                        drop(stream);
                        continue;
                    }
                    stream.set_nonblocking(false)?;
                    stream.set_nodelay(true)?;
                    return Ok(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(TransportError::Timeout);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(TransportError::Io(error)),
            }
        }
    }

    /// Blocking handshake exchange used by tests and simple peers.
    pub fn exchange(
        stream: &mut TcpStream,
        request: &Envelope,
    ) -> Result<Envelope, TransportError> {
        write_envelope(stream, request)?;
        read_envelope(stream)
    }

    fn write_port_file(path: &Path, port: u16) -> io::Result<()> {
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".tmp");
        let temporary = Path::new(&temporary);
        std::fs::write(temporary, port.to_string())?;
        restrict_permissions(temporary, 0o600)?;
        if let Err(error) = std::fs::rename(temporary, path) {
            let _ = std::fs::remove_file(temporary);
            return Err(error);
        }
        restrict_permissions(path, 0o600)
    }

    fn read_port(path: &Path) -> io::Result<u16> {
        let text = std::fs::read_to_string(path)?;
        let port = text.trim().parse::<u16>().map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("IPC port file {}: {error}", path.display()),
            )
        })?;
        if port == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("IPC port file {} has port 0", path.display()),
            ));
        }
        Ok(port)
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("mox-stt-ipc transport supports Unix domain sockets and Windows loopback TCP");

#[cfg(unix)]
pub use unix::{accept, bind, connect, exchange};
#[cfg(windows)]
pub use windows::{accept, bind, connect, exchange};

/// One IPC connection.
#[cfg(unix)]
pub type Connection = std::os::unix::net::UnixStream;
#[cfg(windows)]
pub type Connection = std::net::TcpStream;

/// Bound listener for [`Connection`]s.
#[cfg(unix)]
pub type Listener = std::os::unix::net::UnixListener;
#[cfg(windows)]
pub type Listener = std::net::TcpListener;

/// Apply a read timeout to a connection (bounds every blocking read).
#[cfg(any(unix, windows))]
pub fn set_read_timeout(
    connection: &Connection,
    timeout: Option<std::time::Duration>,
) -> io::Result<()> {
    connection.set_read_timeout(timeout)
}

/// Apply a write timeout to a connection (bounds every blocking write).
#[cfg(any(unix, windows))]
pub fn set_write_timeout(
    connection: &Connection,
    timeout: Option<std::time::Duration>,
) -> io::Result<()> {
    connection.set_write_timeout(timeout)
}

/// Deterministic hex encoding of a random token (no extra dependency).
pub fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    let mut token = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

/// Constant-time token comparison so a peer cannot probe byte by byte.
pub fn tokens_match(expected: &str, presented: &str) -> bool {
    let (a, b) = (expected.as_bytes(), presented.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientMessage, Hello, HelperMessage, PROTOCOL_VERSION};

    #[test]
    fn token_hex_is_64_chars_and_random() {
        let a = random_token().expect("token");
        let b = random_token().expect("token");
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn token_comparison_is_exact() {
        assert!(tokens_match("abc", "abc"));
        assert!(!tokens_match("abc", "abd"));
        assert!(!tokens_match("abc", "ab"));
        assert!(!tokens_match("", "a"));
    }

    #[cfg(unix)]
    #[test]
    fn socket_is_private_and_roundtrips_messages() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "mox-ipc-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        prepare_socket_dir(&dir).expect("dir");
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let path = socket_path(&dir, std::process::id());
        let listener = bind(&path).expect("bind");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let path_clone = path.clone();
        let server = std::thread::spawn(move || {
            let mut stream = accept(&listener, std::time::Duration::from_secs(5)).expect("accept");
            let request = read_envelope(&mut stream).expect("read");
            assert_eq!(
                request,
                Envelope::client(ClientMessage::Hello(Hello {
                    protocol_version: PROTOCOL_VERSION,
                    auth_token: "t".into(),
                    language: None,
                    heartbeat_ms: 2000,
                }))
            );
            write_envelope(
                &mut stream,
                &Envelope::helper(HelperMessage::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    heartbeat_ms: 2000,
                }),
            )
            .expect("write");
        });
        let mut client = connect(&path_clone, std::time::Duration::from_secs(5)).expect("connect");
        let request = Envelope::client(ClientMessage::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            auth_token: "t".into(),
            language: None,
            heartbeat_ms: 2000,
        }));
        let reply = exchange(&mut client, &request).expect("exchange");
        assert_eq!(
            reply,
            Envelope::helper(HelperMessage::HelloAck {
                protocol_version: PROTOCOL_VERSION,
                heartbeat_ms: 2000
            })
        );
        server.join().expect("server");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    fn loopback_roundtrips_messages() {
        let dir = std::env::temp_dir().join(format!(
            "mox-ipc-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        prepare_socket_dir(&dir).expect("dir");
        let path = socket_path(&dir, std::process::id());
        let listener = bind(&path).expect("bind");
        let published = std::fs::read_to_string(&path).expect("port file");
        assert!(published.trim().parse::<u16>().unwrap() > 0);
        let path_clone = path.clone();
        let server = std::thread::spawn(move || {
            let mut stream = accept(&listener, std::time::Duration::from_secs(5)).expect("accept");
            let request = read_envelope(&mut stream).expect("read");
            assert_eq!(
                request,
                Envelope::client(ClientMessage::Hello(Hello {
                    protocol_version: PROTOCOL_VERSION,
                    auth_token: "t".into(),
                    language: None,
                    heartbeat_ms: 2000,
                }))
            );
            write_envelope(
                &mut stream,
                &Envelope::helper(HelperMessage::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    heartbeat_ms: 2000,
                }),
            )
            .expect("write");
        });
        let mut client = connect(&path_clone, std::time::Duration::from_secs(5)).expect("connect");
        let request = Envelope::client(ClientMessage::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            auth_token: "t".into(),
            language: None,
            heartbeat_ms: 2000,
        }));
        let reply = exchange(&mut client, &request).expect("exchange");
        assert_eq!(
            reply,
            Envelope::helper(HelperMessage::HelloAck {
                protocol_version: PROTOCOL_VERSION,
                heartbeat_ms: 2000
            })
        );
        server.join().expect("server");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn closed_peer_reports_closed_not_io_error() {
        let (a, b) = std::os::unix::net::UnixStream::pair().expect("pair");
        drop(b);
        let mut a = a;
        assert!(matches!(read_envelope(&mut a), Err(TransportError::Closed)));
    }

    fn audio(sequence: u64, samples: usize) -> Envelope {
        Envelope::client(ClientMessage::Audio(crate::AudioFrameMsg {
            sequence,
            start_ms: sequence * 100,
            sample_rate: 16_000,
            samples: vec![0.25; samples],
        }))
    }

    fn envelope(sequence: u64) -> Envelope {
        Envelope::client(ClientMessage::Heartbeat { sequence })
    }

    /// A reader that returns at most `chunk` bytes per call, like a socket
    /// that delivers a frame in pieces.
    struct TrickleReader<'a> {
        data: &'a [u8],
        chunk: usize,
    }

    impl std::io::Read for TrickleReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let take = buf.len().min(self.chunk).min(self.data.len());
            buf[..take].copy_from_slice(&self.data[..take]);
            self.data = &self.data[take..];
            Ok(take)
        }
    }

    /// A writer that accepts at most `chunk` bytes per call, like a socket
    /// whose buffer is full.
    struct TrickleWriter {
        written: Vec<u8>,
        chunk: usize,
    }

    impl std::io::Write for TrickleWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let take = buf.len().min(self.chunk);
            self.written.extend_from_slice(&buf[..take]);
            Ok(take)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn partial_reads_reassemble_a_frame() {
        let frame = encode_frame(&audio(3, 512)).expect("frame");
        let mut reader = TrickleReader {
            data: &frame,
            chunk: 7,
        };
        assert_eq!(read_envelope(&mut reader).expect("read"), audio(3, 512));
    }

    #[test]
    fn partial_writes_complete_the_frame() {
        let mut writer = TrickleWriter {
            written: Vec::new(),
            chunk: 5,
        };
        write_envelope(&mut writer, &audio(9, 64)).expect("write");
        let expected = encode_frame(&audio(9, 64)).expect("frame");
        assert_eq!(writer.written, expected);
    }

    #[test]
    fn truncated_prefix_is_reported() {
        let frame = encode_frame(&envelope(1)).expect("frame");
        let mut reader = TrickleReader {
            data: &frame[..2],
            chunk: 8,
        };
        assert!(matches!(
            read_envelope(&mut reader),
            Err(TransportError::Truncated { expected: 4, .. })
        ));
    }

    #[test]
    fn truncated_payload_is_reported() {
        let frame = encode_frame(&audio(1, 256)).expect("frame");
        let cut = frame.len() - 10;
        let mut reader = TrickleReader {
            data: &frame[..cut],
            chunk: 11,
        };
        assert!(matches!(
            read_envelope(&mut reader),
            Err(TransportError::Truncated { .. })
        ));
    }

    #[test]
    fn malformed_json_fails_without_panicking() {
        let mut framed = Vec::new();
        framed.extend_from_slice(&9u32.to_be_bytes());
        framed.extend_from_slice(b"not json!");
        let mut reader = TrickleReader {
            data: &framed,
            chunk: 3,
        };
        assert!(matches!(
            read_envelope(&mut reader),
            Err(TransportError::Frame(FrameError::Decode(_)))
        ));
    }

    #[test]
    fn oversized_declared_length_is_rejected_before_allocating() {
        let mut framed = Vec::new();
        framed.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut reader = TrickleReader {
            data: &framed,
            chunk: 4,
        };
        assert!(matches!(
            read_envelope(&mut reader),
            Err(TransportError::Frame(FrameError::TooLarge { .. }))
        ));
    }

    #[test]
    fn multiple_sequential_frames_decode_in_order() {
        let mut stream = Vec::new();
        for sequence in 0..5 {
            stream.extend_from_slice(&encode_frame(&envelope(sequence)).expect("frame"));
        }
        let mut reader = TrickleReader {
            data: &stream,
            chunk: 13,
        };
        for sequence in 0..5 {
            assert_eq!(
                read_envelope(&mut reader).expect("read"),
                envelope(sequence)
            );
        }
    }

    #[test]
    fn large_valid_payload_roundtrips() {
        // ~800 KB of JSON stays under the 1 MB frame limit and exercises
        // multi-write framing.
        let envelope = audio(0, 200_000);
        let frame = encode_frame(&envelope).expect("frame");
        assert!(frame.len() > 512 * 1024);
        let mut reader = TrickleReader {
            data: &frame,
            chunk: 4096,
        };
        assert_eq!(read_envelope(&mut reader).expect("read"), envelope);
    }

    #[test]
    fn concurrent_writers_never_interleave_frames() {
        // The original bug: two threads writing full envelopes on cloned
        // handles to one stream produced a mixed payload that the JSON
        // decoder rejected. `FrameWriter` serializes whole frames.
        let (local, mut peer) = std::os::unix::net::UnixStream::pair().expect("pair");
        let writer = FrameWriter::new(local.try_clone().expect("clone"));
        let messages = 200u64;
        let large = audio(0, 4_000);
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let writer = writer.clone();
                let large = large.clone();
                std::thread::spawn(move || {
                    for sequence in 0..messages {
                        writer
                            .write_envelope(&Envelope::client(ClientMessage::Heartbeat {
                                sequence,
                            }))
                            .expect("heartbeat");
                        writer.write_envelope(&large).expect("audio");
                    }
                })
            })
            .collect();

        let reader = std::thread::spawn(move || {
            let mut decoded = 0u64;
            // The peer closes after all writers finish; every frame must
            // decode cleanly, so a decode error fails the test immediately.
            loop {
                match read_envelope(&mut peer) {
                    Ok(_) => decoded += 1,
                    Err(TransportError::Closed) => return decoded,
                    Err(error) => panic!("frame {decoded} failed: {error}"),
                }
            }
        });
        for thread in threads {
            thread.join().expect("writer");
        }
        drop(writer);
        // Close the last handle so the reader sees EOF.
        drop(local);
        let decoded = reader.join().expect("reader");
        assert_eq!(decoded, 2 * 2 * messages);
    }

    #[cfg(unix)]
    #[test]
    fn unexpected_disconnect_mid_frame_is_a_truncation() {
        let (mut local, mut peer) = std::os::unix::net::UnixStream::pair().expect("pair");
        let frame = encode_frame(&audio(0, 100)).expect("frame");
        std::io::Write::write_all(&mut peer, &frame[..frame.len() / 2]).expect("partial");
        drop(peer);
        assert!(matches!(
            read_envelope(&mut local),
            Err(TransportError::Truncated { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn shared_writer_emits_the_exact_frame_bytes() {
        // The lock must not change the wire format: one frame through the
        // shared writer equals `encode_frame` byte for byte.
        let (local, mut peer) = std::os::unix::net::UnixStream::pair().expect("pair");
        let writer = FrameWriter::new(local);
        writer.write_envelope(&envelope(7)).expect("write");
        let expected = encode_frame(&envelope(7)).expect("frame");
        let mut received = vec![0u8; expected.len()];
        std::io::Read::read_exact(&mut peer, &mut received).expect("read");
        assert_eq!(received, expected);
    }
}
