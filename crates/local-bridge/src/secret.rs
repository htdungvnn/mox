//! Helpers for keeping secrets out of logs.

/// Render a value for diagnostics with its secret portion replaced.
///
/// ```ignore
/// let label = redacted_debug("pairing", "MOX-7K2Q");
/// assert_eq!(label, "pairing(******)");
/// ```
pub fn redacted_debug(label: &str, _secret: &str) -> String {
    format!("{label}(******)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_includes_the_secret() {
        let rendered = redacted_debug("token", "super-secret-value");
        assert_eq!(rendered, "token(******)");
        assert!(!rendered.contains("super-secret-value"));
    }
}
