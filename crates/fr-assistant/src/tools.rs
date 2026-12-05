//! Tool definitions, the execution seam, and what the model is allowed to see of a result.
//!
//! Ported from `apps/server/src/services/assistant/tools.ts` (the parts that are not a specific
//! tool): the tool specification the provider receives, the write flag that drives approvals, the
//! result compactor (`redactSecrets` + readable times + the 12,000-character cut), and the
//! deterministic approval id placeholder.
//!
//! The 31 real tools are **not** here yet: they call the REST API v2 as the signed-in user and
//! need `fr-api`'s router. The turn loop only needs to know a tool's name and whether it is a
//! write, and to call [`ToolExecutor`], so the tools can be added one by one behind that trait
//! without touching the loop.

use std::fmt;
use std::future::Future;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The longest tool result the model reads, in characters of JSON (`compactResult`'s default).
pub const MAX_TOOL_RESULT_CHARS: usize = 12_000;

/// The longest string kept inside a compacted result before it is cut (`cut` in `tools.ts`).
const MAX_STRING_CHARS: usize = 2_000;

/// How deep `redactSecrets` walks before it says so.
const MAX_REDACTION_DEPTH: usize = 12;

/// One tool offered to the model.
///
/// `input_schema` is the JSON Schema the TypeScript builds from a zod shape; it goes to the
/// provider as `parameters` (OpenAI) or `input_schema` (Anthropic). `write` is `!readOnlyHint` and
/// is what makes the turn stop for an approval card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub title: String,
    pub description: String,
    pub input_schema: Value,
    /// A write changes something and always asks the user first.
    pub write: bool,
}

impl ToolSpec {
    /// A read tool (`readOnlyHint: true`, idempotent).
    pub fn read(
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            description: description.into(),
            input_schema,
            write: false,
        }
    }

    /// A write tool: it stops the turn at an approval card and only runs once approved.
    pub fn write(
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            write: true,
            ..Self::read(name, title, description, input_schema)
        }
    }
}

/// A tool call the model asked for (or the browser approved from the previous turn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    /// The provider's id (`call_...`, `toolu_...`); the id the browser sends back with an
    /// approval and the id the tool result names.
    pub id: String,
    pub name: String,
    /// The parsed JSON input. `{}` when the model sent no arguments.
    pub input: Value,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, input: Value) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            input,
        }
    }
}

/// A tool that failed, in words the model can read and act on.
///
/// The message is important: the TypeScript rethrows the API's own message ("Your role in this
/// project (viewer) does not allow this.") so the model can explain it instead of inventing one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

/// Runs a tool call. The real implementation calls the REST API v2 in-process as the signed-in
/// user; tests use the `ScriptedExecutor` test double.
#[cfg(not(target_arch = "wasm32"))]
pub trait ToolExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> + Send;
}

#[cfg(target_arch = "wasm32")]
pub trait ToolExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>>;
}

/// The deterministic approval id placeholder for one tool call.
///
/// The TypeScript's approval id is random and its signature is an HMAC over
/// (approval id, tool call id, tool name, input), so a browser cannot forge one. Signing and the
/// `ai_tool_runs` claim are remaining work; until then the id is derived from the tool call id so
/// a replayed approval names the same card, and it is restricted to characters that are safe in a
/// JSON attribute. Never treat this value as proof of approval.
pub fn approval_id(tool_call_id: &str) -> String {
    let mut out = String::from("appr_");
    for ch in tool_call_id.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        }
    }
    if out.len() == 5 {
        out.push_str("call");
    }
    out
}

/// What the model (and the tool card) sees of a tool result: secrets hidden, epoch milliseconds
/// turned into ISO dates, and at most `max_chars` of JSON.
pub fn compact_result(value: &Value, max_chars: usize) -> Value {
    let clean = readable_times(&redact_secrets(value));
    let size = |value: &Value| json_len(value);
    if size(&clean) <= max_chars {
        return clean;
    }
    for keep in [50usize, 20, 10, 5, 2] {
        let cut = cut_value(&clean, keep);
        if size(&cut) <= max_chars {
            return cut;
        }
    }
    let preview: String = serde_json::to_string(&clean)
        .unwrap_or_else(|_| "null".to_owned())
        .chars()
        .take(max_chars)
        .collect();
    serde_json::json!({ "truncated": true, "preview": preview })
}

/// Characters of compact JSON, the unit `compactResult` measures in (the TypeScript counts UTF-16
/// code units; counting characters is the same for every string the API returns).
fn json_len(value: &Value) -> usize {
    serde_json::to_string(value)
        .map(|text| text.chars().count())
        .unwrap_or(usize::MAX)
}

/// The recursive cut: long arrays keep their head and say how many were left out; long strings
/// keep 2,000 characters and an ellipsis.
fn cut_value(value: &Value, keep: usize) -> Value {
    match value {
        Value::Array(items) => {
            if items.len() > keep {
                let mut out: Vec<Value> = items
                    .iter()
                    .take(keep)
                    .map(|item| cut_value(item, keep))
                    .collect();
                out.push(serde_json::json!({ "omitted": items.len() - keep }));
                Value::Array(out)
            } else {
                Value::Array(items.iter().map(|item| cut_value(item, keep)).collect())
            }
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), cut_value(value, keep)))
                .collect(),
        ),
        Value::String(text) if text.chars().count() > MAX_STRING_CHARS => {
            let head: String = text.chars().take(MAX_STRING_CHARS).collect();
            Value::String(format!("{head}…"))
        }
        other => other.clone(),
    }
}

/// Removes secret values from a tool result before the model sees it.
///
/// Under a key that names a secret, every value is hidden except booleans, null and
/// `{configured, hint}` style keys; anywhere else, a string that looks like a secret (an API key,
/// a private key, a token in a URL) is hidden too. Ported from `redactSecrets` in `tools.ts`; the
/// patterns are the same, so the Rust and TypeScript assistants hide the same values.
pub fn redact_secrets(value: &Value) -> Value {
    redact(value, 0, false)
}

fn redact(value: &Value, depth: usize, in_secret: bool) -> Value {
    if depth > MAX_REDACTION_DEPTH {
        return Value::String("[too deep]".to_owned());
    }
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact(item, depth + 1, in_secret))
                .collect(),
        ),
        Value::String(text) => {
            let hidden = in_secret
                || secret_value_patterns()
                    .iter()
                    .any(|pattern| pattern.is_match(text));
            if hidden && !text.is_empty() {
                Value::String(HIDDEN.to_owned())
            } else {
                value.clone()
            }
        }
        Value::Number(_) if in_secret => Value::String(HIDDEN.to_owned()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, item) in map {
                if safe_key().is_match(key) {
                    // `configured`, `hint`, `has_token`: kept, and their values are not secret.
                    let value = if item.is_boolean() || item.is_null() {
                        item.clone()
                    } else {
                        redact(item, depth + 1, false)
                    };
                    out.insert(key.clone(), value);
                } else {
                    let secret = in_secret || secret_key().is_match(key);
                    out.insert(key.clone(), redact(item, depth + 1, secret));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Turns epoch-millisecond date fields into ISO 8601 UTC, because models misread raw milliseconds
/// as dates. Only `_at`/`_date` keys (and `date`) in the plausible range are converted.
fn readable_times(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(readable_times).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, item) in map {
                let converted = match item.as_i64() {
                    Some(millis)
                        if is_time_key(key) && (1e12 as i64..1e13 as i64).contains(&millis) =>
                    {
                        match chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis) {
                            Some(date) => Value::String(
                                date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                            ),
                            None => item.clone(),
                        }
                    }
                    _ => readable_times(item),
                };
                out.insert(key.clone(), converted);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn is_time_key(key: &str) -> bool {
    key == "date" || key.ends_with("_at") || key.ends_with("_date")
}

const HIDDEN: &str = "[hidden]";

/// Keys whose value is a secret, from `tools.ts`.
fn secret_key() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)(secret|password|passwd|private[_-]?key|credential|token|api[_-]?key|signing|authorization|shared[_-]?key|service[_-]?account|cookie|session)",
        )
        .expect("the secret key pattern compiles")
    })
}

/// Keys that only say whether a secret is set, or show its last characters: kept.
fn safe_key() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)^(configured|hint|is_set|has_[a-z_]+|[a-z_]+_(configured|set))$")
            .expect("the safe key pattern compiles")
    })
}

/// Values that are secrets whatever their key, from `tools.ts`.
fn secret_value_patterns() -> &'static [Regex] {
    static REGEXES: OnceLock<Vec<Regex>> = OnceLock::new();
    REGEXES.get_or_init(|| {
        [
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"\b(sk|rk)_(live|test)_[A-Za-z0-9]{8,}",
            r"\bsk_[A-Za-z0-9_-]{16,}",
            r"\bwhsec_[A-Za-z0-9]{16,}",
            r"\brdat_[A-Za-z0-9_-]{16,}",
            r"\bsk-(ant-|proj-)?[A-Za-z0-9_-]{20,}",
            r"\bxox[abposr]-[A-Za-z0-9-]{10,}",
            r"\bgh[pousr]_[A-Za-z0-9]{20,}",
            r"\bAKIA[0-9A-Z]{16}\b",
            r"\bAIza[0-9A-Za-z_-]{30,}",
            r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
            r"hooks\.slack\.com/services/[A-Za-z0-9/]+",
            r"://[^/\s:@]+:[^/\s@]+@",
        ]
        .iter()
        .map(|pattern| Regex::new(pattern).expect("a secret value pattern compiles"))
        .collect()
    })
}

/// A test double for [`ToolExecutor`]: answers by tool name, records every call.
///
/// Always available: the Durable Object uses it when `FULLREVENUE_ASSISTANT_FAKE=1`, so the whole
/// flow can be exercised in workerd with no model and no API.
#[derive(Debug, Default)]
pub struct ScriptedExecutor {
    responses: std::sync::Mutex<std::collections::HashMap<String, Result<Value, String>>>,
    calls: std::sync::Mutex<Vec<ToolCall>>,
}

impl ScriptedExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers the named tool with `value`.
    pub fn returns(self, name: impl Into<String>, value: Value) -> Self {
        self.responses
            .lock()
            .expect("the scripted executor lock is not poisoned")
            .insert(name.into(), Ok(value));
        self
    }

    /// Answers the named tool with an error message (the model reads it).
    pub fn fails(self, name: impl Into<String>, message: impl Into<String>) -> Self {
        self.responses
            .lock()
            .expect("the scripted executor lock is not poisoned")
            .insert(name.into(), Err(message.into()));
        self
    }

    /// Every call, in order.
    pub fn calls(&self) -> Vec<ToolCall> {
        self.calls
            .lock()
            .expect("the scripted executor lock is not poisoned")
            .clone()
    }
}

impl ToolExecutor for ScriptedExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> {
        let answer = self
            .responses
            .lock()
            .expect("the scripted executor lock is not poisoned")
            .get(&call.name)
            .cloned();
        self.calls
            .lock()
            .expect("the scripted executor lock is not poisoned")
            .push(call.clone());
        let name = call.name.clone();
        async move {
            match answer {
                Some(Ok(value)) => Ok(value),
                Some(Err(message)) => Err(ToolError::new(message)),
                None => Err(ToolError::new(format!(
                    "No tool named \"{name}\" is available in this conversation."
                ))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_specs_carry_the_write_flag_the_approval_flow_needs() {
        let read = ToolSpec::read(
            "get-metrics",
            "Metrics",
            "Reads cards",
            json!({"type": "object"}),
        );
        assert!(!read.write);
        let write = ToolSpec::write(
            "grant-customer-entitlement",
            "Grant entitlement",
            "Grants",
            json!({"type": "object"}),
        );
        assert!(write.write);
        assert_eq!(write.name, "grant-customer-entitlement");
        // The provider receives the same field names the TypeScript's zod shape becomes.
        let encoded = serde_json::to_value(&write).unwrap();
        assert_eq!(encoded["input_schema"]["type"], "object");
        assert_eq!(encoded["write"], true);
    }

    #[test]
    fn approval_ids_are_deterministic_and_safe() {
        assert_eq!(approval_id("call_abc123"), "appr_call_abc123");
        assert_eq!(approval_id("call_abc123"), approval_id("call_abc123"));
        assert_eq!(approval_id("call/../x y"), "appr_callxy");
        assert_eq!(approval_id(""), "appr_call");
        assert!(approval_id(&"z".repeat(200)).len() <= 64);
    }

    #[test]
    fn secret_keys_and_values_are_hidden() {
        let value = json!({
            "app": {"name": "SuperScan", "api_key": "plain-text", "webhook": {"secret": "s3cr3t"}},
            "store_credentials": {"configured": true, "hint": "…abcd", "key_id": "KEY123"},
            "headers": {"authorization": "Bearer abc"},
            "message": "the key is sk_live_1234567890abcdef, rotate it",
            "url": "https://user:password@example.com/hook",
            "safe_count": 3,
        });
        let clean = redact_secrets(&value);
        assert_eq!(clean["app"]["name"], "SuperScan");
        assert_eq!(clean["app"]["api_key"], HIDDEN);
        assert_eq!(clean["app"]["webhook"]["secret"], HIDDEN);
        // Everything under a secret-named key is hidden except the `{configured, hint}` pair.
        assert_eq!(clean["store_credentials"]["configured"], true);
        assert_eq!(clean["store_credentials"]["hint"], "…abcd");
        assert_eq!(clean["store_credentials"]["key_id"], HIDDEN);
        assert_eq!(clean["headers"]["authorization"], HIDDEN);
        assert_eq!(clean["message"], HIDDEN);
        assert_eq!(clean["url"], HIDDEN);
        assert_eq!(clean["safe_count"], 3);
    }

    #[test]
    fn a_number_under_a_secret_key_is_hidden_but_booleans_survive() {
        let clean = redact_secrets(&json!({"session_id": 42, "has_token": true, "token_count": 3}));
        assert_eq!(clean["session_id"], HIDDEN);
        assert_eq!(clean["has_token"], true);
        // `token_count` is a secret-named key; its number is hidden like the TypeScript does.
        assert_eq!(clean["token_count"], HIDDEN);
    }

    #[test]
    fn deep_values_are_cut_with_a_named_placeholder() {
        let mut value = json!(1);
        for _ in 0..20 {
            value = json!({"a": value});
        }
        let clean = redact_secrets(&value);
        assert!(clean.to_string().contains("[too deep]"), "{clean}");
    }

    #[test]
    fn epoch_millisecond_date_fields_become_iso_dates() {
        let value = json!({
            "expires_at": 1_700_000_000_123i64,
            "purchase_date": 1_700_000_000_000i64,
            "date": 1_700_000_000_000i64,
            "updated": 1_700_000_000_000i64,
            "small": 5,
        });
        let clean = readable_times(&value);
        assert_eq!(clean["expires_at"], "2023-11-14T22:13:20.123Z");
        assert_eq!(clean["purchase_date"], "2023-11-14T22:13:20.000Z");
        assert_eq!(clean["date"], "2023-11-14T22:13:20.000Z");
        // A key that is not a date field keeps its number, even when it looks like a timestamp.
        assert_eq!(clean["updated"], 1_700_000_000_000i64);
        assert_eq!(clean["small"], 5);
    }

    #[test]
    fn a_small_result_is_passed_through_whole() {
        let value = json!({"mrr": 1234, "customers": [1, 2, 3]});
        assert_eq!(compact_result(&value, 12_000), value);
    }

    #[test]
    fn a_large_result_is_cut_and_says_how_many_items_were_left_out() {
        let items: Vec<Value> = (0..100)
            .map(|i| json!({"id": i, "name": "x".repeat(50)}))
            .collect();
        let value = json!({"items": items});
        let compact = compact_result(&value, 500);
        assert!(json_len(&compact) <= 500, "{compact}");
        let array = compact["items"].as_array().unwrap();
        assert!(array.len() < 100);
        assert_eq!(array.last().unwrap()["omitted"], 100 - (array.len() - 1));
    }

    #[test]
    fn a_single_enormous_value_falls_back_to_a_preview() {
        let value = json!({"blob": "é".repeat(20_000)});
        let compact = compact_result(&value, 100);
        assert_eq!(compact["truncated"], true);
        // Like the TypeScript, the fixed `{"truncated":true,"preview":…}` wrapper is not counted;
        // the preview itself stops at the limit, never mid-character.
        assert!(compact["preview"].as_str().unwrap().chars().count() <= 100);
        assert!(!compact["preview"].as_str().unwrap().contains('\u{FFFD}'));
    }

    #[test]
    fn long_strings_inside_a_kept_object_keep_two_thousand_characters() {
        let value = json!({"note": "a".repeat(5_000), "id": 1});
        // 5,000 characters is above the 2,000-character per-string cut and below nothing else:
        // a 3,000-character budget forces the cut rule to run.
        let compact = compact_result(&value, 3_000);
        assert!(compact["note"].as_str().unwrap().ends_with('…'));
        assert_eq!(
            compact["note"].as_str().unwrap().chars().count(),
            MAX_STRING_CHARS + 1
        );
        assert_eq!(compact["id"], 1);
    }
}
