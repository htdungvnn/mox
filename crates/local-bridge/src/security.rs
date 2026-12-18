//! Pairing secrets, session tokens, origin validation, and constant-time
//! comparison.
//!
//! No hardcoded credentials: every pairing code is generated at runtime from
//! operating-system randomness and expires.

use std::{
    fmt,
    time::{Duration, Instant},
};

use getrandom::fill as fill_random;

/// Default lifetime of a pairing code.
pub const PAIRING_TTL: Duration = Duration::from_secs(120);

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; // no I/O/0/1
const TOKEN_BYTES: usize = 32;

fn random_bytes(buf: &mut [u8]) -> Result<(), String> {
    fill_random(buf).map_err(|e| format!("OS random source unavailable: {e}"))
}

fn random_index(upper: usize) -> usize {
    // Rejection-free modulo is fine here because `upper` is tiny compared to
    // the 32-bit range and the bias is negligible; we still take a full u32.
    let mut bytes = [0u8; 4];
    if fill_random(&mut bytes).is_err() {
        return 0;
    }
    (u32::from_le_bytes(bytes) as usize) % upper
}

/// A short-lived pairing secret displayed by the GPUI window.
#[derive(Clone)]
pub struct PairingSecret {
    code: String,
    created: Instant,
    ttl: Duration,
}

impl PairingSecret {
    pub fn generate() -> Result<Self, String> {
        Self::generate_with_ttl(PAIRING_TTL)
    }

    pub fn generate_with_ttl(ttl: Duration) -> Result<Self, String> {
        let mut suffix = String::with_capacity(4);
        for _ in 0..4 {
            suffix.push(CODE_ALPHABET[random_index(CODE_ALPHABET.len())] as char);
        }
        Ok(Self {
            code: format!("MOX-{suffix}"),
            created: Instant::now(),
            ttl,
        })
    }

    /// Replace the code with a fresh random one and restart its lifetime.
    ///
    /// The old code stops matching immediately because every consumer holds
    /// this same secret behind a shared lock.
    pub fn regenerate(&mut self) -> Result<(), String> {
        *self = Self::generate_with_ttl(self.ttl)?;
        Ok(())
    }

    /// Construct a secret with a fixed code (tests, deterministic fixtures).
    pub fn for_test(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            created: Instant::now(),
            ttl: PAIRING_TTL,
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn is_expired(&self) -> bool {
        self.created.elapsed() >= self.ttl
    }

    pub fn remaining(&self) -> Duration {
        self.ttl.saturating_sub(self.created.elapsed())
    }

    pub fn info(&self) -> crate::protocol::PairingInfo {
        crate::protocol::PairingInfo {
            code: self.code.clone(),
            expires_in_secs: self.remaining().as_secs(),
        }
    }
}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the code itself; only its lifetime state.
        f.debug_struct("PairingSecret")
            .field("expired", &self.is_expired())
            .finish_non_exhaustive()
    }
}

/// Bearer token issued after a successful pairing.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    pub fn generate() -> Result<Self, String> {
        let mut bytes = [0u8; TOKEN_BYTES];
        random_bytes(&mut bytes)?;
        let mut hex = String::with_capacity(TOKEN_BYTES * 2);
        for byte in bytes {
            use fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        Ok(Self(hex))
    }

    pub fn for_test(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Constant-time check of a presented token.
    pub fn matches(&self, presented: &str) -> bool {
        ct_eq(self.0.as_bytes(), presented.as_bytes())
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

/// Result of an origin check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginDecision {
    Allowed,
    /// Origin header was absent. Permitted only for non-browser clients.
    Missing,
    Rejected,
}

/// Allowed origins for the browser extension:
///
/// - `chrome-extension://<id>` (Chrome and Chromium-based browsers)
/// - `moz-extension://<id>` (Firefox, future)
/// - `http://localhost:*` / `http://127.0.0.1:*` for local development tools.
///
/// The scheme and host are matched exactly (after a case-insensitive scheme
/// comparison); a lookalike such as `http://localhost.evil.example` is
/// rejected.
pub fn validate_origin(origin: Option<&str>) -> OriginDecision {
    let Some(origin) = origin else {
        return OriginDecision::Missing;
    };
    let origin = origin.trim();
    let lowered = origin.to_ascii_lowercase();
    let allowed = extension_origin(&lowered) || loopback_origin(&lowered);
    if allowed {
        OriginDecision::Allowed
    } else {
        OriginDecision::Rejected
    }
}

/// `chrome-extension://<id>` or `moz-extension://<id>` with a non-empty id.
fn extension_origin(origin: &str) -> bool {
    ["chrome-extension://", "moz-extension://"]
        .iter()
        .any(|scheme| {
            origin
                .strip_prefix(scheme)
                .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
        })
}

/// `http://localhost[:port]` or `http://127.0.0.1[:port]`, nothing else.
fn loopback_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = match authority.rsplit_once(':') {
        Some((host, port)) => {
            if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return false;
            }
            host
        }
        None => authority,
    };
    host == "localhost" || host == "127.0.0.1"
}

/// Constant-time byte comparison. Length differences return false promptly,
/// which leaks only the length, not the content.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Rate limiter for pairing attempts.
#[derive(Debug)]
pub struct PairingAttempt {
    max_attempts: u32,
    attempts: u32,
}

impl PairingAttempt {
    pub fn new(max_attempts: u32) -> Self {
        Self {
            max_attempts,
            attempts: 0,
        }
    }

    /// Record one attempt. Returns `true` while more attempts are allowed.
    pub fn record(&mut self) -> bool {
        self.attempts += 1;
        self.attempts < self.max_attempts
    }

    pub fn exhausted(&self) -> bool {
        self.attempts >= self.max_attempts
    }

    pub fn remaining(&self) -> u32 {
        self.max_attempts.saturating_sub(self.attempts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_codes_have_mox_prefix_and_expected_shape() {
        let secret = PairingSecret::generate().expect("secret");
        assert!(secret.code().starts_with("MOX-"));
        assert_eq!(secret.code().len(), 4 + 4);
        assert!(!secret.is_expired());
    }

    #[test]
    fn zero_ttl_secret_is_immediately_expired() {
        let secret = PairingSecret::generate_with_ttl(Duration::ZERO).expect("secret");
        assert!(secret.is_expired());
        assert_eq!(secret.remaining(), Duration::ZERO);
    }

    #[test]
    fn debug_output_never_contains_the_code() {
        let secret = PairingSecret::for_test("MOX-SECRET");
        assert!(!format!("{secret:?}").contains("SECRET"));
        let token = SessionToken::for_test("tok-12345");
        assert!(!format!("{token:?}").contains("12345"));
    }

    #[test]
    fn tokens_are_random_and_match_constant_time() {
        let a = SessionToken::generate().expect("token");
        let b = SessionToken::generate().expect("token");
        assert_ne!(a.as_str(), b.as_str());
        assert!(a.matches(a.as_str()));
        assert!(!a.matches(b.as_str()));
    }

    #[test]
    fn origin_validation_allows_extension_and_loopback_only() {
        assert_eq!(
            validate_origin(Some("chrome-extension://abcdef")),
            OriginDecision::Allowed
        );
        assert_eq!(
            validate_origin(Some("http://127.0.0.1:3000")),
            OriginDecision::Allowed
        );
        assert_eq!(
            validate_origin(Some("https://evil.example.com")),
            OriginDecision::Rejected
        );
        assert_eq!(validate_origin(None), OriginDecision::Missing);
    }

    #[test]
    fn origin_validation_rejects_lookalike_hosts() {
        for rejected in [
            "http://localhost.evil.example",
            "http://127.0.0.1.evil.example",
            "https://localhost",
            "http://localhost:notaport",
            "chrome-extension://",
            "chrome-extension://id/path",
            "null",
        ] {
            assert_eq!(
                validate_origin(Some(rejected)),
                OriginDecision::Rejected,
                "{rejected} must be rejected"
            );
        }
        for allowed in [
            "chrome-extension://abcdefghijklmnop",
            "http://localhost:9420",
            "http://127.0.0.1",
            "HTTP://LOCALHOST:3000",
        ] {
            assert_eq!(
                validate_origin(Some(allowed)),
                OriginDecision::Allowed,
                "{allowed} must be allowed"
            );
        }
    }

    #[test]
    fn pairing_attempts_are_limited() {
        let mut limiter = PairingAttempt::new(3);
        assert!(limiter.record());
        assert!(limiter.record());
        assert!(!limiter.record());
        assert!(limiter.exhausted());
        assert_eq!(limiter.remaining(), 0);
    }

    #[test]
    fn ct_eq_matches_semantics_of_equality() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert!(ct_eq(b"", b""));
    }
}
