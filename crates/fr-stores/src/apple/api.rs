//! The App Store Server API: request and response shapes, URL builders, the signed App Store
//! Connect JWT and a transport seam.
//!
//! Ported from `apps/server/src/stores/apple/api.ts`. Every call is built here as a plain
//! [`AppleRequest`] and handed to an [`AppleTransport`], so the Worker (`worker::Fetch`), the
//! self-host binary (`reqwest`) and tests (a fake) differ only in that adapter. The ES256 signer is
//! also a trait ([`Es256Signer`]) with the real P-256 implementation ([`P256Signer`]) used by
//! default; an adapter that keeps the key in a KMS can implement it without changing the client.
//!
//! Two adapter duties stay outside: per-request timeouts (a transport error is transient, like the
//! TypeScript's network error and timeout) and the sealed In-App Purchase key
//! (`services/store-secrets.ts`). The clock is always a parameter, so the same code runs in a
//! Worker, in the self-host binary and in tests.

use std::fmt;
use std::future::Future;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer as _;
use p256::pkcs8::DecodePrivateKey;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::apple::map::AppleTransaction;
use crate::http::AppleTokenCache;

/// The App Store Server API host for production.
pub const PRODUCTION_HOST: &str = "https://api.storekit.itunes.apple.com";
/// The App Store Server API host for the sandbox.
pub const SANDBOX_HOST: &str = "https://api.storekit-sandbox.itunes.apple.com";
/// The host Apple documents for Send Consumption Information (V2) and the Retention Messaging API.
pub const MESSAGING_PRODUCTION_HOST: &str = "https://api.storekit.apple.com";
/// The sandbox host for Send Consumption Information (V2) and the Retention Messaging API.
pub const MESSAGING_SANDBOX_HOST: &str = "https://api.storekit-sandbox.apple.com";
/// The audience of every App Store Connect JWT.
pub const APPSTORE_AUDIENCE: &str = "appstoreconnect-v1";
/// How long one App Store Connect JWT is good for.
pub const TOKEN_LIFETIME_SECONDS: i64 = 20 * 60;
/// `inApps/v2/history` pages one [`AppStoreServerApi::history`] call follows before giving up.
pub const MAX_HISTORY_PAGES: usize = 50;
/// The timeout the TypeScript client gives each call; adapters use it for their own request.
pub const REQUEST_TIMEOUT_SECONDS: u64 = 15;
/// `Codes.INVALID_APPLE_SUBSCRIPTION_KEY`.
pub const RC_INVALID_APPLE_SUBSCRIPTION_KEY: u16 = 7234;
/// `Codes.STORE_PROBLEM`.
pub const RC_STORE_PROBLEM: u16 = 7101;
/// `Codes.INVALID_RECEIPT`.
pub const RC_INVALID_RECEIPT: u16 = 7103;

/// Which App Store the calls go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppleEnv {
    Production,
    Sandbox,
}

impl AppleEnv {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Sandbox => "sandbox",
        }
    }

    /// The App Store Server API root (transactions, history, subscriptions, orders, extensions).
    pub const fn host(self) -> &'static str {
        match self {
            Self::Production => PRODUCTION_HOST,
            Self::Sandbox => SANDBOX_HOST,
        }
    }

    /// The host for Send Consumption Information (V2) and the Retention Messaging API.
    pub const fn messaging_host(self) -> &'static str {
        match self {
            Self::Production => MESSAGING_PRODUCTION_HOST,
            Self::Sandbox => MESSAGING_SANDBOX_HOST,
        }
    }

    /// The other environment: production retries a 404 in the sandbox and the other way round.
    pub const fn other(self) -> Self {
        match self {
            Self::Production => Self::Sandbox,
            Self::Sandbox => Self::Production,
        }
    }
}

impl std::str::FromStr for AppleEnv {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "production" => Ok(Self::Production),
            "sandbox" => Ok(Self::Sandbox),
            _ => Err(()),
        }
    }
}

impl fmt::Display for AppleEnv {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The app's In-App Purchase key for the App Store Server API: the ids in `apps.credentials`, the
/// `.p8` sealed in `apps.secrets` (opened before this call).
#[derive(Clone, PartialEq, Eq)]
pub struct AppleCredentials {
    pub key_id: String,
    pub issuer_id: String,
    /// PKCS#8 PEM (`-----BEGIN PRIVATE KEY-----`).
    pub private_key: String,
    pub bundle_id: String,
}

impl std::fmt::Debug for AppleCredentials {
    /// Never prints the private key: credentials end up in error logs and traces.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppleCredentials")
            .field("key_id", &self.key_id)
            .field("issuer_id", &self.issuer_id)
            .field("private_key", &"[redacted]")
            .field("bundle_id", &self.bundle_id)
            .finish()
    }
}

/// Reads an app's credentials, like `appleCredentials`: RevenueCat's field names
/// (`subscription_key_id`, …) win over the short ones (`key_id`, …).
///
/// Returns `Ok(None)` when nothing is configured and an error (7234) when only part is filled in.
pub fn apple_credentials(
    credentials: &Value,
    app_bundle_id: Option<&str>,
) -> Result<Option<AppleCredentials>, AppleApiError> {
    let string = |keys: &[&str]| -> Option<&str> {
        keys.iter().find_map(|key| {
            credentials
                .get(*key)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        })
    };
    let key_id = string(&["subscription_key_id", "key_id"])
        .unwrap_or_default()
        .trim();
    let issuer_id = string(&["subscription_key_issuer", "issuer_id"])
        .unwrap_or_default()
        .trim();
    let private_key = string(&["subscription_private_key", "private_key"])
        .unwrap_or_default()
        .replace("\\n", "\n")
        .trim()
        .to_owned();
    if key_id.is_empty() && issuer_id.is_empty() && private_key.is_empty() {
        return Ok(None);
    }
    let configured_bundle_id = credentials
        .get("bundle_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let bundle_id = configured_bundle_id
        .or(app_bundle_id.filter(|value| !value.is_empty()))
        .unwrap_or_default();
    if key_id.is_empty() || issuer_id.is_empty() || private_key.is_empty() || bundle_id.is_empty() {
        return Err(AppleApiError::invalid_key(
            "The App Store in-app purchase key is incomplete: key_id, issuer_id, private_key and a bundle id are required.",
        ));
    }
    Ok(Some(AppleCredentials {
        key_id: key_id.to_owned(),
        issuer_id: issuer_id.to_owned(),
        private_key,
        bundle_id: bundle_id.to_owned(),
    }))
}

// ---- JWT ---------------------------------------------------------------------------------------

/// Signs the ES256 JWT the App Store Server API accepts. The default [`P256Signer`] reads the `.p8`
/// PKCS#8 PEM; an adapter may keep the key in a KMS instead. The signature is the raw 64-byte
/// `r || s` form JWS uses, never DER.
pub trait Es256Signer {
    fn sign_es256(&self, private_key_pem: &str, message: &[u8]) -> Result<Vec<u8>, String>;
}

/// The real signer: P-256 with SHA-256 over the JWS signing input.
#[derive(Debug, Clone, Copy, Default)]
pub struct P256Signer;

impl Es256Signer for P256Signer {
    fn sign_es256(&self, private_key_pem: &str, message: &[u8]) -> Result<Vec<u8>, String> {
        let secret =
            p256::SecretKey::from_pkcs8_pem(private_key_pem).map_err(|error| error.to_string())?;
        let key = SigningKey::from(secret);
        let signature: p256::ecdsa::Signature = key.sign(message);
        Ok(signature.to_bytes().to_vec())
    }
}

#[derive(Debug, Serialize)]
struct JwtHeader<'a> {
    alg: &'static str,
    kid: &'a str,
    typ: &'static str,
}

#[derive(Debug, Serialize)]
struct JwtClaims<'a> {
    bid: &'a str,
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: &'static str,
}

/// The compact App Store Connect JWT (`alg=ES256`, `kid`, `typ=JWT`; `iss`, `iat`, `exp`, `aud`,
/// `bid`), valid for 20 minutes from `now`.
pub fn app_store_jwt<S: Es256Signer>(
    credentials: &AppleCredentials,
    now: DateTime<Utc>,
    signer: &S,
) -> Result<String, AppleApiError> {
    let issued_at = now.timestamp();
    let header = serde_json::to_vec(&JwtHeader {
        alg: "ES256",
        kid: &credentials.key_id,
        typ: "JWT",
    })
    .map_err(|_| AppleApiError::invalid_key(INVALID_P8))?;
    let claims = serde_json::to_vec(&JwtClaims {
        bid: &credentials.bundle_id,
        iss: &credentials.issuer_id,
        iat: issued_at,
        exp: issued_at + TOKEN_LIFETIME_SECONDS,
        aud: APPSTORE_AUDIENCE,
    })
    .map_err(|_| AppleApiError::invalid_key(INVALID_P8))?;
    let signing_input = format!("{}.{}", base64url(&header), base64url(&claims));
    let signature = signer
        .sign_es256(&credentials.private_key, signing_input.as_bytes())
        .map_err(|_| AppleApiError::invalid_key(INVALID_P8))?;
    Ok(format!("{signing_input}.{}", base64url(&signature)))
}

/// The compact App Store Connect JWT signed with the built-in [`P256Signer`], for adapters that
/// only need a token (a pre-warmed connection, a diagnostic).
pub fn p256_jwt(
    credentials: &AppleCredentials,
    now: DateTime<Utc>,
) -> Result<String, AppleApiError> {
    app_store_jwt(credentials, now, &P256Signer)
}

const INVALID_P8: &str = "The App Store in-app purchase key is not a valid .p8 private key.";

fn base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

// ---- Response and request bodies ---------------------------------------------------------------

/// `HistoryResponse`: one page of a customer's signed transactions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryResponse {
    pub signed_transactions: Option<Vec<String>>,
    pub has_more: Option<bool>,
    pub revision: Option<String>,
}

/// `RefundHistoryResponse`: one page of a customer's refunded signed transactions (Get Refund
/// History). The shape is the history response's.
pub type RefundHistoryResponse = HistoryResponse;

/// `StatusResponse`: the subscription groups of one customer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatusesResponse {
    pub data: Option<Vec<StatusGroup>>,
}

impl StatusesResponse {
    /// The groups Apple answered (an empty list when it named none).
    pub fn groups(&self) -> &[StatusGroup] {
        self.data.as_deref().unwrap_or_default()
    }
}

/// One subscription group's statuses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatusGroup {
    pub subscription_group_identifier: Option<String>,
    pub last_transactions: Option<Vec<LastTransaction>>,
}

impl StatusGroup {
    pub fn transactions(&self) -> &[LastTransaction] {
        self.last_transactions.as_deref().unwrap_or_default()
    }
}

/// The latest transaction of one chain, with its signed renewal info.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastTransaction {
    pub original_transaction_id: String,
    /// `1` active, `2` expired, `3` billing retry, `4` grace period, `5` revoked.
    pub status: i64,
    pub signed_transaction_info: String,
    pub signed_renewal_info: Option<String>,
}

/// `LookUpOrderIDResponse`: the signed transactions on an App Store order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LookupOrderResponse {
    /// `0` valid, `1` invalid.
    pub status: Option<i64>,
    pub signed_transactions: Option<Vec<String>>,
}

/// The one signed transaction a transaction-id lookup returns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TransactionInfoResponse {
    pub signed_transaction_info: String,
}

/// `Send Consumption Information` V1 (Advanced Commerce API transactions only): every field is one
/// of Apple's numbered buckets. Ported from `buildConsumptionRequest` in `services/refunds.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsumptionRequestV1 {
    pub account_tenure: i64,
    pub app_account_token: String,
    pub consumption_status: i64,
    pub customer_consented: bool,
    pub delivery_status: i64,
    pub lifetime_dollars_purchased: i64,
    pub lifetime_dollars_refunded: i64,
    pub platform: i64,
    pub play_time: i64,
    pub refund_preference: i64,
    pub sample_content_provided: bool,
    pub user_status: i64,
}

/// `Send Consumption Information` V2: the body every other In-App Purchase answers with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsumptionRequestV2 {
    pub customer_consented: bool,
    /// Milliunits, 0 to 100000. Never sent for auto-renewable subscriptions: Apple works it out from
    /// elapsed time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumption_percentage: Option<i64>,
    pub delivery_status: ConsumptionDeliveryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_preference: Option<RefundPreference>,
    pub sample_content_provided: bool,
}

/// `deliveryStatus` of a V2 consumption request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConsumptionDeliveryStatus {
    Delivered,
    UndeliveredQualityIssue,
    UndeliveredWrongItem,
    UndeliveredServerOutage,
    UndeliveredOther,
}

/// `refundPreference` of a V2 consumption request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RefundPreference {
    Decline,
    GrantFull,
    GrantProrated,
}

/// Which consumption request an Apple transaction takes: V1 only for Advanced Commerce API SKUs
/// (whose signed transaction carries `advancedCommerceInfo`), V2 for every other In-App Purchase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumptionVersion {
    V1,
    V2,
}

/// `consumptionVersionFor`.
pub fn consumption_version_of(transaction: &AppleTransaction) -> ConsumptionVersion {
    if transaction.has_advanced_commerce_info() {
        ConsumptionVersion::V1
    } else {
        ConsumptionVersion::V2
    }
}

/// `consumptionVersionOf`: a stored V1 body carries `accountTenure` (a V1 field V2 does not have).
pub fn consumption_version_of_body(body: &Value) -> Option<ConsumptionVersion> {
    body.is_object().then(|| {
        if body.get("accountTenure").is_some() {
            ConsumptionVersion::V1
        } else {
            ConsumptionVersion::V2
        }
    })
}

/// A Retention Messaging message (pre-release; needs Apple's approval).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionMessage {
    pub header: String,
    pub body: String,
}

/// `ExtendRenewalDateRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtendRenewalRequest {
    pub extend_by_days: i64,
    pub extend_reason_code: i64,
    pub request_identifier: String,
}

/// `ExtendRenewalDateResponse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtendRenewalResponse {
    pub effective_date: Option<i64>,
    pub original_transaction_id: Option<String>,
    pub success: Option<bool>,
    pub web_order_line_item_id: Option<String>,
}

/// `MassExtendRenewalDateRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MassExtendRequest {
    pub extend_by_days: i64,
    pub extend_reason_code: i64,
    pub request_identifier: String,
    pub product_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storefront_country_codes: Option<Vec<String>>,
}

/// `MassExtendRenewalDateResponse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MassExtendResponse {
    pub request_identifier: Option<String>,
}

/// `MassExtendRenewalDateStatusResponse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MassExtendStatusResponse {
    pub request_identifier: Option<String>,
    pub complete: Option<bool>,
    pub complete_date: Option<i64>,
    pub succeeded_count: Option<i64>,
    pub failed_count: Option<i64>,
}

// ---- Transport ---------------------------------------------------------------------------------

/// The HTTP method of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppleMethod {
    Get,
    Put,
    Post,
    Patch,
    Delete,
}

impl AppleMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Put => "PUT",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// One App Store Server API call, fully shaped, for an [`AppleTransport`] to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleRequest {
    pub method: AppleMethod,
    pub url: String,
    /// The App Store Connect JWT. The transport sets `Authorization: Bearer …`.
    pub bearer_token: String,
    /// The JSON body, when the call has one.
    pub body: Option<String>,
}

/// The HTTP answer, body as text (Apple answers JSON, or an empty 202).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleResponse {
    pub status: u16,
    pub body: String,
    /// The `Retry-After` header of a 429, as Apple sent it.
    pub retry_after: Option<String>,
}

impl AppleResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            retry_after: None,
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            body: String::new(),
            retry_after: None,
        }
    }

    pub fn with_retry_after(mut self, retry_after: impl Into<String>) -> Self {
        self.retry_after = Some(retry_after.into());
        self
    }
}

/// The network seam: the Worker adapts `worker::Fetch`, the self-host binary `reqwest`, and tests a
/// fake. A transport error is a message; it is classified transient, like a network failure or a
/// timeout in the TypeScript client.
pub trait AppleTransport {
    fn send(&self, request: AppleRequest) -> impl Future<Output = Result<AppleResponse, String>>;
}

/// Waits between rate-limit retries. The Worker sleeps with its runtime timer, the native binary with
/// tokio; tests use a recorder. [`NoSleeper`] is the default and returns at once.
pub trait Sleeper {
    fn sleep(&self, millis: u64) -> impl Future<Output = ()>;
}

/// The default sleeper: returns at once. Rate-limit retries are off unless a [`RateLimitRetry`] is
/// set; an adapter that enables them must supply a real sleeper (the Worker's timer, tokio) or the
/// retries fire back-to-back. Tests use a fake.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSleeper;

impl Sleeper for NoSleeper {
    async fn sleep(&self, _millis: u64) {}
}

/// Waiting on Apple's rate limit (HTTP 429). Off by default: SDK requests answer 503 at once and the
/// device retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitRetry {
    /// How many times one call waits and tries again after a 429.
    pub retries: u32,
    /// The longest single wait. A `Retry-After` further out gives up at once.
    pub max_wait_ms: i64,
}

impl RateLimitRetry {
    pub fn new(retries: u32, max_wait_ms: i64) -> Self {
        Self {
            retries,
            max_wait_ms,
        }
    }
}

// ---- Errors ------------------------------------------------------------------------------------

/// What went wrong with an App Store Server API call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppleErrorKind {
    /// The key id, issuer id or `.p8` is wrong (HTTP 401 or an unreadable key).
    InvalidKey,
    /// Apple is down, unreachable, rate limiting or answered something unreadable: retry later.
    StoreProblem,
    /// HTTP 429 after any allowed waits.
    RateLimited,
    /// Apple rejected the request itself (4xx other than 401, 404 and 429).
    Client,
}

impl AppleErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidKey => "invalid_key",
            Self::StoreProblem => "store_problem",
            Self::RateLimited => "rate_limited",
            Self::Client => "client",
        }
    }
}

/// A failure the SDK can be told about, in FullRevenue's error vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcAnswer {
    /// HTTP status FullRevenue answers.
    pub status: u16,
    /// FullRevenue's error code (`Codes`).
    pub code: u16,
    pub message: String,
}

/// Why an App Store Server API call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleApiError {
    pub kind: AppleErrorKind,
    /// Apple's HTTP status (`0` when the network failed).
    pub status: u16,
    /// Apple's `errorCode`, when it answered one.
    pub error_code: Option<i64>,
    pub message: String,
    /// For a 429: how long Apple asked to wait.
    pub retry_after_ms: Option<i64>,
}

impl AppleApiError {
    pub fn new(kind: AppleErrorKind, status: u16, message: impl Into<String>) -> Self {
        Self {
            kind,
            status,
            error_code: None,
            message: message.into(),
            retry_after_ms: None,
        }
    }

    pub fn invalid_key(message: impl Into<String>) -> Self {
        Self::new(AppleErrorKind::InvalidKey, 401, message)
    }

    pub fn store_problem(message: impl Into<String>) -> Self {
        Self::new(AppleErrorKind::StoreProblem, 0, message)
    }

    pub fn client(status: u16, error_code: Option<i64>, message: impl Into<String>) -> Self {
        Self {
            kind: AppleErrorKind::Client,
            status,
            error_code,
            message: message.into(),
            retry_after_ms: None,
        }
    }

    pub fn rate_limited(retry_after_ms: Option<i64>) -> Self {
        let wait = retry_after_ms
            .map(|millis| {
                format!(
                    "; Apple asks to wait {} s",
                    (millis.max(1) as f64 / 1000.0).ceil() as i64
                )
            })
            .unwrap_or_default();
        Self {
            kind: AppleErrorKind::RateLimited,
            status: 429,
            error_code: None,
            message: format!("Apple's rate limit was reached (HTTP 429){wait}. Try again later."),
            retry_after_ms,
        }
    }

    /// The answer the SDK or the caller gets.
    pub fn rc_answer(&self) -> RcAnswer {
        let (status, code) = match self.kind {
            AppleErrorKind::InvalidKey => (500, RC_INVALID_APPLE_SUBSCRIPTION_KEY),
            AppleErrorKind::StoreProblem | AppleErrorKind::RateLimited => (503, RC_STORE_PROBLEM),
            AppleErrorKind::Client => (400, RC_INVALID_RECEIPT),
        };
        RcAnswer {
            status,
            code,
            message: self.message.clone(),
        }
    }

    /// True when a retry could succeed (Apple's own 4xx answers are final).
    pub fn is_transient(&self) -> bool {
        matches!(
            self.kind,
            AppleErrorKind::StoreProblem | AppleErrorKind::RateLimited
        )
    }
}

impl fmt::Display for AppleApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AppleApiError {}

fn unreadable_response() -> AppleApiError {
    AppleApiError::store_problem("The App Store returned an unreadable response. Try again later.")
}

fn unanswered(status: u16) -> AppleApiError {
    AppleApiError {
        status,
        ..AppleApiError::store_problem(format!(
            "The App Store answered HTTP {status}. Try again later."
        ))
    }
}

/// Milliseconds until `Retry-After` allows another call, or `None` without a usable value.
///
/// Apple sends the UNIX time in milliseconds; the HTTP forms (seconds, or a date) are accepted too.
pub fn retry_after_ms(header: Option<&str>, now_ms: i64) -> Option<i64> {
    let value = header?.trim();
    if value.is_empty() {
        return None;
    }
    if is_decimal_number(value) {
        let number: f64 = value.parse().ok()?;
        let millis = if number > 1e11 {
            number - now_ms as f64
        } else {
            number * 1000.0
        };
        return Some(millis.max(0.0) as i64);
    }
    DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|at| (at.timestamp_millis() - now_ms).max(0))
}

/// `^\d+(\.\d+)?$`, the forms Apple's `Retry-After` takes as a number.
fn is_decimal_number(value: &str) -> bool {
    let mut parts = value.splitn(2, '.');
    let integer = parts.next().unwrap_or_default();
    if integer.is_empty() || !integer.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(fraction) => {
            !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit())
        }
    }
}

// ---- URLs --------------------------------------------------------------------------------------

/// `encodeURIComponent` (JS): every byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is percent-encoded,
/// upper-case hex, UTF-8 for everything above ASCII. Apple transaction ids and order ids are
/// alphanumeric, but a malformed one must never change the path.
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `URLSearchParams` value encoding: unreserved bytes stay, space is `+`.
fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `GET /inApps/v1/transactions/{transactionId}`: one signed transaction.
pub fn transaction_url(env: AppleEnv, transaction_id: &str) -> String {
    format!(
        "{}/inApps/v1/transactions/{}",
        env.host(),
        encode_uri_component(transaction_id)
    )
}

/// `GET /inApps/v2/history/{transactionId}?sort=ASCENDING[&revision=…]`: the customer's history.
pub fn history_url(env: AppleEnv, transaction_id: &str, revision: Option<&str>) -> String {
    let mut url = format!(
        "{}/inApps/v2/history/{}?sort=ASCENDING",
        env.host(),
        encode_uri_component(transaction_id)
    );
    if let Some(revision) = revision.filter(|revision| !revision.is_empty()) {
        url.push_str("&revision=");
        url.push_str(&encode_query_value(revision));
    }
    url
}

/// `GET /inApps/v2/refund/lookup/{transactionId}?revision=…`: Get Refund History.
pub fn refund_history_url(env: AppleEnv, transaction_id: &str, revision: Option<&str>) -> String {
    let mut url = format!(
        "{}/inApps/v2/refund/lookup/{}",
        env.host(),
        encode_uri_component(transaction_id)
    );
    if let Some(revision) = revision.filter(|revision| !revision.is_empty()) {
        url.push_str("?revision=");
        url.push_str(&encode_query_value(revision));
    }
    url
}

/// `GET /inApps/v1/subscriptions/{transactionId}`: Get All Subscription Statuses.
pub fn subscription_statuses_url(env: AppleEnv, transaction_id: &str) -> String {
    format!(
        "{}/inApps/v1/subscriptions/{}",
        env.host(),
        encode_uri_component(transaction_id)
    )
}

/// `GET /inApps/v1/lookup/{orderId}`: Look Up Order ID.
pub fn lookup_order_url(env: AppleEnv, order_id: &str) -> String {
    format!(
        "{}/inApps/v1/lookup/{}",
        env.host(),
        encode_uri_component(order_id)
    )
}

/// `PUT /inApps/v1/transactions/consumption/{transactionId}`: Send Consumption Information V1.
pub fn consumption_v1_url(env: AppleEnv, transaction_id: &str) -> String {
    format!(
        "{}/inApps/v1/transactions/consumption/{}",
        env.host(),
        encode_uri_component(transaction_id)
    )
}

/// `PUT /inApps/v2/transactions/consumption/{transactionId}`: Send Consumption Information V2, on
/// the messaging host Apple documents.
pub fn consumption_v2_url(env: AppleEnv, transaction_id: &str) -> String {
    format!(
        "{}/inApps/v2/transactions/consumption/{}",
        env.messaging_host(),
        encode_uri_component(transaction_id)
    )
}

/// `PUT /inApps/v1/messaging/message/{messageId}`: upload a Retention Messaging message.
pub fn retention_message_url(env: AppleEnv, message_id: &str) -> String {
    format!(
        "{}/inApps/v1/messaging/message/{}",
        env.messaging_host(),
        encode_uri_component(message_id)
    )
}

/// `PUT /inApps/v1/messaging/default/{productId}/{locale}`: the default message of a product.
pub fn retention_default_url(env: AppleEnv, product_id: &str, locale: &str) -> String {
    format!(
        "{}/inApps/v1/messaging/default/{}/{}",
        env.messaging_host(),
        encode_uri_component(product_id),
        encode_uri_component(locale)
    )
}

/// `PUT /inApps/v1/messaging/realtime/url`: the real-time message URL.
pub fn retention_realtime_url(env: AppleEnv) -> String {
    format!("{}/inApps/v1/messaging/realtime/url", env.messaging_host())
}

/// `PUT /inApps/v1/subscriptions/extend/{originalTransactionId}`: Extend a Subscription Renewal Date.
pub fn extend_renewal_url(env: AppleEnv, original_transaction_id: &str) -> String {
    format!(
        "{}/inApps/v1/subscriptions/extend/{}",
        env.host(),
        encode_uri_component(original_transaction_id)
    )
}

/// `POST /inApps/v1/subscriptions/extend/mass`: extend every subscriber of a product.
pub fn mass_extend_url(env: AppleEnv) -> String {
    format!("{}/inApps/v1/subscriptions/extend/mass", env.host())
}

/// `GET /inApps/v1/subscriptions/extend/mass/{productId}/{requestIdentifier}`: status of a mass
/// extension.
pub fn mass_extend_status_url(env: AppleEnv, product_id: &str, request_identifier: &str) -> String {
    format!(
        "{}/inApps/v1/subscriptions/extend/mass/{}/{}",
        env.host(),
        encode_uri_component(product_id),
        encode_uri_component(request_identifier)
    )
}

// ---- Client ------------------------------------------------------------------------------------

/// The App Store Server API over an injected transport and signer.
pub struct AppStoreServerApi<T, S = P256Signer, W = NoSleeper> {
    credentials: AppleCredentials,
    transport: T,
    signer: S,
    sleeper: W,
    rate_limit: Option<RateLimitRetry>,
    tokens: Option<AppleTokenCache>,
}

impl<T> AppStoreServerApi<T, P256Signer, NoSleeper> {
    /// A client that signs with the `.p8` directly, never waits on a 429 and needs no sleeper.
    pub fn new(credentials: AppleCredentials, transport: T) -> Self {
        Self {
            credentials,
            transport,
            signer: P256Signer,
            sleeper: NoSleeper,
            rate_limit: None,
            tokens: None,
        }
    }
}

impl<T, S, W> AppStoreServerApi<T, S, W> {
    pub fn credentials(&self) -> &AppleCredentials {
        &self.credentials
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn rate_limit(&self) -> Option<RateLimitRetry> {
        self.rate_limit
    }

    /// Replaces the signer (a KMS-backed implementation, or a test).
    pub fn with_signer<S2>(self, signer: S2) -> AppStoreServerApi<T, S2, W> {
        AppStoreServerApi {
            credentials: self.credentials,
            transport: self.transport,
            signer,
            sleeper: self.sleeper,
            rate_limit: self.rate_limit,
            tokens: self.tokens,
        }
    }

    /// Replaces the sleeper used between rate-limit retries.
    pub fn with_sleeper<W2>(self, sleeper: W2) -> AppStoreServerApi<T, S, W2> {
        AppStoreServerApi {
            credentials: self.credentials,
            transport: self.transport,
            signer: self.signer,
            sleeper,
            rate_limit: self.rate_limit,
            tokens: self.tokens,
        }
    }

    /// Keeps the App Store Connect JWT for nineteen minutes instead of signing one per call.
    /// Share one [`AppleTokenCache`] between clients that use the same key.
    pub fn with_token_cache(mut self, tokens: AppleTokenCache) -> Self {
        self.tokens = Some(tokens);
        self
    }

    /// Enables waiting on HTTP 429 up to [`RateLimitRetry::max_wait_ms`].
    pub fn with_rate_limit(mut self, rate_limit: RateLimitRetry) -> Self {
        self.rate_limit = Some(rate_limit);
        self
    }
}

impl<T: AppleTransport, S: Es256Signer, W: Sleeper> AppStoreServerApi<T, S, W> {
    /// A fresh App Store Connect JWT, valid for 20 minutes from `now`.
    ///
    /// Every call mints one unless a cache is installed with [`Self::with_token_cache`]; Apple
    /// accepts a new token per request, and the cache keeps one for nineteen minutes.
    pub fn token(&self, now: DateTime<Utc>) -> Result<String, AppleApiError> {
        if let Some(tokens) = &self.tokens
            && let Some(token) = tokens.get(&self.credentials, now)
        {
            return Ok(token);
        }
        let token = app_store_jwt(&self.credentials, now, &self.signer)?;
        if let Some(tokens) = &self.tokens {
            tokens.insert(&self.credentials, token.clone(), now);
        }
        Ok(token)
    }

    /// One call against the App Store Server API host: the parsed body, or `None` on 404.
    pub async fn get(
        &self,
        env: AppleEnv,
        path: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Value>, AppleApiError> {
        self.send(env, AppleMethod::Get, path, None, now).await
    }

    /// One authorised call: the parsed body (`{}` for an empty 2xx), or `None` on 404. 5xx and
    /// network failures are [`AppleErrorKind::StoreProblem`], 401 is a key problem, other 4xx answers
    /// keep Apple's error code.
    pub async fn send(
        &self,
        env: AppleEnv,
        method: AppleMethod,
        path: &str,
        body: Option<&Value>,
        now: DateTime<Utc>,
    ) -> Result<Option<Value>, AppleApiError> {
        let url = format!("{}{}", env.host(), path);
        self.call(&url, method, body, now).await
    }

    async fn call(
        &self,
        url: &str,
        method: AppleMethod,
        body: Option<&Value>,
        now: DateTime<Utc>,
    ) -> Result<Option<Value>, AppleApiError> {
        let token = self.token(now)?;
        let body =
            match body {
                Some(body) => Some(serde_json::to_string(body).map_err(|_| {
                    AppleApiError::store_problem("The request could not be encoded.")
                })?),
                None => None,
            };
        let mut attempt = 0;
        loop {
            let request = AppleRequest {
                method,
                url: url.to_owned(),
                bearer_token: token.clone(),
                body: body.clone(),
            };
            let response = self.transport.send(request).await.map_err(|reason| {
                AppleApiError::store_problem(format!(
                    "The App Store could not be reached ({reason}). Try again later."
                ))
            })?;
            if response.status == 429 {
                let wait_ms =
                    retry_after_ms(response.retry_after.as_deref(), now.timestamp_millis());
                if let Some(rate_limit) = self.rate_limit
                    && attempt < rate_limit.retries
                {
                    let wait = wait_ms.unwrap_or_else(|| 1000 * 2_i64.pow(attempt.min(20)));
                    if wait <= rate_limit.max_wait_ms {
                        self.sleeper.sleep(wait.max(0) as u64).await;
                        attempt += 1;
                        continue;
                    }
                }
                return Err(AppleApiError::rate_limited(wait_ms));
            }
            if response.status == 404 {
                return Ok(None);
            }
            if response.status == 401 {
                return Err(AppleApiError::invalid_key(
                    "The App Store rejected the in-app purchase key (key_id, issuer_id or private_key is wrong).",
                ));
            }
            if response.status >= 500 {
                return Err(unanswered(response.status));
            }
            if !(200..300).contains(&response.status) {
                return Err(client_error(response));
            }
            let value = if response.body.trim().is_empty() {
                Value::Object(Map::new())
            } else {
                serde_json::from_str(&response.body).map_err(|_| unreadable_response())?
            };
            return Ok(Some(value));
        }
    }

    /// `GET /inApps/v1/transactions/{id}`: one signed transaction, or `None` when Apple does not
    /// know it in this environment.
    pub async fn transaction(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<TransactionInfoResponse>, AppleApiError> {
        let url = transaction_url(env, transaction_id);
        match self.call(&url, AppleMethod::Get, None, now).await? {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }

    /// `GET /inApps/v2/history/{id}`: every signed transaction of the customer, following
    /// pagination. `None` when Apple does not know the transaction in this environment; a later page
    /// that 404s keeps the pages already read.
    pub async fn history(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Vec<String>>, AppleApiError> {
        let mut out = Vec::new();
        let mut revision: Option<String> = None;
        for page in 0..MAX_HISTORY_PAGES {
            let url = history_url(env, transaction_id, revision.as_deref());
            let Some(value) = self.call(&url, AppleMethod::Get, None, now).await? else {
                return Ok((page > 0).then_some(out));
            };
            let body: HistoryResponse = parse_value(value)?;
            out.extend(body.signed_transactions.unwrap_or_default());
            let next = body.revision.filter(|revision| !revision.is_empty());
            if body.has_more != Some(true) || next.is_none() {
                break;
            }
            revision = next;
        }
        Ok(Some(out))
    }

    /// `GET /inApps/v2/refund/lookup/{id}`: every refunded signed transaction of the customer,
    /// following pagination. `None` when Apple does not know the transaction in this environment.
    pub async fn refund_history(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Vec<String>>, AppleApiError> {
        let mut out = Vec::new();
        let mut revision: Option<String> = None;
        for page in 0..MAX_HISTORY_PAGES {
            let url = refund_history_url(env, transaction_id, revision.as_deref());
            let Some(value) = self.call(&url, AppleMethod::Get, None, now).await? else {
                return Ok((page > 0).then_some(out));
            };
            let body: RefundHistoryResponse = parse_value(value)?;
            out.extend(body.signed_transactions.unwrap_or_default());
            let next = body.revision.filter(|revision| !revision.is_empty());
            if body.has_more != Some(true) || next.is_none() {
                break;
            }
            revision = next;
        }
        Ok(Some(out))
    }

    /// `GET /inApps/v1/subscriptions/{id}`: Get All Subscription Statuses.
    pub async fn subscription_statuses(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<StatusesResponse>, AppleApiError> {
        let url = subscription_statuses_url(env, transaction_id);
        match self.call(&url, AppleMethod::Get, None, now).await? {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }

    /// `GET /inApps/v1/lookup/{orderId}`: Look Up Order ID. Status 0 is valid, 1 invalid.
    pub async fn lookup_order(
        &self,
        env: AppleEnv,
        order_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<LookupOrderResponse>, AppleApiError> {
        let url = lookup_order_url(env, order_id);
        match self.call(&url, AppleMethod::Get, None, now).await? {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }

    /// Send Consumption Information V1 (Advanced Commerce API transactions): 202 Accepted, no body.
    /// `false` when Apple does not know the transaction (404).
    pub async fn send_consumption_information_v1(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        body: &ConsumptionRequestV1,
        now: DateTime<Utc>,
    ) -> Result<bool, AppleApiError> {
        let url = consumption_v1_url(env, transaction_id);
        let body = serde_json::to_value(body)
            .map_err(|_| AppleApiError::store_problem("The request could not be encoded."))?;
        Ok(self
            .call(&url, AppleMethod::Put, Some(&body), now)
            .await?
            .is_some())
    }

    /// Send Consumption Information V2 (every other In-App Purchase): 202 Accepted, no body.
    /// `false` when Apple does not know the transaction (404).
    pub async fn send_consumption_information(
        &self,
        env: AppleEnv,
        transaction_id: &str,
        body: &ConsumptionRequestV2,
        now: DateTime<Utc>,
    ) -> Result<bool, AppleApiError> {
        let url = consumption_v2_url(env, transaction_id);
        let body = serde_json::to_value(body)
            .map_err(|_| AppleApiError::store_problem("The request could not be encoded."))?;
        Ok(self
            .call(&url, AppleMethod::Put, Some(&body), now)
            .await?
            .is_some())
    }

    /// Retention Messaging: upload a message. Needs Apple's approval.
    pub async fn upload_retention_message(
        &self,
        env: AppleEnv,
        message_id: &str,
        message: &RetentionMessage,
        now: DateTime<Utc>,
    ) -> Result<bool, AppleApiError> {
        let url = retention_message_url(env, message_id);
        let body = serde_json::to_value(message)
            .map_err(|_| AppleApiError::store_problem("The request could not be encoded."))?;
        Ok(self
            .call(&url, AppleMethod::Put, Some(&body), now)
            .await?
            .is_some())
    }

    /// Retention Messaging: configure a product's default message for a locale.
    pub async fn configure_default_retention_message(
        &self,
        env: AppleEnv,
        product_id: &str,
        locale: &str,
        message_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppleApiError> {
        let url = retention_default_url(env, product_id, locale);
        Ok(self
            .call(
                &url,
                AppleMethod::Put,
                Some(&json!({ "messageIdentifier": message_id })),
                now,
            )
            .await?
            .is_some())
    }

    /// Retention Messaging: configure the real-time message URL.
    pub async fn configure_realtime_url(
        &self,
        env: AppleEnv,
        realtime_url: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppleApiError> {
        let url = retention_realtime_url(env);
        Ok(self
            .call(
                &url,
                AppleMethod::Put,
                Some(&json!({ "realtimeURL": realtime_url })),
                now,
            )
            .await?
            .is_some())
    }

    /// Extend a Subscription Renewal Date: up to 90 days, twice a year per customer.
    pub async fn extend_renewal_date(
        &self,
        env: AppleEnv,
        original_transaction_id: &str,
        body: &ExtendRenewalRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<ExtendRenewalResponse>, AppleApiError> {
        let url = extend_renewal_url(env, original_transaction_id);
        let body = serde_json::to_value(body)
            .map_err(|_| AppleApiError::store_problem("The request could not be encoded."))?;
        match self.call(&url, AppleMethod::Put, Some(&body), now).await? {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }

    /// Extend Subscription Renewal Dates for All Active Subscribers of one product.
    pub async fn mass_extend_renewal_date(
        &self,
        env: AppleEnv,
        body: &MassExtendRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<MassExtendResponse>, AppleApiError> {
        let body = serde_json::to_value(body)
            .map_err(|_| AppleApiError::store_problem("The request could not be encoded."))?;
        match self
            .call(&mass_extend_url(env), AppleMethod::Post, Some(&body), now)
            .await?
        {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }

    /// Status of a mass extension request.
    pub async fn mass_extend_status(
        &self,
        env: AppleEnv,
        product_id: &str,
        request_identifier: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<MassExtendStatusResponse>, AppleApiError> {
        let url = mass_extend_status_url(env, product_id, request_identifier);
        match self.call(&url, AppleMethod::Get, None, now).await? {
            Some(value) => Ok(Some(parse_value(value)?)),
            None => Ok(None),
        }
    }
}

fn parse_value<T: DeserializeOwned>(value: Value) -> Result<T, AppleApiError> {
    serde_json::from_value(value).map_err(|_| unreadable_response())
}

/// A 4xx other than 401/404/429: Apple rejected the request itself. Its `errorCode` is kept (for
/// example 4000210, "this is an Advanced Commerce transaction").
fn client_error(response: AppleResponse) -> AppleApiError {
    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    let error_code = body.get("errorCode").and_then(Value::as_i64);
    let message = body
        .get("errorMessage")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("App Store Server API answered {}", response.status));
    AppleApiError::client(response.status, error_code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;
    use p256::pkcs8::EncodePrivateKey;
    use std::cell::RefCell;
    use std::future::Future;

    const KEY_ID: &str = "KEY123";
    const ISSUER: &str = "issuer-uuid";
    const BUNDLE: &str = "com.example.scanner";
    const T0: i64 = 1_788_264_000_000;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp_millis(T0).expect("a valid date")
    }

    /// A throwaway `.p8` and its public key.
    fn key() -> (String, VerifyingKey) {
        let key = p256::SecretKey::random(&mut rand::rngs::OsRng);
        let signing = SigningKey::from(key.clone());
        let verifying = *signing.verifying_key();
        let pem = key
            .to_pkcs8_pem(Default::default())
            .expect("PKCS#8 PEM")
            .to_string();
        (pem, verifying)
    }

    fn credentials() -> AppleCredentials {
        AppleCredentials {
            key_id: KEY_ID.into(),
            issuer_id: ISSUER.into(),
            private_key: key().0,
            bundle_id: BUNDLE.into(),
        }
    }

    #[derive(Default)]
    struct FakeTransport {
        responses: RefCell<Vec<Result<AppleResponse, String>>>,
        requests: RefCell<Vec<AppleRequest>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<AppleResponse>) -> Self {
            Self {
                responses: RefCell::new(responses.into_iter().map(Ok).collect()),
                requests: RefCell::new(Vec::new()),
            }
        }

        fn failing(message: &str) -> Self {
            Self {
                responses: RefCell::new(vec![Err(message.to_owned())]),
                requests: RefCell::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<AppleRequest> {
            self.requests.borrow().clone()
        }
    }

    impl AppleTransport for FakeTransport {
        fn send(
            &self,
            request: AppleRequest,
        ) -> impl Future<Output = Result<AppleResponse, String>> {
            self.requests.borrow_mut().push(request);
            let response = self.responses.borrow_mut().remove(0);
            async move { response }
        }
    }

    #[derive(Clone, Default)]
    struct FakeSleeper {
        waits: std::rc::Rc<RefCell<Vec<u64>>>,
    }

    impl FakeSleeper {
        fn waits(&self) -> Vec<u64> {
            self.waits.borrow().clone()
        }
    }

    impl Sleeper for FakeSleeper {
        async fn sleep(&self, millis: u64) {
            self.waits.borrow_mut().push(millis);
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("the test future should be ready at once"),
        }
    }

    fn test_api(responses: Vec<AppleResponse>) -> AppStoreServerApi<FakeTransport> {
        AppStoreServerApi::new(credentials(), FakeTransport::new(responses))
    }

    fn json_response(status: u16, body: &str) -> AppleResponse {
        AppleResponse::json(status, body)
    }

    fn decode_part(part: &str) -> Value {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(part)
            .expect("base64url");
        serde_json::from_slice(&bytes).expect("JSON")
    }

    #[test]
    fn the_app_store_connect_jwt_carries_apple_claims() {
        let (private_key, public_key) = key();
        let credentials = AppleCredentials {
            key_id: KEY_ID.into(),
            issuer_id: ISSUER.into(),
            private_key,
            bundle_id: BUNDLE.into(),
        };
        let jwt = app_store_jwt(&credentials, now(), &P256Signer).expect("a JWT");
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header = decode_part(parts[0]);
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["kid"], KEY_ID);
        assert_eq!(header["typ"], "JWT");
        let claims = decode_part(parts[1]);
        assert_eq!(claims["iss"], ISSUER);
        assert_eq!(claims["aud"], APPSTORE_AUDIENCE);
        assert_eq!(claims["bid"], BUNDLE);
        assert_eq!(claims["iat"], T0 / 1000);
        assert_eq!(claims["exp"], T0 / 1000 + 1200);

        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(parts[2])
            .expect("signature");
        let signature = p256::ecdsa::Signature::from_slice(&signature).expect("raw signature");
        public_key
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .expect("the signature verifies");
    }

    #[test]
    fn credentials_follow_revenuecat_field_names_and_reports_incomplete_keys() {
        let credentials = json!({
            "subscription_key_id": "KEY123",
            "key_id": "ignored",
            "subscription_key_issuer": "issuer-uuid",
            "subscription_private_key": "-----BEGIN PRIVATE KEY-----\\nabc\\n-----END PRIVATE KEY-----",
            "bundle_id": BUNDLE,
        });
        let parsed = apple_credentials(&credentials, Some("app.bundle"))
            .unwrap()
            .unwrap();
        assert_eq!(parsed.key_id, "KEY123");
        assert_eq!(parsed.issuer_id, "issuer-uuid");
        assert_eq!(parsed.bundle_id, BUNDLE);
        assert!(parsed.private_key.contains('\n'));
        assert!(!parsed.private_key.contains("\\n"));

        let short = json!({
            "key_id": "KEY123",
            "issuer_id": "issuer-uuid",
            "private_key": "p8",
        });
        assert_eq!(
            apple_credentials(&short, Some(BUNDLE))
                .unwrap()
                .unwrap()
                .bundle_id,
            BUNDLE
        );
        assert_eq!(apple_credentials(&json!({}), Some(BUNDLE)), Ok(None));
        assert_eq!(
            apple_credentials(&json!({ "key_id": "KEY123" }), Some(BUNDLE)),
            Err(AppleApiError::invalid_key(
                "The App Store in-app purchase key is incomplete: key_id, issuer_id, private_key and a bundle id are required.",
            ))
        );
        assert_eq!(
            apple_credentials(&short, None),
            Err(AppleApiError::invalid_key(
                "The App Store in-app purchase key is incomplete: key_id, issuer_id, private_key and a bundle id are required.",
            ))
        );
    }

    #[test]
    fn history_follows_pagination_with_the_revision() {
        let api = test_api(vec![
            json_response(
                200,
                r#"{"signedTransactions":["a","b"],"hasMore":true,"revision":"2"}"#,
            ),
            json_response(
                200,
                r#"{"signedTransactions":["c"],"hasMore":false,"revision":"3"}"#,
            ),
        ]);
        let history = block_on(api.history(AppleEnv::Production, "2000000001", now()))
            .expect("answers")
            .expect("a history");
        assert_eq!(history, ["a", "b", "c"]);
        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{PRODUCTION_HOST}/inApps/v2/history/2000000001?sort=ASCENDING")
        );
        assert_eq!(
            requests[1].url,
            format!("{PRODUCTION_HOST}/inApps/v2/history/2000000001?sort=ASCENDING&revision=2")
        );
        assert_eq!(requests[0].method, AppleMethod::Get);
        assert_eq!(requests[0].body, None);
    }

    #[test]
    fn refund_history_follows_the_refund_lookup_pagination() {
        let api = test_api(vec![
            json_response(
                200,
                r#"{"signedTransactions":["refund-1"],"hasMore":true,"revision":"r2"}"#,
            ),
            json_response(
                200,
                r#"{"signedTransactions":["refund-2"],"hasMore":false}"#,
            ),
        ]);
        let refunds = block_on(api.refund_history(AppleEnv::Production, "2000000001", now()))
            .expect("answers")
            .expect("a refund history");
        assert_eq!(refunds, ["refund-1", "refund-2"]);
        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{PRODUCTION_HOST}/inApps/v2/refund/lookup/2000000001")
        );
        assert_eq!(
            requests[1].url,
            format!("{PRODUCTION_HOST}/inApps/v2/refund/lookup/2000000001?revision=r2")
        );
    }

    #[test]
    fn a_5xx_keeps_its_http_status_and_the_credentials_never_print_the_key() {
        let api = test_api(vec![json_response(502, "")]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("5xx");
        assert_eq!(error.status, 502);
        let debug = format!("{:?}", credentials());
        assert!(debug.contains("AppleCredentials"));
        assert!(debug.contains("[redacted]"));
        assert!(!debug.contains("PRIVATE KEY"));
    }

    #[test]
    fn history_is_none_when_apple_does_not_know_the_transaction() {
        let api = test_api(vec![json_response(404, r#"{"errorCode":4040010}"#)]);
        assert_eq!(
            block_on(api.history(AppleEnv::Sandbox, "9", now())),
            Ok(None)
        );
        // A later page that 404s keeps what was read.
        let api = test_api(vec![
            json_response(
                200,
                r#"{"signedTransactions":["a"],"hasMore":true,"revision":"2"}"#,
            ),
            json_response(404, r#"{"errorCode":4040010}"#),
        ]);
        assert_eq!(
            block_on(api.history(AppleEnv::Production, "9", now())),
            Ok(Some(vec!["a".into()]))
        );
    }

    #[test]
    fn subscriptions_transactions_and_orders_use_their_urls() {
        let api = test_api(vec![
            json_response(
                200,
                r#"{"data":[{"subscriptionGroupIdentifier":"g1","lastTransactions":[{"originalTransactionId":"2000000001","status":1,"signedTransactionInfo":"tx","signedRenewalInfo":"rn"}]}]}"#,
            ),
            json_response(200, r#"{"signedTransactionInfo":"tx"}"#),
            json_response(200, r#"{"status":0,"signedTransactions":["tx1","tx2"]}"#),
        ]);
        let statuses =
            block_on(api.subscription_statuses(AppleEnv::Production, "2000000001", now()))
                .unwrap()
                .unwrap();
        let last = &statuses.groups()[0].transactions()[0];
        assert_eq!(last.original_transaction_id, "2000000001");
        assert_eq!(last.status, 1);
        assert_eq!(last.signed_renewal_info.as_deref(), Some("rn"));

        let transaction = block_on(api.transaction(AppleEnv::Production, "2000000001", now()))
            .unwrap()
            .unwrap();
        assert_eq!(transaction.signed_transaction_info, "tx");

        let order = block_on(api.lookup_order(AppleEnv::Sandbox, "W123456789", now()))
            .unwrap()
            .unwrap();
        assert_eq!(order.status, Some(0));
        assert_eq!(
            order.signed_transactions.as_deref(),
            Some(&["tx1".to_owned(), "tx2".to_owned()][..])
        );

        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{PRODUCTION_HOST}/inApps/v1/subscriptions/2000000001")
        );
        assert_eq!(
            requests[1].url,
            format!("{PRODUCTION_HOST}/inApps/v1/transactions/2000000001")
        );
        assert_eq!(
            requests[2].url,
            format!("{SANDBOX_HOST}/inApps/v1/lookup/W123456789")
        );
        let token = requests[0].bearer_token.split('.').collect::<Vec<_>>();
        assert_eq!(token.len(), 3);
        assert_eq!(decode_part(token[0])["kid"], KEY_ID);
    }

    #[test]
    fn consumption_v2_goes_to_the_messaging_host_and_v1_to_the_api_host() {
        let api = test_api(vec![AppleResponse::empty(202), AppleResponse::empty(202)]);
        let v1 = ConsumptionRequestV1 {
            account_tenure: 3,
            app_account_token: "token".into(),
            consumption_status: 2,
            customer_consented: true,
            delivery_status: 0,
            lifetime_dollars_purchased: 2,
            lifetime_dollars_refunded: 1,
            platform: 1,
            play_time: 3,
            refund_preference: 1,
            sample_content_provided: false,
            user_status: 1,
        };
        assert_eq!(
            block_on(api.send_consumption_information_v1(
                AppleEnv::Production,
                "3000000001",
                &v1,
                now()
            )),
            Ok(true)
        );
        let v2 = ConsumptionRequestV2 {
            customer_consented: true,
            consumption_percentage: Some(25_000),
            delivery_status: ConsumptionDeliveryStatus::Delivered,
            refund_preference: Some(RefundPreference::GrantProrated),
            sample_content_provided: true,
        };
        assert_eq!(
            block_on(api.send_consumption_information(AppleEnv::Sandbox, "2000000001", &v2, now())),
            Ok(true)
        );
        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{PRODUCTION_HOST}/inApps/v1/transactions/consumption/3000000001")
        );
        assert_eq!(
            requests[1].url,
            format!("{MESSAGING_SANDBOX_HOST}/inApps/v2/transactions/consumption/2000000001")
        );
        assert_eq!(requests[0].method, AppleMethod::Put);
        let body: Value = serde_json::from_str(requests[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({
                "customerConsented": true,
                "consumptionPercentage": 25_000,
                "deliveryStatus": "DELIVERED",
                "refundPreference": "GRANT_PRORATED",
                "sampleContentProvided": true,
            })
        );
        let v1_body: Value = serde_json::from_str(requests[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(v1_body["accountTenure"], 3);
    }

    #[test]
    fn consumption_version_depends_on_advanced_commerce() {
        let plain: AppleTransaction = serde_json::from_value(json!({})).unwrap();
        assert_eq!(consumption_version_of(&plain), ConsumptionVersion::V2);
        let advanced: AppleTransaction =
            serde_json::from_value(json!({ "advancedCommerceInfo": { "items": [] } })).unwrap();
        assert_eq!(consumption_version_of(&advanced), ConsumptionVersion::V1);
        assert_eq!(
            consumption_version_of_body(&json!({ "accountTenure": 1 })),
            Some(ConsumptionVersion::V1)
        );
        assert_eq!(
            consumption_version_of_body(&json!({ "deliveryStatus": "DELIVERED" })),
            Some(ConsumptionVersion::V2)
        );
        assert_eq!(consumption_version_of_body(&Value::Null), None);
    }

    #[test]
    fn extensions_and_retention_messages_use_their_documented_bodies() {
        let api = test_api(vec![
            json_response(200, r#"{"success":true,"effectiveDate":1790000000000}"#),
            json_response(200, r#"{"requestIdentifier":"req-1"}"#),
            json_response(200, r#"{"complete":true,"succeededCount":3}"#),
            AppleResponse::empty(200),
            AppleResponse::empty(200),
            AppleResponse::empty(200),
        ]);
        let extend = ExtendRenewalRequest {
            extend_by_days: 30,
            extend_reason_code: 1,
            request_identifier: "req-1".into(),
        };
        let response =
            block_on(api.extend_renewal_date(AppleEnv::Production, "2000000001", &extend, now()))
                .unwrap()
                .unwrap();
        assert_eq!(response.success, Some(true));
        let mass = MassExtendRequest {
            extend_by_days: 30,
            extend_reason_code: 1,
            request_identifier: "req-1".into(),
            product_id: "pro_monthly".into(),
            storefront_country_codes: Some(vec!["USA".into()]),
        };
        let response = block_on(api.mass_extend_renewal_date(AppleEnv::Production, &mass, now()))
            .unwrap()
            .unwrap();
        assert_eq!(response.request_identifier.as_deref(), Some("req-1"));
        let status =
            block_on(api.mass_extend_status(AppleEnv::Production, "pro_monthly", "req-1", now()))
                .unwrap()
                .unwrap();
        assert_eq!(status.succeeded_count, Some(3));
        block_on(api.upload_retention_message(
            AppleEnv::Production,
            "msg-1",
            &RetentionMessage {
                header: "Wait".into(),
                body: "Here is 20% off".into(),
            },
            now(),
        ))
        .unwrap();
        block_on(api.configure_default_retention_message(
            AppleEnv::Production,
            "pro_monthly",
            "en-US",
            "msg-1",
            now(),
        ))
        .unwrap();
        block_on(api.configure_realtime_url(
            AppleEnv::Production,
            "https://example.test/apple",
            now(),
        ))
        .unwrap();

        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{PRODUCTION_HOST}/inApps/v1/subscriptions/extend/2000000001")
        );
        assert_eq!(
            requests[1].url,
            format!("{PRODUCTION_HOST}/inApps/v1/subscriptions/extend/mass")
        );
        assert_eq!(requests[1].method, AppleMethod::Post);
        assert_eq!(
            requests[2].url,
            format!("{PRODUCTION_HOST}/inApps/v1/subscriptions/extend/mass/pro_monthly/req-1")
        );
        assert_eq!(
            requests[3].url,
            format!("{MESSAGING_PRODUCTION_HOST}/inApps/v1/messaging/message/msg-1")
        );
        assert_eq!(
            requests[4].url,
            format!("{MESSAGING_PRODUCTION_HOST}/inApps/v1/messaging/default/pro_monthly/en-US")
        );
        assert_eq!(
            requests[5].url,
            format!("{MESSAGING_PRODUCTION_HOST}/inApps/v1/messaging/realtime/url")
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[5].body.as_deref().unwrap()).unwrap(),
            json!({ "realtimeURL": "https://example.test/apple" })
        );
    }

    #[test]
    fn waits_as_retry_after_asks_then_succeeds() {
        let sleeper = FakeSleeper::default();
        let api = test_api(vec![
            AppleResponse::empty(429).with_retry_after((T0 + 1500).to_string()),
            json_response(200, r#"{"ok":2}"#),
        ])
        .with_sleeper(sleeper.clone())
        .with_rate_limit(RateLimitRetry::new(2, 5000));
        let value = block_on(api.get(AppleEnv::Production, "/x", now()))
            .unwrap()
            .unwrap();
        assert_eq!(value, json!({ "ok": 2 }));
        assert_eq!(api.transport().requests().len(), 2);
        assert_eq!(sleeper.waits(), [1500]);
    }

    #[test]
    fn gives_up_when_retry_after_is_further_out_than_the_longest_wait() {
        let api = test_api(vec![
            AppleResponse::empty(429).with_retry_after((T0 + 60_000).to_string()),
        ])
        .with_sleeper(FakeSleeper::default())
        .with_rate_limit(RateLimitRetry::new(2, 5000));
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("429");
        assert_eq!(error.kind, AppleErrorKind::RateLimited);
        assert_eq!(
            error.message,
            "Apple's rate limit was reached (HTTP 429); Apple asks to wait 60 s. Try again later."
        );
        assert_eq!(error.retry_after_ms, Some(60_000));
        assert_eq!(error.rc_answer().status, 503);
        assert_eq!(error.rc_answer().code, RC_STORE_PROBLEM);
        assert_eq!(api.transport().requests().len(), 1);
    }

    #[test]
    fn retries_run_out_with_exponential_backoff() {
        let sleeper = FakeSleeper::default();
        let api = test_api(vec![
            AppleResponse::empty(429),
            AppleResponse::empty(429),
            AppleResponse::empty(429),
        ])
        .with_sleeper(sleeper.clone())
        .with_rate_limit(RateLimitRetry::new(2, 5000));
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("429");
        assert_eq!(error.kind, AppleErrorKind::RateLimited);
        assert_eq!(
            error.message,
            "Apple's rate limit was reached (HTTP 429). Try again later."
        );
        assert_eq!(api.transport().requests().len(), 3);
        assert_eq!(sleeper.waits(), [1000, 2000]);
    }

    #[test]
    fn without_retries_a_429_fails_at_once() {
        let api = test_api(vec![AppleResponse::empty(429).with_retry_after("2")]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("429");
        assert_eq!(error.kind, AppleErrorKind::RateLimited);
        assert_eq!(error.rc_answer().status, 503);
        assert_eq!(api.transport().requests().len(), 1);
    }

    #[test]
    fn names_the_reason_for_a_network_failure_a_timeout_and_a_5xx() {
        let api = AppStoreServerApi::new(
            credentials(),
            FakeTransport::failing("TypeError: fetch failed"),
        );
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("network");
        assert_eq!(
            error.message,
            "The App Store could not be reached (TypeError: fetch failed). Try again later."
        );
        assert_eq!(error.kind, AppleErrorKind::StoreProblem);
        assert_eq!(error.rc_answer().status, 503);
        assert_eq!(error.rc_answer().code, RC_STORE_PROBLEM);

        let api = AppStoreServerApi::new(
            credentials(),
            FakeTransport::failing("no answer within 15 s"),
        );
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("timeout");
        assert_eq!(
            error.message,
            "The App Store could not be reached (no answer within 15 s). Try again later."
        );

        let api = test_api(vec![json_response(502, "")]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("5xx");
        assert_eq!(
            error.message,
            "The App Store answered HTTP 502. Try again later."
        );
        assert!(error.is_transient());
    }

    #[test]
    fn a_rejected_key_is_a_7234_so_the_sdk_retries_the_purchase() {
        let api = test_api(vec![json_response(401, r#"{"errorCode":4010000}"#)]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("401");
        assert_eq!(error.kind, AppleErrorKind::InvalidKey);
        assert_eq!(error.rc_answer().status, 500);
        assert_eq!(error.rc_answer().code, RC_INVALID_APPLE_SUBSCRIPTION_KEY);
        assert_eq!(
            error.message,
            "The App Store rejected the in-app purchase key (key_id, issuer_id or private_key is wrong)."
        );
    }

    #[test]
    fn a_client_error_keeps_apples_code_and_message() {
        let api = test_api(vec![json_response(
            400,
            r#"{"errorCode":4000210,"errorMessage":"This transaction is an Advanced Commerce transaction."}"#,
        )]);
        let error = block_on(api.send_consumption_information(
            AppleEnv::Production,
            "1",
            &ConsumptionRequestV2 {
                customer_consented: true,
                consumption_percentage: None,
                delivery_status: ConsumptionDeliveryStatus::Delivered,
                refund_preference: None,
                sample_content_provided: false,
            },
            now(),
        ))
        .expect_err("400");
        assert_eq!(error.kind, AppleErrorKind::Client);
        assert_eq!(error.status, 400);
        assert_eq!(error.error_code, Some(4_000_210));
        assert_eq!(
            error.message,
            "This transaction is an Advanced Commerce transaction."
        );
        assert!(!error.is_transient());

        let api = test_api(vec![json_response(400, "not json")]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("400");
        assert_eq!(error.message, "App Store Server API answered 400");
        assert_eq!(error.error_code, None);
    }

    #[test]
    fn an_empty_2xx_body_is_an_empty_object() {
        let api = test_api(vec![AppleResponse::empty(202)]);
        assert_eq!(
            block_on(api.get(AppleEnv::Production, "/x", now())),
            Ok(Some(json!({})))
        );
    }

    #[test]
    fn an_unreadable_2xx_body_is_a_retryable_store_problem() {
        let api = test_api(vec![json_response(200, "<html>")]);
        let error = block_on(api.get(AppleEnv::Production, "/x", now())).expect_err("unreadable");
        assert_eq!(
            error.message,
            "The App Store returned an unreadable response. Try again later."
        );
        assert!(error.is_transient());
    }

    #[test]
    fn retry_after_reads_unix_milliseconds_seconds_and_http_dates() {
        assert_eq!(
            retry_after_ms(Some(&(T0 + 2500).to_string()), T0),
            Some(2500)
        );
        assert_eq!(retry_after_ms(Some("3"), T0), Some(3000));
        let date = DateTime::<Utc>::from_timestamp_millis(T0 + 4000)
            .unwrap()
            .to_rfc2822();
        assert_eq!(retry_after_ms(Some(&date), T0), Some(4000));
        assert_eq!(retry_after_ms(Some(&(T0 - 10).to_string()), T0), Some(0));
        assert_eq!(retry_after_ms(None, T0), None);
        assert_eq!(retry_after_ms(Some("soon"), T0), None);
        assert_eq!(retry_after_ms(Some(""), T0), None);
        assert_eq!(retry_after_ms(Some("1."), T0), None);
    }

    #[test]
    fn urls_are_encoded_like_encode_uri_component() {
        assert_eq!(encode_uri_component("a b/c:d"), "a%20b%2Fc%3Ad");
        assert_eq!(
            transaction_url(AppleEnv::Production, "2000/1"),
            format!("{PRODUCTION_HOST}/inApps/v1/transactions/2000%2F1")
        );
        assert_eq!(
            lookup_order_url(AppleEnv::Production, "W1 2"),
            format!("{PRODUCTION_HOST}/inApps/v1/lookup/W1%202")
        );
        assert_eq!(
            history_url(AppleEnv::Sandbox, "1", Some("a+b")),
            format!("{SANDBOX_HOST}/inApps/v2/history/1?sort=ASCENDING&revision=a%2Bb")
        );
        assert_eq!(
            history_url(AppleEnv::Sandbox, "1", Some("")),
            format!("{SANDBOX_HOST}/inApps/v2/history/1?sort=ASCENDING")
        );
        assert_eq!(AppleEnv::Sandbox.other(), AppleEnv::Production);
        assert_eq!("Production".parse::<AppleEnv>(), Ok(AppleEnv::Production));
        assert_eq!("sandbox".parse::<AppleEnv>(), Ok(AppleEnv::Sandbox));
        assert!("?".parse::<AppleEnv>().is_err());
    }

    #[test]
    fn a_custom_signer_is_used_for_the_token() {
        struct Fixed;
        impl Es256Signer for Fixed {
            fn sign_es256(&self, _pem: &str, _message: &[u8]) -> Result<Vec<u8>, String> {
                Ok(vec![7; 64])
            }
        }
        let api = AppStoreServerApi::new(
            credentials(),
            FakeTransport::new(vec![json_response(200, "{}")]),
        )
        .with_signer(Fixed);
        let token = api.token(now()).unwrap();
        assert!(token.ends_with(&base64url(&[7; 64])));
        block_on(api.get(AppleEnv::Production, "/x", now())).unwrap();
    }
}
