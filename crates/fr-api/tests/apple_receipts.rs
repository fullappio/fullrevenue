//! `POST /v1/receipts` with an App Store app's key against a real database, with a throwaway
//! Apple-shaped signing chain and a fake App Store Server API behind the injected gateway.
//!
//! Mirrors `apps/server/test/apple.test.ts` (`stores/apple/index.ts` `verify`, `fromServerApi`,
//! `verifyAppReceipt`, `verifyXcodeReceipt`; `services/credential-health.ts`):
//! - StoreKit 2: a production subscription grants the entitlement and records INITIAL_PURCHASE,
//!   posting it again records nothing; free trials and paid intro offers; a consumable is
//!   `should_consume`, a non-consumable unlocks for life; family sharing; a revoked transaction is a
//!   refund; sandbox; another bundle id, a tampered payload, an untrusted chain, an expired
//!   certificate, certificates without Apple's markers, garbage and a renewal info posted as a
//!   transaction are 400 `7103` and record nothing;
//! - StoreKit 1: an unsigned receipt is refused with 500 `7234` (and the app's credentials marked
//!   failing, as the TypeScript does), `allow_unsigned_receipts` maps the latest period of each
//!   chain and the one-time purchases, trial and intro flags, another bundle, an Xcode receipt and
//!   bytes that are not a receipt are 400 `7103`, an empty receipt is an empty customer;
//! - App Store Server API: history (two pages) and statuses give the latest renewal, auto-renew off
//!   and one-time purchases with an App Store Connect JWT; billing retry with a grace period; a
//!   StoreKit 1 receipt names a transaction and a production 404 retries the sandbox; an unknown
//!   receipt is invalid; a refused key is 500 `7234` and marks the credentials failing; incomplete
//!   credentials are 500 `7234`; an outage or a network failure is 503 `7101`; a verified StoreKit 2
//!   transaction Apple does not know yet is granted from the signed transaction;
//! - Xcode StoreKit testing receipts are trusted only with the app's StoreKit test certificate.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use fr_api::{AppState, AppleFuture, AppleGateway};
use fr_db::{Client, Executor};
use fr_stores::apple::api::{AppleRequest, AppleResponse};
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer;
use p256::pkcs8::DecodePrivateKey;
use rcgen::{BasicConstraints, CertificateParams, CustomExtension, DnType, IsCa, Issuer, KeyPair};
use serde_json::{Value, json};
use tower::ServiceExt;

/// 2026-09-01T12:00:00Z, the first purchase in every fixture.
const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_apple_rcpt";
const KEY: &str = "appl_rcpt_key";
const BUNDLE: &str = "com.example.scanner";

const SEED: &str = include_str!("sqlite/apple_receipts_seed.sql");

fn ms(value: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(value).expect("a valid timestamp")
}

fn iso(value: i64) -> String {
    ms(value).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

// ---- A throwaway PKI shaped like Apple's -------------------------------------------------------

const OID_APPLE_LEAF: &[u64] = &[1, 2, 840, 113_635, 100, 6, 11, 1];
const OID_APPLE_INTERMEDIATE: &[u64] = &[1, 2, 840, 113_635, 100, 6, 2, 1];

struct Pki {
    root_der: Vec<u8>,
    x5c: Vec<String>,
    signer: SigningKey,
}

fn key() -> (KeyPair, SigningKey) {
    let key = KeyPair::generate().expect("generate a P-256 key");
    let secret =
        p256::SecretKey::from_pkcs8_der(&key.serialize_der()).expect("rcgen key is PKCS#8");
    (key, SigningKey::from(secret))
}

fn params(
    common_name: &str,
    ca: bool,
    oids: &[&[u64]],
    validity: ((i32, u8, u8), (i32, u8, u8)),
) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("certificate params");
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = if ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::ExplicitNoCa
    };
    let ((y1, m1, d1), (y2, m2, d2)) = validity;
    params.not_before = rcgen::date_time_ymd(y1, m1, d1);
    params.not_after = rcgen::date_time_ymd(y2, m2, d2);
    for oid in oids {
        params
            .custom_extensions
            .push(CustomExtension::from_oid_content(oid, vec![0x05, 0x00]));
    }
    params
}

const VALID: ((i32, u8, u8), (i32, u8, u8)) = ((2020, 1, 1), (2040, 1, 1));

/// Root, intermediate and leaf like Apple's App Store signing chain.
fn make_pki_with(leaf_validity: ((i32, u8, u8), (i32, u8, u8)), apple_oids: bool) -> Pki {
    let (root_key, _) = key();
    let (intermediate_key, _) = key();
    let (leaf_key, leaf_signer) = key();
    let root_params = params("Test Root CA", true, &[], VALID);
    let root_cert = root_params
        .self_signed(&root_key)
        .expect("self-sign the root");
    let root_issuer = Issuer::from_params(&root_params, &root_key);
    let intermediate_oids: &[&[u64]] = if apple_oids {
        &[OID_APPLE_INTERMEDIATE]
    } else {
        &[]
    };
    let intermediate_params = params("Test WWDR CA", true, intermediate_oids, VALID);
    let intermediate_cert = intermediate_params
        .signed_by(&intermediate_key, &root_issuer)
        .expect("sign the intermediate");
    let intermediate_issuer = Issuer::from_params(&intermediate_params, &intermediate_key);
    let leaf_oids: &[&[u64]] = if apple_oids { &[OID_APPLE_LEAF] } else { &[] };
    let leaf_params = params("Test App Store Signing", false, leaf_oids, leaf_validity);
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

fn make_pki() -> Pki {
    make_pki_with(VALID, true)
}

fn pem(der: &[u8]) -> String {
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
        STANDARD.encode(der)
    )
}

fn sign_jws(payload: &Value, pki: &Pki) -> String {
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

/// A P-256 key in the `.p8` (PKCS#8 PEM) format App Store Connect hands out.
fn make_p8() -> String {
    KeyPair::generate().expect("a P-256 key").serialize_pem()
}

// ---- Apple payloads ----------------------------------------------------------------------------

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

fn transaction(over: Value) -> Value {
    let id = over
        .get("transactionId")
        .and_then(Value::as_str)
        .unwrap_or("2000000001")
        .to_owned();
    let mut payload = json!({
        "transactionId": id, "originalTransactionId": id, "bundleId": BUNDLE,
        "productId": "pro_monthly", "purchaseDate": T0, "originalPurchaseDate": T0,
        "expiresDate": T0 + 30 * DAY, "type": "Auto-Renewable Subscription",
        "inAppOwnershipType": "PURCHASED", "environment": "Production", "storefront": "USA",
        "price": 9990, "currency": "USD", "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

fn renewal(over: Value) -> Value {
    let mut payload = json!({
        "originalTransactionId": "2000000001", "productId": "pro_monthly",
        "autoRenewProductId": "pro_monthly", "autoRenewStatus": 1, "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

// ---- StoreKit 1 receipts -----------------------------------------------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let length = content.len();
    if length < 128 {
        out.push(length as u8);
    } else {
        let bytes: Vec<u8> = length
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

fn der_int(value: u64) -> Vec<u8> {
    let mut bytes: Vec<u8> = value
        .to_be_bytes()
        .into_iter()
        .skip_while(|byte| *byte == 0)
        .collect();
    if bytes.first().is_none_or(|byte| byte & 0x80 != 0) {
        bytes.insert(0, 0);
    }
    tlv(0x02, &bytes)
}

#[derive(Default, Clone)]
struct Item {
    product_id: &'static str,
    transaction_id: &'static str,
    original_transaction_id: Option<&'static str>,
    purchase_date: &'static str,
    original_purchase_date: Option<&'static str>,
    expires_date: Option<&'static str>,
    is_trial: bool,
}

/// `makeReceipt`: a base64 PKCS#7 app receipt (unsigned: the adapter does not check the PKCS#7
/// signature).
fn make_receipt(bundle: &str, environment: &str, items: &[Item]) -> String {
    let attr = |kind: u64, value: Vec<u8>| {
        tlv(
            0x30,
            &[der_int(kind), der_int(1), tlv(0x04, &value)].concat(),
        )
    };
    let utf8 = |text: &str| tlv(0x0c, text.as_bytes());
    let ia5 = |text: &str| tlv(0x16, text.as_bytes());
    let mut payload = vec![
        attr(0, utf8(environment)),
        attr(2, utf8(bundle)),
        attr(3, utf8("42")),
        attr(19, utf8("1.0")),
    ];
    for item in items {
        let set = tlv(
            0x31,
            &[
                attr(1701, der_int(1)),
                attr(1702, utf8(item.product_id)),
                attr(1703, utf8(item.transaction_id)),
                attr(
                    1705,
                    utf8(item.original_transaction_id.unwrap_or(item.transaction_id)),
                ),
                attr(1704, ia5(item.purchase_date)),
                attr(
                    1706,
                    ia5(item.original_purchase_date.unwrap_or(item.purchase_date)),
                ),
                attr(1708, ia5(item.expires_date.unwrap_or(""))),
                attr(1712, ia5("")),
                attr(1713, der_int(u64::from(item.is_trial))),
                attr(1719, der_int(0)),
            ]
            .concat(),
        );
        payload.push(attr(17, set));
    }
    let payload = tlv(0x31, &payload.concat());
    let data_oid = tlv(
        0x06,
        &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01],
    );
    let signed_oid = tlv(
        0x06,
        &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02],
    );
    let signed_data = tlv(
        0x30,
        &[
            der_int(1),
            tlv(0x31, &[]),
            tlv(0x30, &[data_oid, tlv(0xa0, &tlv(0x04, &payload))].concat()),
            tlv(0x31, &[]),
        ]
        .concat(),
    );
    STANDARD.encode(tlv(0x30, &[signed_oid, tlv(0xa0, &signed_data)].concat()))
}

fn receipt_items() -> Vec<Item> {
    vec![
        Item {
            product_id: "pro_monthly",
            transaction_id: "1000000001",
            purchase_date: "2026-08-01T12:00:00Z",
            expires_date: Some("2026-08-08T12:00:00Z"),
            is_trial: true,
            ..Item::default()
        },
        Item {
            product_id: "pro_monthly",
            transaction_id: "1000000002",
            original_transaction_id: Some("1000000001"),
            purchase_date: "2026-08-08T12:00:00Z",
            original_purchase_date: Some("2026-08-01T12:00:00Z"),
            expires_date: Some("2026-09-08T12:00:00Z"),
            ..Item::default()
        },
        Item {
            product_id: "coins_100",
            transaction_id: "1000000003",
            purchase_date: "2026-08-20T12:00:00Z",
            ..Item::default()
        },
    ]
}

// ---- The fake App Store Server API -------------------------------------------------------------

#[derive(Default, Clone)]
struct EnvData {
    transactions: Vec<String>,
    statuses: Option<Value>,
}

/// `mockAppleApi`: history (two per page, to exercise pagination) and statuses per environment for
/// any transaction id; `fail_with` answers every call with that status, `unreachable` fails the
/// transport.
#[derive(Default)]
struct FakeApple {
    production: Mutex<Option<EnvData>>,
    sandbox: Mutex<Option<EnvData>>,
    fail_with: Mutex<Option<u16>>,
    unreachable: Mutex<bool>,
    /// (environment, path and query, bearer token).
    calls: Mutex<Vec<(String, String, String)>>,
}

impl FakeApple {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn calls(&self) -> Vec<(String, String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

impl AppleGateway for FakeApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        Box::pin(async move {
            let env = if request.url.contains("sandbox") {
                "sandbox"
            } else {
                "production"
            };
            let path = request
                .url
                .splitn(4, '/')
                .nth(3)
                .map(|rest| format!("/{rest}"))
                .unwrap_or_default();
            self.calls.lock().unwrap().push((
                env.to_owned(),
                path.clone(),
                request.bearer_token.clone(),
            ));
            if *self.unreachable.lock().unwrap() {
                return Err("fetch failed".to_owned());
            }
            if let Some(status) = *self.fail_with.lock().unwrap() {
                return Ok(AppleResponse::json(
                    status,
                    json!({"errorCode": 0, "errorMessage": "failure"}).to_string(),
                ));
            }
            let data = if env == "sandbox" {
                self.sandbox.lock().unwrap().clone()
            } else {
                self.production.lock().unwrap().clone()
            };
            let not_found = || {
                AppleResponse::json(
                    404,
                    json!({"errorCode": 4040010, "errorMessage": "Transaction id not found."})
                        .to_string(),
                )
            };
            let Some(data) = data else {
                return Ok(not_found());
            };
            let (route, query) = path.split_once('?').unwrap_or((&path, ""));
            if route.starts_with("/inApps/v2/history/") {
                let start: usize = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("revision="))
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
                let page: Vec<String> = data
                    .transactions
                    .iter()
                    .skip(start)
                    .take(2)
                    .cloned()
                    .collect();
                let has_more = start + 2 < data.transactions.len();
                return Ok(AppleResponse::json(
                    200,
                    json!({"signedTransactions": page, "hasMore": has_more,
                           "revision": (start + 2).to_string(), "bundleId": BUNDLE})
                    .to_string(),
                ));
            }
            if route.starts_with("/inApps/v1/subscriptions/") {
                return Ok(AppleResponse::json(
                    200,
                    data.statuses
                        .clone()
                        .unwrap_or_else(|| json!({"data": []}))
                        .to_string(),
                ));
            }
            Ok(not_found())
        })
    }
}

// ---- The harness -------------------------------------------------------------------------------

struct Harness {
    db: Database,
    pki: Pki,
    fake: Arc<FakeApple>,
    now: i64,
}

impl Harness {
    async fn start() -> Self {
        Self {
            db: Database::start(SEED).await,
            pki: make_pki(),
            fake: FakeApple::new(),
            now: T0,
        }
    }

    fn router(&self) -> Router {
        self.router_with_roots(vec![self.pki.root_der.clone()])
    }

    fn router_with_roots(&self, roots: Vec<Vec<u8>>) -> Router {
        fr_api::router_with_state(
            AppState::with_clock(self.db.url(), ms(self.now))
                .with_apple_test_roots(roots)
                .with_apple_gateway(self.fake.clone()),
        )
    }

    async fn client(&self) -> Client {
        connect_ready(&self.db.url()).await
    }

    async fn set_credentials(&self, credentials: Value) {
        self.client()
            .await
            .execute(
                "update apps set credentials = $1 where id = 'app_ios'",
                &[&credentials],
            )
            .await
            .expect("credentials");
    }

    async fn with_key(&self) {
        self.set_credentials(json!({
            "key_id": "KEY123", "issuer_id": "issuer-uuid", "private_key": make_p8(),
        }))
        .await;
    }

    async fn post_receipt_with(
        &self,
        router: &Router,
        app_user_id: &str,
        token: &str,
        extra: Value,
    ) -> (StatusCode, Value) {
        let mut body = json!({
            "app_user_id": app_user_id, "fetch_token": token, "is_restore": false,
            "observer_mode": false, "initiation_source": "purchase",
        });
        merge(&mut body, &extra);
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/receipts")
                    .header("authorization", format!("Bearer {KEY}"))
                    .header("x-platform", "iOS")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).expect("JSON body"))
    }

    async fn post_receipt(
        &self,
        app_user_id: &str,
        token: &str,
        extra: Value,
    ) -> (StatusCode, Value) {
        let router = self.router();
        self.post_receipt_with(&router, app_user_id, token, extra)
            .await
    }

    async fn customer_info(&self, app_user_id: &str) -> Value {
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/subscribers/{app_user_id}"))
                    .header("authorization", format!("Bearer {KEY}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).expect("JSON body")
    }

    /// Every event payload, oldest first.
    async fn events(&self) -> Vec<Value> {
        self.client()
            .await
            .query(
                "select payload -> 'event' as event from events where project_id = $1 \
                 order by created_at, id",
                &[&PROJECT],
            )
            .await
            .expect("events")
            .iter()
            .map(|row| row.get::<_, Value>("event"))
            .collect()
    }

    async fn credentials_status(&self) -> (Option<String>, Option<String>) {
        let row = self
            .client()
            .await
            .query_one(
                "select credentials_status, credentials_error from apps where id = 'app_ios'",
                &[],
            )
            .await
            .expect("the app");
        (row.get(0), row.get(1))
    }
}

fn types(events: &[Value]) -> Vec<String> {
    let mut types: Vec<String> = events
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_owned())
        .collect();
    types.sort();
    types
}

fn assert_invalid(answer: &(StatusCode, Value), contains: Option<&str>) {
    assert_eq!(answer.0, StatusCode::BAD_REQUEST, "{}", answer.1);
    assert_eq!(answer.1["code"], json!(7103), "{}", answer.1);
    if let Some(contains) = contains {
        let message = answer.1["message"].as_str().unwrap_or_default();
        assert!(message.contains(contains), "{message:?} lacks {contains:?}");
    }
}

// ---- StoreKit 2 signed transactions ------------------------------------------------------------

#[tokio::test]
async fn a_production_subscription_grants_the_entitlement_and_a_repost_records_nothing() {
    let h = Harness::start().await;
    let jws = sign_jws(&transaction(json!({})), &h.pki);
    let (status, body) = h
        .post_receipt(
            "user1",
            &jws,
            json!({"product_id": "pro_monthly", "price": "9.99", "currency": "USD", "store_country": "USA"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["store"], json!("app_store"), "{body}");
    assert_eq!(chain["is_sandbox"], json!(false));
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["ownership_type"], json!("PURCHASED"));
    assert_eq!(chain["store_transaction_id"], json!("2000000001"));
    assert_eq!(chain["purchase_date"], json!(iso(T0)));
    assert_eq!(chain["original_purchase_date"], json!(iso(T0)));
    assert_eq!(chain["expires_date"], json!(iso(T0 + 30 * DAY)));
    assert_eq!(chain["unsubscribe_detected_at"], Value::Null);
    assert_eq!(chain["billing_issues_detected_at"], Value::Null);
    assert_eq!(chain["refunded_at"], Value::Null);
    assert_eq!(chain["price"], json!({"amount": 9.99, "currency": "USD"}));
    let pro = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(pro["product_identifier"], json!("pro_monthly"));
    assert_eq!(pro["expires_date"], json!(iso(T0 + 30 * DAY)));
    assert_eq!(
        body["purchased_products"],
        json!({"pro_monthly": {"should_consume": false}})
    );

    let events = h.events().await;
    assert_eq!(types(&events), vec!["INITIAL_PURCHASE"]);
    let event = &events[0];
    assert_eq!(event["store"], json!("APP_STORE"));
    assert_eq!(event["environment"], json!("PRODUCTION"));
    assert_eq!(event["period_type"], json!("NORMAL"));
    assert_eq!(event["product_id"], json!("pro_monthly"));
    assert_eq!(event["transaction_id"], json!("2000000001"));
    assert_eq!(event["original_transaction_id"], json!("2000000001"));
    assert_eq!(event["country_code"], json!("US"));
    assert_eq!(event["currency"], json!("USD"));
    assert_eq!(event["price_in_purchased_currency"], json!(9.99));
    assert_eq!(event["is_family_share"], json!(false));
    assert_eq!(event["app_user_id"], json!("user1"));
    assert_eq!(event["expiration_at_ms"], json!(T0 + 30 * DAY));
    // Without a key nothing calls Apple.
    assert!(h.fake.calls().is_empty());

    let (status, _) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.events().await.len(), 1);
}

#[tokio::test]
async fn free_trials_are_trial_and_paid_intro_offers_are_intro() {
    let h = Harness::start().await;
    let trial = transaction(json!({"offerType": 1, "offerDiscountType": "FREE_TRIAL",
                                   "price": 0, "expiresDate": T0 + 7 * DAY}));
    let intro = transaction(json!({"transactionId": "2000000002", "offerType": 1,
                                   "offerDiscountType": "PAY_AS_YOU_GO", "price": 990}));
    assert_eq!(
        h.post_receipt("trial_user", &sign_jws(&trial, &h.pki), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        h.post_receipt("intro_user", &sign_jws(&intro, &h.pki), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        h.customer_info("trial_user").await["subscriber"]["subscriptions"]["pro_monthly"]["period_type"],
        json!("trial")
    );
    assert_eq!(
        h.customer_info("intro_user").await["subscriber"]["subscriptions"]["pro_monthly"]["period_type"],
        json!("intro")
    );
    let mut seen: Vec<(Value, Value, Value)> = h
        .events()
        .await
        .iter()
        .map(|event| {
            (
                event["app_user_id"].clone(),
                event["type"].clone(),
                event["period_type"].clone(),
            )
        })
        .collect();
    seen.sort_by_key(|entry| entry.0.to_string());
    assert_eq!(
        seen,
        vec![
            (
                json!("intro_user"),
                json!("INITIAL_PURCHASE"),
                json!("INTRO")
            ),
            (
                json!("trial_user"),
                json!("INITIAL_PURCHASE"),
                json!("TRIAL")
            ),
        ]
    );
}

#[tokio::test]
async fn a_consumable_is_consumed_by_the_device_and_a_non_consumable_unlocks_for_life() {
    let h = Harness::start().await;
    let coins = transaction(
        json!({"transactionId": "3000000001", "productId": "coins_100",
                                   "type": "Consumable", "expiresDate": null, "price": 19990}),
    );
    let (status, body) = h
        .post_receipt(
            "user1",
            &sign_jws(&coins, &h.pki),
            json!({"product_id": "coins_100"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let purchases = &body["subscriber"]["non_subscriptions"]["coins_100"];
    assert_eq!(purchases.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(purchases[0]["store_transaction_id"], json!("3000000001"));
    assert_eq!(purchases[0]["store"], json!("app_store"));
    assert_eq!(purchases[0]["is_sandbox"], json!(false));
    assert_eq!(
        body["purchased_products"]["coins_100"],
        json!({"should_consume": true})
    );
    assert_eq!(body["subscriber"]["entitlements"], json!({}));
    let events = h.events().await;
    assert_eq!(types(&events), vec!["NON_RENEWING_PURCHASE"]);
    assert_eq!(events[0]["transaction_id"], json!("3000000001"));
    assert_eq!(events[0]["price_in_purchased_currency"], json!(19.99));

    let lifetime = transaction(
        json!({"transactionId": "3000000002", "productId": "lifetime",
                                      "type": "Non-Consumable", "expiresDate": null}),
    );
    let (_, body) = h
        .post_receipt("user1", &sign_jws(&lifetime, &h.pki), json!({}))
        .await;
    let pro = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(pro["product_identifier"], json!("lifetime"), "{body}");
    assert_eq!(pro["expires_date"], Value::Null);
    assert_eq!(
        body["purchased_products"]["lifetime"],
        json!({"should_consume": false})
    );
}

#[tokio::test]
async fn family_sharing_and_sandbox_are_reported() {
    let h = Harness::start().await;
    let shared = transaction(json!({"inAppOwnershipType": "FAMILY_SHARED"}));
    let (_, body) = h
        .post_receipt("member", &sign_jws(&shared, &h.pki), json!({}))
        .await;
    assert_eq!(
        body["subscriber"]["subscriptions"]["pro_monthly"]["ownership_type"],
        json!("FAMILY_SHARED"),
        "{body}"
    );
    let events = h.events().await;
    assert_eq!(events[0]["type"], json!("INITIAL_PURCHASE"));
    assert_eq!(events[0]["is_family_share"], json!(true));

    let sandbox = transaction(json!({"transactionId": "2000000077", "environment": "Sandbox"}));
    let (_, body) = h
        .post_receipt("tester", &sign_jws(&sandbox, &h.pki), json!({}))
        .await;
    assert_eq!(
        body["subscriber"]["subscriptions"]["pro_monthly"]["is_sandbox"],
        json!(true)
    );
    let events = h.events().await;
    let tester = events
        .iter()
        .find(|event| event["app_user_id"] == json!("tester"))
        .expect("the sandbox purchase");
    assert_eq!(tester["environment"], json!("SANDBOX"));
}

#[tokio::test]
async fn a_revoked_transaction_is_a_refund_that_ends_access() {
    let mut h = Harness::start().await;
    h.post_receipt(
        "user1",
        &sign_jws(&transaction(json!({})), &h.pki),
        json!({}),
    )
    .await;
    h.now = T0 + 6 * DAY;
    let refund_at = T0 + 5 * DAY;
    let revoked = transaction(json!({"revocationDate": refund_at, "revocationReason": 0,
                                     "signedDate": T0 + 5 * DAY}));
    let (status, body) = h
        .post_receipt("user1", &sign_jws(&revoked, &h.pki), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["subscriptions"]["pro_monthly"]["refunded_at"],
        json!(iso(refund_at))
    );
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(refund_at))
    );
    let events = h.events().await;
    let after: Vec<(Value, Value, Value)> = events[1..]
        .iter()
        .map(|event| {
            (
                event["type"].clone(),
                event["cancel_reason"].clone(),
                event["price_in_purchased_currency"].clone(),
            )
        })
        .collect();
    assert_eq!(
        after,
        vec![(
            json!("CANCELLATION"),
            json!("CUSTOMER_SUPPORT"),
            json!(-9.99)
        )]
    );
}

#[tokio::test]
async fn what_the_device_cannot_prove_is_400_and_records_nothing() {
    let h = Harness::start().await;
    let other_bundle = transaction(json!({"bundleId": "com.evil.app"}));
    assert_invalid(
        &h.post_receipt("user1", &sign_jws(&other_bundle, &h.pki), json!({}))
            .await,
        Some("bundle id com.evil.app"),
    );

    // A tampered payload.
    let signed = sign_jws(&transaction(json!({})), &h.pki);
    let parts: Vec<&str> = signed.split('.').collect();
    let forged = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&transaction(json!({"expiresDate": T0 + 3650 * DAY}))).unwrap());
    assert_invalid(
        &h.post_receipt(
            "user1",
            &format!("{}.{forged}.{}", parts[0], parts[2]),
            json!({}),
        )
        .await,
        None,
    );

    // A chain that does not lead to the trusted root.
    let other = make_pki();
    assert_invalid(
        &h.post_receipt(
            "user1",
            &sign_jws(&transaction(json!({})), &other),
            json!({}),
        )
        .await,
        Some("trusted root"),
    );

    // An expired signing certificate.
    let expired = make_pki_with(((2020, 1, 1), (2025, 1, 1)), true);
    let router = h.router_with_roots(vec![h.pki.root_der.clone(), expired.root_der.clone()]);
    assert_invalid(
        &h.post_receipt_with(
            &router,
            "user1",
            &sign_jws(&transaction(json!({})), &expired),
            json!({}),
        )
        .await,
        Some("expired"),
    );

    // Certificates without Apple's App Store marker extensions.
    let plain = make_pki_with(VALID, false);
    let router = h.router_with_roots(vec![h.pki.root_der.clone(), plain.root_der.clone()]);
    assert_invalid(
        &h.post_receipt_with(
            &router,
            "user1",
            &sign_jws(&transaction(json!({})), &plain),
            json!({}),
        )
        .await,
        Some("App Store certificates"),
    );

    // Garbage, and a signed payload that is not a transaction.
    assert_invalid(
        &h.post_receipt("user1", "not a receipt!!", json!({})).await,
        None,
    );
    assert_invalid(
        &h.post_receipt("user1", &sign_jws(&renewal(json!({})), &h.pki), json!({}))
            .await,
        Some("not an App Store transaction"),
    );
    assert!(h.events().await.is_empty());
}

// ---- StoreKit 1 app receipts -------------------------------------------------------------------

#[tokio::test]
async fn an_unsigned_receipt_is_refused_with_7234_and_marks_the_credentials_failing() {
    let h = Harness::start().await;
    let (status, body) = h
        .post_receipt(
            "user1",
            &make_receipt(BUNDLE, "Production", &receipt_items()),
            json!({"product_id": "pro_monthly"}),
        )
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7234));
    // `credentialFailureOf` treats every 7234 as refused credentials, this one included.
    let (status, error) = h.credentials_status().await;
    assert_eq!(status.as_deref(), Some("failing"));
    assert!(
        error
            .unwrap_or_default()
            .starts_with("StoreKit 1 receipts need")
    );
}

#[tokio::test]
async fn with_allow_unsigned_receipts_the_latest_period_and_one_time_purchases_are_mapped() {
    let h = Harness::start().await;
    h.set_credentials(json!({"allow_unsigned_receipts": true}))
        .await;
    let (status, body) = h
        .post_receipt(
            "user1",
            &make_receipt(BUNDLE, "Production", &receipt_items()),
            json!({"product_id": "pro_monthly", "price": 9.99, "currency": "EUR", "store_country": "ESP"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["store_transaction_id"], json!("1000000002"), "{body}");
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["is_sandbox"], json!(false));
    assert_eq!(chain["purchase_date"], json!("2026-08-08T12:00:00Z"));
    assert_eq!(
        chain["original_purchase_date"],
        json!("2026-08-01T12:00:00Z")
    );
    assert_eq!(chain["expires_date"], json!("2026-09-08T12:00:00Z"));
    assert_eq!(chain["price"], json!({"amount": 9.99, "currency": "EUR"}));
    assert_eq!(
        body["subscriber"]["non_subscriptions"]["coins_100"][0]["store_transaction_id"],
        json!("1000000003")
    );
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!("2026-09-08T12:00:00Z")
    );
    let events = h.events().await;
    assert_eq!(
        types(&events),
        vec!["INITIAL_PURCHASE", "NON_RENEWING_PURCHASE"]
    );
    let initial = events
        .iter()
        .find(|event| event["type"] == json!("INITIAL_PURCHASE"))
        .expect("an initial purchase");
    assert_eq!(initial["country_code"], json!("ES"));
    assert_eq!(initial["transaction_id"], json!("1000000002"));
    assert_eq!(initial["original_transaction_id"], json!("1000000001"));
}

#[tokio::test]
async fn trial_flags_come_from_the_latest_period_and_bad_receipts_are_400() {
    let h = Harness::start().await;
    h.set_credentials(json!({"allow_unsigned_receipts": true}))
        .await;
    let first = receipt_items()[0].clone();
    let (_, body) = h
        .post_receipt(
            "user1",
            &make_receipt(BUNDLE, "ProductionSandbox", &[first]),
            json!({}),
        )
        .await;
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["period_type"], json!("trial"), "{body}");
    assert_eq!(chain["is_sandbox"], json!(true));

    assert_invalid(
        &h.post_receipt(
            "u",
            &make_receipt("com.evil.app", "Production", &receipt_items()),
            json!({}),
        )
        .await,
        Some("com.evil.app"),
    );
    assert_invalid(
        &h.post_receipt(
            "u",
            &make_receipt(BUNDLE, "Xcode", &receipt_items()),
            json!({}),
        )
        .await,
        Some("Xcode"),
    );
    assert_invalid(
        &h.post_receipt("u", "YW4gYXdlc29tZSByZWNlaXB0", json!({}))
            .await,
        Some("not a valid App Store receipt"),
    );

    // A receipt without purchases is an empty customer.
    let (status, body) = h
        .post_receipt("empty", &make_receipt(BUNDLE, "Production", &[]), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["subscriber"]["subscriptions"], json!({}));
}

// ---- App Store Server API ----------------------------------------------------------------------

#[tokio::test]
async fn history_and_renewal_info_give_the_latest_renewal_auto_renew_off_and_one_time_purchases() {
    let mut h = Harness::start().await;
    h.with_key().await;
    let first = transaction(json!({}));
    let renewed = transaction(json!({"transactionId": "2000000011",
        "originalTransactionId": "2000000001", "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY, "signedDate": T0 + 30 * DAY}));
    let lifetime = transaction(
        json!({"transactionId": "3000000009", "productId": "lifetime",
        "type": "Non-Consumable", "expiresDate": null}),
    );
    *h.fake.production.lock().unwrap() = Some(EnvData {
        transactions: vec![
            sign_jws(&first, &h.pki),
            sign_jws(&renewed, &h.pki),
            sign_jws(&lifetime, &h.pki),
        ],
        statuses: Some(
            json!({"data": [{"subscriptionGroupIdentifier": "g1", "lastTransactions": [{
                "originalTransactionId": "2000000001", "status": 1,
                "signedTransactionInfo": sign_jws(&renewed, &h.pki),
                "signedRenewalInfo": sign_jws(&renewal(json!({"autoRenewStatus": 0})), &h.pki),
            }]}]}),
        ),
    });
    h.now = T0 + 31 * DAY;
    let (status, body) = h
        .post_receipt("user1", &sign_jws(&first, &h.pki), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["store_transaction_id"], json!("2000000011"), "{body}");
    assert_eq!(chain["expires_date"], json!(iso(T0 + 60 * DAY)));
    assert_eq!(chain["unsubscribe_detected_at"], json!(iso(T0 + 31 * DAY)));
    assert_eq!(
        body["subscriber"]["non_subscriptions"]["lifetime"][0]["store_transaction_id"],
        json!("3000000009")
    );
    let events = h.events().await;
    assert_eq!(
        types(&events),
        vec!["CANCELLATION", "INITIAL_PURCHASE", "NON_RENEWING_PURCHASE"]
    );
    let cancellation = events
        .iter()
        .find(|event| event["type"] == json!("CANCELLATION"))
        .expect("a cancellation");
    assert_eq!(cancellation["cancel_reason"], json!("UNSUBSCRIBE"));

    // Two history pages, then statuses, all against production with an App Store Connect JWT.
    let calls = h.fake.calls();
    let paths: Vec<&str> = calls
        .iter()
        .map(|(_, path, _)| path.split('?').next().unwrap_or_default())
        .collect();
    assert_eq!(
        paths,
        vec![
            "/inApps/v2/history/2000000001",
            "/inApps/v2/history/2000000001",
            "/inApps/v1/subscriptions/2000000011",
        ]
    );
    assert!(calls[1].1.contains("revision=2"), "{:?}", calls[1]);
    assert!(calls.iter().all(|(env, _, _)| env == "production"));
    let jwt: Vec<&str> = calls[0].2.split('.').collect();
    let header: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(jwt[0]).unwrap()).expect("JWT header");
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(jwt[1]).unwrap()).expect("JWT claims");
    assert_eq!(header["alg"], json!("ES256"));
    assert_eq!(header["kid"], json!("KEY123"));
    assert_eq!(header["typ"], json!("JWT"));
    assert_eq!(claims["iss"], json!("issuer-uuid"));
    assert_eq!(claims["aud"], json!("appstoreconnect-v1"));
    assert_eq!(claims["bid"], json!(BUNDLE));
}

#[tokio::test]
async fn billing_retry_with_a_grace_period_is_a_billing_issue_with_access_until_the_grace_end() {
    let mut h = Harness::start().await;
    h.with_key().await;
    let tx = transaction(json!({}));
    let grace_end = T0 + 46 * DAY;
    let status = |code: i64, renewal_info: Value, pki: &Pki| {
        json!({"data": [{"lastTransactions": [{"originalTransactionId": "2000000001",
            "status": code, "signedTransactionInfo": sign_jws(&tx, pki),
            "signedRenewalInfo": sign_jws(&renewal_info, pki)}]}]})
    };
    *h.fake.production.lock().unwrap() = Some(EnvData {
        transactions: vec![sign_jws(&tx, &h.pki)],
        statuses: Some(status(1, renewal(json!({})), &h.pki)),
    });
    h.post_receipt("user1", &sign_jws(&tx, &h.pki), json!({}))
        .await;
    assert_eq!(types(&h.events().await), vec!["INITIAL_PURCHASE"]);

    h.fake.production.lock().unwrap().as_mut().unwrap().statuses = Some(status(
        4,
        renewal(
            json!({"isInBillingRetryPeriod": true, "gracePeriodExpiresDate": grace_end,
                       "expirationIntent": 2}),
        ),
        &h.pki,
    ));
    h.now = T0 + 31 * DAY;
    let (_, body) = h
        .post_receipt("user1", &sign_jws(&tx, &h.pki), json!({}))
        .await;
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(
        chain["billing_issues_detected_at"],
        json!(iso(T0 + 30 * DAY)),
        "{body}"
    );
    assert_eq!(chain["grace_period_expires_date"], json!(iso(grace_end)));
    assert_eq!(chain["unsubscribe_detected_at"], json!(iso(T0 + 30 * DAY)));
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(grace_end))
    );
    let events = h.events().await;
    assert_eq!(types(&events[1..]), vec!["BILLING_ISSUE", "CANCELLATION"]);
    let cancellation = events
        .iter()
        .find(|event| event["type"] == json!("CANCELLATION"))
        .expect("a cancellation");
    assert_eq!(cancellation["cancel_reason"], json!("BILLING_ERROR"));
    let billing = events
        .iter()
        .find(|event| event["type"] == json!("BILLING_ISSUE"))
        .expect("a billing issue");
    assert_eq!(billing["grace_period_expiration_at_ms"], json!(grace_end));
}

#[tokio::test]
async fn a_storekit1_receipt_names_a_transaction_and_a_production_404_retries_the_sandbox() {
    let h = Harness::start().await;
    h.with_key().await;
    let tx = transaction(json!({"transactionId": "1000000002",
        "originalTransactionId": "1000000001", "environment": "Sandbox"}));
    *h.fake.sandbox.lock().unwrap() = Some(EnvData {
        transactions: vec![sign_jws(&tx, &h.pki)],
        statuses: None,
    });
    let receipt = make_receipt(
        BUNDLE,
        "Production",
        &[Item {
            product_id: "pro_monthly",
            transaction_id: "1000000002",
            original_transaction_id: Some("1000000001"),
            purchase_date: "2026-09-01T12:00:00Z",
            expires_date: Some("2026-10-01T12:00:00Z"),
            ..Item::default()
        }],
    );
    let (status, body) = h.post_receipt("user1", &receipt, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["is_sandbox"], json!(true), "{body}");
    assert_eq!(chain["store_transaction_id"], json!("1000000002"));
    let envs: Vec<String> = h.fake.calls().into_iter().map(|(env, _, _)| env).collect();
    assert_eq!(envs, vec!["production", "sandbox", "sandbox"]);

    // Transactions Apple does not know: invalid.
    let unknown = make_receipt(
        BUNDLE,
        "Production",
        &[Item {
            product_id: "pro_monthly",
            transaction_id: "999",
            purchase_date: "2026-09-01T12:00:00Z",
            expires_date: Some("2026-10-01T12:00:00Z"),
            ..Item::default()
        }],
    );
    *h.fake.sandbox.lock().unwrap() = None;
    assert_invalid(
        &h.post_receipt("user2", &unknown, json!({})).await,
        Some("no record"),
    );
}

#[tokio::test]
async fn key_problems_are_500_7234_and_outages_503_7101() {
    let h = Harness::start().await;
    h.with_key().await;
    let jws = sign_jws(&transaction(json!({})), &h.pki);

    // A refused key: 500 7234, and the app's credentials are marked failing.
    *h.fake.fail_with.lock().unwrap() = Some(401);
    let (status, body) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7234));
    let (status, error) = h.credentials_status().await;
    assert_eq!(status.as_deref(), Some("failing"));
    assert!(
        error
            .unwrap_or_default()
            .starts_with("The App Store rejected the in-app purchase key")
    );

    // An outage or a network failure: 503 7101, never 4xx.
    *h.fake.fail_with.lock().unwrap() = Some(503);
    let (status, body) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], json!(7101));
    *h.fake.fail_with.lock().unwrap() = None;
    *h.fake.unreachable.lock().unwrap() = true;
    let (status, body) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], json!(7101));
    *h.fake.unreachable.lock().unwrap() = false;

    // Apple does not know the transaction yet: granted from the signed transaction.
    let (status, body) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["subscriptions"]["pro_monthly"]["store_transaction_id"],
        json!("2000000001")
    );

    // Incomplete credentials: 500 7234.
    h.set_credentials(json!({"key_id": "KEY123"})).await;
    let (status, body) = h.post_receipt("user1", &jws, json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7234));
}

// ---- Xcode StoreKit testing receipts -----------------------------------------------------------

#[tokio::test]
async fn xcode_receipts_are_trusted_only_with_the_app_test_certificate_and_are_sandbox() {
    let h = Harness::start().await;
    let xcode = make_pki();
    let tx = transaction(json!({"environment": "Xcode", "transactionId": "0"}));
    let receipt = STANDARD.encode(
        json!({"bundle_id": BUNDLE, "environment": "xcode",
               "transactions": [sign_jws(&tx, &xcode)], "subscription_status": {}})
        .to_string(),
    );
    assert_invalid(
        &h.post_receipt("user1", &receipt, json!({})).await,
        Some("StoreKit test certificate"),
    );
    h.set_credentials(json!({"xcode_certificate": pem(&xcode.root_der)}))
        .await;
    let (status, body) = h.post_receipt("user1", &receipt, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(chain["is_sandbox"], json!(true), "{body}");
    assert_eq!(chain["store_transaction_id"], json!("0"));
}
