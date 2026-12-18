//! End-to-end tests for the loopback WebSocket bridge over a real socket.

use std::{
    net::{Ipv4Addr, SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};

use mox_core::{
    ids::{Revision, SegmentId, SessionId},
    SubtitleEvent,
};
use mox_local_bridge::{
    protocol::{
        parse_server_message, ClientHello, ClientToServer, ServerToClient, MAX_CLIENT_MESSAGE_BYTES,
    },
    server::BridgeConfig,
    BridgeServer, PairingSecret,
};
use tungstenite::{client::IntoClientRequest, Message, WebSocket};

type Client = WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

fn event(segment: u64, revision: u32) -> SubtitleEvent {
    SubtitleEvent::instant(
        SessionId::new("session-e2e"),
        SegmentId::new(segment),
        Revision::new(revision),
        Duration::from_millis(segment * 100),
        Duration::from_millis(segment * 100 + 80),
        None,
        "hello",
        "xin chào",
    )
}

fn connect(address: SocketAddr, origin: Option<&str>) -> Result<Client, tungstenite::Error> {
    let mut request = format!("ws://{address}/").into_client_request()?;
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("Origin", origin.parse().unwrap());
    }
    let (client, _response) = tungstenite::connect(request)?;
    // Bound every read: a server that stops replying must fail the test
    // instead of blocking the suite forever (this hung for 18+ minutes).
    if let tungstenite::stream::MaybeTlsStream::Plain(stream) = &client.get_ref() {
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    }
    Ok(client)
}

fn read_json(client: &mut Client) -> Option<ServerToClient> {
    loop {
        match client.read() {
            Ok(Message::Text(text)) => return parse_server_message(text.as_bytes()).ok(),
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_)) => continue,
            Ok(Message::Close(_)) => return None,
            // A timed-out read is a test failure, not an end of stream:
            // return None so the caller's expect() reports it.
            Err(_) => return None,
            Ok(_) => continue,
        }
    }
}

fn wait_for<T>(mut probe: impl FnMut() -> Option<T>, timeout: Duration) -> Option<T> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(value) = probe() {
            return Some(value);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

fn start_server(code: &str) -> BridgeServer {
    let mut server = BridgeServer::new(
        BridgeConfig {
            port: 0,
            ..BridgeConfig::default()
        },
        PairingSecret::for_test(code),
    );
    server
        .start()
        .expect("bridge binds to an ephemeral loopback port");
    server
}

fn hello(code: &str) -> String {
    serde_json::to_string(&ClientToServer::Hello(ClientHello {
        protocol_version: mox_core::PROTOCOL_VERSION,
        pairing_code: code.to_owned(),
        client_name: "integration-test".to_owned(),
        origin: Some("chrome-extension://test".to_owned()),
    }))
    .unwrap()
}

#[test]
fn valid_pairing_receives_subtitles_end_to_end() {
    let mut server = start_server("MOX-TEST");
    let address = server.address().expect("address");
    let publisher = server.publisher();

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client
        .send(Message::text(hello("MOX-TEST")))
        .expect("hello");

    let hello = read_json(&mut client).expect("server hello");
    assert!(matches!(hello, ServerToClient::Hello(_)));
    let paired = read_json(&mut client).expect("paired");
    assert!(matches!(paired, ServerToClient::Paired { .. }));

    publisher.publish(event(1, 1));
    let subtitle = read_json(&mut client).expect("subtitle");
    match subtitle {
        ServerToClient::Subtitle(event) => {
            assert_eq!(event.segment_id, SegmentId::new(1));
            assert_eq!(event.revision, Revision::new(1));
        }
        other => panic!("expected subtitle, got {other:?}"),
    }

    let status = wait_for(|| Some(server.status()), Duration::from_secs(1)).unwrap();
    assert_eq!(
        status.browser,
        mox_core::BrowserConnectionStatus::Connected,
        "paired client marks the browser connected"
    );

    assert!(server.stop().is_ok());
    let after = server.status();
    assert_eq!(after.paired_clients, 0);
    assert_eq!(
        after.browser,
        mox_core::BrowserConnectionStatus::Disconnected
    );
    assert!(after.address.is_none());
}

#[test]
fn invalid_pairing_code_is_rejected() {
    let mut server = start_server("MOX-GOOD");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client
        .send(Message::text(hello("MOX-BAD!")))
        .expect("hello");

    let _hello = read_json(&mut client).expect("server hello");
    let rejected = read_json(&mut client).expect("rejection");
    assert!(matches!(rejected, ServerToClient::PairingRejected { .. }));
    let _ = server.stop();
}

#[test]
fn expired_pairing_code_is_rejected() {
    let secret = PairingSecret::generate_with_ttl(Duration::ZERO).expect("secret");
    let code = secret.code().to_owned();
    let mut server = BridgeServer::new(
        BridgeConfig {
            port: 0,
            ..BridgeConfig::default()
        },
        secret,
    );
    server.start().expect("start");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client.send(Message::text(hello(&code))).expect("hello");
    let _hello = read_json(&mut client).expect("server hello");
    let rejected = read_json(&mut client).expect("rejection");
    assert!(matches!(rejected, ServerToClient::PairingRejected { .. }));
    let _ = server.stop();
}

#[test]
fn regenerating_invalidates_the_previous_pairing_code() {
    let mut server = start_server("MOX-OLD1");
    let address = server.address().expect("address");
    assert_eq!(server.pairing_code(), "MOX-OLD1");

    let fresh = server.regenerate_pairing().expect("regenerate");
    assert_ne!(fresh, "MOX-OLD1");
    assert_eq!(server.pairing_code(), fresh);

    // The old code no longer pairs.
    let mut stale = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    stale.send(Message::text(hello("MOX-OLD1"))).expect("hello");
    let _hello = read_json(&mut stale).expect("server hello");
    let rejected = read_json(&mut stale).expect("rejection");
    assert!(matches!(rejected, ServerToClient::PairingRejected { .. }));

    // The regenerated code does.
    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client.send(Message::text(hello(&fresh))).expect("hello");
    let _hello = read_json(&mut client).expect("server hello");
    let paired = read_json(&mut client).expect("paired");
    assert!(matches!(paired, ServerToClient::Paired { .. }));
    let _ = server.stop();
}

#[test]
fn unsupported_protocol_version_is_rejected() {
    let mut server = start_server("MOX-VER1");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    let raw = serde_json::to_string(&ClientToServer::Hello(ClientHello {
        protocol_version: 99,
        pairing_code: "MOX-VER1".to_owned(),
        client_name: "test".to_owned(),
        origin: None,
    }))
    .unwrap();
    client.send(Message::text(raw)).expect("hello");
    let _hello = read_json(&mut client).expect("server hello");
    let rejected = read_json(&mut client).expect("rejection");
    assert!(matches!(rejected, ServerToClient::PairingRejected { .. }));
    let _ = server.stop();
}

#[test]
fn disallowed_origin_fails_the_handshake() {
    let mut server = start_server("MOX-ORIG");
    let address = server.address().expect("address");

    let result = connect(address, Some("https://evil.example.com"));
    assert!(result.is_err(), "handshake must be refused");

    let status = server.status();
    assert!(status.rejected_connections >= 1);
    let _ = server.stop();
}

#[test]
fn unauthenticated_client_cannot_receive_or_inject_subtitles() {
    let mut server = start_server("MOX-AUTH");
    let address = server.address().expect("address");
    let publisher = server.publisher();

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    // Never pair. Try to publish anyway: nothing should be delivered.
    publisher.publish(event(7, 1));
    client
        .send(Message::text(
            r#"{"type":"preferences","instant_visible":true,"final_visible":true,"font_scale":1.0,"background_opacity":0.8,"final_panel_collapsed":false}"#,
        ))
        .expect("preferences");

    // The server should close the connection; the next readable frame is not a subtitle.
    let received = read_json(&mut client);
    assert!(
        !matches!(received, Some(ServerToClient::Subtitle(_))),
        "unauthenticated clients must not receive subtitles"
    );
    let _ = server.stop();
}

#[test]
fn open_but_unpaired_socket_reports_pairing_not_connected() {
    let mut server = start_server("MOX-PAIR");
    let address = server.address().expect("address");

    let _client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    let status = wait_for(
        || {
            let status = server.status();
            (status.browser == mox_core::BrowserConnectionStatus::Pairing).then_some(status)
        },
        Duration::from_secs(2),
    )
    .expect("open unauthenticated socket is reported as pairing");
    assert_eq!(status.paired_clients, 0);

    drop(_client);
    let status = wait_for(
        || {
            let status = server.status();
            (status.browser == mox_core::BrowserConnectionStatus::Disconnected).then_some(status)
        },
        Duration::from_secs(2),
    )
    .expect("closing the unpaired socket returns to disconnected");
    assert_eq!(status.paired_clients, 0);

    let _ = server.stop();
}

#[test]
fn oversized_client_message_is_rejected() {
    let mut server = start_server("MOX-BIG1");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    let _hello = read_json(&mut client).expect("server hello");
    let huge = format!(
        r#"{{"type":"hello","protocol_version":1,"pairing_code":"{}","client_name":"x"}}"#,
        "A".repeat(MAX_CLIENT_MESSAGE_BYTES + 10)
    );
    client.send(Message::text(huge)).expect("oversized");
    // Connection is closed rather than processed.
    let after = read_json(&mut client);
    assert!(!matches!(after, Some(ServerToClient::Paired { .. })));
    let _ = server.stop();
}

#[test]
fn reconnecting_client_repairs_after_server_restart() {
    let code = "MOX-RCON";
    let mut server = start_server(code);
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client.send(Message::text(hello(code))).expect("hello");
    let _hello = read_json(&mut client);
    let _paired = read_json(&mut client);
    drop(client);

    server.stop().expect("stop");
    // A fresh ephemeral port: the point is reconnecting to a restarted server,
    // not port reuse, and reusing a fixed port races other parallel tests.
    let mut restarted = start_server(code);
    let new_address = restarted.address().expect("address");
    let mut client = connect(new_address, Some("chrome-extension://abcdef")).expect("reconnect");
    client
        .send(Message::text(hello(code)))
        .expect("hello again");
    let _hello = read_json(&mut client).expect("server hello");
    let paired = read_json(&mut client).expect("paired");
    assert!(matches!(paired, ServerToClient::Paired { .. }));
    let _ = restarted.stop();
}

#[test]
fn paired_client_is_disconnected_after_the_idle_timeout() {
    // Keepalive traffic (protocol pings) must not keep a client alive
    // forever: the idle clock tracks real activity, not pings.
    let secret = PairingSecret::for_test("MOX-IDLE");
    let mut server = BridgeServer::new(
        BridgeConfig {
            port: 0,
            client_idle_timeout: Duration::from_millis(600),
            ..BridgeConfig::default()
        },
        secret,
    );
    server.start().expect("start");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client
        .send(Message::text(hello("MOX-IDLE")))
        .expect("hello");
    let _hello = read_json(&mut client);
    let paired = read_json(&mut client);
    assert!(matches!(paired, Some(ServerToClient::Paired { .. })));
    let _ = client.send(Message::Ping(Vec::new().into()));

    let closed = wait_for(
        || {
            // Keep the socket warm with protocol pings; the server must still
            // hang up once the idle clock (real activity) expires.
            match client.read() {
                Ok(Message::Pong(_)) => {
                    let _ = client.send(Message::Ping(Vec::new().into()));
                    None
                }
                Ok(_) => None,
                Err(_) => Some(()),
            }
        },
        Duration::from_secs(5),
    );
    assert!(
        closed.is_some(),
        "a ping-only client must still be disconnected"
    );
    let _ = server.stop();
}

#[test]
fn ping_gets_a_pong_after_pairing() {
    let mut server = start_server("MOX-PING");
    let address = server.address().expect("address");

    let mut client = connect(address, Some("chrome-extension://abcdef")).expect("handshake");
    client
        .send(Message::text(hello("MOX-PING")))
        .expect("hello");
    let _hello = read_json(&mut client);
    let _paired = read_json(&mut client);
    client
        .send(Message::text(r#"{"type":"ping","nonce":42}"#))
        .expect("ping");
    let pong = read_json(&mut client).expect("pong");
    assert!(matches!(pong, ServerToClient::Pong { nonce: 42 }));
    let _ = server.stop();
}

#[test]
fn stop_releases_the_listener_port() {
    let mut server = start_server("MOX-FREE");
    let address = server.address().expect("address");
    server.stop().expect("stop");
    // Rebinding the same port proves the listener was released.
    let listener =
        std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, address.port())));
    assert!(listener.is_ok(), "port must be free after stop");
}
