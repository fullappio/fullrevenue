//! The Batch D analytics partners: mParticle, Statsig and TelemetryDeck.
//!
//! Sources, ported literally: `packages/core/src/integrations/{mparticle,statsig,telemetrydeck}.ts`.

use serde_json::{Map, Value, json};

use super::common::{
    attr, basic_auth, concept_of, default_analytics_name, is_sandbox, json_body, millis, name_for,
    number_value, reporting, revenue_usd, subscription_status_of, text,
};
use super::{BuildInput, Plan, request, skip};

// ---- mParticle ------------------------------------------------------------------------------

/// `MPARTICLE_HOSTS`.
const MPARTICLE_HOSTS: [(&str, &str); 4] = [
    ("us1", "https://s2s.us1.mparticle.com"),
    ("us2", "https://s2s.us2.mparticle.com"),
    ("eu1", "https://s2s.eu1.mparticle.com"),
    ("au1", "https://s2s.au1.mparticle.com"),
];

/// `MPARTICLE_NAMES`: RevenueCat's default mParticle event names.
pub const MPARTICLE_NAMES: [(&str, &str); 14] = [
    ("initial_purchase", "initial_purchase"),
    ("trial_started", "trial_started"),
    ("trial_converted", "trial_converted"),
    ("trial_cancelled", "trial_cancelled"),
    ("renewal", "renewal"),
    ("cancellation", "cancellation"),
    ("uncancellation", "uncancellation"),
    ("non_subscription_purchase", "non_renewing_purchase"),
    ("subscription_paused", "rc_subscription_paused_event"),
    ("expiration", "expiration"),
    ("billing_issue", "billing_issue"),
    ("product_change", "product_change"),
    ("transfer", "rc_transfer_event"),
    ("test", "rc_test_event"),
];

/// `MPARTICLE_NAMES[c]`.
pub fn mparticle_name(concept: super::common::Concept) -> Option<&'static str> {
    MPARTICLE_NAMES
        .iter()
        .find(|(key, _)| *key == concept.as_str())
        .map(|(_, name)| *name)
}

/// The ATT authorization statuses mParticle accepts.
fn att_status(value: &str) -> Option<&'static str> {
    Some(match value {
        "authorized" => "authorized",
        "denied" => "denied",
        "restricted" => "restricted",
        "notDetermined" => "not_determined",
        _ => return None,
    })
}

/// `String(value)` for a custom attribute.
fn attr_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => (!text.is_empty()).then(|| text.clone()),
        Value::Array(values) => Some(
            values
                .iter()
                .filter_map(|value| match value {
                    Value::String(text) => Some(text.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                })
                .collect::<Vec<_>>()
                .join(","),
        ),
        other => Some(other.to_string()),
    }
}

/// `buildMParticle`.
pub fn build_mparticle(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to mParticle.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to mParticle.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let (Some(key), Some(secret)) = (input.secret("api_key"), input.secret("api_secret")) else {
        return skip("No mParticle server-to-server key and secret are saved.");
    };
    let name = name_for(
        concept,
        |concept| mparticle_name(concept).map(str::to_owned),
        input.event_names,
    );
    let host = input
        .setting("pod")
        .and_then(|pod| {
            MPARTICLE_HOSTS
                .iter()
                .find(|(key, _)| *key == pod)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://s2s.us1.mparticle.com");
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut attrs = Map::new();
    let mut put = |key: &str, value: Option<&Value>| {
        if let Some(text) = value.and_then(attr_text) {
            attrs.insert(key.to_owned(), json!(text));
        }
    };
    put("revenuecat_event", Some(&json!(name)));
    put("revenuecat_event_type", event.get("type"));
    put("revenuecat_product_id", event.get("product_id"));
    put("app_user_id", Some(&json!(app_user_id)));
    put("original_app_user_id", event.get("original_app_user_id"));
    put("aliases", event.get("aliases"));
    put("store", event.get("store"));
    put("environment", event.get("environment"));
    put("period_type", event.get("period_type"));
    put("entitlement_ids", event.get("entitlement_ids"));
    put("presented_offering_id", event.get("presented_offering_id"));
    put("transaction_id", event.get("transaction_id"));
    put(
        "original_transaction_id",
        event.get("original_transaction_id"),
    );
    put("country_code", event.get("country_code"));
    put("purchased_currency", event.get("currency"));
    put(
        "price_in_purchased_currency",
        event.get("price_in_purchased_currency"),
    );
    put("cancel_reason", event.get("cancel_reason"));
    put("expiration_reason", event.get("expiration_reason"));
    put("new_product_id", event.get("new_product_id"));
    put("is_trial_conversion", event.get("is_trial_conversion"));
    let common = json!({
        "timestamp_unixtime_ms": millis(event.get("event_timestamp_ms"))
            .unwrap_or_else(|| input.now.timestamp_millis()),
        "source_message_id": text(event, "id").unwrap_or_default(),
        "custom_attributes": attrs,
    });
    let event_body = if revenue != 0.0 {
        let mut data = common;
        data["currency_code"] = json!("USD");
        data["product_action"] = json!({
            "action": if revenue < 0.0 { "refund" } else { "purchase" },
            "transaction_id": text(event, "transaction_id")
                .or_else(|| text(event, "id"))
                .unwrap_or_default(),
            "total_amount": number_value(revenue.abs()),
            "products": [{
                "id": event.get("product_id").cloned().unwrap_or(Value::Null),
                "name": event.get("product_id").cloned().unwrap_or(Value::Null),
                "price": number_value(revenue.abs()),
                "quantity": 1,
                "total_product_amount": number_value(revenue.abs()),
            }],
        });
        json!({ "event_type": "commerce_event", "data": data })
    } else {
        json!({
            "event_type": "custom_event",
            "data": {
                "timestamp_unixtime_ms": common["timestamp_unixtime_ms"],
                "source_message_id": common["source_message_id"],
                "custom_attributes": common["custom_attributes"],
                "event_name": name,
                "custom_event_type": "transaction",
            },
        })
    };
    let mut batch = Map::new();
    batch.insert("events".to_owned(), json!([event_body]));
    batch.insert(
        "environment".to_owned(),
        json!(if is_sandbox(event) {
            "development"
        } else {
            "production"
        }),
    );
    batch.insert("schema_version".to_owned(), json!(2));
    batch.insert(
        "source_request_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    let mpid = attr(event, "$mparticleId");
    let numeric_mpid = mpid.and_then(|mpid| {
        let trimmed = mpid.trim();
        let digits = trimmed.strip_prefix('-').unwrap_or(trimmed);
        (!digits.is_empty() && digits.len() <= 20 && digits.chars().all(|c| c.is_ascii_digit()))
            .then(|| trimmed.to_owned())
    });
    if let Some(mpid) = numeric_mpid.as_deref() {
        batch.insert("mpid".to_owned(), json!(mpid));
    }
    let mut identities = Map::new();
    identities.insert("customer_id".to_owned(), json!(app_user_id));
    if let Some(email) = attr(event, "$email") {
        identities.insert("email".to_owned(), json!(email.trim()));
    }
    batch.insert("user_identities".to_owned(), Value::Object(identities));
    if let Some(status) = subscription_status_of(event) {
        batch.insert(
            "user_attributes".to_owned(),
            json!({ "rc_subscription_status": status }),
        );
    }
    let mut device = Map::new();
    if let Some(idfa) = attr(event, "$idfa") {
        device.insert("ios_advertising_id".to_owned(), json!(idfa));
    }
    if let Some(idfv) = attr(event, "$idfv") {
        device.insert("ios_idfv".to_owned(), json!(idfv));
    }
    if let Some(gaid) = attr(event, "$gpsAdId") {
        device.insert("android_advertising_id".to_owned(), json!(gaid));
    }
    if let Some(att) = attr(event, "$attConsentStatus").and_then(|att| att_status(&att)) {
        device.insert("att_authorization_status".to_owned(), json!(att));
    }
    if !device.is_empty() {
        batch.insert("device_info".to_owned(), Value::Object(device));
    }
    if let Some(ip) = attr(event, "$ip") {
        batch.insert("ip".to_owned(), json!(ip));
    }
    let mut body = json_body(&Value::Object(batch));
    // mParticle ids are 64-bit integers, past what a JS number holds exactly: write the digits as a
    // JSON number, exactly like the TypeScript's string replacement.
    if let Some(mpid) = numeric_mpid.as_deref() {
        body = body.replace(
            &format!(
                "\"mpid\":{}",
                serde_json::to_string(mpid).unwrap_or_default()
            ),
            &format!("\"mpid\":{mpid}"),
        );
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{host}/v2/events"),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), basic_auth(key, secret)),
            ],
            &body,
        )],
        redact: vec![key.to_owned(), secret.to_owned(), basic_auth(key, secret)],
    }
}

// ---- Statsig --------------------------------------------------------------------------------

/// `STATSIG_URL`.
pub const STATSIG_URL: &str = "https://events.statsigapi.net/v1/log_event";

/// `buildStatsig`.
pub fn build_statsig(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Statsig.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Statsig.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let Some(key) = input.secret("server_secret") else {
        return skip("No Statsig server secret key is saved.");
    };
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let mut metadata = Map::new();
    let mut put = |key: &str, value: Option<&Value>| {
        if let Some(text) = value.and_then(attr_text) {
            metadata.insert(key.to_owned(), json!(text));
        }
    };
    put("event_id", event.get("id"));
    put("event_type", event.get("type"));
    put("product_id", event.get("product_id"));
    put("store", event.get("store"));
    put("environment", event.get("environment"));
    put("period_type", event.get("period_type"));
    put("entitlement_ids", event.get("entitlement_ids"));
    put("presented_offering_id", event.get("presented_offering_id"));
    put("transaction_id", event.get("transaction_id"));
    put(
        "original_transaction_id",
        event.get("original_transaction_id"),
    );
    put("original_app_user_id", event.get("original_app_user_id"));
    put("app_id", event.get("app_id"));
    put("currency", Some(&json!("USD")));
    put("purchased_currency", event.get("currency"));
    put(
        "price_in_purchased_currency",
        event.get("price_in_purchased_currency"),
    );
    put("cancel_reason", event.get("cancel_reason"));
    put("expiration_reason", event.get("expiration_reason"));
    put("new_product_id", event.get("new_product_id"));
    put("is_trial_conversion", event.get("is_trial_conversion"));
    let mut user = Map::new();
    user.insert(
        "userID".to_owned(),
        json!(
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        ),
    );
    if let Some(email) = attr(event, "$email") {
        user.insert("email".to_owned(), json!(email.trim()));
    }
    if let Some(ip) = attr(event, "$ip") {
        user.insert("ip".to_owned(), json!(ip));
    }
    if let Some(country) = text(event, "country_code") {
        user.insert("country".to_owned(), json!(country));
    }
    user.insert(
        "statsigEnvironment".to_owned(),
        json!({ "tier": if is_sandbox(event) { "development" } else { "production" } }),
    );
    let mut statsig_event = Map::new();
    statsig_event.insert("eventName".to_owned(), json!(name));
    statsig_event.insert("user".to_owned(), Value::Object(user));
    statsig_event.insert(
        "time".to_owned(),
        json!(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        ),
    );
    statsig_event.insert("metadata".to_owned(), Value::Object(metadata));
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue != 0.0 {
        statsig_event.insert("value".to_owned(), number_value(revenue));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            STATSIG_URL,
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("statsig-api-key".to_owned(), key.to_owned()),
            ],
            &json_body(&json!({ "events": [Value::Object(statsig_event)] })),
        )],
        redact: vec![key.to_owned()],
    }
}

// ---- TelemetryDeck --------------------------------------------------------------------------

/// `TELEMETRYDECK_HOST`.
pub const TELEMETRYDECK_HOST: &str = "https://nom.telemetrydeck.com";

/// `buildTelemetryDeck`.
pub fn build_telemetrydeck(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to TelemetryDeck.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to TelemetryDeck.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let Some(client_user) = attr(event, "$telemetryDeckUserId") else {
        return skip(
            "The customer has no $telemetryDeckUserId attribute (the hashed user id from the TelemetryDeck SDK), so TelemetryDeck cannot match the event.",
        );
    };
    let app_id = attr(event, "$telemetryDeckAppId").or_else(|| {
        input
            .setting("app_id")
            .map(str::trim)
            .filter(|app| !app.is_empty())
            .map(str::to_owned)
    });
    let Some(app_id) = app_id else {
        return skip(
            "No TelemetryDeck app ID: set the $telemetryDeckAppId attribute in the app or save an app ID.",
        );
    };
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let mut payload = Map::new();
    let mut put = |key: &str, value: Option<&Value>| {
        let Some(value) = value else {
            return;
        };
        let value = match value {
            Value::Null => return,
            Value::String(text) if text.is_empty() => return,
            Value::Array(values) => json!(
                values
                    .iter()
                    .filter_map(|value| match value {
                        Value::String(text) => Some(text.clone()),
                        Value::Null => None,
                        other => Some(other.to_string()),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            other => other.clone(),
        };
        payload.insert(format!("RevenueCat.event.{key}"), value);
    };
    for key in [
        "id",
        "type",
        "app_user_id",
        "original_app_user_id",
        "product_id",
        "store",
        "environment",
        "period_type",
        "entitlement_ids",
        "presented_offering_id",
        "transaction_id",
        "original_transaction_id",
        "country_code",
        "currency",
        "price",
        "price_in_purchased_currency",
        "commission_percentage",
        "tax_percentage",
        "takehome_percentage",
        "cancel_reason",
        "expiration_reason",
        "new_product_id",
        "is_trial_conversion",
    ] {
        put(key, event.get(key));
    }
    let mut signal = Map::new();
    signal.insert("appID".to_owned(), json!(app_id));
    signal.insert("clientUser".to_owned(), json!(client_user));
    signal.insert("type".to_owned(), json!(name));
    signal.insert("isTestMode".to_owned(), json!(is_sandbox(event)));
    signal.insert("payload".to_owned(), Value::Object(payload));
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue != 0.0 {
        signal.insert("floatValue".to_owned(), number_value(revenue));
    }
    let namespace = input.setting_text("namespace");
    let url = if namespace.is_empty() {
        format!("{TELEMETRYDECK_HOST}/v2/")
    } else {
        format!(
            "{TELEMETRYDECK_HOST}/v2/namespace/{}/",
            super::common::encode_uri_component(&namespace)
        )
    };
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &url,
            vec![(
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            )],
            &json_body(&json!([Value::Object(signal)])),
        )],
        redact: Vec::new(),
    }
}
