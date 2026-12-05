//! Samsung Galaxy Store server APIs: receipts, the Developer API and subscription actions.
//!
//! Ported from `apps/server/src/stores/galaxy/api.ts`:
//!
//! - the receipt API (`https://iap.samsungapps.com/iap/v6/receipt?purchaseID=…`) needs no
//!   credentials and is the only source for an in-app item;
//! - the Developer API (`https://devapi.samsungapps.com`) takes an access token minted from the
//!   service account's RS256 JWT (`POST /auth/accessToken`, scopes `publishing` and `gss`) and the
//!   `service-account-id` header;
//! - subscriptions are read and acted on at
//!   `/iap/seller/v6/applications/{package}/purchases/subscriptions/{purchaseId}`; a `PATCH` with
//!   `{"action":"cancel"|"refund"|"revoke","caller":"admin"}` is the store action;
//! - `GET /iap/v6/applications/{package}/items` lists the app's in-app items (no subscriptions).
//!
//! Dates are Samsung's GMT text: `2019-11-29 01:32:41` (receipts) or
//! `2024-06-01 01:02:03 GMT` (subscriptions); compact `20240601010203` and ISO 8601 also parse.
//!
//! Every call is built here as a plain [`GalaxyRequest`] and handed to a [`GalaxyTransport`], so the
//! Worker and the self-host binary differ only in that adapter and tests use a fake. The service
//! account's private key never leaves this module: only the signed assertion does.

use std::future::Future;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;

/// The receipt API (no credentials).
pub const SAMSUNG_RECEIPT: &str = "https://iap.samsungapps.com/iap/v6/receipt";
/// The Developer API root.
pub const SAMSUNG_DEVAPI: &str = "https://devapi.samsungapps.com";
/// The lifetime of an access-token assertion, in seconds (`exp = iat + 1200`).
pub const ACCESS_TOKEN_LIFETIME_SECONDS: i64 = 1200;
/// How long a minted access token is reused (`GalaxyClient.tokens`: Samsung's tokens last until
/// revoked; the TypeScript renews them after 50 minutes).
pub const ACCESS_TOKEN_REUSE_SECONDS: i64 = 50 * 60;

/// Access tokens by service account, shared by every [`GalaxyApi`] a deployment builds so a token
/// outlives one request (`GalaxyClient.tokens`). The key is the TypeScript's: the service account
/// id, the key's length and its last 24 characters, so a rotated key mints a new token.
#[derive(Debug, Default)]
pub struct GalaxyTokenCache {
    tokens: std::sync::Mutex<std::collections::HashMap<String, (String, DateTime<Utc>)>>,
}

impl GalaxyTokenCache {
    fn key(credentials: &GalaxyCredentials) -> String {
        let pem = &credentials.private_key;
        let tail: String = {
            let chars: Vec<char> = pem.chars().collect();
            chars[chars.len().saturating_sub(24)..].iter().collect()
        };
        format!(
            "{}:{}:{tail}",
            credentials.service_account_id,
            pem.encode_utf16().count()
        )
    }

    fn get(&self, credentials: &GalaxyCredentials, now: DateTime<Utc>) -> Option<String> {
        let tokens = self.tokens.lock().ok()?;
        let (token, at) = tokens.get(&Self::key(credentials))?;
        ((now - *at).num_milliseconds() < ACCESS_TOKEN_REUSE_SECONDS * 1000).then(|| token.clone())
    }

    fn put(&self, credentials: &GalaxyCredentials, token: &str, now: DateTime<Utc>) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.insert(Self::key(credentials), (token.to_owned(), now));
        }
    }
}

/// A Samsung receipt. Only the fields the mapping reads; Samsung may add more.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxyReceipt {
    pub item_id: Option<String>,
    pub payment_id: Option<String>,
    pub order_id: Option<String>,
    pub package_name: Option<String>,
    pub item_name: Option<String>,
    pub item_desc: Option<String>,
    /// `Item` or `Subscription`.
    pub item_type: Option<String>,
    pub country_code: Option<String>,
    pub purchase_date: Option<String>,
    pub payment_amount: Option<String>,
    /// `success`, `fail` or `cancel`.
    pub status: Option<String>,
    pub payment_method: Option<String>,
    /// `TEST` or `PRODUCTION`.
    pub mode: Option<String>,
    pub consume_yn: Option<String>,
    pub acknowledge_yn: Option<String>,
    pub currency_code: Option<String>,
    pub currency_unit: Option<String>,
    pub cancel_date: Option<String>,
    pub obfuscated_account_id: Option<String>,
    pub obfuscated_profile_id: Option<String>,
    pub error_code: Option<f64>,
    pub error_message: Option<String>,
}

/// A subscription's state from the Developer API.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxySubscription {
    pub subscription_purchase_date: Option<String>,
    pub subscription_end_date: Option<String>,
    /// `ACTIVE` or `CANCEL`.
    pub subscription_status: Option<String>,
    #[serde(rename = "subscriptionFirstPurchaseID")]
    pub subscription_first_purchase_id: Option<String>,
    pub country_code: Option<String>,
    pub price: Option<GalaxyPrice>,
    #[serde(rename = "itemID")]
    pub item_id: Option<String>,
    pub item_title: Option<String>,
    /// `Y` free trial, `T` tiered (intro) price, `N` normal.
    pub free_trial: Option<String>,
    pub real_mode: Option<String>,
    pub latest_order_id: Option<String>,
    pub latest_renewal_date: Option<String>,
    pub total_number_of_tiered_payment: Option<Value>,
    /// `F`, `R` or `T`.
    pub current_payment_plan: Option<String>,
    pub total_number_of_renewal_payment: Option<Value>,
    pub cancel_subscription_date: Option<String>,
    pub cancel_subscription_reason: Option<String>,
    #[serde(rename = "gracePeriodYN")]
    pub grace_period_yn: Option<String>,
    pub grace_period_end_date: Option<String>,
    pub price_change: Option<GalaxyPriceChange>,
}

/// A subscription's price as Samsung reports it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxyPrice {
    pub local_currency_code: Option<String>,
    pub local_price: Option<Value>,
    pub supply_price: Option<Value>,
}

/// A pending price change (`agreeYN` is `Y` once the customer accepted).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxyPriceChange {
    #[serde(rename = "agreeYN")]
    pub agree_yn: Option<String>,
}

/// One in-app item from the publish API.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxyItem {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub r#type: Option<String>,
    pub status: Option<String>,
    pub usd_price: Option<Value>,
    pub prices: Option<Vec<GalaxyItemPrice>>,
}

/// One country's price of an item.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GalaxyItemPrice {
    pub country_id: Option<String>,
    pub currency: Option<String>,
    pub local_price: Option<Value>,
}

/// Why a Samsung call failed: the request is wrong (never retry as is), our credentials are wrong,
/// the purchase does not exist, or Samsung is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalaxyErrorKind {
    Invalid,
    Credentials,
    Transient,
    NotFound,
}

/// A Samsung failure with the HTTP status (`0` when nothing answered) and Samsung's own code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GalaxyApiError {
    pub kind: GalaxyErrorKind,
    pub message: String,
    pub status: u16,
    pub code: Option<String>,
}

impl GalaxyApiError {
    pub fn new(
        kind: GalaxyErrorKind,
        message: impl Into<String>,
        status: u16,
        code: Option<String>,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            status,
            code,
        }
    }

    fn transient(message: impl Into<String>, status: u16) -> Self {
        Self::new(GalaxyErrorKind::Transient, message, status, None)
    }

    fn credentials(message: impl Into<String>, status: u16) -> Self {
        Self::new(GalaxyErrorKind::Credentials, message, status, None)
    }
}

/// The service-account fields and package name one Developer API call needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalaxyCredentials {
    pub service_account_id: String,
    pub private_key: String,
    pub package_name: String,
}

/// `serviceAccountIdOf` / `serviceKeyOf` / the app's bundle id, or why they are missing.
pub fn credentials_of(
    credentials: &Value,
    bundle_id: Option<&str>,
) -> Result<GalaxyCredentials, GalaxyApiError> {
    let text = |key: &str| {
        credentials
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let service_account_id = text("galaxy_service_account_id").ok_or_else(|| {
        GalaxyApiError::credentials(
            "This Galaxy app has no service account yet. Add its id and private key in the app's settings (Seller Portal → Assistance → API Service).",
            0,
        )
    })?;
    let private_key = text("galaxy_service_account_private_key").ok_or_else(|| {
        GalaxyApiError::credentials(
            "This Galaxy app has no service account yet. Add its id and private key in the app's settings (Seller Portal → Assistance → API Service).",
            0,
        )
    })?;
    Ok(GalaxyCredentials {
        service_account_id: service_account_id.to_owned(),
        private_key: private_key.to_owned(),
        package_name: bundle_id.unwrap_or_default().to_owned(),
    })
}

/// `hasServiceAccount`: both the id and the key are present.
pub fn has_service_account(credentials: &Value) -> bool {
    [
        "galaxy_service_account_id",
        "galaxy_service_account_private_key",
    ]
    .iter()
    .all(|key| {
        credentials
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    })
}

/// `samsungDate`: `2024-06-01 01:02:03`, `2024-06-01 01:02:03 GMT`, `20240601010203` or ISO 8601,
/// all UTC.
pub fn samsung_date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    let text = text
        .strip_suffix("GMT")
        .or_else(|| text.strip_suffix("UTC"))
        .unwrap_or(text)
        .trim_end();
    let compact = text.len() == 14 && text.bytes().all(|byte| byte.is_ascii_digit());
    let iso = if compact {
        format!(
            "{}-{}-{}T{}:{}:{}Z",
            &text[0..4],
            &text[4..6],
            &text[6..8],
            &text[8..10],
            &text[10..12],
            &text[12..14]
        )
    } else if is_space_date(text) {
        format!("{}Z", text.replacen(' ', "T", 1))
    } else {
        text.to_owned()
    };
    DateTime::parse_from_rfc3339(&iso)
        .ok()
        .map(|date| date.with_timezone(&Utc))
}

/// `^\d{4}-\d{2}-\d{2} \d{2}:\d{2}(:\d{2})?$`
fn is_space_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits =
        |range: std::ops::Range<usize>| range.into_iter().all(|i| bytes[i].is_ascii_digit());
    bytes.len() >= 16
        && bytes.len() <= 19
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b' '
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && (bytes.len() == 16 || (bytes[16] == b':' && digits(17..19)))
}

/// One Developer API or receipt call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalaxyRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Samsung's answer, body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalaxyResponse {
    pub status: u16,
    pub body: String,
}

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub trait GalaxyTransport {
    fn send(
        &self,
        request: GalaxyRequest,
    ) -> impl Future<Output = Result<GalaxyResponse, String>> + Send;
}

/// What a subscription action asks Samsung to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalaxyAction {
    Cancel,
    Refund,
    Revoke,
}

impl GalaxyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Refund => "refund",
            Self::Revoke => "revoke",
        }
    }
}

/// The Galaxy Store client over an injected transport.
#[derive(Debug, Clone)]
pub struct GalaxyApi<T> {
    transport: T,
    tokens: Option<std::sync::Arc<GalaxyTokenCache>>,
}

impl<T> GalaxyApi<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            tokens: None,
        }
    }

    /// Reuse access tokens from `cache` (50 minutes, renewed after a 401). Without one every
    /// Developer API action mints a token.
    pub fn with_token_cache(mut self, cache: std::sync::Arc<GalaxyTokenCache>) -> Self {
        self.tokens = Some(cache);
        self
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The receipt URL of one purchase.
    pub fn receipt_url(purchase_id: &str) -> String {
        format!(
            "{SAMSUNG_RECEIPT}?purchaseID={}",
            encode_uri_component(purchase_id)
        )
    }

    /// The subscription URL of one purchase.
    pub fn subscription_url(package: &str, purchase_id: &str) -> String {
        format!(
            "{SAMSUNG_DEVAPI}/iap/seller/v6/applications/{}/purchases/subscriptions/{}",
            encode_uri_component(package),
            encode_uri_component(purchase_id)
        )
    }

    /// The items URL of one page.
    pub fn items_url(package: &str, page: usize, size: usize) -> String {
        format!(
            "{SAMSUNG_DEVAPI}/iap/v6/applications/{}/items?page={page}&size={size}",
            encode_uri_component(package)
        )
    }
}

impl<T: GalaxyTransport> GalaxyApi<T> {
    /// The receipt of one purchase (no credentials needed).
    pub async fn receipt(&self, purchase_id: &str) -> Result<GalaxyReceipt, GalaxyApiError> {
        let response = self
            .send(GalaxyRequest {
                method: "GET",
                url: Self::receipt_url(purchase_id),
                headers: vec![("accept".to_owned(), "application/json".to_owned())],
                body: None,
            })
            .await?;
        if response.status == 429 || response.status >= 500 {
            return Err(GalaxyApiError::transient(
                format!("Samsung's receipt API answered {}", response.status),
                response.status,
            ));
        }
        let body: Option<Value> = serde_json::from_str(&response.body).ok();
        let Some(body) = body.filter(Value::is_object) else {
            return Err(GalaxyApiError::new(
                if response.status == 200 {
                    GalaxyErrorKind::Transient
                } else {
                    GalaxyErrorKind::Invalid
                },
                format!(
                    "Samsung's receipt API answered {} without JSON",
                    response.status
                ),
                response.status,
                None,
            ));
        };
        let failed = body.get("status").and_then(Value::as_str) == Some("fail");
        if failed || response.status >= 400 {
            let code = body.get("errorCode").and_then(js_number);
            let message = body
                .get("errorMessage")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{code:?}"));
            let code_text = code.map(|code| format!("{}", code as i64));
            // 9135 "not exist order", 9153 invalid purchaseID, 1000/1 general failures.
            if matches!(code.map(|code| code as i64), Some(9135 | 9153))
                || response.status == 400
                || response.status == 404
            {
                return Err(GalaxyApiError::new(
                    GalaxyErrorKind::Invalid,
                    format!("Samsung does not know this purchase ({message})."),
                    response.status,
                    code_text,
                ));
            }
            return Err(GalaxyApiError::new(
                GalaxyErrorKind::Transient,
                format!("Samsung's receipt API failed: {message}"),
                response.status,
                code_text,
            ));
        }
        let receipt: GalaxyReceipt = serde_json::from_value(body).map_err(|_| {
            GalaxyApiError::transient(
                "Samsung's receipt API answered without an item",
                response.status,
            )
        })?;
        if receipt.item_id.is_none() {
            return Err(GalaxyApiError::transient(
                "Samsung's receipt API answered without an item",
                response.status,
            ));
        }
        Ok(receipt)
    }

    /// `accessToken`: the RS256 assertion exchanged at `POST /auth/accessToken`, or the cached token
    /// when it is younger than 50 minutes.
    pub async fn access_token(
        &self,
        credentials: &GalaxyCredentials,
        now: DateTime<Utc>,
    ) -> Result<String, GalaxyApiError> {
        self.token(credentials, now, false).await
    }

    /// `accessToken(app, true)`: a new token, never the cached one (the credentials check).
    pub async fn fresh_access_token(
        &self,
        credentials: &GalaxyCredentials,
        now: DateTime<Utc>,
    ) -> Result<String, GalaxyApiError> {
        self.token(credentials, now, true).await
    }

    /// `accessToken(app, refresh)`: `refresh` skips the cache (after Samsung refused a token).
    async fn token(
        &self,
        credentials: &GalaxyCredentials,
        now: DateTime<Utc>,
        refresh: bool,
    ) -> Result<String, GalaxyApiError> {
        if !refresh
            && let Some(token) = self
                .tokens
                .as_ref()
                .and_then(|cache| cache.get(credentials, now))
        {
            return Ok(token);
        }
        let assertion = access_token_assertion(
            &credentials.service_account_id,
            &credentials.private_key,
            now,
        )?;
        let response = self
            .send(GalaxyRequest {
                method: "POST",
                url: format!("{SAMSUNG_DEVAPI}/auth/accessToken"),
                headers: vec![
                    ("authorization".to_owned(), format!("Bearer {assertion}")),
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("accept".to_owned(), "application/json".to_owned()),
                ],
                body: None,
            })
            .await?;
        let body: Option<Value> = serde_json::from_str(&response.body).ok();
        let token = body
            .as_ref()
            .and_then(|body| body.get("createdItem"))
            .and_then(|item| item.get("accessToken"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let ok = body
            .as_ref()
            .and_then(|body| body.get("ok"))
            .and_then(Value::as_bool)
            != Some(false);
        if response.status == 200 && ok && token.as_deref().is_some_and(|token| !token.is_empty()) {
            let token = token.unwrap_or_default();
            if let Some(cache) = &self.tokens {
                cache.put(credentials, &token, now);
            }
            return Ok(token);
        }
        let code = body
            .as_ref()
            .and_then(|body| body.get("code"))
            .map(|code| match code {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| response.status.to_string());
        let message = body
            .as_ref()
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("no access token");
        if matches!(response.status, 400 | 401 | 403) {
            return Err(GalaxyApiError::new(
                GalaxyErrorKind::Credentials,
                format!(
                    "Samsung refused the service account ({code}: {message}). Check the service account id and its private key."
                ),
                response.status,
                Some(code),
            ));
        }
        Err(GalaxyApiError::transient(
            format!("Samsung's access token API answered {}", response.status),
            response.status,
        ))
    }

    /// A Developer API call with the app's access token; a 401 renews the token once.
    async fn devapi(
        &self,
        credentials: &GalaxyCredentials,
        method: &'static str,
        path: &str,
        json_body: Option<Value>,
        now: DateTime<Utc>,
    ) -> Result<Value, GalaxyApiError> {
        let mut last: Option<GalaxyApiError> = None;
        for attempt in 0..2 {
            let token = self.token(credentials, now, attempt > 0).await?;
            let response = self
                .send(GalaxyRequest {
                    method,
                    url: format!("{SAMSUNG_DEVAPI}{path}"),
                    headers: vec![
                        ("authorization".to_owned(), format!("Bearer {token}")),
                        (
                            "service-account-id".to_owned(),
                            credentials.service_account_id.clone(),
                        ),
                        ("content-type".to_owned(), "application/json".to_owned()),
                        ("accept".to_owned(), "application/json".to_owned()),
                    ],
                    body: json_body
                        .as_ref()
                        .map(|body| serde_json::to_string(body).unwrap_or_default()),
                })
                .await?;
            if response.status == 401 && attempt == 0 {
                last = Some(GalaxyApiError::credentials(
                    "Samsung refused the access token",
                    401,
                ));
                continue;
            }
            let body: Option<Value> = serde_json::from_str(&response.body).ok();
            let body = body.filter(|body| !body.is_null());
            if (200..300).contains(&response.status)
                && let Some(body) = body
            {
                return Ok(body);
            }
            let code = body
                .as_ref()
                .and_then(|body| {
                    body.get("code")
                        .filter(|code| code.is_string())
                        .or_else(|| body.get("errorCode").filter(|code| code.is_string()))
                })
                .and_then(Value::as_str)
                .map(str::to_owned);
            let message = body
                .as_ref()
                .and_then(|body| {
                    body.get("message")
                        .or_else(|| body.get("errorMessage"))
                        .filter(|message| message.is_string())
                })
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Samsung answered {}", response.status));
            let error = match response.status {
                401 | 403 => GalaxyApiError::new(
                    GalaxyErrorKind::Credentials,
                    format!(
                        "{}: {message}",
                        code.clone().unwrap_or_else(|| response.status.to_string())
                    ),
                    response.status,
                    code,
                ),
                404 => {
                    GalaxyApiError::new(GalaxyErrorKind::NotFound, message, response.status, code)
                }
                400 | 422 | 409 => GalaxyApiError::new(
                    GalaxyErrorKind::Invalid,
                    match &code {
                        Some(code) => format!("{code}: {message}"),
                        None => message,
                    },
                    response.status,
                    code,
                ),
                _ => {
                    GalaxyApiError::new(GalaxyErrorKind::Transient, message, response.status, code)
                }
            };
            last = Some(error);
        }
        Err(last.unwrap_or_else(|| {
            GalaxyApiError::credentials("Samsung refused the access token twice.", 401)
        }))
    }

    /// The subscription state of one purchase.
    pub async fn subscription(
        &self,
        credentials: &GalaxyCredentials,
        purchase_id: &str,
        now: DateTime<Utc>,
    ) -> Result<GalaxySubscription, GalaxyApiError> {
        let path = format!(
            "/iap/seller/v6/applications/{}/purchases/subscriptions/{}",
            encode_uri_component(&credentials.package_name),
            encode_uri_component(purchase_id)
        );
        let body = self.devapi(credentials, "GET", &path, None, now).await?;
        Ok(serde_json::from_value(body).unwrap_or_default())
    }

    /// `subscriptionAction`: cancel, refund or revoke a subscription as the seller.
    pub async fn subscription_action(
        &self,
        credentials: &GalaxyCredentials,
        purchase_id: &str,
        action: GalaxyAction,
        now: DateTime<Utc>,
    ) -> Result<Value, GalaxyApiError> {
        let path = format!(
            "/iap/seller/v6/applications/{}/purchases/subscriptions/{}",
            encode_uri_component(&credentials.package_name),
            encode_uri_component(purchase_id)
        );
        self.devapi(
            credentials,
            "PATCH",
            &path,
            Some(json!({ "action": action.as_str(), "caller": "admin" })),
            now,
        )
        .await
    }

    /// Every in-app item of the app, page by page.
    pub async fn items(
        &self,
        credentials: &GalaxyCredentials,
        max_pages: usize,
        now: DateTime<Utc>,
    ) -> Result<(Vec<GalaxyItem>, bool), GalaxyApiError> {
        let mut out = Vec::new();
        for page in 1..=max_pages {
            let body = self
                .devapi(
                    credentials,
                    "GET",
                    &format!(
                        "/iap/v6/applications/{}/items?page={page}&size=100",
                        encode_uri_component(&credentials.package_name)
                    ),
                    None,
                    now,
                )
                .await?;
            let list: Vec<GalaxyItem> = body
                .get("itemList")
                .and_then(|list| serde_json::from_value(list.clone()).ok())
                .unwrap_or_default();
            out.extend(list.iter().cloned());
            let total = body
                .get("totalCount")
                .and_then(js_number)
                .unwrap_or(out.len() as f64);
            if list.is_empty() || out.len() as f64 >= total {
                return Ok((out, false));
            }
        }
        Ok((out, true))
    }

    async fn send(&self, request: GalaxyRequest) -> Result<GalaxyResponse, GalaxyApiError> {
        self.transport
            .send(request)
            .await
            .map_err(|_| GalaxyApiError::transient("Samsung could not be reached", 0))
    }
}

/// `Number(value)` with JavaScript's coercion: a number, or a trimmed numeric string.
fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if !text.trim().is_empty() => text.trim().parse().ok(),
        _ => None,
    }
}

/// The Developer API's access-token assertion: an RS256 JWT issued by the service account id.
pub fn access_token_assertion(
    service_account_id: &str,
    private_key: &str,
    now: DateTime<Utc>,
) -> Result<String, GalaxyApiError> {
    let issued_at = now.timestamp();
    let header =
        serde_json::to_vec(&json!({"alg": "RS256", "typ": "JWT"})).map_err(|_| unreadable_key())?;
    let claims = serde_json::to_vec(&json!({
        "scopes": ["publishing", "gss"],
        "iss": service_account_id,
        "iat": issued_at,
        "exp": issued_at + ACCESS_TOKEN_LIFETIME_SECONDS,
    }))
    .map_err(|_| unreadable_key())?;
    let signing_input = format!("{}.{}", base64url(&header), base64url(&claims));
    let signature = sign_rs256(private_key, signing_input.as_bytes())?;
    Ok(format!("{signing_input}.{}", base64url(&signature)))
}

fn unreadable_key() -> GalaxyApiError {
    GalaxyApiError::credentials(
        "The service account private key is not an RSA private key. Paste the key file Seller Portal gave you, unchanged.",
        0,
    )
}

/// The service account's private key, whichever way Seller Portal's download is pasted: PKCS#8 PEM,
/// PKCS#1 PEM, or bare base64 of a PKCS#8 key.
fn sign_rs256(private_key: &str, message: &[u8]) -> Result<Vec<u8>, GalaxyApiError> {
    let text = private_key.trim().replace("\\n", "\n");
    let key = if text.contains("BEGIN PRIVATE KEY") {
        rsa::RsaPrivateKey::from_pkcs8_pem(&text).map_err(|_| ())
    } else if text.contains("BEGIN RSA PRIVATE KEY") {
        rsa::RsaPrivateKey::from_pkcs1_pem(&text).map_err(|_| ())
    } else {
        let bare: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        let wrapped = format!("-----BEGIN PRIVATE KEY-----\n{bare}\n-----END PRIVATE KEY-----");
        rsa::RsaPrivateKey::from_pkcs8_pem(&wrapped).map_err(|_| ())
    }
    .map_err(|_| unreadable_key())?;
    let signing = SigningKey::<Sha256>::new(key);
    Ok(signing.sign(message).to_bytes().to_vec())
}

fn base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// `encodeURIComponent`: everything but `A-Za-z0-9-_.!~*'()` percent-encoded, uppercase hex.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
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
            | b')' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samsung_dates_parse_the_three_forms() {
        let expected = DateTime::parse_from_rfc3339("2024-06-01T01:02:03Z")
            .unwrap()
            .with_timezone(&Utc);
        for text in [
            "2024-06-01 01:02:03",
            "2024-06-01 01:02:03 GMT",
            "20240601010203",
            "2024-06-01T01:02:03Z",
        ] {
            assert_eq!(samsung_date(Some(text)), Some(expected), "{text}");
        }
        assert_eq!(samsung_date(Some("not a date")), None);
        assert_eq!(samsung_date(None), None);
    }

    #[test]
    fn the_urls_carry_the_package_and_purchase_id() {
        assert_eq!(
            GalaxyApi::<()>::receipt_url("p-1/2"),
            "https://iap.samsungapps.com/iap/v6/receipt?purchaseID=p-1%2F2"
        );
        assert_eq!(
            GalaxyApi::<()>::subscription_url("com.example.app", "p 1"),
            "https://devapi.samsungapps.com/iap/seller/v6/applications/com.example.app/purchases/subscriptions/p%201"
        );
    }

    #[test]
    fn the_access_token_assertion_is_an_rs256_jwt() {
        let mut rng = rand::thread_rng();
        let key = rsa::RsaPrivateKey::new(&mut rng, 2048).unwrap();
        use rsa::pkcs8::EncodePrivateKey;
        let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        let token = access_token_assertion("sa-1", pem.as_str(), now).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(parts[0])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(header["alg"], "RS256");
        let claims: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(parts[1])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(claims["iss"], "sa-1");
        assert_eq!(claims["exp"], 1_700_001_200i64);
        assert_eq!(claims["scopes"], json!(["publishing", "gss"]));
    }

    #[test]
    fn a_key_that_is_not_rsa_is_a_credentials_problem() {
        let now = Utc::now();
        let error = access_token_assertion("sa-1", "not a key", now).unwrap_err();
        assert_eq!(error.kind, GalaxyErrorKind::Credentials);
    }

    /// A transport that mints `token-1`, `token-2`, … and answers the Developer API with the
    /// queued statuses (then 200 `{}`), recording every URL.
    struct TokenFake {
        minted: std::sync::Mutex<u32>,
        devapi: std::sync::Mutex<Vec<u16>>,
        urls: std::sync::Mutex<Vec<(String, Option<String>)>>,
    }

    impl GalaxyTransport for TokenFake {
        async fn send(&self, request: GalaxyRequest) -> Result<GalaxyResponse, String> {
            let auth = request
                .headers
                .iter()
                .find(|(name, _)| name == "authorization")
                .map(|(_, value)| value.clone());
            self.urls.lock().unwrap().push((request.url.clone(), auth));
            if request.url.ends_with("/auth/accessToken") {
                let mut minted = self.minted.lock().unwrap();
                *minted += 1;
                let body =
                    json!({"ok": true, "createdItem": {"accessToken": format!("token-{minted}")}});
                return Ok(GalaxyResponse {
                    status: 200,
                    body: body.to_string(),
                });
            }
            let mut queued = self.devapi.lock().unwrap();
            let status = if queued.is_empty() {
                200
            } else {
                queued.remove(0)
            };
            Ok(GalaxyResponse {
                status,
                body: "{}".to_owned(),
            })
        }
    }

    fn token_fake(devapi: &[u16]) -> TokenFake {
        TokenFake {
            minted: std::sync::Mutex::new(0),
            devapi: std::sync::Mutex::new(devapi.to_vec()),
            urls: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn service_account() -> GalaxyCredentials {
        use rsa::pkcs8::EncodePrivateKey;
        let key = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        GalaxyCredentials {
            service_account_id: "sa-1".to_owned(),
            private_key: key
                .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
                .unwrap()
                .to_string(),
            package_name: "com.example.app".to_owned(),
        }
    }

    #[tokio::test]
    async fn a_cached_access_token_is_reused_for_fifty_minutes() {
        let credentials = service_account();
        let cache = std::sync::Arc::new(GalaxyTokenCache::default());
        let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();

        let api = GalaxyApi::new(token_fake(&[])).with_token_cache(cache.clone());
        assert_eq!(
            api.access_token(&credentials, now).await.unwrap(),
            "token-1"
        );
        let later = now + chrono::Duration::minutes(49);
        assert_eq!(
            api.access_token(&credentials, later).await.unwrap(),
            "token-1"
        );
        // A second client of the same deployment shares the cache.
        let other = GalaxyApi::new(token_fake(&[])).with_token_cache(cache.clone());
        assert_eq!(
            other.access_token(&credentials, later).await.unwrap(),
            "token-1"
        );
        assert!(other.transport().urls.lock().unwrap().is_empty());
        // After 50 minutes a new token is minted.
        let expired = now + chrono::Duration::minutes(50);
        assert_eq!(
            api.access_token(&credentials, expired).await.unwrap(),
            "token-2"
        );

        // Without a cache every call mints.
        let uncached = GalaxyApi::new(token_fake(&[]));
        uncached.access_token(&credentials, now).await.unwrap();
        uncached.access_token(&credentials, now).await.unwrap();
        assert_eq!(*uncached.transport().minted.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn a_refused_token_is_renewed_once_past_the_cache() {
        let credentials = service_account();
        let cache = std::sync::Arc::new(GalaxyTokenCache::default());
        let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        let api = GalaxyApi::new(token_fake(&[401])).with_token_cache(cache.clone());
        api.access_token(&credentials, now).await.unwrap();

        let _ = api.subscription(&credentials, "p-1", now).await;
        let urls = api.transport().urls.lock().unwrap().clone();
        let devapi: Vec<Option<String>> = urls
            .iter()
            .filter(|(url, _)| url.contains("/purchases/subscriptions/"))
            .map(|(_, auth)| auth.clone())
            .collect();
        // The cached token was refused, the retry used a freshly minted one, which is now cached.
        assert_eq!(
            devapi,
            vec![
                Some("Bearer token-1".to_owned()),
                Some("Bearer token-2".to_owned())
            ]
        );
        assert_eq!(
            api.access_token(&credentials, now).await.unwrap(),
            "token-2"
        );
    }
}
