//! A test SAML identity provider shared by `fr-ee`'s and `fr-api`'s tests: an RSA key and a
//! self-signed X.509 certificate generated at run time, and IdP-shaped responses whose assertion is
//! signed (enveloped, exclusive c14n, RSA-SHA256) with the library's own canonicalization, which
//! `saml.rs` checks against signatures made by SimpleSAMLphp.

#![allow(dead_code)]

use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use fr_ee::sso::saml_config::{SamlUrls, normalize_certificate};
use fr_ee::sso::xmldsig;
use roxmltree::Document;
use rsa::RsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::EncodePublicKey as _;
use rsa::signature::{SignatureEncoding as _, Signer as _};
use sha2::{Digest as _, Sha256};

pub fn idp_key() -> &'static RsaPrivateKey {
    static KEY: OnceLock<RsaPrivateKey> = OnceLock::new();
    KEY.get_or_init(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("RSA test key"))
}

pub fn other_key() -> &'static RsaPrivateKey {
    static KEY: OnceLock<RsaPrivateKey> = OnceLock::new();
    KEY.get_or_init(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("RSA test key"))
}

pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len
            .to_be_bytes()
            .into_iter()
            .skip_while(|byte| *byte == 0)
            .collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend_from_slice(content);
    out
}

pub fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

/// A self-signed X.509 certificate for `key` (CN=FullRevenue test IdP), as PEM.
pub fn certificate(key: &RsaPrivateKey) -> String {
    let algorithm = seq(&[
        tlv(
            0x06,
            &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b],
        ),
        tlv(0x05, &[]),
    ]);
    let name = seq(&[tlv(
        0x31,
        &seq(&[
            tlv(0x06, &[0x55, 0x04, 0x03]),
            tlv(0x0c, b"FullRevenue test IdP"),
        ]),
    )]);
    let spki = key
        .to_public_key()
        .to_public_key_der()
        .expect("SPKI")
        .as_bytes()
        .to_vec();
    let tbs = seq(&[
        tlv(0xa0, &tlv(0x02, &[2])),
        tlv(0x02, &[1]),
        algorithm.clone(),
        name.clone(),
        seq(&[tlv(0x17, b"260101000000Z"), tlv(0x17, b"360101000000Z")]),
        name,
        spki,
    ]);
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(&tbs).to_vec();
    let mut bits = vec![0u8];
    bits.extend(signature);
    let der = seq(&[tbs, algorithm, tlv(0x03, &bits)]);
    normalize_certificate(&BASE64.encode(der)).expect("a certificate the config accepts")
}

pub fn iso(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The parts of an IdP-shaped response a test changes.
#[derive(Clone)]
pub struct Shape {
    pub response_irt: Option<String>,
    pub subject_irt: Option<String>,
    pub destination: Option<String>,
    pub issuer: String,
    pub audience: String,
    pub recipient: String,
    pub not_before: i64,
    pub not_on_or_after: i64,
    pub status: String,
    pub name_id: String,
    pub attributes: String,
    pub assertion_id: String,
    pub now_ms: i64,
}

impl Shape {
    /// A valid response for the SP `urls` from the IdP `issuer`, issued at `now_ms`.
    pub fn new(urls: &SamlUrls, issuer: &str, now_ms: i64) -> Self {
        Self {
            response_irt: Some("_req1".to_owned()),
            subject_irt: Some("_req1".to_owned()),
            destination: Some(urls.acs_url.clone()),
            issuer: issuer.to_owned(),
            audience: urls.entity_id.clone(),
            recipient: urls.acs_url.clone(),
            not_before: now_ms - 60_000,
            not_on_or_after: now_ms + 300_000,
            status: "urn:oasis:names:tc:SAML:2.0:status:Success".to_owned(),
            name_id: "olivia@acme.test".to_owned(),
            attributes: r#"<saml:AttributeStatement><saml:Attribute Name="http://schemas.xmlsoap.org/ws/2005/05/identity/claims/givenname"><saml:AttributeValue>Olivia</saml:AttributeValue></saml:Attribute><saml:Attribute Name="SN"><saml:AttributeValue>Martin</saml:AttributeValue></saml:Attribute><saml:Attribute Name="groups"><saml:AttributeValue>admins</saml:AttributeValue><saml:AttributeValue>billing</saml:AttributeValue></saml:Attribute></saml:AttributeStatement>"#.to_owned(),
            assertion_id: "_a1b2c3".to_owned(),
            now_ms,
        }
    }
}

pub fn assertion_xml(shape: &Shape, signature: &str) -> String {
    let irt = shape
        .subject_irt
        .as_ref()
        .map(|irt| format!(" InResponseTo=\"{irt}\""))
        .unwrap_or_default();
    format!(
        r#"<saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" ID="{id}" Version="2.0" IssueInstant="{now}"><saml:Issuer>{issuer}</saml:Issuer>{signature}<saml:Subject><saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">{name_id}</saml:NameID><saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><saml:SubjectConfirmationData NotOnOrAfter="{end}" Recipient="{recipient}"{irt}/></saml:SubjectConfirmation></saml:Subject><saml:Conditions NotBefore="{start}" NotOnOrAfter="{end}"><saml:AudienceRestriction><saml:Audience>{audience}</saml:Audience></saml:AudienceRestriction></saml:Conditions><saml:AuthnStatement AuthnInstant="{now}"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>{attributes}</saml:Assertion>"#,
        id = shape.assertion_id,
        now = iso(shape.now_ms),
        issuer = shape.issuer,
        name_id = shape.name_id,
        end = iso(shape.not_on_or_after),
        start = iso(shape.not_before),
        recipient = shape.recipient,
        audience = shape.audience,
        attributes = shape.attributes,
    )
}

pub fn response_xml(shape: &Shape, assertion: &str) -> String {
    let irt = shape
        .response_irt
        .as_ref()
        .map(|irt| format!(" InResponseTo=\"{irt}\""))
        .unwrap_or_default();
    let destination = shape
        .destination
        .as_ref()
        .map(|d| format!(" Destination=\"{d}\""))
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="_resp1" Version="2.0" IssueInstant="{now}"{destination}{irt}><saml:Issuer xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion">{issuer}</saml:Issuer><samlp:Status><samlp:StatusCode Value="{status}"/></samlp:Status>{assertion}</samlp:Response>"#,
        now = iso(shape.now_ms),
        issuer = shape.issuer,
        status = shape.status,
    )
}

pub const SIGNATURE_TEMPLATE: &str = r##"<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><ds:Reference URI="#ASSERTION_ID"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs"/></ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>DIGEST_VALUE</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>SIGNATURE_VALUE</ds:SignatureValue><ds:KeyInfo><ds:X509Data><ds:X509Certificate>CERT</ds:X509Certificate></ds:X509Data></ds:KeyInfo></ds:Signature>"##;

pub fn find<'a, 'input>(
    doc: &'a Document<'input>,
    local: &str,
    id: Option<&str>,
) -> roxmltree::Node<'a, 'input> {
    doc.descendants()
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == local
                && id.is_none_or(|id| node.attribute("ID") == Some(id))
        })
        .unwrap_or_else(|| panic!("no {local}"))
}

/// Signs the assertion `assertion_id` inside `document` (which holds `SIGNATURE_TEMPLATE` in it)
/// with `key`: the digest of the canonical assertion, then the signature of the canonical
/// `SignedInfo`.
pub fn sign_in_place(document: &str, assertion_id: &str, key: &RsaPrivateKey) -> String {
    let document = document.replace("ASSERTION_ID", assertion_id);
    let digest = {
        let doc = Document::parse(&document).unwrap();
        let assertion = find(&doc, "Assertion", Some(assertion_id));
        let signature = assertion
            .children()
            .find(|child| child.tag_name().name() == "Signature")
            .unwrap();
        let canonical = xmldsig::exclusive_c14n(
            doc.input_text(),
            assertion,
            Some(signature),
            &["xs".to_owned()],
        );
        BASE64.encode(Sha256::digest(canonical.as_bytes()))
    };
    let document = document.replacen("DIGEST_VALUE", &digest, 1);
    let signature = {
        let doc = Document::parse(&document).unwrap();
        let signed_info = find(&doc, "SignedInfo", None);
        let canonical = xmldsig::exclusive_c14n(doc.input_text(), signed_info, None, &[]);
        BASE64.encode(
            SigningKey::<Sha256>::new(key.clone())
                .sign(canonical.as_bytes())
                .to_vec(),
        )
    };
    document.replacen("SIGNATURE_VALUE", &signature, 1)
}

pub fn signed_response(shape: &Shape) -> String {
    let cert_body: String = certificate(idp_key())
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let template = SIGNATURE_TEMPLATE.replace("CERT", &cert_body);
    let xml = response_xml(shape, &assertion_xml(shape, &template));
    sign_in_place(&xml, &shape.assertion_id, idp_key())
}
