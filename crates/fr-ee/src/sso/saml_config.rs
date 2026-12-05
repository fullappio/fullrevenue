//! SAML 2.0 connection settings (`ee/server/sso/saml.ts`): certificate normalization, identity
//! provider metadata parsing and the stored `saml` object of an `ee_sso_connections` row.
//!
//! The sign-in half (the `AuthnRequest`, the metadata and the assertion consumer) is
//! [`super::saml`].
//!
//! Spec: `prd/enterprise/PRD.md` §5.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use url::Url;

use super::oidc::ConfigError;

/// `metadata_xml`'s longest accepted document (`z.string().max(500_000)`).
pub const METADATA_MAX: usize = 500_000;
/// One certificate entry's longest accepted text (`z.string().max(20_000)`).
pub const CERTIFICATE_MAX: usize = 20_000;

const MD_NS: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const DS_NS: &str = "http://www.w3.org/2000/09/xmldsig#";
const REDIRECT_BINDING: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";

/// The stored `saml` object of an `ee_sso_connections` row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamlConfig {
    pub idp_entity_id: String,
    pub idp_sso_url: String,
    pub idp_certificates: Vec<String>,
    #[serde(default)]
    pub allow_idp_initiated: bool,
    #[serde(default)]
    pub email_attribute: Option<String>,
    #[serde(default)]
    pub first_name_attribute: Option<String>,
    #[serde(default)]
    pub last_name_attribute: Option<String>,
    #[serde(default)]
    pub groups_attribute: Option<String>,
}

/// What an admin sent for the `saml` object (`None` keeps the previous value; `Some(None)` clears a
/// nullable attribute).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SamlConfigPatch {
    pub metadata_xml: Option<String>,
    pub idp_entity_id: Option<String>,
    pub idp_sso_url: Option<String>,
    pub idp_certificates: Option<Vec<String>>,
    pub allow_idp_initiated: Option<bool>,
    pub email_attribute: Option<Option<String>>,
    pub first_name_attribute: Option<Option<String>>,
    pub last_name_attribute: Option<Option<String>>,
    pub groups_attribute: Option<Option<String>>,
}

/// The SP details the dashboard shows for a SAML connection (`samlUrls`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamlUrls {
    pub entity_id: String,
    pub acs_url: String,
    pub metadata_url: String,
    pub start_url: String,
}

pub fn saml_urls(base: &str, id: &str) -> SamlUrls {
    SamlUrls {
        entity_id: format!("{base}/sso/saml/{id}/metadata"),
        acs_url: format!("{base}/sso/saml/{id}/acs"),
        metadata_url: format!("{base}/sso/saml/{id}/metadata"),
        start_url: format!("{base}/sso/connections/{id}/start"),
    }
}

/// A refused certificate or metadata document, with the text that follows the field name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SamlError {
    #[error("Enter one certificate per entry.")]
    OneCertificatePerEntry,
    #[error("is not a PEM or base64 X.509 certificate.")]
    NotACertificate,
    #[error("is not valid base64.")]
    BadBase64,
    #[error("is not an X.509 certificate.")]
    BadDer,
    #[error("The XML could not be read: {0}")]
    Xml(String),
    #[error("The XML has no root element.")]
    NoRoot,
    #[error("The metadata has no EntityDescriptor with an IDPSSODescriptor.")]
    NoEntity,
    #[error("The metadata has no SingleSignOnService with the HTTP-Redirect binding.")]
    NoSsoService,
    #[error("The metadata has no signing certificate.")]
    NoCertificate,
}

/// Reads one DER length at `index`; the length and the offset of the contents.
fn der_len(bytes: &[u8], index: usize) -> Option<(usize, usize)> {
    let first = *bytes.get(index)?;
    if first < 0x80 {
        return Some((usize::from(first), index + 1));
    }
    let count = usize::from(first & 0x7f);
    if !(1..=4).contains(&count) {
        return None;
    }
    let mut len = 0usize;
    for step in 1..=count {
        let value = usize::from(*bytes.get(index + step)?);
        len = len.checked_mul(256)?.checked_add(value)?;
    }
    Some((len, index + 1 + count))
}

/// The outer shape of an X.509 certificate: SEQUENCE { SEQUENCE tbsCertificate, SEQUENCE algorithm,
/// BIT STRING } — the check the TypeScript makes when the runtime has no `X509Certificate` (Cloudflare
/// Workers), which is the runtime this port targets.
fn looks_like_certificate(der: &[u8]) -> bool {
    if der.first() != Some(&0x30) {
        return false;
    }
    let Some((outer_len, outer_start)) = der_len(der, 1) else {
        return false;
    };
    if outer_start.checked_add(outer_len) != Some(der.len()) {
        return false;
    }
    let mut index = outer_start;
    for tag in [0x30u8, 0x30, 0x03] {
        if der.get(index) != Some(&tag) {
            return false;
        }
        let Some((len, start)) = der_len(der, index + 1) else {
            return false;
        };
        index = start.saturating_add(len);
    }
    index == der.len()
}

fn valid_base64_text(body: &str) -> bool {
    let trimmed = body.trim_end_matches('=');
    let padding = body.len() - trimmed.len();
    if padding > 2 || trimmed.is_empty() {
        return false;
    }
    trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
}

/// A certificate given as PEM or base64 DER, returned as PEM (`normalizeCertificate`).
pub fn normalize_certificate(input: &str) -> Result<String, SamlError> {
    let blocks = input.matches("-----BEGIN CERTIFICATE-----").count();
    if blocks > 1 {
        return Err(SamlError::OneCertificatePerEntry);
    }
    let body: String = input
        .replace("-----BEGIN CERTIFICATE-----", "")
        .replace("-----END CERTIFICATE-----", "")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if body.is_empty() || !valid_base64_text(&body) || body.len() > CERTIFICATE_MAX {
        return Err(SamlError::NotACertificate);
    }
    let der = BASE64_STANDARD
        .decode(body.as_bytes())
        .map_err(|_| SamlError::BadBase64)?;
    if !looks_like_certificate(&der) {
        return Err(SamlError::BadDer);
    }
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).expect("base64 is ASCII"))
        .collect();
    Ok(format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
        lines.join("\n")
    ))
}

fn children<'a, 'input>(
    parent: Node<'a, 'input>,
    namespace: &str,
    local: &str,
) -> Vec<Node<'a, 'input>> {
    parent
        .children()
        .filter(|child| {
            child.is_element()
                && child.tag_name().namespace() == Some(namespace)
                && child.tag_name().name() == local
        })
        .collect()
}

fn first<'a, 'input>(
    parent: Node<'a, 'input>,
    namespace: &str,
    local: &str,
) -> Option<Node<'a, 'input>> {
    children(parent, namespace, local).into_iter().next()
}

fn text(node: Option<Node<'_, '_>>) -> String {
    node.map(|node| node.text().unwrap_or("").trim().to_owned())
        .unwrap_or_default()
}

/// Reads an identity provider's metadata: entity id, HTTP-Redirect sign-in URL and signing
/// certificates (`parseIdpMetadata`).
pub fn parse_idp_metadata(xml: &str) -> Result<(String, String, Vec<String>), SamlError> {
    let document = Document::parse(xml).map_err(|error| SamlError::Xml(error.to_string()))?;
    let root = document.root_element();
    let entities: Vec<Node<'_, '_>> = if root.tag_name().name() == "EntityDescriptor" {
        vec![root]
    } else {
        document
            .descendants()
            .filter(|node| {
                node.is_element()
                    && node.tag_name().namespace() == Some(MD_NS)
                    && node.tag_name().name() == "EntityDescriptor"
            })
            .collect()
    };
    let Some(entity) = entities
        .into_iter()
        .find(|entity| first(*entity, MD_NS, "IDPSSODescriptor").is_some())
    else {
        return Err(SamlError::NoEntity);
    };
    let idp = first(entity, MD_NS, "IDPSSODescriptor").ok_or(SamlError::NoEntity)?;
    let sso = children(idp, MD_NS, "SingleSignOnService")
        .into_iter()
        .find(|service| service.attribute("Binding") == Some(REDIRECT_BINDING));
    let Some(location) = sso
        .and_then(|service| service.attribute("Location"))
        .filter(|location| !location.is_empty())
    else {
        return Err(SamlError::NoSsoService);
    };
    let mut certificates: Vec<String> = Vec::new();
    for descriptor in children(idp, MD_NS, "KeyDescriptor") {
        let usage = descriptor.attribute("use");
        if usage.is_some_and(|usage| usage != "signing") {
            continue;
        }
        for key_info in children(descriptor, DS_NS, "KeyInfo") {
            for data in children(key_info, DS_NS, "X509Data") {
                for certificate in children(data, DS_NS, "X509Certificate") {
                    let pem = normalize_certificate(&text(Some(certificate)))?;
                    if !certificates.contains(&pem) {
                        certificates.push(pem);
                    }
                }
            }
        }
    }
    if certificates.is_empty() {
        return Err(SamlError::NoCertificate);
    }
    Ok((
        entity.attribute("entityID").unwrap_or("").to_owned(),
        location.to_owned(),
        certificates,
    ))
}

fn trimmed(value: &str) -> String {
    value.trim().to_owned()
}

fn attribute(value: &Option<Option<String>>, previous: Option<&String>) -> Option<String> {
    match value {
        Some(None) => None,
        Some(Some(text)) => {
            let text = trimmed(text);
            (!text.is_empty()).then_some(text)
        }
        None => previous.cloned(),
    }
}

/// `samlConfigFrom`: merges a patch into the previous config, reads `metadata_xml` when sent, checks
/// every certificate, and refuses a config the sign-in could not use.
pub fn merge_saml_config(
    previous: Option<&SamlConfig>,
    patch: &SamlConfigPatch,
    cloud: bool,
) -> Result<SamlConfig, ConfigError> {
    let mut config = previous.cloned().unwrap_or_default();
    if let Some(xml) = patch.metadata_xml.as_deref().filter(|xml| !xml.is_empty()) {
        let (entity_id, sso_url, certificates) = parse_idp_metadata(xml)
            .map_err(|error| ConfigError::for_field("saml.metadata_xml", error.to_string()))?;
        config.idp_entity_id = entity_id;
        config.idp_sso_url = sso_url;
        config.idp_certificates = certificates;
    }
    if let Some(entity_id) = &patch.idp_entity_id {
        let entity_id = trimmed(entity_id);
        config.idp_entity_id = if entity_id.is_empty() {
            String::new()
        } else {
            entity_id
        };
    }
    if let Some(sso_url) = &patch.idp_sso_url {
        let sso_url = trimmed(sso_url);
        config.idp_sso_url = if sso_url.is_empty() {
            String::new()
        } else {
            sso_url
        };
    }
    if let Some(certificates) = &patch.idp_certificates {
        let mut normalized = Vec::with_capacity(certificates.len());
        for (index, certificate) in certificates.iter().enumerate() {
            let pem = normalize_certificate(certificate).map_err(|error| {
                ConfigError::for_field(
                    "saml.idp_certificates",
                    format!("saml.idp_certificates[{index}] {error}"),
                )
            })?;
            normalized.push(pem);
        }
        config.idp_certificates = normalized;
    }
    if let Some(allow) = patch.allow_idp_initiated {
        config.allow_idp_initiated = allow;
    }
    config.email_attribute = attribute(&patch.email_attribute, config.email_attribute.as_ref());
    config.first_name_attribute = attribute(
        &patch.first_name_attribute,
        config.first_name_attribute.as_ref(),
    );
    config.last_name_attribute = attribute(
        &patch.last_name_attribute,
        config.last_name_attribute.as_ref(),
    );
    config.groups_attribute = attribute(&patch.groups_attribute, config.groups_attribute.as_ref());
    if config.idp_entity_id.is_empty() {
        return Err(ConfigError::for_field(
            "saml.idp_entity_id",
            "saml.idp_entity_id is required (or saml.metadata_xml).",
        ));
    }
    if config.idp_sso_url.is_empty() {
        return Err(ConfigError::for_field(
            "saml.idp_sso_url",
            "saml.idp_sso_url is required (or saml.metadata_xml).",
        ));
    }
    let parsed = Url::parse(&config.idp_sso_url).ok();
    let scheme = parsed.as_ref().map(Url::scheme);
    if !matches!(scheme, Some("https") | Some("http")) || (cloud && scheme != Some("https")) {
        return Err(ConfigError::for_field(
            "saml.idp_sso_url",
            "saml.idp_sso_url must be an https URL.",
        ));
    }
    if config.idp_certificates.is_empty() {
        return Err(ConfigError::for_field(
            "saml.idp_certificates",
            "saml.idp_certificates needs at least one certificate (or saml.metadata_xml).",
        ));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real certificate body `ee/test/saml-idp.ts` signs with, kept as base64 text so the fixture
    /// stays readable.
    const CERT_BODY: &str = include_str!("../../tests/fixtures/idp-certificate.txt");

    fn certificate() -> String {
        CERT_BODY.trim().to_owned()
    }

    fn metadata(cert: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:ds="http://www.w3.org/2000/09/xmldsig#" entityID="https://idp.example.test/metadata">
<md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
<md:KeyDescriptor use="signing"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor>
<md:KeyDescriptor use="encryption"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>bm90IGEgY2VydA==</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor>
<md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST" Location="https://idp.example.test/post"/>
<md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.test/sso"/>
</md:IDPSSODescriptor></md:EntityDescriptor>"#
        )
    }

    #[test]
    fn a_pem_certificate_is_normalized_to_64_character_lines() {
        let pem = normalize_certificate(&certificate()).expect("valid certificate");
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n"));
        assert!(pem.ends_with("\n-----END CERTIFICATE-----"));
        let body = pem
            .trim_start_matches("-----BEGIN CERTIFICATE-----\n")
            .trim_end_matches("\n-----END CERTIFICATE-----");
        for line in body.lines() {
            assert!(line.len() <= 64, "{line}");
        }
        assert_eq!(
            body.replace('\n', ""),
            certificate().replace(char::is_whitespace, "")
        );
        // A PEM input reads back to the same document.
        assert_eq!(normalize_certificate(&pem).unwrap(), pem);
    }

    #[test]
    fn bad_certificates_are_refused_with_the_typescript_messages() {
        for (input, message) in [
            ("abc!", "is not a PEM or base64 X.509 certificate."),
            ("not a certificate", "is not valid base64."),
            ("bm90IGEgY2VydA==", "is not an X.509 certificate."),
            (
                "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA\n-----END CERTIFICATE-----",
                "is not an X.509 certificate.",
            ),
        ] {
            let error = normalize_certificate(input).expect_err(input);
            assert_eq!(error.to_string(), message, "{input}");
        }
        let two = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
            certificate(),
            certificate()
        );
        assert_eq!(
            normalize_certificate(&two).unwrap_err().to_string(),
            "Enter one certificate per entry."
        );
    }

    #[test]
    fn metadata_reads_the_redirect_binding_and_signing_certificate() {
        let (entity_id, sso_url, certificates) =
            parse_idp_metadata(&metadata(&certificate())).expect("metadata");
        assert_eq!(entity_id, "https://idp.example.test/metadata");
        assert_eq!(sso_url, "https://idp.example.test/sso");
        assert_eq!(certificates.len(), 1);
        // The encryption certificate (`bm90IGEgY2VydA==`) is skipped, not refused.
        assert!(certificates[0].contains("BEGIN CERTIFICATE"));
        assert_eq!(
            parse_idp_metadata("<nope")
                .unwrap_err()
                .to_string()
                .split(':')
                .next()
                .unwrap(),
            "The XML could not be read"
        );
        assert_eq!(
            parse_idp_metadata("<root/>").unwrap_err().to_string(),
            "The metadata has no EntityDescriptor with an IDPSSODescriptor."
        );
    }

    #[test]
    fn merging_requires_entity_url_and_certificate() {
        let empty = merge_saml_config(None, &SamlConfigPatch::default(), true).unwrap_err();
        assert_eq!(empty.field, "saml.idp_entity_id");
        assert_eq!(
            empty.message,
            "saml.idp_entity_id is required (or saml.metadata_xml)."
        );

        let from_metadata = SamlConfigPatch {
            metadata_xml: Some(metadata(&certificate())),
            ..SamlConfigPatch::default()
        };
        let merged = merge_saml_config(None, &from_metadata, true).unwrap();
        assert_eq!(merged.idp_entity_id, "https://idp.example.test/metadata");
        assert!(!merged.allow_idp_initiated);
        assert_eq!(merged.idp_certificates.len(), 1);

        let http = SamlConfigPatch {
            idp_entity_id: Some(" https://idp.example.test ".into()),
            idp_sso_url: Some("http://idp.example.test/sso".into()),
            idp_certificates: Some(vec![certificate()]),
            ..SamlConfigPatch::default()
        };
        assert_eq!(
            merge_saml_config(None, &http, true).unwrap_err().message,
            "saml.idp_sso_url must be an https URL."
        );
        // A self-hosted server accepts plain http.
        assert!(
            merge_saml_config(None, &http, false)
                .unwrap()
                .idp_entity_id
                .starts_with("https://idp.example.test")
        );

        let no_certificate = SamlConfigPatch {
            idp_entity_id: Some("https://idp.example.test".into()),
            idp_sso_url: Some("https://idp.example.test/sso".into()),
            ..SamlConfigPatch::default()
        };
        assert_eq!(
            merge_saml_config(None, &no_certificate, true)
                .unwrap_err()
                .field,
            "saml.idp_certificates"
        );
    }

    #[test]
    fn a_patch_keeps_previous_values_and_can_clear_attributes() {
        let previous = merge_saml_config(
            None,
            &SamlConfigPatch {
                idp_entity_id: Some("https://idp.example.test".into()),
                idp_sso_url: Some("https://idp.example.test/sso".into()),
                idp_certificates: Some(vec![certificate()]),
                email_attribute: Some(Some("mail".into())),
                groups_attribute: Some(Some("groups".into())),
                ..SamlConfigPatch::default()
            },
            true,
        )
        .unwrap();
        let merged = merge_saml_config(
            Some(&previous),
            &SamlConfigPatch {
                groups_attribute: Some(None),
                allow_idp_initiated: Some(true),
                ..SamlConfigPatch::default()
            },
            true,
        )
        .unwrap();
        assert_eq!(merged.email_attribute.as_deref(), Some("mail"));
        assert_eq!(merged.groups_attribute, None);
        assert!(merged.allow_idp_initiated);
        assert_eq!(merged.idp_entity_id, previous.idp_entity_id);
        assert_eq!(merged.idp_certificates, previous.idp_certificates);
    }

    #[test]
    fn sp_urls_are_the_documented_four() {
        let urls = saml_urls("https://dash.example.com", "ssoc_1");
        assert_eq!(
            urls.entity_id,
            "https://dash.example.com/sso/saml/ssoc_1/metadata"
        );
        assert_eq!(urls.acs_url, "https://dash.example.com/sso/saml/ssoc_1/acs");
        assert_eq!(
            urls.start_url,
            "https://dash.example.com/sso/connections/ssoc_1/start"
        );
    }
}
