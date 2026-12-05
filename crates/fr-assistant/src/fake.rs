//! A deterministic stand-in for the model and the tools, for local runs and workerd e2e.
//!
//! `FULLREVENUE_ASSISTANT_FAKE=1` makes the Durable Object use [`DemoTransport`] and
//! [`DemoExecutor`] instead of a provider, so the whole flow — question, tool card, approval,
//! tool result, answer — runs in `wrangler dev` with no API key and no network. It is the Rust
//! counterpart of `apps/server/src/services/assistant/fake-model.ts`, kept deliberately smaller:
//! a read question calls `get-metrics`, `grant <x> to <y>` calls `grant-customer-entitlement`,
//! "fail please" returns a provider error, and the step after a tool result summarises it.
//!
//! The transport emits real OpenAI-style SSE chunks, so the production decoder, turn loop and
//! wire encoder are the ones exercised; only the bytes' origin is fake.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::providers::{ApiKey, AssistantModel, ModelRequest, Provider};
use crate::tools::{ToolCall, ToolError, ToolExecutor, ToolSpec};
use crate::transport::{ModelResponse, ModelTransport, TransportError};

/// The model id the fake reports.
pub const DEMO_MODEL: &str = "fake/assistant-model";

/// A model that needs no provider: the fake transport ignores the endpoint.
pub fn demo_model() -> AssistantModel {
    AssistantModel {
        provider: Provider::Gateway,
        model: DEMO_MODEL.to_owned(),
        vision: true,
        reasoning: None,
        base_url: "http://localhost/fake".to_owned(),
        api_key: Some(ApiKey::new("fake")),
    }
}

/// The tools the demo offers. The real 31 tools are a documented gap; this is enough to exercise
/// a read, a customer lookup and a write behind an approval.
pub fn demo_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec::read(
            "get-metrics",
            "Metrics",
            "Reads the project's overview cards.",
            json!({"type": "object", "properties": {}}),
        ),
        ToolSpec::read(
            "get-customer",
            "Customer",
            "Reads one customer by app user id.",
            json!({
                "type": "object",
                "properties": { "customer_id": { "type": "string" } },
                "required": ["customer_id"]
            }),
        ),
        ToolSpec::write(
            "grant-customer-entitlement",
            "Grant entitlement",
            "Grants an entitlement to a customer after approval.",
            json!({
                "type": "object",
                "properties": {
                    "customer_id": { "type": "string" },
                    "entitlement_id": { "type": "string" }
                },
                "required": ["customer_id", "entitlement_id"]
            }),
        ),
    ]
}

/// What the demo's tools return. No secrets, no database.
#[derive(Debug, Default, Clone, Copy)]
pub struct DemoExecutor;

impl ToolExecutor for DemoExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> {
        let call = call.clone();
        async move {
            match call.name.as_str() {
                "get-metrics" => Ok(json!({
                    "mrr": 1234,
                    "active_subscriptions": 56,
                    "active_trials": 7,
                    "revenue": 5230,
                    "note": "demo data: FULLREVENUE_ASSISTANT_FAKE=1"
                })),
                "get-customer" => {
                    let id = call.input["customer_id"].as_str().unwrap_or("unknown");
                    Ok(json!({
                        "object": "customer",
                        "id": id,
                        "entitlements": { "active": [] },
                        "note": "demo data: FULLREVENUE_ASSISTANT_FAKE=1"
                    }))
                }
                "grant-customer-entitlement" => {
                    let id = call.input["customer_id"].as_str().unwrap_or("unknown");
                    let entitlement = call.input["entitlement_id"].as_str().unwrap_or("pro");
                    Ok(json!({
                        "object": "customer",
                        "id": id,
                        "entitlements": {
                            "active": [{ "lookup_key": entitlement, "expires_at": "2026-12-07T00:00:00.000Z" }]
                        },
                        "note": "demo data: FULLREVENUE_ASSISTANT_FAKE=1"
                    }))
                }
                other => Err(ToolError::new(format!(
                    "No demo tool named \"{other}\" is available."
                ))),
            }
        }
    }
}

/// The fake model. One request → one step; the decision is a pure function of the transcript.
#[derive(Debug, Default)]
pub struct DemoTransport;

static CALL_COUNTER: AtomicU64 = AtomicU64::new(1);

impl DemoTransport {
    pub fn new() -> Self {
        Self
    }
}

impl ModelTransport for DemoTransport {
    fn send(
        &self,
        _model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let step = decide(request);
        async move {
            match step {
                DemoStep::ProviderError => Err(TransportError::Status {
                    status: 503,
                    message: r#"{"error":{"message":"The model provider is unavailable (fake)."}}"#
                        .to_owned(),
                }),
                DemoStep::Text(text) => Ok(sse_response(text_chunks(&text))),
                DemoStep::Tool { name, input } => {
                    let id = format!(
                        "call_{}_{}",
                        CALL_COUNTER.fetch_add(1, Ordering::SeqCst),
                        sanitize(&name)
                    );
                    Ok(sse_response(tool_chunks(&name, &id, &input)))
                }
            }
        }
    }
}

enum DemoStep {
    Text(String),
    Tool { name: String, input: Value },
    ProviderError,
}

fn decide(request: &ModelRequest) -> DemoStep {
    // AI growth insights (`services/insights`): the system prompt carries the insights task, and
    // the first user message carries the numbers pack. Answer with the JSON the server checks,
    // built from the pack's own ids and values (the TypeScript's `insightsStep`).
    if request.instructions.contains("this week's growth insights") {
        let prompt = request
            .messages
            .iter()
            .find(|message| message.role == crate::history::ChatRole::User)
            .map(|message| message.text.as_str())
            .unwrap_or_default();
        return DemoStep::Text(fake_insights(prompt));
    }
    let last_user = request
        .messages
        .iter()
        .rev()
        .find(|message| message.role == crate::history::ChatRole::User)
        .map(|message| message.text.clone())
        .unwrap_or_default();
    let last = request.messages.last();

    // A tool just ran: summarise what it returned. This is the step after an approval or a read.
    if let Some(message) = last.filter(|message| message.role == crate::history::ChatRole::Tool) {
        if message.text.contains("execution-denied") {
            return DemoStep::Text("OK, I did not change anything.".to_owned());
        }
        if message.is_error {
            return DemoStep::Text(format!("That did not work: {}", message.text));
        }
        return DemoStep::Text(if message.text.contains("active_subscriptions") {
            "MRR is $1,234 with 56 active subscriptions and 7 trials. (demo data)".to_owned()
        } else if message.text.contains("lookup_key") {
            "Done. The customer has the entitlement for 7 days. (demo data)".to_owned()
        } else {
            format!(
                "Here is what I found: {}",
                message.text.chars().take(400).collect::<String>()
            )
        });
    }

    let lower = last_user.to_lowercase();
    if lower.contains("fail please") {
        return DemoStep::ProviderError;
    }
    let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
    if let Some((entitlement, customer)) = parse_grant(&last_user)
        && offered("grant-customer-entitlement")
    {
        return DemoStep::Tool {
            name: "grant-customer-entitlement".to_owned(),
            input: json!({ "customer_id": customer, "entitlement_id": entitlement }),
        };
    }
    if (lower.contains("mrr")
        || lower.contains("revenue")
        || lower.contains("doing")
        || lower.contains("subscri"))
        && offered("get-metrics")
    {
        return DemoStep::Tool {
            name: "get-metrics".to_owned(),
            input: json!({}),
        };
    }
    if let Some(customer) = parse_customer(&last_user)
        && offered("get-customer")
    {
        return DemoStep::Tool {
            name: "get-customer".to_owned(),
            input: json!({ "customer_id": customer }),
        };
    }
    DemoStep::Text(format!(
        "I'm FullRevenue AI running the demo model. You said: \"{}\". Ask me about MRR or customers.",
        last_user.chars().take(120).collect::<String>()
    ))
}

/// The demo's insights answer (`insightsStep`): quotes the pack's numbers and cites its ids.
fn fake_insights(prompt: &str) -> String {
    let pack = prompt
        .find("```json")
        .and_then(|start| {
            let rest = &prompt[start + "```json".len()..];
            rest.find("```").map(|end| &rest[..end])
        })
        .and_then(|json| serde_json::from_str::<Value>(json.trim()).ok())
        .unwrap_or_else(|| json!({}));
    let items: Vec<&Value> = pack
        .get("items")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    let pick = |id: &str| {
        items
            .iter()
            .find(|item| item["id"] == id && !item["value"].is_null())
            .copied()
    };
    let prefixed = |prefix: &str| {
        items
            .iter()
            .find(|item| {
                !item["value"].is_null()
                    && item["id"].as_str().is_some_and(|id| id.starts_with(prefix))
            })
            .copied()
    };
    let chosen = [
        pick("revenue"),
        pick("trial_conversion"),
        prefixed("campaign_"),
        prefixed("benchmark_"),
        pick("new_customers"),
        pick("mrr"),
        pick("refund_rate"),
    ];
    let mut seen: Vec<String> = Vec::new();
    let mut insights = Vec::new();
    for item in chosen.into_iter().flatten() {
        let id = item["id"].as_str().unwrap_or_default();
        if seen.iter().any(|known| known == id) {
            continue;
        }
        seen.push(id.to_owned());
        let label = item["label"].as_str().unwrap_or(id);
        let unit = item["unit"].as_str().unwrap_or("#");
        let value = item["value"].as_f64();
        let previous = item["previous"].as_f64();
        let window = item["window"].as_str().unwrap_or_default();
        let title: String = format!("{}: {}", shorten_label(label), demo_number(value, unit))
            .chars()
            .take(80)
            .collect();
        let finding = match previous {
            Some(previous) => format!(
                "{label} is {}, against {} ({window}).",
                demo_number(value, unit),
                demo_number(Some(previous), unit)
            ),
            None => format!("{label} is {}.", demo_number(value, unit)),
        };
        let recommendation = if id.starts_with("campaign_") {
            "Move more of next week's ad budget to this campaign and compare its day-30 revenue."
        } else if id == "trial_conversion" {
            "Run an experiment with a 14-day trial against the current one."
        } else {
            "Open the chart, find the day the change started and check what shipped then."
        };
        insights.push(json!({
            "title": title,
            "finding": finding,
            "recommendation": recommendation,
            "metric_ids": [id],
        }));
        if insights.len() == 4 {
            break;
        }
    }
    format!("```json\n{}\n```", json!({ "insights": insights }))
}

/// `label.replace(/\s*\(.*$/, "").replace(/:.*$/, "")` for the insight title.
fn shorten_label(label: &str) -> String {
    let label = label.split('(').next().unwrap_or(label).trim_end();
    label.split(':').next().unwrap_or(label).trim().to_owned()
}

/// `fmt(value, unit)` in the TypeScript: whole dollars, one decimal for %, a plain number.
fn demo_number(value: Option<f64>, unit: &str) -> String {
    let Some(value) = value else {
        return "n/a".to_owned();
    };
    match unit {
        "$" => {
            let rounded = value.round() as i64;
            let sign = if rounded < 0 { "-" } else { "" };
            let digits = rounded.abs().to_string();
            let mut out = String::new();
            for (index, ch) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(ch);
            }
            format!("{sign}${out}")
        }
        "%" => format!("{value:.1}%"),
        _ => {
            if value.fract() == 0.0 {
                format!("{}", value as i64)
            } else {
                format!("{value}")
            }
        }
    }
}

/// "grant pro to alice" / "grant pro for alice" → (`pro`, `alice`).
fn parse_grant(text: &str) -> Option<(String, String)> {
    let lower = text.to_lowercase();
    let start = lower.find("grant ")?;
    let rest = &text[start + "grant ".len()..];
    let mut words = rest.split_whitespace();
    let entitlement = words.next()?.trim_matches(|c: char| !c.is_alphanumeric());
    let rest = rest.trim_start_matches(entitlement);
    let rest_lower = rest.to_lowercase();
    let (marker, at) = match rest_lower.find(" to ") {
        Some(at) => (" to ", at),
        None => (" for ", rest_lower.find(" for ")?),
    };
    let customer = rest[at + marker.len()..]
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| !(c.is_alphanumeric() || "-_.@:".contains(c)));
    (!entitlement.is_empty() && !customer.is_empty())
        .then(|| (entitlement.to_lowercase(), customer.to_owned()))
}

/// "who is alice" / "customer alice" → `alice`.
fn parse_customer(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    for marker in ["who is ", "customer "] {
        if let Some(index) = lower.find(marker) {
            let value = text[index + marker.len()..]
                .split_whitespace()
                .next()?
                .trim_matches(|c: char| !(c.is_alphanumeric() || "-_.@:".contains(c)));
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}

fn sse_response(chunks: Vec<Value>) -> ModelResponse {
    let body: String = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect();
    ModelResponse {
        status: 200,
        body: Box::pin(futures::stream::iter(vec![Ok(body.into_bytes())])),
    }
}

fn usage(prompt: u64, completion: u64) -> Value {
    json!({ "prompt_tokens": prompt, "completion_tokens": completion })
}

fn text_chunks(text: &str) -> Vec<Value> {
    let mut chunks = Vec::new();
    for word in text.split_inclusive(' ') {
        chunks.push(json!({"choices":[{"delta":{"content":word}}]}));
    }
    chunks.push(json!({
        "choices":[{"delta":{},"finish_reason":"stop"}],
        "usage": usage(120, 30)
    }));
    chunks
}

fn tool_chunks(name: &str, id: &str, input: &Value) -> Vec<Value> {
    let arguments = serde_json::to_string(input).unwrap_or_else(|_| "{}".to_owned());
    vec![
        json!({"choices":[{"delta":{"content":"I'll look that up."}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{
            "index":0,
            "id":id,
            "type":"function",
            "function":{"name":name,"arguments":arguments}
        }]},"finish_reason":"tool_calls"}],"usage": usage(100, 20)}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::ChatMessage;
    use crate::providers::ModelRequest;

    fn model_request(messages: Vec<ChatMessage>) -> ModelRequest {
        ModelRequest {
            instructions: "system".to_owned(),
            messages,
            tools: demo_tools(),
            max_output_tokens: 16_000,
        }
    }

    fn body_frames(request: &ModelRequest) -> Vec<Value> {
        use futures::StreamExt;
        let response =
            futures::executor::block_on(DemoTransport::new().send(&demo_model(), request)).unwrap();
        let mut body = response.body;
        let bytes = futures::executor::block_on(body.next()).unwrap().unwrap();
        let body = String::from_utf8(bytes).unwrap();
        body.lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter(|data| *data != "[DONE]")
            .map(|data| serde_json::from_str(data).unwrap())
            .collect()
    }

    /// The answer's text, reassembled from the SSE chunks exactly as the dialect decoder does.
    fn body_text(request: &ModelRequest) -> String {
        body_frames(request)
            .iter()
            .filter_map(|frame| frame["choices"][0]["delta"]["content"].as_str())
            .collect()
    }

    fn body_tool(request: &ModelRequest) -> Option<Value> {
        body_frames(request).into_iter().find_map(|frame| {
            frame["choices"][0]["delta"]["tool_calls"][0]
                .as_object()
                .cloned()
                .map(Value::Object)
        })
    }

    #[test]
    fn a_read_question_calls_get_metrics_then_summarises() {
        let request = model_request(vec![ChatMessage::user("how is MRR?")]);
        let tool = body_tool(&request).expect("the demo calls a tool");
        assert_eq!(tool["function"]["name"], "get-metrics");
        assert_eq!(tool["function"]["arguments"], "{}");

        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        let second = body_text(&model_request(vec![
            ChatMessage::user("how is MRR?"),
            ChatMessage::assistant_tool_calls("", vec![call.clone()]),
            ChatMessage::tool_result(&call, r#"{"mrr":1234,"active_subscriptions":56}"#),
        ]));
        assert!(second.contains("MRR is $1,234"), "{second}");
    }

    #[test]
    fn the_demo_model_answers_the_insights_task_from_the_pack() {
        let pack = json!({
            "project": "Scanner",
            "currency": "USD",
            "items": [
                {"id": "revenue", "label": "Revenue", "unit": "$", "value": 29.98, "previous": 9.99, "change_pct": 200.1, "window": "last 28 days vs the 28 days before", "link": "/projects/proj/charts/revenue"},
                {"id": "trial_conversion", "label": "Trial conversion", "unit": "%", "value": null, "previous": null, "change_pct": null, "window": "trials started 35 to 7 days ago", "link": "/projects/proj/charts/trial_conversion_rate"},
                {"id": "campaign_1", "label": "Campaign \"launch\": revenue per new customer (1 customers, 1 paying, $19.98 to date)", "unit": "$", "value": 19.98, "previous": 13.32, "change_pct": 50.0, "window": "customers first seen in the last 90 days", "link": "/projects/proj/attribution"},
                {"id": "new_customers", "label": "New customers", "unit": "#", "value": 2.0, "previous": 1.0, "change_pct": 100.0, "window": "last 28 days vs the 28 days before", "link": "/projects/proj/charts/customers_new"},
                {"id": "mrr", "label": "MRR", "unit": "$", "value": 4230.0, "previous": 4100.0, "change_pct": 3.2, "window": "today vs 28 days ago", "link": "/projects/proj/charts/mrr"}
            ]
        });
        let request = ModelRequest {
            instructions:
                "You are writing this week's growth insights for the project \"Scanner\"."
                    .to_owned(),
            messages: vec![ChatMessage::user(format!(
                "Weekly growth insights for the week of 2026-09-07. Data pack:\n```json\n{pack}\n```"
            ))],
            tools: Vec::new(),
            max_output_tokens: 16_000,
        };
        let answer = body_text(&request);
        let json = answer
            .trim()
            .strip_prefix("```json")
            .and_then(|rest| rest.strip_suffix("```"))
            .expect("a fenced JSON answer")
            .trim();
        let parsed: Value = serde_json::from_str(json).expect("the demo answers valid JSON");
        let insights = parsed["insights"].as_array().expect("insights");
        assert_eq!(insights.len(), 4, "{parsed}");
        assert_eq!(insights[0]["title"], "Revenue: $30");
        assert_eq!(insights[0]["metric_ids"], json!(["revenue"]));
        assert_eq!(
            insights[0]["finding"],
            "Revenue is $30, against $10 (last 28 days vs the 28 days before)."
        );
        assert_eq!(insights[1]["title"], "Campaign \"launch\": $20");
        assert_eq!(insights[2]["title"], "New customers: 2");
        assert_eq!(insights[3]["title"], "MRR: $4,230");
        // Every cited id exists in the pack (the API drops unknown ids and needs 3 to 5).
        let ids: Vec<&str> = pack["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        for insight in insights {
            for id in insight["metric_ids"].as_array().unwrap() {
                assert!(
                    ids.contains(&id.as_str().unwrap()),
                    "unknown metric id {id}"
                );
            }
        }
    }

    #[test]
    fn a_grant_asks_for_the_write_tool_and_a_result_finishes_it() {
        let request = model_request(vec![ChatMessage::user("grant pro to alice")]);
        let tool = body_tool(&request).expect("the demo calls a tool");
        assert_eq!(tool["function"]["name"], "grant-customer-entitlement");
        let input: Value =
            serde_json::from_str(tool["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(input["customer_id"], "alice");
        assert_eq!(input["entitlement_id"], "pro");

        let call = ToolCall::new(
            "call_1",
            "grant-customer-entitlement",
            json!({"customer_id":"alice","entitlement_id":"pro"}),
        );
        let denied = body_text(&model_request(vec![
            ChatMessage::user("grant pro to alice"),
            ChatMessage::assistant_tool_calls("", vec![call.clone()]),
            ChatMessage::tool_denied(&call, None),
        ]));
        assert!(denied.contains("did not change anything"), "{denied}");
    }

    #[test]
    fn fail_please_is_a_provider_error() {
        let response = futures::executor::block_on(DemoTransport::new().send(
            &demo_model(),
            &model_request(vec![ChatMessage::user("fail please")]),
        ));
        assert!(matches!(
            response,
            Err(TransportError::Status { status: 503, .. })
        ));
    }

    #[test]
    fn the_demo_executor_answers_its_three_tools_and_refuses_others() {
        let executor = DemoExecutor;
        let metrics = futures::executor::block_on(executor.execute(&ToolCall::new(
            "call_1",
            "get-metrics",
            json!({}),
        )))
        .unwrap();
        assert_eq!(metrics["active_subscriptions"], 56);
        let granted = futures::executor::block_on(executor.execute(&ToolCall::new(
            "call_2",
            "grant-customer-entitlement",
            json!({"customer_id":"alice","entitlement_id":"pro"}),
        )))
        .unwrap();
        assert_eq!(granted["entitlements"]["active"][0]["lookup_key"], "pro");
        assert!(
            futures::executor::block_on(executor.execute(&ToolCall::new(
                "call_3",
                "delete-everything",
                json!({})
            )))
            .is_err()
        );
    }

    #[test]
    fn grant_and_customer_parsing_are_bounded() {
        assert_eq!(
            parse_grant("grant pro to alice@example.com"),
            Some(("pro".to_owned(), "alice@example.com".to_owned()))
        );
        assert_eq!(parse_grant("grant it"), None);
        assert_eq!(parse_customer("who is alice?"), Some("alice".to_owned()));
        assert_eq!(parse_customer("hello"), None);
    }
}
