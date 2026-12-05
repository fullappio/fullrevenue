//! `recordFunnelEvent` (`apps/server/src/services/web/funnels.ts`): one funnel event row, and the
//! FUNNEL_VIEWED / FUNNEL_STEP_COMPLETED / FUNNEL_PURCHASE event for the webhooks and partner
//! integrations that ask for it.
//!
//! The row keeps the landing URL's UTM parameters. When an enabled integration has a funnel type
//! in its filter, the ad context is kept too: click ids from the landing URL (`fbclid`, `gclid`,
//! `gbraid`, `wbraid`, `ttclid`, `msclkid`), the page URL, and, only for Meta and Branch, the
//! visitor's IP address and user agent. A visitor who sends `Sec-GPC: 1` shares none of it. Later
//! events of a session (checkout, purchase) inherit the landing event's context. The webhook event
//! is written only when a webhook or an integration asks for its type.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use fr_db::Executor;
use fr_db::models::QueryError;

const CLICK_IDS: [&str; 6] = ["fbclid", "gclid", "gbraid", "wbraid", "ttclid", "msclkid"];
/// `FUNNEL_CLIENT_FIELDS`.
const CLIENT_FIELDS: [&str; 2] = ["client_ip", "client_user_agent"];
/// `FUNNEL_CLIENT_KINDS`: the integrations that use the visitor's IP address and user agent.
const CLIENT_KINDS: [&str; 2] = ["meta", "branch"];
/// `FUNNEL_TYPES`.
const FUNNEL_TYPES: [&str; 3] = ["FUNNEL_VIEWED", "FUNNEL_STEP_COMPLETED", "FUNNEL_PURCHASE"];

/// `DELIVERED`: the webhook type of a funnel event type.
fn delivered(event_type: &str) -> Option<&'static str> {
    match event_type {
        "funnel_viewed" => Some("FUNNEL_VIEWED"),
        "step_completed" => Some("FUNNEL_STEP_COMPLETED"),
        "purchase" => Some("FUNNEL_PURCHASE"),
        _ => None,
    }
}

/// The browser that sent the event (the page's own requests only).
#[derive(Debug, Clone, Default)]
pub(crate) struct FunnelClient {
    pub(crate) ip: Option<String>,
    pub(crate) user_agent: Option<String>,
    pub(crate) page_url: Option<String>,
}

/// One `recordFunnelEvent` call.
#[derive(Debug, Clone)]
pub(crate) struct FunnelEvent<'a> {
    pub(crate) project_id: &'a str,
    pub(crate) funnel: &'a fr_db::web::FunnelRow,
    pub(crate) session_id: &'a str,
    pub(crate) event_type: &'a str,
    pub(crate) step_id: Option<String>,
    pub(crate) step_index: Option<i64>,
    pub(crate) step_type: Option<String>,
    pub(crate) app_user_id: Option<String>,
    pub(crate) answer: Value,
    pub(crate) query: Map<String, Value>,
    pub(crate) revenue_usd: Option<f64>,
    pub(crate) customer_id: Option<String>,
    pub(crate) sandbox: bool,
    pub(crate) now: DateTime<Utc>,
    pub(crate) extra: Map<String, Value>,
    pub(crate) client: Option<FunnelClient>,
    pub(crate) opt_out: bool,
}

impl<'a> FunnelEvent<'a> {
    pub(crate) fn new(
        project_id: &'a str,
        funnel: &'a fr_db::web::FunnelRow,
        session_id: &'a str,
        event_type: &'a str,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            project_id,
            funnel,
            session_id,
            event_type,
            step_id: None,
            step_index: None,
            step_type: None,
            app_user_id: None,
            answer: Value::Null,
            query: Map::new(),
            revenue_usd: None,
            customer_id: None,
            sandbox: false,
            now,
            extra: Map::new(),
            client: None,
            opt_out: false,
        }
    }
}

fn utm_key(key: &str) -> bool {
    key.strip_prefix("utm_").is_some_and(|rest| {
        (1..=20).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    })
}

fn click_id_ok(value: &str) -> bool {
    (1..=500).contains(&value.len())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '~' | '-'))
}

fn page_url_ok(value: &str) -> bool {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        (1..=300).contains(&rest.chars().count())
            && !rest
                .chars()
                .any(|c| c.is_whitespace() || c == '?' || c == '#')
    })
}

fn truncated(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// `integrationsWantFunnels`: whether an enabled integration has a funnel type in its filter, and
/// whether one of those is Meta or Branch.
async fn integrations_want_funnels(
    client: &fr_db::Client,
    project_id: &str,
) -> Result<(bool, bool), QueryError> {
    let rows = client
        .query(
            "select kind, event_types from integrations where project_id = $1 and enabled = true",
            &[&project_id],
        )
        .await?;
    let mut any = false;
    let mut with_client = false;
    for row in &rows {
        let types: Option<Value> = row.get("event_types");
        let wants = types
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|types| {
                types
                    .iter()
                    .any(|t| t.as_str().is_some_and(|t| FUNNEL_TYPES.contains(&t)))
            });
        if wants {
            any = true;
            let kind: String = row.get("kind");
            with_client |= CLIENT_KINDS.contains(&kind.as_str());
        }
    }
    Ok((any, with_client))
}

/// `wanted`: whether an enabled webhook or integration of the project asks for this type.
async fn wanted(
    client: &fr_db::Client,
    project_id: &str,
    event_type: &str,
) -> Result<bool, QueryError> {
    for table in ["webhooks", "integrations"] {
        let rows = client
            .query(
                &format!(
                    "select event_types from {table} where project_id = $1 and enabled = true"
                ),
                &[&project_id],
            )
            .await?;
        let hit = rows.iter().any(|row| {
            row.get::<_, Option<Value>>("event_types")
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|types| types.iter().any(|t| t.as_str() == Some(event_type)))
        });
        if hit {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `recordFunnelEvent`.
pub(crate) async fn record(
    client: &fr_db::Client,
    event: &FunnelEvent<'_>,
) -> Result<(), QueryError> {
    let session_id = truncated(event.session_id, 80);
    let mut utm: Map<String, Value> = event
        .query
        .iter()
        .filter(|(key, _)| utm_key(key))
        .filter_map(|(key, value)| {
            value
                .as_str()
                .map(|text| (key.clone(), json!(truncated(text, 200))))
        })
        .collect();
    let mut click_ids: Map<String, Value> = if event.opt_out {
        Map::new()
    } else {
        event
            .query
            .iter()
            .filter(|(key, _)| CLICK_IDS.contains(&key.as_str()))
            .filter_map(|(key, value)| {
                value
                    .as_str()
                    .filter(|text| click_id_ok(text))
                    .map(|text| (key.clone(), json!(text)))
            })
            .collect()
    };
    let (any, want_client) = integrations_want_funnels(client, event.project_id).await?;
    let for_ads = any && !event.opt_out;
    let mut client_context: Map<String, Value> = Map::new();
    if for_ads {
        let browser = event.client.clone().unwrap_or_default();
        if want_client {
            if let Some(ip) = browser.ip.filter(|ip| !ip.is_empty()) {
                client_context.insert("client_ip".to_owned(), json!(truncated(&ip, 64)));
            }
            if let Some(agent) = browser.user_agent.filter(|agent| !agent.is_empty()) {
                client_context.insert(
                    "client_user_agent".to_owned(),
                    json!(truncated(&agent, 500)),
                );
            }
        }
        if let Some(url) = browser.page_url.filter(|url| page_url_ok(url)) {
            client_context.insert("page_url".to_owned(), json!(url));
        }
        // Checkouts and purchases are recorded by the server (Stripe's webhook): they inherit the
        // session's landing context.
        if event.event_type != "funnel_viewed" {
            let landing: Option<Value> = client
                .query_opt(
                    "select properties from funnel_events where funnel_id = $1 and session_id = $2 \
                     and type = 'funnel_viewed' limit 1",
                    &[&event.funnel.id, &session_id],
                )
                .await?
                .map(|row| row.get("properties"));
            let landing = landing.unwrap_or(Value::Null);
            if let Some(landing) = landing.as_object() {
                if click_ids.is_empty()
                    && let Some(ids) = landing.get("click_ids").and_then(Value::as_object)
                {
                    click_ids = ids.clone();
                }
                let fields: Vec<&str> = if want_client {
                    CLIENT_FIELDS.iter().copied().chain(["page_url"]).collect()
                } else {
                    vec!["page_url"]
                };
                for field in fields {
                    if !client_context.contains_key(field)
                        && let Some(value) = landing.get(field).and_then(Value::as_str)
                    {
                        client_context.insert(field.to_owned(), json!(value));
                    }
                }
                if utm.is_empty() {
                    for (key, value) in landing {
                        if utm_key(key) && value.is_string() {
                            utm.insert(key.clone(), value.clone());
                        }
                    }
                }
            }
        }
    }
    let mut ad_context = Map::new();
    if !click_ids.is_empty() {
        ad_context.insert("click_ids".to_owned(), Value::Object(click_ids));
    }
    ad_context.extend(client_context);
    let mut properties = utm.clone();
    properties.extend(ad_context.clone());
    if let Some(step_type) = &event.step_type {
        properties.insert("step_type".to_owned(), json!(step_type));
    }
    if !event.answer.is_null() {
        properties.insert("answer".to_owned(), event.answer.clone());
    }
    properties.extend(event.extra.clone());
    let row_id = random_uuid();
    client
        .execute(
            "insert into funnel_events (id, project_id, funnel_id, session_id, type, step_id, \
             step_index, app_user_id, properties, revenue_usd, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &row_id,
                &event.project_id,
                &event.funnel.id,
                &session_id,
                &event.event_type,
                &event.step_id,
                &event.step_index,
                &event.app_user_id,
                &Value::Object(properties),
                &event.revenue_usd,
                &event.now,
            ],
        )
        .await?;
    let Some(delivered) = delivered(event.event_type) else {
        return Ok(());
    };
    if !wanted(client, event.project_id, delivered).await? {
        return Ok(());
    }
    let id = random_uuid().to_uppercase();
    let environment = if event.sandbox {
        "SANDBOX"
    } else {
        "PRODUCTION"
    };
    let mut body = Map::new();
    body.insert("id".to_owned(), json!(id));
    body.insert("type".to_owned(), json!(delivered));
    body.insert(
        "event_timestamp_ms".to_owned(),
        json!(event.now.timestamp_millis()),
    );
    body.insert("app_id".to_owned(), json!(event.funnel.app_id));
    body.insert("app_user_id".to_owned(), json!(event.app_user_id));
    body.insert(
        "aliases".to_owned(),
        json!(event.app_user_id.iter().collect::<Vec<_>>()),
    );
    body.insert("environment".to_owned(), json!(environment));
    body.insert("store".to_owned(), json!("STRIPE"));
    body.insert("funnel_id".to_owned(), json!(event.funnel.id));
    body.insert("funnel_name".to_owned(), json!(event.funnel.name));
    body.insert("funnel_slug".to_owned(), json!(event.funnel.slug));
    body.insert("session_id".to_owned(), json!(event.session_id));
    body.insert("step_id".to_owned(), json!(event.step_id));
    body.insert("step_type".to_owned(), json!(event.step_type));
    body.insert("step_index".to_owned(), json!(event.step_index));
    body.insert("answer".to_owned(), event.answer.clone());
    body.extend(utm);
    body.extend(ad_context);
    body.extend(event.extra.clone());
    body.insert("subscriber_attributes".to_owned(), json!({}));
    if event.event_type == "purchase"
        && let Some(revenue) = event.revenue_usd
    {
        body.insert("revenue_usd".to_owned(), json!(revenue));
        body.insert("currency".to_owned(), json!("USD"));
    }
    let lower = environment.to_lowercase();
    client
        .execute(
            "insert into events (id, project_id, customer_id, type, environment, app_id, payload, \
             event_timestamp_ms, created_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &id,
                &event.project_id,
                &event.customer_id,
                &delivered,
                &lower,
                &event.funnel.app_id,
                &json!({"api_version": "1.0", "event": Value::Object(body.clone())}),
                &event.now.timestamp_millis(),
                &event.now,
            ],
        )
        .await?;
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id: event.project_id,
            event_id: &id,
            event_type: delivered,
            environment: &lower,
            app_id: event.funnel.app_id.as_deref(),
            now: event.now,
            event: &body,
        },
    )
    .await
}

/// `crypto.randomUUID()`.
fn random_uuid() -> String {
    let bytes = crate::apps::random_bytes().unwrap_or([0x5a; 32]);
    let mut b = [0u8; 16];
    b.copy_from_slice(&bytes[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_parameters_follow_the_typescript_patterns() {
        assert!(utm_key("utm_source"));
        assert!(!utm_key("utm_"));
        assert!(!utm_key("utm_Source"));
        assert!(click_id_ok("IwAR1.abc-_~"));
        assert!(!click_id_ok("a b"));
        assert!(page_url_ok("https://pay.example.com/f/start"));
        assert!(!page_url_ok("https://pay.example.com/f?x=1"));
        assert!(!page_url_ok("ftp://pay.example.com"));
        assert_eq!(delivered("step_viewed"), None);
        assert_eq!(delivered("purchase"), Some("FUNNEL_PURCHASE"));
        let uuid = random_uuid();
        assert_eq!(uuid.len(), 36);
        assert_eq!(&uuid[14..15], "4");
    }
}
