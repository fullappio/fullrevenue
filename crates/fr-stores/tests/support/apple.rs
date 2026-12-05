//! Fixtures shared by the Apple integration tests: the payloads `apps/server/test/apple-fixtures.ts`
//! builds, a throwaway PKI shaped like Apple's, and signed JWS. No network and no real Apple
//! material: every key is generated here.

// Each integration test binary uses a different subset of these fixtures.
#![allow(dead_code)]

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer;
use p256::pkcs8::DecodePrivateKey;
use rcgen::{BasicConstraints, CertificateParams, CustomExtension, DnType, IsCa, Issuer, KeyPair};
use serde_json::{Value, json};

/// The app every fixture belongs to.
pub const BUNDLE: &str = "com.example.scanner";
/// 2026-09-01T12:00:00Z.
pub const T0: i64 = 1_788_264_000_000;
/// One day in milliseconds.
pub const DAY: i64 = 86_400_000;

const OID_APPLE_LEAF: &[u64] = &[1, 2, 840, 113_635, 100, 6, 11, 1];
const OID_APPLE_INTERMEDIATE: &[u64] = &[1, 2, 840, 113_635, 100, 6, 2, 1];
const VALID: ((i32, u8, u8), (i32, u8, u8)) = ((2020, 1, 1), (2040, 1, 1));

/// A test signing chain: leaf, intermediate and root, with Apple's marker OIDs.
pub struct Pki {
    pub root_der: Vec<u8>,
    /// Base64 DER for the JWS header, leaf first.
    pub x5c: Vec<String>,
    pub signer: SigningKey,
}

fn key() -> (KeyPair, SigningKey) {
    let key = KeyPair::generate().expect("generate a P-256 key");
    let secret =
        p256::SecretKey::from_pkcs8_der(&key.serialize_der()).expect("rcgen key is PKCS#8");
    (key, SigningKey::from(secret))
}

fn params(common_name: &str, ca: bool, oids: &[&[u64]]) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("certificate params");
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = if ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::ExplicitNoCa
    };
    params.not_before = rcgen::date_time_ymd(VALID.0.0, VALID.0.1, VALID.0.2);
    params.not_after = rcgen::date_time_ymd(VALID.1.0, VALID.1.1, VALID.1.2);
    for oid in oids {
        // Only the OID matters to the verifier; the extension content is not read.
        params
            .custom_extensions
            .push(CustomExtension::from_oid_content(oid, vec![0x05, 0x00]));
    }
    params
}

/// Root, intermediate and leaf like Apple's App Store signing chain.
pub fn make_pki() -> Pki {
    let (root_key, _) = key();
    let (intermediate_key, _) = key();
    let (leaf_key, leaf_signer) = key();

    let root_params = params("Test Root CA", true, &[]);
    let root_cert = root_params
        .self_signed(&root_key)
        .expect("self-sign the root");
    let root_issuer = Issuer::from_params(&root_params, &root_key);
    let intermediate_params = params("Test WWDR CA", true, &[OID_APPLE_INTERMEDIATE]);
    let intermediate_cert = intermediate_params
        .signed_by(&intermediate_key, &root_issuer)
        .expect("sign the intermediate");
    let intermediate_issuer = Issuer::from_params(&intermediate_params, &intermediate_key);
    let leaf_params = params("Test App Store Signing", false, &[OID_APPLE_LEAF]);
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &intermediate_issuer)
        .expect("sign the leaf");

    Pki {
        root_der: root_cert.der().to_vec(),
        x5c: [
            leaf_cert.der().to_vec(),
            intermediate_cert.der().to_vec(),
            root_cert.der().to_vec(),
        ]
        .iter()
        .map(|der| STANDARD.encode(der))
        .collect(),
        signer: leaf_signer,
    }
}

/// A signed transaction, like `transaction()` in the TypeScript fixtures.
pub fn transaction(over: Value) -> Value {
    let transaction_id = over
        .get("transactionId")
        .and_then(Value::as_str)
        .unwrap_or("2000000001");
    let mut payload = json!({
        "transactionId": transaction_id,
        "originalTransactionId": transaction_id,
        "bundleId": BUNDLE,
        "productId": "pro_monthly",
        "purchaseDate": T0,
        "originalPurchaseDate": T0,
        "expiresDate": T0 + 30 * DAY,
        "type": "Auto-Renewable Subscription",
        "inAppOwnershipType": "PURCHASED",
        "environment": "Production",
        "storefront": "USA",
        "price": 9990,
        "currency": "USD",
        "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

/// Signed renewal info, like `renewalInfo()` in the TypeScript fixtures.
pub fn renewal(over: Value) -> Value {
    let mut payload = json!({
        "originalTransactionId": "2000000001",
        "productId": "pro_monthly",
        "autoRenewProductId": "pro_monthly",
        "autoRenewStatus": 1,
        "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

fn merge(base: &mut Value, over: &Value) {
    let (Some(base), Some(over)) = (base.as_object_mut(), over.as_object()) else {
        return;
    };
    for (key, value) in over {
        if value.is_null() {
            base.remove(key);
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}

/// A compact ES256 JWS over `payload` with the test chain.
pub fn sign_jws(payload: &Value, pki: &Pki) -> String {
    let header = json!({ "alg": "ES256", "x5c": pki.x5c });
    let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).expect("header"));
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).expect("payload"));
    let signing_input = format!("{header}.{payload}");
    let signature: p256::ecdsa::Signature = pki.signer.sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    )
}

/// The `{ signedPayload }` body of a notification, like `notificationBody()`.
pub fn notification_body(
    pki: &Pki,
    notification_type: &str,
    subtype: Option<&str>,
    transaction: Option<&Value>,
    renewal: Option<&Value>,
    over: Value,
) -> String {
    let mut data = json!({
        "bundleId": BUNDLE,
        "environment": transaction
            .and_then(|transaction| transaction.get("environment"))
            .and_then(Value::as_str)
            .unwrap_or("Production"),
        "appAppleId": 1_234_567_890i64,
    });
    if let Some(transaction) = transaction {
        data["signedTransactionInfo"] = json!(sign_jws(transaction, pki));
    }
    if let Some(renewal) = renewal {
        data["signedRenewalInfo"] = json!(sign_jws(renewal, pki));
    }
    let mut payload = json!({
        "notificationType": notification_type,
        "notificationUUID": "6c4f6a9e-0000-4000-8000-000000000000",
        "version": "2.0",
        "signedDate": transaction
            .and_then(|transaction| transaction.get("signedDate"))
            .and_then(Value::as_i64)
            .unwrap_or(T0) + 1000,
        "data": data,
    });
    if let Some(subtype) = subtype {
        payload["subtype"] = json!(subtype);
    }
    merge(&mut payload, &over);
    format!("{{\"signedPayload\":\"{}\"}}", sign_jws(&payload, pki))
}

/// A PKCS#8 PEM `.p8` key like App Store Connect hands out.
pub fn make_p8() -> String {
    KeyPair::generate().expect("generate a key").serialize_pem()
}
