//! JavaScript semantics the paywall model depends on: whitespace, `JSON.stringify` in messages,
//! and the slices of `new URL()` the validator asks about.
//!
//! These are private helpers: the paywall module only sees JSON in and JSON out.

use serde_json::{Map, Value};

/// Own enumerable properties of `Object.prototype`: JavaScript's `key in object` is true for these
/// even when the object (here, a JSON-parsed locale table) has no such own key. The validator and
/// `fill_locales` use `in`, so mirroring the names keeps their answers identical.
const OBJECT_PROTOTYPE_NAMES: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// `key in object` for a JSON object parsed into a plain JavaScript object.
pub(crate) fn js_in(object: &Map<String, Value>, key: &str) -> bool {
    object.contains_key(key) || OBJECT_PROTOTYPE_NAMES.contains(&key)
}

/// `\s` in a JavaScript regular expression: Unicode White_Space plus the byte-order mark.
pub(crate) fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// `String.prototype.trim`: strips every `\s` character on both ends.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `JSON.stringify(value)`, with `undefined` for an absent value as the template literals render it.
pub(crate) fn js_json_stringify(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()),
    }
}

/// The parts of `new URL(text)` that decide whether the SDK can open a link: a scheme and, for the
/// special schemes, an authority. JavaScript accepts far more forms than the ISO subset below
/// (odd ports, credentials, percent-encoded hosts); none of those appear in paywall links, and an
/// over-strict `false` would only add a warning-free error where the SDK opens the URL.
pub(crate) fn is_url(value: &Value) -> bool {
    match value.as_str() {
        Some(text) => is_url_str(text),
        None => false,
    }
}

/// `is_url` for a plain string.
pub(crate) fn is_url_str(text: &str) -> bool {
    if js_trim(text).is_empty() || text.chars().any(is_js_space) {
        return false;
    }
    let Some((scheme, rest)) = split_scheme(text) else {
        return false;
    };
    let lower = scheme.to_ascii_lowercase();
    if matches!(lower.as_str(), "http" | "https" | "ws" | "wss" | "ftp") {
        let authority = rest
            .strip_prefix("//")
            .unwrap_or(rest)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("");
        return !authority.is_empty() && !authority.starts_with(':');
    }
    true
}

/// A scheme is `[A-Za-z][A-Za-z0-9+.-]*` followed by `:`.
fn split_scheme(text: &str) -> Option<(&str, &str)> {
    let colon = text.find(':')?;
    let scheme = &text[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some((scheme, &text[colon + 1..]))
}

/// `/^https:\/\/[^\/\s{}]+/`: an already-resolved https URL the web view can load.
pub(crate) fn is_resolved_https_url(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("https://") else {
        return false;
    };
    match rest.chars().next() {
        Some(c) => c != '/' && !is_js_space(c) && c != '{' && c != '}',
        None => false,
    }
}

/// `text.replace(/[\s-]+/g, "_")`: every run of whitespace or hyphens becomes one underscore.
pub(crate) fn collapse_space_and_dashes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if is_js_space(c) || c == '-' {
            if !in_run {
                out.push('_');
                in_run = true;
            }
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_urls_the_sdk_opens() {
        assert!(is_url_str("https://example.com/t"));
        assert!(is_url_str("http://example.com"));
        assert!(is_url_str("mailto:someone@example.com"));
        assert!(is_url_str("x:y"));
        assert!(!is_url_str("not a url"));
        assert!(!is_url_str("https://"));
        assert!(!is_url_str("//example.com"));
        assert!(!is_url_str(""));
        assert!(!is_url_str("1http://example.com"));
    }

    #[test]
    fn collapses_whitespace_and_dashes_like_the_regular_expression() {
        assert_eq!(collapse_space_and_dashes("lock-open"), "lock_open");
        assert_eq!(collapse_space_and_dashes("  a -- b "), "_a_b_");
    }
}
