//! Shapes and small helpers for FullRevenue AI, ported from `apps/dashboard/src/pages/ai/data.ts`
//! and `toolCopy.ts`. It also reads the self-host SSE answer stream: the browser gets the same
//! `data: {…}` chunks the React dashboard's `useChat` transport decodes, painted here token by token.

use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AiStatus {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub can_write: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub greeting_name: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Conversation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ConversationList {
    #[serde(default)]
    pub items: Vec<Conversation>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Approval {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub approved: Option<bool>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct LastStream {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Mention {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Mentions {
    #[serde(default)]
    pub items: Vec<Mention>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AiFile {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub media_type: String,
    #[serde(default)]
    pub filename: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StoreKitIntro {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default)]
    pub periods: u32,
    #[serde(default)]
    pub price: Option<f64>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StoreKitProduct {
    #[serde(default, rename = "productId")]
    pub product_id: String,
    #[serde(default, rename = "referenceName")]
    pub reference_name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub duration: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default, rename = "displayName")]
    pub display_name: Option<String>,
    #[serde(default, rename = "introOffer")]
    pub intro_offer: Option<StoreKitIntro>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StoreKitConfig {
    #[serde(default, rename = "formatVersion")]
    pub format_version: Option<u32>,
    #[serde(default)]
    pub storefront: Option<String>,
    #[serde(default)]
    pub products: Vec<StoreKitProduct>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StoreKitFile {
    #[serde(default)]
    pub storekit: StoreKitConfig,
}

#[derive(Clone, Debug, Default)]
pub struct FilePart {
    pub url: String,
    pub media_type: String,
    pub filename: String,
}

#[derive(Clone, Debug, Default)]
pub struct ComposerSubmit {
    pub text: String,
    pub mentions: Vec<Mention>,
    pub files: Vec<FilePart>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct MessagePart {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub input: Option<Value>,
    #[serde(default)]
    pub output: Option<Value>,
    #[serde(default, rename = "errorText")]
    pub error_text: Option<String>,
    #[serde(default)]
    pub approval: Option<Approval>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, rename = "mediaType")]
    pub media_type: Option<String>,
    #[serde(default, rename = "toolCallId")]
    pub tool_call_id: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AiMessage {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub parts: Vec<MessagePart>,
    /// Set locally when Stop ended this answer; never read from the server.
    #[serde(skip)]
    pub stopped: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ConversationDetail {
    #[serde(default)]
    pub messages: Vec<AiMessage>,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub last_stream: Option<LastStream>,
    #[serde(default)]
    pub runtime: Option<String>,
}

pub const EXAMPLES: [&str; 4] = [
    "How is revenue doing this month?",
    "Which offering converts trials best?",
    "Why are webhooks failing?",
    "Summarize churn over the last 90 days",
];

pub fn greeting(name: Option<&str>) -> String {
    let date = js_sys::Date::new_0();
    let hour = date.get_hours();
    let part = if hour < 12 {
        "Morning"
    } else if hour < 18 {
        "Afternoon"
    } else {
        "Evening"
    };
    match name.filter(|name| !name.is_empty()) {
        Some(name) => format!("{part}, {name}"),
        None => format!("Good {}", part.to_lowercase()),
    }
}

pub fn tool_title(name: &str) -> String {
    match name {
        "get-metrics" => "Revenue metrics".to_string(),
        "list-charts" => "Charts".to_string(),
        "get-chart" => "Chart".to_string(),
        "list-customers" => "Find customers".to_string(),
        "get-customer" => "Customer".to_string(),
        "list-events" => "Event history".to_string(),
        "list-transactions" => "Transactions".to_string(),
        "list-apps" => "Apps".to_string(),
        "list-products" => "Products".to_string(),
        "list-entitlements" => "Entitlements".to_string(),
        "list-offerings" => "Offerings".to_string(),
        "list-paywalls" => "Paywalls".to_string(),
        "list-targeting-rules" => "Targeting rules".to_string(),
        "list-audiences" => "Audiences".to_string(),
        "list-experiments" => "Experiments".to_string(),
        "get-experiment-results" => "Experiment results".to_string(),
        "get-project-health" => "Setup health".to_string(),
        "list-webhook-integrations" => "Webhooks".to_string(),
        "list-webhook-deliveries" => "Webhook deliveries".to_string(),
        "list-integrations" => "Integrations".to_string(),
        "get-import-status" => "Import status".to_string(),
        "grant-customer-entitlement" => "Grant entitlement".to_string(),
        "revoke-customer-entitlement" => "Revoke entitlement".to_string(),
        "create-product" => "Create product".to_string(),
        "create-products" => "Create products".to_string(),
        "create-offering" => "Create offering".to_string(),
        "attach-products-to-entitlement" => "Attach products to entitlement".to_string(),
        "attach-products-to-package" => "Attach products to package".to_string(),
        "set-current-offering" => "Set current offering".to_string(),
        "import-storekit-products" => "Import StoreKit products".to_string(),
        "create-experiment" => "Create experiment draft".to_string(),
        "create-targeting-rule" => "Create targeting rule".to_string(),
        "start-experiment" => "Start experiment".to_string(),
        "pause-experiment" => "Pause experiment".to_string(),
        "stop-experiment" => "Stop experiment".to_string(),
        "retry-webhook-delivery" => "Retry webhook delivery".to_string(),
        "replay-failed-webhook-deliveries" => "Replay failed deliveries".to_string(),
        other => {
            let mut chars = other.replace('-', " ").chars().collect::<Vec<_>>();
            if let Some(first) = chars.first_mut() {
                *first = first.to_uppercase().next().unwrap_or(*first);
            }
            chars.into_iter().collect()
        }
    }
}

pub fn tool_is_write(name: &str) -> bool {
    matches!(
        name,
        "grant-customer-entitlement"
            | "revoke-customer-entitlement"
            | "create-product"
            | "create-products"
            | "create-offering"
            | "attach-products-to-entitlement"
            | "attach-products-to-package"
            | "set-current-offering"
            | "import-storekit-products"
            | "create-experiment"
            | "create-targeting-rule"
            | "start-experiment"
            | "pause-experiment"
            | "stop-experiment"
            | "retry-webhook-delivery"
            | "replay-failed-webhook-deliveries"
    )
}

pub fn describe_read(name: &str, input: &Value) -> String {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("");
    match name {
        "get-metrics" => {
            let metric = text("metric");
            if metric.is_empty() {
                "Overview, last 28 days".to_string()
            } else {
                format!(
                    "{}, last {} days",
                    metric.replace('_', " "),
                    input.get("days").and_then(Value::as_u64).unwrap_or(28)
                )
            }
        }
        "get-chart" => {
            let mut parts = vec![text("chart").replace('_', " ")];
            if !text("segment").is_empty() {
                parts.push(format!("by {}", text("segment")));
            }
            if !text("start_date").is_empty() {
                parts.push(format!(
                    "{} to {}",
                    text("start_date"),
                    if text("end_date").is_empty() {
                        "today"
                    } else {
                        text("end_date")
                    }
                ));
            }
            parts.join(" · ")
        }
        "get-customer" => text("customer_id").to_string(),
        "list-customers" => {
            if text("search").is_empty() {
                "Newest customers".to_string()
            } else {
                format!("Search \"{}\"", text("search"))
            }
        }
        "list-events" | "list-transactions" => {
            if text("customer_id").is_empty() {
                "Newest first".to_string()
            } else {
                format!("Customer {}", text("customer_id"))
            }
        }
        _ => String::new(),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

fn at<'a>(input: &'a Value, key: &str) -> &'a Value {
    input.get(key).unwrap_or(&Value::Null)
}

fn many(input: &Value, key: &str) -> usize {
    at(input, key).as_array().map(Vec::len).unwrap_or(0)
}

/// "7d" → "for 7 days"; an ISO date or epoch → "until Nov 8, 2026" (toolCopy.ts `until`).
fn until(value: &Value) -> String {
    if let Value::String(raw) = value {
        let raw = raw.trim();
        let mut digits = String::new();
        let mut unit = None;
        for ch in raw.chars() {
            if ch.is_ascii_digit() && unit.is_none() {
                digits.push(ch);
            } else if ch.is_ascii_alphabetic() && !digits.is_empty() && unit.is_none() {
                unit = Some(ch.to_ascii_lowercase());
            } else {
                unit = None;
                break;
            }
        }
        if let (Ok(number), Some(unit)) = (digits.parse::<u64>(), unit) {
            let (word, plural) = match unit {
                'h' => ("hour", "hours"),
                'd' => ("day", "days"),
                'w' => ("week", "weeks"),
                'm' => ("month", "months"),
                'y' => ("year", "years"),
                _ => ("", ""),
            };
            if !word.is_empty() {
                return format!("for {number} {}", if number == 1 { word } else { plural });
            }
        }
    }
    let ms = match value {
        Value::Number(number) => number
            .as_f64()
            .map(|number| {
                if number < 1e11 {
                    number * 1000.0
                } else {
                    number
                }
            })
            .unwrap_or(f64::NAN),
        Value::String(text) => js_sys::Date::parse(text),
        _ => f64::NAN,
    };
    if !ms.is_finite() {
        return String::new();
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let date = js_sys::Date::new(&JsValue::from_f64(ms));
    let month = date.get_month().min(11) as usize;
    format!(
        "until {} {}, {}",
        MONTHS[month],
        date.get_date(),
        date.get_full_year()
    )
}

/// The question on an approval card (`describeWrite` in `toolCopy.ts`).
pub fn describe_write(name: &str, input: &Value) -> String {
    let s = |key: &str| text(at(input, key));
    let sentence = match name {
        "grant-customer-entitlement" => {
            format!(
                "Grant {} to {} {}",
                s("entitlement_id"),
                s("customer_id"),
                until(at(input, "expires_at"))
            )
        }
        "revoke-customer-entitlement" => {
            format!(
                "Revoke the granted {} from {}",
                s("entitlement_id"),
                s("customer_id")
            )
        }
        "create-product" => format!(
            "Create the {} product {}{}",
            s("type").replace('_', " "),
            s("store_identifier"),
            if s("subscription_duration").is_empty() {
                String::new()
            } else {
                format!(" ({})", s("subscription_duration"))
            }
        ),
        "create-products" => {
            let count = many(input, "products");
            let entitlement = at(input, "entitlement");
            format!(
                "Create {count} product{}{}",
                if count == 1 { "" } else { "s" },
                if entitlement.is_object() {
                    format!(
                        " and attach {} to {}",
                        if count == 1 { "it" } else { "them" },
                        text(entitlement.get("lookup_key").unwrap_or(&Value::Null))
                    )
                } else {
                    String::new()
                }
            )
        }
        "create-offering" => format!(
            "Create the offering {} with {} package{}{}",
            s("lookup_key"),
            many(input, "packages"),
            if many(input, "packages") == 1 {
                ""
            } else {
                "s"
            },
            if at(input, "make_current").as_bool().unwrap_or(false) {
                " and make it current"
            } else {
                ""
            }
        ),
        "attach-products-to-entitlement" => format!(
            "Attach {} product(s) to {}",
            many(input, "product_ids"),
            s("entitlement_id")
        ),
        "attach-products-to-package" => format!(
            "Put {} product(s) in package {}",
            many(input, "product_ids"),
            s("package_id")
        ),
        "set-current-offering" => format!("Make {} the current offering", s("offering_id")),
        "import-storekit-products" => format!(
            "Import {} into app {}",
            if many(input, "product_ids") > 0 {
                format!("{} products", many(input, "product_ids"))
            } else {
                "the StoreKit products".to_string()
            },
            s("app_id")
        ),
        "create-experiment" => {
            let treatments = at(input, "treatment_offerings")
                .as_array()
                .map(|list| list.iter().map(text).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            format!(
                "Save the draft experiment \"{}\": {} against {}. Nobody joins until you start it",
                s("name"),
                s("control_offering"),
                treatments
            )
        }
        "create-targeting-rule" => format!(
            "Create the targeting rule \"{}\" showing {}{}, turned off",
            s("name"),
            s("offering"),
            if s("audience_id").is_empty() {
                " to everyone".to_string()
            } else {
                format!(" to audience {}", s("audience_id"))
            }
        ),
        "stop-experiment" => format!("Stop experiment {} for good", s("experiment_id")),
        "start-experiment" => format!("Start experiment {}", s("experiment_id")),
        "pause-experiment" => format!("Pause experiment {}", s("experiment_id")),
        "retry-webhook-delivery" => format!("Send webhook delivery {} again", s("delivery_id")),
        "replay-failed-webhook-deliveries" => format!(
            "Send every failed delivery of webhook {} from the last {} days again",
            s("webhook_id"),
            {
                let days = text(at(input, "days"));
                if days.is_empty() {
                    "7".to_string()
                } else {
                    days
                }
            }
        ),
        _ => format!("Run {}", tool_title(name)),
    };
    sentence.trim().to_string()
}

/// The badge words for a tool part's state (ai-elements `tool.tsx`).
pub fn tool_status_label(state: &str) -> &'static str {
    match state {
        "approval-requested" => "Awaiting Approval",
        "approval-responded" => "Responded",
        "input-available" => "Running",
        "input-streaming" => "Pending",
        "output-available" => "Completed",
        "output-denied" => "Denied",
        "output-error" => "Error",
        _ => "Pending",
    }
}

/// A non-2xx answer or a dropped stream from `/ai/conversations/{id}/chat` or `/stream`.
#[derive(Clone, Debug)]
pub struct StreamFailure {
    pub status: u16,
    pub message: String,
}

fn js_error(error: JsValue) -> String {
    if let Some(text) = error.as_string() {
        return text;
    }
    if let Some(error) = error.dyn_ref::<js_sys::Error>() {
        return String::from(error.message());
    }
    "The answer stream stopped.".to_string()
}

fn failure(status: u16, message: impl Into<String>) -> StreamFailure {
    StreamFailure {
        status,
        message: message.into(),
    }
}

async fn open(
    method: &str,
    path: &str,
    body: Option<&Value>,
    signal: &web_sys::AbortSignal,
) -> Result<Option<gloo_net::http::Response>, StreamFailure> {
    let builder = match method {
        "POST" => gloo_net::http::Request::post(path),
        _ => gloo_net::http::Request::get(path),
    }
    .credentials(web_sys::RequestCredentials::SameOrigin)
    .abort_signal(Some(signal));
    let builder = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(body.to_string())
            .map_err(|error| failure(0, error.to_string()))?,
        None => builder
            .build()
            .map_err(|error| failure(0, error.to_string()))?,
    };
    let response = builder
        .send()
        .await
        .map_err(|error| failure(0, error.to_string()))?;
    let status = response.status();
    if status == 204 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        let text = response.text().await.unwrap_or_default();
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("The assistant could not answer ({status})."));
        return Err(failure(status, message));
    }
    Ok(Some(response))
}

/// `POST …/chat`: the SSE answer, checked for an error status before the body is read.
pub async fn chat_request(
    path: &str,
    body: &Value,
    signal: &web_sys::AbortSignal,
) -> Result<Option<gloo_net::http::Response>, StreamFailure> {
    open("POST", path, Some(body), signal).await
}

/// `GET …/stream`: resumes an answer that was already being written (204 when none).
pub async fn resume_request(
    path: &str,
    signal: &web_sys::AbortSignal,
) -> Result<Option<gloo_net::http::Response>, StreamFailure> {
    open("GET", path, None, signal).await
}

/// Reads `data:` events until the body closes. `on_data` receives each chunk as JSON; `[DONE]` and
/// comment lines are skipped. Aborting `signal` ends the read quietly.
pub async fn read_stream(
    response: gloo_net::http::Response,
    signal: &web_sys::AbortSignal,
    on_data: &mut dyn FnMut(Value),
) -> Result<(), StreamFailure> {
    let Some(stream) = response.body() else {
        return Ok(());
    };
    let reader: web_sys::ReadableStreamDefaultReader = stream
        .get_reader()
        .dyn_into()
        .map_err(|_| failure(0, "The answer stream could not be read."))?;
    let decoder = web_sys::TextDecoder::new().map_err(|error| failure(0, js_error(error)))?;
    let options = web_sys::TextDecodeOptions::new();
    options.set_stream(true);
    let mut buffer = String::new();
    loop {
        if signal.aborted() {
            return Ok(());
        }
        let value = match JsFuture::from(reader.read()).await {
            Ok(value) => value,
            Err(error) => {
                if signal.aborted() {
                    return Ok(());
                }
                return Err(failure(0, js_error(error)));
            }
        };
        let done = js_sys::Reflect::get(&value, &JsValue::from_str("done"))
            .ok()
            .and_then(|value| value.as_bool())
            .unwrap_or(true);
        if done {
            break;
        }
        let chunk = js_sys::Reflect::get(&value, &JsValue::from_str("value"))
            .map_err(|error| failure(0, js_error(error)))?;
        let bytes: js_sys::Uint8Array = chunk
            .dyn_into()
            .map_err(|_| failure(0, "The answer stream sent an unknown chunk."))?;
        let text = decoder
            .decode_with_u8_array_and_options(&bytes.to_vec(), &options)
            .map_err(|error| failure(0, js_error(error)))?;
        buffer.push_str(&text);
        drain_lines(&mut buffer, on_data);
    }
    buffer.push_str(&decoder.decode().unwrap_or_default());
    drain_lines(&mut buffer, on_data);
    handle_line(buffer.trim_end_matches(['\r', '\n']), on_data);
    Ok(())
}

fn drain_lines(buffer: &mut String, on_data: &mut dyn FnMut(Value)) {
    while let Some(position) = buffer.find('\n') {
        let line: String = buffer.drain(..=position).collect();
        handle_line(line.trim_end_matches(['\r', '\n']), on_data);
    }
}

fn handle_line(line: &str, on_data: &mut dyn FnMut(Value)) {
    let Some(rest) = line.strip_prefix("data:") else {
        return;
    };
    let payload = rest.trim_start();
    if payload.is_empty() || payload == "[DONE]" {
        return;
    }
    if let Ok(value) = serde_json::from_str::<Value>(payload) {
        on_data(value);
    }
}
