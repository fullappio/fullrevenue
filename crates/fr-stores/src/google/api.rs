//! The Google Play Developer API (`androidpublisher` v3): types, URLs and JSON bodies.
//!
//! Ported from `apps/server/src/stores/google/api.ts`. Every call is built here as a plain
//! [`PlayRequest`] and handed to a [`PlayTransport`], so the Worker (`worker::Fetch`) and the
//! self-host binary (`reqwest`) differ only in that adapter and tests use a fake with no network.
//!
//! Two things the TypeScript client owns are deliberately left to the adapter: the service-account
//! OAuth token (the RS256 assertion and its cache; [`ServiceAccount`], [`OAUTH_TOKEN_URL`] and
//! [`ANDROID_PUBLISHER_SCOPE`] are the inputs it needs) and per-request timeouts. A transport error
//! is transient, like the TypeScript's network error and timeout.

use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Utc};
use fr_core::Price;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The Play Developer API root.
pub const ANDROID_PUBLISHER: &str = "https://androidpublisher.googleapis.com/androidpublisher/v3";
/// Google's OAuth 2.0 token endpoint.
pub const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// The OAuth scope every Play Developer API call needs.
pub const ANDROID_PUBLISHER_SCOPE: &str = "https://www.googleapis.com/auth/androidpublisher";
/// The regions version Play requires on subscription writes.
pub const PLAY_REGIONS_VERSION: &str = "2022/02";
/// `Codes.INVALID_RECEIPT`: the token does not name a purchase this app owns.
pub const RC_INVALID_RECEIPT: u16 = 7103;
/// `Codes.STORE_PROBLEM`: Google, or our credentials, failed in a way the SDK should retry.
pub const RC_STORE_PROBLEM: u16 = 7101;
/// `purchases.voidedpurchases.list` pages read by default (Google keeps 30 days).
pub const DEFAULT_VOIDED_MAX_PAGES: usize = 50;
/// `subscriptions.list` and the other product lists read this many pages by default.
pub const DEFAULT_LIST_MAX_PAGES: usize = 25;

// ---- Service account ---------------------------------------------------------------------------

/// The fields of a service-account JSON key the Play client needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ServiceAccount {
    pub client_email: String,
    pub private_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_id: Option<String>,
    /// Kept for diagnostics. The assertion is always signed for [`OAUTH_TOKEN_URL`], never for this
    /// value: a key file must not be able to point the server's own network at an arbitrary host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_uri: Option<String>,
}

/// `serviceAccountOf`: reads `credentials.play_service_account_credentials_json` then
/// `credentials.service_account`, each an object or a JSON string.
pub fn service_account_of(credentials: &Value) -> Result<ServiceAccount, GoogleApiError> {
    let raw = credentials
        .get("play_service_account_credentials_json")
        .filter(|value| !value.is_null())
        .or_else(|| {
            credentials
                .get("service_account")
                .filter(|value| !value.is_null())
        });
    match raw {
        Some(value) => parse_service_account(value),
        None => Err(GoogleApiError::credentials(
            "no service account is configured for this Play app (credentials.service_account).",
        )),
    }
}

/// Parses an object or its JSON-string form; every failure is a credentials problem with the
/// TypeScript's message.
pub fn parse_service_account(raw: &Value) -> Result<ServiceAccount, GoogleApiError> {
    let value = match raw {
        Value::String(text) if text.trim().is_empty() => {
            return Err(GoogleApiError::credentials(
                "no service account is configured for this Play app (credentials.service_account).",
            ));
        }
        Value::String(text) => serde_json::from_str::<Value>(text).map_err(|_| {
            GoogleApiError::credentials("credentials.service_account is not valid JSON.")
        })?,
        Value::Null => {
            return Err(GoogleApiError::credentials(
                "no service account is configured for this Play app (credentials.service_account).",
            ));
        }
        other => other.clone(),
    };
    let account: ServiceAccount = serde_json::from_value(value).map_err(|_| {
        GoogleApiError::credentials(
            "the service account JSON must contain client_email and private_key.",
        )
    })?;
    if account.client_email.is_empty() || account.private_key.is_empty() {
        return Err(GoogleApiError::credentials(
            "the service account JSON must contain client_email and private_key.",
        ));
    }
    Ok(account)
}

/// `hasServiceAccount`: whether either field is saved at all (the API layer opens sealed values).
pub fn has_service_account(credentials: &Value) -> bool {
    let set = |key: &str| {
        credentials.get(key).is_some_and(|value| match value {
            Value::Null => false,
            Value::String(text) => !text.trim().is_empty(),
            Value::Object(map) => !map.is_empty(),
            _ => true,
        })
    };
    set("play_service_account_credentials_json") || set("service_account")
}

/// The package name every URL is scoped to; `bundleId` of the app in the TypeScript.
pub fn package_name_of(bundle_id: Option<&str>) -> Result<&str, GoogleApiError> {
    bundle_id.filter(|name| !name.is_empty()).ok_or_else(|| {
        GoogleApiError::credentials("the Play app has no package name (bundle id) configured.")
    })
}

// ---- Errors ------------------------------------------------------------------------------------

/// Why a Google call failed, which decides the HTTP answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoogleErrorKind {
    /// A bad or unknown purchase token: 400 with `7103`.
    InvalidToken,
    /// Our setup (missing key, rejected key, missing permission): 503 with `7101`.
    Credentials,
    /// Google down, rate-limited or unreachable: 503 with `7101`, so the SDK retries.
    Transient,
    /// A concurrent change (an edit or resource conflict).
    Conflict,
}

impl GoogleErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidToken => "invalid_token",
            Self::Credentials => "credentials",
            Self::Transient => "transient",
            Self::Conflict => "conflict",
        }
    }
}

/// A failed Play Developer API call (`GoogleApiError` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleApiError {
    pub kind: GoogleErrorKind,
    pub message: String,
    /// The HTTP status Google answered, or 0 when the request never completed.
    pub status: u16,
    /// `error.errors[0].reason`, else `error.status`.
    pub reason: Option<String>,
}

impl GoogleApiError {
    pub fn new(kind: GoogleErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: 0,
            reason: None,
        }
    }

    pub fn credentials(message: impl Into<String>) -> Self {
        Self::new(GoogleErrorKind::Credentials, message)
    }

    pub fn invalid_token(message: impl Into<String>) -> Self {
        Self::new(GoogleErrorKind::InvalidToken, message)
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(GoogleErrorKind::Transient, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(GoogleErrorKind::Conflict, message)
    }

    /// The RevenueCat status and code this failure answers (`toRCError`).
    pub fn rc_answer(&self) -> RcAnswer {
        match self.kind {
            GoogleErrorKind::InvalidToken => RcAnswer {
                status: 400,
                code: RC_INVALID_RECEIPT,
                message: format!(
                    "The Google Play purchase token is not valid: {}",
                    self.message
                ),
            },
            GoogleErrorKind::Credentials => RcAnswer {
                status: 503,
                code: RC_STORE_PROBLEM,
                message: format!("Google Play credentials problem: {}", self.message),
            },
            GoogleErrorKind::Transient | GoogleErrorKind::Conflict => RcAnswer {
                status: 503,
                code: RC_STORE_PROBLEM,
                message: format!("There was a problem with Google Play: {}", self.message),
            },
        }
    }
}

impl fmt::Display for GoogleApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for GoogleApiError {}

/// The SDK-facing answer of a failed Google call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcAnswer {
    pub status: u16,
    pub code: u16,
    pub message: String,
}

fn quota_reason(reason: &str) -> bool {
    let reason = reason.to_lowercase();
    reason.contains("rate") || reason.contains("quota") || reason.contains("limit")
}

/// `call`'s error branch: the status and `error` object become a kind, a reason and a message.
pub fn classify_error(status: u16, body: &Value, package_name: &str) -> GoogleApiError {
    let error = body.get("error").unwrap_or(&Value::Null);
    let reason = error
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|first| first.get("reason"))
        .and_then(Value::as_str)
        .or_else(|| error.get("status").and_then(Value::as_str))
        .map(str::to_owned);
    let text = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("error");
    let message = format!("{status} {text}");
    let with = |error: GoogleApiError| GoogleApiError {
        status,
        reason: reason.clone(),
        ..error
    };
    match status {
        401 => with(GoogleApiError::credentials(format!(
            "{message}. Check the service account."
        ))),
        403 if reason.as_deref().is_some_and(quota_reason) => {
            with(GoogleApiError::transient(message))
        }
        403 => with(GoogleApiError::credentials(format!(
            "{message}. Grant the service account access to this app in Play Console."
        ))),
        429 => with(GoogleApiError::transient(message)),
        status if status >= 500 => with(GoogleApiError::transient(message)),
        409 => with(GoogleApiError::conflict(message)),
        _ if reason.as_deref() == Some("applicationNotFound") => with(GoogleApiError::credentials(
            format!("{message}. No Play app has the package name {package_name}."),
        )),
        400 | 404 | 410 => with(GoogleApiError::invalid_token(message)),
        _ => with(GoogleApiError::transient(message)),
    }
}

// ---- Money -------------------------------------------------------------------------------------

/// A `Money` value of the Play Developer API (`units` is an int64, so JSON sends it as a string).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Money {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency_code: Option<String>,
    #[serde(
        default,
        deserialize_with = "string_or_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nanos: Option<i64>,
}

fn string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(other) => Err(serde::de::Error::custom(format!(
            "Money.units: expected a string or a number, got {other}"
        ))),
    }
}

impl Money {
    /// `Number(units) + nanos / 1e9`, or `None` when Google reported neither field.
    pub fn amount(&self) -> Option<f64> {
        if self.units.is_none() && self.nanos.is_none() {
            return None;
        }
        let units = match &self.units {
            Some(units) => units
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())?,
            None => 0.0,
        };
        Some(units + self.nanos.unwrap_or(0) as f64 / 1e9)
    }

    /// The price, when a currency is named (an empty currency is no currency, like the TS).
    pub fn to_price(&self) -> Option<Price> {
        let currency = self
            .currency_code
            .as_deref()
            .filter(|code| !code.is_empty())?;
        Some(Price {
            amount: self.amount()?,
            currency: currency.to_owned(),
            tax: None,
        })
    }

    /// `moneyMicros`: units in millions of a currency plus nanos rounded to micros.
    pub fn micros(&self) -> Option<i64> {
        if self.units.is_none() && self.nanos.is_none() {
            return None;
        }
        let units = match &self.units {
            Some(units) => units
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())?,
            None => 0.0,
        };
        let micros =
            units * 1_000_000.0 + fr_core::js_round(self.nanos.unwrap_or(0) as f64 / 1_000.0);
        Some(micros as i64)
    }

    /// `microsMoney`: micros of a currency as Google's Money (units floored, like `Math.floor`).
    pub fn from_micros(micros: i64, currency_code: &str) -> Self {
        let units = micros.div_euclid(1_000_000);
        let nanos = (micros - units * 1_000_000) * 1_000;
        Self {
            currency_code: Some(currency_code.to_owned()),
            units: Some(units.to_string()),
            nanos: (nanos != 0).then_some(nanos),
        }
    }
}

// ---- Purchases ---------------------------------------------------------------------------------

/// `purchases.subscriptionsv2` (`SubscriptionPurchaseV2`): only the fields FullRevenue reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubscriptionPurchaseV2 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_order_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_purchase_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acknowledgement_state: Option<String>,
    /// `{}` for a license-tester purchase; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_purchase: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_state_context: Option<PausedStateContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canceled_state_context: Option<CanceledStateContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_account_identifiers: Option<ExternalAccountIdentifiers>,
    /// The entity tag of this state; Google requires it for defer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_items: Option<Vec<LineItem>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PausedStateContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_resume_time: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CanceledStateContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_initiated_cancellation: Option<UserInitiatedCancellation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_initiated_cancellation: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_initiated_cancellation: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_cancellation: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserInitiatedCancellation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_survey_result: Option<CancelSurveyResult>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CancelSurveyResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_user_input: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExternalAccountIdentifiers {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_profile_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LineItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiry_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_successful_order_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_renewing_plan: Option<AutoRenewingPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepaid_plan: Option<PrepaidPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_details: Option<OfferDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_phase: Option<OfferPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_item_replacement: Option<DeferredItemReplacement>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoRenewingPlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_renew_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurring_price: Option<Money>,
    /// The last price change since signup. `PRICE_INCREASE` needs the customer's consent;
    /// `OPT_OUT_PRICE_INCREASE` does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_change_details: Option<PriceChangeDetails>,
    /// A step-up that needs consent (`PENDING`, `CONFIRMED` or `COMPLETED`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_step_up_consent_details: Option<PriceStepUpConsentDetails>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PriceChangeDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_change_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_change_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_new_price_charge_time: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PriceStepUpConsentDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent_deadline_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_price: Option<Money>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrepaidPlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_extend_after_time: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OfferDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_tags: Option<Vec<String>>,
}

/// The phase of an offer-based period: exactly one of the four markers is present.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OfferPhase {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_trial: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introductory_price: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_price: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proration_period: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeferredItemReplacement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
}

/// `purchases.products` (`ProductPurchase`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProductPurchase {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_time_millis: Option<String>,
    /// 0 purchased, 1 canceled, 2 pending.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_state: Option<i64>,
    /// 0 yet to be consumed, 1 consumed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumption_state: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    /// 0 test (license tester), 1 promo, 2 rewarded; absent for a normal purchase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_type: Option<i64>,
    /// 0 yet to be acknowledged, 1 acknowledged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acknowledgement_state: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obfuscated_external_account_id: Option<String>,
}

/// `purchases.subscriptions` v1: only the scheduled pause's resume time, which v2 does not report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubscriptionV1 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_resume_time_millis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiry_time_millis: Option<String>,
}

/// An `orders` resource (the fields FullRevenue reads).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Order {
    #[serde(default)]
    pub order_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// What the buyer paid and the tax inside it (the order's currency).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_items: Option<Vec<OrderLineItem>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrderLineItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_details: Option<OrderSubscriptionDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_time_purchase_details: Option<OrderOneTimePurchaseDetails>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrderSubscriptionDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrderOneTimePurchaseDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_option_id: Option<String>,
}

/// A `voidedpurchases` resource: a refund, chargeback or revocation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoidedPurchase {
    #[serde(default)]
    pub purchase_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_time_millis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_time_millis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_source: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_reason: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_quantity: Option<i64>,
    /// 1 full refund, 2 quantity-based partial refund.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund_type: Option<i64>,
}

// ---- Catalog -----------------------------------------------------------------------------------

/// A base plan's price in one region.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayRegionalConfig {
    #[serde(default)]
    pub region_code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_subscriber_availability: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OtherRegionsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usd_price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eur_price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_subscriber_availability: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// One billing period type of a base plan; unknown fields are kept for a patch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BasePlanType {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_period_duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_compatible: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `monetization.subscriptions` base plan. Unknown fields are kept as read, so a patch sends them back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayBasePlan {
    #[serde(default)]
    pub base_plan_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_renewing_base_plan_type: Option<BasePlanType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepaid_base_plan_type: Option<BasePlanType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installments_base_plan_type: Option<BasePlanType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regional_configs: Option<Vec<PlayRegionalConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_regions_config: Option<OtherRegionsConfig>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `monetization.subscriptions`: the product import and price reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlaySubscription {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    #[serde(default)]
    pub product_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listings: Option<Vec<PlayListing>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_plans: Option<Vec<PlayBasePlan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// A Play store listing (localised title and, for one-time products, description).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayListing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl PlayListing {
    /// The listing `monetization.subscriptions.create` writes: a language and a title.
    pub fn new(language_code: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            language_code: Some(language_code.into()),
            title: Some(title.into()),
            extra: BTreeMap::new(),
        }
    }
}

/// `monetization.onetimeproducts`: one-time products with their purchase options.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayOneTimeProduct {
    #[serde(default)]
    pub product_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listings: Option<Vec<PlayListing>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_options: Option<Vec<OneTimePurchaseOption>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OneTimePurchaseOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_option_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buy_option: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rent_option: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regional_pricing_and_availability_configs: Option<Vec<RegionalPricingConfig>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RegionalPricingConfig {
    #[serde(default)]
    pub region_code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<String>,
}

/// `inappproducts` (legacy): one-time products made before Play's 2025 purchase options.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayInAppProduct {
    #[serde(default)]
    pub sku: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listings: Option<BTreeMap<String, InAppListing>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_price: Option<InAppPrice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prices: Option<BTreeMap<String, InAppPrice>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InAppListing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InAppPrice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_micros: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

// ---- Response envelopes ------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TokenPagination {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoidedPurchasesResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voided_purchases: Option<Vec<VoidedPurchase>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_pagination: Option<TokenPagination>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrdersResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orders: Option<Vec<Order>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Edit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EditDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_language: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RegionVersion {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConvertedRegionPrice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConvertRegionPricesResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub converted_region_prices: Option<BTreeMap<String, ConvertedRegionPrice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region_version: Option<RegionVersion>,
}

/// A page-through result: the items and whether the page cap was reached first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

// ---- Requests ----------------------------------------------------------------------------------

/// The HTTP method of a Play call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayMethod {
    Get,
    Post,
    Patch,
    Delete,
}

impl PlayMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// One Play Developer API call, fully shaped, for a [`PlayTransport`] to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayRequest {
    pub method: PlayMethod,
    pub url: String,
    /// The OAuth bearer token. The transport sets `Authorization: Bearer …`.
    pub access_token: String,
    /// The JSON body. `Some("")` is the TypeScript's bodiless POST (an empty JSON body is still sent
    /// with `Content-Type: application/json`); `None` sends no body at all.
    pub body: Option<String>,
}

/// The HTTP answer, body as text (Google always answers JSON, or nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayResponse {
    pub status: u16,
    pub body: String,
}

impl PlayResponse {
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
}

/// The network seam: the Worker adapts `worker::Fetch`, the self-host binary `reqwest`, and tests a
/// fake. A transport error is a message; it is classified transient, like a network failure or a
/// timeout in the TypeScript client.
pub trait PlayTransport {
    fn send(
        &self,
        request: PlayRequest,
    ) -> impl std::future::Future<Output = Result<PlayResponse, String>>;
}

/// The package and OAuth token every Play call is scoped to.
#[derive(Debug, Clone, Copy)]
pub struct PlayAuth<'a> {
    pub package_name: &'a str,
    pub access_token: &'a str,
}

/// `encodeURIComponent` (JS): every byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is percent-encoded,
/// upper-case hex, UTF-8 for everything above ASCII.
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

/// `URLSearchParams.toString()`: space as `+`, only `A-Z a-z 0-9 * - . _` left alone.
fn form_encode(value: &str) -> String {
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

fn query(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", form_encode(key), form_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn json_body(value: Value) -> Option<String> {
    Some(serde_json::to_string(&value).unwrap_or_default())
}

/// The full URL of a Play call: `<root>/applications/<package><path>`.
pub fn application_url(package_name: &str, path: &str) -> String {
    format!(
        "{ANDROID_PUBLISHER}/applications/{}{path}",
        encode_uri_component(package_name)
    )
}

fn app_request(
    method: PlayMethod,
    auth: PlayAuth<'_>,
    path: &str,
    body: Option<String>,
) -> PlayRequest {
    PlayRequest {
        method,
        url: application_url(auth.package_name, path),
        access_token: auth.access_token.to_owned(),
        body,
    }
}

pub fn subscription_v2_request(auth: PlayAuth<'_>, token: &str) -> PlayRequest {
    app_request(
        PlayMethod::Get,
        auth,
        &format!(
            "/purchases/subscriptionsv2/tokens/{}",
            encode_uri_component(token)
        ),
        None,
    )
}

pub fn subscription_v1_request(
    auth: PlayAuth<'_>,
    subscription_id: &str,
    token: &str,
) -> PlayRequest {
    app_request(
        PlayMethod::Get,
        auth,
        &format!(
            "/purchases/subscriptions/{}/tokens/{}",
            encode_uri_component(subscription_id),
            encode_uri_component(token)
        ),
        None,
    )
}

pub fn acknowledge_subscription_request(
    auth: PlayAuth<'_>,
    subscription_id: &str,
    token: &str,
) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/purchases/subscriptions/{}/tokens/{}:acknowledge",
            encode_uri_component(subscription_id),
            encode_uri_component(token)
        ),
        json_body(json!({})),
    )
}

pub fn product_request(auth: PlayAuth<'_>, product_id: &str, token: &str) -> PlayRequest {
    app_request(
        PlayMethod::Get,
        auth,
        &format!(
            "/purchases/products/{}/tokens/{}",
            encode_uri_component(product_id),
            encode_uri_component(token)
        ),
        None,
    )
}

pub fn acknowledge_product_request(
    auth: PlayAuth<'_>,
    product_id: &str,
    token: &str,
) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/purchases/products/{}/tokens/{}:acknowledge",
            encode_uri_component(product_id),
            encode_uri_component(token)
        ),
        json_body(json!({})),
    )
}

/// `subscriptionsv2.revoke` with a full refund: access ends now.
pub fn revoke_subscription_request(auth: PlayAuth<'_>, token: &str) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/purchases/subscriptionsv2/tokens/{}:revoke",
            encode_uri_component(token)
        ),
        json_body(json!({"revocationContext": {"fullRefund": {}}})),
    )
}

/// `subscriptionsv2.cancel`: renewal stops, access continues to the end of the paid period.
pub fn cancel_subscription_request(auth: PlayAuth<'_>, token: &str) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/purchases/subscriptionsv2/tokens/{}:cancel",
            encode_uri_component(token)
        ),
        json_body(json!({
            "cancellationContext": {"cancellationType": "DEVELOPER_REQUESTED_STOP_PAYMENTS"}
        })),
    )
}

/// `subscriptionsv2.defer`: moves the next renewal later. Google requires the etag of the state
/// being changed; the duration is `Math.round(seconds)` seconds.
pub fn defer_subscription_request(
    auth: PlayAuth<'_>,
    token: &str,
    etag: &str,
    seconds: f64,
) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/purchases/subscriptionsv2/tokens/{}:defer",
            encode_uri_component(token)
        ),
        json_body(json!({
            "deferralContext": {
                "etag": etag,
                "deferDuration": format!("{}s", fr_core::js_round(seconds)),
            }
        })),
    )
}

/// `orders.refund`: refunds one order (a subscription period or a one-time purchase); `revoke` also
/// ends access.
pub fn refund_order_request(auth: PlayAuth<'_>, order_id: &str, revoke: bool) -> PlayRequest {
    PlayRequest {
        method: PlayMethod::Post,
        url: format!(
            "{}?revoke={revoke}",
            application_url(
                auth.package_name,
                &format!("/orders/{}:refund", encode_uri_component(order_id))
            )
        ),
        access_token: auth.access_token.to_owned(),
        body: Some(String::new()),
    }
}

/// The filters of `purchases.voidedpurchases.list`; Google keeps 30 days.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoidedPurchasesQuery {
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    /// 0 for one-time products only, 1 to include subscriptions.
    pub product_type: Option<u8>,
    /// Defaults to 1000, the API maximum.
    pub max_results: Option<u32>,
}

pub fn voided_purchases_request(
    auth: PlayAuth<'_>,
    filters: &VoidedPurchasesQuery,
    page_token: Option<&str>,
) -> PlayRequest {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if let Some(start) = filters.start_time {
        pairs.push(("startTime", start.timestamp_millis().to_string()));
    }
    if let Some(end) = filters.end_time {
        pairs.push(("endTime", end.timestamp_millis().to_string()));
    }
    if let Some(product_type) = filters.product_type {
        pairs.push(("type", product_type.to_string()));
    }
    pairs.push((
        "maxResults",
        filters.max_results.unwrap_or(1000).to_string(),
    ));
    if let Some(token) = page_token {
        pairs.push(("token", token.to_owned()));
    }
    app_request(
        PlayMethod::Get,
        auth,
        &format!("/purchases/voidedpurchases?{}", query(&pairs)),
        None,
    )
}

/// `orders.batchGet` for up to 100 order ids.
pub fn batch_get_orders_request(auth: PlayAuth<'_>, order_ids: &[&str]) -> PlayRequest {
    let pairs: Vec<(&str, String)> = order_ids
        .iter()
        .map(|id| ("orderIds", (*id).to_owned()))
        .collect();
    PlayRequest {
        method: PlayMethod::Get,
        url: format!(
            "{}?{}",
            application_url(auth.package_name, "/orders:batchGet"),
            query(&pairs)
        ),
        access_token: auth.access_token.to_owned(),
        body: None,
    }
}

pub fn open_edit_request(auth: PlayAuth<'_>) -> PlayRequest {
    app_request(PlayMethod::Post, auth, "/edits", json_body(json!({})))
}

pub fn edit_details_request(auth: PlayAuth<'_>, edit_id: &str) -> PlayRequest {
    app_request(
        PlayMethod::Get,
        auth,
        &format!("/edits/{}/details", encode_uri_component(edit_id)),
        None,
    )
}

pub fn delete_edit_request(auth: PlayAuth<'_>, edit_id: &str) -> PlayRequest {
    app_request(
        PlayMethod::Delete,
        auth,
        &format!("/edits/{}", encode_uri_component(edit_id)),
        None,
    )
}

/// `monetization.subscriptions.create` with one listing and no base plans.
pub fn create_subscription_request(
    auth: PlayAuth<'_>,
    product_id: &str,
    listing: &PlayListing,
) -> PlayRequest {
    let pairs = vec![
        ("productId", product_id.to_owned()),
        ("regionsVersion.version", PLAY_REGIONS_VERSION.to_owned()),
    ];
    app_request(
        PlayMethod::Post,
        auth,
        &format!("/subscriptions?{}", query(&pairs)),
        json_body(json!({
            "packageName": auth.package_name,
            "productId": product_id,
            "listings": [listing],
        })),
    )
}

pub fn subscription_request(auth: PlayAuth<'_>, product_id: &str) -> PlayRequest {
    app_request(
        PlayMethod::Get,
        auth,
        &format!("/subscriptions/{}", encode_uri_component(product_id)),
        None,
    )
}

/// `monetization.subscriptions.patch` with `updateMask=basePlans`: the subscription as read, with its
/// base plans changed. Unknown fields read from Play go back unchanged.
pub fn patch_subscription_base_plans_request(
    auth: PlayAuth<'_>,
    subscription: &PlaySubscription,
) -> PlayRequest {
    let mut body = serde_json::to_value(subscription).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut body {
        map.insert(
            "packageName".to_owned(),
            Value::String(auth.package_name.to_owned()),
        );
    }
    let pairs = vec![
        ("updateMask", "basePlans".to_owned()),
        ("regionsVersion.version", PLAY_REGIONS_VERSION.to_owned()),
    ];
    app_request(
        PlayMethod::Patch,
        auth,
        &format!(
            "/subscriptions/{}?{}",
            encode_uri_component(&subscription.product_id),
            query(&pairs)
        ),
        json_body(body),
    )
}

/// `monetization.subscriptions.create` with the given base plans (they start as drafts).
pub fn create_subscription_with_base_plans_request(
    auth: PlayAuth<'_>,
    product_id: &str,
    listing: &PlayListing,
    base_plans: &[PlayBasePlan],
) -> PlayRequest {
    let pairs = vec![
        ("productId", product_id.to_owned()),
        ("regionsVersion.version", PLAY_REGIONS_VERSION.to_owned()),
    ];
    app_request(
        PlayMethod::Post,
        auth,
        &format!("/subscriptions?{}", query(&pairs)),
        json_body(json!({
            "packageName": auth.package_name,
            "productId": product_id,
            "listings": [listing],
            "basePlans": base_plans,
        })),
    )
}

/// `monetization.subscriptions.basePlans.activate`: a draft base plan goes on sale.
pub fn activate_base_plan_request(
    auth: PlayAuth<'_>,
    product_id: &str,
    base_plan_id: &str,
) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        &format!(
            "/subscriptions/{}/basePlans/{}:activate",
            encode_uri_component(product_id),
            encode_uri_component(base_plan_id)
        ),
        json_body(json!({
            "packageName": auth.package_name,
            "productId": product_id,
            "basePlanId": base_plan_id,
        })),
    )
}

/// `pricing.convertRegionPrices`: a price converted to every region Play sells in.
pub fn convert_region_prices_request(auth: PlayAuth<'_>, price: &Money) -> PlayRequest {
    app_request(
        PlayMethod::Post,
        auth,
        "/pricing:convertRegionPrices",
        json_body(json!({"price": price})),
    )
}

fn list_request(
    auth: PlayAuth<'_>,
    path: &str,
    params: &[(&str, String)],
    legacy: bool,
    page_token: Option<&str>,
) -> PlayRequest {
    let mut pairs = params.to_vec();
    if let Some(token) = page_token {
        pairs.push((if legacy { "token" } else { "pageToken" }, token.to_owned()));
    }
    app_request(
        PlayMethod::Get,
        auth,
        &format!("{path}?{}", query(&pairs)),
        None,
    )
}

pub fn list_subscriptions_request(auth: PlayAuth<'_>, page_token: Option<&str>) -> PlayRequest {
    list_request(
        auth,
        "/subscriptions",
        &[("pageSize", "100".to_owned())],
        false,
        page_token,
    )
}

pub fn list_one_time_products_request(auth: PlayAuth<'_>, page_token: Option<&str>) -> PlayRequest {
    list_request(
        auth,
        "/oneTimeProducts",
        &[("pageSize", "100".to_owned())],
        false,
        page_token,
    )
}

pub fn list_in_app_products_request(auth: PlayAuth<'_>, page_token: Option<&str>) -> PlayRequest {
    list_request(
        auth,
        "/inappproducts",
        &[("maxResults", "100".to_owned())],
        true,
        page_token,
    )
}

// ---- Client ------------------------------------------------------------------------------------

/// The Play Developer API over an injected transport.
pub struct PlayApi<T> {
    transport: T,
}

impl<T: PlayTransport> PlayApi<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// One call: parse the JSON (an empty body is `{}`, unreadable JSON is `{}` like the TS), then
    /// classify a non-2xx answer.
    async fn call(
        &self,
        request: PlayRequest,
        package_name: &str,
    ) -> Result<Value, GoogleApiError> {
        let response = self
            .transport
            .send(request)
            .await
            .map_err(GoogleApiError::transient)?;
        let value = if response.body.trim().is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str(&response.body).unwrap_or_else(|_| Value::Object(Map::new()))
        };
        if (200..300).contains(&response.status) {
            Ok(value)
        } else {
            Err(classify_error(response.status, &value, package_name))
        }
    }

    pub async fn get_subscription_v2(
        &self,
        auth: PlayAuth<'_>,
        token: &str,
    ) -> Result<SubscriptionPurchaseV2, GoogleApiError> {
        let request = subscription_v2_request(auth, token);
        parse_value(self.call(request, auth.package_name).await?)
    }

    /// v1 `subscriptions.get`: only used for `autoResumeTimeMillis` of a scheduled pause.
    pub async fn get_subscription_v1(
        &self,
        auth: PlayAuth<'_>,
        subscription_id: &str,
        token: &str,
    ) -> Result<SubscriptionV1, GoogleApiError> {
        let request = subscription_v1_request(auth, subscription_id, token);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn acknowledge_subscription(
        &self,
        auth: PlayAuth<'_>,
        subscription_id: &str,
        token: &str,
    ) -> Result<(), GoogleApiError> {
        let request = acknowledge_subscription_request(auth, subscription_id, token);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    pub async fn get_product(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
        token: &str,
    ) -> Result<ProductPurchase, GoogleApiError> {
        let request = product_request(auth, product_id, token);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn acknowledge_product(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
        token: &str,
    ) -> Result<(), GoogleApiError> {
        let request = acknowledge_product_request(auth, product_id, token);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    pub async fn revoke_subscription(
        &self,
        auth: PlayAuth<'_>,
        token: &str,
    ) -> Result<(), GoogleApiError> {
        let request = revoke_subscription_request(auth, token);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    pub async fn cancel_subscription(
        &self,
        auth: PlayAuth<'_>,
        token: &str,
    ) -> Result<(), GoogleApiError> {
        let request = cancel_subscription_request(auth, token);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    pub async fn defer_subscription(
        &self,
        auth: PlayAuth<'_>,
        token: &str,
        etag: &str,
        seconds: f64,
    ) -> Result<(), GoogleApiError> {
        let request = defer_subscription_request(auth, token, etag, seconds);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    pub async fn refund_order(
        &self,
        auth: PlayAuth<'_>,
        order_id: &str,
        revoke: bool,
    ) -> Result<(), GoogleApiError> {
        let request = refund_order_request(auth, order_id, revoke);
        self.call(request, auth.package_name).await?;
        Ok(())
    }

    /// `purchases.voidedpurchases.list`, following pagination up to `max_pages`.
    pub async fn list_voided_purchases(
        &self,
        auth: PlayAuth<'_>,
        filters: &VoidedPurchasesQuery,
        max_pages: usize,
    ) -> Result<Vec<VoidedPurchase>, GoogleApiError> {
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        for _ in 0..max_pages {
            let request = voided_purchases_request(auth, filters, page_token.as_deref());
            let page: VoidedPurchasesResponse =
                parse_value(self.call(request, auth.package_name).await?)?;
            out.extend(page.voided_purchases.unwrap_or_default());
            page_token = page
                .token_pagination
                .and_then(|pagination| pagination.next_page_token);
            if page_token.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// `orders.batchGet`: order id → purchase token (and the rest of each Order), 100 ids per call.
    pub async fn batch_get_orders(
        &self,
        auth: PlayAuth<'_>,
        order_ids: &[String],
    ) -> Result<Vec<Order>, GoogleApiError> {
        let mut out = Vec::new();
        for chunk in order_ids.chunks(100) {
            let ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let request = batch_get_orders_request(auth, &ids);
            let page: OrdersResponse = parse_value(self.call(request, auth.package_name).await?)?;
            out.extend(page.orders.unwrap_or_default());
        }
        Ok(out)
    }

    /// The app's default listing language, read from a throwaway edit.
    pub async fn default_language(&self, auth: PlayAuth<'_>) -> Result<String, GoogleApiError> {
        let edit: Edit = parse_value(
            self.call(open_edit_request(auth), auth.package_name)
                .await?,
        )?;
        let Some(edit_id) = edit.id else {
            return Err(GoogleApiError::transient("Google did not open an edit."));
        };
        let details = self
            .call(edit_details_request(auth, &edit_id), auth.package_name)
            .await;
        // The edit is thrown away whether or not reading it worked (`finally`).
        let _ = self
            .call(delete_edit_request(auth, &edit_id), auth.package_name)
            .await;
        let details: EditDetails = parse_value(details?)?;
        Ok(details
            .default_language
            .filter(|language| !language.is_empty())
            .unwrap_or_else(|| "en-US".to_owned()))
    }

    pub async fn create_subscription(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
        listing: &PlayListing,
    ) -> Result<PlaySubscription, GoogleApiError> {
        let request = create_subscription_request(auth, product_id, listing);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn get_subscription(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
    ) -> Result<PlaySubscription, GoogleApiError> {
        let request = subscription_request(auth, product_id);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn patch_subscription_base_plans(
        &self,
        auth: PlayAuth<'_>,
        subscription: &PlaySubscription,
    ) -> Result<PlaySubscription, GoogleApiError> {
        let request = patch_subscription_base_plans_request(auth, subscription);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn create_subscription_with_base_plans(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
        listing: &PlayListing,
        base_plans: &[PlayBasePlan],
    ) -> Result<PlaySubscription, GoogleApiError> {
        let request =
            create_subscription_with_base_plans_request(auth, product_id, listing, base_plans);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn activate_base_plan(
        &self,
        auth: PlayAuth<'_>,
        product_id: &str,
        base_plan_id: &str,
    ) -> Result<PlaySubscription, GoogleApiError> {
        let request = activate_base_plan_request(auth, product_id, base_plan_id);
        parse_value(self.call(request, auth.package_name).await?)
    }

    pub async fn convert_region_prices(
        &self,
        auth: PlayAuth<'_>,
        price: &Money,
    ) -> Result<ConvertRegionPricesResponse, GoogleApiError> {
        let request = convert_region_prices_request(auth, price);
        parse_value(self.call(request, auth.package_name).await?)
    }

    async fn list_pages(
        &self,
        auth: PlayAuth<'_>,
        path: &str,
        field: &str,
        params: &[(&str, String)],
        legacy: bool,
        max_pages: usize,
    ) -> Result<Listed<Value>, GoogleApiError> {
        let mut items = Vec::new();
        let mut page_token: Option<String> = None;
        for _ in 0..max_pages {
            let request = list_request(auth, path, params, legacy, page_token.as_deref());
            let value = self.call(request, auth.package_name).await?;
            if let Some(array) = value.get(field).and_then(Value::as_array) {
                items.extend(array.iter().cloned());
            }
            page_token = if legacy {
                value
                    .pointer("/tokenPagination/nextPageToken")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                value
                    .get("nextPageToken")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if page_token.is_none() {
                return Ok(Listed {
                    items,
                    truncated: false,
                });
            }
        }
        Ok(Listed {
            items,
            truncated: true,
        })
    }

    /// `monetization.subscriptions.list`: every subscription with its base plans.
    pub async fn list_subscriptions(
        &self,
        auth: PlayAuth<'_>,
        max_pages: usize,
    ) -> Result<Listed<PlaySubscription>, GoogleApiError> {
        let listed = self
            .list_pages(
                auth,
                "/subscriptions",
                "subscriptions",
                &[("pageSize", "100".to_owned())],
                false,
                max_pages,
            )
            .await?;
        Ok(Listed {
            items: parse_items(listed.items)?,
            truncated: listed.truncated,
        })
    }

    /// `monetization.onetimeproducts.list`: one-time products with their purchase options.
    pub async fn list_one_time_products(
        &self,
        auth: PlayAuth<'_>,
        max_pages: usize,
    ) -> Result<Listed<PlayOneTimeProduct>, GoogleApiError> {
        let listed = self
            .list_pages(
                auth,
                "/oneTimeProducts",
                "oneTimeProducts",
                &[("pageSize", "100".to_owned())],
                false,
                max_pages,
            )
            .await?;
        Ok(Listed {
            items: parse_items(listed.items)?,
            truncated: listed.truncated,
        })
    }

    /// `inappproducts.list` (legacy): managed products and, before base plans, subscriptions.
    pub async fn list_in_app_products(
        &self,
        auth: PlayAuth<'_>,
        max_pages: usize,
    ) -> Result<Listed<PlayInAppProduct>, GoogleApiError> {
        let listed = self
            .list_pages(
                auth,
                "/inappproducts",
                "inappproduct",
                &[("maxResults", "100".to_owned())],
                true,
                max_pages,
            )
            .await?;
        Ok(Listed {
            items: parse_items(listed.items)?,
            truncated: listed.truncated,
        })
    }
}

fn parse_value<T: DeserializeOwned>(value: Value) -> Result<T, GoogleApiError> {
    serde_json::from_value(value).map_err(|error| {
        GoogleApiError::transient(format!(
            "Google answered a body this client cannot read: {error}"
        ))
    })
}

fn parse_items<T: DeserializeOwned>(items: Vec<Value>) -> Result<Vec<T>, GoogleApiError> {
    items.into_iter().map(parse_value).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::test_support::{at, millis, t0};
    use std::cell::RefCell;
    use std::future::Future;

    const PKG: &str = "com.example.scanner";
    const TOKEN: &str = "ya29.test-token";

    fn api_url() -> String {
        format!("{ANDROID_PUBLISHER}/applications/{PKG}")
    }

    #[derive(Default)]
    struct FakeTransport {
        responses: RefCell<Vec<Result<PlayResponse, String>>>,
        requests: RefCell<Vec<PlayRequest>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<PlayResponse>) -> Self {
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

        fn requests(&self) -> Vec<PlayRequest> {
            self.requests.borrow().clone()
        }
    }

    impl PlayTransport for FakeTransport {
        fn send(&self, request: PlayRequest) -> impl Future<Output = Result<PlayResponse, String>> {
            self.requests.borrow_mut().push(request);
            let response = self.responses.borrow_mut().remove(0);
            async move { response }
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

    fn test_api(responses: Vec<PlayResponse>) -> PlayApi<FakeTransport> {
        PlayApi::new(FakeTransport::new(responses))
    }

    fn auth() -> PlayAuth<'static> {
        PlayAuth {
            package_name: PKG,
            access_token: TOKEN,
        }
    }

    fn json_response(status: u16, body: &str) -> PlayResponse {
        PlayResponse::json(status, body)
    }

    #[test]
    fn orders_batch_get_maps_order_ids_to_purchase_tokens() {
        let api = test_api(vec![json_response(
            200,
            r#"{"orders":[{"orderId":"GPA.1111-2222-3333-44444","purchaseToken":"tok_a"},{"orderId":"GPA.5555-6666-7777-88888..2","purchaseToken":"tok_b"}]}"#,
        )]);
        let ids = vec![
            "GPA.1111-2222-3333-44444".to_owned(),
            "GPA.5555-6666-7777-88888..2".to_owned(),
            "GPA.missing".to_owned(),
        ];
        let orders = block_on(api.batch_get_orders(auth(), &ids)).expect("answers");
        let map: BTreeMap<&str, &str> = orders
            .iter()
            .filter_map(|order| Some((order.order_id.as_str(), order.purchase_token.as_deref()?)))
            .collect();
        assert_eq!(
            map,
            BTreeMap::from([
                ("GPA.1111-2222-3333-44444", "tok_a"),
                ("GPA.5555-6666-7777-88888..2", "tok_b"),
            ])
        );
        let request = api.transport().requests().remove(0);
        assert_eq!(request.method, PlayMethod::Get);
        assert_eq!(
            request.url,
            format!(
                "{}/orders:batchGet?orderIds=GPA.1111-2222-3333-44444&orderIds=GPA.5555-6666-7777-88888..2&orderIds=GPA.missing",
                api_url()
            )
        );
        assert_eq!(request.access_token, TOKEN);
    }

    #[test]
    fn a_play_error_is_classified_for_the_sdk() {
        let case = |status: u16, reason: &str, message: &str| {
            let body = json!({
                "error": {
                    "code": status,
                    "message": message,
                    "errors": [{"reason": reason, "message": message}],
                }
            })
            .to_string();
            let api = test_api(vec![json_response(status, &body)]);
            block_on(api.get_subscription_v2(auth(), "tok")).expect_err("fails")
        };

        let error = case(404, "notFound", "The purchase token was not found.");
        assert_eq!(error.kind, GoogleErrorKind::InvalidToken);
        assert_eq!(error.status, 404);
        assert_eq!(error.reason.as_deref(), Some("notFound"));
        assert_eq!(error.rc_answer().status, 400);
        assert_eq!(error.rc_answer().code, RC_INVALID_RECEIPT);
        assert!(
            error
                .rc_answer()
                .message
                .starts_with("The Google Play purchase token is not valid")
        );

        assert_eq!(
            case(410, "gone", "expired too long").kind,
            GoogleErrorKind::InvalidToken
        );
        let error = case(
            403,
            "permissionDenied",
            "The current user has insufficient permissions",
        );
        assert_eq!(error.kind, GoogleErrorKind::Credentials);
        assert!(error.message.contains("Play Console"));
        assert_eq!(
            case(403, "rateLimitExceeded", "slow down").kind,
            GoogleErrorKind::Transient
        );
        assert_eq!(
            case(403, "quotaExceeded", "quota").kind,
            GoogleErrorKind::Transient
        );
        assert_eq!(
            case(429, "tooManyRequests", "slow down").kind,
            GoogleErrorKind::Transient
        );
        assert_eq!(
            case(500, "backendError", "backend error").kind,
            GoogleErrorKind::Transient
        );
        assert_eq!(
            case(503, "unavailable", "unavailable").kind,
            GoogleErrorKind::Transient
        );
        assert_eq!(
            case(409, "alreadyExists", "conflict").kind,
            GoogleErrorKind::Conflict
        );
        let error = case(401, "authError", "invalid credentials");
        assert_eq!(error.kind, GoogleErrorKind::Credentials);
        assert!(error.message.contains("service account"));
        let error = case(404, "applicationNotFound", "app not found");
        assert_eq!(error.kind, GoogleErrorKind::Credentials);
        assert!(error.message.contains(PKG));

        let transient = GoogleApiError::transient("Google answered 500");
        assert_eq!(transient.rc_answer().status, 503);
        assert_eq!(transient.rc_answer().code, RC_STORE_PROBLEM);
    }

    #[test]
    fn a_transport_error_is_transient() {
        let api = PlayApi::new(FakeTransport::failing("request timed out"));
        let error = block_on(api.get_subscription_v2(auth(), "tok")).expect_err("fails");
        assert_eq!(error.kind, GoogleErrorKind::Transient);
        assert_eq!(error.message, "request timed out");
        assert_eq!(error.status, 0);
    }

    #[test]
    fn purchase_urls_are_encoded_and_acknowledgements_send_an_empty_json_body() {
        let api = test_api(vec![
            json_response(200, "{}"),
            PlayResponse::empty(204),
            PlayResponse::empty(204),
            json_response(200, r#"{"purchaseState":0}"#),
            json_response(200, r#"{"autoResumeTimeMillis":"1790000000000"}"#),
        ]);
        block_on(api.get_subscription_v2(auth(), "tok:1/a b")).expect("subscription");
        block_on(api.acknowledge_subscription(auth(), "pro", "tok_pro_1")).expect("ack");
        block_on(api.acknowledge_product(auth(), "lifetime_unlock", "tok_life")).expect("ack");
        block_on(api.get_product(auth(), "coins_100", "tok_coins")).expect("product");
        block_on(api.get_subscription_v1(auth(), "pro", "tok_pro_1")).expect("v1");

        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!(
                "{}/purchases/subscriptionsv2/tokens/tok%3A1%2Fa%20b",
                api_url()
            )
        );
        assert_eq!(
            requests[1].url,
            format!(
                "{}/purchases/subscriptions/pro/tokens/tok_pro_1:acknowledge",
                api_url()
            )
        );
        assert_eq!(requests[1].method, PlayMethod::Post);
        assert_eq!(requests[1].body.as_deref(), Some("{}"));
        assert_eq!(
            requests[2].url,
            format!(
                "{}/purchases/products/lifetime_unlock/tokens/tok_life:acknowledge",
                api_url()
            )
        );
        assert_eq!(
            requests[3].url,
            format!(
                "{}/purchases/products/coins_100/tokens/tok_coins",
                api_url()
            )
        );
        assert_eq!(
            requests[4].url,
            format!("{}/purchases/subscriptions/pro/tokens/tok_pro_1", api_url())
        );
        for request in &requests {
            assert_eq!(request.access_token, TOKEN);
        }
    }

    #[test]
    fn subscription_controls_send_the_developer_api_bodies() {
        let api = test_api(vec![
            PlayResponse::empty(200),
            PlayResponse::empty(200),
            PlayResponse::empty(200),
            PlayResponse::empty(200),
        ]);
        block_on(api.revoke_subscription(auth(), "tok")).expect("revoke");
        block_on(api.cancel_subscription(auth(), "tok")).expect("cancel");
        block_on(api.defer_subscription(auth(), "tok", "etag-1", 1.5)).expect("defer");
        block_on(api.refund_order(auth(), "GPA.1234-5678-9012-34567", true)).expect("refund");

        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{}/purchases/subscriptionsv2/tokens/tok:revoke", api_url())
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[0].body.as_deref().expect("body"))
                .expect("json"),
            json!({"revocationContext": {"fullRefund": {}}})
        );
        assert_eq!(
            requests[1].url,
            format!("{}/purchases/subscriptionsv2/tokens/tok:cancel", api_url())
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[1].body.as_deref().expect("body"))
                .expect("json"),
            json!({"cancellationContext": {"cancellationType": "DEVELOPER_REQUESTED_STOP_PAYMENTS"}})
        );
        assert_eq!(
            requests[2].url,
            format!("{}/purchases/subscriptionsv2/tokens/tok:defer", api_url())
        );
        // `Math.round(1.5)` is 2 in JavaScript.
        assert_eq!(
            serde_json::from_str::<Value>(requests[2].body.as_deref().expect("body"))
                .expect("json"),
            json!({"deferralContext": {"etag": "etag-1", "deferDuration": "2s"}})
        );
        assert_eq!(
            requests[3].url,
            format!(
                "{}/orders/GPA.1234-5678-9012-34567:refund?revoke=true",
                api_url()
            )
        );
        assert_eq!(requests[3].body.as_deref(), Some(""));
    }

    #[test]
    fn voided_purchases_follow_pagination_and_send_the_filters() {
        let api = test_api(vec![
            json_response(
                200,
                r#"{"voidedPurchases":[{"purchaseToken":"tok_a","orderId":"GPA.A","voidedTimeMillis":"1790000000000"}],"tokenPagination":{"nextPageToken":"p2"}}"#,
            ),
            json_response(
                200,
                r#"{"voidedPurchases":[{"purchaseToken":"tok_b","refundType":1}]}"#,
            ),
        ]);
        let filters = VoidedPurchasesQuery {
            start_time: Some(t0()),
            end_time: Some(at(1)),
            product_type: Some(1),
            max_results: None,
        };
        let voided =
            block_on(api.list_voided_purchases(auth(), &filters, DEFAULT_VOIDED_MAX_PAGES))
                .expect("voided");
        assert_eq!(voided.len(), 2);
        assert_eq!(voided[0].purchase_token, "tok_a");
        assert_eq!(voided[0].order_id.as_deref(), Some("GPA.A"));
        assert_eq!(voided[1].refund_type, Some(1));

        let requests = api.transport().requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].url,
            format!(
                "{}/purchases/voidedpurchases?startTime={}&endTime={}&type=1&maxResults=1000",
                api_url(),
                millis(t0()),
                millis(at(1))
            )
        );
        assert!(requests[1].url.ends_with("&maxResults=1000&token=p2"));
    }

    #[test]
    fn default_language_reads_and_deletes_a_throwaway_edit() {
        let api = test_api(vec![
            json_response(200, r#"{"id":"edit-1"}"#),
            json_response(200, r#"{"defaultLanguage":"fr-FR"}"#),
            PlayResponse::empty(204),
        ]);
        assert_eq!(
            block_on(api.default_language(auth())).expect("language"),
            "fr-FR"
        );
        let requests = api.transport().requests();
        assert_eq!(requests[0].method, PlayMethod::Post);
        assert_eq!(requests[0].url, format!("{}/edits", api_url()));
        assert_eq!(requests[0].body.as_deref(), Some("{}"));
        assert_eq!(
            requests[1].url,
            format!("{}/edits/edit-1/details", api_url())
        );
        assert_eq!(requests[2].method, PlayMethod::Delete);
        assert_eq!(requests[2].url, format!("{}/edits/edit-1", api_url()));
        assert_eq!(requests[2].body, None);

        let api = test_api(vec![
            json_response(200, r#"{"id":"edit-2"}"#),
            json_response(200, "{}"),
            PlayResponse::empty(204),
        ]);
        assert_eq!(
            block_on(api.default_language(auth())).expect("language"),
            "en-US"
        );
    }

    #[test]
    fn default_language_needs_an_edit() {
        let api = test_api(vec![json_response(200, "{}")]);
        let error = block_on(api.default_language(auth())).expect_err("fails");
        assert_eq!(error.kind, GoogleErrorKind::Transient);
        assert!(error.message.contains("did not open an edit"));
        // Nothing to delete: only the failed insert was sent.
        assert_eq!(api.transport().requests().len(), 1);
    }

    #[test]
    fn product_writes_shape_queries_and_bodies() {
        let api = test_api(vec![
            json_response(200, r#"{"productId":"pro"}"#),
            json_response(200, r#"{"productId":"pro"}"#),
            json_response(200, r#"{"productId":"pro"}"#),
            json_response(200, "{}"),
        ]);
        let listing = PlayListing::new("en-US", "Pro");
        block_on(api.create_subscription(auth(), "pro", &listing)).expect("create");
        let subscription: PlaySubscription = serde_json::from_value(json!({
            "productId": "pro",
            "listings": [{"languageCode": "en-US", "title": "Pro"}],
            "basePlans": [{
                "basePlanId": "monthly",
                "autoRenewingBasePlanType": {"billingPeriodDuration": "P1M"},
                "keepMe": {"nested": true}
            }]
        }))
        .expect("subscription");
        block_on(api.patch_subscription_base_plans(auth(), &subscription)).expect("patch");
        block_on(api.activate_base_plan(auth(), "pro", "monthly")).expect("activate");
        block_on(api.convert_region_prices(
            auth(),
            &Money {
                currency_code: Some("USD".to_owned()),
                units: Some("5".to_owned()),
                nanos: Some(0),
            },
        ))
        .expect("convert");

        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!(
                "{}/subscriptions?productId=pro&regionsVersion.version=2022%2F02",
                api_url()
            )
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[0].body.as_deref().expect("body"))
                .expect("json"),
            json!({
                "packageName": PKG,
                "productId": "pro",
                "listings": [{"languageCode": "en-US", "title": "Pro"}],
            })
        );
        assert_eq!(
            requests[1].url,
            format!(
                "{}/subscriptions/pro?updateMask=basePlans&regionsVersion.version=2022%2F02",
                api_url()
            )
        );
        let body: Value =
            serde_json::from_str(requests[1].body.as_deref().expect("body")).expect("json");
        assert_eq!(body["packageName"], json!(PKG));
        // Unknown fields read from Play go back unchanged on a patch.
        assert_eq!(body["basePlans"][0]["keepMe"], json!({"nested": true}));
        assert_eq!(
            requests[2].url,
            format!("{}/subscriptions/pro/basePlans/monthly:activate", api_url())
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[2].body.as_deref().expect("body"))
                .expect("json"),
            json!({"packageName": PKG, "productId": "pro", "basePlanId": "monthly"})
        );
        assert_eq!(
            requests[3].url,
            format!("{}/pricing:convertRegionPrices", api_url())
        );
        assert_eq!(
            serde_json::from_str::<Value>(requests[3].body.as_deref().expect("body"))
                .expect("json"),
            json!({"price": {"currencyCode": "USD", "units": "5", "nanos": 0}})
        );
    }

    #[test]
    fn product_writes_can_create_base_plans() {
        let api = test_api(vec![json_response(200, r#"{"productId":"pro"}"#)]);
        let listing = PlayListing::new("en-US", "Pro");
        let base_plans: Vec<PlayBasePlan> = serde_json::from_value(json!([
            {"basePlanId": "monthly", "autoRenewingBasePlanType": {"billingPeriodDuration": "P1M"}}
        ]))
        .expect("base plans");
        block_on(api.create_subscription_with_base_plans(auth(), "pro", &listing, &base_plans))
            .expect("create");
        let request = api.transport().requests().remove(0);
        let body: Value =
            serde_json::from_str(request.body.as_deref().expect("body")).expect("json");
        assert_eq!(body["basePlans"][0]["basePlanId"], json!("monthly"));
        assert_eq!(
            body["basePlans"][0]["autoRenewingBasePlanType"]["billingPeriodDuration"],
            json!("P1M")
        );
    }

    #[test]
    fn product_lists_follow_each_apis_pagination() {
        let api = test_api(vec![
            json_response(
                200,
                r#"{"subscriptions":[{"productId":"a"}],"nextPageToken":"t2"}"#,
            ),
            json_response(200, r#"{"subscriptions":[{"productId":"b"}]}"#),
        ]);
        let listed =
            block_on(api.list_subscriptions(auth(), DEFAULT_LIST_MAX_PAGES)).expect("list");
        assert_eq!(listed.items.len(), 2);
        assert!(!listed.truncated);
        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{}/subscriptions?pageSize=100", api_url())
        );
        assert_eq!(
            requests[1].url,
            format!("{}/subscriptions?pageSize=100&pageToken=t2", api_url())
        );

        let api = test_api(vec![json_response(
            200,
            r#"{"oneTimeProducts":[{"productId":"coins"}]}"#,
        )]);
        let listed =
            block_on(api.list_one_time_products(auth(), DEFAULT_LIST_MAX_PAGES)).expect("list");
        assert_eq!(listed.items[0].product_id, "coins");
        assert_eq!(
            api.transport().requests()[0].url,
            format!("{}/oneTimeProducts?pageSize=100", api_url())
        );

        let api = test_api(vec![
            json_response(
                200,
                r#"{"inappproduct":[{"sku":"x"}],"tokenPagination":{"nextPageToken":"n"}}"#,
            ),
            json_response(200, r#"{"inappproduct":[]}"#),
        ]);
        let listed =
            block_on(api.list_in_app_products(auth(), DEFAULT_LIST_MAX_PAGES)).expect("list");
        assert_eq!(listed.items.len(), 1);
        assert_eq!(listed.items[0].sku, "x");
        let requests = api.transport().requests();
        assert_eq!(
            requests[0].url,
            format!("{}/inappproducts?maxResults=100", api_url())
        );
        assert_eq!(
            requests[1].url,
            format!("{}/inappproducts?maxResults=100&token=n", api_url())
        );
    }

    #[test]
    fn a_list_reports_when_the_page_cap_was_reached() {
        let api = test_api(vec![json_response(
            200,
            r#"{"subscriptions":[],"nextPageToken":"t2"}"#,
        )]);
        let listed = block_on(api.list_subscriptions(auth(), 1)).expect("list");
        assert!(listed.truncated);
    }

    #[test]
    fn money_converts_like_the_google_wire_values() {
        let money: Money = serde_json::from_value(
            json!({"currencyCode": "USD", "units": "9", "nanos": 990000000}),
        )
        .expect("money");
        let price = money.to_price().expect("price");
        assert_eq!(price.currency, "USD");
        assert!((price.amount - 9.99).abs() < 1e-9);
        assert_eq!(money.micros(), Some(9_990_000));

        let numeric: Money =
            serde_json::from_value(json!({"units": 9, "nanos": 0})).expect("numeric units");
        assert_eq!(numeric.units.as_deref(), Some("9"));

        let built = Money::from_micros(9_990_000, "USD");
        assert_eq!(built.units.as_deref(), Some("9"));
        assert_eq!(built.nanos, Some(990_000_000));
        assert_eq!(
            serde_json::to_value(&built).expect("json"),
            json!({"currencyCode": "USD", "units": "9", "nanos": 990000000})
        );
        assert_eq!(Money::from_micros(1_500, "USD").nanos, Some(1_500_000));
        let negative = Money::from_micros(-1_500_000, "USD");
        assert_eq!(negative.units.as_deref(), Some("-2"));
        assert_eq!(negative.nanos, Some(500_000_000));

        // `Math.round(1.5)` is 2, as JavaScript rounds ties up.
        let rounded = Money {
            units: Some("1".to_owned()),
            nanos: Some(1_500),
            ..Money::default()
        };
        assert_eq!(rounded.micros(), Some(1_000_002));
        assert_eq!(Money::default().micros(), None);
        assert_eq!(Money::default().amount(), None);
        assert_eq!(
            Money {
                units: Some("9".to_owned()),
                ..Money::default()
            }
            .to_price(),
            None
        );
    }

    #[test]
    fn service_account_credentials_are_read_from_either_field_name() {
        let raw = json!({
            "type": "service_account",
            "client_email": "rd@scanner.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nkey\n-----END PRIVATE KEY-----\n",
            "private_key_id": "kid-1",
        });
        let account =
            service_account_of(&json!({"service_account": raw.clone()})).expect("account");
        assert_eq!(account.client_email, "rd@scanner.iam.gserviceaccount.com");
        assert_eq!(account.private_key_id.as_deref(), Some("kid-1"));

        let account =
            service_account_of(&json!({"service_account": raw.to_string()})).expect("string");
        assert_eq!(account.client_email, "rd@scanner.iam.gserviceaccount.com");

        // The sealed field name wins over the plain one.
        let account = service_account_of(&json!({
            "play_service_account_credentials_json": raw.clone(),
            "service_account": {"client_email": "other@example.com", "private_key": "k"},
        }))
        .expect("first field");
        assert_eq!(account.client_email, "rd@scanner.iam.gserviceaccount.com");

        let error = service_account_of(&json!({})).expect_err("missing");
        assert_eq!(error.kind, GoogleErrorKind::Credentials);
        assert!(error.message.contains("no service account"));

        let error =
            service_account_of(&json!({"service_account": "not json"})).expect_err("bad json");
        assert!(error.message.contains("not valid JSON"));

        let error =
            service_account_of(&json!({"service_account": {}})).expect_err("missing fields");
        assert!(error.message.contains("client_email and private_key"));

        assert!(has_service_account(&json!({"service_account": raw})));
        assert!(!has_service_account(&json!({})));
        assert!(!has_service_account(&json!({"service_account": ""})));
        assert!(!has_service_account(&json!({"service_account": null})));
    }

    #[test]
    fn encode_uri_component_matches_javascript() {
        assert_eq!(encode_uri_component("a b/c:d@e+f"), "a%20b%2Fc%3Ad%40e%2Bf");
        assert_eq!(encode_uri_component("AZaz09-_.!~*'()"), "AZaz09-_.!~*'()");
        assert_eq!(encode_uri_component("é"), "%C3%A9");
    }

    #[test]
    fn an_unreadable_body_is_empty_but_a_wrong_shape_is_transient() {
        let api = test_api(vec![json_response(200, "not json")]);
        let subscription =
            block_on(api.get_subscription_v2(auth(), "tok")).expect("empty body is {}");
        assert_eq!(subscription, SubscriptionPurchaseV2::default());

        let api = test_api(vec![json_response(200, r#"{"lineItems":"nope"}"#)]);
        let error = block_on(api.get_subscription_v2(auth(), "tok")).expect_err("wrong shape");
        assert_eq!(error.kind, GoogleErrorKind::Transient);
        assert!(error.message.contains("cannot read"));
    }
}
