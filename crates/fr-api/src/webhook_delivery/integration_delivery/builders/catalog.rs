//! The integration catalogue's delivery half: which lifecycle steps each partner sends, its default
//! event names, and whether a 2xx answer still means "rejected".
//!
//! Source, ported literally: `packages/core/src/integrations/index.ts` (`INTEGRATION_EVENTS`,
//! `sendsEvent`, `responseError`, `retryableStatus`, `defaultEventName`) and each partner module's
//! `answerError` (statsig, asapty, branch, kochava, singular, tenjin, airbridge, airship, braze,
//! clevertap, intercom, iterable, onesignal).
//!
//! The steps are the TypeScript arrays verbatim: an event outside a partner's list is never queued
//! in the first place (`queue_deliveries`), and a builder that is called anyway skips with the same
//! reason.

use serde_json::Value;

use super::common::{Concept, default_analytics_name};

/// The steps an integration sends: every event, a fixed list, or nothing (a connection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Events {
    All,
    Some(&'static [&'static str]),
    None,
}

const SLACK: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "billing_issue",
    "product_change",
    "refund_reversed",
    "test",
];

const SEGMENT: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "purchase_redeemed",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

const AMPLITUDE: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "purchase_redeemed",
    "experiment_enrollment",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

const MIXPANEL: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "purchase_redeemed",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

const POSTHOG: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

const FIREBASE: &[&str] = &[
    "initial_purchase",
    "trial_converted",
    "renewal",
    "non_subscription_purchase",
    "trial_started",
    "trial_cancelled",
    "cancellation",
    "uncancellation",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "test",
];

const APPSFLYER: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "expiration",
    "billing_issue",
    "product_change",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
];

const ADJUST: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "expiration",
    "product_change",
    "test",
];

const META: &[&str] = &[
    "trial_started",
    "initial_purchase",
    "trial_converted",
    "renewal",
    "non_subscription_purchase",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
];

const MPARTICLE: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "test",
];

const STATSIG: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "refund_reversed",
    "test",
];

/// `WEBHOOK_ADAPTER_EVENTS`: every lifecycle step webhooks get except experiment enrollments and
/// the opt-in paywall events.
const WEBHOOK_ADAPTER: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "purchase_redeemed",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
];

const ASAPTY: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
];

const BRANCH: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "expiration",
    "product_change",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
];

const GOOGLE_TAG_MANAGER: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "purchase_redeemed",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
];

const KOCHAVA: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

const AIRBRIDGE: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

const SINGULAR: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

const TENJIN: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

const MARKETING: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

const INTERCOM: &[&str] = &[
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "non_subscription_purchase",
    "expiration",
    "billing_issue",
    "product_change",
    "test",
];

/// `INTEGRATION_EVENTS[kind]`: the steps an integration sends at all.
pub fn events(kind: &str) -> Events {
    match kind {
        "slack" | "discord" => Events::Some(SLACK),
        "segment" => Events::Some(SEGMENT),
        "amplitude" => Events::Some(AMPLITUDE),
        "mixpanel" => Events::Some(MIXPANEL),
        "posthog" => Events::Some(POSTHOG),
        "firebase" => Events::Some(FIREBASE),
        "bigquery" => Events::All,
        "appsflyer" => Events::Some(APPSFLYER),
        "adjust" => Events::Some(ADJUST),
        "meta" => Events::Some(META),
        "mparticle" => Events::Some(MPARTICLE),
        "statsig" | "telemetrydeck" => Events::Some(STATSIG),
        "superwall" | "appstack" | "solarengine" | "splitmetrics" => Events::Some(WEBHOOK_ADAPTER),
        "asapty" => Events::Some(ASAPTY),
        "branch" => Events::Some(BRANCH),
        "google_tag_manager" => Events::Some(GOOGLE_TAG_MANAGER),
        "kochava" => Events::Some(KOCHAVA),
        "airbridge" => Events::Some(AIRBRIDGE),
        "singular" => Events::Some(SINGULAR),
        "tenjin" => Events::Some(TENJIN),
        "airship" | "braze" | "clevertap" | "customerio" | "iterable" | "onesignal" => {
            Events::Some(MARKETING)
        }
        "intercom" => Events::Some(INTERCOM),
        "admob" | "apple_search_ads" | "intercom_inbox" | "zendesk" => Events::None,
        _ => Events::None,
    }
}

/// `sendsEvent(kind, event)`: whether an integration of this kind sends this event at all.
pub fn sends_event(kind: &str, event: &super::common::Event) -> bool {
    match events(kind) {
        Events::All => true,
        Events::Some(list) => match super::common::concept_of(event) {
            Some(concept) => list.contains(&concept.as_str()),
            None => false,
        },
        Events::None => false,
    }
}

/// Whether the kind sends the step (the builder's own check).
pub fn sends(kind: &str, concept: Concept) -> bool {
    match events(kind) {
        Events::All => true,
        Events::Some(list) => list.contains(&concept.as_str()),
        Events::None => false,
    }
}

/// `defaultEventName(kind, c)`: the name a step is sent as when no override is set. `None` where the
/// integration has no event names at all (Slack, Discord, BigQuery, Adjust, OneSignal, connections).
pub fn default_name(kind: &str, concept: Concept) -> Option<String> {
    match kind {
        "slack" | "discord" | "bigquery" | "adjust" | "onesignal" | "superwall" | "appstack"
        | "solarengine" | "splitmetrics" | "admob" | "apple_search_ads" | "intercom_inbox"
        | "zendesk" => None,
        "meta" => super::core::meta_name(concept).map(str::to_owned),
        "firebase" => super::core::firebase_name(concept).map(str::to_owned),
        "mparticle" => super::analytics::mparticle_name(concept).map(str::to_owned),
        "asapty" => super::attribution::asapty_name(concept),
        "branch" => super::attribution::branch_name(concept),
        "kochava" => super::attribution::kochava_name(concept),
        "airbridge" => super::attribution::airbridge_name(concept),
        "google_tag_manager" => super::attribution::gtm_name(concept),
        "tenjin" => super::attribution::tenjin_name(concept),
        "airship" | "braze" | "clevertap" | "customerio" | "intercom" | "iterable" => {
            sends(kind, concept).then(|| default_analytics_name(concept))
        }
        _ => Some(default_analytics_name(concept)),
    }
}

/// The message one Slack line carries: the verb, whether it reads as good news and whether money is
/// shown.
pub struct SlackLine {
    pub verb: &'static str,
    pub good: bool,
    pub money: bool,
}

/// `LINES` in `slack.ts` (Discord uses the same verbs).
pub fn slack_line(concept: Concept) -> Option<SlackLine> {
    let line = match concept {
        Concept::InitialPurchase => SlackLine {
            verb: "started a subscription",
            good: true,
            money: true,
        },
        Concept::TrialStarted => SlackLine {
            verb: "started a free trial",
            good: true,
            money: false,
        },
        Concept::TrialConverted => SlackLine {
            verb: "converted from a free trial",
            good: true,
            money: true,
        },
        Concept::TrialCancelled => SlackLine {
            verb: "cancelled their free trial",
            good: false,
            money: false,
        },
        Concept::Renewal => SlackLine {
            verb: "renewed their subscription",
            good: true,
            money: true,
        },
        Concept::Cancellation => SlackLine {
            verb: "cancelled their subscription",
            good: false,
            money: false,
        },
        Concept::NonSubscriptionPurchase => SlackLine {
            verb: "made a purchase",
            good: true,
            money: true,
        },
        Concept::BillingIssue => SlackLine {
            verb: "has a billing issue",
            good: false,
            money: false,
        },
        Concept::ProductChange => SlackLine {
            verb: "changed their plan",
            good: true,
            money: false,
        },
        Concept::RefundReversed => SlackLine {
            verb: "had a refund reversed",
            good: true,
            money: true,
        },
        Concept::Test => SlackLine {
            verb: "is a test customer: Slack is connected to FullRevenue",
            good: true,
            money: false,
        },
        _ => return None,
    };
    Some(line)
}

/// `responseError(kind, status, body)`: a 2xx answer that still means "rejected", or `None` when the
/// partner accepted the request.
pub fn response_error(kind: &str, status: u16, body: &str) -> Option<String> {
    if !(200..300).contains(&status) {
        let detail = if body.is_empty() {
            String::new()
        } else {
            format!(": {}", truncate(body, 300))
        };
        return Some(format!("HTTP {status}{detail}"));
    }
    let json: Option<Value> = if body.is_empty() {
        None
    } else {
        serde_json::from_str(body).ok()
    };
    if kind == "mixpanel"
        && let Some(object) = json.as_ref().and_then(Value::as_object)
        && let Some(status) = object.get("status")
        && status != &Value::from(1)
        && status.as_str() != Some("OK")
    {
        let error = object.get("error").cloned();
        return Some(format!(
            "Mixpanel rejected the event: {}",
            error.map_or_else(
                || serde_json::to_string(&Value::Object(object.clone())).unwrap_or_default(),
                |error| error.to_string().trim_matches('"').to_owned()
            )
        ));
    }
    if kind == "bigquery"
        && let Some(errors) = json
            .as_ref()
            .and_then(|json| json.get("insertErrors"))
            .and_then(Value::as_array)
        && !errors.is_empty()
    {
        let first = errors
            .first()
            .and_then(|first| first.get("errors"))
            .cloned();
        let first = first.unwrap_or_else(|| errors[0].clone());
        return Some(format!(
            "BigQuery rejected the row: {}",
            truncate(&serde_json::to_string(&first).unwrap_or_default(), 300)
        ));
    }
    if kind == "adjust"
        && let Some(error) = json.as_ref().and_then(|json| json.get("error"))
    {
        return Some(format!("Adjust rejected the event: {}", plain(error)));
    }
    if kind == "slack" && !body.is_empty() && body.trim() != "ok" {
        return Some(format!("Slack answered: {}", truncate(body, 200)));
    }
    answer_error(kind, body, json.as_ref())
}

/// Each partner's own "2xx but rejected" check (`answerError` in its builder module).
fn answer_error(kind: &str, body: &str, json: Option<&Value>) -> Option<String> {
    let object = json.and_then(Value::as_object);
    match kind {
        "statsig" => {
            let rejected =
                object.and_then(|object| object.get("success")) == Some(&Value::Bool(false));
            if rejected {
                return Some(format!(
                    "Statsig rejected the event: {}",
                    truncate(
                        &serde_json::to_string(json.unwrap_or(&Value::Null)).unwrap_or_default(),
                        300
                    )
                ));
            }
        }
        "asapty" => {
            let status = json
                .and_then(|json| json.get("result"))
                .and_then(|result| result.get("status"))
                .and_then(Value::as_str);
            if status != Some("OK") {
                return Some(format!(
                    "Asapty did not accept the event: {}",
                    if body.is_empty() {
                        "empty answer".to_owned()
                    } else {
                        truncate(body, 300)
                    }
                ));
            }
        }
        "branch" => {
            if let Some(error) = json.and_then(|json| json.get("error"))
                && !error.is_null()
            {
                let message = match error {
                    Value::Object(map) => {
                        map.get("message").cloned().unwrap_or_else(|| error.clone())
                    }
                    other => other.clone(),
                };
                return Some(format!("Branch rejected the event: {}", plain(&message)));
            }
        }
        "kochava" => {
            if let Some(object) = object
                && let Some(success) = object.get("success")
                && plain(success) != "1"
            {
                return Some(format!(
                    "Kochava rejected the event: {}",
                    truncate(body, 300)
                ));
            }
        }
        "singular" => {
            let status = json
                .and_then(|json| json.get("status"))
                .and_then(Value::as_str);
            if status != Some("ok") {
                let reason = json
                    .and_then(|json| json.get("reason"))
                    .map(plain)
                    .filter(|reason| !reason.is_empty() && reason != "null")
                    .unwrap_or_else(|| {
                        if body.is_empty() {
                            "empty answer".to_owned()
                        } else {
                            truncate(body, 300)
                        }
                    });
                return Some(format!("Singular rejected the event: {reason}"));
            }
        }
        "tenjin" => {
            if let Some(object) = object {
                let bad_code = object.get("code").is_some_and(|code| plain(code) != "200");
                let error = object.get("error").is_some_and(|error| !error.is_null());
                if bad_code || error {
                    return Some(format!(
                        "Tenjin rejected the event: {}",
                        truncate(body, 300)
                    ));
                }
            }
        }
        "airbridge" => {
            if let Some(error) = json.and_then(|json| json.get("error"))
                && !error.is_null()
            {
                return Some(format!("Airbridge rejected the event: {}", plain(error)));
            }
        }
        "airship" => {
            if let Some(object) = object
                && object.get("ok") == Some(&Value::Bool(false))
            {
                let error = object
                    .get("error")
                    .map(plain)
                    .unwrap_or_else(|| body.to_owned());
                return Some(format!("Airship answered: {}", truncate(&error, 200)));
            }
        }
        "braze" => {
            if let Some(object) = object {
                if let Some(errors) = object.get("errors").and_then(Value::as_array)
                    && !errors.is_empty()
                {
                    let first = &errors[0];
                    let kind = match first {
                        Value::Object(map) => {
                            map.get("type").map(plain).unwrap_or_else(|| plain(first))
                        }
                        other => plain(other),
                    };
                    let array = first
                        .get("input_array")
                        .map(|index| format!(" ({})", plain(index)))
                        .unwrap_or_default();
                    return Some(format!("Braze rejected part of the request: {kind}{array}"));
                }
                if let Some(message) = object.get("message").and_then(Value::as_str)
                    && message != "success"
                    && message != "queued"
                {
                    return Some(format!("Braze answered: {message}"));
                }
            }
        }
        "clevertap" => {
            if let Some(object) = object
                && let Some(status) = object.get("status")
            {
                let status_text = plain(status);
                if status_text != "success" {
                    let unprocessed = object
                        .get("unprocessed")
                        .and_then(Value::as_array)
                        .and_then(|values| values.first());
                    let detail = match unprocessed {
                        Some(Value::Object(map)) => {
                            let error = map
                                .get("error")
                                .map(plain)
                                .unwrap_or_else(|| truncate(&plain(unprocessed.unwrap()), 200));
                            let code = map
                                .get("code")
                                .map(|code| format!(" (code {})", plain(code)))
                                .unwrap_or_default();
                            format!(": {error}{code}")
                        }
                        _ => object
                            .get("error")
                            .map(|error| format!(": {}", plain(error)))
                            .unwrap_or_default(),
                    };
                    return Some(format!("CleverTap answered {status_text}{detail}"));
                }
            }
        }
        "intercom" => {
            if let Some(object) = object
                && object.get("type").and_then(Value::as_str) == Some("error.list")
            {
                let first = object
                    .get("errors")
                    .and_then(Value::as_array)
                    .and_then(|errors| errors.first());
                let message = first
                    .and_then(|first| first.get("message"))
                    .or_else(|| first.and_then(|first| first.get("code")))
                    .map(plain)
                    .unwrap_or_else(|| "error".to_owned());
                return Some(format!("Intercom answered: {message}"));
            }
        }
        "iterable" => {
            if let Some(object) = object
                && let Some(code) = object.get("code").and_then(Value::as_str)
                && code != "Success"
            {
                let message = object.get("msg").map(plain).unwrap_or_default();
                return Some(format!(
                    "Iterable answered {code}: {}",
                    truncate(&message, 200)
                ));
            }
        }
        "onesignal" => {
            if let Some(object) = object
                && let Some(errors) = object.get("errors").and_then(Value::as_array)
                && !errors.is_empty()
            {
                let first = &errors[0];
                let message = match first {
                    Value::Object(map) => map
                        .get("title")
                        .or_else(|| map.get("code"))
                        .map(plain)
                        .unwrap_or_else(|| truncate(&plain(first), 200)),
                    other => plain(other),
                };
                return Some(format!("OneSignal answered: {message}"));
            }
        }
        _ => {}
    }
    None
}

/// `retryableStatus`: timeouts (no status), 408, 425, 429 and 5xx.
pub fn retryable_status(status: Option<u16>) -> bool {
    match status {
        None => true,
        Some(status) => status == 408 || status == 425 || status == 429 || status >= 500,
    }
}

/// `String(value)` for a JSON scalar (a string keeps its text, not its quotes).
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// `String.prototype.slice(0, max)`.
fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}
