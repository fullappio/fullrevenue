//! Email domains an organization proves with a DNS TXT record (`ee/server/sso/domains.ts`).
//!
//!   GET    /v2/organizations/{org_id}/sso/domains                          the organization's domains
//!   POST   /v2/organizations/{org_id}/sso/domains                          add one `{domain}`
//!   POST   /v2/organizations/{org_id}/sso/domains/{domain}/actions/verify  check the TXT record over DoH
//!   DELETE /v2/organizations/{org_id}/sso/domains/{domain}
//!
//! Single sign-on and its enforcement apply only to addresses on these verified domains, so an
//! identity provider cannot sign in as someone else's account. DNS is read through DNS over HTTPS
//! (Cloudflare's JSON resolver), which works the same on Workers and Node.
//!
//! The same module checks the TXT and CNAME records of custom web domains
//! (`apps/server/src/services/web/domains.ts`), because both flows need the exact record
//! construction and error wording and neither may differ between the platforms.

use crate::sso::http::{HttpRequest, HttpTransport};
use serde::{Deserialize, Serialize};
use url::Url;

/// Mail providers anyone can sign up with: owning an address there proves nothing about an
/// organization. Same list, same order as the TypeScript.
pub const PUBLIC_EMAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "hotmail.co.uk",
    "live.com",
    "msn.com",
    "yahoo.com",
    "yahoo.co.uk",
    "yahoo.co.jp",
    "ymail.com",
    "rocketmail.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "aol.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "web.de",
    "yandex.com",
    "yandex.ru",
    "mail.ru",
    "qq.com",
    "163.com",
    "126.com",
    "sina.com",
    "foxmail.com",
    "naver.com",
    "hanmail.net",
    "zoho.com",
    "zohomail.com",
    "fastmail.com",
    "tutanota.com",
    "tuta.io",
    "hey.com",
    "mail.com",
    "inbox.com",
    "duck.com",
    "orange.fr",
    "free.fr",
    "libero.it",
    "rediffmail.com",
    "seznam.cz",
    "t-online.de",
];

pub const TXT_PREFIX: &str = "fullrevenue-sso-verification=";
pub const CUSTOM_TXT_PREFIX: &str = "fullrevenue-verify=";

/// The record an organization publishes for single sign-on.
pub fn txt_name(domain: &str) -> String {
    format!("_fullrevenue-sso.{domain}")
}

pub fn txt_value(token: &str) -> String {
    format!("{TXT_PREFIX}{token}")
}

/// The record a project publishes for a custom web domain.
pub fn custom_txt_name(domain: &str) -> String {
    format!("_fullrevenue.{domain}")
}

pub fn custom_txt_value(token: &str) -> String {
    format!("{CUSTOM_TXT_PREFIX}{token}")
}

/// `trim().toLowerCase()` with one trailing dot removed (a DNS name as people type it).
pub fn norm_domain(domain: &str) -> String {
    let trimmed = domain.trim().to_lowercase();
    match trimmed.strip_suffix('.') {
        Some(without_dot) => without_dot.to_owned(),
        None => trimmed,
    }
}

pub fn is_public_email_domain(domain: &str) -> bool {
    PUBLIC_EMAIL_DOMAINS.contains(&domain)
}

/// `DOMAIN` from `apps/server/src/services/web/domains.ts`:
/// `^(?=.{4,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$`.
///
/// Expects a normalized (lowercase) domain; call [`norm_domain`] first.
pub fn valid_domain(domain: &str) -> bool {
    if domain.len() < 4 || domain.len() > 253 || !domain.is_ascii() {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    let Some((tld, names)) = labels.split_last() else {
        return false;
    };
    if names.is_empty() || !(2..=63).contains(&tld.len()) {
        return false;
    }
    if !tld.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    names.iter().all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    })
}

/// A refused domain, shaped like the v2 API error (`V2Error(400, "parameter_error", …)`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("Enter a domain such as example.com.")]
    InvalidDomain,
    #[error("{0} is a public email provider. Add a domain your organization owns.")]
    PublicEmailProvider(String),
}

impl DomainError {
    pub const fn status(&self) -> u16 {
        400
    }

    pub const fn code(&self) -> &'static str {
        "parameter_error"
    }

    pub const fn field(&self) -> &'static str {
        "domain"
    }
}

/// A validated domain and the token its TXT record must carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDomain {
    pub domain: String,
    pub token: String,
}

/// Validates the body of `POST …/sso/domains` and derives the record token.
pub fn prepare_domain(org_id: &str, raw: &str) -> Result<NewDomain, DomainError> {
    let domain = norm_domain(raw);
    if !valid_domain(&domain) {
        return Err(DomainError::InvalidDomain);
    }
    if is_public_email_domain(&domain) {
        return Err(DomainError::PublicEmailProvider(domain));
    }
    let token = domain_token(org_id, &domain);
    Ok(NewDomain { domain, token })
}

/// The token depends only on the organization and the domain. An unverified claim never blocks
/// another organization, so if someone else adds the same domain in the meantime, the real owner
/// adds it again and its TXT record still works. Knowing the token does not help anyone: only the
/// domain's owner can publish it.
pub fn domain_token(org_id: &str, domain: &str) -> String {
    let digest = crate::sso::sha256_hex(&format!("fullrevenue-sso:{org_id}:{domain}"));
    digest[..32].to_owned()
}

/// What an existing claim on a domain means for the organization adding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainClaim {
    Mine,
    Free,
    OtherUnverified,
    OtherVerified,
}

/// Only a verified claim blocks: anyone can type a domain, only its owner can publish the record.
pub fn claim_state(other_org: Option<&str>, other_verified: bool, my_org: &str) -> DomainClaim {
    match other_org {
        None => DomainClaim::Free,
        Some(org) if org == my_org => DomainClaim::Mine,
        Some(_) if other_verified => DomainClaim::OtherVerified,
        Some(_) => DomainClaim::OtherUnverified,
    }
}

pub const DOMAIN_TAKEN_VERIFIED: &str = "Another organization verified this domain.";
pub const DOMAIN_ADDED_CONCURRENTLY: &str =
    "Another organization added this domain at the same moment. Try again.";

/// A stored `ee_sso_domains` row, on the epoch-millisecond clock the API returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoDomainRow {
    pub domain: String,
    pub org_id: String,
    pub token: String,
    pub verified_at: Option<i64>,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
}

/// The JSON shape of an SSO domain (`domainShape` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsoDomainShape {
    pub object: String,
    pub domain: String,
    pub verified: bool,
    pub verified_at: Option<i64>,
    pub txt_record: TxtRecord,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxtRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub name: String,
    pub value: String,
}

pub fn domain_shape(row: &SsoDomainRow) -> SsoDomainShape {
    SsoDomainShape {
        object: "sso_domain".to_owned(),
        domain: row.domain.clone(),
        verified: row.verified_at.is_some(),
        verified_at: row.verified_at,
        txt_record: TxtRecord {
            record_type: "TXT".to_owned(),
            name: txt_name(&row.domain),
            value: txt_value(&row.token),
        },
        last_checked_at: row.last_checked_at,
        last_error: row.last_error.clone(),
        created_at: row.created_at,
    }
}

/// The two record types the DNS over HTTPS resolver is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DnsRecordType {
    Txt,
    Cname,
}

impl DnsRecordType {
    /// The numeric DNS type in a DoH answer: TXT is 16, CNAME is 5.
    pub const fn code(self) -> u16 {
        match self {
            Self::Txt => 16,
            Self::Cname => 5,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Txt => "TXT",
            Self::Cname => "CNAME",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DnsError {
    #[error("The DNS resolver answered {0}.")]
    ResolverStatus(u16),
    #[error("The DNS resolver could not be reached: {0}.")]
    Unreachable(String),
    #[error("The DNS resolver returned a response that could not be read.")]
    BadResponse,
}

pub const DOH_URL: &str = "https://cloudflare-dns.com/dns-query";

fn clean_dns_data(data: &str) -> String {
    let mut value = data.trim();
    if let Some(rest) = value.strip_prefix('"') {
        value = rest;
    }
    if let Some(rest) = value.strip_suffix('"') {
        value = rest;
    }
    // A long TXT record arrives as several quoted chunks; the TypeScript joins them
    // (`replace(/"\s*"/g, "")`), so both sides read the same value.
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut lookahead = chars.clone();
            while lookahead.peek().is_some_and(|next| next.is_whitespace()) {
                lookahead.next();
            }
            if lookahead.peek() == Some(&'"') {
                while chars.peek().is_some_and(|next| next.is_whitespace()) {
                    chars.next();
                }
                chars.next();
                continue;
            }
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

#[derive(Debug, Deserialize)]
struct DohAnswer {
    #[serde(rename = "type", default)]
    record_type: Option<u16>,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DohResponse {
    // `Status` is deliberately ignored, like the TypeScript: NXDOMAIN has no `Answer`, which reads
    // as "no record found" rather than as a resolver failure.
    #[serde(rename = "Answer", default)]
    answer: Option<Vec<DohAnswer>>,
}

/// Reads one record type through the Cloudflare DNS over HTTPS JSON API.
pub async fn lookup<H: HttpTransport>(
    http: &H,
    name: &str,
    record_type: DnsRecordType,
) -> Result<Vec<String>, DnsError> {
    let mut url = Url::parse(DOH_URL).map_err(|_| DnsError::BadResponse)?;
    url.query_pairs_mut()
        .append_pair("name", name)
        .append_pair("type", record_type.label());
    let request = HttpRequest::get(url.as_str()).with_header("accept", "application/dns-json");
    let response = http.send(request).await.map_err(DnsError::Unreachable)?;
    if !(200..300).contains(&response.status) {
        return Err(DnsError::ResolverStatus(response.status));
    }
    let body: DohResponse =
        serde_json::from_slice(&response.body).map_err(|_| DnsError::BadResponse)?;
    let code = record_type.code();
    Ok(body
        .answer
        .unwrap_or_default()
        .into_iter()
        .filter(|answer| answer.record_type == Some(code))
        .filter_map(|answer| answer.data)
        .map(|data| clean_dns_data(&data))
        .collect())
}

/// The result of checking one SSO domain: what was found, or why the check failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoDomainCheck {
    pub found: Vec<String>,
    pub error: Option<String>,
}

fn quoted_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("\"{value}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn txt_problem(name: &str, want: &str, found: &[String]) -> String {
    let suffix = if found.is_empty() {
        " and was not found".to_owned()
    } else {
        format!("; it is {}", quoted_list(found))
    };
    format!("The TXT record {name} must be \"{want}\"{suffix}. DNS changes can take a few minutes.")
}

fn dns_unchecked(error: &DnsError) -> String {
    format!("DNS could not be checked: {error} Try again in a minute.")
}

/// Checks the single TXT record an organization publishes. Never fails: a resolver problem becomes
/// the `error` the API shows and stores in `last_error`.
pub async fn check_sso_domain<H: HttpTransport>(
    http: &H,
    domain: &str,
    token: &str,
) -> SsoDomainCheck {
    let name = txt_name(domain);
    let want = txt_value(token);
    match lookup(http, &name, DnsRecordType::Txt).await {
        Ok(found) => {
            let error = (!found.contains(&want)).then(|| txt_problem(&name, &want, &found));
            SsoDomainCheck { found, error }
        }
        Err(error) => SsoDomainCheck {
            found: Vec::new(),
            error: Some(dns_unchecked(&error)),
        },
    }
}

/// What one check changes on the row, before the database writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub verified_at: Option<i64>,
    pub last_checked_at: i64,
    pub last_error: Option<String>,
    pub newly_verified: bool,
    pub found: Vec<String>,
}

/// `verifiedAt = error ? d.verifiedAt : d.verifiedAt ?? now`: a failed check never un-verifies a
/// domain, and the audit log only gets `sso_domain_verified` on the first success.
pub fn apply_verification(row: &SsoDomainRow, now_ms: i64, check: SsoDomainCheck) -> Verification {
    let verified_at = if check.error.is_some() {
        row.verified_at
    } else {
        row.verified_at.or(Some(now_ms))
    };
    Verification {
        verified_at,
        last_checked_at: now_ms,
        last_error: check.error,
        newly_verified: row.verified_at.is_none() && verified_at.is_some(),
        found: check.found,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundRecords {
    pub txt: Vec<String>,
}

/// `{ ...domainShape(row), found: { txt } }`, the answer to the verify action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyResponse {
    #[serde(flatten)]
    pub domain: SsoDomainShape,
    pub found: FoundRecords,
}

pub fn verify_response(row: &SsoDomainRow, verification: &Verification) -> VerifyResponse {
    let mut updated = row.clone();
    updated.verified_at = verification.verified_at;
    updated.last_checked_at = Some(verification.last_checked_at);
    updated.last_error = verification.last_error.clone();
    VerifyResponse {
        domain: domain_shape(&updated),
        found: FoundRecords {
            txt: verification.found.clone(),
        },
    }
}

fn cname_problem(domain: &str, target: &str, hosts: &[String]) -> String {
    let suffix = if hosts.is_empty() {
        " and no CNAME was found".to_owned()
    } else {
        format!("; it points to {}", hosts.join(", "))
    };
    format!(
        "{domain} must be a CNAME to {target}{suffix}. Use a subdomain such as pay.yourapp.com."
    )
}

/// The result of checking a custom web domain (`verifyDomain` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomDomainCheck {
    pub ok: bool,
    pub error: Option<String>,
    pub cname: Vec<String>,
    pub txt: Vec<String>,
}

fn custom_failure(error: String) -> CustomDomainCheck {
    CustomDomainCheck {
        ok: false,
        error: Some(error),
        cname: Vec::new(),
        txt: Vec::new(),
    }
}

/// Checks the two records of a custom web domain: TXT `_fullrevenue.<domain>` =
/// `fullrevenue-verify=<token>` (ownership) and a CNAME from the domain to the target (traffic).
/// Both are read over DoH, so it runs on Workers and Node alike. A missing domain is a refusal,
/// not a resolver error.
pub async fn verify_custom_domain<H: HttpTransport>(
    http: &H,
    domain: Option<&str>,
    token: &str,
    target: &str,
) -> CustomDomainCheck {
    let Some(domain) = domain.filter(|d| !d.is_empty()) else {
        return custom_failure("No custom domain is set.".to_owned());
    };
    let txt = match lookup(http, &custom_txt_name(domain), DnsRecordType::Txt).await {
        Ok(found) => found,
        Err(error) => return custom_failure(dns_unchecked(&error)),
    };
    let cname = match lookup(http, domain, DnsRecordType::Cname).await {
        Ok(found) => found,
        Err(error) => return custom_failure(dns_unchecked(&error)),
    };
    let want = custom_txt_value(token);
    if !txt.contains(&want) {
        return CustomDomainCheck {
            ok: false,
            error: Some(txt_problem(&custom_txt_name(domain), &want, &txt)),
            cname,
            txt,
        };
    }
    let hosts: Vec<String> = cname.iter().map(|value| norm_domain(value)).collect();
    let target = norm_domain(target);
    if !hosts.contains(&target) {
        return CustomDomainCheck {
            ok: false,
            error: Some(cname_problem(domain, &target, &hosts)),
            cname,
            txt,
        };
    }
    CustomDomainCheck {
        ok: true,
        error: None,
        cname,
        txt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(verified_at: Option<i64>) -> SsoDomainRow {
        SsoDomainRow {
            domain: "acme.test".to_owned(),
            org_id: "org_1".to_owned(),
            token: "abc123".to_owned(),
            verified_at,
            last_checked_at: None,
            last_error: None,
            created_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn records_are_built_exactly() {
        assert_eq!(txt_name("acme.test"), "_fullrevenue-sso.acme.test");
        assert_eq!(txt_value("abc123"), "fullrevenue-sso-verification=abc123");
        assert_eq!(
            custom_txt_name("pay.acme.test"),
            "_fullrevenue.pay.acme.test"
        );
        assert_eq!(custom_txt_value("t0k"), "fullrevenue-verify=t0k");
    }

    #[test]
    fn tokens_depend_on_the_organization_and_the_domain() {
        let token = domain_token("org_1", "acme.test");
        assert_eq!(token.len(), 32);
        assert!(
            token
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(token, domain_token("org_1", "acme.test"));
        assert_ne!(token, domain_token("org_2", "acme.test"));
        assert_ne!(token, domain_token("org_1", "other.test"));
    }

    #[test]
    fn domain_validation_matches_the_typescript_regex() {
        for domain in [
            "acme.test",
            "pay.acme.test",
            "a-b.example.com",
            "x.co",
            "_acme.example.com",
        ] {
            assert_eq!(
                valid_domain(domain),
                domain != "_acme.example.com",
                "{domain}"
            );
        }
        for domain in [
            "",
            "acme",
            ".acme.test",
            "acme.test.",
            "acme..test",
            "acme.t",
            "acme.123",
            "-acme.test",
            "acme-.test",
            "ac me.test",
            "acme_test.com",
            &format!("{}.test", "a".repeat(64)),
        ] {
            assert!(!valid_domain(domain), "{domain}");
        }
        assert_eq!(norm_domain("  ACME.Test. "), "acme.test");
    }

    #[test]
    fn adding_a_domain_refuses_invalid_and_public_mail_domains() {
        let ok = prepare_domain("org_1", " ACME.test. ").expect("valid");
        assert_eq!(ok.domain, "acme.test");
        assert_eq!(ok.token, domain_token("org_1", "acme.test"));
        assert_eq!(
            prepare_domain("org_1", "not a domain"),
            Err(DomainError::InvalidDomain)
        );
        let public = prepare_domain("org_1", "Gmail.com").expect_err("public");
        assert_eq!(
            public.to_string(),
            "gmail.com is a public email provider. Add a domain your organization owns."
        );
        assert_eq!(public.status(), 400);
        assert_eq!(public.code(), "parameter_error");
        assert_eq!(public.field(), "domain");
    }

    #[test]
    fn claims_only_block_when_verified() {
        assert_eq!(claim_state(None, false, "org_1"), DomainClaim::Free);
        assert_eq!(claim_state(Some("org_1"), true, "org_1"), DomainClaim::Mine);
        assert_eq!(
            claim_state(Some("org_2"), false, "org_1"),
            DomainClaim::OtherUnverified
        );
        assert_eq!(
            claim_state(Some("org_2"), true, "org_1"),
            DomainClaim::OtherVerified
        );
    }

    #[test]
    fn txt_chunks_and_quotes_are_cleaned_like_the_typescript() {
        assert_eq!(
            clean_dns_data("\"fullrevenue-sso-verification=abc\""),
            "fullrevenue-sso-verification=abc"
        );
        assert_eq!(
            clean_dns_data("fullrevenue-verify=t"),
            "fullrevenue-verify=t"
        );
        assert_eq!(clean_dns_data("\"part1\" \"part2\""), "part1part2");
        assert_eq!(clean_dns_data("\"part1\"\"part2\""), "part1part2");
        assert_eq!(clean_dns_data("  \"a b\"  "), "a b");
        assert_eq!(clean_dns_data("\"\""), "");
    }

    #[test]
    fn shape_and_verify_response_keep_the_api_fields() {
        let shape = domain_shape(&row(Some(1_700_000_100_000)));
        assert_eq!(shape.object, "sso_domain");
        assert!(shape.verified);
        assert_eq!(shape.verified_at, Some(1_700_000_100_000));
        assert_eq!(shape.txt_record.record_type, "TXT");
        assert_eq!(shape.txt_record.name, "_fullrevenue-sso.acme.test");
        assert_eq!(
            shape.txt_record.value,
            "fullrevenue-sso-verification=abc123"
        );
        let json = serde_json::to_value(&shape).unwrap();
        assert_eq!(json["object"], "sso_domain");
        assert_eq!(json["txt_record"]["type"], "TXT");
        assert!(json.get("verified_at").is_some());

        let check = SsoDomainCheck {
            found: vec!["fullrevenue-sso-verification=abc123".to_owned()],
            error: None,
        };
        let verification = apply_verification(&row(None), 1_800_000_000_000, check);
        assert!(verification.newly_verified);
        assert_eq!(verification.verified_at, Some(1_800_000_000_000));
        let response = verify_response(&row(None), &verification);
        assert!(response.domain.verified);
        assert_eq!(response.found.txt.len(), 1);
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["domain"], "acme.test");
        assert_eq!(
            json["found"]["txt"][0],
            "fullrevenue-sso-verification=abc123"
        );
    }

    #[test]
    fn a_failed_check_keeps_the_existing_verification() {
        let check = SsoDomainCheck {
            found: vec!["other".to_owned()],
            error: Some("nope".to_owned()),
        };
        let verification =
            apply_verification(&row(Some(1_600_000_000_000)), 1_800_000_000_000, check);
        assert_eq!(verification.verified_at, Some(1_600_000_000_000));
        assert!(!verification.newly_verified);
        assert_eq!(verification.last_checked_at, 1_800_000_000_000);
        assert_eq!(verification.last_error.as_deref(), Some("nope"));
    }
}
