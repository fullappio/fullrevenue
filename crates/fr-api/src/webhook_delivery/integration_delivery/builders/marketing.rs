//! The Batch D marketing partners: Airship, Braze, CleverTap, Customer.io, Discord, Intercom,
//! Iterable and OneSignal.
//!
//! Sources, ported literally: `packages/core/src/integrations/{airship,braze,clevertap,customerio,
//! discord,intercom,iterable,onesignal}.ts`.

use serde_json::{Map, Value, json};

use super::common::{
    Concept, Platform, attr, basic_auth, concept_of, default_analytics_name, encode_uri_component,
    is_anonymous, is_sandbox, iso, iso_millis, json_body, millis, name_for, number_value,
    platform_of, reporting, revenue_usd, sha256_hex, subscription_status_of, text, usd,
};
use super::{BuildInput, Plan, request, skip};

// ---- Airship --------------------------------------------------------------------------------

/// `AIRSHIP_HOSTS`.
const AIRSHIP_HOSTS: [(&str, &str); 2] = [
    ("us", "https://go.urbanairship.com"),
    ("eu", "https://go.airship.eu"),
];

/// The steps Airship shows money for.
const MONEY: [&str; 4] = [
    "initial_purchase",
    "trial_converted",
    "renewal",
    "non_subscription_purchase",
];

/// `compact(o)`: a JSON object without its null members.
fn compact(value: Map<String, Value>) -> Value {
    Value::Object(
        value
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .collect(),
    )
}

/// The channel key Airship addresses for this store.
fn channel_key(store: Option<&str>, sdk_platform: Option<&str>) -> &'static str {
    if store == Some("AMAZON") {
        return "amazon_channel";
    }
    match platform_of(store, sdk_platform) {
        Platform::Ios => "ios_channel",
        Platform::Android => "android_channel",
        _ => "channel",
    }
}

/// `occurred(ms)`: ISO 8601 without a zone (UTC).
fn occurred(ms: i64) -> String {
    iso_millis(ms).chars().take(19).collect()
}

/// `buildAirship`.
pub fn build_airship(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let app_key = if sandbox {
        input.setting_text("sandbox_app_key")
    } else {
        input.setting_text("app_key")
    };
    let token = if sandbox {
        input.secret("sandbox_token")
    } else {
        input.secret("token")
    };
    let Some(token) = token else {
        return skip(if sandbox {
            "Sandbox events need a sandbox app key and token (a second Airship project)."
        } else {
            "No Airship app key and token are saved."
        });
    };
    if app_key.is_empty() {
        return skip(if sandbox {
            "Sandbox events need a sandbox app key and token (a second Airship project)."
        } else {
            "No Airship app key and token are saved."
        });
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Airship.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Airship.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    )
    .to_lowercase();
    let channel = attr(event, "$airshipChannelId")
        .map(|channel| channel.trim().to_owned())
        .filter(|channel| !channel.is_empty());
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    if channel.is_none() && (app_user_id.is_empty() || is_anonymous(&app_user_id)) {
        return skip(
            "Anonymous customers need the $airshipChannelId attribute: Airship knows them only by channel, or by a named user that matches the app user id.",
        );
    }
    let user = match channel.as_deref() {
        Some(channel) => {
            json!({ channel_key(text(event, "store").as_deref(), input.context.platform.as_deref()): channel })
        }
        None => json!({ "named_user_id": app_user_id }),
    };
    let host = input
        .setting("region")
        .and_then(|region| {
            AIRSHIP_HOSTS
                .iter()
                .find(|(key, _)| *key == region)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://go.urbanairship.com");
    let headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        (
            "accept".to_owned(),
            "application/vnd.urbanairship+json; version=3".to_owned(),
        ),
        ("authorization".to_owned(), format!("Bearer {token}")),
        ("x-ua-appkey".to_owned(), app_key.clone()),
    ];
    let time_ms =
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis());
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut properties = Map::new();
    for key in [
        "product_id",
        "store",
        "environment",
        "period_type",
        "entitlement_ids",
        "presented_offering_id",
        "transaction_id",
        "original_transaction_id",
        "app_user_id",
        "original_app_user_id",
        "country_code",
    ] {
        if let Some(value) = event.get(key) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    properties.insert("revenue".to_owned(), number_value(revenue));
    properties.insert("currency".to_owned(), json!("USD"));
    for (key, value) in [
        (
            "price_in_purchased_currency",
            event.get("price_in_purchased_currency"),
        ),
        ("purchased_currency", event.get("currency")),
        ("cancel_reason", event.get("cancel_reason")),
        ("expiration_reason", event.get("expiration_reason")),
        ("new_product_id", event.get("new_product_id")),
        ("is_trial_conversion", event.get("is_trial_conversion")),
        ("offer_code", event.get("offer_code")),
    ] {
        if let Some(value) = value {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    let purchased_at = millis(event.get("purchased_at_ms"))
        .filter(|ms| *ms != 0)
        .map(occurred);
    properties.insert(
        "purchased_at".to_owned(),
        purchased_at.map_or(Value::Null, Value::from),
    );
    let expiration_at = millis(event.get("expiration_at_ms"))
        .filter(|ms| *ms != 0)
        .map(occurred);
    properties.insert(
        "expiration_at".to_owned(),
        expiration_at.map_or(Value::Null, Value::from),
    );
    let mut body = Map::new();
    body.insert("name".to_owned(), json!(name));
    if MONEY.contains(&concept.as_str()) && revenue > 0.0 {
        body.insert("value".to_owned(), number_value(revenue));
    }
    body.insert(
        "transaction".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    body.insert("properties".to_owned(), compact(properties));
    let payload = json!([{
        "occurred": occurred(time_ms),
        "user": user,
        "body": Value::Object(body),
    }]);
    let mut requests = vec![request(
        "POST",
        &format!("{host}/api/custom-events"),
        headers.clone(),
        &json_body(&payload),
    )];
    if input.setting_bool("set_attributes")
        && let Some(status) = subscription_status_of(event)
    {
        let attributes = json!([{
            "action": "set",
            "key": "rc_subscription_status",
            "value": status,
            "timestamp": occurred(time_ms).replace('T', " "),
        }]);
        let (url, body) = match channel.as_deref() {
            Some(channel) => (
                format!("{host}/api/channels/attributes"),
                json!({
                    "audience": { channel_key(text(event, "store").as_deref(), input.context.platform.as_deref()): channel },
                    "attributes": attributes,
                }),
            ),
            None => (
                format!(
                    "{host}/api/named_users/{}/attributes",
                    encode_uri_component(&app_user_id)
                ),
                json!({ "attributes": attributes }),
            ),
        };
        requests.push(request("POST", &url, headers, &json_body(&body)));
    }
    Plan::Send {
        name,
        requests,
        redact: vec![token.to_owned()],
    }
}

// ---- Braze ----------------------------------------------------------------------------------

/// Braze REST endpoints by instance.
pub const BRAZE_ENDPOINTS: [&str; 15] = [
    "https://rest.iad-01.braze.com",
    "https://rest.iad-02.braze.com",
    "https://rest.iad-03.braze.com",
    "https://rest.iad-04.braze.com",
    "https://rest.iad-05.braze.com",
    "https://rest.iad-06.braze.com",
    "https://rest.iad-07.braze.com",
    "https://rest.iad-08.braze.com",
    "https://rest.us-10.braze.com",
    "https://rest.fra-01.braze.eu",
    "https://rest.fra-02.braze.eu",
    "https://rest.au-01.braze.com",
    "https://rest.id-01.braze.com",
    "https://rest.jp-01.braze.com",
    "https://rest.kr-01.braze.com",
];

/// `brazeEndpointOk`: `https://rest.<cluster>.braze.com` or `.braze.eu`, nothing after it.
pub fn braze_endpoint_ok(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://rest.") else {
        return false;
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let Some((cluster, domain)) = rest.split_once('.') else {
        return false;
    };
    if cluster.is_empty()
        || !cluster
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return false;
    }
    domain == "braze.com" || domain == "braze.eu"
}

/// `buildBraze`.
pub fn build_braze(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_api_key")
    } else {
        input.secret("api_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox REST API key."
        } else {
            "No Braze REST API key is saved."
        });
    };
    let endpoint = input.setting("rest_endpoint").unwrap_or_default();
    if !braze_endpoint_ok(endpoint) {
        return skip("Set your Braze REST endpoint, such as https://rest.iad-01.braze.com.");
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Braze.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Braze.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let alias_name = attr(event, "$brazeAliasName");
    let alias_label = attr(event, "$brazeAliasLabel");
    let who = match (alias_name, alias_label) {
        (Some(alias_name), Some(alias_label)) => json!({
            "user_alias": { "alias_name": alias_name, "alias_label": alias_label },
        }),
        _ => json!({
            "external_id": text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default(),
        }),
    };
    let app = match input.setting("app_id") {
        Some(app_id) => json!({ "app_id": app_id }),
        None => json!({}),
    };
    let time = iso_millis(
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis()),
    );
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut properties = Map::new();
    for key in [
        "product_id",
        "store",
        "environment",
        "period_type",
        "entitlement_ids",
        "presented_offering_id",
        "transaction_id",
        "original_transaction_id",
        "app_user_id",
        "original_app_user_id",
        "country_code",
    ] {
        if let Some(value) = event.get(key) {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    properties.insert("revenue".to_owned(), number_value(revenue));
    properties.insert("currency".to_owned(), json!("USD"));
    for (key, value) in [
        (
            "price_in_purchased_currency",
            event.get("price_in_purchased_currency"),
        ),
        ("purchased_currency", event.get("currency")),
        ("cancel_reason", event.get("cancel_reason")),
        ("expiration_reason", event.get("expiration_reason")),
        ("new_product_id", event.get("new_product_id")),
        ("is_trial_conversion", event.get("is_trial_conversion")),
        ("offer_code", event.get("offer_code")),
    ] {
        if let Some(value) = value {
            properties.insert(key.to_owned(), value.clone());
        }
    }
    properties.insert(
        "purchased_at".to_owned(),
        iso(millis(event.get("purchased_at_ms"))).map_or(Value::Null, Value::from),
    );
    properties.insert(
        "expiration_at".to_owned(),
        iso(millis(event.get("expiration_at_ms"))).map_or(Value::Null, Value::from),
    );
    let mut events = vec![json!({
        "name": name,
        "time": time,
        "properties": compact(properties),
    })];
    // `{...who, ...app, …}`: the identity and the optional Braze app.
    if let (Some(entry), Some(identity), Some(app)) = (
        events.first_mut().and_then(Value::as_object_mut),
        who.as_object(),
        app.as_object(),
    ) {
        for (key, value) in identity.iter().chain(app.iter()) {
            entry.insert(key.clone(), value.clone());
        }
    }
    let mut body = Map::new();
    if let Some(status) = subscription_status_of(event) {
        let mut attribute = who.clone();
        if let Some(attribute) = attribute.as_object_mut() {
            attribute.insert("rc_subscription_status".to_owned(), json!(status));
            body.insert(
                "attributes".to_owned(),
                json!([Value::Object(attribute.clone())]),
            );
        }
    }
    if MONEY.contains(&concept.as_str()) && revenue > 0.0 {
        let product = text(event, "product_id").unwrap_or_else(|| "unknown".to_owned());
        if input.setting("revenue_format") == Some("purchase") {
            let mut purchase = Map::new();
            for (key, value) in who.as_object().into_iter().flatten() {
                purchase.insert(key.clone(), value.clone());
            }
            for (key, value) in app.as_object().into_iter().flatten() {
                purchase.insert(key.clone(), value.clone());
            }
            purchase.insert("product_id".to_owned(), json!(product));
            purchase.insert("currency".to_owned(), json!("USD"));
            purchase.insert("price".to_owned(), number_value(revenue));
            purchase.insert("quantity".to_owned(), json!(1));
            purchase.insert("time".to_owned(), json!(time));
            let mut purchase_properties = Map::new();
            purchase_properties.insert("rc_event_name".to_owned(), json!(name));
            for (key, value) in [
                ("store", event.get("store")),
                ("environment", event.get("environment")),
                ("transaction_id", event.get("transaction_id")),
            ] {
                if let Some(value) = value {
                    purchase_properties.insert(key.to_owned(), value.clone());
                }
            }
            purchase.insert("properties".to_owned(), compact(purchase_properties));
            body.insert("purchases".to_owned(), json!([Value::Object(purchase)]));
        } else {
            let mut order = Map::new();
            for (key, value) in who.as_object().into_iter().flatten() {
                order.insert(key.clone(), value.clone());
            }
            for (key, value) in app.as_object().into_iter().flatten() {
                order.insert(key.clone(), value.clone());
            }
            order.insert("name".to_owned(), json!("ecommerce.order_placed"));
            order.insert("time".to_owned(), json!(time));
            let mut metadata = Map::new();
            metadata.insert("rc_event_name".to_owned(), json!(name));
            for (key, value) in [
                ("environment", event.get("environment")),
                ("period_type", event.get("period_type")),
            ] {
                if let Some(value) = value {
                    metadata.insert(key.to_owned(), value.clone());
                }
            }
            order.insert(
                "properties".to_owned(),
                json!({
                    "order_id": text(event, "transaction_id")
                        .or_else(|| text(event, "id"))
                        .unwrap_or_default(),
                    "total_value": number_value(revenue),
                    "currency": "USD",
                    "total_discounts": 0,
                    "source": text(event, "store").unwrap_or_else(|| "unknown".to_owned()),
                    "products": [{
                        "product_id": product,
                        "product_name": product,
                        "variant_id": product,
                        "quantity": 1,
                        "price": number_value(revenue),
                    }],
                    "metadata": compact(metadata),
                }),
            );
            events.push(Value::Object(order));
        }
    }
    body.insert("events".to_owned(), Value::Array(events));
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{}/users/track", endpoint.trim_end_matches('/')),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Bearer {key}")),
            ],
            &json_body(&Value::Object(body)),
        )],
        redact: vec![key.to_owned()],
    }
}

// ---- CleverTap ------------------------------------------------------------------------------

/// CleverTap's hosts by region (`api.clevertap.com` is Europe, the default).
pub const CLEVERTAP_REGIONS: [(&str, &str); 6] = [
    ("eu", "https://api.clevertap.com"),
    ("in1", "https://in1.api.clevertap.com"),
    ("sg1", "https://sg1.api.clevertap.com"),
    ("us1", "https://us1.api.clevertap.com"),
    ("aps3", "https://aps3.api.clevertap.com"),
    ("mec1", "https://mec1.api.clevertap.com"),
];

/// `buildCleverTap`.
pub fn build_clevertap(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let account = if sandbox {
        input.setting_text("sandbox_account_id")
    } else {
        input.setting_text("account_id")
    };
    let passcode = if sandbox {
        input.secret("sandbox_passcode")
    } else {
        input.secret("passcode")
    };
    let Some(passcode) = passcode else {
        return skip(if sandbox {
            "Sandbox events need a sandbox account ID and passcode (a second CleverTap account)."
        } else {
            "No CleverTap account ID and passcode are saved."
        });
    };
    if account.is_empty() {
        return skip(if sandbox {
            "Sandbox events need a sandbox account ID and passcode (a second CleverTap account)."
        } else {
            "No CleverTap account ID and passcode are saved."
        });
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to CleverTap.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to CleverTap.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let host = input
        .setting("region")
        .and_then(|region| {
            CLEVERTAP_REGIONS
                .iter()
                .find(|(key, _)| *key == region)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://api.clevertap.com");
    let ct_id = attr(event, "$clevertapId")
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    let who = match ct_id {
        Some(id) => json!({ "objectId": id }),
        None => json!({
            "identity": text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default(),
        }),
    };
    let ts = millis(event.get("event_timestamp_ms"))
        .unwrap_or_else(|| input.now.timestamp_millis())
        .div_euclid(1000);
    let mut evt_data = Map::new();
    for key in [
        "product_id",
        "store",
        "environment",
        "period_type",
        "presented_offering_id",
        "transaction_id",
        "original_transaction_id",
        "app_user_id",
        "original_app_user_id",
        "country_code",
    ] {
        if let Some(value) = event.get(key) {
            evt_data.insert(key.to_owned(), value.clone());
        }
    }
    evt_data.insert(
        "entitlement_ids".to_owned(),
        match event.get("entitlement_ids").and_then(Value::as_array) {
            Some(ids) => json!(
                ids.iter()
                    .filter_map(|id| match id {
                        Value::String(text) => Some(text.clone()),
                        Value::Null => None,
                        other => Some(other.to_string()),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            None => Value::Null,
        },
    );
    evt_data.insert(
        "revenue".to_owned(),
        number_value(revenue_usd(event, reporting(input.settings))),
    );
    evt_data.insert("currency".to_owned(), json!("USD"));
    for (key, value) in [
        (
            "price_in_purchased_currency",
            event.get("price_in_purchased_currency"),
        ),
        ("purchased_currency", event.get("currency")),
        ("event_id", event.get("id")),
        ("cancel_reason", event.get("cancel_reason")),
        ("expiration_reason", event.get("expiration_reason")),
        ("new_product_id", event.get("new_product_id")),
        ("is_trial_conversion", event.get("is_trial_conversion")),
        ("offer_code", event.get("offer_code")),
    ] {
        if let Some(value) = value {
            evt_data.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in [
        ("purchased_at", millis(event.get("purchased_at_ms"))),
        ("expiration_at", millis(event.get("expiration_at_ms"))),
    ] {
        evt_data.insert(
            key.to_owned(),
            value.map_or(Value::Null, |ms| json!(ms.div_euclid(1000))),
        );
    }
    let mut record = Map::new();
    if let Some(who) = who.as_object() {
        for (key, value) in who {
            record.insert(key.clone(), value.clone());
        }
    }
    record.insert("ts".to_owned(), json!(ts));
    record.insert("type".to_owned(), json!("event"));
    record.insert("evtName".to_owned(), json!(name));
    record.insert("evtData".to_owned(), compact(evt_data));
    let mut records = vec![Value::Object(record)];
    if let Some(status) = subscription_status_of(event) {
        let mut profile = Map::new();
        if let Some(who) = who.as_object() {
            for (key, value) in who {
                profile.insert(key.clone(), value.clone());
            }
        }
        profile.insert("ts".to_owned(), json!(ts));
        profile.insert("type".to_owned(), json!("profile"));
        profile.insert(
            "profileData".to_owned(),
            json!({ "rc_subscription_status": status }),
        );
        records.push(Value::Object(profile));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!("{host}/1/upload"),
            vec![
                (
                    "content-type".to_owned(),
                    "application/json; charset=utf-8".to_owned(),
                ),
                ("x-clevertap-account-id".to_owned(), account),
                ("x-clevertap-passcode".to_owned(), passcode.to_owned()),
            ],
            &json_body(&json!({ "d": records })),
        )],
        redact: vec![passcode.to_owned()],
    }
}

// ---- Customer.io ----------------------------------------------------------------------------

/// `CUSTOMERIO_HOSTS`.
const CUSTOMERIO_HOSTS: [(&str, &str); 2] = [
    ("us", "https://track.customer.io"),
    ("eu", "https://track-eu.customer.io"),
];

const CROCKFORD: [char; 32] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'J',
    'K', 'M', 'N', 'P', 'Q', 'R', 'S', 'T', 'V', 'W', 'X', 'Y', 'Z',
];

/// `eventUlid`: a ULID that is the same for the same event — the event time as the 48-bit time part,
/// then 80 bits of the SHA-256 of the event id.
pub fn event_ulid(event_id: &str, time_ms: i64) -> String {
    let hash = sha256_hex(event_id);
    let prefix = u128::from_str_radix(&hash[..20], 16).unwrap_or(0);
    let time = time_ms.clamp(0, (1 << 48) - 1) as u128;
    let mut n = (time << 80) | prefix;
    let mut out = ['0'; 26];
    for index in (0..26).rev() {
        out[index] = CROCKFORD[(n & 31) as usize];
        n >>= 5;
    }
    out.iter().collect()
}

/// `buildCustomerio`.
pub fn build_customerio(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let site = if sandbox {
        input.setting_text("sandbox_site_id")
    } else {
        input.setting_text("site_id")
    };
    let key = if sandbox {
        input.secret("sandbox_api_key")
    } else {
        input.secret("api_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox site ID and API key (a second Customer.io workspace)."
        } else {
            "No Customer.io site ID and API key are saved."
        });
    };
    if site.is_empty() {
        return skip(if sandbox {
            "Sandbox events need a sandbox site ID and API key (a second Customer.io workspace)."
        } else {
            "No Customer.io site ID and API key are saved."
        });
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Customer.io.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Customer.io.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let host = input
        .setting("region")
        .and_then(|region| {
            CUSTOMERIO_HOSTS
                .iter()
                .find(|(key, _)| *key == region)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://track.customer.io");
    let person = attr(event, "$customerioId")
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| {
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        });
    let path = format!("{host}/api/v1/customers/{}", encode_uri_component(&person));
    let time_ms =
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis());
    let status = subscription_status_of(event);
    let email = attr(event, "$email")
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty());
    let mut identify = Map::new();
    if let Some(email) = email {
        identify.insert("email".to_owned(), json!(email));
    }
    if let Some(app_user_id) = event.get("app_user_id") {
        identify.insert("app_user_id".to_owned(), app_user_id.clone());
    }
    if let Some(status) = status {
        identify.insert("rc_subscription_status".to_owned(), json!(status));
    }
    let mut data = Map::new();
    for key in ["app_id", "app_user_id", "original_app_user_id"] {
        if let Some(value) = event.get(key) {
            data.insert(key.to_owned(), value.clone());
        }
    }
    data.insert(
        "platform".to_owned(),
        json!(
            platform_of(
                text(event, "store").as_deref(),
                input.context.platform.as_deref()
            )
            .as_str()
        ),
    );
    if let Some(status) = status {
        data.insert("rc_subscription_status".to_owned(), json!(status));
    }
    data.insert("currency".to_owned(), json!("USD"));
    data.insert(
        "revenue".to_owned(),
        number_value(revenue_usd(event, reporting(input.settings))),
    );
    for key in [
        "entitlement_ids",
        "product_id",
        "price_in_purchased_currency",
        "cancel_reason",
        "expiration_reason",
        "new_product_id",
        "is_trial_conversion",
        "offer_code",
    ] {
        if let Some(value) = event.get(key) {
            data.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in [
        ("purchased_currency", event.get("currency")),
        ("transaction_id", event.get("transaction_id")),
        (
            "original_transaction_id",
            event.get("original_transaction_id"),
        ),
        ("period_type", event.get("period_type")),
        ("store", event.get("store")),
        ("environment", event.get("environment")),
        ("is_family_share", event.get("is_family_share")),
        ("presented_offering_id", event.get("presented_offering_id")),
        ("country_code", event.get("country_code")),
    ] {
        if let Some(value) = value {
            data.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in [
        ("purchased_at", millis(event.get("purchased_at_ms"))),
        ("expiration_at", millis(event.get("expiration_at_ms"))),
    ] {
        data.insert(
            key.to_owned(),
            value.map_or(Value::Null, |ms| json!(ms.div_euclid(1000))),
        );
    }
    let headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        ("authorization".to_owned(), basic_auth(&site, key)),
    ];
    Plan::Send {
        name: name.clone(),
        requests: vec![
            request(
                "PUT",
                &path,
                headers.clone(),
                &json_body(&compact(identify)),
            ),
            request(
                "POST",
                &format!("{path}/events"),
                headers,
                &json_body(&json!({
                    "name": name,
                    "id": event_ulid(&text(event, "id").unwrap_or_default(), time_ms),
                    "timestamp": time_ms.div_euclid(1000),
                    "data": compact(data),
                })),
            ),
        ],
        redact: vec![key.to_owned(), basic_auth(&site, key)],
    }
}

// ---- Discord --------------------------------------------------------------------------------

const DISCORD_GOOD: i64 = 5_763_719;
const DISCORD_BAD: i64 = 15_548_997;

/// `discordEscape`: markdown and mention characters become literal text.
pub fn discord_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_break = false;
    for c in value.chars() {
        if c == '\r' || c == '\n' {
            if !last_was_break {
                out.push(' ');
            }
            last_was_break = true;
            continue;
        }
        last_was_break = false;
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '~' | '|' | '<' | '>' | '[' | ']' | '(' | ')' | '#'
        ) {
            out.push('\\');
        }
        if c == '@' {
            out.push('@');
            out.push('\u{200b}');
        } else {
            out.push(c);
        }
    }
    out
}

/// `cut`: at most `max` characters, with an ellipsis when cut.
fn cut(value: &str, max: usize) -> String {
    if value.chars().count() > max {
        let mut out: String = value.chars().take(max - 1).collect();
        out.push('…');
        out
    } else {
        value.to_owned()
    }
}

/// `discordWebhookOk`: `https://discord.com/api/webhooks/<id>/<token>`.
pub fn discord_webhook_ok(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    let host_ok = [
        "discord.com",
        "discordapp.com",
        "ptb.discord.com",
        "canary.discord.com",
    ]
    .contains(&host);
    if !host_ok {
        return false;
    }
    let path = url.path().trim_end_matches('/');
    let Some(rest) = path.strip_prefix("/api/") else {
        return false;
    };
    let rest = match rest.strip_prefix('v') {
        Some(after_version) => match after_version.split_once('/') {
            Some((version, rest)) if version.chars().all(|c| c.is_ascii_digit()) => rest,
            _ => return false,
        },
        None => rest,
    };
    let Some(rest) = rest.strip_prefix("webhooks/") else {
        return false;
    };
    let Some((id, token)) = rest.split_once('/') else {
        return false;
    };
    !id.is_empty()
        && id.chars().all(|c| c.is_ascii_digit())
        && !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !token.contains('/')
}

/// The webhook token (the URL's last path segment), so a log line that quotes only the token is
/// scrubbed too.
fn discord_token(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let path = url.path().trim_end_matches('/');
    path.rsplit('/').next().map(str::to_owned)
}

/// `buildDiscord`.
pub fn build_discord(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(url) = input.secret("webhook_url") else {
        return skip("No Discord webhook URL is saved.");
    };
    if !discord_webhook_ok(url) {
        return skip("The saved Discord webhook URL is not a discord.com webhook.");
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not posted to Discord.",
            text(event, "type").unwrap_or_default()
        ));
    };
    let Some(line) = super::catalog::slack_line(concept) else {
        return skip(&format!(
            "{} events are not posted to Discord.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not posted to Discord.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let refund = concept == Concept::Cancellation
        && event.get("cancel_reason").and_then(Value::as_str) == Some("CUSTOMER_SUPPORT");
    let verb = if refund { "was refunded" } else { line.verb };
    let who = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_else(|| "unknown".to_owned());
    let customer = match (
        input.context.dashboard_url.as_deref(),
        input.context.project_id.as_deref(),
    ) {
        (Some(dashboard), Some(project)) => format!(
            "[{}]({dashboard}/projects/{}/customers/{})",
            discord_escape(&who),
            encode_uri_component(project),
            encode_uri_component(&who)
                .replace('(', "%28")
                .replace(')', "%29")
        ),
        _ => discord_escape(&who),
    };
    let product = if concept == Concept::ProductChange {
        match (text(event, "product_id"), text(event, "new_product_id")) {
            (Some(product), Some(new_product)) => format!("{product} → {new_product}"),
            _ => text(event, "product_id").unwrap_or_default(),
        }
    } else {
        text(event, "product_id").unwrap_or_default()
    };
    let revenue = revenue_usd(event, reporting(input.settings));
    let money = line.money || refund;
    let mut fields: Vec<Value> = Vec::new();
    if !product.is_empty() {
        fields.push(json!({
            "name": "Product",
            "value": cut(&discord_escape(&product), 1024),
            "inline": true,
        }));
    }
    if money {
        fields.push(json!({ "name": "Revenue", "value": usd(revenue), "inline": true }));
    }
    if let Some(store) = text(event, "store") {
        fields.push(json!({
            "name": "Store",
            "value": cut(&discord_escape(&store), 1024),
            "inline": true,
        }));
    }
    if let Some(country) = text(event, "country_code") {
        fields.push(json!({
            "name": "Country",
            "value": cut(&discord_escape(&country), 1024),
            "inline": true,
        }));
    }
    if is_sandbox(event) {
        fields.push(json!({ "name": "Environment", "value": "Sandbox", "inline": true }));
    }
    let body = json!({
        "username": "FullRevenue",
        "allowed_mentions": { "parse": [] },
        "embeds": [{
            "description": cut(&format!("Customer {customer} {verb}."), 4096),
            "color": if line.good && !refund { DISCORD_GOOD } else { DISCORD_BAD },
            "fields": fields,
            "timestamp": iso_millis(millis(event.get("event_timestamp_ms"))
                .unwrap_or_else(|| input.now.timestamp_millis())),
        }],
    });
    let mut redact = vec![url.to_owned()];
    if let Some(token) = discord_token(url) {
        redact.push(token);
    }
    Plan::Send {
        name: if refund {
            "refund".to_owned()
        } else {
            concept.as_str().to_owned()
        },
        requests: vec![super::json_request("POST", url, &body, Vec::new())],
        redact,
    }
}

// ---- Intercom -------------------------------------------------------------------------------

/// `INTERCOM_HOSTS`.
const INTERCOM_HOSTS: [(&str, &str); 3] = [
    ("us", "https://api.intercom.io"),
    ("eu", "https://api.eu.intercom.io"),
    ("au", "https://api.au.intercom.io"),
];

/// `INTERCOM_VERSION`.
pub const INTERCOM_VERSION: &str = "2.11";

/// `buildIntercom`.
pub fn build_intercom(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(token) = input.secret("access_token") else {
        return skip("No Intercom access token is saved.");
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Intercom.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Intercom.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    let email = attr(event, "$email")
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty());
    let who = if !app_user_id.is_empty() && !is_anonymous(&app_user_id) {
        json!({ "user_id": app_user_id })
    } else if let Some(email) = email {
        json!({ "email": email })
    } else {
        return skip(
            "Anonymous customers need the $email attribute: Intercom finds contacts by your user id or their email.",
        );
    };
    let revenue = revenue_usd(event, reporting(input.settings));
    // Ten keys at most: Intercom ignores the rest.
    let mut metadata = Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if metadata.len() < 10
            && let Some(value) = value.filter(|value| !value.is_null())
            && value.as_str() != Some("")
        {
            metadata.insert(key.to_owned(), value);
        }
    };
    put("product_identifier", event.get("product_id").cloned());
    put(
        "entitlement",
        match event.get("entitlement_ids") {
            Some(Value::Array(ids)) if !ids.is_empty() => Some(json!(
                ids.iter()
                    .filter_map(|id| match id {
                        Value::String(text) => Some(text.clone()),
                        Value::Null => None,
                        other => Some(other.to_string()),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            )),
            _ => event.get("entitlement_id").cloned(),
        },
    );
    put("store", event.get("store").cloned());
    put("environment", event.get("environment").cloned());
    put(
        "subscription_status",
        subscription_status_of(event).map(Value::from),
    );
    put(
        "expires_at",
        millis(event.get("expiration_at_ms")).map(|ms| json!(ms.div_euclid(1000))),
    );
    if MONEY.contains(&concept.as_str()) && revenue > 0.0 {
        put(
            "price",
            Some(json!({ "amount": (revenue * 100.0).round() as i64, "currency": "usd" })),
        );
    }
    put("period_type", event.get("period_type").cloned());
    put("cancellation_reason", event.get("cancel_reason").cloned());
    put("expiration_reason", event.get("expiration_reason").cloned());
    put(
        "new_product_identifier",
        event.get("new_product_id").cloned(),
    );
    put("country_code", event.get("country_code").cloned());
    let mut body = Map::new();
    body.insert("event_name".to_owned(), json!(name));
    body.insert(
        "created_at".to_owned(),
        json!(
            millis(event.get("event_timestamp_ms"))
                .unwrap_or_else(|| input.now.timestamp_millis())
                .div_euclid(1000)
        ),
    );
    if let Some(who) = who.as_object() {
        for (key, value) in who {
            body.insert(key.clone(), value.clone());
        }
    }
    body.insert("metadata".to_owned(), Value::Object(metadata));
    let host = input
        .setting("region")
        .and_then(|region| {
            INTERCOM_HOSTS
                .iter()
                .find(|(key, _)| *key == region)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://api.intercom.io");
    Plan::Send {
        name,
        requests: vec![super::json_request(
            "POST",
            &format!("{host}/events"),
            &Value::Object(body),
            vec![
                ("accept".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Bearer {token}")),
                ("intercom-version".to_owned(), INTERCOM_VERSION.to_owned()),
            ],
        )],
        redact: vec![token.to_owned()],
    }
}

// ---- Iterable -------------------------------------------------------------------------------

/// `ITERABLE_HOSTS`.
const ITERABLE_HOSTS: [(&str, &str); 2] = [
    ("us", "https://api.iterable.com"),
    ("eu", "https://api.eu.iterable.com"),
];

/// `intAttr`: an integer attribute Iterable accepts as a number.
fn int_attr(value: Option<String>) -> Option<i64> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()))
        .and_then(|value| value.parse().ok())
}

/// `buildIterable`.
pub fn build_iterable(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_api_key")
    } else {
        input.secret("api_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox API key (a separate Iterable project)."
        } else {
            "No Iterable API key is saved."
        });
    };
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Iterable.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Iterable.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let host = input
        .setting("region")
        .and_then(|region| {
            ITERABLE_HOSTS
                .iter()
                .find(|(key, _)| *key == region)
                .map(|(_, host)| *host)
        })
        .unwrap_or("https://api.iterable.com");
    let email = attr(event, "$email")
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty());
    let user_id = attr(event, "$iterableUserId")
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| {
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        });
    let who = match email.as_deref() {
        Some(email) => json!({ "email": email }),
        None => json!({ "userId": user_id }),
    };
    let mut attribution = Map::new();
    if let Some(campaign_id) = int_attr(attr(event, "$iterableCampaignId")) {
        attribution.insert("campaignId".to_owned(), json!(campaign_id));
    }
    if let Some(template_id) = int_attr(attr(event, "$iterableTemplateId")) {
        attribution.insert("templateId".to_owned(), json!(template_id));
    }
    let created_at = millis(event.get("event_timestamp_ms"))
        .unwrap_or_else(|| input.now.timestamp_millis())
        .div_euclid(1000);
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut data_fields = Map::new();
    data_fields.insert("rc_event_name".to_owned(), json!(name));
    for key in [
        "product_id",
        "store",
        "environment",
        "period_type",
        "entitlement_ids",
        "presented_offering_id",
        "transaction_id",
        "original_transaction_id",
        "app_user_id",
        "original_app_user_id",
        "country_code",
    ] {
        if let Some(value) = event.get(key) {
            data_fields.insert(key.to_owned(), value.clone());
        }
    }
    data_fields.insert("revenue".to_owned(), number_value(revenue));
    data_fields.insert("currency".to_owned(), json!("USD"));
    for (key, value) in [
        (
            "price_in_purchased_currency",
            event.get("price_in_purchased_currency"),
        ),
        ("purchased_currency", event.get("currency")),
        ("cancel_reason", event.get("cancel_reason")),
        ("expiration_reason", event.get("expiration_reason")),
        ("new_product_id", event.get("new_product_id")),
        ("is_trial_conversion", event.get("is_trial_conversion")),
        ("offer_code", event.get("offer_code")),
    ] {
        if let Some(value) = value {
            data_fields.insert(key.to_owned(), value.clone());
        }
    }
    for (key, value) in [
        ("purchased_at", millis(event.get("purchased_at_ms"))),
        ("expiration_at", millis(event.get("expiration_at_ms"))),
    ] {
        data_fields.insert(
            key.to_owned(),
            value.map_or(Value::Null, |ms| json!(ms.div_euclid(1000))),
        );
    }
    let headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        ("api-key".to_owned(), key.to_owned()),
    ];
    let id = text(event, "id").unwrap_or_default();
    let mut requests = Vec::new();
    if input.setting_bool("track_purchases") && MONEY.contains(&concept.as_str()) && revenue > 0.0 {
        let product = text(event, "product_id").unwrap_or_else(|| "unknown".to_owned());
        let mut user = who.clone();
        if email.is_none()
            && let Some(user) = user.as_object_mut()
        {
            user.insert("preferUserId".to_owned(), json!(true));
        }
        let mut body = Map::new();
        body.insert("id".to_owned(), json!(id));
        body.insert("user".to_owned(), user);
        body.insert(
            "items".to_owned(),
            json!([{
                "id": product,
                "sku": product,
                "name": product,
                "price": number_value(revenue),
                "quantity": 1,
            }]),
        );
        body.insert("total".to_owned(), number_value(revenue));
        body.insert("createdAt".to_owned(), json!(created_at));
        body.insert("dataFields".to_owned(), compact(data_fields));
        for (key, value) in attribution {
            body.insert(key, value);
        }
        requests.push(super::request(
            "POST",
            &format!("{host}/api/commerce/trackPurchase"),
            headers.clone(),
            &json_body(&Value::Object(body)),
        ));
    } else {
        let mut body = Map::new();
        if let Some(who) = who.as_object() {
            for (key, value) in who {
                body.insert(key.clone(), value.clone());
            }
        }
        body.insert("eventName".to_owned(), json!(name));
        body.insert("id".to_owned(), json!(id));
        body.insert("createdAt".to_owned(), json!(created_at));
        body.insert("dataFields".to_owned(), compact(data_fields));
        for (key, value) in attribution {
            body.insert(key, value);
        }
        requests.push(super::request(
            "POST",
            &format!("{host}/api/events/track"),
            headers.clone(),
            &json_body(&Value::Object(body)),
        ));
    }
    if let Some(status) = subscription_status_of(event) {
        let mut body = who;
        if let Some(body) = body.as_object_mut() {
            body.insert(
                "dataFields".to_owned(),
                json!({ "rc_subscription_status": status }),
            );
            if email.is_none() {
                body.insert("preferUserId".to_owned(), json!(true));
            }
        }
        requests.push(super::request(
            "POST",
            &format!("{host}/api/users/update"),
            headers,
            &json_body(&body),
        ));
    }
    Plan::Send {
        name,
        requests,
        redact: vec![key.to_owned()],
    }
}

// ---- OneSignal ------------------------------------------------------------------------------

/// `oneSignalAppIdOk`: the App ID is a UUID.
pub fn onesignal_app_id_ok(value: &str) -> bool {
    let bytes = value.trim().as_bytes();
    bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|&index| bytes[index] == b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit())
}

/// `buildOneSignal`.
pub fn build_onesignal(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let key = input.secret("api_key");
    let app_id = input.setting_text("app_id");
    let Some(key) = key else {
        return skip("No OneSignal app ID and API key are saved.");
    };
    if app_id.is_empty() {
        return skip("No OneSignal app ID and API key are saved.");
    }
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to OneSignal.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to OneSignal.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let os_id = attr(event, "$onesignalUserId")
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    if os_id.is_none() && (app_user_id.is_empty() || is_anonymous(&app_user_id)) {
        return skip(
            "Anonymous customers need the $onesignalUserId attribute: OneSignal knows them only by OneSignal ID, or by the external id you log in with.",
        );
    }
    let (label, id) = match os_id.as_deref() {
        Some(os_id) => ("onesignal_id", os_id.to_owned()),
        None => ("external_id", app_user_id.clone()),
    };
    let last_event = concept.as_str().to_uppercase();
    let mut tags = Map::new();
    if concept == Concept::Test {
        tags.insert("app_user_id".to_owned(), json!(app_user_id));
        tags.insert(
            "environment".to_owned(),
            json!(text(event, "environment").unwrap_or_else(|| "PRODUCTION".to_owned())),
        );
        tags.insert("last_event_type".to_owned(), json!(last_event));
    } else {
        let status = subscription_status_of(event);
        let secs = |ms: Option<i64>| ms.map(|ms| (ms.div_euclid(1000)).to_string());
        let mut raw: Vec<(&str, Option<String>)> = vec![
            ("app_user_id", Some(app_user_id)),
            ("period_type", text(event, "period_type")),
            ("purchased_at", secs(millis(event.get("purchased_at_ms")))),
            ("expiration_at", secs(millis(event.get("expiration_at_ms")))),
            ("store", text(event, "store")),
            ("environment", text(event, "environment")),
            ("last_event_type", Some(last_event)),
            ("product_id", text(event, "product_id")),
            (
                "entitlement_ids",
                event
                    .get("entitlement_ids")
                    .and_then(Value::as_array)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|id| match id {
                                Value::String(text) => Some(text.clone()),
                                Value::Null => None,
                                other => Some(other.to_string()),
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    }),
            ),
            (
                "active_subscription",
                status.map(|status| {
                    (!["expired", "expired_promotional", "paused"].contains(&status)).to_string()
                }),
            ),
            ("subscription_status", status.map(str::to_owned)),
            (
                "grace_period_expiration_at",
                secs(millis(event.get("grace_period_expiration_at_ms"))),
            ),
        ];
        for (key, value) in raw.drain(..) {
            if let Some(value) = value {
                tags.insert(key.to_owned(), json!(value));
            }
        }
    }
    Plan::Send {
        name: concept.as_str().to_owned(),
        requests: vec![super::request(
            "PATCH",
            &format!(
                "https://api.onesignal.com/apps/{}/users/by/{label}/{}",
                encode_uri_component(&app_id),
                encode_uri_component(&id)
            ),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("accept".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), format!("Key {key}")),
            ],
            &json_body(&json!({ "properties": { "tags": Value::Object(tags) } })),
        )],
        redact: vec![key.to_owned()],
    }
}
