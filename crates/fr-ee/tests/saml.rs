//! SAML sign-in (`ee/server/sso/saml.ts` and the node-saml checks it relies on): signature
//! verification against responses signed by real identity providers (python3-saml's fixtures, see
//! `fixtures/saml/NOTICE.md`), and a test identity provider generated here (an RSA key and a
//! self-signed X.509 certificate) that signs IdP-shaped responses, so every refusal is exercised:
//! tampered content, a forged signature, signature wrapping, duplicate ids, a foreign key, time
//! conditions, audience, recipient, issuer, destination, status, DTDs and encrypted assertions.

use std::io::Read as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use fr_ee::sso::saml::{self, VerifiedResponse};
use fr_ee::sso::saml_config::{SamlConfig, SamlUrls, normalize_certificate, saml_urls};
use fr_ee::sso::xmldsig;
use roxmltree::Document;

const BASE: &str = "https://up.example.test";
const CONNECTION: &str = "ssoc_test";
const IDP: &str = "https://idp.example.test/metadata";
/// 2026-12-04T12:00:00Z.
const NOW_MS: i64 = 1_796_385_600_000;

mod saml_idp;

use saml_idp::{
    SIGNATURE_TEMPLATE, Shape, assertion_xml, certificate, find, idp_key, other_key, response_xml,
    sign_in_place, signed_response,
};

fn urls() -> SamlUrls {
    saml_urls(BASE, CONNECTION)
}

fn config() -> SamlConfig {
    SamlConfig {
        idp_entity_id: IDP.to_owned(),
        idp_sso_url: "https://idp.example.test/sso?tenant=1".to_owned(),
        idp_certificates: vec![certificate(idp_key())],
        allow_idp_initiated: false,
        email_attribute: None,
        first_name_attribute: None,
        last_name_attribute: None,
        groups_attribute: None,
    }
}

impl Default for Shape {
    fn default() -> Self {
        Shape::new(&urls(), IDP, NOW_MS)
    }
}

fn b64(xml: &str) -> String {
    BASE64.encode(xml.as_bytes())
}

fn verify(xml: &str) -> Result<VerifiedResponse, String> {
    saml::verify_response(&config(), &urls(), &b64(xml), NOW_MS)
}

fn refused(xml: &str, reason: &str) {
    let error = verify(xml).expect_err("refused");
    assert!(
        error.contains(reason),
        "{error:?} does not contain {reason:?}"
    );
}

// ---- Signatures made by other implementations -------------------------------------------------

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/saml/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture")
}

/// The certificate the identity provider put in the signature's `KeyInfo` (the signer's own).
fn embedded_certificate(doc: &Document<'_>, signed: roxmltree::Node<'_, '_>) -> rsa::RsaPublicKey {
    let _ = doc;
    let text: String = signed
        .descendants()
        .find(|node| node.tag_name().name() == "X509Certificate")
        .and_then(|node| node.text())
        .unwrap()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    xmldsig::certificate_rsa_key(&text).expect("the IdP's RSA key")
}

fn verify_fixture_assertion(xml: &str) -> Result<bool, xmldsig::SignatureError> {
    let doc = Document::parse(xml).unwrap();
    let assertion = doc
        .descendants()
        .find(|node| {
            node.tag_name().name() == "Assertion"
                && node.tag_name().namespace() == Some(saml::SAML_NS)
        })
        .unwrap();
    let key = embedded_certificate(&doc, assertion);
    xmldsig::verify_enveloped(&doc, assertion, &[key])
}

/// Verifies every signature of a fixture on the element that holds it, with the certificate the
/// identity provider embedded.
fn verify_fixture_signatures(xml: &str) -> Vec<(String, Result<bool, xmldsig::SignatureError>)> {
    let doc = Document::parse(xml).unwrap();
    doc.descendants()
        .filter(|node| node.has_tag_name((xmldsig::DS_NS, "Signature")))
        .map(|signature| {
            let signed = signature.parent_element().unwrap();
            let key = embedded_certificate(&doc, signature);
            (
                signed.tag_name().name().to_owned(),
                xmldsig::verify_enveloped(&doc, signed, &[key]),
            )
        })
        .collect()
}

#[test]
fn verifies_signatures_made_by_simplesamlphp() {
    // RSA-SHA1 over a prefixed assertion that declares xs/xsi without using them on itself.
    assert_eq!(
        verify_fixture_assertion(&fixture("signed_assertion_response.xml")),
        Ok(true)
    );
    // Response-level signatures cover the whole response, the signed assertion and its own
    // signature included: every namespace rule of exclusive c14n is exercised.
    for (name, signed) in [
        ("double_signed_response.xml", vec!["Response", "Assertion"]),
        ("valid_response.xml", vec!["Response", "Assertion"]),
        ("signed_message_response2.xml", vec!["Response"]),
    ] {
        let results = verify_fixture_signatures(&fixture(name));
        assert_eq!(
            results
                .iter()
                .map(|(element, _)| element.as_str())
                .collect::<Vec<_>>(),
            signed,
            "{name}"
        );
        for (element, result) in results {
            assert_eq!(result, Ok(true), "{name} {element}");
        }
    }
}

#[test]
fn a_changed_character_in_a_fixture_breaks_its_digest() {
    for name in ["signed_assertion_response.xml", "valid_response.xml"] {
        let xml = fixture(name);
        let doc = Document::parse(&xml).unwrap();
        let name_id = doc
            .descendants()
            .find(|node| node.tag_name().name() == "NameID")
            .and_then(|node| node.text())
            .unwrap()
            .to_owned();
        let tampered = xml.replacen(&name_id, &format!("x{name_id}"), 1);
        let error = verify_fixture_assertion(&tampered).expect_err(name);
        assert!(error.0.contains("digest"), "{name}: {error}");
    }
}

#[test]
fn the_simplesamlphp_wrapping_attack_is_refused() {
    let xml = fixture("wrapped_response_2.xml");
    let doc = Document::parse(&xml).unwrap();
    let signed = doc
        .descendants()
        .find(|node| node.tag_name().name() == "Signature")
        .unwrap();
    let key_text: String = signed
        .descendants()
        .find(|node| node.tag_name().name() == "X509Certificate")
        .and_then(|node| node.text())
        .unwrap()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let mut config = config();
    config.idp_certificates = vec![normalize_certificate(&key_text).unwrap()];
    config.idp_entity_id = "https://idp/simplesaml/saml2/idp/metadata.php".to_owned();
    let urls = SamlUrls {
        entity_id: "php-saml-fixed".to_owned(),
        acs_url: "http://localhost/php-saml-fixed/consume.php".to_owned(),
        metadata_url: String::new(),
        start_url: String::new(),
    };
    let error = saml::verify_response(&config, &urls, &b64(&xml), 1_307_980_945_000)
        .expect_err("a wrapped response");
    assert!(error.contains("Invalid signature"), "{error}");
}

// ---- The generated identity provider ------------------------------------------------------------

#[test]
fn a_signed_response_signs_the_person_in() {
    let verified = verify(&signed_response(&Shape::default())).expect("valid");
    assert_eq!(verified.identity.email, "olivia@acme.test");
    assert_eq!(verified.identity.name.as_deref(), Some("Olivia Martin"));
    assert_eq!(verified.identity.groups, vec!["admins", "billing"]);
    assert_eq!(verified.assertion_id, "_a1b2c3");
    assert_eq!(verified.signed_in_response_to.as_deref(), Some("_req1"));
    assert_eq!(verified.response_in_response_to.as_deref(), Some("_req1"));
    assert_eq!(verified.replay_expires_at_ms, NOW_MS + 300_000 + 60_000);
}

#[test]
fn tampered_content_and_signatures_are_refused() {
    let good = signed_response(&Shape::default());
    // The email changed after signing.
    refused(
        &good.replacen("olivia@acme.test", "mallory@acme.test", 1),
        "digest",
    );
    // An attribute added after signing.
    refused(
        &good.replacen(
            "<saml:AttributeStatement>",
            "<saml:AttributeStatement><saml:Attribute Name=\"email\"><saml:AttributeValue>mallory@acme.test</saml:AttributeValue></saml:Attribute>",
            1,
        ),
        "digest",
    );
    // The signature value changed.
    let doc = Document::parse(&good).unwrap();
    let value = find(&doc, "SignatureValue", None)
        .text()
        .unwrap()
        .to_owned();
    let flipped: String = value
        .chars()
        .enumerate()
        .map(|(index, ch)| {
            if index == 10 {
                if ch == 'A' { 'B' } else { 'A' }
            } else {
                ch
            }
        })
        .collect();
    refused(
        &good.replacen(&value, &flipped, 1),
        "configured identity provider",
    );
    // The digest and the content changed together, the signature over SignedInfo no longer holds.
    let digest = find(&doc, "DigestValue", None).text().unwrap().to_owned();
    let mallory = Shape {
        name_id: "mallory@acme.test".to_owned(),
        ..Shape::default()
    };
    let mallory_xml = signed_response(&mallory);
    let mallory_doc = Document::parse(&mallory_xml).unwrap();
    let mallory_digest = find(&mallory_doc, "DigestValue", None)
        .text()
        .unwrap()
        .to_owned();
    refused(
        &good
            .replacen("olivia@acme.test", "mallory@acme.test", 1)
            .replacen(&digest, &mallory_digest, 1),
        "configured identity provider",
    );
}

#[test]
fn a_signature_by_another_key_or_no_signature_is_refused() {
    let shape = Shape::default();
    let xml = response_xml(&shape, &assertion_xml(&shape, SIGNATURE_TEMPLATE));
    refused(
        &sign_in_place(&xml, &shape.assertion_id, other_key()),
        "configured identity provider",
    );
    refused(
        &response_xml(&shape, &assertion_xml(&shape, "")),
        "not signed",
    );
}

#[test]
fn signature_wrapping_is_refused() {
    let shape = Shape::default();
    let signed = signed_response(&shape);
    let doc = Document::parse(&signed).unwrap();
    let range = find(&doc, "Assertion", None).range();
    let genuine = &signed[range.clone()];
    let forged = assertion_xml(
        &Shape {
            name_id: "mallory@acme.test".to_owned(),
            assertion_id: "_forged".to_owned(),
            ..shape.clone()
        },
        "",
    );
    // The signed assertion hidden in an extension, a forged unsigned one where the SP reads.
    let wrapped = response_xml(
        &shape,
        &format!("<samlp:Extensions>{genuine}</samlp:Extensions>{forged}"),
    );
    refused(&wrapped, "multiple assertions");
    // The forged assertion carries the signed one's id: the id is not unique any more.
    let same_id = response_xml(
        &shape,
        &format!(
            "{}<samlp:Extensions><x ID=\"_a1b2c3\"/></samlp:Extensions>",
            genuine
        ),
    );
    refused(&same_id, "not unique");
    // A signature that references another element.
    let elsewhere = signed.replacen("URI=\"#_a1b2c3\"", "URI=\"#_resp1\"", 1);
    refused(&elsewhere, "does not reference the signed element");
    // Two assertions, both direct children.
    let two = response_xml(&shape, &format!("{genuine}{forged}"));
    refused(&two, "multiple assertions");
}

#[test]
fn time_conditions_allow_a_minute_of_skew() {
    let late = Shape {
        not_on_or_after: NOW_MS - 61_000,
        ..Shape::default()
    };
    refused(&signed_response(&late), "expired");
    let within_skew = Shape {
        not_on_or_after: NOW_MS - 30_000,
        ..Shape::default()
    };
    verify(&signed_response(&within_skew)).expect("within the skew");
    let early = Shape {
        not_before: NOW_MS + 61_000,
        ..Shape::default()
    };
    refused(&signed_response(&early), "not yet valid");
}

#[test]
fn audience_recipient_issuer_destination_and_status_are_checked() {
    let urls = urls();
    for (shape, reason) in [
        (
            Shape {
                audience: "https://other.example.test/sp".to_owned(),
                ..Shape::default()
            },
            "AudienceRestriction",
        ),
        (
            Shape {
                recipient: "https://other.example.test/acs".to_owned(),
                ..Shape::default()
            },
            "Recipient",
        ),
        (
            Shape {
                issuer: "https://evil.example.test".to_owned(),
                ..Shape::default()
            },
            "Issuer",
        ),
        (
            Shape {
                destination: Some("https://other.example.test/acs".to_owned()),
                ..Shape::default()
            },
            "Destination",
        ),
        (
            Shape {
                status: "urn:oasis:names:tc:SAML:2.0:status:Requester".to_owned(),
                ..Shape::default()
            },
            "status",
        ),
        (
            Shape {
                response_irt: Some("_other".to_owned()),
                ..Shape::default()
            },
            "InResponseTo",
        ),
        (
            Shape {
                name_id: "not-an-email".to_owned(),
                attributes: String::new(),
                ..Shape::default()
            },
            "no email address",
        ),
    ] {
        refused(&signed_response(&shape), reason);
    }
    // No Destination at all is accepted (it is optional on a signed assertion).
    verify(&signed_response(&Shape {
        destination: None,
        ..Shape::default()
    }))
    .expect("no Destination");
    assert_eq!(urls.acs_url, format!("{BASE}/sso/saml/{CONNECTION}/acs"));
}

#[test]
fn dtds_and_encrypted_assertions_are_refused() {
    let xxe = r#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY x SYSTEM "file:///etc/passwd">]><samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol">&x;</samlp:Response>"#;
    refused(xxe, "could not be read");
    let encrypted = response_xml(
        &Shape::default(),
        r#"<saml:EncryptedAssertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion"/>"#,
    );
    refused(&encrypted, "encrypted");
    refused("not xml at all", "could not be read");
    assert!(
        saml::verify_response(&config(), &urls(), "%%%", NOW_MS)
            .unwrap_err()
            .contains("base64")
    );
}

#[test]
fn attributes_map_like_the_typescript() {
    // A configured attribute name is matched exactly; the defaults case-insensitively.
    let shape = Shape {
        name_id: "persistent-id-123".to_owned(),
        attributes: r#"<saml:AttributeStatement><saml:Attribute Name="Mail"><saml:AttributeValue> Olivia@ACME.test </saml:AttributeValue></saml:Attribute><saml:Attribute Name="team"><saml:AttributeValue>ops</saml:AttributeValue></saml:Attribute><saml:Attribute Name="displayName"><saml:AttributeValue>Liv</saml:AttributeValue></saml:Attribute></saml:AttributeStatement>"#.to_owned(),
        ..Shape::default()
    };
    let verified = verify(&signed_response(&shape)).expect("valid");
    assert_eq!(verified.identity.email, "olivia@acme.test");
    assert_eq!(verified.identity.name.as_deref(), Some("Liv"));
    assert!(verified.identity.groups.is_empty());

    let mut configured = config();
    configured.groups_attribute = Some("team".to_owned());
    configured.email_attribute = Some("mail".to_owned());
    let error = saml::verify_response(&configured, &urls(), &b64(&signed_response(&shape)), NOW_MS)
        .expect_err("`mail` is not `Mail` and the NameID is no email");
    assert!(error.contains("no email address"), "{error}");
    configured.email_attribute = Some("Mail".to_owned());
    let verified =
        saml::verify_response(&configured, &urls(), &b64(&signed_response(&shape)), NOW_MS)
            .expect("valid");
    assert_eq!(verified.identity.groups, vec!["ops"]);

    // No attribute: an email-shaped NameID.
    let verified = verify(&signed_response(&Shape {
        attributes: String::new(),
        ..Shape::default()
    }))
    .expect("valid");
    assert_eq!(verified.identity.email, "olivia@acme.test");
    assert_eq!(verified.identity.name, None);
}

#[test]
fn idp_initiated_responses_carry_no_in_response_to() {
    let verified = verify(&signed_response(&Shape {
        response_irt: None,
        subject_irt: None,
        ..Shape::default()
    }))
    .expect("the route decides whether IdP-initiated sign-in is allowed");
    assert_eq!(verified.signed_in_response_to, None);
    assert_eq!(verified.response_in_response_to, None);
}

#[test]
fn the_response_in_response_to_is_read_before_any_check() {
    let xml = signed_response(&Shape::default());
    assert_eq!(
        saml::response_in_response_to(&b64(&xml)).as_deref(),
        Some("_req1")
    );
    assert_eq!(saml::response_in_response_to("%%%"), None);
}

#[test]
fn the_start_url_carries_a_deflated_authn_request() {
    let mut counter = 0u8;
    let id = saml::new_request_id(&mut |bytes: &mut [u8]| {
        for byte in bytes {
            counter = counter.wrapping_add(1);
            *byte = counter;
        }
    });
    assert_eq!(id.len(), 41);
    assert!(id.starts_with("_0102"));
    let (url, stored) = saml::start_url(&urls(), &config(), &id, "/projects", NOW_MS).unwrap();
    assert_eq!(stored, "2026-12-04T12:00:00.000Z");
    let url = url::Url::parse(&url).unwrap();
    assert_eq!(url.host_str(), Some("idp.example.test"));
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs[0], ("tenant".to_owned(), "1".to_owned()));
    assert_eq!(pairs[2], ("RelayState".to_owned(), "/projects".to_owned()));
    let deflated = BASE64.decode(&pairs[1].1).unwrap();
    let mut xml = String::new();
    flate2::read::DeflateDecoder::new(deflated.as_slice())
        .read_to_string(&mut xml)
        .unwrap();
    let doc = Document::parse(&xml).unwrap();
    let request = doc.root_element();
    assert_eq!(request.tag_name().name(), "AuthnRequest");
    assert_eq!(request.attribute("ID"), Some(id.as_str()));
    assert_eq!(
        request.attribute("AssertionConsumerServiceURL"),
        Some(urls().acs_url.as_str())
    );
    assert_eq!(
        request.attribute("Destination"),
        Some("https://idp.example.test/sso?tenant=1")
    );
    assert_eq!(
        find(&doc, "Issuer", None).text(),
        Some(urls().entity_id.as_str())
    );
}

#[test]
fn the_metadata_names_the_entity_and_the_acs() {
    let xml = saml::metadata_xml(&urls());
    let doc = Document::parse(&xml).unwrap();
    assert_eq!(
        doc.root_element().attribute("entityID"),
        Some(urls().entity_id.as_str())
    );
    let acs = find(&doc, "AssertionConsumerService", None);
    assert_eq!(acs.attribute("Location"), Some(urls().acs_url.as_str()));
    assert_eq!(
        acs.attribute("Binding"),
        Some("urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST")
    );
    assert_eq!(
        find(&doc, "SPSSODescriptor", None).attribute("WantAssertionsSigned"),
        Some("true")
    );
}
