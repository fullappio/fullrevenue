//! The documented-webhook adapter: for partners that publish no API of their own for subscription
//! events and ask RevenueCat customers for a webhook, the partner gives a URL (and sometimes an
//! Authorization value) and reads RevenueCat's webhook body.
//!
//! Source, ported literally: `packages/core/src/integrations/webhook-adapter.ts`
//! (`buildPartnerWebhook`, `WEBHOOK_ADAPTER_EVENTS`).
//!
//! FullRevenue sends exactly the stored body, `{"api_version":"1.0","event":{…}}`, with
//! `content-type: application/json` and the optional Authorization value. The stored event already
//! is the RevenueCat webhook event, so nothing is mapped; only a funnel visitor's IP address and user
//! agent are left out (they are recorded for Meta and Branch only).

use serde_json::{Value, json};

use super::common::{concept_of, json_body, text};
use super::{BuildInput, Plan, request, skip};

/// Every lifecycle step webhooks get except experiment enrollments and paywall events.
pub const WEBHOOK_ADAPTER_EVENTS: [&str; 19] = [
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

/// One partner on the adapter.
pub struct WebhookPartner {
    /// The partner's name, for skip reasons.
    pub partner: &'static str,
    /// Whether the URL is a secret field (it may embed a token), so the delivery log scrubs it.
    pub url_is_secret: bool,
    /// Whether an optional Authorization secret exists.
    pub auth: bool,
}

/// `buildPartnerWebhook`.
pub fn build_partner_webhook(input: &BuildInput<'_>, partner: &WebhookPartner) -> Plan {
    let event = input.event;
    let Some(concept) = concept_of(event) else {
        return skip(&format!(
            "{} events are not sent to {}.",
            text(event, "type").unwrap_or_default(),
            partner.partner
        ));
    };
    if !input.sends(concept) {
        return skip(&format!(
            "{} events are not sent to {}.",
            text(event, "type").unwrap_or_default(),
            partner.partner
        ));
    }
    let raw = if partner.url_is_secret {
        input.secret("webhook_url")
    } else {
        input.setting("webhook_url")
    };
    let url = raw.map(str::trim).unwrap_or_default();
    if url.is_empty() {
        return skip(&format!("No {} webhook URL is saved.", partner.partner));
    }
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    let auth = if partner.auth {
        input
            .secret("authorization")
            .map(str::trim)
            .filter(|value| !value.is_empty())
    } else {
        None
    };
    if let Some(auth) = auth {
        headers.push(("authorization".to_owned(), auth.to_owned()));
    }
    let mut redact = Vec::new();
    if partner.url_is_secret {
        redact.push(url.to_owned());
    }
    if let Some(auth) = auth {
        redact.push(auth.to_owned());
    }
    let mut sent_event = event.clone();
    sent_event.remove("client_ip");
    sent_event.remove("client_user_agent");
    let body = json!({ "api_version": "1.0", "event": Value::Object(sent_event) });
    Plan::Send {
        name: text(event, "type").unwrap_or_default(),
        requests: vec![request("POST", url, headers, &json_body(&body))],
        redact,
    }
}

/// `superwall`: a secret URL and an optional integration token.
pub fn build_superwall(input: &BuildInput<'_>) -> Plan {
    build_partner_webhook(
        input,
        &WebhookPartner {
            partner: "Superwall",
            url_is_secret: true,
            auth: true,
        },
    )
}

/// `appstack`: a text URL and a required Authorization value.
pub fn build_appstack(input: &BuildInput<'_>) -> Plan {
    build_partner_webhook(
        input,
        &WebhookPartner {
            partner: "Appstack",
            url_is_secret: false,
            auth: true,
        },
    )
}

/// `solarengine`: a secret URL and an optional Authorization value.
pub fn build_solarengine(input: &BuildInput<'_>) -> Plan {
    build_partner_webhook(
        input,
        &WebhookPartner {
            partner: "SolarEngine",
            url_is_secret: true,
            auth: true,
        },
    )
}

/// `splitmetrics`: a secret URL and an optional Authorization value.
pub fn build_splitmetrics(input: &BuildInput<'_>) -> Plan {
    build_partner_webhook(
        input,
        &WebhookPartner {
            partner: "SplitMetrics Acquire",
            url_is_secret: true,
            auth: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::*;
    use crate::webhook_delivery::integration_delivery::common::Event;
    use crate::webhook_delivery::integration_delivery::{BuildInput, EventContext};

    fn event() -> Event {
        let value = json!({
            "id": "evt_1", "type": "INITIAL_PURCHASE", "app_user_id": "user_1", "product_id": "pro",
            "client_ip": "203.0.113.7", "client_user_agent": "Mozilla/5.0", "environment": "PRODUCTION",
        });
        value.as_object().cloned().expect("object")
    }

    fn input<'a>(
        kind: &'a str,
        event: &'a Event,
        settings: &'a Map<String, serde_json::Value>,
        secrets: &'a std::collections::BTreeMap<String, String>,
        names: &'a Map<String, serde_json::Value>,
        context: &'a EventContext,
    ) -> BuildInput<'a> {
        BuildInput {
            kind,
            event,
            settings,
            secrets,
            event_names: names,
            context,
            now: chrono::DateTime::parse_from_rfc3339("2026-09-21T14:13:21Z")
                .expect("time")
                .with_timezone(&chrono::Utc),
        }
    }

    #[test]
    fn the_body_is_the_stored_webhook_event_without_the_visitor_ip() {
        let event = event();
        let mut settings = Map::new();
        settings.insert(
            "webhook_url".to_owned(),
            json!("https://api.event.appstack.tech/x"),
        );
        let mut secrets = std::collections::BTreeMap::new();
        secrets.insert(
            "authorization".to_owned(),
            "Bearer appstack-token".to_owned(),
        );
        let names = Map::new();
        let context = EventContext::default();
        let plan = build_appstack(&input(
            "appstack", &event, &settings, &secrets, &names, &context,
        ));
        let Plan::Send {
            name,
            requests,
            redact,
        } = plan
        else {
            panic!("appstack sends");
        };
        assert_eq!(name, "INITIAL_PURCHASE");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].url, "https://api.event.appstack.tech/x");
        assert_eq!(
            requests[0].headers,
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                (
                    "authorization".to_owned(),
                    "Bearer appstack-token".to_owned()
                ),
            ]
        );
        let body: serde_json::Value = serde_json::from_str(&requests[0].body).expect("json body");
        assert_eq!(body["api_version"], json!("1.0"));
        assert_eq!(body["event"]["id"], json!("evt_1"));
        assert!(body["event"].get("client_ip").is_none());
        assert!(body["event"].get("client_user_agent").is_none());
        assert_eq!(redact, vec!["Bearer appstack-token".to_owned()]);
    }

    #[test]
    fn a_missing_url_and_an_event_outside_the_adapter_skip() {
        let event = event();
        let settings = Map::new();
        let secrets = std::collections::BTreeMap::new();
        let names = Map::new();
        let context = EventContext::default();
        let plan = build_superwall(&input(
            "superwall",
            &event,
            &settings,
            &secrets,
            &names,
            &context,
        ));
        assert_eq!(
            plan,
            Plan::Skip("No Superwall webhook URL is saved.".to_owned())
        );
        let mut secret_url = std::collections::BTreeMap::new();
        secret_url.insert(
            "webhook_url".to_owned(),
            "https://superwall.test/x".to_owned(),
        );
        let mut experiment = event.clone();
        experiment.insert("type".to_owned(), json!("EXPERIMENT_ENROLLMENT"));
        let plan = build_superwall(&input(
            "superwall",
            &experiment,
            &settings,
            &secret_url,
            &names,
            &context,
        ));
        assert_eq!(
            plan,
            Plan::Skip("EXPERIMENT_ENROLLMENT events are not sent to Superwall.".to_owned())
        );
    }
}
