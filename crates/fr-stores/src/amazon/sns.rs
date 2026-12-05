//! Amazon SNS message signatures (Appstore Real-time Notifications).
//!
//! Ported from `apps/server/src/stores/amazon/sns.ts`:
//!
//! - the signing certificate must come from an SNS host over HTTPS
//!   (`sns.<region>.amazonaws.com`, also `.com.cn`) with a `.pem` path — a looser pattern would also
//!   accept an S3 bucket named `sns`;
//! - the canonical string AWS signs is a selected set of keys in byte order, each `Key\nValue\n`;
//! - the signature is RSA PKCS#1 v1.5 over SHA-1 (`SignatureVersion` 1) or SHA-256 (version 2);
//! - the certificate must be valid at the injected clock.
//!
//! The certificate fetch and the `SubscribeURL` confirmation are the caller's (they need the
//! deployment's outbound HTTP); this module is pure: it takes the PEM the caller fetched.

use base64::Engine as _;
use chrono::{DateTime, NaiveDate, Utc};
use rsa::RsaPublicKey;
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::Sha256;
use x509_cert::Certificate;
use x509_cert::der::Decode;
use x509_cert::spki::ObjectIdentifier;

/// `rsaEncryption`, the only key type an SNS certificate may hold.
const OID_RSA_ENCRYPTION: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");

/// An SNS message body. SNS adds fields over time, which are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnsMessage {
    #[serde(rename = "Type")]
    pub kind: String,
    #[serde(rename = "MessageId")]
    pub message_id: String,
    #[serde(rename = "TopicArn")]
    pub topic_arn: String,
    #[serde(rename = "Message")]
    pub message: String,
    #[serde(rename = "Timestamp")]
    pub timestamp: String,
    #[serde(rename = "SignatureVersion")]
    pub signature_version: String,
    #[serde(rename = "Signature")]
    pub signature: String,
    #[serde(rename = "SigningCertURL")]
    pub signing_cert_url: String,
    #[serde(rename = "Subject")]
    pub subject: Option<String>,
    #[serde(rename = "Token")]
    pub token: Option<String>,
    #[serde(rename = "SubscribeURL")]
    pub subscribe_url: Option<String>,
    #[serde(rename = "UnsubscribeURL")]
    pub unsubscribe_url: Option<String>,
}

/// An SNS verification failure. `transient` is true when AWS could not be reached: the caller
/// answers 503 so SNS retries, instead of rejecting the message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SnsError {
    pub message: String,
    pub transient: bool,
}

impl SnsError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: false,
        }
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: true,
        }
    }
}

/// True for `https://sns.<region>.amazonaws.com/…​.pem` and the China partition, with no port, user
/// or password.
pub fn is_sns_host(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && is_sns_hostname(parsed.host_str().unwrap_or_default())
}

/// A host label that is an AWS region: `us-east-1`, `eu-central-1`, `us-gov-west-1`,
/// `cn-north-1`, `us-iso-east-1`.
fn is_sns_hostname(host: &str) -> bool {
    let Some(host) = host.strip_prefix("sns.") else {
        return false;
    };
    let host = host
        .strip_suffix(".amazonaws.com.cn")
        .or_else(|| host.strip_suffix(".amazonaws.com"));
    let Some(region) = host else {
        return false;
    };
    // `[a-z]{2}(-gov|-iso[a-z]?)?-[a-z]+-\d{1,2}`
    let mut parts = region.split('-');
    let Some(area) = parts.next() else {
        return false;
    };
    if area.len() != 2 || !area.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let mut rest: Vec<&str> = parts.collect();
    // Optional `gov` / `iso` / `iso-a` label between the area and the direction.
    if matches!(rest.first().copied(), Some("gov")) {
        rest.remove(0);
    } else if let Some(label) = rest.first().copied()
        && label.starts_with("iso")
        && (label == "iso"
            || (label.len() == 5 && label[3..].bytes().all(|b| b.is_ascii_lowercase())))
    {
        rest.remove(0);
    }
    // A direction and a number: `east-1`, `west-2`, `central-1`.
    if rest.len() != 2 {
        return false;
    }
    let direction = rest[0];
    if direction.is_empty() || !direction.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let number = rest[1];
    !number.is_empty() && number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit())
}

/// Parses an SNS body; `None` when it is not one (the fields the signature covers are strings).
pub fn parse_sns(raw: &str) -> Option<SnsMessage> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    for key in ["Type", "MessageId", "Signature", "SigningCertURL"] {
        if !object.get(key).is_some_and(serde_json::Value::is_string) {
            return None;
        }
    }
    serde_json::from_value(value).ok()
}

/// The canonical string AWS signs: selected keys in byte order, each `Key\nValue\n`.
///
/// A `Notification` signs `Message`, `MessageId`, `Subject` (only when the field is present),
/// `Timestamp`, `TopicArn`, `Type`; every other message type signs `Message`, `MessageId`,
/// `SubscribeURL`, `Timestamp`, `Token`, `TopicArn`, `Type`.
pub fn string_to_sign(message: &SnsMessage) -> String {
    let mut out = String::new();
    let mut push = |key: &str, value: &str| {
        out.push_str(key);
        out.push('\n');
        out.push_str(value);
        out.push('\n');
    };
    push("Message", &message.message);
    push("MessageId", &message.message_id);
    if message.kind == "Notification" {
        if let Some(subject) = &message.subject {
            push("Subject", subject);
        }
    } else {
        push(
            "SubscribeURL",
            message.subscribe_url.as_deref().unwrap_or(""),
        );
    }
    push("Timestamp", &message.timestamp);
    if message.kind != "Notification" {
        push("Token", message.token.as_deref().unwrap_or(""));
    }
    push("TopicArn", &message.topic_arn);
    push("Type", &message.kind);
    out
}

/// Checks the version and certificate URL before the caller fetches the certificate.
pub fn check_envelope(message: &SnsMessage) -> Result<(), SnsError> {
    if message.signature_version != "1" && message.signature_version != "2" {
        return Err(SnsError::new(format!(
            "Unsupported SNS SignatureVersion {}",
            message.signature_version
        )));
    }
    if !is_sns_host(&message.signing_cert_url)
        || !message
            .signing_cert_url
            .split('?')
            .next()
            .is_some_and(|path| path.ends_with(".pem"))
    {
        return Err(SnsError::new(
            "SigningCertURL is not an Amazon SNS certificate URL",
        ));
    }
    Ok(())
}

/// Verifies an SNS message against the PEM certificate its `SigningCertURL` served.
pub fn verify_sns(
    message: &SnsMessage,
    certificate_pem: &str,
    now: DateTime<Utc>,
) -> Result<(), SnsError> {
    check_envelope(message)?;
    let der = pem_to_der(certificate_pem)
        .ok_or_else(|| SnsError::new("The SNS signing certificate is not a PEM certificate"))?;
    let certificate = Certificate::from_der(&der)
        .map_err(|_| SnsError::new("The SNS signing certificate is not a PEM certificate"))?;
    let not_before = cert_time(&certificate, true)?;
    let not_after = cert_time(&certificate, false)?;
    if now < not_before || now > not_after {
        return Err(SnsError::new(
            "The SNS signing certificate is not valid now",
        ));
    }
    let spki = &certificate.tbs_certificate.subject_public_key_info;
    if spki.algorithm.oid != OID_RSA_ENCRYPTION {
        return Err(SnsError::new(
            "The SNS signing certificate does not hold an RSA key",
        ));
    }
    let key = RsaPublicKey::from_pkcs1_der(spki.subject_public_key.raw_bytes())
        .map_err(|_| SnsError::new("The SNS signing certificate does not hold an RSA key"))?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(message.signature.trim())
        .map_err(|_| SnsError::new("The SNS signature is not base64"))?;
    let signature = Signature::try_from(signature.as_slice())
        .map_err(|_| SnsError::new("Bad SNS signature"))?;
    let signed = string_to_sign(message);
    let valid = if message.signature_version == "1" {
        VerifyingKey::<Sha1>::new(key).verify(signed.as_bytes(), &signature)
    } else {
        VerifyingKey::<Sha256>::new(key).verify(signed.as_bytes(), &signature)
    };
    valid.map_err(|_| SnsError::new("The SNS signature does not match the message"))
}

/// The certificate's `notBefore` (or `notAfter`) as a UTC instant.
fn cert_time(certificate: &Certificate, start: bool) -> Result<DateTime<Utc>, SnsError> {
    let validity = &certificate.tbs_certificate.validity;
    let time = if start {
        validity.not_before
    } else {
        validity.not_after
    };
    let time = time.to_date_time();
    let date = NaiveDate::from_ymd_opt(time.year().into(), time.month().into(), time.day().into())
        .and_then(|date| {
            date.and_hms_opt(
                time.hour().into(),
                time.minutes().into(),
                time.seconds().into(),
            )
        })
        .ok_or_else(|| SnsError::new("The SNS signing certificate is not valid now"))?;
    Ok(date.and_utc())
}

/// Strips the PEM markers and decodes the body leniently (whitespace ignored).
fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let body = pem
        .replace("-----BEGIN CERTIFICATE-----", "")
        .replace("-----END CERTIFICATE-----", "");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact.trim_end_matches('='))
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(compact.trim_end_matches('='))
                .ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use rsa::pkcs8::EncodePublicKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, pkcs1v15::SigningKey};
    use std::str::FromStr;
    use std::time::Duration;
    use x509_cert::builder::{Builder, Profile};
    use x509_cert::der::EncodePem;
    use x509_cert::der::pem::LineEnding;
    use x509_cert::name::Name;
    use x509_cert::serial_number::SerialNumber;
    use x509_cert::spki::SubjectPublicKeyInfoOwned;
    use x509_cert::time::Validity;

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    /// A self-signed RSA certificate for `sns.us-east-1.amazonaws.com`, valid from 2020 to 2040.
    fn certificate(private: &RsaPrivateKey) -> String {
        let public = SubjectPublicKeyInfoOwned::try_from(
            private
                .to_public_key()
                .to_public_key_der()
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let signer = SigningKey::<Sha256>::new(private.clone());
        let params = x509_cert::builder::CertificateBuilder::new(
            Profile::Root,
            SerialNumber::from(7u32),
            Validity::from_now(Duration::from_secs(60 * 60 * 24 * 365 * 20)).unwrap(),
            Name::from_str("CN=sns.us-east-1.amazonaws.com").unwrap(),
            public,
            &signer,
        )
        .unwrap();
        let certificate = params.build::<rsa::pkcs1v15::Signature>().unwrap();
        certificate.to_pem(LineEnding::LF).unwrap()
    }

    fn message(version: &str) -> SnsMessage {
        SnsMessage {
            kind: "Notification".to_owned(),
            message_id: "8f0d1a3b".to_owned(),
            topic_arn: "arn:aws:sns:us-east-1:123456789012:rd".to_owned(),
            message: "{\"notificationType\":\"PURCHASED\"}".to_owned(),
            timestamp: "2026-09-01T12:00:00.000Z".to_owned(),
            signature_version: version.to_owned(),
            signature: String::new(),
            signing_cert_url: "https://sns.us-east-1.amazonaws.com/SimpleNotificationService.pem"
                .to_owned(),
            subject: None,
            token: None,
            subscribe_url: None,
            unsubscribe_url: None,
        }
    }

    fn signed(private: &RsaPrivateKey, mut message: SnsMessage) -> SnsMessage {
        let signed = string_to_sign(&message);
        let signature = if message.signature_version == "1" {
            let key = SigningKey::<Sha1>::new(private.clone());
            key.sign(signed.as_bytes()).to_vec()
        } else {
            let key = SigningKey::<Sha256>::new(private.clone());
            key.sign(signed.as_bytes()).to_vec()
        };
        message.signature = STANDARD.encode(signature);
        message
    }

    fn key() -> RsaPrivateKey {
        RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap()
    }

    #[test]
    fn the_canonical_string_lists_the_signed_keys_in_order() {
        let message = SnsMessage {
            kind: "SubscriptionConfirmation".to_owned(),
            message_id: "m".to_owned(),
            topic_arn: "arn:aws:sns:us-east-1:1:t".to_owned(),
            message: "hello".to_owned(),
            timestamp: "t".to_owned(),
            signature_version: "1".to_owned(),
            signature: "s".to_owned(),
            signing_cert_url: "u".to_owned(),
            subscribe_url: Some(
                "https://sns.us-east-1.amazonaws.com/?Action=ConfirmSubscription".to_owned(),
            ),
            token: Some("tok".to_owned()),
            ..SnsMessage::default()
        };
        assert_eq!(
            string_to_sign(&message),
            "Message\nhello\nMessageId\nm\nSubscribeURL\nhttps://sns.us-east-1.amazonaws.com/?Action=ConfirmSubscription\nTimestamp\nt\nToken\ntok\nTopicArn\narn:aws:sns:us-east-1:1:t\nType\nSubscriptionConfirmation\n"
        );
        // A notification with no subject does not sign an empty one.
        let mut notification = message.clone();
        notification.kind = "Notification".to_owned();
        notification.subject = None;
        assert_eq!(
            string_to_sign(&notification),
            "Message\nhello\nMessageId\nm\nTimestamp\nt\nTopicArn\narn:aws:sns:us-east-1:1:t\nType\nNotification\n"
        );
        notification.subject = Some("s".to_owned());
        assert!(string_to_sign(&notification).contains("MessageId\nm\nSubject\ns\nTimestamp"));
    }

    #[test]
    fn sns_hosts_are_region_hosts_only() {
        for good in [
            "https://sns.us-east-1.amazonaws.com/SimpleNotificationService.pem",
            "https://sns.eu-central-1.amazonaws.com/x.pem",
            "https://sns.us-gov-west-1.amazonaws.com/x.pem",
            "https://sns.cn-north-1.amazonaws.com.cn/x.pem",
            "https://sns.us-iso-east-1.amazonaws.com/x.pem",
        ] {
            assert!(is_sns_host(good), "{good}");
        }
        for bad in [
            "http://sns.us-east-1.amazonaws.com/x.pem",
            "https://sns.s3.amazonaws.com/x.pem",
            "https://sns.us-east-1.amazonaws.com.evil.example/x.pem",
            "https://sns.us-east-1.amazonaws.com:8443/x.pem",
            "https://user@sns.us-east-1.amazonaws.com/x.pem",
            "https://example.com/x.pem",
        ] {
            assert!(!is_sns_host(bad), "{bad}");
        }
    }

    #[test]
    fn a_version_2_notification_verifies_and_a_tampered_one_does_not() {
        let private = key();
        let pem = certificate(&private);
        let now = Utc::now();
        let message = signed(&private, message("2"));
        verify_sns(&message, &pem, now).expect("a valid SNS signature");

        let mut tampered = message.clone();
        tampered.message = "{\"notificationType\":\"CANCELED\"}".to_owned();
        assert_eq!(
            verify_sns(&tampered, &pem, now).unwrap_err().message,
            "The SNS signature does not match the message"
        );

        let mut signature = message.clone();
        signature.signature = "not base64".to_owned();
        assert_eq!(
            verify_sns(&signature, &pem, now).unwrap_err().message,
            "The SNS signature is not base64"
        );
    }

    #[test]
    fn a_sha1_signature_verifies_under_version_1() {
        let private = key();
        let pem = certificate(&private);
        let now = Utc::now();
        verify_sns(&signed(&private, message("1")), &pem, now)
            .expect("a valid SHA-1 SNS signature");
        // A version 1 message signed with SHA-256 does not verify.
        let mut wrong = message("1");
        let key = SigningKey::<Sha256>::new(private.clone());
        let signature = key.sign(string_to_sign(&wrong).as_bytes());
        wrong.signature = STANDARD.encode(signature.to_vec());
        assert!(verify_sns(&wrong, &pem, now).is_err());
    }

    #[test]
    fn a_certificate_outside_its_validity_fails() {
        let private = key();
        let pem = certificate(&private);
        let signed = signed(&private, message("2"));
        assert_eq!(
            verify_sns(&signed, &pem, utc("2060-01-01T00:00:00Z"))
                .unwrap_err()
                .message,
            "The SNS signing certificate is not valid now"
        );
    }

    #[test]
    fn the_envelope_is_checked_before_any_certificate_is_fetched() {
        let mut wrong_version = message("3");
        assert_eq!(
            check_envelope(&wrong_version).unwrap_err().message,
            "Unsupported SNS SignatureVersion 3"
        );
        wrong_version.signature_version = "2".to_owned();
        wrong_version.signing_cert_url = "https://sns.s3.amazonaws.com/x.pem".to_owned();
        assert_eq!(
            check_envelope(&wrong_version).unwrap_err().message,
            "SigningCertURL is not an Amazon SNS certificate URL"
        );
        wrong_version.signing_cert_url = "https://sns.us-east-1.amazonaws.com/cert.txt".to_owned();
        assert!(check_envelope(&wrong_version).is_err());
        // A body that is not an SNS message at all (no Type, no MessageId, no signature).
        assert!(parse_sns("{\"hello\":1}").is_none());
        assert!(parse_sns("not json").is_none());
        assert_eq!(parse_sns("{\"Type\":\"Notification\",\"MessageId\":\"m\",\"Signature\":\"s\",\"SigningCertURL\":\"u\"}").unwrap().kind, "Notification");
    }

    #[test]
    fn a_certificate_from_another_key_does_not_verify() {
        let private = key();
        let other = key();
        let pem = certificate(&private);
        assert!(verify_sns(&signed(&other, message("2")), &pem, Utc::now()).is_err());
        // `Certificate::from_der` on a PEM body fails.
        assert_eq!(
            verify_sns(&message("2"), "not a certificate", Utc::now())
                .unwrap_err()
                .message,
            "The SNS signing certificate is not a PEM certificate"
        );
        let _ = other.n().bits();
    }
}
