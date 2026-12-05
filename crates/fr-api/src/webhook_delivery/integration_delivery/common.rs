//! Shared pieces of the partner payload builders: event accessors, lifecycle concepts, revenue,
//! names, platform detection and the JSON/URL helpers the TypeScript builders use.
//!
//! Source, ported literally: `packages/core/src/integrations/common.ts` (`conceptOf`,
//! `defaultAnalyticsName`, `nameFor`, `attr`, `isSandbox`, `revenueUsd`, `revenueLocal`, `round`,
//! `iso`, `subscriptionStatusOf`, `sha256Hex`, `basicAuth`, `platformOf`, `funnelProperties`,
//! `lifecycleProperties`, `paywallProperties`, `funnelAdContext`, `secretForms`).
//!
//! One deliberate difference: `serde_json`'s map is a `BTreeMap`, so a JSON body this module builds
//! has its members in sorted order where `JSON.stringify` keeps the object literal's order. The
//! bodies are JSON-equal (the partner and the dashboard parse them); only the bytes differ. Numbers
//! are written the way JavaScript prints them ([`number`]), so an integral value is `0`, never `0.0`.

use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// The event object a builder reads: the stored webhook `event` (`{ api_version, event }`'s inner
/// object, `services/events.ts`'s shape).
pub type Event = Map<String, Value>;

/// The lifecycle step an event stands for (`Concept` in the TypeScript). A webhook type maps to one
/// of these first, so trials are named apart from paid purchases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Concept {
    InitialPurchase,
    TrialStarted,
    TrialConverted,
    TrialCancelled,
    Renewal,
    Cancellation,
    Uncancellation,
    NonSubscriptionPurchase,
    SubscriptionPaused,
    Expiration,
    BillingIssue,
    ProductChange,
    Transfer,
    PurchaseRedeemed,
    ExperimentEnrollment,
    RefundReversed,
    Test,
    FunnelViewed,
    FunnelStepCompleted,
    FunnelPurchase,
    PaywallImpression,
    PaywallClose,
    PaywallCancel,
    PaywallExitOffer,
    PaywallComponentInteracted,
    PaywallPurchaseInitiated,
    PaywallPurchaseError,
}

impl Concept {
    /// The TypeScript's spelling (`initial_purchase`, …), as event filters store it.
    pub fn as_str(self) -> &'static str {
        match self {
            Concept::InitialPurchase => "initial_purchase",
            Concept::TrialStarted => "trial_started",
            Concept::TrialConverted => "trial_converted",
            Concept::TrialCancelled => "trial_cancelled",
            Concept::Renewal => "renewal",
            Concept::Cancellation => "cancellation",
            Concept::Uncancellation => "uncancellation",
            Concept::NonSubscriptionPurchase => "non_subscription_purchase",
            Concept::SubscriptionPaused => "subscription_paused",
            Concept::Expiration => "expiration",
            Concept::BillingIssue => "billing_issue",
            Concept::ProductChange => "product_change",
            Concept::Transfer => "transfer",
            Concept::PurchaseRedeemed => "purchase_redeemed",
            Concept::ExperimentEnrollment => "experiment_enrollment",
            Concept::RefundReversed => "refund_reversed",
            Concept::Test => "test",
            Concept::FunnelViewed => "funnel_viewed",
            Concept::FunnelStepCompleted => "funnel_step_completed",
            Concept::FunnelPurchase => "funnel_purchase",
            Concept::PaywallImpression => "paywall_impression",
            Concept::PaywallClose => "paywall_close",
            Concept::PaywallCancel => "paywall_cancel",
            Concept::PaywallExitOffer => "paywall_exit_offer",
            Concept::PaywallComponentInteracted => "paywall_component_interacted",
            Concept::PaywallPurchaseInitiated => "paywall_purchase_initiated",
            Concept::PaywallPurchaseError => "paywall_purchase_error",
        }
    }

    /// `PAYWALL_CONCEPTS.has(c)`.
    pub fn is_paywall(self) -> bool {
        matches!(
            self,
            Concept::PaywallImpression
                | Concept::PaywallClose
                | Concept::PaywallCancel
                | Concept::PaywallExitOffer
                | Concept::PaywallComponentInteracted
                | Concept::PaywallPurchaseInitiated
                | Concept::PaywallPurchaseError
        )
    }

    /// `FUNNEL_CONCEPTS.includes(c)`.
    pub fn is_funnel(self) -> bool {
        matches!(
            self,
            Concept::FunnelViewed | Concept::FunnelStepCompleted | Concept::FunnelPurchase
        )
    }
}

/// `CONCEPTS`, in the TypeScript's order.
pub const CONCEPTS: [Concept; 27] = [
    Concept::InitialPurchase,
    Concept::TrialStarted,
    Concept::TrialConverted,
    Concept::TrialCancelled,
    Concept::Renewal,
    Concept::Cancellation,
    Concept::Uncancellation,
    Concept::NonSubscriptionPurchase,
    Concept::SubscriptionPaused,
    Concept::Expiration,
    Concept::BillingIssue,
    Concept::ProductChange,
    Concept::Transfer,
    Concept::PurchaseRedeemed,
    Concept::ExperimentEnrollment,
    Concept::RefundReversed,
    Concept::Test,
    Concept::FunnelViewed,
    Concept::FunnelStepCompleted,
    Concept::FunnelPurchase,
    Concept::PaywallImpression,
    Concept::PaywallClose,
    Concept::PaywallCancel,
    Concept::PaywallExitOffer,
    Concept::PaywallComponentInteracted,
    Concept::PaywallPurchaseInitiated,
    Concept::PaywallPurchaseError,
];

/// `conceptOf(e)`.
pub fn concept_of(event: &Event) -> Option<Concept> {
    let trial = event.get("period_type").and_then(Value::as_str) == Some("TRIAL");
    let event_type = event.get("type").and_then(Value::as_str)?;
    Some(match event_type {
        "INITIAL_PURCHASE" => {
            if trial {
                Concept::TrialStarted
            } else {
                Concept::InitialPurchase
            }
        }
        "RENEWAL" => {
            if truthy(event.get("is_trial_conversion")) {
                Concept::TrialConverted
            } else {
                Concept::Renewal
            }
        }
        "CANCELLATION" => {
            if trial {
                Concept::TrialCancelled
            } else {
                Concept::Cancellation
            }
        }
        "UNCANCELLATION" => Concept::Uncancellation,
        "NON_RENEWING_PURCHASE" => Concept::NonSubscriptionPurchase,
        "SUBSCRIPTION_PAUSED" => Concept::SubscriptionPaused,
        "EXPIRATION" => Concept::Expiration,
        "BILLING_ISSUE" => Concept::BillingIssue,
        "PRODUCT_CHANGE" => Concept::ProductChange,
        "TRANSFER" => Concept::Transfer,
        "PURCHASE_REDEEMED" => Concept::PurchaseRedeemed,
        "EXPERIMENT_ENROLLMENT" => Concept::ExperimentEnrollment,
        "REFUND_REVERSED" => Concept::RefundReversed,
        "TEST" => Concept::Test,
        "FUNNEL_VIEWED" => Concept::FunnelViewed,
        "FUNNEL_STEP_COMPLETED" => Concept::FunnelStepCompleted,
        "FUNNEL_PURCHASE" => Concept::FunnelPurchase,
        "PAYWALL_IMPRESSION" => Concept::PaywallImpression,
        "PAYWALL_CLOSE" => Concept::PaywallClose,
        "PAYWALL_CANCEL" => Concept::PaywallCancel,
        "PAYWALL_EXIT_OFFER" => Concept::PaywallExitOffer,
        "PAYWALL_COMPONENT_INTERACTED" => Concept::PaywallComponentInteracted,
        "PAYWALL_PURCHASE_INITIATED" => Concept::PaywallPurchaseInitiated,
        "PAYWALL_PURCHASE_ERROR" => Concept::PaywallPurchaseError,
        _ => return None,
    })
}

/// `defaultAnalyticsName(c)`: `rc_<step>_event`, paywall events keep their SDK names.
pub fn default_analytics_name(concept: Concept) -> String {
    if concept.is_paywall() {
        return concept.as_str().to_owned();
    }
    match concept {
        Concept::PurchaseRedeemed => "rc_purchase_redeemed".to_owned(),
        Concept::FunnelViewed | Concept::FunnelStepCompleted | Concept::FunnelPurchase => {
            format!("fr_{}", concept.as_str())
        }
        Concept::NonSubscriptionPurchase => "rc_non_subscription_purchase_event".to_owned(),
        _ => format!("rc_{}_event", concept.as_str()),
    }
}

/// `nameFor`: the event name override for the step when it is set and not blank, else the default.
pub fn name_for(
    concept: Concept,
    default: impl Fn(Concept) -> Option<String>,
    overrides: &Map<String, Value>,
) -> String {
    let overridden = overrides
        .get(concept.as_str())
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    overridden
        .or_else(|| default(concept))
        .unwrap_or_else(|| default_analytics_name(concept))
}

/// A customer attribute's value from the event's `subscriber_attributes` (`attr`): a non-blank
/// string, as stored (not trimmed).
pub fn attr(event: &Event, key: &str) -> Option<String> {
    let attributes = event.get("subscriber_attributes")?.as_object()?;
    let value = attributes.get(key)?;
    let value = value.as_object()?.get("value")?.as_str()?;
    (!value.trim().is_empty()).then(|| value.to_owned())
}

/// `isSandbox(e)`.
pub fn is_sandbox(event: &Event) -> bool {
    event.get("environment").and_then(Value::as_str) == Some("SANDBOX")
}

/// `round(n)`.
pub fn round(value: f64) -> f64 {
    js_round(value * 1e6) / 1e6
}

/// `Math.round`: half toward positive infinity (`-0.5` is `-0`).
fn js_round(value: f64) -> f64 {
    if value.is_finite() {
        (value + 0.5).floor()
    } else {
        value
    }
}

/// Revenue in USD for the event, as the integration's sales-reporting setting asks.
pub fn revenue_usd(event: &Event, reporting: Option<&str>) -> f64 {
    let price = number(event.get("price")).unwrap_or(0.0);
    if reporting != Some("proceeds") {
        return round(price);
    }
    let commission = number(event.get("commission_percentage")).unwrap_or(0.0);
    let tax = number(event.get("tax_percentage")).unwrap_or(0.0);
    round(price * (1.0 - commission - tax))
}

/// The same in the currency the customer paid in (`price_in_purchased_currency`).
pub fn revenue_local(event: &Event, reporting: Option<&str>) -> f64 {
    let price = number(event.get("price_in_purchased_currency")).unwrap_or(0.0);
    if reporting != Some("proceeds") {
        return round(price);
    }
    let commission = number(event.get("commission_percentage")).unwrap_or(0.0);
    let tax = number(event.get("tax_percentage")).unwrap_or(0.0);
    round(price * (1.0 - commission - tax))
}

/// `typeof value === "number" && Number.isFinite(value)`.
pub fn number(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

/// `typeof value === "number"` as a whole millisecond count.
pub fn millis(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        _ => None,
    }
}

/// A JSON number written the way JavaScript prints it: an integral value without a fractional part.
pub fn number_value(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `String(value)` for the values an event carries (`null`/`undefined` → `None`).
pub fn text(event: &Event, key: &str) -> Option<String> {
    match event.get(key)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

/// `value ?? fallback` for a string field.
pub fn text_or(event: &Event, key: &str, fallback: &str) -> String {
    text(event, key).unwrap_or_else(|| fallback.to_owned())
}

/// `String(e.app_user_id ?? e.original_app_user_id ?? "")`.
pub fn app_user_id(event: &Event) -> String {
    text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default()
}

/// `isAnonymous` (`packages/core/src/ids.ts`): `$RCAnonymousID:…` and the SDK's anonymous prefixes.
pub fn is_anonymous(app_user_id: &str) -> bool {
    app_user_id.starts_with("$RCAnonymousID:") || app_user_id.starts_with("$RCAnonymousID")
}

/// `iso(ms)`: `new Date(ms).toISOString()` without the milliseconds, or `None` for an unusable time.
pub fn iso(ms: Option<i64>) -> Option<String> {
    let ms = ms?;
    if ms.unsigned_abs() > 8_640_000_000_000_000 {
        return None;
    }
    let at = DateTime::<Utc>::from_timestamp_millis(ms)?;
    Some(at.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// `new Date(ms).toISOString()`: with milliseconds.
pub fn iso_millis(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(at) => at.to_rfc3339_opts(SecondsFormat::Millis, true),
        None => String::new(),
    }
}

/// `.slice(0, 19)` of an ISO string: `2026-09-21T14:13:20`, Airship's `occurred` and Mixpanel's
/// `$transactions.$time`.
pub fn iso_without_zone(ms: i64) -> String {
    iso_millis(ms).chars().take(19).collect()
}

/// `subscriptionStatusOf(e)`: the status after the event, for `rc_subscription_status`.
pub fn subscription_status_of(event: &Event) -> Option<&'static str> {
    let concept = concept_of(event)?;
    let trial = event.get("period_type").and_then(Value::as_str) == Some("TRIAL");
    let promotional = event.get("store").and_then(Value::as_str) == Some("PROMOTIONAL")
        || event.get("period_type").and_then(Value::as_str) == Some("PROMOTIONAL");
    Some(match concept {
        Concept::TrialStarted => "trial",
        Concept::InitialPurchase
        | Concept::Renewal
        | Concept::TrialConverted
        | Concept::Uncancellation
        | Concept::ProductChange => {
            if promotional {
                "promotional"
            } else if trial {
                "trial"
            } else if event.get("period_type").and_then(Value::as_str) == Some("INTRO") {
                "intro"
            } else {
                "active"
            }
        }
        Concept::TrialCancelled => "cancelled_trial",
        Concept::Cancellation => {
            if event.get("cancel_reason").and_then(Value::as_str) == Some("CUSTOMER_SUPPORT") {
                "expired"
            } else {
                "cancelled"
            }
        }
        Concept::BillingIssue => {
            if trial {
                "grace_period_trial"
            } else {
                "grace_period"
            }
        }
        Concept::Expiration => {
            if promotional {
                "expired_promotional"
            } else {
                "expired"
            }
        }
        Concept::SubscriptionPaused => "paused",
        _ => return None,
    })
}

/// The platform the event's app runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Ios,
    Android,
    Web,
    Other,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Ios => "ios",
            Platform::Android => "android",
            Platform::Web => "web",
            Platform::Other => "other",
        }
    }
}

/// `platformOf(store, sdkPlatform)`: a Test Store purchase takes the platform the SDK last reported
/// (`x-platform`).
pub fn platform_of(store: Option<&str>, sdk_platform: Option<&str>) -> Platform {
    let store = store.unwrap_or("");
    if store == "TEST_STORE" {
        let platform = sdk_platform.unwrap_or("").trim().to_lowercase();
        if ["ios", "ipados", "macos", "tvos", "watchos", "visionos"].contains(&platform.as_str()) {
            return Platform::Ios;
        }
        return if platform == "android" {
            Platform::Android
        } else {
            Platform::Other
        };
    }
    match store {
        "APP_STORE" | "MAC_APP_STORE" => Platform::Ios,
        "PLAY_STORE" => Platform::Android,
        "STRIPE" | "RC_BILLING" | "PADDLE" => Platform::Web,
        _ => Platform::Other,
    }
}

/// `revenueUsd` when the event has `price`, as an optional number (BigQuery's `price_usd`).
pub fn price_of(event: &Event) -> Option<f64> {
    number(event.get("price"))
}

/// `lifecycleProperties(e, reporting)`: the common event properties the analytics tools receive.
pub fn lifecycle_properties(event: &Event, reporting: Option<&str>) -> Map<String, Value> {
    let mut properties = Map::new();
    let insert = |properties: &mut Map<String, Value>, key: &str, value: Value| {
        properties.insert(key.to_owned(), value);
    };
    insert(
        &mut properties,
        "app_user_id",
        event.get("app_user_id").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "original_app_user_id",
        event
            .get("original_app_user_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "aliases",
        event.get("aliases").cloned().unwrap_or_else(|| json!([])),
    );
    insert(
        &mut properties,
        "product_id",
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "period_type",
        event.get("period_type").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "purchased_at",
        iso(millis(event.get("purchased_at_ms"))).map_or(Value::Null, Value::from),
    );
    insert(
        &mut properties,
        "expiration_at",
        iso(millis(event.get("expiration_at_ms"))).map_or(Value::Null, Value::from),
    );
    insert(
        &mut properties,
        "environment",
        event.get("environment").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "store",
        event.get("store").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "entitlement_id",
        event.get("entitlement_id").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "entitlement_ids",
        event.get("entitlement_ids").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "presented_offering_id",
        event
            .get("presented_offering_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "transaction_id",
        event.get("transaction_id").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "original_transaction_id",
        event
            .get("original_transaction_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "country_code",
        event.get("country_code").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "currency",
        event.get("currency").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "revenue",
        number_value(revenue_usd(event, reporting)),
    );
    insert(
        &mut properties,
        "app_id",
        event.get("app_id").cloned().unwrap_or(Value::Null),
    );
    insert(
        &mut properties,
        "subscriber_attributes",
        event
            .get("subscriber_attributes")
            .cloned()
            .unwrap_or_else(|| json!({})),
    );
    for key in ["cancel_reason", "expiration_reason", "new_product_id"] {
        if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
            insert(&mut properties, key, value.clone());
        }
    }
    if let Some(auto_resume) = event.get("auto_resume_at_ms") {
        insert(
            &mut properties,
            "auto_resume_at",
            iso(millis(Some(auto_resume))).map_or(Value::Null, Value::from),
        );
    }
    if let Some(value) = event.get("is_trial_conversion") {
        insert(&mut properties, "is_trial_conversion", value.clone());
    }
    if let Some(value) = event.get("offer_code").filter(|value| !value.is_null()) {
        insert(&mut properties, "offer_code", value.clone());
    }
    if event.get("type").and_then(Value::as_str) == Some("TRANSFER") {
        insert(
            &mut properties,
            "transferred_from",
            event
                .get("transferred_from")
                .cloned()
                .unwrap_or_else(|| json!([])),
        );
        insert(
            &mut properties,
            "transferred_to",
            event
                .get("transferred_to")
                .cloned()
                .unwrap_or_else(|| json!([])),
        );
    }
    properties
}

/// The fields a paywall event carries, in the order the analytics tools receive them.
pub const PAYWALL_EVENT_FIELDS: [&str; 38] = [
    "paywall_id",
    "paywall_name",
    "paywall_revision",
    "offering_id",
    "session_id",
    "display_mode",
    "dark_mode",
    "locale",
    "source",
    "placement_identifier",
    "targeting_revision",
    "targeting_rule_id",
    "workflow_id",
    "exit_offer_type",
    "exit_offering_id",
    "package_id",
    "product_id",
    "error_code",
    "error_message",
    "component_type",
    "component_name",
    "component_value",
    "component_url",
    "origin_index",
    "destination_index",
    "default_index",
    "origin_context_name",
    "destination_context_name",
    "origin_package_id",
    "destination_package_id",
    "default_package_id",
    "origin_product_id",
    "destination_product_id",
    "default_product_id",
    "current_package_id",
    "resulting_package_id",
    "current_product_id",
    "resulting_product_id",
];

/// `paywallProperties(e)`: the paywall fields plus who and where. No revenue.
pub fn paywall_properties(event: &Event) -> Map<String, Value> {
    let mut properties = Map::new();
    for key in PAYWALL_EVENT_FIELDS {
        if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    for key in ["sdk_version", "platform_version"] {
        if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    for key in [
        "environment",
        "store",
        "app_id",
        "app_user_id",
        "original_app_user_id",
    ] {
        properties.insert(
            key.to_owned(),
            event.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    properties.insert(
        "subscriber_attributes".to_owned(),
        event
            .get("subscriber_attributes")
            .cloned()
            .unwrap_or_else(|| json!({})),
    );
    properties
}

/// `funnelProperties(e)`: the funnel, step, answer and `utm_*` fields of a funnel event.
pub fn funnel_properties(event: &Event) -> Map<String, Value> {
    let mut properties = Map::new();
    if !event
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|event_type| event_type.starts_with("FUNNEL_"))
    {
        return properties;
    }
    for key in [
        "funnel_id",
        "funnel_name",
        "funnel_slug",
        "session_id",
        "step_id",
        "step_type",
        "step_index",
        "answer",
        "product_id",
        "package",
    ] {
        if let Some(value) = event.get(key) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in event {
        if key.starts_with("utm_") {
            properties.insert(key.clone(), value.clone());
        }
    }
    properties
}

/// What an ad network needs from a funnel event to match a web visitor (`funnelAdContext`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FunnelAdContext {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub page_url: Option<String>,
    pub click_ids: BTreeMap<String, String>,
    pub utm: BTreeMap<String, String>,
    pub revenue: f64,
    pub email_step: bool,
}

/// `funnelAdContext(e)`.
pub fn funnel_ad_context(event: &Event) -> FunnelAdContext {
    let string = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let mut click_ids = BTreeMap::new();
    if let Some(map) = event.get("click_ids").and_then(Value::as_object) {
        for (key, value) in map {
            if let Some(value) = value.as_str() {
                click_ids.insert(key.clone(), value.to_owned());
            }
        }
    }
    let mut utm = BTreeMap::new();
    for (key, value) in event {
        if key.starts_with("utm_")
            && key.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && let Some(value) = value.as_str()
        {
            utm.insert(key.clone(), value.to_owned());
        }
    }
    let revenue = match number(event.get("revenue_usd")) {
        Some(revenue) if revenue > 0.0 => round(revenue),
        _ => 0.0,
    };
    FunnelAdContext {
        ip: string(event.get("client_ip")),
        user_agent: string(event.get("client_user_agent")),
        page_url: string(event.get("page_url")),
        click_ids,
        utm,
        revenue,
        email_step: event.get("step_type").and_then(Value::as_str) == Some("email"),
    }
}

// ---- JSON and URL helpers --------------------------------------------------------------------

/// `JSON.stringify(o)`.
pub fn json_body(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
}

/// `btoa(`${user}:${pass}`)` as `Basic …`.
pub fn basic_auth(user: &str, pass: &str) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {encoded}")
}

/// `btoa(`${user}:`)`.
pub fn basic_auth_user(user: &str) -> String {
    basic_auth(user, "")
}

/// `sha256Hex(s)`.
pub fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `encodeURIComponent`: unreserved characters plus `!'()*-._~` stay literal, everything else is
/// percent-encoded as UTF-8 with upper-case hex digits.
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                *byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(char::from(*byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `new URLSearchParams(pairs).toString()`: the order given, space as `+`, the rest of the
/// application/x-www-form-urlencoded set.
pub fn form_body(pairs: &[(String, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

/// `secretForms(s)`: the forms a secret takes in a request, so the delivery log scrubs it whatever
/// the encoding. Duplicates removed in order.
pub fn secret_forms(secret: &str) -> Vec<String> {
    let mut forms = vec![
        secret.to_owned(),
        encode_uri_component(secret),
        form_body(&[("x".to_owned(), secret.to_owned())])
            .strip_prefix("x=")
            .unwrap_or_default()
            .to_owned(),
    ];
    let mut seen = BTreeMap::new();
    forms.retain(|form| seen.insert(form.clone(), ()).is_none());
    forms
}

/// `Math.abs(n).toFixed(2)` with a leading minus sign (`usd` in Slack and Discord).
pub fn usd(value: f64) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    format!("{sign}${:.2}", value.abs())
}

/// A JavaScript truthiness test for the event's booleans.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Null) | None => false,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(values)) => !values.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `String.prototype.trim` on an optional setting (`typeof s[key] === "string" ? s[key].trim() :
/// ""`).
pub fn setting_text(settings: &Map<String, Value>, key: &str) -> String {
    settings
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

/// `!!String(settings[key] ?? "").trim()`.
pub fn setting_set(settings: &Map<String, Value>, key: &str) -> bool {
    match settings.get(key) {
        Some(Value::String(value)) => !value.trim().is_empty(),
        Some(Value::Null) | None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        _ => false,
    }
}

/// `settings[key]` as an object (the token maps, like Adjust's `event_tokens`).
pub fn setting_object<'a>(
    settings: &'a Map<String, Value>,
    key: &str,
) -> Option<&'a Map<String, Value>> {
    settings.get(key).and_then(Value::as_object)
}

/// `settings.reporting` as the builders pass it around.
pub fn reporting(settings: &Map<String, Value>) -> Option<&str> {
    settings.get("reporting").and_then(Value::as_str)
}

/// `event[key]` as an object.
pub fn object<'a>(event: &'a Event, key: &str) -> Option<&'a Map<String, Value>> {
    event.get(key).and_then(Value::as_object)
}

/// `event[key]` as an array.
pub fn array<'a>(event: &'a Event, key: &str) -> &'a [Value] {
    match event.get(key) {
        Some(Value::Array(values)) => values,
        _ => &[],
    }
}
