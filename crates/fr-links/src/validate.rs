//! Validation & normalization for deep-link slugs, domains, schemes, and OS credentials.

use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LinkValidationError {
    #[error("{field}: {message}")]
    Invalid {
        field: &'static str,
        message: String,
    },
}

impl LinkValidationError {
    pub fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        Self::Invalid {
            field,
            message: message.into(),
        }
    }
}

/// Normalizes and validates a link slug (2..=64 chars of `[a-z0-9_-]`, starting/ending alphanumeric).
pub fn normalize_slug(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim().to_ascii_lowercase();
    if s.len() < 2 || s.len() > 64 {
        return Err(LinkValidationError::invalid(
            "slug",
            "Slug must be between 2 and 64 characters.",
        ));
    }
    let bytes = s.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return Err(LinkValidationError::invalid(
            "slug",
            "Slug must start and end with a letter or digit.",
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
    {
        return Err(LinkValidationError::invalid(
            "slug",
            "Slug may only contain letters, digits, '-' and '_'.",
        ));
    }
    const RESERVED: [&str; 9] = [
        "api", "v1", "v2", "auth", "oauth", "pay", "login", "signup", "healthz",
    ];
    if RESERVED.contains(&s.as_str()) {
        return Err(LinkValidationError::invalid(
            "slug",
            format!("Slug '{s}' is reserved."),
        ));
    }
    Ok(s)
}

/// Validates an in-app route path (must start with `/` and be <= 512 chars).
pub fn validate_route_path(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok("/".to_owned());
    }
    if !s.starts_with('/') {
        return Err(LinkValidationError::invalid(
            "route_path",
            "route_path must start with '/'.",
        ));
    }
    if s.len() > 512 {
        return Err(LinkValidationError::invalid(
            "route_path",
            "route_path must be at most 512 characters.",
        ));
    }
    Ok(s.to_owned())
}

/// Validates a custom link hostname (lowercase FQDN, no scheme or path).
pub fn validate_domain(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if s.len() < 4 || s.len() > 253 || !s.contains('.') {
        return Err(LinkValidationError::invalid(
            "domain",
            "Domain must be a valid hostname (e.g. go.example.com).",
        ));
    }
    for label in s.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(LinkValidationError::invalid(
                "domain",
                format!("Invalid domain label '{label}'."),
            ));
        }
    }
    Ok(s)
}

/// Validates an Apple Developer Team ID (10 uppercase alphanumeric characters).
pub fn validate_apple_team_id(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim().to_ascii_uppercase();
    if s.len() != 10 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(LinkValidationError::invalid(
            "apple_team_id",
            "Apple Team ID must be exactly 10 alphanumeric characters.",
        ));
    }
    Ok(s)
}

/// Validates and normalizes an Android SHA-256 signing certificate fingerprint
/// (`AA:BB:CC:...` — 32 colon-separated hex bytes).
pub fn validate_sha256_fingerprint(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim().to_ascii_uppercase();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 32
        || !parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(LinkValidationError::invalid(
            "android_sha256_fingerprints",
            "SHA-256 fingerprint must be 32 colon-separated hex bytes (e.g. AA:BB:...).",
        ));
    }
    Ok(s)
}

/// Validates a custom URI scheme (e.g. `myapp`, RFC 3986).
pub fn validate_scheme(raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim().trim_end_matches("://").to_ascii_lowercase();
    let bytes = s.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !bytes[0].is_ascii_alphabetic()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'+' | b'-' | b'.'))
    {
        return Err(LinkValidationError::invalid(
            "default_scheme",
            "URI scheme must start with a letter and contain only [a-z0-9+.-].",
        ));
    }
    Ok(s)
}

/// Validates an HTTP(S) URL.
pub fn validate_url(field: &'static str, raw: &str) -> Result<String, LinkValidationError> {
    let s = raw.trim();
    let parsed = Url::parse(s)
        .map_err(|_| LinkValidationError::invalid(field, "Must be a valid http(s) URL."))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(LinkValidationError::invalid(
            field,
            "URL scheme must be https or http.",
        ));
    }
    Ok(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_slug_domain_team_and_fingerprint() {
        assert_eq!(normalize_slug("  Promo-2026  ").unwrap(), "promo-2026");
        assert!(normalize_slug("v1").is_err());
        assert!(normalize_slug("-bad").is_err());
        assert_eq!(validate_domain("GO.FullApp.io.").unwrap(), "go.fullapp.io");
        assert_eq!(validate_apple_team_id("ab12cd34ef").unwrap(), "AB12CD34EF");
        assert!(validate_apple_team_id("short").is_err());
        let fp = (0..32).map(|_| "AB").collect::<Vec<_>>().join(":");
        assert_eq!(validate_sha256_fingerprint(&fp.to_lowercase()).unwrap(), fp);
        assert!(validate_sha256_fingerprint("AA:BB").is_err());
    }
}
