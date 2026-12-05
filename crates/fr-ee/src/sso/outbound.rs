//! The outbound URL guard for addresses customers configure (`apps/server/src/services/outbound.ts`).
//!
//! Without it a project member could point an identity provider URL at the server's own network and
//! read the answer back through the sign-in flow. Always refused: non-http(s) schemes, credentials
//! in the URL, link-local and cloud metadata addresses, unspecified and multicast addresses.
//! `strict` (FullRevenue Cloud) also refuses plain http, localhost, private and loopback networks and
//! internal names; a self-hosted server may reach its own network, so `strict` is off there.
//!
//! Host names are checked as written; the URL parser already turns numeric forms such as
//! `http://2130706433/` into dotted IPv4. DNS answers are not checked (Workers cannot reach private
//! addresses anyway).

use url::Url;

const METADATA_HOSTS: &[&str] = &[
    "metadata.google.internal",
    "metadata",
    "metadata.goog",
    "instance-data",
    "instance-data.ec2.internal",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Never,
    Private,
}

fn ipv4(host: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (octet, part) in octets.iter_mut().zip(parts) {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    Some(octets)
}

fn classify_v4([a, b, c, d]: [u8; 4]) -> Option<Reach> {
    if a == 0 || a >= 224 {
        return Some(Reach::Never);
    }
    if a == 169 && b == 254 {
        return Some(Reach::Never);
    }
    // Alibaba Cloud metadata.
    if [a, b, c, d] == [100, 100, 100, 200] {
        return Some(Reach::Never);
    }
    if a == 127
        || a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
    {
        return Some(Reach::Private);
    }
    None
}

fn classify_v6(host: &str) -> Option<Reach> {
    let host = host.to_ascii_lowercase();
    if let Some(mapped) = host.strip_prefix("::ffff:")
        && let Some(v4) = ipv4(mapped)
    {
        return classify_v4(v4);
    }
    // The URL parser serialises ::ffff:a.b.c.d as ::ffff:xxxx:yyyy.
    if let Some(rest) = host.strip_prefix("::ffff:")
        && let Some((hi, lo)) = rest.split_once(':')
        && hi.len() <= 4
        && lo.len() <= 4
        && let (Ok(hi), Ok(lo)) = (u16::from_str_radix(hi, 16), u16::from_str_radix(lo, 16))
    {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        return classify_v4([a, b, c, d]);
    }
    if host == "::" || host.starts_with("ff") {
        return Some(Reach::Never);
    }
    if host.starts_with("fe8")
        || host.starts_with("fe9")
        || host.starts_with("fea")
        || host.starts_with("feb")
        || host.starts_with("fd00:ec2::")
    {
        return Some(Reach::Never);
    }
    if host == "::1" || host.starts_with("fc") || host.starts_with("fd") {
        return Some(Reach::Private);
    }
    None
}

/// Why the server must not call this URL, or `None` when it may.
pub fn outbound_url_problem(raw: &str, strict: bool) -> Option<&'static str> {
    let Ok(url) = Url::parse(raw) else {
        return Some("is not a valid URL");
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return Some("must be an https URL");
    }
    if strict && url.scheme() != "https" {
        return Some("must be an https URL");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some("must not contain a user name or password");
    }
    let Some(host) = url.host_str() else {
        return Some("has no host");
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);

    let bracketed = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'));
    let kind = match bracketed {
        Some(inner) => classify_v6(inner),
        None => ipv4(host).and_then(classify_v4),
    };
    if kind == Some(Reach::Never) || METADATA_HOSTS.contains(&host) {
        return Some("points at an address the server must not call");
    }
    if strict {
        if kind == Some(Reach::Private) {
            return Some("points at a private network address");
        }
        let internal = host == "localhost"
            || [
                ".localhost",
                ".local",
                ".internal",
                ".lan",
                ".home",
                ".intranet",
                ".corp",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix))
            || (!host.contains('.') && bracketed.is_none());
        if internal {
            return Some("points at a private network address");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: Option<&str> = Some("points at a private network address");
    const NEVER: Option<&str> = Some("points at an address the server must not call");

    #[test]
    fn schemes_credentials_and_shapes() {
        assert_eq!(
            outbound_url_problem("not a url", false),
            Some("is not a valid URL")
        );
        assert_eq!(
            outbound_url_problem("ftp://example.com/", false),
            Some("must be an https URL")
        );
        assert_eq!(outbound_url_problem("http://example.com/", false), None);
        assert_eq!(
            outbound_url_problem("http://example.com/", true),
            Some("must be an https URL")
        );
        assert_eq!(
            outbound_url_problem("https://user:pass@example.com/", false),
            Some("must not contain a user name or password")
        );
        assert_eq!(outbound_url_problem("https://example.com/", true), None);
    }

    #[test]
    fn metadata_and_never_addresses_are_refused_even_without_strict() {
        for url in [
            "http://169.254.169.254/latest/meta-data",
            "https://metadata.google.internal/",
            "http://metadata/",
            "http://224.0.0.1/",
            "http://0.0.0.0/",
            "http://[fe80::1]/",
            "http://[ff02::1]/",
            "http://[::]/",
            "http://100.100.100.200/",
        ] {
            assert_eq!(outbound_url_problem(url, false), NEVER, "{url}");
        }
    }

    #[test]
    fn private_networks_only_matter_on_cloud() {
        for url in [
            "https://127.0.0.1:3000/",
            "https://10.1.2.3/",
            "https://172.16.0.1/",
            "https://172.31.255.255/",
            "https://192.168.1.1/",
            "https://100.64.0.1/",
            "https://[::1]/",
            "https://[fc00::1]/",
            "https://[fd12:3456::1]/",
        ] {
            assert_eq!(outbound_url_problem(url, true), PRIVATE, "{url}");
            // A self-hosted server may call its own network (a self-hosted PostHog, MinIO).
            assert_eq!(outbound_url_problem(url, false), None, "{url}");
        }
        assert_eq!(outbound_url_problem("https://172.32.0.1/", true), None);
        assert_eq!(outbound_url_problem("https://100.128.0.1/", true), None);
    }

    #[test]
    fn internal_names_and_localhost_are_private_only_on_cloud() {
        for url in [
            "https://localhost/",
            "https://idp.localhost/",
            "https://idp.local/",
            "https://idp.internal/",
            "https://idp.corp/",
            "https://intranet/",
        ] {
            assert_eq!(outbound_url_problem(url, true), PRIVATE, "{url}");
            assert_eq!(outbound_url_problem(url, false), None, "{url}");
        }
        assert_eq!(
            outbound_url_problem("https://login.idp.example.test/", true),
            None
        );
    }

    #[test]
    fn numeric_and_mapped_forms_are_caught() {
        // WHATWG URL parsing canonicalises these to dotted IPv4 before the check.
        assert_eq!(outbound_url_problem("https://2130706433/", true), PRIVATE);
        assert_eq!(
            outbound_url_problem("https://[::ffff:127.0.0.1]/", true),
            PRIVATE
        );
        assert_eq!(
            outbound_url_problem("https://[::ffff:7f00:1]/", true),
            PRIVATE
        );
        assert_eq!(
            outbound_url_problem("http://[::ffff:169.254.169.254]/", false),
            NEVER
        );
    }

    #[test]
    fn public_addresses_are_allowed() {
        for url in [
            "https://login.idp.example.test/",
            "https://1.1.1.1/",
            "https://[2606:4700:4700::1111]/",
        ] {
            assert_eq!(outbound_url_problem(url, true), None, "{url}");
        }
    }
}
