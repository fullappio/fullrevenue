//! The Batch D attribution partners: Asapty, Branch, Google Tag Manager, Kochava, Airbridge,
//! Singular and Tenjin.
//!
//! Sources, ported literally: `packages/core/src/integrations/{asapty,branch,google-tag-manager,
//! kochava,airbridge,singular,tenjin}.ts`.

use serde_json::{Map, Value, json};

use super::common::{
    Concept, Platform, attr, basic_auth_user, concept_of, default_analytics_name,
    encode_uri_component, form_body, funnel_ad_context, is_sandbox, json_body, millis, name_for,
    number_value, platform_of, reporting, revenue_usd, secret_forms, text, truthy,
};
use super::{BuildInput, Plan, json_request, request, skip};

// ---- Asapty ---------------------------------------------------------------------------------

/// `ASAPTY_URL`.
pub const ASAPTY_URL: &str = "https://asapty.com/_api/mmpEvents/";

/// `asaptyName`: `<step>_event`, `non_renewing_purchase_event`.
pub fn asapty_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("asapty", concept) {
        return None;
    }
    Some(if concept == Concept::NonSubscriptionPurchase {
        "non_renewing_purchase_event".to_owned()
    } else {
        format!("{}_event", concept.as_str())
    })
}

/// `id(v)`: Apple's `-1` placeholder ids are left out.
fn apple_id(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty() && value != "-1")
}

/// `buildAsapty`: a GET with the event as query parameters and a URL-encoded `json` parameter.
pub fn build_asapty(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Asapty.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Asapty.",
            text(event, "type").unwrap_or_default()
        ));
    }
    if is_sandbox(event) {
        return skip("Asapty takes production events only, so sandbox events are not sent.");
    }
    let asapty_id = input.setting_text("asapty_id");
    if asapty_id.is_empty() {
        return skip("No Asapty ID is saved.");
    }
    let Some(campaign) = apple_id(attr(event, "$appleAdsCampaignId")) else {
        return skip(
            "The customer has no Apple Search Ads attribution ($appleAdsCampaignId), so Asapty cannot attribute the event.",
        );
    };
    let name = name_for(concept, asapty_name, input.event_names);
    let mut pairs: Vec<(String, String)> = vec![
        ("source".to_owned(), "fullrevenue".to_owned()),
        ("asaptyid".to_owned(), asapty_id),
        ("event_name".to_owned(), name.clone()),
        (
            "conversiondate".to_owned(),
            millis(event.get("event_timestamp_ms"))
                .unwrap_or_else(|| input.now.timestamp_millis())
                .to_string(),
        ),
        ("campaignid".to_owned(), campaign),
    ];
    for (attribute, key) in [
        ("$appleAdsAdGroupId", "adgroupid"),
        ("$appleAdsKeywordId", "keywordid"),
        ("$appleAdsAdId", "ad_id"),
    ] {
        if let Some(value) = apple_id(attr(event, attribute)) {
            pairs.push((key.to_owned(), value));
        }
    }
    if let Some(claim) = attr(event, "$claimType") {
        pairs.push(("claim_type".to_owned(), claim));
    }
    let revenue = revenue_usd(event, reporting(input.settings)).max(0.0);
    let mut payload = Map::new();
    payload.insert("revenue".to_owned(), json!(format!("{revenue:.2}")));
    payload.insert("af_currency".to_owned(), json!("USD"));
    payload.insert(
        "transaction_id".to_owned(),
        event.get("transaction_id").cloned().unwrap_or(Value::Null),
    );
    payload.insert(
        "original_transaction_id".to_owned(),
        event
            .get("original_transaction_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    payload.insert(
        "purchase_date".to_owned(),
        event.get("purchased_at_ms").cloned().unwrap_or(Value::Null),
    );
    payload.insert("environment".to_owned(), json!("PRODUCTION"));
    payload.insert(
        "vendor_product_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    payload.insert(
        "store_country".to_owned(),
        event.get("country_code").cloned().unwrap_or(Value::Null),
    );
    if let Some(country) = attr(event, "$appleAdsCountryOrRegion") {
        payload.insert("profile_country".to_owned(), json!(country));
    }
    pairs.push(("json".to_owned(), json_body(&Value::Object(payload))));
    Plan::Send {
        name,
        requests: vec![request(
            "GET",
            &format!("{ASAPTY_URL}?{}", form_body(&pairs)),
            Vec::new(),
            "",
        )],
        redact: Vec::new(),
    }
}

// ---- Branch ---------------------------------------------------------------------------------

/// `BRANCH_API`.
pub const BRANCH_API: &str = "https://api2.branch.io/v2/event";

/// Branch's standard event names: these go to `/standard`, anything else to `/custom`.
pub const BRANCH_STANDARD: [&str; 25] = [
    "ADD_TO_CART",
    "ADD_TO_WISHLIST",
    "VIEW_CART",
    "INITIATE_PURCHASE",
    "ADD_PAYMENT_INFO",
    "CLICK_AD",
    "PURCHASE",
    "SPEND_CREDITS",
    "RESERVE",
    "VIEW_AD",
    "SEARCH",
    "VIEW_ITEM",
    "VIEW_ITEMS",
    "RATE",
    "SHARE",
    "INITIATE_STREAM",
    "COMPLETE_STREAM",
    "COMPLETE_REGISTRATION",
    "COMPLETE_TUTORIAL",
    "ACHIEVE_LEVEL",
    "UNLOCK_ACHIEVEMENT",
    "INVITE",
    "LOGIN",
    "START_TRIAL",
    "SUBSCRIBE",
];

/// `branchName`.
pub fn branch_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("branch", concept) {
        return None;
    }
    Some(match concept {
        Concept::TrialStarted => "START_TRIAL".to_owned(),
        Concept::InitialPurchase | Concept::TrialConverted | Concept::Renewal => {
            "SUBSCRIBE".to_owned()
        }
        Concept::NonSubscriptionPurchase | Concept::FunnelPurchase => "PURCHASE".to_owned(),
        Concept::FunnelViewed => "VIEW_ITEM".to_owned(),
        other => default_analytics_name(other),
    })
}

/// `buildBranch`.
pub fn build_branch(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Branch.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Branch.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_branch_key")
    } else {
        input.secret("branch_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox Branch key (key_test_…)."
        } else {
            "No Branch key is saved."
        });
    };
    if concept.is_funnel() {
        return build_branch_web(input, concept, key);
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    if platform != Platform::Ios && platform != Platform::Android {
        return skip(&format!(
            "{} purchases are not sent to Branch's app events.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let mut user = Map::new();
    user.insert(
        "os".to_owned(),
        json!(if platform == Platform::Ios {
            "iOS"
        } else {
            "Android"
        }),
    );
    if platform == Platform::Ios {
        let idfa = attr(event, "$idfa");
        let idfv = attr(event, "$idfv");
        if idfa.is_none() && idfv.is_none() {
            return skip(
                "The customer has no $idfa or $idfv attribute, so Branch cannot match the event.",
            );
        }
        if let Some(idfa) = idfa {
            user.insert("idfa".to_owned(), json!(idfa));
        }
        if let Some(idfv) = idfv {
            user.insert("idfv".to_owned(), json!(idfv));
        }
        if let Some(att) = attr(event, "$attConsentStatus") {
            user.insert("limit_ad_tracking".to_owned(), json!(att != "authorized"));
        }
    } else {
        let aaid = attr(event, "$gpsAdId");
        let android_id = attr(event, "$androidId");
        if aaid.is_none() && android_id.is_none() {
            return skip(
                "The customer has no $gpsAdId or $androidId attribute, so Branch cannot match the event.",
            );
        }
        if let Some(aaid) = aaid {
            user.insert("aaid".to_owned(), json!(aaid));
        }
        if let Some(android_id) = android_id {
            user.insert("android_id".to_owned(), json!(android_id));
        }
    }
    user.insert(
        "developer_identity".to_owned(),
        json!(attr(event, "$branchId").unwrap_or_else(|| {
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        })),
    );
    user.insert("environment".to_owned(), json!("FULL_APP"));
    if let Some(ip) = attr(event, "$ip") {
        user.insert("ip".to_owned(), json!(ip));
    }
    if let Some(os_version) = input.context.platform_version.as_deref() {
        user.insert("os_version".to_owned(), json!(os_version));
    }
    if let Some(app_version) = input.context.app_version.as_deref() {
        user.insert("app_version".to_owned(), json!(app_version));
    }
    if let Some(country) = text(event, "country_code") {
        user.insert("country".to_owned(), json!(country));
    }
    let name = name_for(concept, branch_name, input.event_names);
    let standard = BRANCH_STANDARD.contains(&name.as_str());
    let mut custom = Map::new();
    let mut put = |key: &str, value: Option<&Value>| {
        if let Some(value) = value.filter(|value| !value.is_null())
            && value.as_str() != Some("")
        {
            let value = match value {
                Value::Array(values) => json!(
                    values
                        .iter()
                        .map(|value| match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                other => other.clone(),
            };
            custom.insert(key.to_owned(), value);
        }
    };
    put("event_id", event.get("id"));
    put("event_type", event.get("type"));
    put("app_user_id", event.get("app_user_id"));
    put("product_id", event.get("product_id"));
    put("store", event.get("store"));
    put("environment", event.get("environment"));
    put("period_type", event.get("period_type"));
    put("transaction_id", event.get("transaction_id"));
    put(
        "original_transaction_id",
        event.get("original_transaction_id"),
    );
    put("cancel_reason", event.get("cancel_reason"));
    put("expiration_reason", event.get("expiration_reason"));
    put("new_product_id", event.get("new_product_id"));
    let mut body = Map::new();
    body.insert("name".to_owned(), json!(name));
    body.insert("branch_key".to_owned(), json!(key));
    body.insert("user_data".to_owned(), Value::Object(user));
    body.insert("custom_data".to_owned(), Value::Object(custom));
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue > 0.0 {
        body.insert(
            "event_data".to_owned(),
            json!({
                "transaction_id": text(event, "transaction_id")
                    .or_else(|| text(event, "id"))
                    .unwrap_or_default(),
                "currency": "USD",
                "revenue": number_value(revenue),
                "description": event.get("product_id").cloned().unwrap_or(Value::Null),
            }),
        );
        if standard {
            body.insert(
                "content_items".to_owned(),
                json!([{
                    "$content_schema": "COMMERCE_PRODUCT",
                    "$canonical_identifier": event.get("product_id").cloned().unwrap_or(Value::Null),
                    "$sku": event.get("product_id").cloned().unwrap_or(Value::Null),
                    "$product_name": event.get("product_id").cloned().unwrap_or(Value::Null),
                    "$price": number_value(revenue),
                    "$quantity": 1,
                    "$currency": "USD",
                }]),
            );
        }
    }
    Plan::Send {
        name,
        requests: vec![json_request(
            "POST",
            &format!(
                "{BRANCH_API}/{}",
                if standard { "standard" } else { "custom" }
            ),
            &Value::Object(body),
            vec![("accept".to_owned(), "application/json".to_owned())],
        )],
        redact: vec![key.to_owned()],
    }
}

/// Web funnel events as Branch web events.
fn build_branch_web(input: &BuildInput<'_>, concept: Concept, key: &str) -> Plan {
    let event = input.event;
    let context = funnel_ad_context(event);
    let overridden = input
        .event_names
        .get(concept.as_str())
        .and_then(Value::as_str)
        .is_some_and(|name| !name.trim().is_empty());
    let name = if concept == Concept::FunnelStepCompleted && context.email_step && !overridden {
        "COMPLETE_REGISTRATION".to_owned()
    } else {
        name_for(concept, branch_name, input.event_names)
    };
    let mut user = Map::new();
    user.insert(
        "developer_identity".to_owned(),
        json!(text(event, "app_user_id").unwrap_or_default()),
    );
    if let Some(user_agent) = context.user_agent.as_deref() {
        user.insert("user_agent".to_owned(), json!(user_agent));
    }
    if let Some(ip) = context.ip.as_deref() {
        user.insert("ip".to_owned(), json!(ip));
    }
    if let Some(page_url) = context.page_url.as_deref() {
        user.insert("http_origin".to_owned(), json!(page_url));
    }
    let mut custom = Map::new();
    let mut put = |key: &str, value: Option<&Value>| {
        if let Some(value) = value.filter(|value| !value.is_null())
            && value.as_str() != Some("")
        {
            custom.insert(
                key.to_owned(),
                json!(match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                }),
            );
        }
    };
    for key in [
        "id",
        "type",
        "funnel_id",
        "funnel_name",
        "step_id",
        "step_type",
        "product_id",
    ] {
        put(key, event.get(key));
    }
    for (key, value) in &context.utm {
        custom.insert(key.clone(), json!(value));
    }
    for (key, value) in &context.click_ids {
        custom.insert(key.clone(), json!(value));
    }
    let mut body = Map::new();
    body.insert("name".to_owned(), json!(name));
    body.insert("branch_key".to_owned(), json!(key));
    body.insert("user_data".to_owned(), Value::Object(user));
    body.insert("custom_data".to_owned(), Value::Object(custom));
    if concept == Concept::FunnelPurchase && context.revenue > 0.0 {
        body.insert(
            "event_data".to_owned(),
            json!({
                "transaction_id": text(event, "id").unwrap_or_default(),
                "currency": "USD",
                "revenue": number_value(context.revenue),
                "description": event.get("product_id").cloned().unwrap_or(Value::Null),
            }),
        );
    }
    let standard = BRANCH_STANDARD.contains(&name.as_str());
    Plan::Send {
        name,
        requests: vec![json_request(
            "POST",
            &format!(
                "{BRANCH_API}/{}",
                if standard { "standard" } else { "custom" }
            ),
            &Value::Object(body),
            vec![("accept".to_owned(), "application/json".to_owned())],
        )],
        redact: vec![key.to_owned()],
    }
}

// ---- Google Tag Manager ---------------------------------------------------------------------

/// `MONEY`: the steps GA4 sends as `purchase`.
const GTM_MONEY: [&str; 4] = [
    "initial_purchase",
    "trial_converted",
    "renewal",
    "non_subscription_purchase",
];

/// `gtmName`: funnel steps use GA4's web events.
pub fn gtm_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("google_tag_manager", concept) {
        return None;
    }
    Some(match concept {
        Concept::InitialPurchase
        | Concept::TrialConverted
        | Concept::Renewal
        | Concept::NonSubscriptionPurchase
        | Concept::FunnelPurchase => "purchase".to_owned(),
        Concept::FunnelViewed => "page_view".to_owned(),
        other => default_analytics_name(other),
    })
}

/// `buildGoogleTagManager`.
pub fn build_google_tag_manager(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Google Tag Manager.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Google Tag Manager.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let base = input
        .setting("server_container_url")
        .map(str::trim)
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned();
    if base.is_empty() {
        return skip("No server container URL is saved.");
    }
    let sandbox = is_sandbox(event);
    let measurement_id = if sandbox {
        input.setting("sandbox_measurement_id")
    } else {
        input.setting("measurement_id")
    };
    let Some(measurement_id) = measurement_id else {
        return skip(if sandbox {
            "Sandbox events need a sandbox measurement ID."
        } else {
            "No measurement ID is saved."
        });
    };
    let secret = if sandbox {
        input.secret("sandbox_api_secret")
    } else {
        input.secret("api_secret")
    };
    let name = name_for(concept, gtm_name, input.event_names);
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    let mut params = Map::new();
    params.insert(
        "event_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    for (key, value) in [
        ("event_type", event.get("type")),
        ("product_id", event.get("product_id")),
        ("period_type", event.get("period_type")),
        ("environment", event.get("environment")),
        ("store", event.get("store")),
        ("transaction_id", event.get("transaction_id")),
        (
            "original_transaction_id",
            event.get("original_transaction_id"),
        ),
        ("original_app_user_id", event.get("original_app_user_id")),
        ("app_id", event.get("app_id")),
    ] {
        if let Some(value) = value.filter(|value| !value.is_null()) {
            params.insert(key.to_owned(), value.clone());
        }
    }
    let revenue = revenue_usd(event, reporting(input.settings));
    if GTM_MONEY.contains(&concept.as_str()) && revenue > 0.0 {
        params.insert("currency".to_owned(), json!("USD"));
        params.insert("value".to_owned(), number_value(revenue));
        params.insert(
            "transaction_id".to_owned(),
            json!(
                text(event, "transaction_id")
                    .or_else(|| text(event, "id"))
                    .unwrap_or_default()
            ),
        );
        if let Some(offer) = event.get("offer_code").filter(|value| !value.is_null()) {
            params.insert("coupon".to_owned(), offer.clone());
        }
        params.insert("is_renewal".to_owned(), json!(concept == Concept::Renewal));
        params.insert(
            "is_trial_conversion".to_owned(),
            json!(concept == Concept::TrialConverted),
        );
        params.insert(
            "items".to_owned(),
            json!([{
                "item_id": event.get("product_id").cloned().unwrap_or(Value::Null),
                "item_name": event.get("product_id").cloned().unwrap_or(Value::Null),
                "affiliation": event.get("store").cloned().unwrap_or(Value::Null),
                "price": number_value(revenue),
                "quantity": 1,
            }]),
        );
    }
    let mut event_name = name;
    if concept.is_funnel() {
        let context = funnel_ad_context(event);
        let mut query: Vec<(String, String)> = context
            .utm
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for key in ["gclid", "gbraid", "wbraid"] {
            if let Some(value) = context.click_ids.get(key) {
                query.push((key.to_owned(), value.clone()));
            }
        }
        if let Some(page_url) = context.page_url.as_deref() {
            let query = form_body(&query);
            params.insert(
                "page_location".to_owned(),
                json!(if query.is_empty() {
                    page_url.to_owned()
                } else {
                    format!("{page_url}?{query}")
                }),
            );
        }
        for key in ["funnel_id", "funnel_name", "step_id", "step_type"] {
            if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
                params.insert(key.to_owned(), value.clone());
            }
        }
        let overridden = input
            .event_names
            .get(concept.as_str())
            .and_then(Value::as_str)
            .is_some_and(|name| !name.trim().is_empty());
        if concept == Concept::FunnelStepCompleted && context.email_step && !overridden {
            event_name = "generate_lead".to_owned();
        }
        if concept == Concept::FunnelPurchase && context.revenue > 0.0 {
            params.insert("currency".to_owned(), json!("USD"));
            params.insert("value".to_owned(), number_value(context.revenue));
            params.insert(
                "transaction_id".to_owned(),
                json!(text(event, "id").unwrap_or_default()),
            );
            params.insert(
                "items".to_owned(),
                json!([{
                    "item_id": text(event, "product_id").unwrap_or_else(|| "web".to_owned()),
                    "item_name": text(event, "product_id").unwrap_or_else(|| "web".to_owned()),
                    "affiliation": "STRIPE",
                    "price": number_value(context.revenue),
                    "quantity": 1,
                }]),
            );
        }
    }
    for key in ["cancel_reason", "expiration_reason", "new_product_id"] {
        if let Some(value) = event.get(key).filter(|value| truthy(Some(value))) {
            params.insert(key.to_owned(), value.clone());
        }
    }
    let body = json!({
        "client_id": app_user_id,
        "user_id": app_user_id,
        "timestamp_micros": millis(event.get("event_timestamp_ms"))
            .unwrap_or_else(|| input.now.timestamp_millis())
            .saturating_mul(1000),
        "events": [{ "name": event_name, "params": Value::Object(params) }],
    });
    let mut query: Vec<(String, String)> =
        vec![("measurement_id".to_owned(), measurement_id.to_owned())];
    if let Some(secret) = secret {
        query.push(("api_secret".to_owned(), secret.to_owned()));
    }
    Plan::Send {
        name: event_name,
        requests: vec![json_request(
            "POST",
            &format!("{base}/mp/collect?{}", form_body(&query)),
            &body,
            Vec::new(),
        )],
        redact: secret.map(secret_forms).unwrap_or_default(),
    }
}

// ---- Kochava --------------------------------------------------------------------------------

/// `KOCHAVA_URL`.
pub const KOCHAVA_URL: &str = "https://control.kochava.com/track/json";

/// `kochavaName`.
pub fn kochava_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("kochava", concept) {
        return None;
    }
    Some(match concept {
        Concept::TrialStarted => "Start Trial".to_owned(),
        Concept::InitialPurchase | Concept::TrialConverted | Concept::Renewal => {
            "Subscribe".to_owned()
        }
        Concept::NonSubscriptionPurchase => "Purchase".to_owned(),
        other => default_analytics_name(other),
    })
}

/// `buildKochava`.
pub fn build_kochava(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Kochava.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Kochava.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    if platform != Platform::Ios && platform != Platform::Android {
        return skip(&format!(
            "{} purchases are not sent to Kochava.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let label = if platform == Platform::Ios {
        "iOS"
    } else {
        "Android"
    };
    let sandbox = is_sandbox(event);
    let guid = input.setting(&format!(
        "{}{}_app_guid",
        if sandbox { "sandbox_" } else { "" },
        platform.as_str()
    ));
    let Some(guid) = guid else {
        return skip(&if sandbox {
            format!("Sandbox events need a Kochava test app GUID for {label}.")
        } else {
            format!("No Kochava app GUID is saved for {label}.")
        });
    };
    let Some(device_id) = attr(event, "$kochavaDeviceId") else {
        return skip(
            "The customer has no $kochavaDeviceId attribute, so Kochava cannot match the event.",
        );
    };
    let mut ids = Map::new();
    let pairs: [(&str, &str); 2] = if platform == Platform::Ios {
        [("$idfa", "idfa"), ("$idfv", "idfv")]
    } else {
        [("$gpsAdId", "adid"), ("$androidId", "android_id")]
    };
    for (attribute, key) in pairs {
        if let Some(value) = attr(event, attribute) {
            ids.insert(key.to_owned(), json!(value));
        }
    }
    if ids.is_empty() {
        return skip(if platform == Platform::Ios {
            "The customer has no $idfa or $idfv attribute, which Kochava needs with the device id."
        } else {
            "The customer has no $gpsAdId or $androidId attribute, which Kochava needs with the device id."
        });
    }
    let name = name_for(concept, kochava_name, input.event_names);
    let mut event_data = Map::new();
    event_data.insert(
        "name".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    event_data.insert(
        "product_id".to_owned(),
        event.get("product_id").cloned().unwrap_or(Value::Null),
    );
    event_data.insert(
        "event_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    for key in [
        "event_type",
        "app_user_id",
        "original_app_user_id",
        "store",
        "environment",
        "period_type",
        "transaction_id",
        "original_transaction_id",
    ] {
        event_data.insert(
            key.to_owned(),
            event.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue != 0.0 {
        event_data.insert("sum".to_owned(), number_value(revenue));
    }
    for key in ["cancel_reason", "expiration_reason", "new_product_id"] {
        if let Some(value) = event.get(key).filter(|value| truthy(Some(value))) {
            event_data.insert(key.to_owned(), value.clone());
        }
    }
    let body = json!({
        "action": "event",
        "kochava_app_id": guid,
        "kochava_device_id": device_id,
        "data": {
            "event_name": name,
            "device_ids": Value::Object(ids),
            "origination_ip": attr(event, "$ip").unwrap_or_default(),
            "device_ua": "",
            "device_ver": attr(event, "$deviceVersion").unwrap_or_default(),
            "app_version": input.context.app_version.clone().unwrap_or_default(),
            "usertime": millis(event.get("event_timestamp_ms"))
                .unwrap_or_else(|| input.now.timestamp_millis())
                .div_euclid(1000),
            "currency": "USD",
            "event_data": Value::Object(event_data),
        },
    });
    Plan::Send {
        name,
        requests: vec![json_request("POST", KOCHAVA_URL, &body, Vec::new())],
        redact: Vec::new(),
    }
}

// ---- Airbridge ------------------------------------------------------------------------------

/// `AIRBRIDGE_API`.
pub const AIRBRIDGE_API: &str = "https://api.airbridge.io/events/v2/apps";

/// `airbridgeName`.
pub fn airbridge_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("airbridge", concept) {
        return None;
    }
    Some(match concept {
        Concept::TrialStarted => "airbridge.startTrial".to_owned(),
        Concept::InitialPurchase | Concept::TrialConverted | Concept::Renewal => {
            "airbridge.subscribe".to_owned()
        }
        Concept::NonSubscriptionPurchase => "airbridge.ecommerce.order.completed".to_owned(),
        Concept::Cancellation | Concept::TrialCancelled => "airbridge.unsubscribe".to_owned(),
        other => default_analytics_name(other),
    })
}

/// The ATT status as Airbridge's numeric enum.
fn airbridge_att(value: &str) -> Option<i64> {
    Some(match value {
        "notDetermined" => 0,
        "restricted" => 1,
        "denied" => 2,
        "authorized" => 3,
        _ => return None,
    })
}

const AIRBRIDGE_DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// `buildAirbridge`.
pub fn build_airbridge(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Airbridge.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Airbridge.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let sandbox = is_sandbox(event);
    let app = if sandbox {
        input.setting("sandbox_app_name")
    } else {
        input.setting("app_name")
    };
    let token = if sandbox {
        input
            .secret("sandbox_api_token")
            .or_else(|| input.secret("api_token"))
    } else {
        input.secret("api_token")
    };
    let (Some(app), Some(token)) = (app, token) else {
        return skip(if sandbox {
            "Sandbox events need a sandbox Airbridge app name."
        } else {
            "No Airbridge app name and API token are saved."
        });
    };
    let platform = platform_of(
        text(event, "store").as_deref(),
        input.context.platform.as_deref(),
    );
    if platform != Platform::Ios && platform != Platform::Android {
        return skip(&format!(
            "{} purchases are not sent to Airbridge's app events.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let Some(package_name) = input.context.bundle_id.as_deref() else {
        return skip("The app has no bundle ID or package name saved, which Airbridge needs.");
    };
    let ts =
        millis(event.get("event_timestamp_ms")).unwrap_or_else(|| input.now.timestamp_millis());
    if input.now.timestamp_millis() - ts > AIRBRIDGE_DAY_MS {
        return skip("Airbridge drops events more than 24 hours old, so this event is not sent.");
    }
    let name = name_for(concept, airbridge_name, input.event_names);
    let mut user = Map::new();
    user.insert(
        "externalUserID".to_owned(),
        json!(
            text(event, "app_user_id")
                .or_else(|| text(event, "original_app_user_id"))
                .unwrap_or_default()
        ),
    );
    if let Some(email) = attr(event, "$email") {
        user.insert("externalUserEmail".to_owned(), json!(email.trim()));
    }
    let mut device = Map::new();
    device.insert(
        "osName".to_owned(),
        json!(if platform == Platform::Ios {
            "iOS"
        } else {
            "Android"
        }),
    );
    let os_version = input.context.platform_version.as_deref();
    if let Some(os_version) = os_version {
        device.insert("osVersion".to_owned(), json!(os_version));
    }
    if let Some(device_uuid) = attr(event, "$airbridgeDeviceId")
        && os_version.is_some()
    {
        device.insert("deviceUUID".to_owned(), json!(device_uuid));
    }
    let ids: &[(&str, &str)] = if platform == Platform::Ios {
        &[("$idfa", "ifa"), ("$idfv", "ifv")]
    } else {
        &[("$gpsAdId", "gaid")]
    };
    for (attribute, key) in ids {
        if let Some(value) = attr(event, attribute) {
            device.insert((*key).to_owned(), json!(value));
        }
    }
    if platform == Platform::Ios
        && let Some(att) = attr(event, "$attConsentStatus")
        && let Some(value) = airbridge_att(&att)
    {
        device.insert("appTrackingTransparency".to_owned(), json!(value));
    }
    let revenue = revenue_usd(event, reporting(input.settings));
    let mut semantic = Map::new();
    semantic.insert("currency".to_owned(), json!("USD"));
    semantic.insert(
        "transactionID".to_owned(),
        json!(
            text(event, "transaction_id")
                .or_else(|| text(event, "id"))
                .unwrap_or_default()
        ),
    );
    if matches!(
        concept,
        Concept::Renewal | Concept::TrialConverted | Concept::InitialPurchase
    ) {
        semantic.insert("isRenewal".to_owned(), json!(concept == Concept::Renewal));
    }
    if revenue > 0.0 {
        semantic.insert("totalValue".to_owned(), number_value(revenue));
        semantic.insert(
            "products".to_owned(),
            json!([{
                "productID": event.get("product_id").cloned().unwrap_or(Value::Null),
                "name": event.get("product_id").cloned().unwrap_or(Value::Null),
                "price": number_value(revenue),
                "currency": "USD",
                "quantity": 1,
            }]),
        );
    }
    let mut custom = Map::new();
    custom.insert(
        "event_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    for key in [
        "event_type",
        "product_id",
        "store",
        "environment",
        "period_type",
        "original_transaction_id",
    ] {
        custom.insert(
            key.to_owned(),
            event.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    for key in ["cancel_reason", "expiration_reason"] {
        if let Some(value) = event.get(key).filter(|value| truthy(Some(value))) {
            custom.insert(key.to_owned(), value.clone());
        }
    }
    let mut goal = Map::new();
    goal.insert("category".to_owned(), json!(name));
    goal.insert("semanticAttributes".to_owned(), Value::Object(semantic));
    goal.insert("customAttributes".to_owned(), Value::Object(custom));
    if revenue > 0.0 {
        goal.insert("value".to_owned(), number_value(revenue));
    }
    let mut app_object = Map::new();
    app_object.insert("packageName".to_owned(), json!(package_name));
    if let Some(version) = input.context.app_version.as_deref() {
        app_object.insert("version".to_owned(), json!(version));
    }
    let mut body = Map::new();
    body.insert("eventTimestamp".to_owned(), json!(ts));
    body.insert("user".to_owned(), Value::Object(user));
    body.insert("device".to_owned(), Value::Object(device));
    body.insert("app".to_owned(), Value::Object(app_object));
    body.insert(
        "eventData".to_owned(),
        json!({ "goal": Value::Object(goal) }),
    );
    let id = text(event, "id").unwrap_or_default();
    if is_uuid(&id) {
        body.insert("eventUUID".to_owned(), json!(id.to_lowercase()));
    }
    let mut headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        ("authorization".to_owned(), format!("Bearer {token}")),
    ];
    if let Some(ip) = attr(event, "$ip") {
        headers.push(("x-forwarded-for".to_owned(), ip));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!(
                "{AIRBRIDGE_API}/{}/mobile-app/9360",
                encode_uri_component(app)
            ),
            headers,
            &json_body(&Value::Object(body)),
        )],
        redact: vec![token.to_owned()],
    }
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|&index| bytes[index] == b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit())
}

// ---- Singular -------------------------------------------------------------------------------

/// `SINGULAR_HOST`.
pub const SINGULAR_HOST: &str = "https://s2s.singular.net/api";

/// `ATT`: the ATT status as Singular's numeric string.
fn singular_att(value: &str) -> Option<&'static str> {
    Some(match value {
        "notDetermined" => "0",
        "restricted" => "1",
        "denied" => "2",
        "authorized" => "3",
        _ => return None,
    })
}

/// `buildSingular`.
pub fn build_singular(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Singular.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Singular.",
            text(event, "type").unwrap_or_default()
        ));
    }
    let sandbox = is_sandbox(event);
    let key = if sandbox {
        input.secret("sandbox_sdk_key")
    } else {
        input.secret("sdk_key")
    };
    let Some(key) = key else {
        return skip(if sandbox {
            "Sandbox events need a sandbox Singular SDK key."
        } else {
            "No Singular SDK key is saved."
        });
    };
    let platform = if text(event, "store").as_deref() == Some("AMAZON") {
        Platform::Android
    } else {
        platform_of(
            text(event, "store").as_deref(),
            input.context.platform.as_deref(),
        )
    };
    if platform != Platform::Ios && platform != Platform::Android {
        return skip(&format!(
            "{} purchases are not sent to Singular's app events.",
            text(event, "store").unwrap_or_default()
        ));
    }
    let Some(bundle) = input.context.bundle_id.as_deref() else {
        return skip("The app has no bundle ID or package name saved, which Singular needs.");
    };
    let v1 = input.setting("api_version") == Some("v1");
    let name = name_for(
        concept,
        |concept| Some(default_analytics_name(concept)),
        input.event_names,
    );
    let mut pairs: Vec<(String, String)> = vec![
        ("a".to_owned(), key.to_owned()),
        ("n".to_owned(), name.clone()),
    ];
    if !v1 {
        let Some(sdid) = attr(event, "$singularDeviceId") else {
            return skip(
                "The customer has no $singularDeviceId attribute, so Singular cannot match the event.",
            );
        };
        pairs.push(("sdid".to_owned(), sdid));
    } else if platform == Platform::Ios {
        let (Some(idfa), Some(idfv)) = (attr(event, "$idfa"), attr(event, "$idfv")) else {
            return skip(
                "Singular's V1 endpoint needs both $idfa and $idfv on iOS; the customer is missing one.",
            );
        };
        pairs.push(("idfa".to_owned(), idfa));
        pairs.push(("idfv".to_owned(), idfv));
    } else {
        let aifa = attr(event, "$gpsAdId");
        let andi = attr(event, "$androidId");
        if aifa.is_none() && andi.is_none() {
            return skip(
                "Singular's V1 endpoint needs $gpsAdId or $androidId on Android; the customer has neither.",
            );
        }
        if let Some(aifa) = aifa {
            pairs.push(("aifa".to_owned(), aifa));
        }
        if let Some(andi) = andi {
            pairs.push(("andi".to_owned(), andi));
        }
    }
    pairs.push((
        "p".to_owned(),
        if platform == Platform::Ios {
            "iOS"
        } else {
            "Android"
        }
        .to_owned(),
    ));
    pairs.push(("i".to_owned(), bundle.to_owned()));
    let revenue = revenue_usd(event, reporting(input.settings));
    if revenue != 0.0 {
        pairs.push(("amt".to_owned(), format!("{revenue}")));
        pairs.push(("cur".to_owned(), "USD".to_owned()));
    }
    pairs.push((
        "umilisec".to_owned(),
        millis(event.get("event_timestamp_ms"))
            .unwrap_or_else(|| input.now.timestamp_millis())
            .to_string(),
    ));
    if let Some(product_id) = text(event, "product_id") {
        pairs.push(("purchase_product_id".to_owned(), product_id));
    }
    if let Some(transaction_id) = text(event, "transaction_id") {
        pairs.push(("purchase_transaction_id".to_owned(), transaction_id));
    }
    if let Some(ip) = attr(event, "$ip") {
        pairs.push(("ip".to_owned(), ip));
    } else if let Some(country) = text(event, "country_code") {
        pairs.push(("country".to_owned(), country));
    }
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    if !app_user_id.is_empty() && !super::common::is_anonymous(&app_user_id) {
        pairs.push(("custom_user_id".to_owned(), app_user_id.clone()));
    }
    if platform == Platform::Ios
        && let Some(att) = attr(event, "$attConsentStatus")
        && let Some(value) = singular_att(&att)
    {
        pairs.push(("att_authorization_status".to_owned(), value.to_owned()));
    }
    if let Some(lds) = attr(event, "$limitDataSharing")
        && (lds == "true" || lds == "false")
    {
        pairs.push((
            "data_sharing_options".to_owned(),
            json_body(&json!({ "limit_data_sharing": lds == "true" })),
        ));
    }
    let mut args = Map::new();
    args.insert("rc_app_user_id".to_owned(), json!(app_user_id));
    args.insert(
        "rc_event_id".to_owned(),
        json!(text(event, "id").unwrap_or_default()),
    );
    if revenue != 0.0 {
        args.insert("pn".to_owned(), json!(""));
        args.insert("pq".to_owned(), json!(1));
        args.insert("pp".to_owned(), number_value(revenue));
        args.insert(
            "pk".to_owned(),
            json!(text(event, "product_id").unwrap_or_default()),
        );
    }
    pairs.push(("e".to_owned(), json_body(&Value::Object(args))));
    let body = form_body(&pairs);
    let request = if v1 {
        request(
            "GET",
            &format!("{SINGULAR_HOST}/v1/evt?{body}"),
            Vec::new(),
            "",
        )
    } else {
        request(
            "POST",
            &format!("{SINGULAR_HOST}/v2/evt"),
            vec![(
                "content-type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            )],
            &body,
        )
    };
    Plan::Send {
        name,
        requests: vec![request],
        redact: secret_forms(key),
    }
}

// ---- Tenjin ---------------------------------------------------------------------------------

/// `TENJIN_HOST`.
pub const TENJIN_HOST: &str = "https://track.tenjin.com/v0";

/// Steps sent to the purchase endpoint, which takes no event name.
const TENJIN_PURCHASES: [&str; 4] = [
    "initial_purchase",
    "trial_converted",
    "renewal",
    "non_subscription_purchase",
];

/// `tenjinName`: `None` for the purchase steps and for a step Tenjin does not take.
pub fn tenjin_name(concept: Concept) -> Option<String> {
    if !super::catalog::sends("tenjin", concept) || TENJIN_PURCHASES.contains(&concept.as_str()) {
        return None;
    }
    Some(default_analytics_name(concept))
}

/// `ATT` for Tenjin: the ATT status as a numeric string.
fn tenjin_att(value: &str) -> Option<&'static str> {
    Some(match value {
        "notDetermined" => "0",
        "restricted" => "1",
        "denied" => "2",
        "authorized" => "3",
        _ => return None,
    })
}

const TENJIN_ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";

/// `buildTenjin`.
pub fn build_tenjin(input: &BuildInput<'_>) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to Tenjin.",
            text(event, "type").unwrap_or_default()
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to Tenjin.",
            text(event, "type").unwrap_or_default()
        ));
    }
    if is_sandbox(event) {
        return skip("Tenjin keeps no sandbox data apart, so sandbox events are not sent.");
    }
    // Tenjin's own platform codes: `amazon` keeps its Android SDK key but reports itself.
    let platform = match text(event, "store").as_deref() {
        Some("APP_STORE") | Some("MAC_APP_STORE") => "ios",
        Some("PLAY_STORE") => "android",
        Some("AMAZON") => "amazon",
        _ => {
            return skip(&format!(
                "{} purchases are not sent to Tenjin.",
                text(event, "store").unwrap_or_default()
            ));
        }
    };
    let key = if platform == "ios" {
        input.secret("ios_sdk_key")
    } else {
        input.secret("android_sdk_key")
    };
    let Some(key) = key else {
        return skip(&format!(
            "No Tenjin SDK key is saved for {}.",
            if platform == "ios" { "iOS" } else { "Android" }
        ));
    };
    let Some(aiid) = attr(event, "$tenjinId") else {
        return skip(
            "The customer has no $tenjinId attribute (the Tenjin SDK's analytics installation id), so Tenjin cannot attribute the event.",
        );
    };
    let Some(bundle) = input.context.bundle_id.as_deref() else {
        return skip("The app has no bundle ID or package name saved, which Tenjin needs.");
    };
    let revenue = revenue_usd(event, reporting(input.settings));
    let purchase = TENJIN_PURCHASES.contains(&concept.as_str()) && revenue > 0.0;
    let advertising_id = attr(
        event,
        if platform == "ios" {
            "$idfa"
        } else {
            "$gpsAdId"
        },
    )
    .unwrap_or_else(|| TENJIN_ZERO_ID.to_owned());
    let mut pairs: Vec<(String, String)> = vec![
        ("bundle_id".to_owned(), bundle.to_owned()),
        ("platform".to_owned(), platform.to_owned()),
        (
            "os_version".to_owned(),
            input.context.platform_version.clone().unwrap_or_default(),
        ),
        ("sdk_version".to_owned(), "server".to_owned()),
        ("analytics_installation_id".to_owned(), aiid),
        ("advertising_id".to_owned(), advertising_id),
    ];
    if platform == "ios" {
        if let Some(idfv) = attr(event, "$idfv") {
            pairs.push(("developer_device_id".to_owned(), idfv));
        }
        if let Some(att) = attr(event, "$attConsentStatus")
            && let Some(value) = tenjin_att(&att)
        {
            pairs.push(("tracking_status".to_owned(), value.to_owned()));
            pairs.push((
                "limit_ad_tracking".to_owned(),
                if att == "authorized" { "0" } else { "1" }.to_owned(),
            ));
        }
    }
    if let Some(app_version) = input.context.app_version.as_deref() {
        pairs.push(("app_version".to_owned(), app_version.to_owned()));
    }
    if let Some(ip) = attr(event, "$ip") {
        pairs.push(("ip_address".to_owned(), ip));
    }
    if let Some(country) = text(event, "country_code") {
        pairs.push(("country".to_owned(), country));
    }
    let app_user_id = text(event, "app_user_id")
        .or_else(|| text(event, "original_app_user_id"))
        .unwrap_or_default();
    if !app_user_id.is_empty() && !super::common::is_anonymous(&app_user_id) {
        pairs.push(("customer_user_id".to_owned(), app_user_id));
    }
    let name;
    if purchase {
        name = "purchase".to_owned();
        pairs.push((
            "product_id".to_owned(),
            text(event, "product_id").unwrap_or_default(),
        ));
        pairs.push(("price".to_owned(), format!("{revenue}")));
        pairs.push(("quantity".to_owned(), "1".to_owned()));
        pairs.push(("currency".to_owned(), "USD".to_owned()));
        if input.setting("reporting") == Some("proceeds") {
            pairs.push(("postcut".to_owned(), "1".to_owned()));
        }
    } else {
        name = name_for(
            concept,
            |concept| Some(tenjin_name(concept).unwrap_or_else(|| default_analytics_name(concept))),
            input.event_names,
        );
        pairs.push(("event".to_owned(), name.clone()));
    }
    Plan::Send {
        name,
        requests: vec![request(
            "POST",
            &format!(
                "{TENJIN_HOST}/{}",
                if purchase { "purchase" } else { "event" }
            ),
            vec![
                (
                    "content-type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                ),
                ("authorization".to_owned(), basic_auth_user(key)),
            ],
            &form_body(&pairs),
        )],
        redact: vec![key.to_owned(), basic_auth_user(key)],
    }
}
