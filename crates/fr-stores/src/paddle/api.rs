//! The Paddle Billing API: object shapes, request builders, paging and error classification.
//!
//! Ported from `apps/server/src/stores/paddle/api.ts` and the calls the dashboard makes
//! (`apps/server/src/services/credential-health.ts` `checkPaddle`,
//! `apps/server/src/routes/v2/setup.ts` `applyNotificationSettings`,
//! `apps/server/src/services/store-import.ts` `listPaddle`). Every call is built here as a plain
//! [`PaddleRequest`] and handed to a [`PaddleTransport`], so the Worker (`worker::Fetch`), the
//! self-host binary (`reqwest`) and tests (a fake) differ only in that adapter.
//!
//! The key decides the environment (`pdl_live_…` / `pdl_sdbx_…`), else the app's
//! `paddle_is_sandbox` flag. Answers are `{ data, meta }`; errors
//! `{ error: { type, code, detail }, meta }`. Amounts are strings in the currency's lowest
//! denomination. Requests carry `Authorization: Bearer <key>` and `Paddle-Version: 1`, never
//! follow a redirect, and an error never quotes the key.
//!
//! Timeouts belong to the adapter, like `guardedFetch` in the TypeScript: a transport error is
//! classified transient.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::stripe::api::encode_uri_component;

/// The live Paddle Billing API root.
pub const PADDLE_LIVE: &str = "https://api.paddle.com";
/// The sandbox Paddle Billing API root.
pub const PADDLE_SANDBOX: &str = "https://sandbox-api.paddle.com";
/// The `Paddle-Version` every request sends (`paddle-version: 1`).
pub const PADDLE_VERSION: &str = "1";
/// The page size `listAll` asks for (`per_page=200`).
pub const PADDLE_PER_PAGE: &str = "200";
/// `listAll`'s default page cap (`maxPages = 25`): 5,000 products or prices.
pub const DEFAULT_MAX_PAGES: usize = 25;
/// `Codes.STORE_PROBLEM`: Paddle, or our credentials, failed in a way the SDK should retry.
pub const RC_STORE_PROBLEM: u16 = 7101;

/// Which Paddle environment an app's key belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaddleEnv {
    Sandbox,
    Live,
}

impl PaddleEnv {
    /// `client.origin(app)`: `sandbox-api.paddle.com` or `api.paddle.com`.
    pub fn origin(self) -> &'static str {
        match self {
            Self::Sandbox => PADDLE_SANDBOX,
            Self::Live => PADDLE_LIVE,
        }
    }

    /// The dashboard's word for it (`paddleIsSandbox` → `"sandbox"` / `"live"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Live => "live",
        }
    }
}

/// An amount in the currency's lowest denomination (`{ amount: "999", currency_code: "USD" }`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleMoney {
    pub amount: String,
    pub currency_code: String,
}

/// A billing cycle (`{ interval: "month", frequency: 1 }`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleBillingCycle {
    pub interval: String,
    pub frequency: i64,
}

/// A Paddle price (`https://developer.paddle.com/api-reference/prices/overview`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddlePrice {
    pub id: String,
    pub product_id: String,
    pub description: Option<String>,
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub price_type: Option<String>,
    pub status: Option<String>,
    pub billing_cycle: Option<PaddleBillingCycle>,
    pub trial_period: Option<PaddleBillingCycle>,
    pub unit_price: PaddleMoney,
    pub unit_price_overrides: Vec<Value>,
    pub custom_data: Option<Value>,
}

/// A Paddle product, with its prices when `include=prices` was asked for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleProduct {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub product_type: Option<String>,
    pub tax_category: Option<String>,
    pub status: String,
    pub custom_data: Option<Value>,
    pub prices: Option<Vec<PaddlePrice>>,
}

/// A notification destination, as Paddle answers it (`endpoint_secret_key` only on the write).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleNotificationSetting {
    pub id: String,
    pub endpoint_secret_key: Option<String>,
    pub destination: String,
    pub active: bool,
}

impl PaddleNotificationSetting {
    /// The `pdl_ntfset_…` secret the destination signs with, when Paddle returned one.
    pub fn secret(&self) -> Option<&str> {
        self.endpoint_secret_key
            .as_deref()
            .map(str::trim)
            .filter(|secret| !secret.is_empty())
    }
}

/// A billing period (`current_billing_period`, `billing_period`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddlePeriod {
    pub starts_at: String,
    pub ends_at: String,
}

/// A subscription's trial dates (`item.trial_dates`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleTrialDates {
    pub starts_at: String,
    pub ends_at: String,
}

/// A scheduled cancel, pause or resume.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleScheduledChange {
    pub action: String,
    pub effective_at: String,
    pub resume_at: Option<String>,
}

/// One item of a subscription (`items[]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleSubscriptionItem {
    pub id: Option<String>,
    pub status: String,
    pub quantity: Option<i64>,
    pub recurring: Option<bool>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub previously_billed_at: Option<String>,
    pub next_billed_at: Option<String>,
    pub trial_dates: Option<PaddleTrialDates>,
    pub price: PaddlePrice,
    pub product: Option<PaddleProduct>,
}

/// A Paddle subscription (`GET /subscriptions/{id}`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleSubscription {
    pub id: String,
    pub status: String,
    pub customer_id: String,
    pub address_id: Option<String>,
    pub currency_code: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub started_at: Option<String>,
    pub first_billed_at: Option<String>,
    pub next_billed_at: Option<String>,
    pub paused_at: Option<String>,
    pub canceled_at: Option<String>,
    pub collection_mode: Option<String>,
    pub current_billing_period: Option<PaddlePeriod>,
    pub billing_cycle: Option<PaddleBillingCycle>,
    pub scheduled_change: Option<PaddleScheduledChange>,
    pub items: Vec<PaddleSubscriptionItem>,
    pub custom_data: Option<Value>,
    pub management_urls: Option<Value>,
}

/// One item of a transaction (`items[]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleTransactionItem {
    pub price: PaddlePrice,
    pub quantity: Option<i64>,
}

/// A line of `details.line_items`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleLineTotals {
    pub total: String,
    pub tax: Option<String>,
}

/// One line of `details.line_items`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleLineItem {
    pub price_id: Option<String>,
    pub quantity: Option<i64>,
    pub totals: Option<PaddleLineTotals>,
}

/// `details.totals`: the amount the customer paid, tax included.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleTransactionTotals {
    pub subtotal: Option<String>,
    pub tax: Option<String>,
    pub total: Option<String>,
    pub currency_code: Option<String>,
}

/// `details`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleTransactionDetails {
    pub totals: Option<PaddleTransactionTotals>,
    pub line_items: Option<Vec<PaddleLineItem>>,
}

/// One payment attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddlePayment {
    pub amount: Option<String>,
    pub status: Option<String>,
    pub created_at: Option<String>,
    pub captured_at: Option<String>,
    pub error_code: Option<String>,
}

/// The address a purchase was billed to (`include=address`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleAddress {
    pub country_code: Option<String>,
}

/// A Paddle transaction (`GET /transactions/{id}`, `GET /transactions?subscription_id=…`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleTransaction {
    pub id: String,
    pub status: String,
    pub customer_id: Option<String>,
    pub address_id: Option<String>,
    pub custom_data: Option<Value>,
    pub currency_code: Option<String>,
    pub origin: Option<String>,
    pub subscription_id: Option<String>,
    pub invoice_id: Option<String>,
    pub billing_period: Option<PaddlePeriod>,
    pub items: Vec<PaddleTransactionItem>,
    pub details: Option<PaddleTransactionDetails>,
    pub payments: Option<Vec<PaddlePayment>>,
    pub address: Option<PaddleAddress>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub billed_at: Option<String>,
}

/// One adjustment (`adjustment.created` / `adjustment.updated`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleAdjustment {
    pub id: String,
    pub action: String,
    /// `"full"` or `"partial"`.
    #[serde(rename = "type")]
    pub adjustment_type: Option<String>,
    pub transaction_id: String,
    pub subscription_id: Option<String>,
    pub customer_id: Option<String>,
    pub currency_code: Option<String>,
    pub status: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `meta.pagination` of a list answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddlePagination {
    pub has_more: bool,
    pub next: Option<String>,
}

/// `meta` of a list answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleMeta {
    pub pagination: Option<PaddlePagination>,
}

/// A list answer: `{ data, meta }`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaddleList<T> {
    pub data: Vec<T>,
    pub meta: PaddleMeta,
}

/// What `listAll` returns: every page, and whether the page cap was hit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaddleListed<T> {
    pub data: Vec<T>,
    pub truncated: bool,
}

/// One page-through answer, undecoded (`{ data, meta }`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaddleAnswer {
    pub data: Value,
    pub meta: PaddleMeta,
}

// ---- Requests ----------------------------------------------------------------------------------

/// The verbs Paddle's API accepts for the calls this server makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaddleMethod {
    Get,
    Post,
    Patch,
}

impl PaddleMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
        }
    }
}

/// The environment and key one call is scoped to.
#[derive(Debug, Clone, Copy)]
pub struct PaddleScope<'a> {
    pub env: PaddleEnv,
    pub api_key: &'a str,
}

impl<'a> PaddleScope<'a> {
    pub fn new(env: PaddleEnv, api_key: &'a str) -> Self {
        Self { env, api_key }
    }
}

/// One fully shaped Paddle call.
#[derive(Clone, PartialEq, Eq)]
pub struct PaddleRequest {
    pub method: PaddleMethod,
    /// The full URL: the environment's origin, the path and the encoded query.
    pub url: String,
    /// The server-side API key: the `Authorization: Bearer` value.
    pub api_key: String,
    /// The JSON body. `None` sends no body (GET).
    pub body: Option<String>,
}

impl fmt::Debug for PaddleRequest {
    /// Never prints the key: it is a bearer token.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PaddleRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("api_key", &"<redacted>")
            .field("body", &self.body)
            .finish()
    }
}

impl PaddleRequest {
    /// The headers a transport must send: Paddle's bearer key, JSON, and version 1.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            (
                "authorization".to_owned(),
                format!("Bearer {}", self.api_key),
            ),
            ("accept".to_owned(), "application/json".to_owned()),
            ("paddle-version".to_owned(), PADDLE_VERSION.to_owned()),
        ];
        if self.body.is_some() {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
        }
        headers
    }

    /// The path and query of the URL (`/products?status=active`), without the origin or the key.
    pub fn path(&self) -> &str {
        let start = self
            .url
            .find("://")
            .and_then(|scheme| self.url[scheme + 3..].find('/').map(|at| scheme + 3 + at))
            .unwrap_or(0);
        &self.url[start..]
    }
}

/// The HTTP answer: the status and the whole body as text (Paddle answers JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaddleResponse {
    pub status: u16,
    pub body: String,
}

impl PaddleResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            body: String::new(),
        }
    }

    /// The body as JSON, `None` when it is empty or not JSON.
    pub fn json_value(&self) -> Option<Value> {
        if self.body.trim().is_empty() {
            return None;
        }
        serde_json::from_str(&self.body).ok()
    }

    /// The body decoded as `T`; `None` when it does not parse.
    pub fn parse<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_str(&self.body).ok()
    }
}

/// The network seam: the Worker adapts `worker::Fetch`, the self-host binary `reqwest`, and tests a
/// fake. A transport error is a message; it is classified transient, like a network failure or a
/// timeout in the TypeScript client.
pub trait PaddleTransport {
    fn send(
        &self,
        request: PaddleRequest,
    ) -> impl std::future::Future<Output = Result<PaddleResponse, String>>;
}

// ---- Errors ------------------------------------------------------------------------------------

/// What went wrong, in the vocabulary the setup and import paths need (`PaddleApiError.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaddleErrorKind {
    /// Paddle does not know the object (deleted, or the other environment).
    NotFound,
    /// The request can never succeed as sent (bad id, invalid parameter).
    Invalid,
    /// The API key is wrong, or lacks the access the call needs: the developer must fix it.
    Credentials,
    /// Paddle is down, slow or rate-limited: retrying can succeed.
    Transient,
}

/// A failed Paddle call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct PaddleApiError {
    pub kind: PaddleErrorKind,
    pub message: String,
    /// The HTTP status, 0 when the request never got an answer.
    pub status: u16,
    /// Paddle's `error.code`, when it sent one.
    pub code: Option<String>,
}

impl PaddleApiError {
    pub fn new(kind: PaddleErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: 0,
            code: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_code(mut self, code: Option<String>) -> Self {
        self.code = code;
        self
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(PaddleErrorKind::NotFound, message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(PaddleErrorKind::Invalid, message)
    }

    pub fn credentials(message: impl Into<String>) -> Self {
        Self::new(PaddleErrorKind::Credentials, message)
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(PaddleErrorKind::Transient, message)
    }

    /// `code ?? status`: the number a refusal names when Paddle sent a code.
    pub fn code_or_status(&self) -> String {
        match &self.code {
            Some(code) => code.clone(),
            None => self.status.to_string(),
        }
    }
}

/// `PaddleApiError` from a failed HTTP answer: 404 not found, 401/403 credentials,
/// 400/409/422 invalid, everything else transient.
pub fn classify_error(status: u16, body: &Value) -> PaddleApiError {
    let error = body.get("error").unwrap_or(&Value::Null);
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .map(str::to_owned);
    let message = error
        .get("detail")
        .and_then(Value::as_str)
        .filter(|detail| !detail.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Paddle answered {status}"));
    let kind = match status {
        404 => PaddleErrorKind::NotFound,
        401 | 403 => PaddleErrorKind::Credentials,
        400 | 409 | 422 => PaddleErrorKind::Invalid,
        _ => PaddleErrorKind::Transient,
    };
    PaddleApiError {
        kind,
        message,
        status,
        code,
    }
}

/// The message for an app that has no key at all (`request` in `api.ts`).
pub fn missing_key_message() -> String {
    "This Paddle app has no API key yet. Add it in the app's settings.".to_owned()
}

// ---- Credentials -------------------------------------------------------------------------------

/// `paddleKeyOf`: the app's `paddle_api_key`, trimmed, `None` when absent or empty.
pub fn paddle_key_of(credentials: &Value) -> Option<String> {
    credentials
        .get("paddle_api_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// `paddleEnvOf`: the key's prefix decides (`pdl_sdbx_…` sandbox, `pdl_live_…` live), else the
/// app's `paddle_is_sandbox` flag; keys from before 2025-05-06 carry no environment.
pub fn paddle_env_of(credentials: &Value, key: Option<&str>) -> PaddleEnv {
    if key.is_some_and(|key| key.starts_with("pdl_sdbx_")) {
        return PaddleEnv::Sandbox;
    }
    if key.is_some_and(|key| key.starts_with("pdl_live_")) {
        return PaddleEnv::Live;
    }
    if credentials.get("paddle_is_sandbox") == Some(&Value::Bool(true)) {
        PaddleEnv::Sandbox
    } else {
        PaddleEnv::Live
    }
}

/// A key from before the prefix format (`pdl_live_…` / `pdl_sdbx_…`): the environment is unknown,
/// so a check tries both.
pub fn is_legacy_key(key: &str) -> bool {
    !key.starts_with("pdl_live_") && !key.starts_with("pdl_sdbx_")
}

/// `^(live|test)_`: a Paddle client-side token, never an API key.
pub fn is_client_token(key: &str) -> bool {
    key.starts_with("live_") || key.starts_with("test_")
}

// ---- URLs --------------------------------------------------------------------------------------

fn query(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                encode_uri_component(key),
                encode_uri_component(value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn with_query(mut url: String, pairs: &[(&str, String)]) -> String {
    let query = query(pairs);
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }
    url
}

/// `<origin><path>?<query>`.
pub fn api_url(env: PaddleEnv, path: &str, pairs: &[(&str, String)]) -> String {
    with_query(format!("{}{path}", env.origin()), pairs)
}

fn request(
    scope: PaddleScope<'_>,
    method: PaddleMethod,
    path: &str,
    pairs: &[(&str, String)],
    body: Option<Value>,
) -> PaddleRequest {
    PaddleRequest {
        method,
        url: api_url(scope.env, path, pairs),
        api_key: scope.api_key.to_owned(),
        body: body.map(|body| body.to_string()),
    }
}

/// GET a path with arbitrary query values.
pub fn get_request(scope: PaddleScope<'_>, path: &str, pairs: &[(&str, String)]) -> PaddleRequest {
    request(scope, PaddleMethod::Get, path, pairs, None)
}

/// POST a JSON body.
pub fn post_request(scope: PaddleScope<'_>, path: &str, body: &Value) -> PaddleRequest {
    request(scope, PaddleMethod::Post, path, &[], Some(body.clone()))
}

/// PATCH a JSON body.
pub fn patch_request(scope: PaddleScope<'_>, path: &str, body: &Value) -> PaddleRequest {
    request(scope, PaddleMethod::Patch, path, &[], Some(body.clone()))
}

/// The path and query of Paddle's own `meta.pagination.next` link. Only its path and query are
/// used, with the app's origin and key: the link can never redirect the key to another host.
pub fn next_page_path(next: &str) -> (String, Vec<(String, String)>) {
    let without_scheme = match next.find("://") {
        Some(scheme) => &next[scheme + 3..],
        None => next,
    };
    let path_and_query = match without_scheme.find('/') {
        Some(at) => &without_scheme[at..],
        None => "/",
    };
    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, query),
        None => (path_and_query, ""),
    };
    let pairs = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (percent_decode(key), percent_decode(value)),
            None => (percent_decode(pair), String::new()),
        })
        .collect();
    (path.to_owned(), pairs)
}

/// Percent-decoding for a query value Paddle itself wrote (`%5B` → `[`). A malformed escape is
/// kept as it is.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ---- The client --------------------------------------------------------------------------------

/// The Paddle Billing client over an injected transport.
pub struct PaddleClient<T> {
    transport: T,
}

impl<T: PaddleTransport> PaddleClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// One call: the body must be an answer with `data`, else the error is classified.
    async fn request(&self, request: PaddleRequest) -> Result<PaddleAnswer, PaddleApiError> {
        let response = self.transport.send(request).await.map_err(|message| {
            PaddleApiError::transient(if message.trim().is_empty() {
                "Paddle could not be reached".to_owned()
            } else {
                format!("Paddle could not be reached: {message}")
            })
        })?;
        let body = response.json_value().unwrap_or(Value::Null);
        if (200..300).contains(&response.status) {
            match body.get("data") {
                Some(data) => {
                    let meta = body
                        .get("meta")
                        .and_then(|meta| serde_json::from_value(meta.clone()).ok())
                        .unwrap_or_default();
                    return Ok(PaddleAnswer {
                        data: data.clone(),
                        meta,
                    });
                }
                None => {
                    return Err(PaddleApiError::transient("Paddle answered without data")
                        .with_status(response.status));
                }
            }
        }
        Err(classify_error(response.status, &body))
    }

    /// `client.get`: one object.
    pub async fn get<D: DeserializeOwned>(
        &self,
        scope: PaddleScope<'_>,
        path: &str,
        pairs: &[(&str, String)],
    ) -> Result<D, PaddleApiError> {
        let answer = self.request(get_request(scope, path, pairs)).await?;
        serde_json::from_value(answer.data)
            .map_err(|_| PaddleApiError::transient("Paddle answered without data"))
    }

    /// `client.listAll`: every page (`per_page=200`, following `meta.pagination.next`), up to
    /// `max_pages`.
    pub async fn list_all<D: DeserializeOwned>(
        &self,
        scope: PaddleScope<'_>,
        path: &str,
        pairs: &[(&str, String)],
        max_pages: usize,
    ) -> Result<PaddleListed<D>, PaddleApiError> {
        let mut data: Vec<D> = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..max_pages {
            let answer = match next.as_deref() {
                Some(link) => {
                    let (path, pairs) = next_page_path(link);
                    let pairs: Vec<(&str, String)> = pairs
                        .iter()
                        .map(|(key, value)| (key.as_str(), value.clone()))
                        .collect();
                    self.request(get_request(scope, &path, &pairs)).await?
                }
                None => {
                    let mut first: Vec<(&str, String)> =
                        vec![("per_page", PADDLE_PER_PAGE.to_owned())];
                    first.extend(pairs.iter().cloned());
                    self.request(get_request(scope, path, &first)).await?
                }
            };
            let items: Vec<D> = serde_json::from_value(answer.data)
                .map_err(|_| PaddleApiError::transient("Paddle answered without data"))?;
            let empty = items.is_empty();
            data.extend(items);
            let pagination = answer.meta.pagination.unwrap_or_default();
            match pagination.next.filter(|_| pagination.has_more && !empty) {
                Some(link) => next = Some(link),
                None => {
                    return Ok(PaddleListed {
                        data,
                        truncated: false,
                    });
                }
            }
        }
        Ok(PaddleListed {
            data,
            truncated: true,
        })
    }

    /// `listPaddle`'s read: every active product with its prices.
    pub async fn products(
        &self,
        scope: PaddleScope<'_>,
    ) -> Result<PaddleListed<PaddleProduct>, PaddleApiError> {
        self.list_all(
            scope,
            "/products",
            &[
                ("status", "active".to_owned()),
                ("include", "prices".to_owned()),
            ],
            DEFAULT_MAX_PAGES,
        )
        .await
    }

    /// A product's active prices (`GET /prices?product_id=…`).
    pub async fn prices_of_product(
        &self,
        scope: PaddleScope<'_>,
        product_id: &str,
    ) -> Result<PaddleListed<PaddlePrice>, PaddleApiError> {
        self.list_all(
            scope,
            "/prices",
            &[
                ("product_id", product_id.to_owned()),
                ("status", "active".to_owned()),
            ],
            DEFAULT_MAX_PAGES,
        )
        .await
    }

    /// Reads a notification destination.
    pub async fn notification_setting(
        &self,
        scope: PaddleScope<'_>,
        id: &str,
    ) -> Result<PaddleNotificationSetting, PaddleApiError> {
        self.get(
            scope,
            &format!("/notification-settings/{}", encode_uri_component(id)),
            &[],
        )
        .await
    }

    /// `client.subscription`: one subscription by id (`GET /subscriptions/{id}`).
    pub async fn subscription(
        &self,
        scope: PaddleScope<'_>,
        id: &str,
    ) -> Result<PaddleSubscription, PaddleApiError> {
        self.get(
            scope,
            &format!("/subscriptions/{}", encode_uri_component(id)),
            &[],
        )
        .await
    }

    /// `client.transaction`: one transaction with its address (`GET /transactions/{id}`).
    pub async fn transaction(
        &self,
        scope: PaddleScope<'_>,
        id: &str,
    ) -> Result<PaddleTransaction, PaddleApiError> {
        self.get(
            scope,
            &format!("/transactions/{}", encode_uri_component(id)),
            &[("include", "address".to_owned())],
        )
        .await
    }

    /// `client.recentTransactions`: a subscription's newest transactions, newest first, with the
    /// address (for the country).
    pub async fn recent_transactions(
        &self,
        scope: PaddleScope<'_>,
        subscription_id: &str,
    ) -> Result<Vec<PaddleTransaction>, PaddleApiError> {
        let answer = self
            .request(get_request(
                scope,
                "/transactions",
                &[
                    ("subscription_id", subscription_id.to_owned()),
                    ("status", "completed,paid,billed,past_due".to_owned()),
                    ("order_by", "billed_at[DESC]".to_owned()),
                    ("per_page", "10".to_owned()),
                    ("include", "address".to_owned()),
                ],
            ))
            .await?;
        serde_json::from_value(answer.data)
            .map_err(|_| PaddleApiError::transient("Paddle answered without data"))
    }

    /// `client.notificationSetting`: creates a destination, or updates `id`, and returns it with its
    /// secret key.
    pub async fn write_notification_setting(
        &self,
        scope: PaddleScope<'_>,
        body: &Value,
        id: Option<&str>,
    ) -> Result<PaddleNotificationSetting, PaddleApiError> {
        let request = match id {
            Some(id) => patch_request(
                scope,
                &format!("/notification-settings/{}", encode_uri_component(id)),
                body,
            ),
            None => post_request(scope, "/notification-settings", body),
        };
        let answer = self.request(request).await?;
        serde_json::from_value(answer.data)
            .map_err(|_| PaddleApiError::transient("Paddle answered without data"))
    }

    /// `checkPaddle`'s first probe: any key that can read the event types is a Billing key.
    pub async fn event_types(&self, scope: PaddleScope<'_>) -> Result<Value, PaddleApiError> {
        self.get(scope, "/event-types", &[]).await
    }

    /// `checkPaddle`'s second probe: one product, which needs the Products and Prices scope.
    pub async fn probe_products(&self, scope: PaddleScope<'_>) -> Result<Value, PaddleApiError> {
        self.get(scope, "/products", &[("per_page", "1".to_owned())])
            .await
    }

    /// `checkPaddle`'s third probe: one subscription, which needs the Subscriptions scope.
    pub async fn probe_subscriptions(
        &self,
        scope: PaddleScope<'_>,
    ) -> Result<Value, PaddleApiError> {
        self.get(scope, "/subscriptions", &[("per_page", "1".to_owned())])
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;

    use super::*;

    /// A transport that records every request and answers the next fixture.
    struct Fake {
        requests: RefCell<Vec<PaddleRequest>>,
        answers: RefCell<Vec<Result<PaddleResponse, String>>>,
    }

    impl Fake {
        fn new(answers: Vec<Result<PaddleResponse, String>>) -> Self {
            Self {
                requests: RefCell::new(Vec::new()),
                answers: RefCell::new(answers),
            }
        }

        fn requests(&self) -> Vec<PaddleRequest> {
            self.requests.borrow().clone()
        }
    }

    /// The client is built over a borrowed fake so the test can inspect what it sent.
    impl PaddleTransport for &Fake {
        async fn send(&self, request: PaddleRequest) -> Result<PaddleResponse, String> {
            self.requests.borrow_mut().push(request);
            self.answers.borrow_mut().remove(0)
        }
    }

    const KEY: &str =
        "pdl_sdbx_apikey_01TestOnlyFullRevenueFakeKey00000_00TestOnlySecret000000000_abc";

    fn scope() -> PaddleScope<'static> {
        PaddleScope::new(PaddleEnv::Sandbox, KEY)
    }

    fn page(data: Value, next: Option<&str>) -> PaddleResponse {
        let meta = match next {
            Some(next) => json!({"pagination": {"has_more": true, "next": next}}),
            None => json!({"pagination": {"has_more": false, "next": null}}),
        };
        PaddleResponse::json(200, json!({"data": data, "meta": meta}).to_string())
    }

    #[test]
    fn a_key_decides_the_environment_before_the_flag() {
        let credentials = json!({"paddle_is_sandbox": false});
        assert_eq!(
            paddle_env_of(&credentials, Some("pdl_sdbx_apikey_x")),
            PaddleEnv::Sandbox
        );
        assert_eq!(
            paddle_env_of(&credentials, Some("pdl_live_apikey_x")),
            PaddleEnv::Live
        );
        // A legacy key carries no environment: the flag decides.
        assert_eq!(
            paddle_env_of(&json!({"paddle_is_sandbox": true}), Some("legacy")),
            PaddleEnv::Sandbox
        );
        assert_eq!(paddle_env_of(&json!({}), Some("legacy")), PaddleEnv::Live);
        assert_eq!(
            paddle_key_of(&json!({"paddle_api_key": "  k  "})),
            Some("k".to_owned())
        );
        assert_eq!(paddle_key_of(&json!({"paddle_api_key": "   "})), None);
        assert!(is_legacy_key("abc"));
        assert!(!is_legacy_key("pdl_live_apikey_x"));
        assert!(is_client_token("live_abc"));
    }

    #[tokio::test]
    async fn products_page_through_two_pages_and_send_the_key() {
        let fake = Fake::new(vec![
            Ok(page(
                json!([{"id": "pro_1", "name": "Pro", "status": "active",
                        "prices": [{"id": "pri_1", "product_id": "pro_1", "name": "Monthly",
                                    "billing_cycle": {"interval": "month", "frequency": 1},
                                    "unit_price": {"amount": "999", "currency_code": "USD"}}]}]),
                Some(
                    "https://sandbox-api.paddle.com/products?per_page=200&status=active&after=pro_1",
                ),
            )),
            Ok(page(
                json!([{"id": "pro_2", "name": "Team", "status": "active",
                        "prices": []}]),
                None,
            )),
        ]);
        let client = PaddleClient::new(&fake);
        let listed = client.products(scope()).await.expect("two pages");
        assert_eq!(listed.data.len(), 2);
        assert!(!listed.truncated);
        assert_eq!(listed.data[0].prices.as_ref().map(Vec::len), Some(1));
        assert_eq!(
            listed.data[0].prices.as_ref().unwrap()[0].unit_price.amount,
            "999"
        );

        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].url,
            "https://sandbox-api.paddle.com/products?per_page=200&status=active&include=prices"
        );
        assert_eq!(requests[0].method, PaddleMethod::Get);
        // The next link's own host is dropped: the same origin and key are used.
        assert_eq!(
            requests[1].url,
            "https://sandbox-api.paddle.com/products?per_page=200&status=active&after=pro_1"
        );
        let headers = requests[0].headers();
        assert_eq!(
            headers[0],
            ("authorization".to_owned(), format!("Bearer {KEY}"))
        );
        assert_eq!(
            headers[1],
            ("accept".to_owned(), "application/json".to_owned())
        );
        assert_eq!(headers[2], ("paddle-version".to_owned(), "1".to_owned()));
        // A GET has no body, so no content type.
        assert_eq!(headers.len(), 3);
    }

    #[tokio::test]
    async fn the_page_cap_reports_truncation_and_an_empty_page_stops() {
        let next = "https://api.paddle.com/products?after=pro_1";
        let fake = Fake::new(vec![
            Ok(page(json!([{"id": "pro_1"}]), Some(next))),
            Ok(page(json!([]), Some(next))),
        ]);
        let client = PaddleClient::new(&fake);
        let listed = client
            .products(PaddleScope::new(PaddleEnv::Live, KEY))
            .await
            .expect("pages");
        assert_eq!(listed.data.len(), 1);
        assert!(!listed.truncated, "an empty page ends the walk");

        let fake = Fake::new(vec![
            Ok(page(json!([{"id": "pro_1"}]), Some(next))),
            Ok(page(json!([{"id": "pro_2"}]), Some(next))),
        ]);
        let client = PaddleClient::new(&fake);
        let listed = client
            .list_all::<Value>(scope(), "/products", &[], 2)
            .await
            .expect("two pages");
        assert_eq!(listed.data.len(), 2);
        assert!(listed.truncated);
    }

    #[tokio::test]
    async fn prices_of_a_product_ask_by_product_id() {
        let fake = Fake::new(vec![Ok(page(
            json!([{"id": "pri_1", "product_id": "pro_1",
                    "unit_price": {"amount": "1200", "currency_code": "EUR"}}]),
            None,
        ))]);
        let client = PaddleClient::new(&fake);
        let listed = client
            .prices_of_product(PaddleScope::new(PaddleEnv::Live, KEY), "pro_1")
            .await
            .expect("prices");
        assert_eq!(listed.data.len(), 1);
        assert_eq!(listed.data[0].unit_price.currency_code, "EUR");
        assert_eq!(
            fake.requests()[0].url,
            "https://api.paddle.com/prices?per_page=200&product_id=pro_1&status=active"
        );
    }

    #[tokio::test]
    async fn a_notification_setting_is_created_posted_and_read() {
        let created = json!({"data": {"id": "ntfset_1", "endpoint_secret_key": "pdl_ntfset_1_abc",
                                       "destination": "https://api.example.test/v1/notifications/paddle/app_1",
                                       "active": true}});
        let fake = Fake::new(vec![
            Ok(PaddleResponse::json(201, created.to_string())),
            Ok(PaddleResponse::json(
                200,
                json!({"data": {"id": "ntfset_1", "destination": "https://api.example.test/x", "active": true}})
                    .to_string(),
            )),
            Ok(PaddleResponse::json(200, created.to_string())),
        ]);
        let client = PaddleClient::new(&fake);
        let body = json!({"description": "FullRevenue App", "type": "url",
                           "destination": "https://api.example.test/v1/notifications/paddle/app_1",
                           "subscribed_events": ["subscription.created"], "api_version": 1,
                           "include_sensitive_fields": false, "traffic_source": "all"});
        let setting = client
            .write_notification_setting(scope(), &body, None)
            .await
            .expect("created");
        assert_eq!(setting.id, "ntfset_1");
        assert_eq!(setting.secret(), Some("pdl_ntfset_1_abc"));

        let read = client
            .notification_setting(scope(), "ntfset_1")
            .await
            .expect("read");
        assert_eq!(read.id, "ntfset_1");
        assert_eq!(read.secret(), None);

        let update = json!({"description": "FullRevenue App", "destination": "https://api.example.test/x",
                             "active": true});
        let _ = client
            .write_notification_setting(scope(), &update, Some("ntfset_1"))
            .await
            .expect("updated");

        let requests = fake.requests();
        assert_eq!(requests[0].method, PaddleMethod::Post);
        assert_eq!(requests[0].path(), "/notification-settings");
        let sent = body.to_string();
        assert_eq!(requests[0].body.as_deref(), Some(sent.as_str()));
        assert_eq!(
            requests[0].headers()[3],
            ("content-type".to_owned(), "application/json".to_owned())
        );
        assert_eq!(requests[1].method, PaddleMethod::Get);
        assert_eq!(requests[1].path(), "/notification-settings/ntfset_1");
        assert_eq!(requests[1].body, None);
        assert_eq!(requests[2].method, PaddleMethod::Patch);
        assert_eq!(requests[2].path(), "/notification-settings/ntfset_1");
        let patched = update.to_string();
        assert_eq!(requests[2].body.as_deref(), Some(patched.as_str()));
    }

    #[tokio::test]
    async fn errors_are_classified_by_the_status_and_name_paddles_code() {
        for (status, kind) in [
            (404, PaddleErrorKind::NotFound),
            (401, PaddleErrorKind::Credentials),
            (403, PaddleErrorKind::Credentials),
            (400, PaddleErrorKind::Invalid),
            (409, PaddleErrorKind::Invalid),
            (422, PaddleErrorKind::Invalid),
            (429, PaddleErrorKind::Transient),
            (500, PaddleErrorKind::Transient),
            (503, PaddleErrorKind::Transient),
        ] {
            let body = json!({"error": {"type": "request_error", "code": "invalid_token",
                                         "detail": "The token is invalid"}});
            let fake = Fake::new(vec![Ok(PaddleResponse::json(status, body.to_string()))]);
            let client = PaddleClient::new(&fake);
            let error = client.event_types(scope()).await.expect_err("refused");
            assert_eq!(error.kind, kind, "status {status}");
            assert_eq!(error.status, status);
            assert_eq!(error.code.as_deref(), Some("invalid_token"));
            assert_eq!(error.message, "The token is invalid");
        }

        // A 200 without `data` is transient, never a made-up object.
        let fake = Fake::new(vec![Ok(PaddleResponse::json(200, "{}"))]);
        let client = PaddleClient::new(&fake);
        let error = client.event_types(scope()).await.expect_err("no data");
        assert_eq!(error.kind, PaddleErrorKind::Transient);

        // A transport error (a timeout, a refused connection) is transient.
        let fake = Fake::new(vec![Err("the request timed out after 15000 ms".to_owned())]);
        let client = PaddleClient::new(&fake);
        let error = client.event_types(scope()).await.expect_err("timeout");
        assert_eq!(error.kind, PaddleErrorKind::Transient);
        assert_eq!(
            error.message,
            "Paddle could not be reached: the request timed out after 15000 ms"
        );
    }

    #[tokio::test]
    async fn the_key_never_appears_in_a_request_debug_or_an_error() {
        let fake = Fake::new(vec![Ok(PaddleResponse::json(
            401,
            json!({"error": {"code": "invalid_token", "detail": "The token is invalid"}})
                .to_string(),
        ))]);
        let client = PaddleClient::new(&fake);
        let error = client.products(scope()).await.expect_err("refused");
        assert!(!format!("{error:?}").contains(KEY));
        assert!(!error.message.contains(KEY));
        assert!(!error.to_string().contains(KEY));

        let request = fake.requests().remove(0);
        let debug = format!("{request:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(KEY));
        assert!(!request.path().contains(KEY));
    }

    #[test]
    fn the_next_link_keeps_the_path_and_query_only() {
        assert_eq!(
            next_page_path("https://sandbox-api.paddle.com/products?per_page=200&after=pro_1%2F2"),
            (
                "/products".to_owned(),
                vec![
                    ("per_page".to_owned(), "200".to_owned()),
                    ("after".to_owned(), "pro_1/2".to_owned()),
                ]
            )
        );
        assert_eq!(
            next_page_path("/prices"),
            ("/prices".to_owned(), Vec::new())
        );
    }
}
