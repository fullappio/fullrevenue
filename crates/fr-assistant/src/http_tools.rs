//! The assistant's real tools: the REST API v2 behind [`ToolExecutor`].
//!
//! Ported from `apps/server/src/services/assistant/tools.ts`, minus the tools that need the
//! TypeScript runtime (`create-offering`, `create-experiment`, `create-targeting-rule` and the
//! StoreKit file parser). Every request is built here, with the same method, path, query and JSON
//! body the TypeScript sends, and every result passes through [`compact_result`] so the model
//! never reads a secret and never receives an unbounded chart.
//!
//! # Scoping
//!
//! One [`HttpToolExecutor`] belongs to one conversation and therefore one project. Every path is
//! built as `/v2/projects/{percent-encoded project}/…` and every id from the model is encoded as
//! one path segment, so `../` in an argument cannot move the request to another project or route.
//!
//! # Auth
//!
//! [`ApiAuth::from_env`] reads `FULLREVENUE_API_KEY` (sent as `Authorization: Bearer`) or
//! `FULLREVENUE_SESSION_COOKIE` (sent as `Cookie: fr_session=…`). `FULLREVENUE_API_URL` selects the
//! server, defaulting to `https://up.vocostar.com`. Both values are redacted from `Debug`.
//!
//! # Transports
//!
//! [`ApiTransport`] is the seam. [`ReqwestApiTransport`] is the host adapter (feature
//! `native-http`), [`WorkerFetchApiTransport`] is the wasm/Workers adapter, and tests use
//! `FakeApi` with no socket. The trait returns a non-`Send` future on purpose: `worker::Fetch`
//! futures are JavaScript promises and cannot be made `Send`.
//!
//! # Approvals and audit
//!
//! [`api_tools`] marks every write with [`ToolSpec::write`], so [`crate::turn`] stops at an
//! approval card and never calls this executor until the person approves. The executor itself
//! cannot tell an approved call from a forged one: the approval HMAC and the `ai_tool_runs` claim
//! are still gaps (see the crate README). The REST API v2 has no assistant-actor header either;
//! writes are audited as the signed-in user, not "assistant on behalf of …", until the Worker
//! passes an in-process actor as the TypeScript runtime does.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use chrono::{DateTime, Months, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};

use crate::tools::{
    MAX_TOOL_RESULT_CHARS, ToolCall, ToolError, ToolExecutor, ToolSpec, compact_result,
};

/// The default API host for the native executor.
pub const DEFAULT_API_URL: &str = "https://up.vocostar.com";

/// How long one API request may take (the host adapter; a Worker inherits the platform timeout).
#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
const REQUEST_TIMEOUT_SECS: u64 = 30;

/// How long opening the connection may take (the host adapter).
#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
const CONNECT_TIMEOUT_SECS: u64 = 10;

/// The `User-Agent` tool requests carry.
pub const USER_AGENT: &str = concat!("fullrevenue-assistant-tools/", env!("CARGO_PKG_VERSION"));

/// The set `encodeURIComponent` leaves alone (we also leave `.` and `!~*'()` out of the escape,
/// which is valid and decodes to the same segment).
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// One path segment, encoded so an id cannot change the route.
pub fn encode_path_segment(value: &str) -> String {
    utf8_percent_encode(value, PATH_SEGMENT).to_string()
}

/// The HTTP method of one API call (the tools only read and write, never delete).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiMethod {
    Get,
    Post,
}

impl ApiMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

impl fmt::Display for ApiMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One request after project scoping and auth: what a transport executes.
///
/// The fields are public so a test transport can record and assert them. `Debug` redacts the
/// authorization and cookie values, so a failing assertion never prints a key.
#[derive(Clone)]
pub struct ApiRequest {
    pub method: ApiMethod,
    /// Always `/v2/projects/{encoded project}/…`.
    pub path: String,
    /// Query pairs, not yet percent-encoded; the transport encodes them.
    pub query: Vec<(String, String)>,
    /// The JSON body, when the method takes one.
    pub body: Option<Value>,
    /// `accept`, `content-type` and the auth header.
    pub headers: Vec<(String, String)>,
}

impl fmt::Debug for ApiRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if is_secret_header(name) {
                    (name.clone(), "[redacted]".to_owned())
                } else {
                    (name.clone(), value.clone())
                }
            })
            .collect();
        f.debug_struct("ApiRequest")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("query", &self.query)
            .field("body", &self.body)
            .field("headers", &headers)
            .finish()
    }
}

fn is_secret_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "cookie" | "set-cookie" | "x-api-key"
    )
}

/// One API answer. Non-2xx statuses are returned, not raised: the executor maps the API's own
/// message into [`ToolError`] so the model can explain it.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Value,
}

/// Where an [`ApiRequest`] goes. Test transports implement this without a socket.
#[cfg(not(target_arch = "wasm32"))]
pub trait ApiTransport {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ToolError>> + Send;
}

#[cfg(target_arch = "wasm32")]
pub trait ApiTransport {
    fn send(&self, request: ApiRequest) -> impl Future<Output = Result<ApiResponse, ToolError>>;
}

// `fn -> impl Future` is what the existing `ModelTransport` seam uses; keeping the same shape
// makes the two transports read alike.
#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl<T: ApiTransport + ?Sized + Send + Sync> ApiTransport for Arc<T> {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ToolError>> + Send {
        let inner = Arc::clone(self);
        async move { inner.as_ref().send(request).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(target_arch = "wasm32")]
impl<T: ApiTransport + ?Sized> ApiTransport for Arc<T> {
    fn send(&self, request: ApiRequest) -> impl Future<Output = Result<ApiResponse, ToolError>> {
        let inner = Arc::clone(self);
        async move { inner.as_ref().send(request).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl<T: ApiTransport + ?Sized + Sync> ApiTransport for &T {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ToolError>> + Send {
        async move { (*self).send(request).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(target_arch = "wasm32")]
impl<T: ApiTransport + ?Sized> ApiTransport for &T {
    fn send(&self, request: ApiRequest) -> impl Future<Output = Result<ApiResponse, ToolError>> {
        async move { (*self).send(request).await }
    }
}

/// How a tool request authenticates.
#[derive(Clone)]
pub enum ApiAuth {
    /// A secret API key (`sk_…`), sent as `Authorization: Bearer`.
    Bearer(String),
    /// A dashboard session, sent as `Cookie: fr_session=…`.
    SessionCookie(String),
}

impl ApiAuth {
    /// The environment precedence: a secret key, else the dashboard session cookie.
    pub fn from_env() -> Option<Self> {
        if let Ok(key) = std::env::var("FULLREVENUE_API_KEY") {
            let key = key.trim();
            if !key.is_empty() {
                return Some(Self::Bearer(key.to_owned()));
            }
        }
        if let Ok(cookie) = std::env::var("FULLREVENUE_SESSION_COOKIE") {
            let cookie = cookie.trim();
            if !cookie.is_empty() {
                return Some(Self::SessionCookie(session_cookie_header(cookie)));
            }
        }
        None
    }

    fn header_pair(&self) -> (&'static str, String) {
        match self {
            Self::Bearer(key) => ("authorization", format!("Bearer {key}")),
            Self::SessionCookie(cookie) => ("cookie", cookie.clone()),
        }
    }
}

impl fmt::Debug for ApiAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bearer(_) => f.write_str("ApiAuth::Bearer([redacted])"),
            Self::SessionCookie(_) => f.write_str("ApiAuth::SessionCookie([redacted])"),
        }
    }
}

/// Accepts either the whole cookie (`fr_session=…; other=…`) or only the session id.
fn session_cookie_header(raw: &str) -> String {
    if raw.contains('=') {
        raw.to_owned()
    } else {
        format!("fr_session={raw}")
    }
}

#[cfg(any(target_arch = "wasm32", feature = "native-http"))]
fn normalize_base_url(raw: &str) -> Result<String, ToolError> {
    let raw = raw.trim();
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .ok_or_else(|| {
            ToolError::new(format!(
                "FULLREVENUE_API_URL is not a valid http(s) URL: {raw}"
            ))
        })?;
    if rest.is_empty() || rest.contains('?') || rest.contains('#') {
        return Err(ToolError::new(
            "FULLREVENUE_API_URL must be an absolute http(s) URL without a query or fragment.",
        ));
    }
    if rest.contains('@') {
        return Err(ToolError::new(
            "FULLREVENUE_API_URL must not contain credentials; use FULLREVENUE_API_KEY.",
        ));
    }
    Ok(raw.trim_end_matches('/').to_owned())
}

/// The tools offered in production: reads plus the writes that go through an approval card.
///
/// Names match `apps/server/src/services/assistant/tools.ts` where the tool exists there; the
/// ads and export reads are Rust-only additions.
pub fn api_tools() -> Vec<ToolSpec> {
    let chart_names: Vec<&str> = fr_charts::catalog::charts()
        .iter()
        .map(|chart| chart.name.as_str())
        .collect();
    let mut tools = Vec::new();

    tools.push(ToolSpec::read(
        "get-metrics",
        "Get revenue metrics",
        "Without metric: the overview cards (MRR, revenue, active subscriptions, active trials, new customers, active customers, last 28 days, USD). With metric: that metric's daily history over `days` days. Start here for questions about how the business is doing.",
        object(
            json!({
                "metric": enum_string(&["active_trials","active_subscriptions","mrr","revenue","new_customers","active_users"], "Leave out for the overview."),
                "days": integer(1, 366, "History length in days (default 28). Only with metric."),
                "environment": environment(),
            }),
            &[],
        ),
    ));
    tools.push(ToolSpec::read(
        "list-charts",
        "List charts",
        "The charts the project has (name, group, what each measures). Use a name with get-chart.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "get-chart",
        "Get chart",
        "One chart's data (production, USD unless asked): a summary (average and total) and up to 60 rows. Use for trends, cohorts, conversion, churn and segment comparisons. Dates are YYYY-MM-DD.",
        object(
            json!({
                "chart": enum_string(&chart_names, "Chart name, e.g. mrr, revenue, trial_conversion_rate, churn."),
                "start_date": date("First day (default: 30 days ago; 12 months for cohort tables)."),
                "end_date": date("Last day (default today)."),
                "resolution": enum_string(&["day","week","month","quarter","year"], "Bucket size."),
                "segment": string("Split by app, store, product, product_duration, offering, country, platform app_version, or attribution: media_source, campaign, ad_group, keyword, ad, creative."),
                "filters": bounded_string("JSON filters, e.g. [{\"name\":\"country\",\"values\":[\"US\"]}]: values OR-ed, filters AND-ed.", 2000),
                "selectors": bounded_string("JSON selectors from the chart's options, e.g. {\"revenue_type\":\"proceeds\"}.", 1000),
                "environment": environment(),
                "currency": json!({"type": "string", "pattern": "^[A-Z]{3}$", "description": "ISO 4217 display currency, default USD."}),
            }),
            &["chart"],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-attribution-report",
        "Get revenue by campaign",
        "New customers of a date range grouped by media source, campaign, ad group or keyword, with trial starts, paying customers, conversion and revenue on day 0, by day 7, by day 30 and to date. Use for questions about ad campaigns, return on ad spend and where good customers come from.",
        object(
            json!({
                "group_by": enum_string(&["media_source","campaign","ad_group","keyword"], "Default campaign."),
                "media_source": string("Only this media source, e.g. Apple Search Ads."),
                "start_date": date("First cohort day (default 30 days ago)."),
                "end_date": date("Last cohort day (default today)."),
            }),
            &[],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-benchmarks",
        "Get benchmarks",
        "FullRevenue Cloud only, when the project shares anonymized benchmarks: conversion, churn, refund rate, LTV, ARPU and prices over the last 12 months against peer percentiles in its category.",
        object(
            json!({
                "category": string("A benchmark category id (health_fitness, productivity …) or all."),
                "platform": enum_string(&["all","ios","android"], "Platform slice."),
                "country": json!({"type": "string", "pattern": "^[A-Za-z]{2}$", "description": "Two-letter country code."}),
            }),
            &[],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-ads-overview",
        "Get ads overview",
        "Ad revenue and impressions over a range, with the change from the previous period, optionally for one app and environment.",
        object(
            json!({
                "range": enum_string(&["7d","28d","90d","12m"], "Window length (default 28d)."),
                "environment": environment(),
                "app_id": string("Only this app (see list-apps)."),
            }),
            &[],
        ),
    ));

    tools.push(ToolSpec::read(
        "list-customers",
        "Find customers",
        "Newest customers first, or a search: an exact app user id, the $email attribute, or a store transaction id. Use it to find who a support request is about, then call get-customer.",
        object(
            json!({
                "search": string("App user id, email or store transaction id (exact match)."),
                "limit": limit(),
                "starting_after": cursor(),
            }),
            &[],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-customer",
        "Get customer",
        "Looks up a customer by app user id: active entitlements, attributes, subscriptions (gives_access says whether each one grants access now) and one-time purchases.",
        object(json!({"customer_id": customer_arg()}), &["customer_id"]),
    ));
    tools.push(ToolSpec::read(
        "list-events",
        "List events",
        "The event log, newest first: the same events webhooks send. Filter by customer to read a customer's history and see why they lost access.",
        object(
            json!({
                "customer_id": string("Only this app user id."),
                "types": json!({"type":"array","items":{"type":"string"},"maxItems":20,"description":"Only these event types, e.g. [\"CANCELLATION\", \"EXPIRATION\"]."}),
                "include_paywall_events": json!({"type":"boolean","description":"Also return paywall views, closes and taps (PAYWALL_*). Default false."}),
                "environment": environment(),
                "limit": limit(),
                "starting_after": cursor(),
            }),
            &[],
        ),
    ));

    tools.push(ToolSpec::read(
        "list-apps",
        "List apps",
        "Lists the project's apps (one per store: app_store, play_store, test_store, stripe …), with their ids. Product creation needs an app id.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "list-products",
        "List products",
        "Lists the project's products (store product ids per app), optionally for one app.",
        object(
            json!({
                "app_id": string("Only this app's products."),
                "limit": limit(),
                "starting_after": cursor(),
            }),
            &[],
        ),
    ));
    tools.push(ToolSpec::read(
        "list-entitlements",
        "List entitlements",
        "Lists the project's entitlements (access levels such as pro) with the products that unlock each one.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "list-offerings",
        "List offerings",
        "Lists the project's offerings with their packages and each package's products. The current offering (is_current) is what the SDK shows by default.",
        object(json!({}), &[]),
    ));

    tools.push(ToolSpec::read(
        "list-audiences",
        "List audiences",
        "Saved audiences (sets of customer conditions) that targeting rules and experiments can use, with their conditions.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "list-experiments",
        "List experiments",
        "Offering experiments with status (draft, running, paused, stopped), type, priority, variants, enrollment mode, audience, share and enrolled customers.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "get-experiment-results",
        "Get experiment results",
        "An experiment's results per variant: customers, conversion, trials, conversion to paying, active and churned subscribers, refunds, LTV and MRR per customer, each with a 95% interval, the lift over the control and the chance to beat it.",
        object(
            json!({"experiment_id": string("Experiment id (see list-experiments).")}),
            &["experiment_id"],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-project-health",
        "Get project health",
        "Setup health in one call: for each app whether the store credentials work and notifications arrive, plus whether webhooks are being delivered. Use it first when something looks wrong.",
        object(json!({}), &[]),
    ));

    tools.push(ToolSpec::read(
        "list-webhook-integrations",
        "List webhooks",
        "Lists the project's webhook integrations (URL, environment and event filters).",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "list-webhook-deliveries",
        "List webhook deliveries",
        "Delivery attempts for one webhook, newest first, with status, attempts, HTTP status and last error. Filter by status to find failures.",
        object(
            json!({
                "webhook_id": string("Webhook integration id (see list-webhook-integrations)."),
                "status": enum_string(&["pending","delivered","failed"], "Only deliveries in this state."),
                "limit": limit(),
                "starting_after": cursor(),
            }),
            &["webhook_id"],
        ),
    ));
    tools.push(ToolSpec::read(
        "get-import-status",
        "Get import status",
        "After importing from RevenueCat: how many customers and subscriptions the project holds, and how many Google Play subscriptions still wait for a purchase token (per app).",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "list-exports",
        "List exports",
        "The project's exports (newest first): state, size and when each one was made.",
        object(json!({}), &[]),
    ));
    tools.push(ToolSpec::read(
        "get-export",
        "Get export",
        "One project export by id, or the latest export when no id is given.",
        object(
            json!({"export_id": string("Export id (see list-exports). Default: the latest export.")}),
            &[],
        ),
    ));

    tools.push(ToolSpec::write(
        "grant-customer-entitlement",
        "Grant entitlement to customer",
        "Grants a customer time-limited access to an entitlement until expires_at, for support or goodwill. The customer is created if new. The user approves it in the chat first.",
        object(
            json!({
                "customer_id": string("The app user id."),
                "entitlement_id": string("Entitlement id (entl...) or lookup key such as pro."),
                "expires_at": json!({"oneOf":[{"type":"number"},{"type":"string"}],"description":"When access ends: milliseconds since epoch, an ISO 8601 date, or a duration from now such as 7d, 1m or 1y."}),
            }),
            &["customer_id","entitlement_id","expires_at"],
        ),
    ));
    tools.push(ToolSpec::write(
        "revoke-customer-entitlement",
        "Revoke granted entitlement",
        "Ends promotional access that was granted to a customer. Store purchases are not affected.",
        object(
            json!({
                "customer_id": customer_arg(),
                "entitlement_id": string("Entitlement id (entl...) or lookup key."),
            }),
            &["customer_id", "entitlement_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "create-product",
        "Create product",
        "Creates a product for one app. store_identifier is the product id in the store. Set subscription_duration for subscriptions.",
        object(
            json!({
                "app_id": string("The app the product belongs to (see list-apps)."),
                "store_identifier": bounded_string("The store's product id, e.g. pro_monthly.", 255),
                "type": enum_string(&["subscription","one_time","consumable","non_consumable","non_renewing_subscription"], "Product type. Use subscription for auto-renewing plans."),
                "display_name": bounded_string("Name shown in the dashboard.", 255),
                "subscription_duration": string("ISO 8601 period for subscriptions: P1W, P1M, P3M, P6M, P1Y."),
            }),
            &["app_id","store_identifier","type"],
        ),
    ));
    tools.push(ToolSpec::write(
        "attach-products-to-entitlement",
        "Attach products to entitlement",
        "Makes products unlock an entitlement. Attach every store's version of a plan (iOS, Android, Test Store).",
        object(
            json!({
                "entitlement_id": string("Entitlement id (entl...) or lookup key."),
                "product_ids": json!({"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50,"description":"Product ids (prod...)."}),
            }),
            &["entitlement_id","product_ids"],
        ),
    ));
    tools.push(ToolSpec::write(
        "attach-products-to-package",
        "Attach products to package",
        "Puts products in a package, at most one per app (e.g. the iOS, Android and Test Store monthly products in $rc_monthly).",
        object(
            json!({
                "package_id": string("Package id (pkge...)."),
                "product_ids": json!({"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50,"description":"Product ids (prod...)."}),
                "eligibility_criteria": enum_string(&["all","google_sdk_lt_6","google_sdk_ge_6"], "Google Play SDK eligibility; default all."),
            }),
            &["package_id","product_ids"],
        ),
    ));
    tools.push(ToolSpec::write(
        "set-current-offering",
        "Set current offering",
        "Makes an offering the current one: the offering apps show by default when no targeting rule or experiment applies.",
        object(
            json!({"offering_id": string("Offering id (ofrng...) or lookup key.")}),
            &["offering_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "start-experiment",
        "Start experiment",
        "Starts (or resumes) an offering experiment: customers its enrollment mode and audience admit are enrolled and split evenly between its variants.",
        object(
            json!({"experiment_id": string("Experiment id (see list-experiments).")}),
            &["experiment_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "pause-experiment",
        "Pause experiment",
        "Pauses a running experiment: no new customers are enrolled; enrolled customers keep their variant.",
        object(
            json!({"experiment_id": string("Experiment id (see list-experiments).")}),
            &["experiment_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "retry-webhook-delivery",
        "Retry webhook delivery",
        "Sends a failed or pending webhook delivery again now.",
        object(
            json!({
                "webhook_id": string("Webhook integration id."),
                "delivery_id": string("Delivery id from list-webhook-deliveries."),
            }),
            &["webhook_id", "delivery_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "replay-failed-webhook-deliveries",
        "Replay failed webhook deliveries",
        "Sends every failed delivery of one webhook from the last `days` days again (at most 100): purchase and lifecycle events first, then paywall events.",
        object(
            json!({
                "webhook_id": string("Webhook integration id."),
                "days": integer(1, 30, "How far back, default 7."),
            }),
            &["webhook_id"],
        ),
    ));
    tools.push(ToolSpec::write(
        "import-products",
        "Import products",
        "Creates catalog products in one approval from explicit rows (the parsed output of an import). Products are created in FullRevenue's catalog, not in the stores.",
        object(
            json!({
                "products": json!({
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 50,
                    "items": {
                        "type": "object",
                        "properties": {
                            "app_id": {"type":"string","description":"The app (see list-apps)."},
                            "store_identifier": {"type":"string","minLength":1,"maxLength":255,"description":"The store's product id."},
                            "type": {"type":"string","enum":["subscription","one_time","consumable","non_consumable","non_renewing_subscription"]},
                            "display_name": {"type":"string","maxLength":255},
                            "subscription_duration": {"type":"string","description":"ISO 8601 period for subscriptions."}
                        },
                        "required": ["app_id","store_identifier","type"],
                        "additionalProperties": false
                    }
                }),
            }),
            &["products"],
        ),
    ));

    tools
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn string(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn bounded_string(description: &str, max_len: usize) -> Value {
    json!({"type": "string", "maxLength": max_len, "description": description})
}

fn enum_string(values: &[&str], description: &str) -> Value {
    json!({"type": "string", "enum": values, "description": description})
}

fn integer(min: u64, max: u64, description: &str) -> Value {
    json!({"type": "integer", "minimum": min, "maximum": max, "description": description})
}

fn environment() -> Value {
    enum_string(
        &["production", "sandbox"],
        "Only this environment (default: production for metrics, both for lists).",
    )
}

fn date(description: &str) -> Value {
    json!({"type": "string", "pattern": "^\\d{4}-\\d{2}-\\d{2}$", "description": description})
}

fn limit() -> Value {
    integer(1, 100, "Page size, 1 to 100 (default 20).")
}

fn cursor() -> Value {
    string("Cursor: the id of the last item of the previous page (from next_page).")
}

fn customer_arg() -> Value {
    json!({"type": "string", "minLength": 1, "description": "The app user id (any alias works)."})
}

/// The real executor: one project, one auth, one clock.
///
/// `T` is [`ReqwestApiTransport`] in the self-host runtime, `WorkerFetchApiTransport` in a Worker,
/// and a fake in tests.
pub struct HttpToolExecutor<T> {
    transport: T,
    project_id: String,
    /// `/v2/projects/{encoded project}`, computed once. Every path starts with it.
    project_base: String,
    auth: ApiAuth,
    now: DateTime<Utc>,
}

/// A readable alias for [`HttpToolExecutor`] in code that names the API it calls.
pub type ApiToolExecutor<T> = HttpToolExecutor<T>;

impl<T: ApiTransport> HttpToolExecutor<T> {
    pub fn new(
        transport: T,
        project_id: impl Into<String>,
        auth: ApiAuth,
        now: DateTime<Utc>,
    ) -> Self {
        let project_id = project_id.into();
        let project_base = format!("/v2/projects/{}", encode_path_segment(project_id.trim()));
        Self {
            transport,
            project_id,
            project_base,
            auth,
            now,
        }
    }

    /// The project every request is scoped to.
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// The clock used by relative dates (`7d`) and the webhook replay window.
    pub fn now(&self) -> DateTime<Utc> {
        self.now
    }

    fn build(
        &self,
        method: ApiMethod,
        suffix: &str,
        query: Vec<(String, String)>,
        body: Option<Value>,
    ) -> ApiRequest {
        let mut headers = vec![("accept".to_owned(), "application/json".to_owned())];
        if body.is_some() {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
        }
        let (name, value) = self.auth.header_pair();
        headers.push((name.to_owned(), value));
        ApiRequest {
            method,
            path: format!("{}{suffix}", self.project_base),
            query,
            body,
            headers,
        }
    }

    async fn call(&self, request: ApiRequest) -> Result<ApiResponse, ToolError> {
        if self.project_id.trim().is_empty() {
            return Err(ToolError::new(
                "This conversation has no project, so FullRevenue AI cannot call the API.",
            ));
        }
        self.transport.send(request).await
    }

    async fn get(&self, suffix: &str, query: Vec<(String, String)>) -> Result<Value, ToolError> {
        let response = self
            .call(self.build(ApiMethod::Get, suffix, query, None))
            .await?;
        checked(response)
    }

    async fn post(&self, suffix: &str, body: Option<Value>) -> Result<Value, ToolError> {
        let response = self
            .call(self.build(ApiMethod::Post, suffix, Vec::new(), body))
            .await?;
        checked(response)
    }
}

/// The status check every tool call goes through. The API's own message reaches the model
/// unchanged, as the TypeScript's `FullRevenueApiError` does.
fn checked(response: ApiResponse) -> Result<Value, ToolError> {
    if (200..300).contains(&response.status) {
        Ok(response.body)
    } else {
        Err(ToolError::new(api_message(&response.body, response.status)))
    }
}

fn api_message(body: &Value, status: u16) -> String {
    match body {
        Value::Object(map) => map
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                map.get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("The FullRevenue API answered HTTP {status}.")),
        Value::String(text) if !text.trim().is_empty() => text.clone(),
        _ => format!("The FullRevenue API answered HTTP {status}."),
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl<T: ApiTransport + Send + Sync> ToolExecutor for HttpToolExecutor<T> {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> + Send {
        async move {
            let value = self.run(call).await?;
            Ok(compact_result(&value, MAX_TOOL_RESULT_CHARS))
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl<T: ApiTransport> ToolExecutor for HttpToolExecutor<T> {
    async fn execute(&self, call: &ToolCall) -> Result<Value, ToolError> {
        let value = self.run(call).await?;
        Ok(compact_result(&value, MAX_TOOL_RESULT_CHARS))
    }
}

impl<T: ApiTransport> HttpToolExecutor<T> {
    async fn run(&self, call: &ToolCall) -> Result<Value, ToolError> {
        let args = Args::parse(call)?;
        match call.name.as_str() {
            "get-metrics" => self.metrics(&args).await,
            "list-charts" => Ok(list_charts()),
            "get-chart" => self.chart(&args).await,
            "get-attribution-report" => self.attribution_report(&args).await,
            "get-benchmarks" => self.benchmarks(&args).await,
            "get-ads-overview" => self.ads_overview(&args).await,
            "list-customers" => self.list_customers(&args).await,
            "get-customer" => self.customer(&args).await,
            "list-events" => self.events(&args).await,
            "list-apps" => {
                self.get("/apps", vec![("limit".into(), "100".into())])
                    .await
            }
            "list-products" => self.list_products(&args).await,
            "list-entitlements" => {
                self.get(
                    "/entitlements",
                    vec![
                        ("limit".into(), "100".into()),
                        ("expand".into(), "items.product".into()),
                    ],
                )
                .await
            }
            "list-offerings" => {
                self.get(
                    "/offerings",
                    vec![
                        ("limit".into(), "100".into()),
                        ("expand".into(), "items.package.product".into()),
                    ],
                )
                .await
            }
            "list-audiences" => {
                self.get("/audiences", vec![("limit".into(), "100".into())])
                    .await
            }
            "list-experiments" => {
                self.get("/experiments", vec![("limit".into(), "100".into())])
                    .await
            }
            "get-experiment-results" => {
                let id = encode_path_segment(args.required_str("experiment_id")?);
                self.get(&format!("/experiments/{id}/results"), Vec::new())
                    .await
            }
            "get-project-health" => self.get("/setup_health", Vec::new()).await,
            "list-webhook-integrations" => {
                self.get(
                    "/integrations/webhooks",
                    vec![("limit".into(), "100".into())],
                )
                .await
            }
            "list-webhook-deliveries" => self.webhook_deliveries(&args).await,
            "get-import-status" => self.get("/import/status", Vec::new()).await,
            "list-exports" => self.get("/exports", Vec::new()).await,
            "get-export" => match args.optional_str("export_id")? {
                Some(id) => {
                    self.get(&format!("/exports/{}", encode_path_segment(id)), Vec::new())
                        .await
                }
                None => self.get("/export", Vec::new()).await,
            },
            "grant-customer-entitlement" => self.grant(&args).await,
            "revoke-customer-entitlement" => self.revoke(&args).await,
            "create-product" => self.create_product(&args).await,
            "attach-products-to-entitlement" => self.attach_to_entitlement(&args).await,
            "attach-products-to-package" => self.attach_to_package(&args).await,
            "set-current-offering" => self.set_current_offering(&args).await,
            "start-experiment" => self.experiment_action(&args, "start").await,
            "pause-experiment" => self.experiment_action(&args, "pause").await,
            "retry-webhook-delivery" => self.retry_delivery(&args).await,
            "replay-failed-webhook-deliveries" => self.replay_deliveries(&args).await,
            "import-products" => self.import_products(&args).await,
            other => Err(ToolError::new(format!(
                "No tool named \"{other}\" is available in this conversation."
            ))),
        }
    }

    async fn metrics(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let environment = args.optional_env("environment")?;
        // The zod shape rejects `days` out of range whether or not `metric` is present.
        let days = args.optional_int("days", 1, 366)?;
        match args.optional_str("metric")? {
            Some(metric) => {
                let metric = args.one_of("metric", metric, &METRICS)?;
                let mut query = vec![("metric".to_owned(), metric.to_owned())];
                if let Some(days) = days {
                    query.push(("days".to_owned(), days.to_string()));
                }
                push_opt(&mut query, "environment", environment);
                self.get("/metrics/history", query).await
            }
            None => {
                let mut query = Vec::new();
                push_opt(&mut query, "environment", environment);
                self.get("/metrics/overview", query).await
            }
        }
    }

    async fn chart(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let chart = args.required_str("chart")?;
        if fr_charts::catalog::chart_def(chart).is_none() {
            return Err(args.error("chart", "is not one of the project's charts"));
        }
        let segment = args.optional_str("segment")?;
        let mut query = Vec::new();
        push_opt(&mut query, "start_date", args.optional_str("start_date")?);
        push_opt(&mut query, "end_date", args.optional_str("end_date")?);
        push_opt(&mut query, "resolution", args.optional_str("resolution")?);
        push_opt(&mut query, "segment", segment);
        push_opt(&mut query, "filters", args.optional_str("filters")?);
        push_opt(&mut query, "selectors", args.optional_str("selectors")?);
        push_opt(&mut query, "environment", args.optional_env("environment")?);
        push_opt(&mut query, "currency", args.optional_str("currency")?);
        if segment.is_some() {
            query.push(("limit_num_segments".to_owned(), "6".to_owned()));
        }
        let body = self
            .get(&format!("/charts/{}", encode_path_segment(chart)), query)
            .await?;
        Ok(compact_chart(body, 60))
    }

    async fn attribution_report(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "group_by", args.optional_str("group_by")?);
        push_opt(
            &mut query,
            "media_source",
            args.optional_str("media_source")?,
        );
        push_opt(&mut query, "start_date", args.optional_str("start_date")?);
        push_opt(&mut query, "end_date", args.optional_str("end_date")?);
        let mut body = self.get("/attribution/report", query).await?;
        if let Value::Object(map) = &mut body
            && let Some(Value::Array(rows)) = map.get_mut("rows")
        {
            let total = rows.len();
            rows.truncate(30);
            map.insert("rows_total".to_owned(), Value::from(total));
        }
        Ok(body)
    }

    async fn benchmarks(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "category", args.optional_str("category")?);
        push_opt(&mut query, "platform", args.optional_str("platform")?);
        push_opt(&mut query, "country", args.optional_str("country")?);
        self.get("/benchmarks", query).await
    }

    async fn ads_overview(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "range", args.optional_str("range")?);
        push_opt(&mut query, "environment", args.optional_env("environment")?);
        push_opt(&mut query, "app_id", args.optional_str("app_id")?);
        self.get("/ads/overview", query).await
    }

    async fn list_customers(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "search", args.optional_str("search")?);
        query.push((
            "limit".to_owned(),
            args.optional_int("limit", 1, 100)?
                .unwrap_or(20)
                .to_string(),
        ));
        push_opt(
            &mut query,
            "starting_after",
            args.optional_str("starting_after")?,
        );
        self.get("/customers", query).await
    }

    async fn customer(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let id = encode_path_segment(args.required_str("customer_id")?);
        let base = format!("/customers/{id}");
        let customer = self
            .get(&base, vec![("expand".to_owned(), "attributes".to_owned())])
            .await?;
        let subscriptions = self
            .optional_customer_list(&format!("{base}/subscriptions"))
            .await?;
        let purchases = self
            .optional_customer_list(&format!("{base}/purchases"))
            .await?;
        let mut map = match customer {
            Value::Object(map) => map,
            other => {
                let mut map = Map::new();
                map.insert("customer".to_owned(), other);
                map
            }
        };
        map.insert("subscriptions".to_owned(), subscriptions);
        map.insert("purchases".to_owned(), purchases);
        Ok(Value::Object(map))
    }

    async fn optional_customer_list(&self, suffix: &str) -> Result<Value, ToolError> {
        let response = self
            .call(self.build(
                ApiMethod::Get,
                suffix,
                vec![("limit".to_owned(), "100".to_owned())],
                None,
            ))
            .await?;
        // A role without subscription access still gets the customer itself, as the TypeScript's
        // 403 catch does; every other failure is the tool's failure.
        if response.status == 403 {
            return Ok(json!({"error": api_message(&response.body, response.status)}));
        }
        let body = checked(response)?;
        Ok(body.get("items").cloned().unwrap_or(body))
    }

    async fn events(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "customer", args.optional_str("customer_id")?);
        for event_type in args.optional_string_array("types", 20)?.unwrap_or_default() {
            query.push(("type".to_owned(), event_type));
        }
        if args
            .optional_bool("include_paywall_events")?
            .unwrap_or(false)
        {
            query.push(("include_paywall_events".to_owned(), "true".to_owned()));
        }
        push_opt(&mut query, "environment", args.optional_env("environment")?);
        query.push((
            "limit".to_owned(),
            args.optional_int("limit", 1, 100)?
                .unwrap_or(20)
                .to_string(),
        ));
        push_opt(
            &mut query,
            "starting_after",
            args.optional_str("starting_after")?,
        );
        self.get("/events", query).await
    }

    async fn list_products(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let mut query = Vec::new();
        push_opt(&mut query, "app_id", args.optional_str("app_id")?);
        query.push((
            "limit".to_owned(),
            args.optional_int("limit", 1, 100)?
                .unwrap_or(100)
                .to_string(),
        ));
        push_opt(
            &mut query,
            "starting_after",
            args.optional_str("starting_after")?,
        );
        self.get("/products", query).await
    }

    async fn webhook_deliveries(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let id = encode_path_segment(args.required_str("webhook_id")?);
        let mut query = Vec::new();
        push_opt(&mut query, "status", args.optional_str("status")?);
        query.push((
            "limit".to_owned(),
            args.optional_int("limit", 1, 100)?
                .unwrap_or(20)
                .to_string(),
        ));
        push_opt(
            &mut query,
            "starting_after",
            args.optional_str("starting_after")?,
        );
        self.get(&format!("/webhooks/{id}/deliveries"), query).await
    }

    async fn grant(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let customer = encode_path_segment(args.required_str("customer_id")?);
        // Validate the date before any request, so a malformed call costs no round trip.
        let expires_at = to_epoch_ms(args.map.get("expires_at"), self.now)
            .map_err(|problem| args.error("expires_at", &problem))?;
        let entitlement = self
            .entitlement_id(args.required_str("entitlement_id")?)
            .await?;
        let suffix = format!("/customers/{customer}/actions/grant_entitlement");
        let body = json!({"entitlement_id": entitlement, "expires_at": expires_at});
        let response = self
            .call(self.build(ApiMethod::Post, &suffix, Vec::new(), Some(body.clone())))
            .await?;
        if response.status == 404
            && api_message(&response.body, response.status).starts_with("Customer")
        {
            self.post(
                "/customers",
                Some(json!({"id": args.required_str("customer_id")?})),
            )
            .await?;
            return self.post(&suffix, Some(body)).await;
        }
        checked(response)
    }

    async fn revoke(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let customer = encode_path_segment(args.required_str("customer_id")?);
        let entitlement = self
            .entitlement_id(args.required_str("entitlement_id")?)
            .await?;
        self.post(
            &format!("/customers/{customer}/actions/revoke_granted_entitlement"),
            Some(json!({"entitlement_id": entitlement})),
        )
        .await
    }

    async fn entitlement_id(&self, value: &str) -> Result<String, ToolError> {
        if value.starts_with("entl") {
            return Ok(value.to_owned());
        }
        let list = self
            .get(
                "/entitlements",
                vec![("limit".to_owned(), "100".to_owned())],
            )
            .await?;
        Ok(find_id(&list, value).unwrap_or_else(|| value.to_owned()))
    }

    async fn create_product(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        self.post("/products", Some(product_body(args)?)).await
    }

    async fn attach_to_entitlement(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let entitlement = self
            .entitlement_id(args.required_str("entitlement_id")?)
            .await?;
        let product_ids = args.required_string_array("product_ids", 1, 50)?;
        self.post(
            &format!(
                "/entitlements/{}/actions/attach_products",
                encode_path_segment(&entitlement)
            ),
            Some(json!({"product_ids": product_ids})),
        )
        .await
    }

    async fn attach_to_package(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let package = encode_path_segment(args.required_str("package_id")?);
        let eligibility = args
            .optional_str("eligibility_criteria")?
            .unwrap_or("all")
            .to_owned();
        let criteria = args.one_of(
            "eligibility_criteria",
            &eligibility,
            &["all", "google_sdk_lt_6", "google_sdk_ge_6"],
        )?;
        let products: Vec<Value> = args
            .required_string_array("product_ids", 1, 50)?
            .into_iter()
            .map(|product_id| json!({"product_id": product_id, "eligibility_criteria": criteria}))
            .collect();
        self.post(
            &format!("/packages/{package}/actions/attach_products"),
            Some(json!({"products": products})),
        )
        .await
    }

    async fn set_current_offering(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let value = args.required_str("offering_id")?;
        let offering = if value.starts_with("ofrng") {
            value.to_owned()
        } else {
            let list = self
                .get("/offerings", vec![("limit".to_owned(), "100".to_owned())])
                .await?;
            find_id(&list, value).ok_or_else(|| {
                args.error(
                    "offering_id",
                    &format!("does not match an offering id or lookup key (\"{value}\")"),
                )
            })?
        };
        self.post(
            &format!("/offerings/{}", encode_path_segment(&offering)),
            Some(json!({"is_current": true})),
        )
        .await
    }

    async fn experiment_action(&self, args: &Args<'_>, action: &str) -> Result<Value, ToolError> {
        let id = encode_path_segment(args.required_str("experiment_id")?);
        self.post(&format!("/experiments/{id}/actions/{action}"), None)
            .await
    }

    async fn retry_delivery(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let webhook = encode_path_segment(args.required_str("webhook_id")?);
        let delivery = encode_path_segment(args.required_str("delivery_id")?);
        self.post(
            &format!("/webhooks/{webhook}/deliveries/{delivery}/retry"),
            None,
        )
        .await
    }

    async fn replay_deliveries(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let webhook = encode_path_segment(args.required_str("webhook_id")?);
        let days = args.optional_int("days", 1, 30)?.unwrap_or(7);
        let since = self.now.timestamp_millis() - (days as i64) * 86_400_000;
        // Purchase and lifecycle failures first, then paywall ones: a webhook that takes paywall
        // events fails many impressions for every purchase, and they must not use up the 100.
        let mut failed: Vec<String> = Vec::new();
        for paywall_events in ["exclude", "only"] {
            let mut cursor: Option<String> = None;
            for _ in 0..5 {
                if failed.len() >= 100 {
                    break;
                }
                let mut query = vec![
                    ("status".to_owned(), "failed".to_owned()),
                    ("paywall_events".to_owned(), paywall_events.to_owned()),
                    ("limit".to_owned(), "100".to_owned()),
                ];
                push_opt(&mut query, "starting_after", cursor.as_deref());
                let body = self
                    .get(&format!("/webhooks/{webhook}/deliveries"), query)
                    .await?;
                let items = body
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let fresh: Vec<&Value> = items
                    .iter()
                    .filter(|item| {
                        item.get("created_at")
                            .and_then(Value::as_i64)
                            .is_some_and(|created| created >= since)
                    })
                    .collect();
                for item in &fresh {
                    if failed.len() >= 100 {
                        break;
                    }
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        failed.push(id.to_owned());
                    }
                }
                let has_next = body.get("next_page").is_some_and(|page| !page.is_null());
                if !has_next || fresh.len() < items.len() {
                    break;
                }
                cursor = items
                    .last()
                    .and_then(|item| item.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
        }
        let mut retried = Vec::with_capacity(failed.len());
        for delivery in &failed {
            self.post(
                &format!(
                    "/webhooks/{webhook}/deliveries/{}/retry",
                    encode_path_segment(delivery)
                ),
                None,
            )
            .await?;
            retried.push(delivery.clone());
        }
        Ok(json!({
            "object": "webhook_replay",
            "webhook_id": webhook,
            "retried": retried.len(),
            "delivery_ids": retried,
        }))
    }

    async fn import_products(&self, args: &Args<'_>) -> Result<Value, ToolError> {
        let products = args.required_array("products", 1, 50)?;
        let mut created = Vec::new();
        let mut failed = Vec::new();
        for product in products {
            let product_args = Args {
                tool: "import-products",
                map: product
                    .as_object()
                    .ok_or_else(|| args.error("products", "must be an array of product objects"))?,
            };
            let result = self
                .call(self.build(
                    ApiMethod::Post,
                    "/products",
                    Vec::new(),
                    Some(product_body(&product_args)?),
                ))
                .await;
            match result {
                Ok(response) if (200..300).contains(&response.status) => {
                    created.push(json!({
                        "id": response.body.get("id").cloned().unwrap_or(Value::Null),
                        "store_identifier": product_args.required_str("store_identifier")?,
                        "app_id": product_args.required_str("app_id")?,
                    }));
                }
                Ok(response) => failed.push(json!({
                    "store_identifier": product_args.optional_str("store_identifier")?.unwrap_or(""),
                    "app_id": product_args.optional_str("app_id")?.unwrap_or(""),
                    "error": api_message(&response.body, response.status),
                })),
                Err(error) => failed.push(json!({
                    "store_identifier": product_args.optional_str("store_identifier")?.unwrap_or(""),
                    "app_id": product_args.optional_str("app_id")?.unwrap_or(""),
                    "error": error.message,
                })),
            }
        }
        Ok(json!({
            "object": "products_imported",
            "created": created,
            "failed": failed,
        }))
    }
}

/// The body `create-product` and `import-products` send, matching the TypeScript's JSON.
fn product_body(args: &Args<'_>) -> Result<Value, ToolError> {
    let product_type = args.required_str("type")?;
    let product_type = args.one_of(
        "type",
        product_type,
        &[
            "subscription",
            "one_time",
            "consumable",
            "non_consumable",
            "non_renewing_subscription",
        ],
    )?;
    let mut body = Map::new();
    body.insert("app_id".to_owned(), json!(args.required_str("app_id")?));
    body.insert(
        "store_identifier".to_owned(),
        json!(args.required_str("store_identifier")?),
    );
    body.insert("type".to_owned(), json!(product_type));
    if let Some(name) = args.optional_str("display_name")? {
        body.insert("display_name".to_owned(), json!(name));
    }
    if let Some(duration) = args.optional_str("subscription_duration")? {
        body.insert("subscription".to_owned(), json!({"duration": duration}));
    }
    Ok(Value::Object(body))
}

/// Finds `id` or `lookup_key` in a v2 list body.
fn find_id(body: &Value, value: &str) -> Option<String> {
    body.get("items")?.as_array()?.iter().find_map(|item| {
        let id = item.get("id").and_then(Value::as_str)?;
        let lookup = item.get("lookup_key").and_then(Value::as_str);
        (id == value || lookup == Some(value)).then(|| id.to_owned())
    })
}

const METRICS: [&str; 6] = [
    "active_trials",
    "active_subscriptions",
    "mrr",
    "revenue",
    "new_customers",
    "active_users",
];

fn push_opt(query: &mut Vec<(String, String)>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        query.push((key.to_owned(), value.to_owned()));
    }
}

/// Milliseconds since epoch from a number, an ISO date or a duration such as `7d`.
fn to_epoch_ms(value: Option<&Value>, now: DateTime<Utc>) -> Result<i64, String> {
    let value = value.ok_or_else(|| "is required".to_owned())?;
    match value {
        Value::Number(number) => {
            let millis = number
                .as_i64()
                .ok_or_else(|| "must be a whole number of milliseconds".to_owned())?;
            Ok(if millis.abs() < 100_000_000_000 {
                millis * 1000
            } else {
                millis
            })
        }
        Value::String(text) => {
            let text = text.trim();
            if let Some(captures) = duration_pattern().captures(text) {
                let amount: i64 = captures[1]
                    .parse()
                    .map_err(|_| "has a duration that is too large".to_owned())?;
                let unit = captures[2].to_ascii_lowercase();
                return match unit.as_str() {
                    "h" => Ok((now + chrono::Duration::hours(amount)).timestamp_millis()),
                    "d" => Ok((now + chrono::Duration::days(amount)).timestamp_millis()),
                    "w" => Ok((now + chrono::Duration::weeks(amount)).timestamp_millis()),
                    "m" => add_months(now, amount),
                    "y" => add_months(now, amount * 12),
                    _ => Err(format!(
                        "cannot read \"{text}\" as a date. Use milliseconds, an ISO date or a duration such as 30d."
                    )),
                };
            }
            if text.chars().all(|ch| ch.is_ascii_digit()) && !text.is_empty() {
                let millis: i64 = text
                    .parse()
                    .map_err(|_| "is a number that is too large".to_owned())?;
                return to_epoch_ms(Some(&json!(millis)), now);
            }
            if let Ok(date) = DateTime::parse_from_rfc3339(text) {
                return Ok(date.timestamp_millis());
            }
            if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
                return Ok(date
                    .and_hms_opt(0, 0, 0)
                    .expect("midnight is a valid time")
                    .and_utc()
                    .timestamp_millis());
            }
            Err(format!(
                "cannot read \"{text}\" as a date. Use milliseconds, an ISO date or a duration such as 30d."
            ))
        }
        _ => Err("must be milliseconds, an ISO date or a duration such as 30d".to_owned()),
    }
}

fn add_months(now: DateTime<Utc>, months: i64) -> Result<i64, String> {
    let months =
        u32::try_from(months).map_err(|_| "cannot be a negative number of months".to_owned())?;
    now.checked_add_months(Months::new(months))
        .map(|date| date.timestamp_millis())
        .ok_or_else(|| "is too far in the future".to_owned())
}

fn duration_pattern() -> &'static regex::Regex {
    static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        regex::Regex::new(r"(?i)^(\d+)\s*(h|d|w|m|y)$").expect("the duration pattern compiles")
    })
}

/// The static chart catalog (`list-charts`), in declaration order.
fn list_charts() -> Value {
    let items: Vec<Value> = fr_charts::catalog::charts()
        .iter()
        .map(|chart| {
            json!({
                "name": chart.name,
                "display_name": chart.display_name,
                "group": chart.group.as_str(),
                "description": chart.description,
                "segments": chart.dims.iter().map(|dim| dim.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"object": "list", "items": items})
}

/// A chart answer cut to what a model needs: metadata, the summary and at most `max_rows` rows.
///
/// This is `compactChart` from `tools.ts`, so a cohort chart reads as one row per cohort and a
/// segmented chart as one row per date. The generic [`compact_result`] still runs afterwards.
fn compact_chart(body: Value, max_rows: usize) -> Value {
    let Value::Object(body) = body else {
        return body;
    };
    let measures: Vec<Value> = body
        .get("measures")
        .and_then(Value::as_array)
        .map(|measures| {
            measures
                .iter()
                .map(|measure| {
                    let name = measure
                        .get("display_name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let unit = measure.get("unit").and_then(Value::as_str).unwrap_or("");
                    json!(format!("{name} ({unit})"))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut base = Map::new();
    base.insert(
        "chart".to_owned(),
        body.get("display_name").cloned().unwrap_or(Value::Null),
    );
    for key in [
        "description",
        "resolution",
        "start_date",
        "end_date",
        "summary",
    ] {
        base.insert(
            key.to_owned(),
            body.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    base.insert(
        "currency".to_owned(),
        body.get("yaxis_currency").cloned().unwrap_or(Value::Null),
    );
    base.insert("measures".to_owned(), Value::Array(measures));

    let values = body
        .get("values")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let iso = |cohort: i64| {
        DateTime::<Utc>::from_timestamp(cohort, 0)
            .map(|date| date.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| cohort.to_string())
    };

    if let Some(periods) = body.get("periods").and_then(Value::as_array) {
        let mut rows: Vec<Map<String, Value>> = Vec::new();
        for value in &values {
            let cohort = value.get("cohort").and_then(Value::as_i64).unwrap_or(0);
            let index = value.get("period").and_then(Value::as_u64).unwrap_or(0) as usize;
            let label = periods
                .get(index)
                .and_then(|period| period.get("display_name"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("period {index}"));
            let row = row_for(&mut rows, cohort, "cohort", &iso);
            row.insert(label, value.get("value").cloned().unwrap_or(Value::Null));
        }
        base.insert("rows".to_owned(), Value::Array(last_rows(rows, max_rows)));
        return Value::Object(base);
    }

    if let Some(segments) = body.get("segments").and_then(Value::as_array) {
        let mut rows: Vec<Map<String, Value>> = Vec::new();
        for value in &values {
            if value.get("measure").and_then(Value::as_i64).unwrap_or(0) != 0 {
                continue;
            }
            let cohort = value.get("cohort").and_then(Value::as_i64).unwrap_or(0);
            let index = value.get("segment").and_then(Value::as_u64).unwrap_or(0) as usize;
            let label = segments
                .get(index)
                .and_then(|segment| segment.get("display_name"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("segment {index}"));
            let row = row_for(&mut rows, cohort, "date", &iso);
            row.insert(label, value.get("value").cloned().unwrap_or(Value::Null));
        }
        base.insert(
            "segmented_by".to_owned(),
            Value::Array(
                segments
                    .iter()
                    .map(|segment| {
                        json!(
                            segment
                                .get("display_name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                        )
                    })
                    .collect(),
            ),
        );
        base.insert("rows".to_owned(), Value::Array(last_rows(rows, max_rows)));
        return Value::Object(base);
    }

    let measure_names: Vec<String> = body
        .get("measures")
        .and_then(Value::as_array)
        .map(|measures| {
            measures
                .iter()
                .map(|measure| {
                    measure
                        .get("display_name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned()
                })
                .collect()
        })
        .unwrap_or_default();
    let mut rows: Vec<Map<String, Value>> = Vec::new();
    for value in &values {
        let cohort = value.get("cohort").and_then(Value::as_i64).unwrap_or(0);
        let index = value.get("measure").and_then(Value::as_u64).unwrap_or(0) as usize;
        let label = measure_names
            .get(index)
            .cloned()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("measure {}", value.get("measure").unwrap_or(&Value::Null)));
        let row = row_for(&mut rows, cohort, "date", &iso);
        row.insert(label, value.get("value").cloned().unwrap_or(Value::Null));
        if value.get("incomplete").and_then(Value::as_bool) == Some(true) {
            row.insert("incomplete".to_owned(), Value::Bool(true));
        }
    }
    base.insert("rows".to_owned(), Value::Array(last_rows(rows, max_rows)));
    Value::Object(base)
}

fn row_for<'a>(
    rows: &'a mut Vec<Map<String, Value>>,
    cohort: i64,
    date_key: &str,
    iso: &impl Fn(i64) -> String,
) -> &'a mut Map<String, Value> {
    if let Some(index) = rows
        .iter()
        .position(|row| row.get("__cohort").and_then(Value::as_i64) == Some(cohort))
    {
        return &mut rows[index];
    }
    let mut row = Map::new();
    row.insert("__cohort".to_owned(), Value::from(cohort));
    row.insert(date_key.to_owned(), Value::String(iso(cohort)));
    rows.push(row);
    rows.last_mut().expect("a row was just pushed")
}

fn last_rows(rows: Vec<Map<String, Value>>, max_rows: usize) -> Vec<Value> {
    let skip = rows.len().saturating_sub(max_rows);
    rows.into_iter()
        .skip(skip)
        .map(|mut row| {
            row.remove("__cohort");
            Value::Object(row)
        })
        .collect()
}

/// The arguments of one call, with the same range and type checks the TypeScript's zod shape does.
struct Args<'a> {
    tool: &'a str,
    map: &'a Map<String, Value>,
}

impl<'a> Args<'a> {
    fn parse(call: &'a ToolCall) -> Result<Self, ToolError> {
        let Value::Object(map) = &call.input else {
            return Err(ToolError::new(format!(
                "{}: the arguments must be a JSON object.",
                call.name
            )));
        };
        Ok(Self {
            tool: &call.name,
            map,
        })
    }

    fn error(&self, param: &str, problem: &str) -> ToolError {
        ToolError::new(format!("{}: \"{param}\" {problem}.", self.tool))
    }

    fn required_str(&self, name: &str) -> Result<&'a str, ToolError> {
        match self.map.get(name) {
            Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim()),
            Some(Value::String(_)) => Err(self.error(name, "must not be empty")),
            Some(_) => Err(self.error(name, "must be a string")),
            None => Err(self.error(name, "is required")),
        }
    }

    fn optional_str(&self, name: &str) -> Result<Option<&'a str>, ToolError> {
        match self.map.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) if value.trim().is_empty() => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.trim())),
            Some(_) => Err(self.error(name, "must be a string")),
        }
    }

    fn optional_env(&self, name: &str) -> Result<Option<&'a str>, ToolError> {
        let value = self.optional_str(name)?;
        value
            .map(|value| self.one_of(name, value, &["production", "sandbox"]))
            .transpose()
    }

    fn optional_bool(&self, name: &str) -> Result<Option<bool>, ToolError> {
        match self.map.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(self.error(name, "must be true or false")),
        }
    }

    fn optional_int(&self, name: &str, min: u64, max: u64) -> Result<Option<u64>, ToolError> {
        match self.map.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(number)) => match number.as_u64() {
                Some(value) if (min..=max).contains(&value) => Ok(Some(value)),
                Some(_) => Err(self.error(name, &format!("must be between {min} and {max}"))),
                None => Err(self.error(name, "must be a whole number")),
            },
            Some(_) => Err(self.error(name, "must be a whole number")),
        }
    }

    fn required_array(
        &self,
        name: &str,
        min: usize,
        max: usize,
    ) -> Result<Vec<&'a Value>, ToolError> {
        let items = match self.map.get(name) {
            Some(Value::Array(items)) => items,
            None => return Err(self.error(name, "is required")),
            Some(_) => return Err(self.error(name, "must be an array")),
        };
        if items.len() < min || items.len() > max {
            return Err(self.error(name, &format!("must have {min} to {max} items")));
        }
        Ok(items.iter().collect())
    }

    fn required_string_array(
        &self,
        name: &str,
        min: usize,
        max: usize,
    ) -> Result<Vec<String>, ToolError> {
        self.required_array(name, min, max)?
            .into_iter()
            .map(|item| {
                item.as_str()
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| value.trim().to_owned())
                    .ok_or_else(|| self.error(name, "must contain non-empty strings"))
            })
            .collect()
    }

    fn optional_string_array(
        &self,
        name: &str,
        max: usize,
    ) -> Result<Option<Vec<String>>, ToolError> {
        match self.map.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(items)) => {
                if items.len() > max {
                    return Err(self.error(name, &format!("must have at most {max} items")));
                }
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|value| !value.trim().is_empty())
                            .map(|value| value.trim().to_owned())
                            .ok_or_else(|| self.error(name, "must contain non-empty strings"))
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some)
            }
            Some(_) => Err(self.error(name, "must be an array of strings")),
        }
    }

    fn one_of<'b>(
        &self,
        name: &str,
        value: &'b str,
        allowed: &[&str],
    ) -> Result<&'b str, ToolError> {
        if allowed.contains(&value) {
            Ok(value)
        } else {
            Err(self.error(name, &format!("must be one of {}", allowed.join(", "))))
        }
    }
}

// ---- Native transport -----------------------------------------------------------------------

#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
pub use self::native_transport::ReqwestApiTransport;

#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
mod native_transport {
    use std::time::Duration;

    use reqwest::header::{HeaderName, HeaderValue};

    use super::{
        ApiMethod, ApiRequest, ApiResponse, ApiTransport, CONNECT_TIMEOUT_SECS, ToolError,
        USER_AGENT,
    };

    /// The host adapter: `reqwest` with rustls, no redirects, a bounded timeout and no key in a log.
    #[derive(Debug, Clone)]
    pub struct ReqwestApiTransport {
        base_url: String,
        client: reqwest::Client,
    }

    impl ReqwestApiTransport {
        /// A client for `base_url`; the URL may carry a path prefix but not a query or fragment.
        pub fn new(base_url: impl AsRef<str>) -> Result<Self, ToolError> {
            let base_url = super::normalize_base_url(base_url.as_ref())?;
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .timeout(Duration::from_secs(super::REQUEST_TIMEOUT_SECS))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
                .build()
                .map_err(|error| {
                    ToolError::new(format!("could not build the HTTP client: {error}"))
                })?;
            Ok(Self { base_url, client })
        }

        /// `FULLREVENUE_API_URL`, defaulting to [`super::DEFAULT_API_URL`].
        pub fn from_env() -> Result<Self, ToolError> {
            let base_url = std::env::var("FULLREVENUE_API_URL")
                .unwrap_or_else(|_| super::DEFAULT_API_URL.to_owned());
            Self::new(base_url)
        }

        pub fn base_url(&self) -> &str {
            &self.base_url
        }
    }

    #[allow(clippy::manual_async_fn)]
    impl ApiTransport for ReqwestApiTransport {
        fn send(
            &self,
            request: ApiRequest,
        ) -> impl std::future::Future<Output = Result<ApiResponse, ToolError>> + Send {
            let client = self.client.clone();
            let base_url = self.base_url.clone();
            async move {
                let mut url = reqwest::Url::parse(&format!("{base_url}{}", request.path)).map_err(
                    |error| ToolError::new(format!("could not build the API URL: {error}")),
                )?;
                {
                    let mut pairs = url.query_pairs_mut();
                    for (key, value) in &request.query {
                        pairs.append_pair(key, value);
                    }
                }
                let mut builder = match request.method {
                    ApiMethod::Get => client.get(url),
                    ApiMethod::Post => client.post(url),
                };
                for (name, value) in &request.headers {
                    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                        ToolError::new("the API request has an invalid header name")
                    })?;
                    let value = HeaderValue::from_str(value).map_err(|_| {
                        ToolError::new(format!("the API request has an invalid {name} header"))
                    })?;
                    builder = builder.header(name, value);
                }
                if let Some(body) = &request.body {
                    let bytes = serde_json::to_vec(body).map_err(|error| {
                        ToolError::new(format!("could not encode the request body: {error}"))
                    })?;
                    builder = builder.body(bytes);
                }
                let response = builder.send().await.map_err(|error| {
                    if error.is_timeout() {
                        ToolError::new("The FullRevenue API did not answer in time. Try again.")
                    } else {
                        ToolError::new(format!(
                            "Could not reach the FullRevenue API at {base_url}. Try again."
                        ))
                    }
                })?;
                let status = response.status().as_u16();
                let text = response.text().await.map_err(|error| {
                    ToolError::new(format!(
                        "Could not read the FullRevenue API's answer: {error}"
                    ))
                })?;
                super::parse_response_text(status, &text)
            }
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
impl HttpToolExecutor<ReqwestApiTransport> {
    /// The self-host runtime: API URL and auth from the environment, the current clock.
    pub fn from_env(project_id: impl Into<String>) -> Result<Self, ToolError> {
        Self::from_env_at(project_id, Utc::now())
    }

    /// The same, with an explicit clock (tests and a deterministic server).
    pub fn from_env_at(
        project_id: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, ToolError> {
        let auth = ApiAuth::from_env().ok_or_else(|| {
            ToolError::new(
                "FullRevenue AI has no API credential: set FULLREVENUE_API_KEY or \
                 FULLREVENUE_SESSION_COOKIE.",
            )
        })?;
        Ok(Self::new(
            ReqwestApiTransport::from_env()?,
            project_id,
            auth,
            now,
        ))
    }
}

// ---- Worker transport -----------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
pub use self::worker_transport::WorkerFetchApiTransport;

#[cfg(target_arch = "wasm32")]
mod worker_transport {
    use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

    use super::{ApiMethod, ApiRequest, ApiResponse, ApiTransport, ToolError};

    /// The Worker adapter: `worker::Fetch`, the same seam the model transport uses.
    ///
    /// The returned future is deliberately not `Send`: `Fetch::send` is a JavaScript promise.
    /// The Durable Object runs the turn in one task, so the turn loop does not need `Send`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct WorkerFetchApiTransport {
        base_url: String,
    }

    impl WorkerFetchApiTransport {
        pub fn new(base_url: impl AsRef<str>) -> Result<Self, ToolError> {
            Ok(Self {
                base_url: super::normalize_base_url(base_url.as_ref())?,
            })
        }

        pub fn from_env() -> Result<Self, ToolError> {
            let base_url = std::env::var("FULLREVENUE_API_URL")
                .unwrap_or_else(|_| super::DEFAULT_API_URL.to_owned());
            Self::new(base_url)
        }

        pub fn base_url(&self) -> &str {
            &self.base_url
        }
    }

    #[allow(clippy::manual_async_fn)]
    impl ApiTransport for WorkerFetchApiTransport {
        fn send(
            &self,
            request: ApiRequest,
        ) -> impl std::future::Future<Output = Result<ApiResponse, ToolError>> {
            let mut url = format!("{}{}", self.base_url, request.path);
            if !request.query.is_empty() {
                let query: Vec<String> = request
                    .query
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "{}={}",
                            super::encode_path_segment(key),
                            super::encode_path_segment(value)
                        )
                    })
                    .collect();
                url.push('?');
                url.push_str(&query.join("&"));
            }
            async move {
                let mut init = RequestInit::new();
                init.with_method(match request.method {
                    ApiMethod::Get => Method::Get,
                    ApiMethod::Post => Method::Post,
                });
                init.with_redirect(RequestRedirect::Manual);
                let headers = Headers::new();
                for (name, value) in &request.headers {
                    headers.set(name, value).map_err(|_| {
                        ToolError::new(format!("the API request has an invalid {name} header"))
                    })?;
                }
                init.with_headers(headers);
                if let Some(body) = &request.body {
                    let text = serde_json::to_string(body).map_err(|error| {
                        ToolError::new(format!("could not encode the request body: {error}"))
                    })?;
                    init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(&text)));
                }
                let request = Request::new_with_init(&url, &init).map_err(|error| {
                    ToolError::new(format!("could not build the API request: {error}"))
                })?;
                let mut response = Fetch::Request(request).send().await.map_err(|error| {
                    ToolError::new(format!(
                        "Could not reach the FullRevenue API: {error}. Try again."
                    ))
                })?;
                let status = response.status_code();
                let text = response.text().await.map_err(|error| {
                    ToolError::new(format!(
                        "Could not read the FullRevenue API's answer: {error}"
                    ))
                })?;
                super::parse_response_text(status, &text)
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl HttpToolExecutor<WorkerFetchApiTransport> {
    pub fn from_env(project_id: impl Into<String>) -> Result<Self, ToolError> {
        Self::from_env_at(project_id, Utc::now())
    }

    pub fn from_env_at(
        project_id: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, ToolError> {
        let auth = ApiAuth::from_env().ok_or_else(|| {
            ToolError::new(
                "FullRevenue AI has no API credential: set FULLREVENUE_API_KEY or \
                 FULLREVENUE_SESSION_COOKIE.",
            )
        })?;
        Ok(Self::new(
            WorkerFetchApiTransport::from_env()?,
            project_id,
            auth,
            now,
        ))
    }
}

/// Both HTTP adapters agree on what a body means: a 2xx must be JSON, a non-2xx keeps its JSON
/// error object (or its text) so the executor can show the API's own message.
#[cfg(any(target_arch = "wasm32", feature = "native-http"))]
fn parse_response_text(status: u16, text: &str) -> Result<ApiResponse, ToolError> {
    let trimmed = text.trim();
    if (200..300).contains(&status) {
        if trimmed.is_empty() {
            return Ok(ApiResponse {
                status,
                body: Value::Null,
            });
        }
        let body = serde_json::from_str(trimmed).map_err(|error| {
            ToolError::new(format!(
                "The FullRevenue API answered {status} with a body that is not JSON: {error}"
            ))
        })?;
        return Ok(ApiResponse { status, body });
    }
    let body = if trimmed.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(trimmed).unwrap_or_else(|_| Value::String(trimmed.to_owned()))
    };
    Ok(ApiResponse { status, body })
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    use chrono::TimeZone;
    use futures::executor::block_on;
    use serde_json::json;

    use super::*;
    use crate::caps::AssistantCaps;
    use crate::history::ChatMessage;
    use crate::providers::{AssistantModel, Provider};
    use crate::transport::ScriptedTransport;
    use crate::turn::{
        Approval, ApprovalDecision, NotCancelled, TurnContext, TurnInput, TurnStatus, run_turn,
    };

    const NOW: i64 = 1_700_000_000_000;

    #[derive(Default)]
    struct FakeApi {
        answers: Mutex<HashMap<String, VecDeque<ApiResponse>>>,
        calls: Mutex<Vec<ApiRequest>>,
    }

    impl FakeApi {
        fn new() -> Self {
            Self::default()
        }

        fn on(mut self, method: ApiMethod, path: &str, body: Value) -> Self {
            self.answer(method, path, 200, body);
            self
        }

        fn on_status(mut self, method: ApiMethod, path: &str, status: u16, body: Value) -> Self {
            self.answer(method, path, status, body);
            self
        }

        fn answer(&mut self, method: ApiMethod, path: &str, status: u16, body: Value) {
            self.answers
                .get_mut()
                .expect("the fake lock is not poisoned")
                .entry(key(method, path))
                .or_default()
                .push_back(ApiResponse { status, body });
        }

        fn calls(&self) -> Vec<ApiRequest> {
            self.calls
                .lock()
                .expect("the fake lock is not poisoned")
                .clone()
        }
    }

    fn key(method: ApiMethod, path: &str) -> String {
        format!("{} {path}", method.as_str())
    }

    #[allow(clippy::manual_async_fn)]
    impl ApiTransport for FakeApi {
        fn send(
            &self,
            request: ApiRequest,
        ) -> impl std::future::Future<Output = Result<ApiResponse, ToolError>> {
            self.calls
                .lock()
                .expect("the fake lock is not poisoned")
                .push(request.clone());
            let answer = self
                .answers
                .lock()
                .expect("the fake lock is not poisoned")
                .get_mut(&key(request.method, &request.path))
                .and_then(VecDeque::pop_front);
            async move {
                Ok(answer.unwrap_or_else(|| ApiResponse {
                    status: 404,
                    body: json!({"type":"resource_missing","message":"No fake answer for this request."}),
                }))
            }
        }
    }

    fn now() -> DateTime<Utc> {
        Utc.timestamp_millis_opt(NOW).unwrap()
    }

    fn executor(api: Arc<FakeApi>) -> HttpToolExecutor<Arc<FakeApi>> {
        HttpToolExecutor::new(
            api,
            "proj_1",
            ApiAuth::Bearer("sk_test_secret".to_owned()),
            now(),
        )
    }

    fn run_tool(api: Arc<FakeApi>, name: &str, input: Value) -> Result<Value, ToolError> {
        let executor = executor(api);
        block_on(executor.execute(&ToolCall::new("call_1", name, input)))
    }

    #[test]
    fn the_catalog_has_reads_and_writes_with_unique_names() {
        let tools = api_tools();
        assert_eq!(
            tools.len(),
            33,
            "{:?}",
            tools.iter().map(|t| &t.name).collect::<Vec<_>>()
        );
        let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), tools.len());
        let writes: Vec<&str> = tools
            .iter()
            .filter(|tool| tool.write)
            .map(|tool| tool.name.as_str())
            .collect();
        for expected in [
            "grant-customer-entitlement",
            "revoke-customer-entitlement",
            "create-product",
            "attach-products-to-entitlement",
            "attach-products-to-package",
            "set-current-offering",
            "start-experiment",
            "pause-experiment",
            "retry-webhook-delivery",
            "replay-failed-webhook-deliveries",
            "import-products",
        ] {
            assert!(writes.contains(&expected), "{expected}");
        }
        assert_eq!(writes.len(), 11);
        // Every read is read-only and every write asks first.
        assert_eq!(tools.iter().filter(|tool| !tool.write).count(), 22);
        let grant = tools
            .iter()
            .find(|tool| tool.name == "grant-customer-entitlement")
            .unwrap();
        assert_eq!(grant.input_schema["required"][0], "customer_id");
    }

    #[test]
    fn list_charts_is_static_and_uses_the_real_catalog() {
        let api = Arc::new(FakeApi::new());
        let value = run_tool(api.clone(), "list-charts", json!({})).unwrap();
        assert_eq!(value["object"], "list");
        let items = value["items"].as_array().unwrap();
        assert!(!items.is_empty());
        assert!(items.len() <= fr_charts::catalog::charts().len());
        assert!(items.iter().any(|item| item["name"] == "mrr"));
        // The catalog is large enough that compaction cuts the tail and says how many were left.
        if items.len() < fr_charts::catalog::charts().len() {
            assert_eq!(
                items.last().unwrap()["omitted"],
                fr_charts::catalog::charts().len() - (items.len() - 1)
            );
        }
        // A chart list never needed a network round trip.
        assert!(api.calls().is_empty());
    }

    #[test]
    fn metrics_overview_and_history_build_the_expected_queries() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/metrics/overview",
                    json!({"mrr": 42}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/metrics/history",
                    json!({"values": []}),
                ),
        );
        let overview = run_tool(
            api.clone(),
            "get-metrics",
            json!({"environment": "sandbox"}),
        )
        .unwrap();
        assert_eq!(overview["mrr"], 42);
        let history = run_tool(
            api.clone(),
            "get-metrics",
            json!({"metric": "mrr", "days": 7, "environment": "production"}),
        )
        .unwrap();
        assert_eq!(history["values"], json!([]));
        let calls = api.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].path, "/v2/projects/proj_1/metrics/overview");
        assert_eq!(
            calls[0].query,
            vec![("environment".into(), "sandbox".into())]
        );
        assert_eq!(calls[1].path, "/v2/projects/proj_1/metrics/history");
        assert_eq!(
            calls[1].query,
            vec![
                ("metric".into(), "mrr".into()),
                ("days".into(), "7".into()),
                ("environment".into(), "production".into())
            ]
        );
        assert_eq!(calls[0].method, ApiMethod::Get);
        assert!(calls[0].body.is_none());
        assert!(
            calls[0].headers.iter().any(|(name, value)| {
                name == "authorization" && value == "Bearer sk_test_secret"
            })
        );
    }

    #[test]
    fn get_chart_passes_the_type_script_query_and_compacts_the_rows() {
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Get,
            "/v2/projects/proj_1/charts/mrr",
            json!({
                "display_name": "MRR",
                "description": "Monthly recurring revenue",
                "resolution": "day",
                "start_date": "2026-01-01",
                "end_date": "2026-01-31",
                "yaxis_currency": "USD",
                "summary": {"total": 10},
                "measures": [{"display_name": "MRR", "unit": "$"}],
                "values": (0..80).map(|i| json!({"cohort": 1_700_000_000 + i, "measure": 0, "value": i})).collect::<Vec<_>>(),
            }),
        ));
        let value = run_tool(
            api.clone(),
            "get-chart",
            json!({
                "chart": "mrr",
                "start_date": "2026-01-01",
                "end_date": "2026-01-31",
                "segment": "country",
                "currency": "EUR"
            }),
        )
        .unwrap();
        assert_eq!(value["chart"], "MRR");
        assert_eq!(value["measures"][0], "MRR ($)");
        assert_eq!(value["rows"].as_array().unwrap().len(), 60);
        let call = &api.calls()[0];
        assert_eq!(call.path, "/v2/projects/proj_1/charts/mrr");
        assert!(
            call.query
                .contains(&("start_date".into(), "2026-01-01".into()))
        );
        assert!(call.query.contains(&("segment".into(), "country".into())));
        assert!(
            call.query
                .contains(&("limit_num_segments".into(), "6".into()))
        );
        assert!(call.query.contains(&("currency".into(), "EUR".into())));
    }

    #[test]
    fn attribution_benchmarks_and_ads_read_their_routes() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/attribution/report",
                    json!({"rows": (0..40).map(|i| json!({"campaign": format!("c{i}")})).collect::<Vec<_>>()}),
                )
                .on(ApiMethod::Get, "/v2/projects/proj_1/benchmarks", json!({"object": "benchmarks"}))
                .on(ApiMethod::Get, "/v2/projects/proj_1/ads/overview", json!({"object": "ads_overview"})),
        );
        let report = run_tool(
            api.clone(),
            "get-attribution-report",
            json!({"group_by": "media_source", "media_source": "Apple Search Ads"}),
        )
        .unwrap();
        assert_eq!(report["rows"].as_array().unwrap().len(), 30);
        assert_eq!(report["rows_total"], 40);
        run_tool(
            api.clone(),
            "get-benchmarks",
            json!({"category": "health_fitness", "platform": "ios", "country": "US"}),
        )
        .unwrap();
        run_tool(
            api.clone(),
            "get-ads-overview",
            json!({"range": "90d", "app_id": "app_1"}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(calls[0].path, "/v2/projects/proj_1/attribution/report");
        assert!(
            calls[0]
                .query
                .contains(&("group_by".into(), "media_source".into()))
        );
        assert_eq!(calls[1].path, "/v2/projects/proj_1/benchmarks");
        assert!(calls[1].query.contains(&("country".into(), "US".into())));
        assert_eq!(calls[2].path, "/v2/projects/proj_1/ads/overview");
        assert!(calls[2].query.contains(&("range".into(), "90d".into())));
        assert!(calls[2].query.contains(&("app_id".into(), "app_1".into())));
    }

    #[test]
    fn customers_search_and_detail_expand_the_relations() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers",
                    json!({"items": [{"id": "alice"}]}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice",
                    json!({"id": "alice", "attributes": {}}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice/subscriptions",
                    json!({"items": [{"id": "sub_1"}]}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice/purchases",
                    json!({"items": [{"id": "pur_1"}]}),
                ),
        );
        let list = run_tool(
            api.clone(),
            "list-customers",
            json!({"search": "alice@example.com", "limit": 5}),
        )
        .unwrap();
        assert_eq!(list["items"][0]["id"], "alice");
        let customer =
            run_tool(api.clone(), "get-customer", json!({"customer_id": "alice"})).unwrap();
        assert_eq!(customer["id"], "alice");
        assert_eq!(customer["subscriptions"][0]["id"], "sub_1");
        assert_eq!(customer["purchases"][0]["id"], "pur_1");
        let calls = api.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls[0].query[0],
            ("search".into(), "alice@example.com".into())
        );
        assert!(calls[0].query.contains(&("limit".into(), "5".into())));
        assert!(
            calls[1]
                .query
                .contains(&("expand".into(), "attributes".into()))
        );
        assert!(calls[2].query.contains(&("limit".into(), "100".into())));
    }

    #[test]
    fn a_forbidden_relation_is_reported_inside_the_customer() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice",
                    json!({"id": "alice"}),
                )
                .on_status(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice/subscriptions",
                    403,
                    json!({"type":"authorization_error","message":"Your role cannot read subscriptions."}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/customers/alice/purchases",
                    json!({"items": []}),
                ),
        );
        let customer = run_tool(api, "get-customer", json!({"customer_id": "alice"})).unwrap();
        assert_eq!(
            customer["subscriptions"]["error"],
            "Your role cannot read subscriptions."
        );
        assert_eq!(customer["purchases"], json!([]));
    }

    #[test]
    fn events_use_repeated_type_parameters_and_the_customer_query_name() {
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Get,
            "/v2/projects/proj_1/events",
            json!({"items": []}),
        ));
        run_tool(
            api.clone(),
            "list-events",
            json!({
                "customer_id": "alice",
                "types": ["CANCELLATION", "EXPIRATION"],
                "include_paywall_events": true,
                "limit": 50
            }),
        )
        .unwrap();
        let call = &api.calls()[0];
        assert_eq!(call.path, "/v2/projects/proj_1/events");
        assert!(call.query.contains(&("customer".into(), "alice".into())));
        assert_eq!(
            call.query
                .iter()
                .filter(|(key, _)| key == "type")
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            vec!["CANCELLATION", "EXPIRATION"]
        );
        assert!(
            call.query
                .contains(&("include_paywall_events".into(), "true".into()))
        );
        assert!(call.query.contains(&("limit".into(), "50".into())));
    }

    #[test]
    fn catalog_and_experiment_reads_build_their_queries() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/apps",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/products",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/entitlements",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/offerings",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/audiences",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/experiments",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/experiments/exp_1/results",
                    json!({"variants": []}),
                ),
        );
        for tool in [
            "list-apps",
            "list-entitlements",
            "list-offerings",
            "list-audiences",
            "list-experiments",
        ] {
            run_tool(api.clone(), tool, json!({})).unwrap();
        }
        run_tool(api.clone(), "list-products", json!({"app_id": "app_1"})).unwrap();
        run_tool(
            api.clone(),
            "get-experiment-results",
            json!({"experiment_id": "exp_1"}),
        )
        .unwrap();
        let calls = api.calls();
        let paths: Vec<&str> = calls.iter().map(|call| call.path.as_str()).collect();
        assert!(paths.contains(&"/v2/projects/proj_1/apps"));
        assert!(paths.contains(&"/v2/projects/proj_1/entitlements"));
        assert!(paths.contains(&"/v2/projects/proj_1/offerings"));
        assert!(paths.contains(&"/v2/projects/proj_1/experiments/exp_1/results"));
        let entitlements = calls
            .iter()
            .find(|call| call.path.ends_with("/entitlements"))
            .unwrap();
        assert!(
            entitlements
                .query
                .contains(&("expand".into(), "items.product".into()))
        );
        let offerings = calls
            .iter()
            .find(|call| call.path.ends_with("/offerings"))
            .unwrap();
        assert!(
            offerings
                .query
                .contains(&("expand".into(), "items.package.product".into()))
        );
        let products = calls
            .iter()
            .find(|call| call.path.ends_with("/products"))
            .unwrap();
        assert!(products.query.contains(&("app_id".into(), "app_1".into())));
    }

    #[test]
    fn health_webhooks_imports_and_exports_read_their_routes() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/setup_health",
                    json!({"apps": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/integrations/webhooks",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/webhooks/wh_1/deliveries",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/import/status",
                    json!({"object": "import_status"}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/exports",
                    json!({"items": []}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/export",
                    json!({"id": "exp_latest"}),
                )
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/exports/exp_1",
                    json!({"id": "exp_1"}),
                ),
        );
        run_tool(api.clone(), "get-project-health", json!({})).unwrap();
        run_tool(api.clone(), "list-webhook-integrations", json!({})).unwrap();
        run_tool(
            api.clone(),
            "list-webhook-deliveries",
            json!({"webhook_id": "wh_1", "status": "failed"}),
        )
        .unwrap();
        run_tool(api.clone(), "get-import-status", json!({})).unwrap();
        run_tool(api.clone(), "list-exports", json!({})).unwrap();
        assert_eq!(
            run_tool(api.clone(), "get-export", json!({})).unwrap()["id"],
            "exp_latest"
        );
        assert_eq!(
            run_tool(api.clone(), "get-export", json!({"export_id": "exp_1"})).unwrap()["id"],
            "exp_1"
        );
        let calls = api.calls();
        assert!(
            calls
                .iter()
                .any(|call| call.path == "/v2/projects/proj_1/setup_health")
        );
        assert!(
            calls
                .iter()
                .any(|call| call.path == "/v2/projects/proj_1/import/status")
        );
        let deliveries = calls
            .iter()
            .find(|call| call.path.ends_with("/wh_1/deliveries"))
            .unwrap();
        assert!(
            deliveries
                .query
                .contains(&("status".into(), "failed".into()))
        );
        assert!(deliveries.query.contains(&("limit".into(), "20".into())));
    }

    #[test]
    fn grant_resolves_a_lookup_key_and_sends_the_exact_body() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/entitlements",
                    json!({"items": [{"id": "entl_pro", "lookup_key": "pro"}]}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers/alice/actions/grant_entitlement",
                    json!({"entitlements": {"active": ["pro"]}}),
                ),
        );
        run_tool(
            api.clone(),
            "grant-customer-entitlement",
            json!({"customer_id": "alice", "entitlement_id": "pro", "expires_at": "7d"}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].path, "/v2/projects/proj_1/entitlements");
        assert_eq!(calls[1].method, ApiMethod::Post);
        assert_eq!(
            calls[1].body,
            Some(json!({
                "entitlement_id": "entl_pro",
                "expires_at": NOW + 7 * 86_400_000i64
            }))
        );
        assert!(
            calls[1]
                .headers
                .iter()
                .any(|(name, _)| name == "content-type")
        );
    }

    #[test]
    fn grant_creates_a_missing_customer_and_retries_once() {
        let api = Arc::new(
            FakeApi::new()
                .on_status(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers/new/actions/grant_entitlement",
                    404,
                    json!({"type":"resource_missing","message":"Customer new not found."}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers",
                    json!({"id": "new"}),
                )
                // The first answer is used once; the retry needs a second successful answer.
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers/new/actions/grant_entitlement",
                    json!({"entitlements": {"active": ["pro"]}}),
                ),
        );
        run_tool(
            api.clone(),
            "grant-customer-entitlement",
            json!({"customer_id": "new", "entitlement_id": "entl_pro", "expires_at": 1_700_000_000i64}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].path, "/v2/projects/proj_1/customers");
        assert_eq!(calls[1].body, Some(json!({"id": "new"})));
        assert_eq!(calls[2].path, calls[0].path);
        assert_eq!(
            calls[2].body,
            Some(json!({"entitlement_id": "entl_pro", "expires_at": 1_700_000_000_000i64}))
        );
    }

    #[test]
    fn revoke_uses_the_granted_entitlement_action() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/entitlements",
                    json!({"items": [{"id": "entl_pro", "lookup_key": "pro"}]}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers/alice/actions/revoke_granted_entitlement",
                    json!({"entitlements": {"active": []}}),
                ),
        );
        run_tool(
            api.clone(),
            "revoke-customer-entitlement",
            json!({"customer_id": "alice", "entitlement_id": "pro"}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(calls[1].body, Some(json!({"entitlement_id": "entl_pro"})));
    }

    #[test]
    fn create_product_matches_the_api_body() {
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Post,
            "/v2/projects/proj_1/products",
            json!({"id": "prod_1"}),
        ));
        run_tool(
            api.clone(),
            "create-product",
            json!({
                "app_id": "app_1",
                "store_identifier": "com.example.pro.monthly",
                "type": "subscription",
                "display_name": "Pro Monthly",
                "subscription_duration": "P1M"
            }),
        )
        .unwrap();
        let call = &api.calls()[0];
        assert_eq!(
            call.body,
            Some(json!({
                "app_id": "app_1",
                "store_identifier": "com.example.pro.monthly",
                "type": "subscription",
                "display_name": "Pro Monthly",
                "subscription": {"duration": "P1M"}
            }))
        );
    }

    #[test]
    fn attach_to_entitlement_and_package_use_their_distinct_bodies() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/entitlements",
                    json!({"items": [{"id": "entl_pro", "lookup_key": "pro"}]}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/entitlements/entl_pro/actions/attach_products",
                    json!({"ok": true}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/packages/pkge_1/actions/attach_products",
                    json!({"ok": true}),
                ),
        );
        run_tool(
            api.clone(),
            "attach-products-to-entitlement",
            json!({"entitlement_id": "pro", "product_ids": ["prod_1", "prod_2"]}),
        )
        .unwrap();
        run_tool(
            api.clone(),
            "attach-products-to-package",
            json!({"package_id": "pkge_1", "product_ids": ["prod_1"]}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(
            calls[1].body,
            Some(json!({"product_ids": ["prod_1", "prod_2"]}))
        );
        assert_eq!(
            calls[2].body,
            Some(json!({
                "products": [{"product_id": "prod_1", "eligibility_criteria": "all"}]
            }))
        );
    }

    #[test]
    fn set_current_offering_resolves_a_lookup_key() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/offerings",
                    json!({"items": [{"id": "ofrng_default", "lookup_key": "default"}]}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/offerings/ofrng_default",
                    json!({"id": "ofrng_default", "is_current": true}),
                ),
        );
        run_tool(
            api.clone(),
            "set-current-offering",
            json!({"offering_id": "default"}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(calls[1].body, Some(json!({"is_current": true})));
    }

    #[test]
    fn a_missing_offering_is_a_tool_error_before_the_write() {
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Get,
            "/v2/projects/proj_1/offerings",
            json!({"items": []}),
        ));
        let error = run_tool(
            api.clone(),
            "set-current-offering",
            json!({"offering_id": "nope"}),
        )
        .unwrap_err();
        assert!(
            error.message.contains("does not match an offering"),
            "{error}"
        );
        assert_eq!(api.calls().len(), 1);
    }

    #[test]
    fn experiment_actions_post_to_their_action_route() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/experiments/exp_1/actions/start",
                    json!({"state": "running"}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/experiments/exp_1/actions/pause",
                    json!({"state": "paused"}),
                ),
        );
        run_tool(
            api.clone(),
            "start-experiment",
            json!({"experiment_id": "exp_1"}),
        )
        .unwrap();
        run_tool(
            api.clone(),
            "pause-experiment",
            json!({"experiment_id": "exp_1"}),
        )
        .unwrap();
        let calls = api.calls();
        assert_eq!(
            calls[0].path,
            "/v2/projects/proj_1/experiments/exp_1/actions/start"
        );
        assert_eq!(
            calls[1].path,
            "/v2/projects/proj_1/experiments/exp_1/actions/pause"
        );
        assert!(calls[0].body.is_none());
    }

    #[test]
    fn retry_delivery_posts_without_a_body() {
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Post,
            "/v2/projects/proj_1/webhooks/wh_1/deliveries/dl_1/retry",
            json!({"status": "pending"}),
        ));
        run_tool(
            api.clone(),
            "retry-webhook-delivery",
            json!({"webhook_id": "wh_1", "delivery_id": "dl_1"}),
        )
        .unwrap();
        let call = &api.calls()[0];
        assert_eq!(
            call.path,
            "/v2/projects/proj_1/webhooks/wh_1/deliveries/dl_1/retry"
        );
        assert!(call.body.is_none());
        assert!(!call.headers.iter().any(|(name, _)| name == "content-type"));
    }

    #[test]
    fn replay_reads_failed_deliveries_and_retries_only_the_window() {
        let recent = NOW - 1_000;
        let old = NOW - 30 * 86_400_000i64;
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/webhooks/wh_1/deliveries",
                    json!({
                        "items": [
                            {"id": "dl_old", "created_at": old},
                            {"id": "dl_new", "created_at": recent}
                        ],
                        "next_page": null
                    }),
                )
                // The paywall-only pass has nothing new in this fixture.
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/webhooks/wh_1/deliveries",
                    json!({"items": [], "next_page": null}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/webhooks/wh_1/deliveries/dl_new/retry",
                    json!({"status": "pending"}),
                ),
        );
        let value = run_tool(
            api.clone(),
            "replay-failed-webhook-deliveries",
            json!({"webhook_id": "wh_1", "days": 7}),
        )
        .unwrap();
        assert_eq!(value["retried"], 1);
        assert_eq!(value["delivery_ids"], json!(["dl_new"]));
        let calls = api.calls();
        // One failed list per paywall pass, then one retry.
        assert_eq!(calls.len(), 3);
        assert!(calls[0].query.contains(&("status".into(), "failed".into())));
        assert!(
            calls[0]
                .query
                .contains(&("paywall_events".into(), "exclude".into()))
        );
        assert!(
            calls[1]
                .query
                .contains(&("paywall_events".into(), "only".into()))
        );
        assert_eq!(calls[2].method, ApiMethod::Post);
    }

    #[test]
    fn import_products_reports_created_and_failed_rows() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/products",
                    json!({"id": "prod_1"}),
                )
                .on_status(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/products",
                    422,
                    json!({"type":"parameter_error","message":"store_identifier is taken."}),
                ),
        );
        let value = run_tool(
            api.clone(),
            "import-products",
            json!({"products": [
                {"app_id": "app_1", "store_identifier": "prod_a", "type": "one_time"},
                {"app_id": "app_1", "store_identifier": "prod_b", "type": "one_time"}
            ]}),
        )
        .unwrap();
        assert_eq!(value["created"][0]["id"], "prod_1");
        assert_eq!(value["created"][0]["store_identifier"], "prod_a");
        assert_eq!(value["failed"][0]["store_identifier"], "prod_b");
        assert_eq!(value["failed"][0]["error"], "store_identifier is taken.");
        assert_eq!(api.calls().len(), 2);
        assert_eq!(
            api.calls()[0].body,
            Some(json!({"app_id":"app_1","store_identifier":"prod_a","type":"one_time"}))
        );
    }

    #[test]
    fn ids_from_the_model_cannot_escape_the_project() {
        let api = Arc::new(FakeApi::new());
        let _ = run_tool(
            api.clone(),
            "get-customer",
            json!({"customer_id": "../../other/customers/alice?x=1"}),
        );
        let paths: Vec<String> = api.calls().into_iter().map(|call| call.path).collect();
        assert!(!paths.is_empty());
        for path in &paths {
            assert!(path.starts_with("/v2/projects/proj_1/"), "{path}");
            assert!(!path.contains("../"), "{path}");
        }
        assert_eq!(
            paths[0],
            "/v2/projects/proj_1/customers/..%2F..%2Fother%2Fcustomers%2Falice%3Fx%3D1"
        );
    }

    #[test]
    fn an_api_error_keeps_the_api_wording() {
        let api = Arc::new(FakeApi::new().on_status(
            ApiMethod::Get,
            "/v2/projects/proj_1/products",
            403,
            json!({
                "type": "authorization_error",
                "message": "Your role in this project (viewer) does not allow this."
            }),
        ));
        let error = run_tool(api, "list-products", json!({})).unwrap_err();
        assert_eq!(
            error.message,
            "Your role in this project (viewer) does not allow this."
        );
    }

    #[test]
    fn bad_arguments_never_reach_the_api() {
        let api = Arc::new(FakeApi::new());
        for (tool, input) in [
            ("get-metrics", json!({"days": 0})),
            ("get-metrics", json!({"metric": "not_a_metric"})),
            ("list-products", json!({"limit": 101})),
            ("get-chart", json!({"chart": "not_a_chart"})),
            (
                "grant-customer-entitlement",
                json!({"customer_id": "a", "entitlement_id": "pro"}),
            ),
            (
                "attach-products-to-package",
                json!({"package_id": "p", "product_ids": []}),
            ),
        ] {
            let before = api.calls().len();
            assert!(
                run_tool(api.clone(), tool, input.clone()).is_err(),
                "{tool} {input}"
            );
            assert_eq!(api.calls().len(), before, "{tool} {input} called the API");
        }
    }

    #[test]
    fn relative_and_absolute_dates_become_epoch_milliseconds() {
        let day = to_epoch_ms(Some(&json!("1d")), now()).unwrap();
        assert_eq!(day, NOW + 86_400_000);
        let month = to_epoch_ms(Some(&json!("1m")), now()).unwrap();
        assert_eq!(month, NOW + 30 * 86_400_000);
        let absolute = to_epoch_ms(Some(&json!("2026-01-02T03:04:05Z")), now()).unwrap();
        assert_eq!(absolute, 1_767_323_045_000);
        let date = to_epoch_ms(Some(&json!("2026-01-02")), now()).unwrap();
        assert_eq!(date, 1_767_312_000_000);
    }

    #[test]
    fn results_are_redacted_dated_and_cut() {
        let items: Vec<Value> = (0..2_000).map(|i| json!({"id": i})).collect();
        let api = Arc::new(FakeApi::new().on(
            ApiMethod::Get,
            "/v2/projects/proj_1/products",
            json!({
                "api_key": "plain-text",
                "starts_at": 1_700_000_000_000i64,
                "items": items
            }),
        ));
        let value = run_tool(api, "list-products", json!({})).unwrap();
        assert_eq!(value["api_key"], "[hidden]");
        assert_eq!(value["starts_at"], "2023-11-14T22:13:20.000Z");
        assert!(value["items"].as_array().unwrap().len() < 100);
    }

    #[test]
    fn bearer_and_session_auth_from_env_are_both_supported() {
        // `from_env` reads the process environment; a unit test cannot safely mutate it on every
        // platform, so test the header shapes directly and leave the env path to the operator.
        let bearer = ApiAuth::Bearer("sk_test".to_owned());
        let session = ApiAuth::SessionCookie(session_cookie_header("abc123"));
        assert_eq!(
            bearer.header_pair(),
            ("authorization", "Bearer sk_test".to_owned())
        );
        assert_eq!(
            session.header_pair(),
            ("cookie", "fr_session=abc123".to_owned())
        );
        assert_eq!(
            session_cookie_header("fr_session=abc; theme=dark"),
            "fr_session=abc; theme=dark"
        );
        assert!(!format!("{bearer:?}{session:?}").contains("sk_test"));
    }

    #[test]
    fn a_request_debug_redacts_the_auth_header() {
        let executor = executor(Arc::new(FakeApi::new()));
        let request = executor.build(ApiMethod::Get, "/customers", Vec::new(), None);
        let rendered = format!("{request:?}");
        assert!(rendered.contains("[redacted]"));
        assert!(!rendered.contains("sk_test_secret"));
    }

    // ---- Approval flow through the real turn loop ---------------------------------------------

    fn model() -> AssistantModel {
        AssistantModel {
            provider: Provider::Gateway,
            model: "openai/gpt-6-luna".to_owned(),
            vision: true,
            reasoning: Some("medium".to_owned()),
            base_url: crate::providers::GATEWAY_BASE_URL.to_owned(),
            api_key: Some(crate::providers::ApiKey::new("test-gateway-key")),
        }
    }

    fn caps() -> AssistantCaps {
        AssistantCaps {
            user_per_minute: 100,
            ..AssistantCaps::default()
        }
    }

    fn step(chunks: &[Value]) -> Vec<Vec<u8>> {
        let body: String = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect();
        vec![body.into_bytes()]
    }

    fn tool_step(name: &str, arguments: &str) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_write","type":"function","function":{"name":name,"arguments":""}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":arguments}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":100,"completion_tokens":20}}),
        ])
    }

    fn text_step(text: &str) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"content":text}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":20,"completion_tokens":5}}),
        ])
    }

    #[test]
    fn a_write_is_not_executed_until_the_approval_continues_the_turn() {
        let api = Arc::new(
            FakeApi::new()
                .on(
                    ApiMethod::Get,
                    "/v2/projects/proj_1/entitlements",
                    json!({"items": [{"id": "entl_pro", "lookup_key": "pro"}]}),
                )
                .on(
                    ApiMethod::Post,
                    "/v2/projects/proj_1/customers/alice/actions/grant_entitlement",
                    json!({"entitlements": {"active": ["pro"]}}),
                ),
        );
        let executor = executor(api.clone());
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step(
                "grant-customer-entitlement",
                r#"{"customer_id":"alice","entitlement_id":"pro","expires_at":"7d"}"#,
            ))
            .then_bytes(text_step("Done."));
        let tools = api_tools();
        let model = model();
        let caps = caps();
        let context = TurnContext {
            model: &model,
            instructions: "You are FullRevenue AI.",
            tools: &tools,
            caps: &caps,
        };
        let ask = || TurnInput {
            message_id: "msg_1".to_owned(),
            messages: vec![ChatMessage::user("grant pro to alice")],
            usage: Default::default(),
            approvals: Vec::new(),
            minute_allowed: true,
        };
        let mut events = Vec::new();
        let first = block_on(run_turn(
            &transport,
            &executor,
            &context,
            ask(),
            &NotCancelled,
            &mut |event| events.push(event),
        ));
        assert_eq!(first.status, TurnStatus::AwaitingApproval);
        assert!(api.calls().is_empty());
        let call = first.pending_approvals[0].clone();
        assert_eq!(call.name, "grant-customer-entitlement");

        let continuation = TurnInput {
            message_id: "msg_2".to_owned(),
            messages: vec![
                ChatMessage::user("grant pro to alice"),
                ChatMessage::assistant_tool_calls("", vec![call.clone()]),
            ],
            usage: Default::default(),
            approvals: vec![Approval {
                call,
                decision: ApprovalDecision::Approve,
            }],
            minute_allowed: true,
        };
        let second = block_on(run_turn(
            &transport,
            &executor,
            &context,
            continuation,
            &NotCancelled,
            &mut |_| {},
        ));
        assert_eq!(second.status, TurnStatus::Completed);
        assert_eq!(second.tools_run, 1);
        let calls = api.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].method, ApiMethod::Post);
    }

    #[test]
    fn a_denied_write_never_calls_the_api() {
        let api = Arc::new(FakeApi::new());
        let executor = executor(api.clone());
        let transport = ScriptedTransport::new().then_bytes(text_step("Nothing changed."));
        let tools = api_tools();
        let model = model();
        let caps = caps();
        let context = TurnContext {
            model: &model,
            instructions: "You are FullRevenue AI.",
            tools: &tools,
            caps: &caps,
        };
        let call = ToolCall::new(
            "call_write",
            "grant-customer-entitlement",
            json!({"customer_id":"alice","entitlement_id":"entl_pro","expires_at":1_700_000_000_000i64}),
        );
        let outcome = block_on(run_turn(
            &transport,
            &executor,
            &context,
            TurnInput {
                message_id: "msg_1".to_owned(),
                messages: vec![
                    ChatMessage::user("grant pro to alice"),
                    ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                ],
                usage: Default::default(),
                approvals: vec![Approval {
                    call,
                    decision: ApprovalDecision::Deny {
                        reason: Some("not this customer".to_owned()),
                    },
                }],
                minute_allowed: true,
            },
            &NotCancelled,
            &mut |_| {},
        ));
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.tools_run, 0);
        assert!(api.calls().is_empty());
    }
}
