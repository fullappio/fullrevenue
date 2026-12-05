//! XML Signature verification for SAML (the part of `@node-saml/node-saml` / `xml-crypto` the
//! assertion consumer needs), in pure Rust so it compiles to wasm32: no libxml2, no xmlsec.
//!
//! Scope, on purpose narrow:
//! - an **enveloped** signature on one element, whose single `Reference` points at that element by
//!   its `ID` (`URI="#…"`); the element's `ID` must be unique in the document, so a second element
//!   with the same `ID` (signature wrapping) is refused;
//! - canonicalization: **exclusive XML canonicalization 1.0** without comments
//!   (`http://www.w3.org/2001/10/xml-exc-c14n#`), with an optional `InclusiveNamespaces
//!   PrefixList`, for both `SignedInfo` and the reference;
//! - transforms: `enveloped-signature` (required) and exclusive c14n, nothing else;
//! - digests SHA-1, SHA-256, SHA-512; signatures RSA PKCS#1 v1.5 with SHA-1, SHA-256, SHA-512
//!   (what `xml-crypto` accepts by default);
//! - the key is one of the configured identity provider certificates, never the certificate the
//!   message carries in `KeyInfo`.
//!
//! The document is parsed by `roxmltree`, which refuses DTDs (no entity expansion, no external
//! entities). Canonicalization reads the element and attribute prefixes from the original text
//! (`roxmltree` keeps byte ranges), because exclusive c14n renders the prefixes as written.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use roxmltree::{Document, Node, NodeType};
use rsa::RsaPublicKey;
use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use sha2::{Digest, Sha256, Sha512};

pub const DS_NS: &str = "http://www.w3.org/2000/09/xmldsig#";
const EXC_C14N: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// Why a signature was refused (the text goes to the organization's audit log).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SignatureError(pub String);

fn refuse<T>(message: impl Into<String>) -> Result<T, SignatureError> {
    Err(SignatureError(message.into()))
}

// ---- Certificates ------------------------------------------------------------------------------

/// The RSA public key of a PEM or base64 DER X.509 certificate (`SubjectPublicKeyInfo` of the
/// `tbsCertificate`).
pub fn certificate_rsa_key(certificate: &str) -> Result<RsaPublicKey, SignatureError> {
    let body: String = certificate
        .replace("-----BEGIN CERTIFICATE-----", "")
        .replace("-----END CERTIFICATE-----", "")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let der = BASE64
        .decode(body)
        .map_err(|_| SignatureError("the certificate is not base64".into()))?;
    let spki = spki_of_certificate(&der)
        .ok_or_else(|| SignatureError("the certificate could not be read".into()))?;
    RsaPublicKey::from_public_key_der(spki)
        .map_err(|_| SignatureError("the certificate does not hold an RSA key".into()))
}

/// One DER element at `at`: (tag, header length, content length).
fn der_element(bytes: &[u8], at: usize) -> Option<(u8, usize, usize)> {
    let tag = *bytes.get(at)?;
    let first = *bytes.get(at + 1)?;
    let (length, header) = if first < 0x80 {
        (usize::from(first), 2)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let mut length = 0usize;
        for index in 0..count {
            length = (length << 8) | usize::from(*bytes.get(at + 2 + index)?);
        }
        (length, 2 + count)
    };
    if at + header + length > bytes.len() {
        return None;
    }
    Some((tag, header, length))
}

/// `Certificate ::= SEQUENCE { tbsCertificate SEQUENCE { [0] version?, serial, signature, issuer,
/// validity, subject, subjectPublicKeyInfo, … }, … }`: the bytes of `subjectPublicKeyInfo`.
fn spki_of_certificate(der: &[u8]) -> Option<&[u8]> {
    let (tag, header, _) = der_element(der, 0)?;
    if tag != 0x30 {
        return None;
    }
    let tbs_at = header;
    let (tag, tbs_header, tbs_length) = der_element(der, tbs_at)?;
    if tag != 0x30 {
        return None;
    }
    let mut at = tbs_at + tbs_header;
    let end = at + tbs_length;
    // The optional explicit version.
    if der.get(at) == Some(&0xa0) {
        let (_, h, l) = der_element(der, at)?;
        at += h + l;
    }
    // serialNumber, signature, issuer, validity, subject.
    for _ in 0..5 {
        let (_, h, l) = der_element(der, at)?;
        at += h + l;
    }
    let (tag, h, l) = der_element(der, at)?;
    if tag != 0x30 || at + h + l > end {
        return None;
    }
    der.get(at..at + h + l)
}

// ---- Exclusive canonicalization ------------------------------------------------------------------

/// The prefix of an element as written in the source (`None` for no prefix).
fn element_prefix<'a>(source: &'a str, node: Node<'_, '_>) -> Option<&'a str> {
    let start = node.range().start + 1;
    let rest = source.get(start..)?;
    let end = rest
        .find(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>')
        .unwrap_or(rest.len());
    rest[..end].split_once(':').map(|(prefix, _)| prefix)
}

fn element_qname<'a>(source: &'a str, node: Node<'_, '_>) -> &'a str {
    let start = node.range().start + 1;
    let rest = source.get(start..).unwrap_or("");
    let end = rest
        .find(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>')
        .unwrap_or(rest.len());
    &rest[..end]
}

fn attribute_qname<'a>(source: &'a str, attribute: &roxmltree::Attribute<'_, '_>) -> &'a str {
    source.get(attribute.range_qname()).unwrap_or("")
}

/// The namespace URI a prefix (`None`: the default namespace) has on `node`.
fn in_scope(node: Node<'_, '_>, prefix: Option<&str>) -> Option<String> {
    node.namespaces()
        .find(|namespace| namespace.name() == prefix)
        .map(|namespace| namespace.uri().to_owned())
}

fn escape_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            other => out.push(other),
        }
    }
}

fn escape_attribute(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            other => out.push(other),
        }
    }
}

/// Exclusive XML canonicalization 1.0 (without comments) of `apex` and its descendants, leaving
/// out `omit` (the enveloped `Signature`). `inclusive` is the `InclusiveNamespaces PrefixList`
/// (`"#default"` names the default namespace).
pub fn exclusive_c14n(
    source: &str,
    apex: Node<'_, '_>,
    omit: Option<Node<'_, '_>>,
    inclusive: &[String],
) -> String {
    let mut out = String::new();
    // Rendered namespace bindings of the output ancestors: prefix ("" for the default) → URI.
    let rendered: BTreeMap<String, String> = BTreeMap::new();
    write_element(source, apex, omit, inclusive, &rendered, &mut out);
    out
}

fn write_element(
    source: &str,
    node: Node<'_, '_>,
    omit: Option<Node<'_, '_>>,
    inclusive: &[String],
    rendered: &BTreeMap<String, String>,
    out: &mut String,
) {
    let qname = element_qname(source, node);
    let prefix = element_prefix(source, node);
    // Visibly utilized prefixes: the element's own and those of its prefixed attributes.
    let mut utilized: Vec<Option<&str>> = vec![prefix];
    for attribute in node.attributes() {
        let name = attribute_qname(source, &attribute);
        if let Some((attr_prefix, _)) = name.split_once(':')
            && attr_prefix != "xml"
        {
            utilized.push(Some(attr_prefix));
        }
    }
    for token in inclusive {
        let wanted = if token == "#default" {
            None
        } else {
            Some(token.as_str())
        };
        // An inclusive prefix is rendered only when it is in scope.
        if in_scope(node, wanted).is_some() || wanted.is_none() {
            utilized.push(wanted);
        }
    }
    let mut declarations: BTreeMap<String, String> = BTreeMap::new();
    for used in utilized {
        let key = used.unwrap_or("").to_owned();
        if declarations.contains_key(&key) {
            continue;
        }
        let uri = in_scope(node, used).unwrap_or_default();
        if used.is_none() && uri.is_empty() {
            // xmlns="" only undoes a default namespace an output ancestor rendered.
            if rendered
                .get("")
                .is_some_and(|rendered| !rendered.is_empty())
            {
                declarations.insert(String::new(), String::new());
            }
            continue;
        }
        if used == Some("xml") {
            continue;
        }
        if rendered.get(&key) != Some(&uri) {
            declarations.insert(key, uri);
        }
    }
    out.push('<');
    out.push_str(qname);
    // BTreeMap order: "" (the default namespace) first, then prefixes in order.
    for (declared, uri) in &declarations {
        if declared.is_empty() {
            out.push_str(" xmlns=\"");
        } else {
            out.push_str(" xmlns:");
            out.push_str(declared);
            out.push_str("=\"");
        }
        escape_attribute(uri, out);
        out.push('"');
    }
    let mut attributes: Vec<(String, String, String, String)> = node
        .attributes()
        .map(|attribute| {
            let namespace = attribute.namespace().unwrap_or("").to_owned();
            let namespace = if attribute_qname(source, &attribute).starts_with("xml:") {
                XML_NS.to_owned()
            } else {
                namespace
            };
            (
                namespace,
                attribute.name().to_owned(),
                attribute_qname(source, &attribute).to_owned(),
                attribute.value().to_owned(),
            )
        })
        .collect();
    attributes.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    for (_, _, name, value) in &attributes {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape_attribute(value, out);
        out.push('"');
    }
    out.push('>');
    let mut scope = rendered.clone();
    scope.extend(declarations);
    for child in node.children() {
        if omit.is_some_and(|omit| omit == child) {
            continue;
        }
        match child.node_type() {
            NodeType::Element => write_element(source, child, omit, inclusive, &scope, out),
            NodeType::Text => escape_text(child.text().unwrap_or(""), out),
            NodeType::PI => {
                if let Some(pi) = child.pi() {
                    out.push_str("<?");
                    out.push_str(pi.target);
                    if let Some(value) = pi.value {
                        out.push(' ');
                        out.push_str(value);
                    }
                    out.push_str("?>");
                }
            }
            NodeType::Comment | NodeType::Root => {}
        }
    }
    out.push_str("</");
    out.push_str(qname);
    out.push('>');
}

// ---- Signature -----------------------------------------------------------------------------------

fn ds_child<'a, 'input>(node: Node<'a, 'input>, local: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.has_tag_name((DS_NS, local)))
}

fn ds_children<'a, 'input>(
    node: Node<'a, 'input>,
    local: &'a str,
) -> impl Iterator<Item = Node<'a, 'input>> + 'a {
    node.children()
        .filter(move |child| child.is_element() && child.has_tag_name((DS_NS, local)))
}

fn inclusive_prefixes(method: Node<'_, '_>) -> Vec<String> {
    method
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "InclusiveNamespaces")
        .and_then(|list| list.attribute("PrefixList"))
        .map(|list| list.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn digest(algorithm: &str, bytes: &[u8]) -> Result<Vec<u8>, SignatureError> {
    Ok(match algorithm {
        "http://www.w3.org/2001/04/xmlenc#sha256" => Sha256::digest(bytes).to_vec(),
        "http://www.w3.org/2001/04/xmlenc#sha512" => Sha512::digest(bytes).to_vec(),
        "http://www.w3.org/2000/09/xmldsig#sha1" => sha1::Sha1::digest(bytes).to_vec(),
        other => return refuse(format!("the digest method {other} is not supported")),
    })
}

fn rsa_verify(
    algorithm: &str,
    key: &RsaPublicKey,
    data: &[u8],
    signature: &[u8],
) -> Result<bool, SignatureError> {
    let Ok(signature) = RsaSignature::try_from(signature) else {
        return Ok(false);
    };
    Ok(match algorithm {
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256" => {
            VerifyingKey::<Sha256>::new(key.clone())
                .verify(data, &signature)
                .is_ok()
        }
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512" => {
            VerifyingKey::<Sha512>::new(key.clone())
                .verify(data, &signature)
                .is_ok()
        }
        "http://www.w3.org/2000/09/xmldsig#rsa-sha1" => {
            VerifyingKey::<sha1::Sha1>::new(key.clone())
                .verify(data, &signature)
                .is_ok()
        }
        other => return refuse(format!("the signature method {other} is not supported")),
    })
}

/// Every element of the document whose `ID` attribute is `id`.
fn elements_with_id<'a, 'input>(doc: &'a Document<'input>, id: &str) -> usize {
    doc.descendants()
        .filter(|node| node.is_element() && node.attribute("ID") == Some(id))
        .count()
}

/// Verifies the enveloped signature of `element` (a direct `ds:Signature` child) with one of
/// `keys`. `Ok(false)` when the element carries no signature; an error for a signature that is
/// present and does not verify, or one this verifier does not support.
pub fn verify_enveloped(
    doc: &Document<'_>,
    element: Node<'_, '_>,
    keys: &[RsaPublicKey],
) -> Result<bool, SignatureError> {
    let source = doc.input_text();
    let signatures: Vec<Node<'_, '_>> = ds_children(element, "Signature").collect();
    let signature = match signatures.as_slice() {
        [] => return Ok(false),
        [one] => *one,
        _ => return refuse("the element has more than one signature"),
    };
    let Some(id) = element.attribute("ID").filter(|id| !id.is_empty()) else {
        return refuse("the signed element has no ID");
    };
    if elements_with_id(doc, id) != 1 {
        return refuse("the signed element's ID is not unique in the document");
    }
    let Some(signed_info) = ds_child(signature, "SignedInfo") else {
        return refuse("the signature has no SignedInfo");
    };
    let Some(c14n_method) = ds_child(signed_info, "CanonicalizationMethod") else {
        return refuse("the signature has no CanonicalizationMethod");
    };
    if c14n_method.attribute("Algorithm") != Some(EXC_C14N) {
        return refuse(format!(
            "the canonicalization method {} is not supported",
            c14n_method.attribute("Algorithm").unwrap_or("(none)")
        ));
    }
    let signature_method = ds_child(signed_info, "SignatureMethod")
        .and_then(|method| method.attribute("Algorithm"))
        .unwrap_or("");
    let references: Vec<Node<'_, '_>> = ds_children(signed_info, "Reference").collect();
    let reference = match references.as_slice() {
        [one] => *one,
        _ => return refuse("the signature must have exactly one Reference"),
    };
    if reference.attribute("URI") != Some(&format!("#{id}")) {
        return refuse("the signature does not reference the signed element");
    }
    let mut enveloped = false;
    let mut reference_inclusive = Vec::new();
    let mut c14n = false;
    if let Some(transforms) = ds_child(reference, "Transforms") {
        for transform in ds_children(transforms, "Transform") {
            match transform.attribute("Algorithm") {
                Some(ENVELOPED) => enveloped = true,
                Some(EXC_C14N) => {
                    c14n = true;
                    reference_inclusive = inclusive_prefixes(transform);
                }
                other => {
                    return refuse(format!(
                        "the transform {} is not supported",
                        other.unwrap_or("(none)")
                    ));
                }
            }
        }
    }
    if !enveloped || !c14n {
        return refuse(
            "the reference must use the enveloped-signature and exclusive c14n transforms",
        );
    }
    let digest_method = ds_child(reference, "DigestMethod")
        .and_then(|method| method.attribute("Algorithm"))
        .unwrap_or("");
    let expected_digest: String = ds_child(reference, "DigestValue")
        .and_then(|value| value.text())
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let canonical = exclusive_c14n(source, element, Some(signature), &reference_inclusive);
    let actual_digest = BASE64.encode(digest(digest_method, canonical.as_bytes())?);
    if actual_digest != expected_digest {
        return refuse("the digest of the signed element does not match (the content was changed)");
    }
    let signed_info_c14n =
        exclusive_c14n(source, signed_info, None, &inclusive_prefixes(c14n_method));
    let signature_value: String = ds_child(signature, "SignatureValue")
        .and_then(|value| value.text())
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let signature_bytes = BASE64
        .decode(signature_value)
        .map_err(|_| SignatureError("the SignatureValue is not base64".into()))?;
    for key in keys {
        if rsa_verify(
            signature_method,
            key,
            signed_info_c14n.as_bytes(),
            &signature_bytes,
        )? {
            return Ok(true);
        }
    }
    refuse("the signature was not made by a configured identity provider certificate")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c14n(xml: &str, path: &[&str]) -> String {
        let doc = Document::parse(xml).unwrap();
        let mut node = doc.root_element();
        for local in path {
            node = node
                .children()
                .find(|child| child.is_element() && child.tag_name().name() == *local)
                .unwrap();
        }
        exclusive_c14n(doc.input_text(), node, None, &[])
    }

    #[test]
    fn renders_only_visibly_utilized_namespaces_sorted() {
        let xml = r#"<a:root xmlns:a="urn:a" xmlns:b="urn:b" xmlns="urn:d"><b:child z="1" a:y="2" x="3"><plain/></b:child></a:root>"#;
        assert_eq!(
            c14n(xml, &["child"]),
            r#"<b:child xmlns:a="urn:a" xmlns:b="urn:b" x="3" z="1" a:y="2"><plain xmlns="urn:d"></plain></b:child>"#
        );
    }

    #[test]
    fn escapes_text_and_attributes_and_drops_comments() {
        let xml = "<r a=\"&lt;&amp;&quot;&#9;\">x &amp; y &gt; z<!-- no --><e/></r>";
        assert_eq!(
            c14n(xml, &[]),
            "<r a=\"&lt;&amp;&quot;&#x9;\">x &amp; y &gt; z<e></e></r>"
        );
    }

    #[test]
    fn does_not_repeat_a_binding_an_ancestor_rendered() {
        let xml = r#"<s:a xmlns:s="urn:s"><s:b><s:c xmlns:s="urn:other"/></s:b></s:a>"#;
        assert_eq!(
            c14n(xml, &[]),
            r#"<s:a xmlns:s="urn:s"><s:b><s:c xmlns:s="urn:other"></s:c></s:b></s:a>"#
        );
    }

    #[test]
    fn reads_the_rsa_key_of_a_certificate() {
        let pem = include_str!("../../tests/fixtures/idp-certificate.txt");
        certificate_rsa_key(pem).expect("an RSA key");
        assert!(certificate_rsa_key("not a certificate").is_err());
    }
}
