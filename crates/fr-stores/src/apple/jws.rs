//! Compact JWS parsing and X.509 chain verification for App Store payloads.
//!
//! Ported from `apps/server/src/stores/apple/jws.ts` and `asn1.ts`. The ASN.1/DER reading is done by
//! `x509-cert` instead of the hand-written reader; the checks and the user-visible errors are the
//! same.

use base64::Engine as _;
use chrono::{DateTime, NaiveDate, Utc};
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use p256::ecdsa::{Signature as Signature256, VerifyingKey as VerifyingKey256};
use p384::ecdsa::{Signature as Signature384, VerifyingKey as VerifyingKey384};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha384, Sha512};
use x509_cert::Certificate;
use x509_cert::der::{Decode, Encode};
use x509_cert::ext::pkix::BasicConstraints;
use x509_cert::spki::{ObjectIdentifier, SubjectPublicKeyInfoOwned};

/// Apple Root CA - G3, from <https://www.apple.com/certificateauthority/>.
/// SHA-256 fingerprint `63:34:3A:BF:B8:9A:6A:03:EB:B5:7E:9B:3F:5F:A7:BE:7C:4F:5C:75:6F:30:17:B3:A8:C4:88:C3:65:3E:91:79`.
const APPLE_ROOT_CA_G3: &str = r#"-----BEGIN CERTIFICATE-----
MIICQzCCAcmgAwIBAgIILcX8iNLFS5UwCgYIKoZIzj0EAwMwZzEbMBkGA1UEAwwS
QXBwbGUgUm9vdCBDQSAtIEczMSYwJAYDVQQLDB1BcHBsZSBDZXJ0aWZpY2F0aW9u
IEF1dGhvcml0eTETMBEGA1UECgwKQXBwbGUgSW5jLjELMAkGA1UEBhMCVVMwHhcN
MTQwNDMwMTgxOTA2WhcNMzkwNDMwMTgxOTA2WjBnMRswGQYDVQQDDBJBcHBsZSBS
b290IENBIC0gRzMxJjAkBgNVBAsMHUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9y
aXR5MRMwEQYDVQQKDApBcHBsZSBJbmMuMQswCQYDVQQGEwJVUzB2MBAGByqGSM49
AgEGBSuBBAAiA2IABJjpLz1AcqTtkyJygRMc3RCV8cWjTnHcFBbZDuWmBSp3ZHtf
TjjTuxxEtX/1H7YyYl3J6YRbTzBPEVoA/VhYDKX1DyxNB0cTddqXl5dvMVztK517
IDvYuVTZXpmkOlEKMaNCMEAwHQYDVR0OBBYEFLuw3qFYM4iapIqZ3r6966/ayySr
MA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgEGMAoGCCqGSM49BAMDA2gA
MGUCMQCD6cHEFl4aXTQY2e3v9GwOAEZLuN+yRhHFD/3meoyhpmvOwgPUnPWTxnS4
at+qIxUCMG1mihDK1A3UT82NQz60imOlM27jbdoXt2QfyFMm+YhidDkLF1vLUagM
6BgD56KyKA==
-----END CERTIFICATE-----"#;

/// Apple's marker extensions: the App Store signing leaf and the WWDR intermediate.
const OID_APPLE_LEAF: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113635.100.6.11.1");
const OID_APPLE_INTERMEDIATE: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113635.100.6.2.1");

const OID_BASIC_CONSTRAINTS: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.19");
const OID_EC_PUBLIC_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const OID_P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const OID_P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");
const OID_ECDSA_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2");
const OID_ECDSA_SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.3");
const OID_ECDSA_SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.4");

/// Errors of [`verify_apple_jws`]. The `Display` text is what the TypeScript adapter exposes.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AppleJwsError {
    #[error("Not a JWS")]
    NotAJws,
    #[error("Unsupported JWS algorithm")]
    UnsupportedAlgorithm,
    #[error("The JWS has no certificate chain")]
    MissingCertificateChain,
    #[error("Apple JWS chains have exactly 3 certificates")]
    ChainLength,
    #[error("The certificates are not App Store certificates")]
    NotAppStoreCertificates,
    #[error("A certificate in the chain is expired or not yet valid")]
    CertificateNotValid,
    #[error("The certificate chain is broken")]
    BrokenChain,
    #[error("The certificate chain does not lead to a trusted root")]
    UntrustedRoot,
    #[error("Malformed JWS")]
    Malformed,
    #[error("Xcode StoreKit testing transactions need the app's StoreKit test certificate")]
    MissingXcodeRoot,
    #[error("Unsupported certificate key")]
    UnsupportedCertificateKey,
    #[error("Bad certificate signature")]
    BadCertificateSignature,
    #[error("Invalid JWS: signature verification failed")]
    InvalidSignature,
}

/// Inputs that are not part of the JWS itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleJwsOptions {
    /// DER roots trusted for App Store payloads. `None` uses the embedded Apple Root CA - G3;
    /// tests replace it with a throwaway CA, like `setAppleRootsForTesting` in TypeScript.
    pub apple_roots: Option<Vec<Vec<u8>>>,
    /// DER certificates trusted for Xcode StoreKit testing payloads, like the TypeScript
    /// `xcodeRoots`. Ignored for App Store payloads.
    pub xcode_roots: Vec<Vec<u8>>,
    /// Clock used when the payload has no `signedDate`. Callers pass their injected clock.
    pub now: DateTime<Utc>,
}

impl AppleJwsOptions {
    /// Options with Apple Root CA - G3, no Xcode roots and the given fallback clock.
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            apple_roots: None,
            xcode_roots: Vec::new(),
            now,
        }
    }

    /// Replaces the App Store roots (tests and private App Store signing setups).
    pub fn with_apple_roots(mut self, roots: Vec<Vec<u8>>) -> Self {
        self.apple_roots = Some(roots);
        self
    }

    /// Adds the DER roots of the app's Xcode StoreKit test certificate.
    pub fn with_xcode_roots(mut self, roots: Vec<Vec<u8>>) -> Self {
        self.xcode_roots = roots;
        self
    }
}

/// Verifies an App Store JWS (signed transaction, renewal info or notification) and returns its
/// payload.
///
/// See the module documentation for the checks performed. `T` is deserialized from the *verified*
/// payload only.
pub fn verify_apple_jws<T: DeserializeOwned>(
    jws: &str,
    opts: &AppleJwsOptions,
) -> Result<T, AppleJwsError> {
    let parts: Vec<&str> = jws.split('.').collect();
    if parts.len() != 3 {
        return Err(AppleJwsError::NotAJws);
    }

    let header: Value = decode_json(parts[0])?;
    let payload: Value = decode_json(parts[1])?;

    if header.get("alg").and_then(Value::as_str) != Some("ES256") {
        return Err(AppleJwsError::UnsupportedAlgorithm);
    }

    let x5c = header
        .get("x5c")
        .and_then(Value::as_array)
        .filter(|chain| !chain.is_empty() && chain.iter().all(Value::is_string))
        .ok_or(AppleJwsError::MissingCertificateChain)?;

    let xcode = is_xcode_payload(&payload);

    // Decode every certificate before the shape checks, like the TypeScript adapter: a broken DER
    // certificate is "Malformed JWS" even when the chain has the wrong length.
    let mut certs = Vec::with_capacity(x5c.len());
    for cert in x5c {
        let encoded = cert
            .as_str()
            .ok_or(AppleJwsError::MissingCertificateChain)?;
        let der = decode_base64(encoded).map_err(|_| AppleJwsError::Malformed)?;
        certs.push(parse_cert(&der)?);
    }

    if !xcode {
        if certs.len() != 3 {
            return Err(AppleJwsError::ChainLength);
        }
        if !has_extension(&certs[0].cert, OID_APPLE_LEAF)
            || !has_extension(&certs[1].cert, OID_APPLE_INTERMEDIATE)
        {
            return Err(AppleJwsError::NotAppStoreCertificates);
        }
    }

    let roots = if xcode {
        if opts.xcode_roots.is_empty() {
            return Err(AppleJwsError::MissingXcodeRoot);
        }
        opts.xcode_roots.clone()
    } else {
        match &opts.apple_roots {
            Some(roots) => roots.clone(),
            None => vec![pem_to_der(APPLE_ROOT_CA_G3)?],
        }
    };

    let at = signed_date(&payload, opts.now)?;
    for cert in &certs {
        let not_before = cert_time(cert.cert.tbs_certificate.validity.not_before)?;
        let not_after = cert_time(cert.cert.tbs_certificate.validity.not_after)?;
        if at < not_before || at > not_after {
            return Err(AppleJwsError::CertificateNotValid);
        }
    }

    verify_chain(&certs, &roots)?;

    let signature = decode_base64(parts[2]).map_err(|_| AppleJwsError::InvalidSignature)?;
    verify_jws_signature(
        &certs[0],
        format!("{}.{}", parts[0], parts[1]).as_bytes(),
        &signature,
    )?;

    serde_json::from_value(payload).map_err(|_| AppleJwsError::Malformed)
}

/// True when the string has the shape of a compact JWS (three non-empty base64url parts).
pub fn looks_like_jws(s: &str) -> bool {
    let mut parts = s.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [header, payload, signature]
        .into_iter()
        .all(|part| !part.is_empty() && part.bytes().all(is_base64url_byte))
}

fn is_base64url_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

struct ParsedCert {
    cert: Certificate,
    der: Vec<u8>,
}

fn parse_cert(der: &[u8]) -> Result<ParsedCert, AppleJwsError> {
    let cert = Certificate::from_der(der).map_err(|_| AppleJwsError::Malformed)?;
    Ok(ParsedCert {
        cert,
        der: der.to_vec(),
    })
}

fn has_extension(cert: &Certificate, oid: ObjectIdentifier) -> bool {
    cert.tbs_certificate
        .extensions
        .as_ref()
        .is_some_and(|extensions| extensions.iter().any(|ext| ext.extn_id == oid))
}

fn is_ca(cert: &Certificate) -> Result<bool, AppleJwsError> {
    let Some(extensions) = cert.tbs_certificate.extensions.as_ref() else {
        return Ok(false);
    };
    for ext in extensions {
        if ext.extn_id == OID_BASIC_CONSTRAINTS {
            let constraints = BasicConstraints::from_der(ext.extn_value.as_bytes())
                .map_err(|_| AppleJwsError::Malformed)?;
            return Ok(constraints.ca);
        }
    }
    Ok(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Curve {
    P256,
    P384,
}

#[derive(Clone, Copy)]
enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

fn curve_of(spki: &SubjectPublicKeyInfoOwned) -> Option<Curve> {
    if spki.algorithm.oid != OID_EC_PUBLIC_KEY {
        return None;
    }
    let parameters = spki.algorithm.parameters.as_ref()?;
    let encoded = parameters.to_der().ok()?;
    let oid = ObjectIdentifier::from_der(&encoded).ok()?;
    if oid == OID_P256 {
        Some(Curve::P256)
    } else if oid == OID_P384 {
        Some(Curve::P384)
    } else {
        None
    }
}

fn hash_of(oid: ObjectIdentifier) -> Option<Hash> {
    if oid == OID_ECDSA_SHA256 {
        Some(Hash::Sha256)
    } else if oid == OID_ECDSA_SHA384 {
        Some(Hash::Sha384)
    } else if oid == OID_ECDSA_SHA512 {
        Some(Hash::Sha512)
    } else {
        None
    }
}

fn digest(hash: Hash, message: &[u8]) -> Vec<u8> {
    match hash {
        Hash::Sha256 => Sha256::digest(message).to_vec(),
        Hash::Sha384 => Sha384::digest(message).to_vec(),
        Hash::Sha512 => Sha512::digest(message).to_vec(),
    }
}

/// True when `cert` is signed by `issuer` with an ECDSA algorithm this crate supports.
///
/// An issuer without a supported EC key or signature algorithm returns `false` (the chain is then
/// reported broken), mirroring `signedBy` in the TypeScript adapter. A structurally invalid
/// signature is [`AppleJwsError::BadCertificateSignature`].
fn signed_by(cert: &ParsedCert, issuer: &ParsedCert) -> Result<bool, AppleJwsError> {
    let cert_issuer = cert
        .cert
        .tbs_certificate
        .issuer
        .to_der()
        .map_err(|_| AppleJwsError::Malformed)?;
    let issuer_subject = issuer
        .cert
        .tbs_certificate
        .subject
        .to_der()
        .map_err(|_| AppleJwsError::Malformed)?;
    if cert_issuer != issuer_subject {
        return Ok(false);
    }

    let Some(hash) = hash_of(cert.cert.signature_algorithm.oid) else {
        return Ok(false);
    };
    let spki = &issuer.cert.tbs_certificate.subject_public_key_info;
    let Some(curve) = curve_of(spki) else {
        return Ok(false);
    };
    let prehash = digest(
        hash,
        &cert
            .cert
            .tbs_certificate
            .to_der()
            .map_err(|_| AppleJwsError::Malformed)?,
    );
    let signature = cert.cert.signature.raw_bytes();

    match curve {
        Curve::P256 => {
            let key = VerifyingKey256::from_sec1_bytes(spki.subject_public_key.raw_bytes())
                .map_err(|_| AppleJwsError::Malformed)?;
            let signature = Signature256::from_der(signature)
                .map_err(|_| AppleJwsError::BadCertificateSignature)?;
            Ok(key.verify_prehash(&prehash, &signature).is_ok())
        }
        Curve::P384 => {
            let key = VerifyingKey384::from_sec1_bytes(spki.subject_public_key.raw_bytes())
                .map_err(|_| AppleJwsError::Malformed)?;
            let signature = Signature384::from_der(signature)
                .map_err(|_| AppleJwsError::BadCertificateSignature)?;
            Ok(key.verify_prehash(&prehash, &signature).is_ok())
        }
    }
}

fn verify_chain(certs: &[ParsedCert], roots: &[Vec<u8>]) -> Result<(), AppleJwsError> {
    for pair in certs.windows(2) {
        if !is_ca(&pair[1].cert)? || !signed_by(&pair[0], &pair[1])? {
            return Err(AppleJwsError::BrokenChain);
        }
    }

    let top = certs.last().ok_or(AppleJwsError::MissingCertificateChain)?;
    for root in roots {
        let root = parse_cert(root)?;
        if top.der == root.der || signed_by(top, &root)? {
            return Ok(());
        }
    }
    Err(AppleJwsError::UntrustedRoot)
}

fn verify_jws_signature(
    cert: &ParsedCert,
    message: &[u8],
    signature: &[u8],
) -> Result<(), AppleJwsError> {
    let spki = &cert.cert.tbs_certificate.subject_public_key_info;
    let curve = curve_of(spki).ok_or(AppleJwsError::UnsupportedCertificateKey)?;
    // ES256 means SHA-256 over the signing input. The TypeScript adapter lets WebCrypto hash it with
    // whatever curve the certificate uses, so a P-384 key is accepted too.
    let prehash = digest(Hash::Sha256, message);
    let valid = match curve {
        Curve::P256 => {
            let key = VerifyingKey256::from_sec1_bytes(spki.subject_public_key.raw_bytes())
                .map_err(|_| AppleJwsError::UnsupportedCertificateKey)?;
            let signature =
                Signature256::from_slice(signature).map_err(|_| AppleJwsError::InvalidSignature)?;
            key.verify_prehash(&prehash, &signature).is_ok()
        }
        Curve::P384 => {
            let key = VerifyingKey384::from_sec1_bytes(spki.subject_public_key.raw_bytes())
                .map_err(|_| AppleJwsError::UnsupportedCertificateKey)?;
            let signature =
                Signature384::from_slice(signature).map_err(|_| AppleJwsError::InvalidSignature)?;
            key.verify_prehash(&prehash, &signature).is_ok()
        }
    };
    if valid {
        Ok(())
    } else {
        Err(AppleJwsError::InvalidSignature)
    }
}

fn is_xcode_payload(payload: &Value) -> bool {
    let environment = payload
        .get("environment")
        .filter(|value| !value.is_null())
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("environment"))
                .filter(|value| !value.is_null())
        });
    matches!(
        environment.and_then(Value::as_str),
        Some("Xcode" | "LocalTesting")
    )
}

fn signed_date(payload: &Value, now: DateTime<Utc>) -> Result<DateTime<Utc>, AppleJwsError> {
    match payload.get("signedDate").and_then(Value::as_f64) {
        Some(millis) => {
            if !millis.is_finite() || millis < i64::MIN as f64 || millis > i64::MAX as f64 {
                return Err(AppleJwsError::Malformed);
            }
            DateTime::from_timestamp_millis(millis as i64).ok_or(AppleJwsError::Malformed)
        }
        None => Ok(now),
    }
}

fn cert_time(time: x509_cert::time::Time) -> Result<DateTime<Utc>, AppleJwsError> {
    let time = time.to_date_time();
    let date = NaiveDate::from_ymd_opt(time.year().into(), time.month().into(), time.day().into())
        .and_then(|date| {
            date.and_hms_opt(
                time.hour().into(),
                time.minutes().into(),
                time.seconds().into(),
            )
        })
        .ok_or(AppleJwsError::Malformed)?;
    Ok(date.and_utc())
}

fn decode_json(part: &str) -> Result<Value, AppleJwsError> {
    let bytes = decode_base64(part).map_err(|_| AppleJwsError::Malformed)?;
    serde_json::from_slice(&bytes).map_err(|_| AppleJwsError::Malformed)
}

/// Lenient base64/base64url decoder, like `base64ToBytes` in the TypeScript adapter: whitespace is
/// ignored, the URL-safe alphabet is accepted and padding is optional.
fn decode_base64(s: &str) -> Result<Vec<u8>, AppleJwsError> {
    let mut normalized = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            b'-' => normalized.push('+'),
            b'_' => normalized.push('/'),
            byte => normalized.push(byte as char),
        }
    }
    let body = normalized.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(body)
        .map_err(|_| AppleJwsError::Malformed)
}

fn pem_to_der(pem: &str) -> Result<Vec<u8>, AppleJwsError> {
    let mut body = String::with_capacity(pem.len());
    for line in pem.lines() {
        if line.starts_with("-----") {
            continue;
        }
        body.extend(line.chars().filter(|c| !c.is_whitespace()));
    }
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|_| AppleJwsError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_apple_root_parses() {
        let der = pem_to_der(APPLE_ROOT_CA_G3).expect("the embedded root is valid PEM");
        let cert = Certificate::from_der(&der).expect("the embedded root is a certificate");
        let subject = cert.tbs_certificate.subject.to_string();
        assert!(subject.contains("Apple Root CA - G3"), "{subject}");
        assert!(is_ca(&cert).expect("basic constraints parse"));
    }

    #[test]
    fn embedded_apple_root_has_the_published_fingerprint() {
        let der = pem_to_der(APPLE_ROOT_CA_G3).expect("the embedded root is valid PEM");
        let fingerprint = Sha256::digest(&der);
        let expected = [
            0x63, 0x34, 0x3a, 0xbf, 0xb8, 0x9a, 0x6a, 0x03, 0xeb, 0xb5, 0x7e, 0x9b, 0x3f, 0x5f,
            0xa7, 0xbe, 0x7c, 0x4f, 0x5c, 0x75, 0x6f, 0x30, 0x17, 0xb3, 0xa8, 0xc4, 0x88, 0xc3,
            0x65, 0x3e, 0x91, 0x79,
        ];
        assert_eq!(fingerprint.as_slice(), expected);
    }

    #[test]
    fn looks_like_jws_requires_three_base64url_parts() {
        assert!(looks_like_jws("eyJhbGciOiJFUzI1NiJ9.eyJhIjoxfQ.c2ln"));
        assert!(looks_like_jws("a.b.c"));
        assert!(looks_like_jws("A-b_9.x.z"));
        assert!(!looks_like_jws(""));
        assert!(!looks_like_jws("a.b"));
        assert!(!looks_like_jws("a.b.c.d"));
        assert!(!looks_like_jws("a..c"));
        assert!(!looks_like_jws(".b.c"));
        assert!(!looks_like_jws("a.b+c"));
        assert!(!looks_like_jws("a.b/c"));
    }
}
