//! Ported from the App Store JWS tests in `apps/server/test/apple-fixtures.ts`: a throwaway PKI with
//! Apple's marker OIDs, a self-signed Xcode certificate, and compact ES256 JWS built in the test.
//!
//! No network and no real Apple material: every key is generated here.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use fr_stores::apple::{AppleJwsError, AppleJwsOptions, looks_like_jws, verify_apple_jws};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer;
use p256::pkcs8::DecodePrivateKey;
use rcgen::{BasicConstraints, CertificateParams, CustomExtension, DnType, IsCa, Issuer, KeyPair};
use serde_json::{Value, json};

/// 2026-09-01T12:00:00Z, the `signedDate` the TypeScript fixtures use.
const SIGNED_DATE: i64 = 1_788_264_000_000;

const OID_APPLE_LEAF: &[u64] = &[1, 2, 840, 113_635, 100, 6, 11, 1];
const OID_APPLE_INTERMEDIATE: &[u64] = &[1, 2, 840, 113_635, 100, 6, 2, 1];

const VALID: ((i32, u8, u8), (i32, u8, u8)) = ((2020, 1, 1), (2040, 1, 1));

type Validity = ((i32, u8, u8), (i32, u8, u8));

struct Pki {
    root_der: Vec<u8>,
    x5c: Vec<Vec<u8>>,
    signer: SigningKey,
}

#[derive(Clone, Copy)]
struct PkiOptions {
    leaf_oid: bool,
    intermediate_oid: bool,
    leaf_validity: Validity,
    /// Apple Root CA - G3 is a P-384 key that signs a P-256 intermediate with SHA-384; cover that
    /// shape rather than only P-256/SHA-256 roots.
    p384_root: bool,
}

impl Default for PkiOptions {
    fn default() -> Self {
        Self {
            leaf_oid: true,
            intermediate_oid: true,
            leaf_validity: VALID,
            p384_root: false,
        }
    }
}

fn key() -> (KeyPair, SigningKey) {
    let key = KeyPair::generate().expect("generate a P-256 key");
    let secret =
        p256::SecretKey::from_pkcs8_der(&key.serialize_der()).expect("rcgen key is PKCS#8");
    (key, SigningKey::from(secret))
}

fn params(common_name: &str, ca: bool, oids: &[&[u64]], validity: Validity) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("certificate params");
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = if ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::ExplicitNoCa
    };
    params.not_before = rcgen::date_time_ymd(validity.0.0, validity.0.1, validity.0.2);
    params.not_after = rcgen::date_time_ymd(validity.1.0, validity.1.1, validity.1.2);
    for oid in oids {
        // The extension content is irrelevant to the verifier, only the OID is checked.
        params
            .custom_extensions
            .push(CustomExtension::from_oid_content(oid, vec![0x05, 0x00]));
    }
    params
}

fn make_pki(options: PkiOptions) -> Pki {
    let root_key = if options.p384_root {
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).expect("generate a P-384 root key")
    } else {
        key().0
    };
    let (intermediate_key, _) = key();
    let (leaf_key, leaf_signer) = key();

    let root_params = params("Test Root CA", true, &[], VALID);
    let root_cert = root_params
        .self_signed(&root_key)
        .expect("self-sign the root");
    let root_issuer = Issuer::from_params(&root_params, &root_key);

    let intermediate_oids: Vec<&[u64]> = if options.intermediate_oid {
        vec![OID_APPLE_INTERMEDIATE]
    } else {
        Vec::new()
    };
    let intermediate_params = params("Test WWDR CA", true, &intermediate_oids, VALID);
    let intermediate_cert = intermediate_params
        .signed_by(&intermediate_key, &root_issuer)
        .expect("sign the intermediate");
    let intermediate_issuer = Issuer::from_params(&intermediate_params, &intermediate_key);

    let leaf_oids: Vec<&[u64]> = if options.leaf_oid {
        vec![OID_APPLE_LEAF]
    } else {
        Vec::new()
    };
    let leaf_params = params(
        "Test App Store Signing",
        false,
        &leaf_oids,
        options.leaf_validity,
    );
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &intermediate_issuer)
        .expect("sign the leaf");

    Pki {
        root_der: root_cert.der().to_vec(),
        x5c: vec![
            leaf_cert.der().to_vec(),
            intermediate_cert.der().to_vec(),
            root_cert.der().to_vec(),
        ],
        signer: leaf_signer,
    }
}

fn options() -> AppleJwsOptions {
    AppleJwsOptions::new(
        DateTime::<Utc>::from_timestamp_millis(SIGNED_DATE).expect("valid signed date"),
    )
}

fn options_for(pki: &Pki) -> AppleJwsOptions {
    options().with_apple_roots(vec![pki.root_der.clone()])
}

fn payload(environment: &str) -> Value {
    json!({
        "transactionId": "2000000001",
        "bundleId": "com.example.scanner",
        "productId": "pro_monthly",
        "environment": environment,
        "signedDate": SIGNED_DATE,
    })
}

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn sign_with_header(header: Value, payload: &Value, signer: &SigningKey) -> String {
    let header = base64url(&serde_json::to_vec(&header).expect("header JSON"));
    let payload = base64url(&serde_json::to_vec(payload).expect("payload JSON"));
    let signing_input = format!("{header}.{payload}");
    let signature: p256::ecdsa::Signature = signer.sign(signing_input.as_bytes());
    format!("{signing_input}.{}", base64url(&signature.to_bytes()))
}

fn sign_jws(payload: &Value, x5c: &[Vec<u8>], signer: &SigningKey) -> String {
    let x5c: Vec<String> = x5c.iter().map(|der| b64(der)).collect();
    sign_with_header(json!({ "alg": "ES256", "x5c": x5c }), payload, signer)
}

fn error(jws: &str, opts: &AppleJwsOptions) -> AppleJwsError {
    verify_apple_jws::<Value>(jws, opts).expect_err("the JWS must be rejected")
}

#[test]
fn verifies_a_valid_chain_and_returns_the_payload() {
    let pki = make_pki(PkiOptions::default());
    let jws = sign_jws(&payload("Production"), &pki.x5c, &pki.signer);

    #[derive(serde::Deserialize)]
    struct Transaction {
        #[serde(rename = "transactionId")]
        transaction_id: String,
        environment: String,
    }

    let transaction: Transaction =
        verify_apple_jws(&jws, &options_for(&pki)).expect("a valid chain");
    assert_eq!(transaction.transaction_id, "2000000001");
    assert_eq!(transaction.environment, "Production");
}

#[test]
fn verifies_a_chain_with_an_apple_shaped_p384_root() {
    // Apple Root CA - G3 is P-384 and signs the P-256 WWDR intermediate with SHA-384. The chain
    // includes the root, so both the P-256 and the P-384 signature checks run.
    let pki = make_pki(PkiOptions {
        p384_root: true,
        ..PkiOptions::default()
    });
    let jws = sign_jws(&payload("Production"), &pki.x5c, &pki.signer);

    let value: Value = verify_apple_jws(&jws, &options_for(&pki)).expect("a P-384 root chain");
    assert_eq!(value["transactionId"], "2000000001");
}

#[test]
fn uses_signed_date_not_the_caller_clock() {
    // The leaf is only valid during 2020, while the caller's clock is 2026.
    let pki = make_pki(PkiOptions {
        leaf_validity: ((2020, 1, 1), (2021, 1, 1)),
        ..PkiOptions::default()
    });
    // 2020-05-31T00:00:00Z, inside the leaf's validity.
    let mut signed = payload("Production");
    signed["signedDate"] = json!(1_590_000_000_000_i64);
    let jws = sign_jws(&signed, &pki.x5c, &pki.signer);
    let value: Value =
        verify_apple_jws(&jws, &options_for(&pki)).expect("signedDate wins over the clock");
    assert_eq!(value["signedDate"], 1_590_000_000_000_i64);

    // No signedDate: the caller clock is used and the same payload is rejected.
    signed.as_object_mut().expect("object").remove("signedDate");
    let jws = sign_jws(&signed, &pki.x5c, &pki.signer);
    assert_eq!(
        error(&jws, &options_for(&pki)),
        AppleJwsError::CertificateNotValid
    );
}

#[test]
fn rejects_a_wrong_jws_signature() {
    let pki = make_pki(PkiOptions::default());
    let (_, other_signer) = key();
    let jws = sign_jws(&payload("Production"), &pki.x5c, &other_signer);

    assert_eq!(
        error(&jws, &options_for(&pki)),
        AppleJwsError::InvalidSignature
    );
    assert_eq!(
        error(&jws, &options_for(&pki)).to_string(),
        "Invalid JWS: signature verification failed"
    );
}

#[test]
fn rejects_a_two_certificate_chain() {
    let pki = make_pki(PkiOptions::default());
    let jws = sign_jws(&payload("Production"), &pki.x5c[..2], &pki.signer);

    assert_eq!(error(&jws, &options()), AppleJwsError::ChainLength);
    assert_eq!(
        error(&jws, &options()).to_string(),
        "Apple JWS chains have exactly 3 certificates"
    );
}

#[test]
fn rejects_an_expired_or_not_yet_valid_leaf() {
    let expired = make_pki(PkiOptions {
        leaf_validity: ((2020, 1, 1), (2021, 1, 1)),
        ..PkiOptions::default()
    });
    let jws = sign_jws(&payload("Production"), &expired.x5c, &expired.signer);
    assert_eq!(error(&jws, &options()), AppleJwsError::CertificateNotValid);

    let future = make_pki(PkiOptions {
        leaf_validity: ((2030, 1, 1), (2040, 1, 1)),
        ..PkiOptions::default()
    });
    let jws = sign_jws(&payload("Production"), &future.x5c, &future.signer);
    assert_eq!(error(&jws, &options()), AppleJwsError::CertificateNotValid);
    assert_eq!(
        error(&jws, &options()).to_string(),
        "A certificate in the chain is expired or not yet valid"
    );
}

#[test]
fn rejects_a_leaf_or_intermediate_without_apples_marker_oid() {
    let leaf = make_pki(PkiOptions {
        leaf_oid: false,
        ..PkiOptions::default()
    });
    let jws = sign_jws(&payload("Production"), &leaf.x5c, &leaf.signer);
    assert_eq!(
        error(&jws, &options()),
        AppleJwsError::NotAppStoreCertificates
    );

    let intermediate = make_pki(PkiOptions {
        intermediate_oid: false,
        ..PkiOptions::default()
    });
    let jws = sign_jws(
        &payload("Production"),
        &intermediate.x5c,
        &intermediate.signer,
    );
    assert_eq!(
        error(&jws, &options()),
        AppleJwsError::NotAppStoreCertificates
    );
    assert_eq!(
        error(&jws, &options()).to_string(),
        "The certificates are not App Store certificates"
    );
}

#[test]
fn rejects_a_broken_chain() {
    let pki = make_pki(PkiOptions::default());
    let other = make_pki(PkiOptions::default());
    let x5c = vec![pki.x5c[0].clone(), other.x5c[1].clone(), pki.x5c[2].clone()];
    let jws = sign_jws(&payload("Production"), &x5c, &pki.signer);

    assert_eq!(error(&jws, &options()), AppleJwsError::BrokenChain);
    assert_eq!(
        error(&jws, &options()).to_string(),
        "The certificate chain is broken"
    );
}

#[test]
fn rejects_a_chain_that_does_not_reach_apple_root() {
    let pki = make_pki(PkiOptions::default());
    let jws = sign_jws(&payload("Production"), &pki.x5c, &pki.signer);

    assert_eq!(error(&jws, &options()), AppleJwsError::UntrustedRoot);
    assert_eq!(
        error(&jws, &options()).to_string(),
        "The certificate chain does not lead to a trusted root"
    );
}

#[test]
fn xcode_payloads_verify_only_against_the_app_certificate() {
    let (xcode_key, xcode_signer) = key();
    let xcode_params = params("StoreKit Testing in Xcode", true, &[], VALID);
    let xcode_cert = xcode_params
        .self_signed(&xcode_key)
        .expect("self-sign the Xcode certificate");
    let xcode_der = xcode_cert.der().to_vec();
    let jws = sign_jws(
        &payload("Xcode"),
        std::slice::from_ref(&xcode_der),
        &xcode_signer,
    );

    // Without the app's root: refused, like the TypeScript adapter.
    assert_eq!(error(&jws, &options()), AppleJwsError::MissingXcodeRoot);
    assert_eq!(
        error(&jws, &options()).to_string(),
        "Xcode StoreKit testing transactions need the app's StoreKit test certificate"
    );

    // With the app's root: verified.
    let trusted = options().with_xcode_roots(vec![xcode_der]);
    let value: Value = verify_apple_jws(&jws, &trusted).expect("Xcode payload verifies");
    assert_eq!(value["environment"], "Xcode");

    // With an unrelated root: untrusted.
    let pki = make_pki(PkiOptions::default());
    let unrelated = options().with_xcode_roots(vec![pki.root_der.clone()]);
    assert_eq!(error(&jws, &unrelated), AppleJwsError::UntrustedRoot);

    // Xcode roots never make a production chain trusted.
    let production = sign_jws(&payload("Production"), &pki.x5c, &pki.signer);
    assert_eq!(
        error(&production, &options().with_xcode_roots(vec![pki.root_der])),
        AppleJwsError::UntrustedRoot
    );
}

#[test]
fn detects_xcode_from_a_nested_notification_environment() {
    let (xcode_key, xcode_signer) = key();
    let xcode_params = params("StoreKit Testing in Xcode", true, &[], VALID);
    let xcode_cert = xcode_params
        .self_signed(&xcode_key)
        .expect("self-sign the Xcode certificate");
    let xcode_der = xcode_cert.der().to_vec();

    let mut notification = payload("Xcode");
    notification
        .as_object_mut()
        .expect("object")
        .remove("environment");
    notification["data"] = json!({ "environment": "LocalTesting" });
    let jws = sign_jws(
        &notification,
        std::slice::from_ref(&xcode_der),
        &xcode_signer,
    );

    let value: Value = verify_apple_jws(&jws, &options().with_xcode_roots(vec![xcode_der]))
        .expect("nested Xcode environment is detected");
    assert_eq!(value["data"]["environment"], "LocalTesting");
}

#[test]
fn rejects_malformed_jws_shapes() {
    let pki = make_pki(PkiOptions::default());
    let payload = payload("Production");

    assert_eq!(error("not-a-jws", &options()), AppleJwsError::NotAJws);
    assert_eq!(error("not-a-jws", &options()).to_string(), "Not a JWS");

    // Header without alg.
    let jws = sign_with_header(
        json!({ "x5c": pki.x5c.iter().map(|der| b64(der)).collect::<Vec<_>>() }),
        &payload,
        &pki.signer,
    );
    assert_eq!(error(&jws, &options()), AppleJwsError::UnsupportedAlgorithm);

    // Header without x5c.
    let jws = sign_with_header(json!({ "alg": "ES256" }), &payload, &pki.signer);
    assert_eq!(
        error(&jws, &options()),
        AppleJwsError::MissingCertificateChain
    );

    // Empty x5c.
    let jws = sign_with_header(json!({ "alg": "ES256", "x5c": [] }), &payload, &pki.signer);
    assert_eq!(
        error(&jws, &options()),
        AppleJwsError::MissingCertificateChain
    );

    // A certificate that is not DER.
    let mut broken = pki.x5c.clone();
    broken[0] = vec![0x30, 0x00];
    let jws = sign_jws(&payload, &broken, &pki.signer);
    assert_eq!(error(&jws, &options()), AppleJwsError::Malformed);
    assert_eq!(error(&jws, &options()).to_string(), "Malformed JWS");
}

#[test]
fn error_messages_match_the_typescript_adapter() {
    let cases = [
        (AppleJwsError::NotAJws, "Not a JWS"),
        (
            AppleJwsError::UnsupportedAlgorithm,
            "Unsupported JWS algorithm",
        ),
        (
            AppleJwsError::MissingCertificateChain,
            "The JWS has no certificate chain",
        ),
        (
            AppleJwsError::ChainLength,
            "Apple JWS chains have exactly 3 certificates",
        ),
        (
            AppleJwsError::NotAppStoreCertificates,
            "The certificates are not App Store certificates",
        ),
        (
            AppleJwsError::CertificateNotValid,
            "A certificate in the chain is expired or not yet valid",
        ),
        (
            AppleJwsError::BrokenChain,
            "The certificate chain is broken",
        ),
        (
            AppleJwsError::UntrustedRoot,
            "The certificate chain does not lead to a trusted root",
        ),
        (AppleJwsError::Malformed, "Malformed JWS"),
        (
            AppleJwsError::MissingXcodeRoot,
            "Xcode StoreKit testing transactions need the app's StoreKit test certificate",
        ),
        (
            AppleJwsError::InvalidSignature,
            "Invalid JWS: signature verification failed",
        ),
    ];

    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn looks_like_jws_accepts_only_three_base64url_parts() {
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
