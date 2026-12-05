//! `hintOf` from `services/secrets.ts`: what the dashboard may show about a saved secret.

use serde_json::Value;

/// The last four UTF-16 code units of a string, like `value.slice(-4)` in JavaScript (fewer if the
/// string is shorter). Hints never need more than four characters.
pub fn last_four(value: &str) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    let start = units.len().saturating_sub(4);
    String::from_utf16_lossy(&units[start..])
}

/// `hintOf(name, value)`: what the dashboard shows for a saved secret.
///
/// * a JSON object with a `client_email` (a service-account key) shows the email;
/// * a field whose name ends in `url` shows the host and the last four characters
///   (`bucket.example.com/…abcd`);
/// * anything else shows its last four characters, or `••••` when it is 8 characters or fewer.
///
/// The URL branch approximates the WHATWG parser where it matters for a hint: the host is
/// lowercased, userinfo is dropped and a default port (`:443`) is omitted. International domain
/// names are not punycoded, so a non-ASCII host shows as typed. Values are display-only; the
/// stored secret is untouched.
pub fn hint_of(name: &str, value: &str) -> String {
    if value.trim().starts_with('{')
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(value)
        && let Some(Value::String(email)) = map.get("client_email")
        && !email.is_empty()
    {
        return email.clone();
    }
    if name.ends_with("url")
        && let Some(host) = host_of(value)
    {
        return format!("{host}/…{}", last_four(value));
    }
    if utf16_len(value) <= 8 {
        "••••".to_owned()
    } else {
        format!("••••{}", last_four(value))
    }
}

/// `value.length` in JavaScript, which counts UTF-16 code units (an emoji is two).
pub(crate) fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// The `host` property of `new URL(value)`, or `None` when the value does not parse as an absolute
/// URL with an authority.
fn host_of(value: &str) -> Option<String> {
    let value = value.trim();
    let (scheme, rest) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme.is_empty()
        || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }

    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // Drop `user:password@`; the last `@` separates it, as the URL parser reads it.
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    if host.is_empty() {
        return None;
    }

    let mut host = host.to_ascii_lowercase();
    if let Some((name, port)) = host.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
        && matches!(
            (scheme.as_str(), port),
            ("http" | "ws", 80) | ("https" | "wss", 443) | ("ftp", 21)
        )
    {
        host = name.to_owned();
    }
    Some(host)
}
