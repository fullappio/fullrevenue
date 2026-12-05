//! The ten first-party partner builders: Slack, Segment, Amplitude, Mixpanel, PostHog, Firebase,
//! BigQuery, AppsFlyer, Adjust and Meta.
//!
//! Sources, ported literally: `packages/core/src/integrations/{slack,segment,amplitude,mixpanel,
//! posthog,firebase,bigquery,appsflyer,adjust,meta}.ts`. Payloads, headers, URLs, skip reasons and
//! the values scrubbed from the delivery log are the TypeScript's; only the JSON member order
//! differs (see [`super::common`]).

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use super::catalog::slack_line;
use super::common::{
    Platform, attr, basic_auth_user, concept_of, default_analytics_name, encode_uri_component,
    funnel_ad_context, funnel_properties, is_anonymous, is_sandbox, iso_millis, iso_without_zone,
    json_body, lifecycle_properties, millis, name_for, number, number_value, paywall_properties,
    platform_of, price_of, reporting, revenue_local, revenue_usd, subscription_status_of, text,
    truthy, usd,
};
use super::{BuildInput, EventContext, OutRequest, Plan, json_request, request, skip};

const GOOD: &str = "#5F822B";
const BAD: &str = "#C2410C";

/// Slack's control characters: customer ids and product ids come from apps.
fn slack_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `buildSlack`.
pub fn build_slack(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(url) = input.secret("webhook_url") else {
        return skip("No Slack webhook URL is saved.");
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not posted to Slack.",
            event_type(event)
        ));
    };
    let Some(line) = slack_line(concept) else {
        return skip(&format!(
            "{} events are not posted to Slack.",
            event_type(event)
        ));
    };
    let refund = concept == super::common::Concept::Cancellation
        && event.get("cancel_reason").and_then(Value::as_str) == Some("CUSTOMER_SUPPORT");
    let verb = if refund { "was refunded" } else { line.verb };
    let who = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_else(|| "unknown".to_owned());
    let link = match (
        input.context.dashboard_url.as_deref(),
        input.context.project_id.as_deref(),
    ) {
        (Some(dashboard), Some(project)) => format!(
            "<{dashboard}/projects/{}/customers/{}|{}>",
            encode_uri_component(project),
            encode_uri_component(&who),
            slack_escape(&who)
        ),
        _ => slack_escape(&who),
    };
    let product = if concept == super::common::Concept::ProductChange {
        match (text(event, "product_id"), text(event, "new_product_id")) {
            (Some(product), Some(new_product)) => format!("{product} → {new_product}"),
            _ => text(event, "product_id").unwrap_or_default(),
        }
    } else {
        text(event, "product_id").unwrap_or_default()
    };
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut fields: Vec<Value> = vec![
        json!({ "value": format!("Customer {link} {verb}.") }),
        json!({ "title": "Product", "value": slack_escape(&product), "short": true }),
    ];
    if line.money || refund {
        fields.push(json!({ "title": "Revenue", "value": usd(revenue), "short": true }));
    }
    if let Some(store) = text(event, "store") {
        fields.push(json!({ "title": "Store", "value": slack_escape(&store), "short": true }));
    }
    if let Some(country) = text(event, "country_code") {
        fields.push(json!({ "title": "Country", "value": slack_escape(&country), "short": true }));
    }
    if is_sandbox(event) {
        fields.push(json!({ "title": "Environment", "value": "Sandbox", "short": true }));
    }
    let money = if line.money || refund {
        format!(" ({})", usd(revenue))
    } else {
        String::new()
    };
    let product_part = if product.is_empty() {
        String::new()
    } else {
        format!(": {}", slack_escape(&product))
    };
    let body_text = format!(
        "Customer {} {verb}{product_part}{money}.",
        slack_escape(&who)
    );
    let ts = millis(event.get("event_timestamp_ms"))
        .unwrap_or_else(|| input.now.timestamp_millis())
        / 1000;
    let body = json!({
        "text": body_text,
        "username": "FullRevenue",
        "attachments": [{
            "fallback": body_text,
            "color": if line.good && !refund { GOOD } else { BAD },
            "fields": fields,
            "ts": ts,
        }],
    });
    Plan::Send {
        name: if refund {
            "refund".to_owned()
        } else {
            concept.as_str().to_owned()
        },
        requests: vec![json_request("POST", url, &body, Vec::new())],
        redact: vec![url.to_owned()],
    }
}

/// `secs(ms)`.
fn secs(ms: Option<i64>) -> Value {
    ms.map_or(Value::Null, |ms| json!(ms.div_euclid(1000)))
}

/// `buildSegment`.
pub fn build_segment(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(key) = input.secret("write_key") else {
        return skip("No Segment write key is saved.");
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Segment.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Segment.",
            event_type(event)
        ));
    }
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let host = match input.setting("region") {
        Some("eu") => "https://events.eu1.segmentapis.com",
        _ => "https://api.segment.io",
    };
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    let mut who = Map::new();
    if input.setting_bool("anonymous_id") && is_anonymous(&app_user_id) {
        who.insert("anonymousId".to_owned(), json!(app_user_id));
    } else {
        who.insert("userId".to_owned(), json!(app_user_id));
    }
    let environment = text(event, "environment").unwrap_or_else(|| "PRODUCTION".to_owned());
    let context = json!({
        "environment": environment.to_lowercase(),
        "library": { "name": "FullRevenue Segment events", "version": "1.0" },
    });
    let timestamp = iso_millis(
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis()),
    );
    let paywall = concept.is_paywall();
    let mut properties = if paywall {
        paywall_properties(event)
    } else {
        let mut properties = Map::new();
        properties.insert(
            "revenue".to_owned(),
            number_value(revenue_usd(event, reporting(input.settings))),
        );
        properties.insert("currency".to_owned(), json!("USD"));
        properties.insert(
            "price_in_purchased_currency".to_owned(),
            event
                .get("price_in_purchased_currency")
                .cloned()
                .unwrap_or(Value::Null),
        );
        properties.insert(
            "purchased_currency".to_owned(),
            event.get("currency").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "store".to_owned(),
            event.get("store").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "product_id".to_owned(),
            event.get("product_id").cloned().unwrap_or(Value::Null),
        );
        let entitlement = event
            .get("entitlement_id")
            .filter(|value| !value.is_null())
            .cloned()
            .or_else(|| {
                event
                    .get("entitlement_ids")
                    .and_then(Value::as_array)
                    .and_then(|ids| ids.first())
                    .cloned()
            })
            .unwrap_or(Value::Null);
        properties.insert("entitlement".to_owned(), entitlement);
        properties.insert(
            "entitlements".to_owned(),
            event.get("entitlement_ids").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "purchased_at".to_owned(),
            secs(millis(event.get("purchased_at_ms"))),
        );
        properties.insert(
            "expires_at".to_owned(),
            secs(millis(event.get("expiration_at_ms"))),
        );
        properties.insert(
            "period_type".to_owned(),
            event.get("period_type").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "environment".to_owned(),
            event.get("environment").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "presented_offering_id".to_owned(),
            event
                .get("presented_offering_id")
                .cloned()
                .unwrap_or(Value::Null),
        );
        properties.insert(
            "transaction_id".to_owned(),
            event.get("transaction_id").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "original_transaction_id".to_owned(),
            event
                .get("original_transaction_id")
                .cloned()
                .unwrap_or(Value::Null),
        );
        properties.insert("app_user_id".to_owned(), json!(app_user_id));
        properties.insert(
            "original_app_user_id".to_owned(),
            event
                .get("original_app_user_id")
                .cloned()
                .unwrap_or(Value::Null),
        );
        properties.insert(
            "aliases".to_owned(),
            event.get("aliases").cloned().unwrap_or_else(|| json!([])),
        );
        properties.insert(
            "app_id".to_owned(),
            event.get("app_id").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "country_code".to_owned(),
            event.get("country_code").cloned().unwrap_or(Value::Null),
        );
        properties.insert(
            "subscriber_attributes".to_owned(),
            event
                .get("subscriber_attributes")
                .cloned()
                .unwrap_or_else(|| json!({})),
        );
        properties
    };
    if !paywall {
        for key in ["cancel_reason", "expiration_reason", "new_product_id"] {
            if let Some(value) = event.get(key).filter(|value| truthy(Some(value))) {
                properties.insert(key.to_owned(), value.clone());
            }
        }
        if let Some(auto_resume) = event.get("auto_resume_at_ms") {
            properties.insert(
                "auto_resumes_at".to_owned(),
                secs(millis(Some(auto_resume))),
            );
        }
        if let Some(value) = event.get("is_trial_conversion") {
            properties.insert("is_trial_conversion".to_owned(), value.clone());
        }
        for (key, value) in funnel_properties(event) {
            properties.insert(key, value);
        }
    }
    let status = subscription_status_of(event);
    let mut traits = Map::new();
    traits.insert("last_seen_app_user_id".to_owned(), json!(app_user_id));
    traits.insert(
        "aliases".to_owned(),
        event.get("aliases").cloned().unwrap_or_else(|| json!([])),
    );
    if let Some(status) = status {
        traits.insert("rc_subscription_status".to_owned(), json!(status));
    }
    let headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        ("authorization".to_owned(), basic_auth_user(key)),
    ];
    let id = text(event, "id").unwrap_or_default();
    let mut track = who.clone();
    track.insert("event".to_owned(), json!(name));
    track.insert("properties".to_owned(), Value::Object(properties));
    track.insert("context".to_owned(), context.clone());
    track.insert("timestamp".to_owned(), json!(timestamp));
    track.insert("messageId".to_owned(), json!(id));
    let mut requests = vec![request(
        "POST",
        &format!("{host}/v1/track"),
        headers.clone(),
        &json_body(&Value::Object(track)),
    )];
    if !paywall {
        let mut identify = who;
        identify.insert("traits".to_owned(), Value::Object(traits));
        identify.insert("context".to_owned(), context);
        identify.insert("timestamp".to_owned(), json!(timestamp));
        identify.insert("messageId".to_owned(), json!(format!("{id}-identify")));
        requests.push(request(
            "POST",
            &format!("{host}/v1/identify"),
            headers,
            &json_body(&Value::Object(identify)),
        ));
    }
    Plan::Send {
        name,
        requests,
        redact: vec![key.to_owned(), basic_auth_user(key)],
    }
}

fn platform_name(event: &BuildInput<'_>) -> Option<&'static str> {
    match text(event.event, "store").as_deref() {
        Some("APP_STORE") => Some("iOS"),
        Some("MAC_APP_STORE") => Some("macOS"),
        Some("PLAY_STORE") => Some("Android"),
        Some("AMAZON") => Some("Amazon"),
        Some("STRIPE") | Some("RC_BILLING") | Some("PADDLE") => Some("Web"),
        _ => None,
    }
}

/// `buildAmplitude`.
pub fn build_amplitude(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_api_key")
    } else {
        input.secret("api_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox API key."
        } else {
            "No Amplitude API key is saved."
        });
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Amplitude.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Amplitude.",
            event_type(event)
        ));
    }
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let user_id = attr(event, "$amplitudeUserId");
    let device_id = attr(event, "$amplitudeDeviceId");
    let mut payload = Map::new();
    if user_id.is_some() || device_id.is_some() {
        if let Some(user_id) = user_id {
            payload.insert("user_id".to_owned(), json!(user_id));
        }
        if let Some(device_id) = device_id {
            payload.insert("device_id".to_owned(), json!(device_id));
        }
    } else {
        payload.insert(
            "user_id".to_owned(),
            json!(super::common::app_user_id(event)),
        );
    }
    payload.insert("event_type".to_owned(), json!(name));
    payload.insert(
        "time".to_owned(),
        json!(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        ),
    );
    payload.insert(
        "insert_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    payload.insert("partner_id".to_owned(), json!("fullrevenue"));
    if let Some(platform) = platform_name(input) {
        payload.insert("platform".to_owned(), json!(platform));
    }
    let event_properties = if concept.is_paywall() {
        paywall_properties(event)
    } else {
        let mut properties = lifecycle_properties(event, reporting(input.settings));
        for (key, value) in funnel_properties(event) {
            properties.insert(key, value);
        }
        properties
    };
    payload.insert(
        "event_properties".to_owned(),
        Value::Object(event_properties),
    );
    let revenue = revenue_usd(event, reporting(input.settings));
    let money = matches!(
        concept,
        super::common::Concept::InitialPurchase
            | super::common::Concept::TrialConverted
            | super::common::Concept::Renewal
            | super::common::Concept::NonSubscriptionPurchase
            | super::common::Concept::Cancellation
            | super::common::Concept::RefundReversed
    ) && revenue != 0.0;
    if money {
        payload.insert("revenue".to_owned(), number_value(revenue));
        payload.insert("price".to_owned(), number_value(revenue));
        payload.insert("quantity".to_owned(), json!(1));
        payload.insert(
            "productId".to_owned(),
            event.get("product_id").cloned().unwrap_or(Value::Null),
        );
        payload.insert(
            "revenueType".to_owned(),
            json!(if revenue < 0.0 {
                "refund"
            } else if matches!(
                concept,
                super::common::Concept::Renewal | super::common::Concept::TrialConverted
            ) {
                "renewal"
            } else {
                "purchase"
            }),
        );
    }
    if let Some(country) = text(event, "country_code") {
        payload.insert("country".to_owned(), json!(country));
    }
    if let Some(status) = subscription_status_of(event) {
        payload.insert(
            "user_properties".to_owned(),
            json!({ "$set": { "rc_subscription_status": status } }),
        );
    }
    let body = json!({
        "api_key": key,
        "events": [Value::Object(payload)],
        "options": { "min_id_length": 1 },
    });
    let url = match input.setting("region") {
        Some("eu") => "https://api.eu.amplitude.com/2/httpapi",
        _ => "https://api2.amplitude.com/2/httpapi",
    };
    Plan::Send {
        name,
        requests: vec![json_request(
            "POST",
            url,
            &body,
            vec![("accept".to_owned(), "*/*".to_owned())],
        )],
        redact: vec![key.to_owned()],
    }
}

/// Mixpanel's `$insert_id`: 36 alphanumeric characters or dashes.
fn insert_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    cleaned.chars().take(36).collect()
}

/// `buildMixpanel`.
pub fn build_mixpanel(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let token = if sandbox {
        input.secret("sandbox_project_token")
    } else {
        input.secret("project_token")
    };
    let Some(token) = token else {
        return skip(if sandbox {
            "Sandbox events need a sandbox project token."
        } else {
            "No Mixpanel project token is saved."
        });
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Mixpanel.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Mixpanel.",
            event_type(event)
        ));
    }
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let host = match input.setting("region") {
        Some("eu") => "https://api-eu.mixpanel.com",
        Some("in") => "https://api-in.mixpanel.com",
        _ => "https://api.mixpanel.com",
    };
    let distinct_id =
        attr(event, "$mixpanelDistinctId").unwrap_or_else(|| super::common::app_user_id(event));
    let revenue = revenue_usd(event, reporting(input.settings));
    let time_ms =
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis());
    let secret = input.secret("api_secret");
    let time = if secret.is_some() {
        json!(time_ms)
    } else {
        json!(time_ms.div_euclid(1000))
    };
    let base = |properties: &mut Map<String, Value>| {
        properties.insert("token".to_owned(), json!(token));
        properties.insert("distinct_id".to_owned(), json!(distinct_id));
        properties.insert("time".to_owned(), time.clone());
        properties.insert(
            "$insert_id".to_owned(),
            json!(insert_id(&text(event, "id").unwrap_or_default())),
        );
    };
    let track_url = if secret.is_some() {
        format!("{host}/import?strict=1")
    } else {
        format!("{host}/track?verbose=1")
    };
    let mut track_headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    if let Some(secret) = secret {
        track_headers.push(("authorization".to_owned(), basic_auth_user(secret)));
    }
    let mut redact = vec![token.to_owned()];
    if let Some(secret) = secret {
        redact.push(secret.to_owned());
        redact.push(basic_auth_user(secret));
    }
    if concept.is_paywall() {
        let mut properties = Map::new();
        base(&mut properties);
        for (key, value) in paywall_properties(event) {
            properties.insert(key, value);
        }
        let body = json!([{ "event": name, "properties": Value::Object(properties) }]);
        return Plan::Send {
            name,
            requests: vec![request(
                "POST",
                &track_url,
                track_headers,
                &json_body(&body),
            )],
            redact,
        };
    }
    let mut properties = Map::new();
    base(&mut properties);
    properties.insert("revenue".to_owned(), number_value(revenue));
    properties.insert("currency".to_owned(), json!("USD"));
    properties.insert(
        "product_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "store".to_owned(),
        event.get("store").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "offer_code".to_owned(),
        event.get("offer_code").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "period_type".to_owned(),
        event.get("period_type").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "environment".to_owned(),
        event.get("environment").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "entitlement_ids".to_owned(),
        event.get("entitlement_ids").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "presented_offering_id".to_owned(),
        event
            .get("presented_offering_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    properties.insert(
        "transaction_id".to_owned(),
        event.get("transaction_id").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "original_transaction_id".to_owned(),
        event
            .get("original_transaction_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    properties.insert(
        "app_user_id".to_owned(),
        event.get("app_user_id").cloned().unwrap_or(Value::Null),
    );
    properties.insert(
        "original_app_user_id".to_owned(),
        event
            .get("original_app_user_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    properties.insert(
        "app_id".to_owned(),
        event.get("app_id").cloned().unwrap_or(Value::Null),
    );
    if let Some(country) = text(event, "country_code") {
        properties.insert("$country_code".to_owned(), json!(country));
    }
    properties.insert(
        "price_in_purchased_currency".to_owned(),
        event
            .get("price_in_purchased_currency")
            .cloned()
            .unwrap_or(Value::Null),
    );
    properties.insert(
        "purchased_currency".to_owned(),
        event.get("currency").cloned().unwrap_or(Value::Null),
    );
    for key in ["cancel_reason", "expiration_reason", "new_product_id"] {
        if let Some(value) = event.get(key).filter(|value| truthy(Some(value))) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(value) = event.get("is_trial_conversion") {
        properties.insert("is_trial_conversion".to_owned(), value.clone());
    }
    for (key, value) in funnel_properties(event) {
        properties.insert(key, value);
    }
    let body = json!([{ "event": name, "properties": Value::Object(properties) }]);
    let mut requests = vec![request(
        "POST",
        &track_url,
        track_headers,
        &json_body(&body),
    )];
    let mut profile = Map::new();
    profile.insert("$token".to_owned(), json!(token));
    profile.insert("$distinct_id".to_owned(), json!(distinct_id));
    profile.insert("$ignore_time".to_owned(), json!(true));
    let mut updates: Vec<Value> = Vec::new();
    if let Some(status) = subscription_status_of(event) {
        let mut update = profile.clone();
        update.insert(
            "$set".to_owned(),
            json!({ "rc_subscription_status": status }),
        );
        updates.push(Value::Object(update));
    }
    if revenue != 0.0 {
        let mut update = profile;
        update.insert(
            "$append".to_owned(),
            json!({ "$transactions": {
                "$time": iso_without_zone(time_ms),
                "$amount": number_value(revenue),
                "product_id": event.get("product_id").cloned().unwrap_or(Value::Null),
                "store": event.get("store").cloned().unwrap_or(Value::Null),
            }}),
        );
        updates.push(Value::Object(update));
    }
    if !updates.is_empty() {
        requests.push(json_request(
            "POST",
            &format!("{host}/engage?verbose=1"),
            &Value::Array(updates),
            Vec::new(),
        ));
    }
    Plan::Send {
        name,
        requests,
        redact,
    }
}

/// `posthogHost`.
pub fn posthog_host(settings: &Map<String, Value>) -> String {
    if settings.get("region").and_then(Value::as_str) == Some("custom")
        && let Some(host) = settings
            .get("host")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|host| !host.is_empty())
    {
        return host.trim_end_matches('/').to_owned();
    }
    match settings.get("region").and_then(Value::as_str) {
        Some("eu") => "https://eu.i.posthog.com".to_owned(),
        _ => "https://us.i.posthog.com".to_owned(),
    }
}

/// `uuidOf`: the event id when it already is a UUID, lower-cased.
fn uuid_of(id: &str) -> Option<String> {
    let bytes = id.as_bytes();
    let uuid = bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|&index| bytes[index] == b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit());
    uuid.then(|| id.to_lowercase())
}

/// `buildPostHog`.
pub fn build_posthog(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_api_key")
    } else {
        input.secret("api_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox project API key."
        } else {
            "No PostHog project API key is saved."
        });
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to PostHog.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to PostHog.",
            event_type(event)
        ));
    }
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let status = subscription_status_of(event);
    let mut properties = if concept.is_paywall() {
        paywall_properties(event)
    } else {
        let mut properties = funnel_properties(event);
        for (key, value) in lifecycle_properties(event, reporting(input.settings)) {
            properties.insert(key, value);
        }
        properties
    };
    properties.insert(
        "insert_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    properties.insert(
        "platform".to_owned(),
        platform_name(input).map_or(Value::Null, |platform| json!(platform)),
    );
    if let Some(status) = status {
        properties.insert("rc_subscription_status".to_owned(), json!(status));
        properties.insert(
            "$set".to_owned(),
            json!({ "rc_subscription_status": status }),
        );
    }
    let mut body = Map::new();
    body.insert("api_key".to_owned(), json!(key));
    body.insert("event".to_owned(), json!(name));
    body.insert(
        "distinct_id".to_owned(),
        json!(attr(event, "$posthogUserId").unwrap_or_else(|| super::common::app_user_id(event))),
    );
    body.insert(
        "timestamp".to_owned(),
        json!(iso_millis(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        )),
    );
    body.insert("properties".to_owned(), Value::Object(properties));
    if let Some(uuid) = uuid_of(&text(event, "id").unwrap_or_default()) {
        body.insert("uuid".to_owned(), json!(uuid));
    }
    Plan::Send {
        name,
        requests: vec![json_request(
            "POST",
            &format!("{}/i/v0/e/", posthog_host(input.settings)),
            &Value::Object(body),
            Vec::new(),
        )],
        redact: vec![key.to_owned()],
    }
}

/// `FIREBASE_NAMES`, in the order the TypeScript declares them.
pub const FIREBASE_NAMES: [(&str, &str); 14] = [
    ("initial_purchase", "purchase"),
    ("trial_converted", "purchase"),
    ("renewal", "purchase"),
    ("non_subscription_purchase", "purchase"),
    ("trial_started", "rc_trial_start"),
    ("trial_cancelled", "rc_cancellation"),
    ("cancellation", "rc_cancellation"),
    ("uncancellation", "rc_uncancellation"),
    ("subscription_paused", "rc_subscription_paused"),
    ("expiration", "rc_expiration"),
    ("billing_issue", "rc_billing_issue"),
    ("product_change", "rc_product_change"),
    ("transfer", "rc_transfer"),
    ("test", "rc_test"),
];

/// `firebase_name`.
pub fn firebase_name(concept: super::common::Concept) -> Option<&'static str> {
    FIREBASE_NAMES
        .iter()
        .find(|(key, _)| *key == concept.as_str())
        .map(|(_, name)| *name)
}

/// `micros(ms)`: milliseconds as microseconds.
fn micros(ms: Option<i64>) -> Option<i64> {
    ms.map(|ms| ms.saturating_mul(1000))
}

/// `GA4_COLLECT`.
pub const GA4_COLLECT: &str = "https://www.google-analytics.com/mp/collect";

/// `buildFirebase`.
pub fn build_firebase(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Firebase.",
            event_type(event)
        ));
    };
    let Some(name) = firebase_name(concept) else {
        return skip(&format!(
            "{} events are not sent to Firebase.",
            event_type(event)
        ));
    };
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    let prefix = if platform == Platform::Android {
        "android"
    } else {
        "ios"
    };
    if platform != Platform::Ios && platform != Platform::Android && event_type(event) != "TEST" {
        return skip(&format!(
            "{} purchases have no Firebase app stream.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let app_id = input.setting(&format!("{prefix}_firebase_app_id"));
    let secret = input.secret(&format!("{prefix}_api_secret"));
    let (Some(app_id), Some(secret)) = (app_id, secret) else {
        return skip(&format!(
            "No Firebase app ID and API secret are saved for {}.",
            if prefix == "ios" { "iOS" } else { "Android" }
        ));
    };
    let Some(instance) = attr(event, "$firebaseAppInstanceId") else {
        return skip(
            "The customer has no $firebaseAppInstanceId attribute, so Google Analytics cannot match the event.",
        );
    };
    let local = input.setting("currency") == Some("local");
    let mut params = Map::new();
    params.insert(
        "event_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    if let Some(product_id) = event.get("product_id").filter(|value| !value.is_null()) {
        params.insert("product_id".to_owned(), product_id.clone());
    }
    if let Some(period_type) = event.get("period_type").filter(|value| !value.is_null()) {
        params.insert("period_type".to_owned(), period_type.clone());
    }
    if let Some(purchased_at) = micros(millis(event.get("purchased_at_ms"))) {
        params.insert("purchased_at".to_owned(), json!(purchased_at));
    }
    if let Some(expiration_at) = micros(millis(event.get("expiration_at_ms"))) {
        params.insert("expiration_at".to_owned(), json!(expiration_at));
    }
    if let Some(environment) = event.get("environment").filter(|value| !value.is_null()) {
        params.insert("environment".to_owned(), environment.clone());
    }
    params.insert(
        "presented_offering_id".to_owned(),
        event
            .get("presented_offering_id")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!("")),
    );
    for (key, value) in [
        ("transaction_id", event.get("transaction_id")),
        (
            "original_transaction_id",
            event.get("original_transaction_id"),
        ),
        ("affiliation", event.get("store")),
        ("original_app_user_id", event.get("original_app_user_id")),
        ("app_id", event.get("app_id")),
    ] {
        if let Some(value) = value.filter(|value| !value.is_null()) {
            params.insert(key.to_owned(), value.clone());
        }
    }
    if name == "purchase" {
        let currency = if local {
            text(event, "currency").unwrap_or_else(|| "USD".to_owned())
        } else {
            "USD".to_owned()
        };
        let value = if local {
            revenue_local(event, reporting(input.settings))
        } else {
            revenue_usd(event, reporting(input.settings))
        };
        params.insert("currency".to_owned(), json!(currency));
        params.insert("value".to_owned(), number_value(value));
        params.insert(
            "coupon".to_owned(),
            event
                .get("offer_code")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or_else(|| json!("")),
        );
        params.insert(
            "is_trial_conversion".to_owned(),
            json!(concept == super::common::Concept::TrialConverted),
        );
        params.insert(
            "is_renewal".to_owned(),
            json!(concept == super::common::Concept::Renewal),
        );
        params.insert(
            "items".to_owned(),
            json!([{ "item_id": event.get("product_id").cloned().unwrap_or(Value::Null), "affiliation": event.get("store").cloned().unwrap_or(Value::Null) }]),
        );
    }
    if let Some(cancel_reason) = event
        .get("cancel_reason")
        .filter(|value| truthy(Some(value)))
    {
        params.insert("cancel_reason".to_owned(), cancel_reason.clone());
    }
    if let Some(expiration_reason) = event
        .get("expiration_reason")
        .filter(|value| truthy(Some(value)))
    {
        params.insert("expiration_reason".to_owned(), expiration_reason.clone());
    }
    if let Some(auto_resume) = event.get("auto_resume_at_ms")
        && let Some(micros) = micros(millis(Some(auto_resume)))
    {
        params.insert("auto_resumes_at".to_owned(), json!(micros));
    }
    if let Some(new_product_id) = event
        .get("new_product_id")
        .filter(|value| truthy(Some(value)))
    {
        params.insert("new_product_id".to_owned(), new_product_id.clone());
    }
    if concept == super::common::Concept::Transfer {
        let joined = |key: &str| {
            super::common::array(event, key)
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        };
        params.insert(
            "transferred_from".to_owned(),
            json!(joined("transferred_from")),
        );
        params.insert("transferred_to".to_owned(), json!(joined("transferred_to")));
    }
    let body = json!({
        "app_instance_id": instance,
        "user_id": text(event, "app_user_id")
            .or_else(|| text(event, "original_app_user_id"))
            .unwrap_or_default(),
        "timestamp_micros": micros(Some(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis()),
        )),
        "events": [{ "name": name, "params": Value::Object(params) }],
    });
    let url = format!(
        "{GA4_COLLECT}?firebase_app_id={}&api_secret={}",
        encode_uri_component(app_id),
        encode_uri_component(secret)
    );
    Plan::Send {
        name: name.to_owned(),
        requests: vec![json_request("POST", &url, &body, Vec::new())],
        redact: vec![secret.to_owned(), encode_uri_component(secret)],
    }
}

// ---- BigQuery --------------------------------------------------------------------------------

/// `BIGQUERY_API`.
pub const BIGQUERY_API: &str = "https://bigquery.googleapis.com/bigquery/v2";
/// The scope the adapter's service account needs.
pub const BIGQUERY_SCOPE: &str = "https://www.googleapis.com/auth/bigquery";

/// One column of the table FullRevenue creates: name, type, mode.
pub const BIGQUERY_SCHEMA: [(&str, &str, &str); 27] = [
    ("id", "STRING", "REQUIRED"),
    ("type", "STRING", "REQUIRED"),
    ("event_timestamp", "TIMESTAMP", "REQUIRED"),
    ("app_user_id", "STRING", "NULLABLE"),
    ("original_app_user_id", "STRING", "NULLABLE"),
    ("aliases", "STRING", "REPEATED"),
    ("app_id", "STRING", "NULLABLE"),
    ("environment", "STRING", "NULLABLE"),
    ("store", "STRING", "NULLABLE"),
    ("product_id", "STRING", "NULLABLE"),
    ("new_product_id", "STRING", "NULLABLE"),
    ("period_type", "STRING", "NULLABLE"),
    ("purchased_at", "TIMESTAMP", "NULLABLE"),
    ("expiration_at", "TIMESTAMP", "NULLABLE"),
    ("entitlement_ids", "STRING", "REPEATED"),
    ("presented_offering_id", "STRING", "NULLABLE"),
    ("transaction_id", "STRING", "NULLABLE"),
    ("original_transaction_id", "STRING", "NULLABLE"),
    ("country_code", "STRING", "NULLABLE"),
    ("currency", "STRING", "NULLABLE"),
    ("price_in_purchased_currency", "FLOAT", "NULLABLE"),
    ("price_usd", "FLOAT", "NULLABLE"),
    ("revenue_usd", "FLOAT", "NULLABLE"),
    ("is_trial_conversion", "BOOLEAN", "NULLABLE"),
    ("cancel_reason", "STRING", "NULLABLE"),
    ("expiration_reason", "STRING", "NULLABLE"),
    ("payload", "JSON", "NULLABLE"),
];

/// `ts(ms)`: an ISO timestamp with milliseconds, or null.
fn bq_timestamp(ms: Option<i64>) -> Value {
    match ms {
        Some(ms) if ms.unsigned_abs() <= 8_640_000_000_000_000 => json!(iso_millis(ms)),
        _ => Value::Null,
    }
}

/// `bigQueryRow(e, reporting)`: one row keyed by the event id.
pub fn bigquery_row(event: &super::common::Event, reporting: Option<&str>) -> Value {
    let mut row = Map::new();
    row.insert(
        "id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    row.insert(
        "type".to_owned(),
        json!(text(event, "type").unwrap_or_default()),
    );
    row.insert(
        "event_timestamp".to_owned(),
        bq_timestamp(millis(event.get("event_timestamp_ms"))),
    );
    for (key, column) in [
        ("app_user_id", "app_user_id"),
        ("original_app_user_id", "original_app_user_id"),
        ("app_id", "app_id"),
        ("environment", "environment"),
        ("store", "store"),
        ("product_id", "product_id"),
        ("new_product_id", "new_product_id"),
        ("period_type", "period_type"),
        ("presented_offering_id", "presented_offering_id"),
        ("transaction_id", "transaction_id"),
        ("original_transaction_id", "original_transaction_id"),
        ("country_code", "country_code"),
        ("currency", "currency"),
        ("cancel_reason", "cancel_reason"),
        ("expiration_reason", "expiration_reason"),
    ] {
        row.insert(
            column.to_owned(),
            event.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    row.insert(
        "aliases".to_owned(),
        event
            .get("aliases")
            .filter(|value| value.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    row.insert(
        "purchased_at".to_owned(),
        bq_timestamp(millis(event.get("purchased_at_ms"))),
    );
    row.insert(
        "expiration_at".to_owned(),
        bq_timestamp(millis(event.get("expiration_at_ms"))),
    );
    row.insert(
        "entitlement_ids".to_owned(),
        event
            .get("entitlement_ids")
            .filter(|value| value.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    row.insert(
        "price_in_purchased_currency".to_owned(),
        number(event.get("price_in_purchased_currency")).map_or(Value::Null, number_value),
    );
    row.insert(
        "price_usd".to_owned(),
        price_of(event).map_or(Value::Null, number_value),
    );
    row.insert(
        "revenue_usd".to_owned(),
        match price_of(event) {
            Some(_) => number_value(revenue_usd(event, reporting)),
            None => Value::Null,
        },
    );
    row.insert(
        "is_trial_conversion".to_owned(),
        match event.get("is_trial_conversion") {
            Some(Value::Bool(flag)) => json!(flag),
            _ => Value::Null,
        },
    );
    row.insert(
        "payload".to_owned(),
        json!(json_body(&Value::Object(event.clone()))),
    );
    Value::Object(row)
}

/// `bigQueryTablePath(s)`.
pub fn bigquery_table_path(settings: &Map<String, Value>) -> String {
    let table = settings
        .get("table_id")
        .and_then(Value::as_str)
        .filter(|table| !table.is_empty())
        .unwrap_or("fullrevenue_events");
    format!(
        "/projects/{}/datasets/{}/tables/{}",
        encode_uri_component(&super::common::setting_text(settings, "project_id")),
        encode_uri_component(&super::common::setting_text(settings, "dataset_id")),
        encode_uri_component(table)
    )
}

/// `bigQueryCreateTable(s, accessToken)`: `tables.insert` with FullRevenue's schema.
pub fn bigquery_create_table(settings: &Map<String, Value>, access_token: &str) -> OutRequest {
    let table = settings
        .get("table_id")
        .and_then(Value::as_str)
        .filter(|table| !table.is_empty())
        .unwrap_or("fullrevenue_events");
    let fields: Vec<Value> = BIGQUERY_SCHEMA
        .iter()
        .map(|(name, field_type, mode)| json!({ "name": name, "type": field_type, "mode": mode }))
        .collect();
    let body = json!({
        "tableReference": {
            "projectId": settings.get("project_id").cloned().unwrap_or(Value::Null),
            "datasetId": settings.get("dataset_id").cloned().unwrap_or(Value::Null),
            "tableId": table,
        },
        "description": "FullRevenue purchase events (one row per event). https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/integrations.md#bigquery",
        "schema": { "fields": fields },
        "timePartitioning": { "type": "DAY", "field": "event_timestamp" },
    });
    let url = format!(
        "{BIGQUERY_API}/projects/{}/datasets/{}/tables",
        encode_uri_component(&super::common::setting_text(settings, "project_id")),
        encode_uri_component(&super::common::setting_text(settings, "dataset_id"))
    );
    request(
        "POST",
        &url,
        vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("authorization".to_owned(), format!("Bearer {access_token}")),
        ],
        &json_body(&body),
    )
}

/// `buildBigQuery`.
pub fn build_bigquery(input: &BuildInput<'_>) -> Plan {
    let settings = input.settings;
    if !super::common::setting_set(settings, "project_id")
        || !super::common::setting_set(settings, "dataset_id")
    {
        return skip("Set the BigQuery project and dataset.");
    }
    let Some(token) = input.context.access_token.as_deref() else {
        return skip("No BigQuery service account is saved.");
    };
    let body = json!({
        "kind": "bigquery#tableDataInsertAllRequest",
        "skipInvalidRows": false,
        "ignoreUnknownValues": true,
        "rows": [{
            "insertId": text(input.event, "id").unwrap_or_default(),
            "json": bigquery_row(input.event, reporting(settings)),
        }],
    });
    Plan::Send {
        name: text(input.event, "type").unwrap_or_default(),
        requests: vec![request(
            "POST",
            &format!("{BIGQUERY_API}{}/insertAll", bigquery_table_path(settings)),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Bearer {token}")),
            ],
            &json_body(&body),
        )],
        redact: vec![token.to_owned()],
    }
}

// ---- AppsFlyer ------------------------------------------------------------------------------

/// `APPSFLYER_WEB_S2S`.
pub const APPSFLYER_WEB_S2S: &str = "https://events.appsflyer.com/v2.0/s2s/inapps/app/web";
/// `APPSFLYER_PBA`.
pub const APPSFLYER_PBA: &str = "https://webs2s.appsflyer.com/v1";

/// `appsflyerTime`: `yyyy-MM-dd HH:mm:ss.SSS` in UTC.
pub fn appsflyer_time(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(at) => format!(
            "{}.{:03}",
            at.format("%Y-%m-%d %H:%M:%S"),
            at.timestamp_subsec_millis()
        ),
        None => String::new(),
    }
}

/// `customerUserId`.
fn customer_user_id(event: &super::common::Event) -> String {
    text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default()
}

/// `isRenewal(c)`: the string AppsFlyer wants in `eventValue.renewal`.
fn apps_flyer_renewal(concept: super::common::Concept) -> &'static str {
    if matches!(
        concept,
        super::common::Concept::Renewal | super::common::Concept::TrialConverted
    ) {
        "true"
    } else {
        "false"
    }
}

/// `orderId(e)`.
fn order_id(event: &super::common::Event) -> Option<String> {
    text(event, "transaction_id")
}

/// `buildAppsFlyer`.
pub fn build_appsflyer(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to AppsFlyer.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to AppsFlyer.",
            event_type(event)
        ));
    }
    if concept.is_funnel() {
        return apps_flyer_web(input, concept);
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    if platform == Platform::Web {
        return apps_flyer_web_store(input, concept);
    }
    let no_app = if platform == Platform::Ios || platform == Platform::Android {
        None
    } else {
        Some(format!(
            "{} purchases are not sent to AppsFlyer's mobile API.",
            text(event, "store").unwrap_or_default()
        ))
    };
    apps_flyer_mobile(input, concept, platform, no_app)
}

/// Mobile S2S, for App Store and Play purchases and for web purchases routed to the app.
fn apps_flyer_mobile(
    input: &BuildInput<'_>,
    concept: super::common::Concept,
    platform: Platform,
    no_app_reason: Option<String>,
) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_dev_key")
    } else {
        input.secret("dev_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox developer key."
        } else {
            "No AppsFlyer developer key is saved."
        });
    };
    let app_id = match platform {
        Platform::Android => input.setting("android_app_id"),
        Platform::Ios => input.setting("ios_app_id"),
        _ => None,
    };
    let Some(app_id) = app_id else {
        return skip(&no_app_reason.unwrap_or_else(|| {
            format!(
                "No AppsFlyer app ID is saved for {}.",
                if platform == Platform::Ios {
                    "iOS"
                } else {
                    "Android"
                }
            )
        }));
    };
    let Some(af_id) = attr(event, "$appsflyerId") else {
        return skip(
            "The customer has no $appsflyerId attribute, so AppsFlyer cannot attribute the event.",
        );
    };
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let revenue = revenue_usd(event, reporting(input.settings));
    let price = price_of(event).map(f64::abs).unwrap_or(0.0);
    let mut event_value = Map::new();
    event_value.insert("af_revenue".to_owned(), json!(format!("{revenue}")));
    event_value.insert("af_price".to_owned(), number_value(price));
    event_value.insert("renewal".to_owned(), json!(apps_flyer_renewal(concept)));
    event_value.insert(
        "af_content_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    event_value.insert("af_currency".to_owned(), json!("USD"));
    if let Some(order_id) = order_id(event) {
        event_value.insert("af_order_id".to_owned(), json!(order_id));
    }
    let mut body = Map::new();
    body.insert("appsflyer_id".to_owned(), json!(af_id));
    body.insert(
        "customer_user_id".to_owned(),
        json!(customer_user_id(event)),
    );
    body.insert("eventName".to_owned(), json!(name));
    body.insert(
        "eventValue".to_owned(),
        json!(json_body(&Value::Object(event_value))),
    );
    body.insert("eventCurrency".to_owned(), json!("USD"));
    body.insert(
        "eventTime".to_owned(),
        json!(appsflyer_time(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        )),
    );
    body.insert("af_events_api".to_owned(), json!("true"));
    for (attribute, key) in [
        ("$idfa", "idfa"),
        ("$idfv", "idfv"),
        ("$gpsAdId", "advertising_id"),
        ("$amazonAdId", "amazon_aid"),
        ("$ip", "ip"),
    ] {
        if let Some(value) = attr(event, attribute) {
            body.insert(key.to_owned(), json!(value));
        }
    }
    if let Some(bundle) = input.context.bundle_id.as_deref()
        && platform_of(text(event, "store").as_deref(), None) != Platform::Web
    {
        body.insert("bundleIdentifier".to_owned(), json!(bundle));
    }
    if let Some(filter) = attr(event, "$appsflyerSharingFilter") {
        if filter == "all" {
            body.insert("sharing_filter".to_owned(), json!("all"));
        } else {
            let list: Vec<String> = match serde_json::from_str::<Value>(&filter) {
                Ok(Value::Array(values)) => values
                    .iter()
                    .map(|value| match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect(),
                Ok(other) => vec![match other {
                    Value::String(text) => text,
                    other => other.to_string(),
                }],
                Err(_) => filter
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect(),
            };
            body.insert(
                "sharing_filter".to_owned(),
                Value::Array(list.into_iter().take(50).map(Value::String).collect()),
            );
        }
    }
    let host = if input.setting_bool("s2s_token") {
        "https://api3.appsflyer.com"
    } else {
        "https://api2.appsflyer.com"
    };
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{host}/inappevent/{}", encode_uri_component(app_id)),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authentication".to_owned(), key.to_owned()),
            ],
            &json_body(&Value::Object(body)),
        )],
        redact: vec![key.to_owned()],
    }
}

/// Web store purchases (Stripe, Web Billing, Paddle): the Web S2S API, else the legacy PBA API, else
/// mobile S2S when the customer has an `$appsflyerId` and a last-used app.
fn apps_flyer_web_store(input: &BuildInput<'_>, concept: super::common::Concept) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let web_app = input.setting("web_app_id").unwrap_or_default();
    let pba_bundle = input.setting("web_pba_bundle_id").unwrap_or_default();
    let web = if sandbox {
        None
    } else if !web_app.is_empty() && input.secret("web_s2s_token").is_some() {
        Some("s2s")
    } else if !pba_bundle.is_empty()
        && input.secret("web_pba_dev_key").is_some()
        && text(event, "store").as_deref() == Some("STRIPE")
    {
        Some("pba")
    } else {
        None
    };
    let app_platform = platform_of(Some("TEST_STORE"), input.context.platform.as_deref());
    let af_id = attr(event, "$appsflyerId");
    let mobile_ok = af_id.is_some()
        && ((app_platform == Platform::Ios && input.setting_set("ios_app_id"))
            || (app_platform == Platform::Android && input.setting_set("android_app_id")));
    let to_mobile = web.is_none() || (input.setting("web_routing") != Some("web_s2s") && mobile_ok);
    if !to_mobile {
        return match web {
            Some("s2s") => apps_flyer_web_s2s_purchase(input, concept, web_app),
            _ => apps_flyer_pba_purchase(input, concept, pba_bundle),
        };
    }
    if mobile_ok {
        return apps_flyer_mobile(input, concept, app_platform, None);
    }
    let store = text(event, "store").unwrap_or_default();
    if sandbox {
        return skip(
            "Sandbox web purchases are sent only through AppsFlyer's mobile API (its web APIs have no sandbox): the customer needs an $appsflyerId and an app they last used on iOS or Android with its app ID saved.",
        );
    }
    let pba = if store == "STRIPE" {
        ", or the PBA bundle ID and web dev key"
    } else {
        ""
    };
    skip(&format!(
        "{store} purchases need AppsFlyer's Web S2S API (Web SDK ID and Web S2S token{pba}), or a customer with an $appsflyerId who last used the iOS or Android app."
    ))
}

/// The Web S2S API purchase.
fn apps_flyer_web_s2s_purchase(
    input: &BuildInput<'_>,
    concept: super::common::Concept,
    web_app: &str,
) -> Plan {
    let event = input.event;
    let token = input.secret("web_s2s_token").unwrap_or_default();
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let mut value = Map::new();
    value.insert(
        "af_content_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    value.insert("renewal".to_owned(), json!(apps_flyer_renewal(concept)));
    value.insert(
        "store".to_owned(),
        event.get("store").cloned().unwrap_or(Value::Null),
    );
    if let Some(order_id) = order_id(event) {
        value.insert("af_order_id".to_owned(), json!(order_id));
    }
    let mut body = Map::new();
    body.insert(
        "user_id".to_owned(),
        json!({ "customer_user_id": customer_user_id(event) }),
    );
    body.insert("event_name".to_owned(), json!(name));
    body.insert(
        "event_revenue".to_owned(),
        number_value(revenue_usd(event, reporting(input.settings))),
    );
    body.insert("event_revenue_currency".to_owned(), json!("USD"));
    body.insert("event_value".to_owned(), Value::Object(value));
    body.insert(
        "customer_dedup_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    body.insert(
        "timestamp".to_owned(),
        json!(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        ),
    );
    if let Some(ip) = attr(event, "$ip") {
        body.insert("ip".to_owned(), json!(ip));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{APPSFLYER_WEB_S2S}/{}", encode_uri_component(web_app)),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Bearer {token}")),
            ],
            &json_body(&Value::Object(body)),
        )],
        redact: vec![token.to_owned()],
    }
}

/// The legacy People-Based Attribution purchase (Stripe only).
fn apps_flyer_pba_purchase(
    input: &BuildInput<'_>,
    concept: super::common::Concept,
    bundle: &str,
) -> Plan {
    let event = input.event;
    let dev_key = input.secret("web_pba_dev_key").unwrap_or_default();
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut value = Map::new();
    value.insert("af_revenue".to_owned(), json!(format!("{revenue}")));
    value.insert(
        "af_price".to_owned(),
        number_value(price_of(event).map(f64::abs).unwrap_or(0.0)),
    );
    value.insert("renewal".to_owned(), json!(apps_flyer_renewal(concept)));
    value.insert(
        "af_content_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    value.insert("af_currency".to_owned(), json!("USD"));
    if let Some(order_id) = order_id(event) {
        value.insert("af_order_id".to_owned(), json!(order_id));
    }
    let mut body = Map::new();
    body.insert("customerUserId".to_owned(), json!(customer_user_id(event)));
    body.insert("webDevKey".to_owned(), json!(dev_key));
    body.insert("eventType".to_owned(), json!("EVENT"));
    body.insert("eventName".to_owned(), json!(name));
    body.insert("eventRevenue".to_owned(), number_value(revenue));
    body.insert("eventRevenueCurrency".to_owned(), json!("USD"));
    body.insert("eventValue".to_owned(), Value::Object(value));
    body.insert(
        "timestamp".to_owned(),
        json!(
            millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis())
        ),
    );
    if let Some(ip) = attr(event, "$ip") {
        body.insert("ip".to_owned(), json!(ip));
    }
    Plan::Send {
        name,
        requests: vec![json_request(
            "POST",
            &format!("{APPSFLYER_PBA}/{}/event", encode_uri_component(bundle)),
            &Value::Object(body),
            Vec::new(),
        )],
        redact: vec![dev_key.to_owned()],
    }
}

/// Web funnel events (opt-in) through the Web S2S API.
fn apps_flyer_web(input: &BuildInput<'_>, concept: super::common::Concept) -> Plan {
    let event = input.event;
    if is_sandbox(event) {
        return skip("Sandbox funnel events are not sent to AppsFlyer, which has no web sandbox.");
    }
    let app = input.setting("web_app_id").unwrap_or_default();
    let Some(token) = input.secret("web_s2s_token") else {
        return skip("Funnel events need the AppsFlyer web app ID and Web S2S token.");
    };
    if app.is_empty() {
        return skip("Funnel events need the AppsFlyer web app ID and Web S2S token.");
    }
    let context = funnel_ad_context(event);
    let name = name_for(
        concept,
        |c| Some(default_analytics_name(c)),
        input.event_names,
    );
    let mut value = Map::new();
    value.insert(
        "event_id".to_owned(),
        event.get("id").cloned().unwrap_or(Value::Null),
    );
    for key in [
        "funnel_id",
        "funnel_name",
        "step_id",
        "step_type",
        "product_id",
    ] {
        value.insert(
            key.to_owned(),
            event.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    for (key, utm) in &context.utm {
        value.insert(key.clone(), json!(utm));
    }
    for (key, click) in &context.click_ids {
        value.insert(key.clone(), json!(click));
    }
    let mut body = Map::new();
    body.insert("event_name".to_owned(), json!(name));
    body.insert("event_value".to_owned(), Value::Object(value));
    body.insert(
        "user_id".to_owned(),
        json!({ "customer_user_id": text(event, "app_user_id").unwrap_or_default() }),
    );
    if concept == super::common::Concept::FunnelPurchase && context.revenue > 0.0 {
        body.insert("event_revenue".to_owned(), number_value(context.revenue));
        body.insert("event_revenue_currency".to_owned(), json!("USD"));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{APPSFLYER_WEB_S2S}/{}", encode_uri_component(app)),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Bearer {token}")),
            ],
            &json_body(&Value::Object(body)),
        )],
        redact: vec![token.to_owned()],
    }
}

// ---- Adjust ---------------------------------------------------------------------------------

/// `ADJUST_URL`.
pub const ADJUST_URL: &str = "https://s2s.adjust.com/event";

/// `buildAdjust`: a form-encoded S2S event with the step's token.
pub fn build_adjust(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Adjust.",
            event_type(event)
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Adjust.",
            event_type(event)
        ));
    }
    let event_token = super::common::setting_object(input.settings, "event_tokens")
        .and_then(|tokens| tokens.get(concept.as_str()))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    if event_token.is_empty() {
        return skip(&format!(
            "No Adjust event token is set for {}.",
            concept.as_str()
        ));
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    let app_token = match platform {
        Platform::Android => input.setting("android_app_token"),
        Platform::Ios => input.setting("ios_app_token"),
        _ => None,
    };
    let Some(app_token) = app_token else {
        return skip(&if matches!(platform, Platform::Ios | Platform::Android) {
            format!(
                "No Adjust app token is saved for {}.",
                if platform == Platform::Ios {
                    "iOS"
                } else {
                    "Android"
                }
            )
        } else {
            format!(
                "{} purchases are not sent to Adjust.",
                text(event, "store").unwrap_or_default()
            )
        });
    };
    let Some(adid) = attr(event, "$adjustId") else {
        return skip("The customer has no $adjustId attribute, so Adjust cannot match the event.");
    };
    let created_at = millis(event.get("event_timestamp_ms"))
        .unwrap_or_else(|| input.now.timestamp_millis())
        .div_euclid(1000);
    let mut pairs: Vec<(String, String)> = vec![
        ("s2s".to_owned(), "1".to_owned()),
        ("app_token".to_owned(), app_token.to_owned()),
        ("event_token".to_owned(), event_token.clone()),
        ("adid".to_owned(), adid),
        ("created_at_unix".to_owned(), created_at.to_string()),
        (
            "environment".to_owned(),
            if is_sandbox(event) {
                "sandbox"
            } else {
                "production"
            }
            .to_owned(),
        ),
    ];
    for (attribute, key) in [
        ("$idfa", "idfa"),
        ("$idfv", "idfv"),
        ("$gpsAdId", "gps_adid"),
        ("$ip", "ip_address"),
    ] {
        if let Some(value) = attr(event, attribute) {
            pairs.push((key.to_owned(), value));
        }
    }
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue >= 0.001 {
        pairs.push(("revenue".to_owned(), format!("{revenue}")));
        pairs.push(("currency".to_owned(), "USD".to_owned()));
    }
    let callback = json!({
        "app_user_id": text(event, "app_user_id")
            .or_else(|| text(event, "original_app_user_id"))
            .unwrap_or_default(),
        "app_id": event.get("app_id").cloned().unwrap_or(Value::Null),
        "product_id": event.get("product_id").cloned().unwrap_or(Value::Null),
    });
    pairs.push(("callback_params".to_owned(), json_body(&callback)));
    let mut headers = vec![(
        "content-type".to_owned(),
        "application/x-www-form-urlencoded".to_owned(),
    )];
    let oauth = input.secret("oauth_token");
    if let Some(oauth) = oauth {
        headers.push(("authorization".to_owned(), format!("Bearer {oauth}")));
    }
    Plan::Send {
        name: event_token,
        requests: vec![request(
            "POST",
            ADJUST_URL,
            headers,
            &super::common::form_body(&pairs),
        )],
        redact: oauth
            .map(|oauth| vec![oauth.to_owned()])
            .unwrap_or_default(),
    }
}

// ---- Meta -----------------------------------------------------------------------------------

/// `META_GRAPH`.
pub const META_GRAPH: &str = "https://graph.facebook.com/v21.0";

/// `META_NAMES`: the standard events Meta takes, funnel events included.
pub const META_NAMES: [(&str, &str); 9] = [
    ("trial_started", "StartTrial"),
    ("initial_purchase", "Subscribe"),
    ("trial_converted", "Subscribe"),
    ("renewal", "Subscribe"),
    ("non_subscription_purchase", "fb_mobile_purchase"),
    ("test", "Subscribe"),
    ("funnel_viewed", "ViewContent"),
    ("funnel_step_completed", "FunnelStepCompleted"),
    ("funnel_purchase", "Purchase"),
];

/// `meta_name`.
pub fn meta_name(concept: super::common::Concept) -> Option<&'static str> {
    META_NAMES
        .iter()
        .find(|(key, _)| *key == concept.as_str())
        .map(|(_, name)| *name)
}

fn valid_ad_id(value: Option<String>) -> Option<String> {
    value.filter(|id| !id.is_empty() && !id.chars().all(|c| c == '0' || c == '-'))
}

fn madid_of(event: &super::common::Event, platform: Platform) -> Option<String> {
    match platform {
        Platform::Ios => valid_ad_id(attr(event, "$idfa")),
        Platform::Android => {
            valid_ad_id(attr(event, "$gpsAdId")).or_else(|| valid_ad_id(attr(event, "$amazonAdId")))
        }
        // Anything else (a web purchase, an unknown store) matches on Amazon's advertising id.
        Platform::Web | Platform::Other => valid_ad_id(attr(event, "$amazonAdId")),
    }
}

/// Meta's extinfo: the 16-element app and device array both APIs take.
fn extinfo_of(context: &EventContext, platform: Platform) -> Value {
    json!([
        if platform == Platform::Android {
            "a2"
        } else {
            "i2"
        },
        context.bundle_id.clone().unwrap_or_default(),
        "",
        context.app_version.clone().unwrap_or_default(),
        context.platform_version.clone().unwrap_or_default(),
        "",
        context.locale.clone().unwrap_or_default(),
        "",
        "",
        0,
        0,
        "",
        0,
        0,
        0,
        ""
    ])
}

/// Meta reads the device's address from `X-Forwarded-For` when the server sends the request.
fn forwarded_for(event: &super::common::Event) -> Vec<(String, String)> {
    match attr(event, "$ip") {
        Some(ip) => vec![("x-forwarded-for".to_owned(), ip)],
        None => Vec::new(),
    }
}

/// `buildMeta`.
pub fn build_meta(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Meta.",
            event_type(event)
        ));
    };
    if meta_name(concept).is_none() {
        return skip(&format!(
            "{} events are not sent to Meta.",
            event_type(event)
        ));
    }
    let name = name_for(
        concept,
        |c| meta_name(c).map(str::to_owned),
        input.event_names,
    );
    if input.setting("api") == Some("app_events") {
        if concept.is_funnel() {
            return skip(
                "Web funnel events are website events, which Meta takes only through the Conversions API. Switch the integration type to send them.",
            );
        }
        return build_meta_app_events(input, concept, &name);
    }
    if concept == super::common::Concept::Test && !input.setting_set("test_event_code") {
        return skip(
            "Test events are sent to Meta only with a test event code, so they never count as real conversions.",
        );
    }
    let sandbox = is_sandbox(event);
    let dataset = if sandbox {
        input.setting("sandbox_dataset_id")
    } else {
        input.setting("dataset_id")
    };
    let token = if sandbox {
        input.secret("sandbox_access_token")
    } else {
        input.secret("access_token")
    };
    let (Some(dataset), Some(token)) = (dataset, token) else {
        return skip(if sandbox {
            "Sandbox events need a sandbox dataset ID and access token."
        } else {
            "No Meta dataset ID and access token are saved."
        });
    };
    if concept.is_funnel() {
        return build_meta_web(input, concept, &name, dataset, token);
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    let anon = attr(event, "$fbAnonId");
    let madid = madid_of(event, platform);
    if anon.is_none() && madid.is_none() {
        return skip(
            "The customer has no $fbAnonId or advertising id, so Meta cannot match the event.",
        );
    }
    let att = attr(event, "$attConsentStatus");
    let att_ok = platform != Platform::Ios || att.as_deref() == Some("authorized");
    if !att_ok && !input.setting_bool("send_without_att") {
        return skip(
            "iOS customers need $attConsentStatus = authorized (or turn on sending without ATT consent).",
        );
    }
    let mut user_data = Map::new();
    user_data.insert(
        "external_id".to_owned(),
        json!([super::common::sha256_hex(
            &text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        )]),
    );
    if let Some(madid) = madid {
        user_data.insert("madid".to_owned(), json!(madid));
    }
    if let Some(anon) = anon {
        user_data.insert("anon_id".to_owned(), json!(anon));
    }
    if let Some(email) = attr(event, "$email") {
        user_data.insert(
            "em".to_owned(),
            json!([super::common::sha256_hex(&email.trim().to_lowercase())]),
        );
    }
    if let Some(phone) = attr(event, "$phoneNumber") {
        let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            user_data.insert("ph".to_owned(), json!([super::common::sha256_hex(&digits)]));
        }
    }
    if let Some(ip) = attr(event, "$ip") {
        user_data.insert("client_ip_address".to_owned(), json!(ip));
    }
    let value = revenue_usd(event, reporting(input.settings)).max(0.0);
    let mut app_data = Map::new();
    app_data.insert(
        "advertiser_tracking_enabled".to_owned(),
        json!(if att_ok { 1 } else { 0 }),
    );
    app_data.insert("application_tracking_enabled".to_owned(), json!(1));
    app_data.insert("extinfo".to_owned(), extinfo_of(input.context, platform));
    if let Some(idfv) = attr(event, "$idfv") {
        app_data.insert("vendor_id".to_owned(), json!(idfv));
    }
    let event_time = millis(event.get("event_timestamp_ms"))
        .unwrap_or_else(|| input.now.timestamp_millis())
        .div_euclid(1000);
    let payload = json!({
        "event_name": name,
        "event_time": event_time,
        "event_id": text(event, "id").unwrap_or_default(),
        "action_source": "app",
        "user_data": Value::Object(user_data),
        "custom_data": {
            "currency": "USD",
            "value": number_value(value),
            "order_id": text(event, "transaction_id")
                .or_else(|| text(event, "id"))
                .unwrap_or_default(),
            "content_type": "product",
            "content_ids": [event.get("product_id").cloned().unwrap_or(Value::Null)],
            "contents": [{ "id": event.get("product_id").cloned().unwrap_or(Value::Null), "quantity": 1 }],
        },
        "app_data": Value::Object(app_data),
    });
    let mut body = Map::new();
    body.insert("data".to_owned(), json!([payload]));
    body.insert("access_token".to_owned(), json!(token));
    body.insert("partner_agent".to_owned(), json!("fullrevenue"));
    if let Some(code) = input.setting("test_event_code") {
        body.insert("test_event_code".to_owned(), json!(code));
    }
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    headers.extend(forwarded_for(event));
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{META_GRAPH}/{}/events", encode_uri_component(dataset)),
            headers,
            &json_body(&Value::Object(body)),
        )],
        redact: vec![token.to_owned()],
    }
}

/// The App Events API, Meta's older app activities endpoint.
fn build_meta_app_events(
    input: &BuildInput<'_>,
    concept: super::common::Concept,
    name: &str,
) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    if concept == super::common::Concept::Test && !sandbox {
        return skip(
            "Meta's App Events API has no test mode, so a production test event would count as a real conversion. Send the test event to the sandbox app (Sandbox environment) instead.",
        );
    }
    let app_id = if sandbox {
        input.setting("sandbox_app_id").unwrap_or_default()
    } else {
        input.setting("app_id").unwrap_or_default()
    };
    let token = if sandbox {
        input.secret("sandbox_client_token")
    } else {
        input.secret("client_token")
    };
    let Some(token) = token else {
        return skip(if sandbox {
            "Sandbox events need a sandbox app ID and client token."
        } else {
            "No Meta app ID and client token are saved."
        });
    };
    if app_id.is_empty() {
        return skip(if sandbox {
            "Sandbox events need a sandbox app ID and client token."
        } else {
            "No Meta app ID and client token are saved."
        });
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    if platform == Platform::Web {
        return skip(&format!(
            "{} purchases are web purchases, which Meta's App Events API does not take: it reports app events only.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let anon = attr(event, "$fbAnonId");
    let madid = madid_of(event, platform);
    if anon.is_none() && madid.is_none() {
        return skip(
            "The customer has no $fbAnonId or advertising id, so Meta cannot match the event.",
        );
    }
    if platform == Platform::Ios
        && attr(event, "$attConsentStatus").as_deref() != Some("authorized")
    {
        return skip(
            "App Store customers need $attConsentStatus = authorized for Meta's App Events API.",
        );
    }
    let value = revenue_usd(event, reporting(input.settings)).max(0.0);
    let mut body = Map::new();
    body.insert("event".to_owned(), json!("CUSTOM_APP_EVENTS"));
    body.insert("advertiser_tracking_enabled".to_owned(), json!("1"));
    body.insert("application_tracking_enabled".to_owned(), json!("1"));
    body.insert(
        "app_user_id".to_owned(),
        json!(
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        ),
    );
    body.insert("client_token".to_owned(), json!(token));
    match madid {
        Some(madid) => {
            body.insert("advertiser_id".to_owned(), json!(madid));
        }
        None => {
            body.insert("anon_id".to_owned(), json!(anon));
        }
    }
    body.insert(
        "custom_events".to_owned(),
        json!([{
            "_eventName": name,
            "fb_content": [{ "id": event.get("product_id").cloned().unwrap_or(Value::Null), "quantity": 1 }],
            "_valueToSum": number_value(value),
            "fb_content_type": "product",
            "fb_currency": "USD",
            "fb_order_id": text(event, "transaction_id").or_else(|| text(event, "id")).unwrap_or_default(),
            "_logTime": millis(event.get("event_timestamp_ms"))
                .unwrap_or_else(|| input.now.timestamp_millis())
                .div_euclid(1000),
        }]),
    );
    let mut ud = Map::new();
    if let Some(email) = attr(event, "$email") {
        ud.insert(
            "em".to_owned(),
            json!(super::common::sha256_hex(&email.trim().to_lowercase())),
        );
    }
    if let Some(phone) = attr(event, "$phoneNumber") {
        let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            ud.insert("ph".to_owned(), json!(super::common::sha256_hex(&digits)));
        }
    }
    if !ud.is_empty() {
        body.insert("ud".to_owned(), Value::Object(ud));
    }
    body.insert("extinfo".to_owned(), extinfo_of(input.context, platform));
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    headers.extend(forwarded_for(event));
    Plan::Send {
        name: name.to_owned(),
        requests: vec![request(
            "POST",
            &format!("{META_GRAPH}/{}/activities", encode_uri_component(app_id)),
            headers,
            &json_body(&Value::Object(body)),
        )],
        redact: vec![token.to_owned()],
    }
}

/// Web funnel events as website events.
fn build_meta_web(
    input: &BuildInput<'_>,
    concept: super::common::Concept,
    name: &str,
    dataset: &str,
    token: &str,
) -> Plan {
    let event = input.event;
    let context = funnel_ad_context(event);
    let (Some(user_agent), Some(page_url)) = (context.user_agent.clone(), context.page_url.clone())
    else {
        return skip(
            "Meta website events need the visitor's browser user agent and page URL; FullRevenue records them for funnel visits that start after an integration asks for funnel events.",
        );
    };
    let overridden = input
        .event_names
        .get(concept.as_str())
        .and_then(Value::as_str)
        .is_some_and(|name| !name.trim().is_empty());
    let final_name = if concept == super::common::Concept::FunnelStepCompleted
        && context.email_step
        && !overridden
    {
        "Lead".to_owned()
    } else {
        name.to_owned()
    };
    let at =
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis());
    let mut user_data = Map::new();
    user_data.insert(
        "external_id".to_owned(),
        json!([super::common::sha256_hex(
            &text(event, "app_user_id").unwrap_or_default()
        )]),
    );
    user_data.insert("client_user_agent".to_owned(), json!(user_agent));
    if let Some(ip) = context.ip.clone() {
        user_data.insert("client_ip_address".to_owned(), json!(ip));
    }
    if let Some(fbclid) = context.click_ids.get("fbclid") {
        user_data.insert("fbc".to_owned(), json!(format!("fb.1.{at}.{fbclid}")));
    }
    let mut custom_data = Map::new();
    if let Some(name) = event.get("funnel_name").filter(|value| !value.is_null()) {
        custom_data.insert("content_name".to_owned(), name.clone());
    }
    custom_data.insert("content_category".to_owned(), json!("funnel"));
    if let Some(id) = event.get("funnel_id").filter(|value| !value.is_null()) {
        custom_data.insert("funnel_id".to_owned(), id.clone());
    }
    if concept == super::common::Concept::FunnelStepCompleted {
        for key in ["step_id", "step_type"] {
            if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
                custom_data.insert(key.to_owned(), value.clone());
            }
        }
    }
    if concept == super::common::Concept::FunnelPurchase {
        custom_data.insert("currency".to_owned(), json!("USD"));
        custom_data.insert("value".to_owned(), number_value(context.revenue));
        custom_data.insert("content_type".to_owned(), json!("product"));
        if let Some(product_id) = text(event, "product_id") {
            custom_data.insert("content_ids".to_owned(), json!([product_id]));
        }
    }
    let payload = json!({
        "event_name": final_name,
        "event_time": at.div_euclid(1000),
        "event_id": text(event, "id").unwrap_or_default(),
        "action_source": "website",
        "event_source_url": page_url,
        "user_data": Value::Object(user_data),
        "custom_data": Value::Object(custom_data),
    });
    let mut body = Map::new();
    body.insert("data".to_owned(), json!([payload]));
    body.insert("access_token".to_owned(), json!(token));
    body.insert("partner_agent".to_owned(), json!("fullrevenue"));
    if let Some(code) = input.setting("test_event_code") {
        body.insert("test_event_code".to_owned(), json!(code));
    }
    Plan::Send {
        name: final_name,
        requests: vec![json_request(
            "POST",
            &format!("{META_GRAPH}/{}/events", encode_uri_component(dataset)),
            &Value::Object(body),
            Vec::new(),
        )],
        redact: vec![token.to_owned()],
    }
}

/// `e.type` as text, for a skip reason.
fn event_type(event: &super::common::Event) -> String {
    text(event, "type").unwrap_or_default()
}
