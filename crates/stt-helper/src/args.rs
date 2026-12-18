//! Command-line contract of the helper.
//!
//! Every value is supplied by the supervising `mox` process; nothing is read
//! from the environment or from a shell, so there is no injection surface and
//! no configuration file a different process could tamper with.

use std::{path::PathBuf, time::Duration};

/// Options accepted by `mox-stt-helper`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperArgs {
    /// Local socket the helper listens on.
    pub socket: PathBuf,
    /// Authentication token the client must present in its handshake.
    pub token: String,
    /// How long to wait for a client before exiting.
    pub idle_timeout: Duration,
    /// How long without any client message before exiting (heartbeat).
    pub heartbeat_timeout: Duration,
}

impl HelperArgs {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut socket = None;
        let mut token = None;
        let mut idle_timeout = Duration::from_secs(30);
        let mut heartbeat_timeout = Duration::from_secs(10);

        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            let mut value = |name: &str| {
                iter.next()
                    .ok_or_else(|| format!("{name} requires a value"))
            };
            match arg.as_str() {
                "--socket" => socket = Some(PathBuf::from(value("--socket")?)),
                "--token" => token = Some(value("--token")?),
                "--idle-timeout-ms" => {
                    idle_timeout = Duration::from_millis(parse_ms(
                        "--idle-timeout-ms",
                        &value("--idle-timeout-ms")?,
                    )?);
                }
                "--heartbeat-timeout-ms" => {
                    heartbeat_timeout = Duration::from_millis(parse_ms(
                        "--heartbeat-timeout-ms",
                        &value("--heartbeat-timeout-ms")?,
                    )?);
                }
                "--help" | "-h" => return Err("help requested".to_owned()),
                other => return Err(format!("unknown argument: {other}")),
            }
        }

        let socket = socket.ok_or("--socket is required")?;
        if !socket.is_absolute() {
            return Err("--socket must be an absolute path".to_owned());
        }
        let token = token.ok_or("--token is required")?;
        if token.len() < 32 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("--token must be at least 32 hex characters".to_owned());
        }
        if idle_timeout.is_zero() || heartbeat_timeout.is_zero() {
            return Err("timeouts must be non-zero".to_owned());
        }
        Ok(Self {
            socket,
            token,
            idle_timeout,
            heartbeat_timeout,
        })
    }

    pub fn usage() -> &'static str {
        "usage: mox-stt-helper --socket <path> --token <hex> \
         [--idle-timeout-ms <n>] [--heartbeat-timeout-ms <n>]"
    }
}

fn parse_ms(name: &str, value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("{name} must be a millisecond count, got {value:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> String {
        "a".repeat(64)
    }

    #[test]
    fn minimal_arguments_parse_with_defaults() {
        let socket_path = std::env::temp_dir().join("mox/stt-1.sock");
        let args = HelperArgs::parse([
            "--socket".to_owned(),
            socket_path.to_str().expect("utf8 socket path").to_owned(),
            "--token".to_owned(),
            token(),
        ])
        .expect("parse");
        assert_eq!(args.socket, socket_path);
        assert_eq!(args.idle_timeout, Duration::from_secs(30));
        assert_eq!(args.heartbeat_timeout, Duration::from_secs(10));
    }

    #[test]
    fn relative_socket_is_rejected() {
        assert!(HelperArgs::parse([
            "--socket".to_owned(),
            "stt.sock".to_owned(),
            "--token".to_owned(),
            token()
        ])
        .is_err());
    }

    #[test]
    fn short_token_is_rejected() {
        assert!(HelperArgs::parse([
            "--socket".to_owned(),
            "/tmp/stt.sock".to_owned(),
            "--token".to_owned(),
            "abc".to_owned()
        ])
        .is_err());
    }

    #[test]
    fn unknown_argument_is_rejected() {
        assert!(HelperArgs::parse(["--listen".to_owned(), "0.0.0.0:1".to_owned()]).is_err());
    }
}
