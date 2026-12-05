//! SAML 2.0 service provider sign-in (`ee/server/sso/saml.ts`): the SP-initiated `AuthnRequest`
//! (HTTP-Redirect binding), the SP metadata, and the assertion consumer (HTTP-POST binding).
//!
//! The TypeScript leaves the XML signature, the time conditions, the audience and the Response's
//! `InResponseTo` lookup to `@node-saml/node-saml` (configured with `wantAssertionsSigned: true`,
//! `wantAuthnResponseSigned: false`, `acceptedClockSkewMs: 60_000`) and then adds its own checks on
//! the signed assertion. Both halves are here, pure: [`verify_response`] takes the posted
//! `SAMLResponse`, the connection's settings and the clock, and returns what the assertion vouches
//! for, or the reason it was refused (the audit log's text). The request store, the bind cookie and
//! the replay table are the route's (`fr-api` `sso.rs`), in the TypeScript's order.
//!
//! What is verified, in order:
//! 1. the document parses without a DTD (`roxmltree` refuses one), its root is a protocol
//!    `Response` whose status is `Success`;
//! 2. exactly one `Assertion`, a direct child of the `Response`, and no `EncryptedAssertion`
//!    (node-saml: "multiple assertions"; this SP has no decryption key);
//! 3. the assertion's enveloped signature, by one of the configured certificates, referencing the
//!    assertion by an `ID` that is unique in the document ([`super::xmldsig`]): every later check
//!    reads that signed element only, so a wrapped or injected copy cannot be read instead;
//! 4. `Conditions` `NotBefore`/`NotOnOrAfter` and each bearer `SubjectConfirmationData`
//!    `NotBefore`/`NotOnOrAfter`, with 60 s of clock skew;
//! 5. the `Response` `Destination` (when present) is this connection's ACS URL, the assertion's
//!    `Issuer` is the configured IdP entity id, an `AudienceRestriction` names this SP, every bearer
//!    confirmation's `Recipient` is the ACS URL and they agree on `InResponseTo`;
//! 6. the email (configured attribute, the default names, else an email-shaped `NameID`), the name
//!    and the groups.
//!
//! Spec: `prd/enterprise/PRD.md` §5.

use std::collections::BTreeMap;
use std::io::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, SecondsFormat, Utc};
use roxmltree::{Document, Node, ParsingOptions};

use super::SsoIdentity;
use super::saml_config::{SamlConfig, SamlUrls};
use super::xmldsig;

pub const SAML_NS: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
pub const PROTOCOL_NS: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const BEARER: &str = "urn:oasis:names:tc:SAML:2.0:cm:bearer";
const SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";
const POST_BINDING: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
/// How long a started sign-in may be answered (`REQUEST_TTL_MS`).
pub const REQUEST_TTL_MS: i64 = 10 * 60_000;
/// `acceptedClockSkewMs` (`SKEW_MS`).
pub const SKEW_MS: i64 = 60_000;
/// The longest `SAMLResponse` the consumer reads.
pub const RESPONSE_MAX: usize = 1_000_000;

const EMAIL_ATTRS: [&str; 5] = [
    "email",
    "mail",
    "emailaddress",
    "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress",
    "urn:oid:0.9.2342.19200300.100.1.3",
];
const GROUP_ATTRS: [&str; 2] = [
    "groups",
    "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups",
];
const FIRST_ATTRS: [&str; 5] = [
    "givenname",
    "firstname",
    "first_name",
    "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/givenname",
    "urn:oid:2.5.4.42",
];
const LAST_ATTRS: [&str; 6] = [
    "sn",
    "surname",
    "lastname",
    "last_name",
    "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/surname",
    "urn:oid:2.5.4.4",
];
const NAME_ATTRS: [&str; 3] = [
    "displayname",
    "name",
    "http://schemas.microsoft.com/identity/claims/displayname",
];

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn iso(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

// ---- Starting a sign-in ------------------------------------------------------------------------

/// A request id: `_` and 40 hex characters (`_${randomHex(20)}`), also the bind cookie's key.
pub fn new_request_id(random: &mut dyn FnMut(&mut [u8])) -> String {
    let mut bytes = [0u8; 20];
    random(&mut bytes);
    let mut out = String::from("_");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The `AuthnRequest` node-saml sends (unsigned, no `NameIDPolicy`, no `RequestedAuthnContext`).
pub fn authn_request_xml(
    urls: &SamlUrls,
    config: &SamlConfig,
    request_id: &str,
    now_ms: i64,
) -> String {
    format!(
        "<?xml version=\"1.0\"?><samlp:AuthnRequest xmlns:samlp=\"{PROTOCOL_NS}\" ID=\"{id}\" \
         Version=\"2.0\" IssueInstant=\"{instant}\" ProtocolBinding=\"{POST_BINDING}\" \
         AssertionConsumerServiceURL=\"{acs}\" Destination=\"{destination}\">\
         <saml:Issuer xmlns:saml=\"{SAML_NS}\">{issuer}</saml:Issuer></samlp:AuthnRequest>",
        id = escape_xml(request_id),
        instant = iso(now_ms),
        acs = escape_xml(&urls.acs_url),
        destination = escape_xml(&config.idp_sso_url),
        issuer = escape_xml(&urls.entity_id),
    )
}

/// The identity provider URL that starts an SP-initiated sign-in (HTTP-Redirect binding): the
/// request, raw-DEFLATEd and base64-encoded, as `SAMLRequest`, and the return path as `RelayState`.
/// The value to store with the request id is the request's `IssueInstant` (node-saml's).
pub fn start_url(
    urls: &SamlUrls,
    config: &SamlConfig,
    request_id: &str,
    relay_state: &str,
    now_ms: i64,
) -> Result<(String, String), String> {
    let xml = authn_request_xml(urls, config, request_id, now_ms);
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(xml.as_bytes())
        .map_err(|error| error.to_string())?;
    let deflated = encoder.finish().map_err(|error| error.to_string())?;
    let mut url = url::Url::parse(&config.idp_sso_url)
        .map_err(|_| "the identity provider's sign-in URL is not valid".to_owned())?;
    url.query_pairs_mut()
        .append_pair("SAMLRequest", &BASE64.encode(deflated))
        .append_pair("RelayState", relay_state);
    Ok((url.to_string(), iso(now_ms)))
}

/// The SP metadata (`generateServiceProviderMetadata(null, null)`): entity id, assertions wanted
/// signed, the HTTP-POST assertion consumer. No signing or encryption key is published.
pub fn metadata_xml(urls: &SamlUrls) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n\
         <EntityDescriptor xmlns=\"urn:oasis:names:tc:SAML:2.0:metadata\" \
         xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\" entityID=\"{entity}\" ID=\"{id}\">\n  \
         <SPSSODescriptor protocolSupportEnumeration=\"urn:oasis:names:tc:SAML:2.0:protocol\" \
         AuthnRequestsSigned=\"false\" WantAssertionsSigned=\"true\">\n    \
         <AssertionConsumerService index=\"1\" isDefault=\"true\" Binding=\"{POST_BINDING}\" \
         Location=\"{acs}\"/>\n  </SPSSODescriptor>\n</EntityDescriptor>",
        entity = escape_xml(&urls.entity_id),
        id = escape_xml(&metadata_id(&urls.entity_id)),
        acs = escape_xml(&urls.acs_url),
    )
}

/// A stable XML id for the metadata document (node-saml derives it from the entity id).
fn metadata_id(entity_id: &str) -> String {
    let cleaned: String = entity_id
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!("_{cleaned}")
}

// ---- The assertion consumer --------------------------------------------------------------------

/// The `InResponseTo` on the (unsigned) `Response` element, read only to match it against this
/// browser's requests before anything is checked (`responseInResponseTo`).
pub fn response_in_response_to(saml_response: &str) -> Option<String> {
    let xml = decode_response(saml_response).ok()?;
    let doc = parse(&xml).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "Response" {
        return None;
    }
    root.attribute("InResponseTo")
        .filter(|irt| !irt.is_empty() && irt.chars().count() <= 200 && !irt.contains('"'))
        .map(str::to_owned)
}

/// What a valid `SAMLResponse` vouches for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedResponse {
    pub identity: SsoIdentity,
    pub assertion_id: String,
    /// The bearer confirmations' `InResponseTo` (signed): the request this answers.
    pub signed_in_response_to: Option<String>,
    /// The `Response` element's `InResponseTo` (unsigned): only compared, never trusted.
    pub response_in_response_to: Option<String>,
    /// When the replay row may be pruned: the latest `NotOnOrAfter` (or now + 10 min) + skew.
    pub replay_expires_at_ms: i64,
}

fn decode_response(saml_response: &str) -> Result<String, String> {
    let compact: String = saml_response
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let bytes = BASE64
        .decode(compact)
        .map_err(|_| "the response is not base64".to_owned())?;
    String::from_utf8(bytes).map_err(|_| "the response XML could not be read".to_owned())
}

fn parse(xml: &str) -> Result<Document<'_>, String> {
    // No DTD (no entities, no external references), and a node budget for hostile input.
    Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
        },
    )
    .map_err(|_| "the response XML could not be read".to_owned())
}

fn saml_children<'a, 'input>(
    parent: Option<Node<'a, 'input>>,
    namespace: &'a str,
    local: &'a str,
) -> Vec<Node<'a, 'input>> {
    parent
        .map(|parent| {
            parent
                .children()
                .filter(|child| child.is_element() && child.has_tag_name((namespace, local)))
                .collect()
        })
        .unwrap_or_default()
}

fn first<'a, 'input>(
    parent: Option<Node<'a, 'input>>,
    namespace: &'a str,
    local: &'a str,
) -> Option<Node<'a, 'input>> {
    saml_children(parent, namespace, local).into_iter().next()
}

/// `(e?.textContent ?? "").trim()`.
fn text(node: Option<Node<'_, '_>>) -> String {
    node.map(|node| {
        node.descendants()
            .filter(|child| child.is_text())
            .filter_map(|child| child.text())
            .collect::<String>()
    })
    .unwrap_or_default()
    .trim()
    .to_owned()
}

/// An `xs:dateTime` in milliseconds (`Date.parse`).
fn date_ms(value: Option<&str>) -> Option<i64> {
    DateTime::parse_from_rfc3339(value?.trim())
        .ok()
        .map(|date| date.timestamp_millis())
}

/// node-saml's `checkTimestampsValidityError`.
fn check_times(
    now_ms: i64,
    not_before: Option<&str>,
    not_on_or_after: Option<&str>,
) -> Result<(), String> {
    if let Some(value) = not_before {
        let Some(start) = date_ms(Some(value)) else {
            return Err("the assertion's NotBefore is not a date".into());
        };
        if now_ms + SKEW_MS < start {
            return Err("node-saml: SAML assertion not yet valid".into());
        }
    }
    if let Some(value) = not_on_or_after {
        let Some(end) = date_ms(Some(value)) else {
            return Err("the assertion's NotOnOrAfter is not a date".into());
        };
        if now_ms - SKEW_MS >= end {
            return Err("node-saml: SAML assertion expired".into());
        }
    }
    Ok(())
}

/// `attrPicker`: attribute values by name, the exact configured name first, else the default
/// names case-insensitively.
struct Attributes {
    exact: BTreeMap<String, Vec<String>>,
    lower: BTreeMap<String, Vec<String>>,
}

impl Attributes {
    fn of(assertion: Node<'_, '_>) -> Self {
        let mut exact: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for statement in saml_children(Some(assertion), SAML_NS, "AttributeStatement") {
            for attribute in saml_children(Some(statement), SAML_NS, "Attribute") {
                let Some(name) = attribute.attribute("Name").filter(|name| !name.is_empty()) else {
                    continue;
                };
                let values: Vec<String> = saml_children(Some(attribute), SAML_NS, "AttributeValue")
                    .into_iter()
                    .map(|value| text(Some(value)))
                    .filter(|value| !value.is_empty())
                    .collect();
                if !exact.contains_key(name) {
                    order.push(name.to_owned());
                }
                exact.entry(name.to_owned()).or_default().extend(values);
            }
        }
        let mut lower: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in &order {
            lower
                .entry(name.to_lowercase())
                .or_default()
                .extend(exact[name].iter().cloned());
        }
        Self { exact, lower }
    }

    fn pick(&self, configured: Option<&str>, defaults: &[&str]) -> Vec<String> {
        if let Some(name) = configured.filter(|name| !name.is_empty()) {
            return self.exact.get(name).cloned().unwrap_or_default();
        }
        for name in defaults {
            if let Some(values) = self.lower.get(&name.to_lowercase())
                && !values.is_empty()
            {
                return values.clone();
            }
        }
        Vec::new()
    }
}

/// Validates a `SAMLResponse` posted to the ACS (node-saml's `validatePostResponseAsync` and the
/// checks `samlConsume` adds on the signed assertion), except the request store and the replay
/// table, which the route consults with the answer's `signed_in_response_to`,
/// `response_in_response_to` and `assertion_id`.
pub fn verify_response(
    config: &SamlConfig,
    urls: &SamlUrls,
    saml_response: &str,
    now_ms: i64,
) -> Result<VerifiedResponse, String> {
    let xml = decode_response(saml_response)?;
    let doc = parse(&xml)?;
    let response = doc.root_element();
    if !response.has_tag_name((PROTOCOL_NS, "Response")) {
        return Err("node-saml: the document is not a SAML Response".into());
    }
    let status = first(
        first(Some(response), PROTOCOL_NS, "Status"),
        PROTOCOL_NS,
        "StatusCode",
    )
    .and_then(|code| code.attribute("Value"))
    .unwrap_or("");
    if status != SUCCESS {
        return Err(format!(
            "node-saml: Invalid status code: {}",
            status.chars().take(200).collect::<String>()
        ));
    }
    let all_assertions = doc
        .descendants()
        .filter(|node| node.is_element() && node.has_tag_name((SAML_NS, "Assertion")))
        .count();
    let encrypted = doc
        .descendants()
        .filter(|node| node.is_element() && node.has_tag_name((SAML_NS, "EncryptedAssertion")))
        .count();
    if encrypted > 0 {
        return Err("node-saml: encrypted assertions are not supported (no decryption key)".into());
    }
    let direct = saml_children(Some(response), SAML_NS, "Assertion");
    let assertion = match (direct.as_slice(), all_assertions) {
        ([one], 1) => *one,
        (_, 0) => return Err("no assertion in the response".into()),
        _ => return Err("node-saml: Invalid signature: multiple assertions".into()),
    };

    // The signature, by one of the configured certificates.
    let keys: Vec<rsa::RsaPublicKey> = config
        .idp_certificates
        .iter()
        .filter_map(|certificate| xmldsig::certificate_rsa_key(certificate).ok())
        .collect();
    if keys.is_empty() {
        return Err("no configured certificate holds an RSA key".into());
    }
    match xmldsig::verify_enveloped(&doc, assertion, &keys) {
        Ok(true) => {}
        Ok(false) => {
            return Err("node-saml: Invalid signature (the assertion is not signed)".into());
        }
        Err(error) => return Err(format!("node-saml: Invalid signature: {error}")),
    }
    let Some(assertion_id) = assertion.attribute("ID").map(str::to_owned) else {
        return Err("the assertion has no ID".into());
    };

    // Time conditions.
    let conditions_list = saml_children(Some(assertion), SAML_NS, "Conditions");
    if conditions_list.len() > 1 {
        return Err("node-saml: Unable to process multiple conditions in SAML assertion".into());
    }
    let conditions = conditions_list.first().copied();
    if let Some(conditions) = conditions {
        check_times(
            now_ms,
            conditions.attribute("NotBefore"),
            conditions.attribute("NotOnOrAfter"),
        )?;
    }
    let subject = first(Some(assertion), SAML_NS, "Subject");
    let bearer: Vec<Option<Node<'_, '_>>> = saml_children(subject, SAML_NS, "SubjectConfirmation")
        .into_iter()
        .filter(|confirmation| confirmation.attribute("Method") == Some(BEARER))
        .map(|confirmation| first(Some(confirmation), SAML_NS, "SubjectConfirmationData"))
        .collect();
    if bearer.is_empty() || bearer.iter().any(Option::is_none) {
        return Err("the assertion has no bearer SubjectConfirmationData".into());
    }
    let data: Vec<Node<'_, '_>> = bearer.into_iter().flatten().collect();
    for confirmation in &data {
        check_times(
            now_ms,
            confirmation.attribute("NotBefore"),
            confirmation.attribute("NotOnOrAfter"),
        )?;
    }

    // `samlConsume`'s checks on the signed assertion.
    if let Some(destination) = response.attribute("Destination")
        && !destination.is_empty()
        && destination != urls.acs_url
    {
        return Err(format!(
            "Response Destination {} is not this connection's ACS URL",
            destination.chars().take(200).collect::<String>()
        ));
    }
    let issuer = text(first(Some(assertion), SAML_NS, "Issuer"));
    if issuer != config.idp_entity_id.trim() {
        return Err(format!(
            "assertion Issuer {} is not the configured IdP entity id",
            if issuer.is_empty() {
                "(none)".to_owned()
            } else {
                issuer.chars().take(200).collect()
            }
        ));
    }
    let audiences: Vec<String> = saml_children(conditions, SAML_NS, "AudienceRestriction")
        .into_iter()
        .flat_map(|restriction| saml_children(Some(restriction), SAML_NS, "Audience"))
        .map(|audience| text(Some(audience)))
        .collect();
    if !audiences.contains(&urls.entity_id) {
        return Err("the assertion has no AudienceRestriction for this connection".into());
    }
    if data
        .iter()
        .any(|confirmation| confirmation.attribute("Recipient") != Some(urls.acs_url.as_str()))
    {
        return Err("SubjectConfirmationData Recipient is not this connection's ACS URL".into());
    }
    let mut in_response_tos: Vec<Option<String>> = Vec::new();
    for confirmation in &data {
        let irt = confirmation
            .attribute("InResponseTo")
            .filter(|irt| !irt.is_empty())
            .map(str::to_owned);
        if !in_response_tos.contains(&irt) {
            in_response_tos.push(irt);
        }
    }
    if in_response_tos.len() > 1 {
        return Err("the bearer confirmations disagree on InResponseTo".into());
    }
    let signed_in_response_to = in_response_tos.into_iter().next().flatten();
    let response_in_response_to = response
        .attribute("InResponseTo")
        .filter(|irt| !irt.is_empty())
        .map(str::to_owned);
    // node-saml: a Response InResponseTo that the signed confirmation contradicts.
    if let (Some(signed), Some(unsigned)) = (&signed_in_response_to, &response_in_response_to)
        && signed != unsigned
    {
        return Err("InResponseTo does not match a sign-in started here".into());
    }

    let ends: Vec<i64> = std::iter::once(conditions.and_then(|c| c.attribute("NotOnOrAfter")))
        .chain(data.iter().map(|d| d.attribute("NotOnOrAfter")))
        .filter_map(date_ms)
        .collect();
    let replay_expires_at_ms = ends
        .iter()
        .copied()
        .max()
        .unwrap_or(now_ms + REQUEST_TTL_MS)
        + SKEW_MS;

    let attributes = Attributes::of(assertion);
    let name_id = text(first(subject, SAML_NS, "NameID"));
    let email_source = attributes
        .pick(config.email_attribute.as_deref(), &EMAIL_ATTRS)
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            if super::is_email(&name_id) {
                name_id.clone()
            } else {
                String::new()
            }
        });
    let email = email_source.trim().to_lowercase();
    if !super::is_email(&email) {
        return Err("the assertion has no email address (attribute or NameID)".into());
    }
    let groups = attributes.pick(config.groups_attribute.as_deref(), &GROUP_ATTRS);
    let first_name = attributes
        .pick(config.first_name_attribute.as_deref(), &FIRST_ATTRS)
        .into_iter()
        .next()
        .unwrap_or_default();
    let last_name = attributes
        .pick(config.last_name_attribute.as_deref(), &LAST_ATTRS)
        .into_iter()
        .next()
        .unwrap_or_default();
    let joined = [first_name, last_name]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let name = if joined.is_empty() {
        attributes.pick(None, &NAME_ATTRS).into_iter().next()
    } else {
        Some(joined)
    }
    .filter(|name| !name.is_empty())
    .map(|name| name.encode_utf16().take(100).collect::<Vec<u16>>())
    .map(|units| String::from_utf16_lossy(&units));
    Ok(VerifiedResponse {
        identity: SsoIdentity {
            email,
            name,
            groups,
        },
        assertion_id,
        signed_in_response_to,
        response_in_response_to,
        replay_expires_at_ms,
    })
}
