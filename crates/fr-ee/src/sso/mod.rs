//! Enterprise single sign-on (`ee/server/sso`): SAML 2.0, OpenID Connect and verified email domains.
//!
//! SAML's XML signature check is [`xmldsig`] (exclusive c14n and RSA in pure Rust, no libxmlsec),
//! the sign-in itself [`saml`]. Everything here is pure enough to test without a network: calls go
//! through [`http::HttpTransport`], the clock is a parameter, and random bytes come from
//! [`oidc::RandomSource`].
//!
//! Spec: `prd/enterprise/PRD.md` §5.

pub mod domains;
pub mod http;
pub mod oidc;
pub mod outbound;
pub mod saml;
pub mod saml_config;
pub mod xmldsig;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What an identity provider vouched for. SAML and OpenID Connect both produce it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsoIdentity {
    pub email: String,
    pub name: Option<String>,
    pub groups: Vec<String>,
}

/// The failures the public sign-in routes redirect to `/login?sso_error=<code>`.
///
/// Failures travel as codes, never as text: the sign-in page shows its own message for each code,
/// so a crafted link cannot put words of its choosing on that page. The precise reason goes to the
/// organization's audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailCode {
    Failed,
    ConnectionOff,
    RateLimited,
    NotSetUp,
    DomainNotVerified,
    AccessRemoved,
    NotAMember,
    OtherBrowser,
    IdpError,
}

impl FailCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::ConnectionOff => "connection_off",
            Self::RateLimited => "rate_limited",
            Self::NotSetUp => "not_set_up",
            Self::DomainNotVerified => "domain_not_verified",
            Self::AccessRemoved => "access_removed",
            Self::NotAMember => "not_a_member",
            Self::OtherBrowser => "other_browser",
            Self::IdpError => "idp_error",
        }
    }
}

impl std::fmt::Display for FailCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `trim().toLowerCase()`, the form addresses are stored and compared in.
pub fn norm_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// The domain of a normalized address (`""` when it has none).
pub fn email_domain(email: &str) -> String {
    norm_email(email)
        .split_once('@')
        .map(|(_, domain)| domain.to_owned())
        .unwrap_or_default()
}

/// `ee/server/sso/saml.ts` `EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/`.
pub fn is_email(email: &str) -> bool {
    if email.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    // At least one dot with a character on each side; the TypeScript pattern allows empty labels
    // around a later dot (`a@b..c`), so this checks for one such dot rather than for clean labels.
    domain
        .char_indices()
        .any(|(index, ch)| ch == '.' && index > 0 && index + 1 < domain.len())
}

/// A relative path on this site: `"/"` when missing or unsafe, never `//host`, `/\host` or an
/// absolute URL.
pub fn safe_next(next: Option<&str>) -> String {
    let Some(next) = next else {
        return "/".to_owned();
    };
    let unsafe_char = next.chars().any(|ch| ch <= '\u{1f}' || ch == '\u{7f}');
    if !next.starts_with('/')
        || next.starts_with("//")
        || next.contains('\\')
        || next.len() > 2000
        || unsafe_char
    {
        return "/".to_owned();
    }
    next.to_owned()
}

/// Lowercase hex of a SHA-256 digest (`sha256Hex` in `ee/server/util.ts`).
pub(crate) fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_match_the_typescript_pattern() {
        for email in [
            "olivia@acme.test",
            "a@b.c",
            "first.last+tag@sub.example.co.uk",
            "a@b..c",
        ] {
            assert!(is_email(email), "{email}");
        }
        for email in [
            "",
            "olivia",
            "@acme.test",
            "olivia@",
            "olivia@acme",
            "oli via@acme.test",
            "a@b@c.test",
            "a@.test",
            "a@test.",
        ] {
            assert!(!is_email(email), "{email}");
        }
        assert!(is_email("Olivia@ACME.test"));
        assert_eq!(email_domain(" Olivia@ACME.test "), "acme.test");
    }

    #[test]
    fn safe_next_only_keeps_local_paths() {
        assert_eq!(safe_next(Some("/projects")), "/projects");
        assert_eq!(safe_next(Some("/")), "/");
        assert_eq!(safe_next(None), "/");
        for bad in [
            "//evil.example",
            "/\\evil.example",
            "https://evil.example/",
            "projects",
            "/a\u{0}b",
            &format!("/{}", "a".repeat(2000)),
        ] {
            assert_eq!(safe_next(Some(bad)), "/", "{bad}");
        }
    }

    #[test]
    fn fail_codes_match_the_api() {
        assert_eq!(FailCode::OtherBrowser.as_str(), "other_browser");
        assert_eq!(FailCode::IdpError.to_string(), "idp_error");
    }

    #[test]
    fn sha256_hex_is_lowercase_hex() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
