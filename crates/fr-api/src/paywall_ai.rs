//! The language model behind "Generate with AI" for paywalls and funnels
//! (`apps/server/src/services/paywall-ai.ts`). One small interface, four providers, picked in
//! this order:
//! 1. `AI_GATEWAY_API_KEY`: Vercel AI Gateway (`openai/gpt-6-luna`, medium reasoning).
//! 2. `OPENAI_API_KEY`: OpenAI GPT-6 Luna directly, Chat Completions with strict structured
//!    outputs. `OPENAI_BASE_URL` points it at a compatible gateway.
//! 3. The Worker without either key: the Workers AI binding `AI` with Kimi K2.6, forced function
//!    call ([`WorkersAiModel`] over the [`WorkersAiRun`] seam the Worker implements).
//! 4. Self-host without either key: `ANTHROPIC_API_KEY` (forced tool call with the schema as input).
//!
//! The TypeScript reaches the gateway through the AI SDK; this port speaks the gateway's
//! OpenAI-compatible Chat Completions endpoint (`https://ai-gateway.vercel.sh/v1`), the same one
//! the assistant crate uses, with the designer's strict JSON schema as `response_format`.
//!
//! `fr-api` owns no network stack: every provider sends through [`AiHttp`], which the self-hosted
//! binary implements with `reqwest` and the Worker with `fetch` (120-second timeout, full body).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::LazyLock;

use fr_paywalls::designer::{JsonAnswer, JsonFuture, JsonModel, JsonRequest, Usage};
use regex::Regex;
use serde_json::{Value, json};

/// A boxed `Send` future, the shape every outbound seam of the router takes.
pub type AiFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Free-text output cap and how long one provider call may take.
pub const MAX_TOKENS: u32 = 4096;
pub const TIMEOUT_SECONDS: u64 = 120;

pub const GATEWAY_PAYWALL_MODEL: &str = "openai/gpt-6-luna";
pub const OPENAI_PAYWALL_MODEL: &str = "gpt-6-luna";
pub const WORKERS_AI_PAYWALL_MODEL: &str = "@cf/moonshotai/kimi-k2.6";
pub const ANTHROPIC_PAYWALL_MODEL: &str = "claude-sonnet-4-5";
pub const GATEWAY_BASE_URL: &str = "https://ai-gateway.vercel.sh/v1";
pub const GATEWAY_PROVIDER: &str = "Vercel AI Gateway";
/// The gateway's default reasoning effort (`DEFAULT_AI_REASONING`).
pub const DEFAULT_AI_REASONING: &str = "medium";

/// One POST with a JSON body.
#[derive(Clone)]
pub struct AiHttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl fmt::Debug for AiHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Headers carry the provider key: never printed.
        f.debug_struct("AiHttpRequest")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct AiHttpResponse {
    pub status: u16,
    pub body: String,
}

/// The outbound HTTP seam the providers send through (whole body, no truncation).
pub trait AiHttp: Send + Sync {
    fn post(&self, request: AiHttpRequest) -> AiFuture<'_, Result<AiHttpResponse, String>>;
}

/// The Workers AI binding's `run`, as far as the paywall model uses it.
pub trait WorkersAiRun: Send + Sync {
    fn run<'a>(&'a self, model: &'a str, input: Value) -> AiFuture<'a, Result<Value, String>>;
}

/// A paywall model: the designer's JSON calls plus funnels' free-text completion.
pub trait PaywallModel: JsonModel + Send + Sync {
    /// Shown in the dashboard ("Draft from OpenAI · gpt-6-luna").
    fn provider(&self) -> &str;
    fn model(&self) -> &str;
    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> AiFuture<'a, Result<String, String>>;
}

/// Which keyed provider the environment configures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiProviderKind {
    Gateway,
    OpenAi,
    Anthropic,
}

/// A keyed provider from the environment (`paywallModelFromEnv`).
#[derive(Clone)]
pub struct PaywallAiConfig {
    pub kind: AiProviderKind,
    api_key: String,
    pub model: String,
    pub base_url: String,
    /// The reasoning effort; `None` lets the provider's default decide.
    pub reasoning: Option<String>,
}

impl fmt::Debug for PaywallAiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaywallAiConfig")
            .field("kind", &self.kind)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("reasoning", &self.reasoning)
            .finish_non_exhaustive()
    }
}

impl PaywallAiConfig {
    pub fn new(kind: AiProviderKind, api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            kind,
            api_key: api_key.into(),
            model: model.into(),
            base_url: match kind {
                AiProviderKind::Gateway => GATEWAY_BASE_URL.to_owned(),
                AiProviderKind::OpenAi => "https://api.openai.com/v1".to_owned(),
                AiProviderKind::Anthropic => "https://api.anthropic.com/v1".to_owned(),
            },
            reasoning: None,
        }
    }

    pub fn provider(&self) -> &'static str {
        match self.kind {
            AiProviderKind::Gateway => GATEWAY_PROVIDER,
            AiProviderKind::OpenAi => "OpenAI",
            AiProviderKind::Anthropic => "Anthropic",
        }
    }

    /// `paywallModelFromEnv` without the Workers AI branch (the Worker adds it).
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<Self> {
        let read = |name: &str| {
            env(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let override_model =
            read("FULLREVENUE_PAYWALL_MODEL").or_else(|| read("FULLREVENUE_AI_MODEL"));
        let reasoning =
            read("FULLREVENUE_PAYWALL_REASONING").or_else(|| read("FULLREVENUE_AI_REASONING"));
        if let Some(key) = read("AI_GATEWAY_API_KEY") {
            let mut config = Self::new(
                AiProviderKind::Gateway,
                key,
                gateway_model_id(override_model.as_deref()),
            );
            config.reasoning = Some(reasoning.unwrap_or_else(|| DEFAULT_AI_REASONING.to_owned()));
            return Some(config);
        }
        if let Some(key) = read("OPENAI_API_KEY") {
            let mut config = Self::new(
                AiProviderKind::OpenAi,
                key,
                override_model.unwrap_or_else(|| OPENAI_PAYWALL_MODEL.to_owned()),
            );
            if let Some(base) = read("OPENAI_BASE_URL") {
                config.base_url = base.trim_end_matches('/').to_owned();
            }
            config.reasoning = reasoning;
            return Some(config);
        }
        if let Some(key) = read("ANTHROPIC_API_KEY") {
            return Some(Self::new(
                AiProviderKind::Anthropic,
                key,
                override_model.unwrap_or_else(|| ANTHROPIC_PAYWALL_MODEL.to_owned()),
            ));
        }
        None
    }
}

/// `gatewayModelId`: the override when it is a gateway id (`provider/model`), else the default.
pub fn gateway_model_id(override_model: Option<&str>) -> String {
    match override_model.map(str::trim).filter(|o| !o.is_empty()) {
        Some(model) if model.contains('/') => model.to_owned(),
        _ => GATEWAY_PAYWALL_MODEL.to_owned(),
    }
}

static REASONING_MODEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:openai/)?(?:gpt-[5-9]|o\d)").expect("reasoning regex"));

/// Only reasoning models (GPT-5 and later, the o-series) take `reasoning_effort`.
pub fn is_reasoning_model(model: &str) -> bool {
    REASONING_MODEL.is_match(model)
}

// ---- Answers --------------------------------------------------------------------------------

/// The first JSON object in a model's answer (`extractJson` in `paywalls/ai.ts`): code fences,
/// prose around it, trailing commas and a cut-off end are tolerated.
pub fn extract_json(text: &str) -> Option<Value> {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)```(?:json)?\s*(.*?)```").expect("fence"));
    let src = FENCE
        .captures(text)
        .map(|c| c[1].to_owned())
        .unwrap_or_else(|| text.to_owned());
    let start = src.find('{')?;
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, ch) in src[start..].char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return parse_loose(&src[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    // Cut off mid-object (the model hit its token limit): close what is open.
    parse_loose(&close_open(&src[start..]))
}

fn parse_loose(s: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(s) {
        return Some(value);
    }
    static TRAILING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r",\s*([}\]])").expect("trailing comma"));
    let cleaned = TRAILING.replace_all(s, "$1").replace(['“', '”'], "\"");
    serde_json::from_str(&cleaned).ok()
}

fn close_open(s: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    let (mut in_str, mut esc) = (false, false);
    for ch in s.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                stack.pop();
            }
            _ => {}
        }
    }
    let mut out = if in_str {
        format!("{s}\"")
    } else {
        s.to_owned()
    };
    let trimmed = out.trim_end().to_owned();
    if let Some(stripped) = trimmed.strip_suffix(',') {
        out = stripped.to_owned();
    }
    out.extend(stack.iter().rev());
    out
}

/// A JSON answer as text (or an already-parsed object) → the value.
pub fn parse_answer(text: Option<&Value>, who: &str) -> Result<Value, String> {
    match text {
        Some(value) if value.is_object() || value.is_array() => Ok(value.clone()),
        Some(Value::String(text)) if !text.trim().is_empty() => {
            if let Ok(value) = serde_json::from_str(text) {
                return Ok(value);
            }
            extract_json(text).ok_or_else(|| format!("{who} did not answer with JSON."))
        }
        _ => Err(format!("{who} returned no answer.")),
    }
}

fn usage_of(u: Option<&Value>) -> Option<Usage> {
    let u = u?.as_object()?;
    let get = |a: &str, b: &str| {
        u.get(a)
            .or_else(|| u.get(b))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Some(Usage {
        input: get("prompt_tokens", "input_tokens"),
        output: get("completion_tokens", "output_tokens"),
    })
}

/// Chat Completions message `content`, finish reason and refusal (OpenAI-shaped answers).
fn chat_choice(body: &Value) -> (Option<Value>, Option<String>, Option<String>) {
    match body.get("choices").and_then(|c| c.get(0)) {
        Some(choice) => {
            let message = choice.get("message");
            (
                message.and_then(|m| m.get("content")).cloned(),
                choice
                    .get("finish_reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                message
                    .and_then(|m| m.get("refusal"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
        }
        None => (body.get("response").cloned(), None, None),
    }
}

// ---- Keyed providers over HTTP --------------------------------------------------------------

/// The gateway, OpenAI or Anthropic, sending through an [`AiHttp`].
pub struct HttpPaywallModel {
    config: PaywallAiConfig,
    http: Arc<dyn AiHttp>,
}

impl HttpPaywallModel {
    pub fn new(config: PaywallAiConfig, http: Arc<dyn AiHttp>) -> Self {
        Self { config, http }
    }

    /// Whether this model takes `reasoning_effort` and `max_completion_tokens`.
    fn reasons(&self) -> bool {
        match self.config.kind {
            AiProviderKind::Gateway => is_reasoning_model(&self.config.model),
            AiProviderKind::OpenAi => {
                self.config.reasoning.is_some() || is_reasoning_model(&self.config.model)
            }
            AiProviderKind::Anthropic => false,
        }
    }

    fn reasoning(&self) -> String {
        self.config.reasoning.clone().unwrap_or_else(|| {
            if self.config.kind == AiProviderKind::Gateway {
                DEFAULT_AI_REASONING.to_owned()
            } else {
                "low".to_owned()
            }
        })
    }

    fn cap(&self, body: &mut serde_json::Map<String, Value>, n: u32, extra: u32) {
        if self.reasons() {
            body.insert("max_completion_tokens".to_owned(), json!(n + extra));
        } else {
            body.insert("max_tokens".to_owned(), json!(n));
        }
    }

    async fn chat(&self, mut body: serde_json::Map<String, Value>) -> Result<Value, String> {
        body.insert("model".to_owned(), json!(self.config.model));
        let response = self
            .http
            .post(AiHttpRequest {
                url: format!("{}/chat/completions", self.config.base_url),
                headers: vec![
                    (
                        "authorization".to_owned(),
                        format!("Bearer {}", self.config.api_key),
                    ),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                body: Value::Object(body).to_string(),
            })
            .await?;
        let json: Option<Value> = serde_json::from_str(&response.body).ok();
        if !(200..300).contains(&response.status) {
            let who = if self.config.kind == AiProviderKind::Gateway {
                GATEWAY_PROVIDER
            } else {
                "OpenAI"
            };
            let message = json
                .as_ref()
                .and_then(|j| j.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("no message");
            return Err(format!("{who} answered {}: {message}", response.status));
        }
        Ok(json.unwrap_or(Value::Null))
    }

    async fn anthropic(&self, mut body: serde_json::Map<String, Value>) -> Result<Value, String> {
        body.insert("model".to_owned(), json!(self.config.model));
        let response = self
            .http
            .post(AiHttpRequest {
                url: format!("{}/messages", self.config.base_url),
                headers: vec![
                    ("x-api-key".to_owned(), self.config.api_key.clone()),
                    ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                body: Value::Object(body).to_string(),
            })
            .await?;
        let json: Option<Value> = serde_json::from_str(&response.body).ok();
        if !(200..300).contains(&response.status) {
            let message = json
                .as_ref()
                .and_then(|j| j.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("no message");
            return Err(format!("Anthropic answered {}: {message}", response.status));
        }
        Ok(json.unwrap_or(Value::Null))
    }

    fn messages(system: &str, user: &str) -> Value {
        json!([{"role": "system", "content": system}, {"role": "user", "content": user}])
    }

    async fn complete_inner(&self, system: &str, user: &str) -> Result<String, String> {
        let who = self.config.provider();
        match self.config.kind {
            AiProviderKind::Anthropic => {
                let body = self
                    .anthropic(
                        json!({"max_tokens": MAX_TOKENS, "system": system, "messages": [{"role": "user", "content": user}]})
                            .as_object()
                            .cloned()
                            .unwrap_or_default(),
                    )
                    .await?;
                let text: String = body
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                            .filter_map(|c| c.get("text").and_then(Value::as_str))
                            .collect()
                    })
                    .unwrap_or_default();
                if text.is_empty() {
                    return Err("Anthropic returned no answer.".to_owned());
                }
                Ok(text)
            }
            AiProviderKind::OpenAi | AiProviderKind::Gateway => {
                let mut body = serde_json::Map::new();
                body.insert("messages".to_owned(), Self::messages(system, user));
                if self.config.kind == AiProviderKind::OpenAi {
                    self.cap(&mut body, MAX_TOKENS, MAX_TOKENS * 3);
                    body.insert("response_format".to_owned(), json!({"type": "json_object"}));
                } else {
                    // The AI SDK's `generateText` with `maxOutputTokens: MAX_TOKENS * 4`.
                    self.cap(&mut body, MAX_TOKENS * 4, 0);
                    if self.reasons() {
                        body.insert("reasoning_effort".to_owned(), json!(self.reasoning()));
                    }
                }
                let answer = self.chat(body).await?;
                match chat_choice(&answer).0 {
                    Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
                    _ => Err(format!("{who} returned no answer.")),
                }
            }
        }
    }

    async fn json_inner(&self, request: JsonRequest) -> Result<JsonAnswer, String> {
        let who = self.config.provider();
        match self.config.kind {
            AiProviderKind::Anthropic => {
                // A forced tool call: the schema is the tool's input.
                let body = self
                    .anthropic(
                        json!({
                            "max_tokens": request.max_tokens, "system": request.system,
                            "messages": [{"role": "user", "content": request.user}],
                            "tools": [{"name": request.name, "description": "Submit the answer.", "input_schema": request.schema}],
                            "tool_choice": {"type": "tool", "name": request.name},
                        })
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                    )
                    .await?;
                if body.get("stop_reason").and_then(Value::as_str) == Some("max_tokens") {
                    return Err(
                        "Anthropic ran out of output tokens before finishing the paywall."
                            .to_owned(),
                    );
                }
                let input = body
                    .get("content")
                    .and_then(Value::as_array)
                    .and_then(|parts| {
                        parts
                            .iter()
                            .find(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))
                    })
                    .and_then(|c| c.get("input"))
                    .cloned()
                    .ok_or_else(|| "Anthropic returned no answer.".to_owned())?;
                Ok(JsonAnswer {
                    value: input,
                    usage: usage_of(body.get("usage")),
                })
            }
            AiProviderKind::OpenAi | AiProviderKind::Gateway => {
                let mut body = serde_json::Map::new();
                body.insert(
                    "messages".to_owned(),
                    Self::messages(&request.system, &request.user),
                );
                body.insert(
                    "response_format".to_owned(),
                    json!({"type": "json_schema", "json_schema": {"name": request.name, "strict": true, "schema": request.schema}}),
                );
                if self.reasons() {
                    body.insert("reasoning_effort".to_owned(), json!(self.reasoning()));
                }
                // Reasoning tokens count against the cap, so it leaves room for them.
                self.cap(&mut body, request.max_tokens, 16_000);
                let answer = self.chat(body).await?;
                let (content, finish, refusal) = chat_choice(&answer);
                if let Some(refusal) = refusal {
                    return Err(format!("{who} refused: {refusal}"));
                }
                if finish.as_deref() == Some("length") {
                    return Err(format!(
                        "{who} ran out of output tokens before finishing the paywall."
                    ));
                }
                Ok(JsonAnswer {
                    value: parse_answer(content.as_ref(), who)?,
                    usage: usage_of(answer.get("usage")),
                })
            }
        }
    }
}

impl JsonModel for HttpPaywallModel {
    fn json(&self, request: JsonRequest) -> JsonFuture<'_> {
        Box::pin(self.json_inner(request))
    }
}

impl PaywallModel for HttpPaywallModel {
    fn provider(&self) -> &str {
        self.config.provider()
    }

    fn model(&self) -> &str {
        &self.config.model
    }

    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> AiFuture<'a, Result<String, String>> {
        Box::pin(self.complete_inner(system, user))
    }
}

// ---- Workers AI -----------------------------------------------------------------------------

/// Kimi K2.6 on the Workers AI binding.
pub struct WorkersAiModel {
    ai: Arc<dyn WorkersAiRun>,
    model: String,
}

impl WorkersAiModel {
    pub fn new(ai: Arc<dyn WorkersAiRun>, model: Option<String>) -> Self {
        Self {
            ai,
            model: model.unwrap_or_else(|| WORKERS_AI_PAYWALL_MODEL.to_owned()),
        }
    }

    async fn complete_inner(&self, system: &str, user: &str) -> Result<String, String> {
        // Kimi K2.6 thinks by default; funnels' free-text answer needs no long reasoning either.
        let r = self
            .ai
            .run(
                &self.model,
                json!({
                    "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
                    "max_completion_tokens": MAX_TOKENS, "temperature": 0.4, "reasoning_effort": "none",
                }),
            )
            .await?;
        match chat_choice(&r).0 {
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
            Some(value) if value.is_object() => Ok(value.to_string()),
            _ => Err("Workers AI returned no answer.".to_owned()),
        }
    }

    async fn json_inner(&self, request: JsonRequest) -> Result<JsonAnswer, String> {
        // A forced function call with the schema as its parameters: Workers AI's JSON schema mode
        // decodes keys in alphabetical order and loops on enum arrays; function calling does not.
        let r = self
            .ai
            .run(
                &self.model,
                json!({
                    "messages": [{"role": "system", "content": request.system}, {"role": "user", "content": request.user}],
                    "tools": [{"type": "function", "function": {"name": request.name, "description": "Submit the answer.", "parameters": request.schema}}],
                    "tool_choice": {"type": "function", "function": {"name": request.name}},
                    "max_completion_tokens": request.max_tokens, "temperature": 0.6,
                    "reasoning_effort": "none",
                }),
            )
            .await?;
        let args = r
            .pointer("/choices/0/message/tool_calls/0/function/arguments")
            .or_else(|| r.pointer("/tool_calls/0/arguments"))
            .filter(|v| !v.is_null())
            .cloned();
        let (content, finish, _) = chat_choice(&r);
        if finish.as_deref() == Some("length") {
            return Err(
                "Workers AI ran out of output tokens before finishing the paywall.".to_owned(),
            );
        }
        Ok(JsonAnswer {
            value: parse_answer(args.or(content).as_ref(), "Workers AI")?,
            usage: usage_of(r.get("usage")),
        })
    }
}

impl JsonModel for WorkersAiModel {
    fn json(&self, request: JsonRequest) -> JsonFuture<'_> {
        Box::pin(self.json_inner(request))
    }
}

impl PaywallModel for WorkersAiModel {
    fn provider(&self) -> &str {
        "Workers AI"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> AiFuture<'a, Result<String, String>> {
        Box::pin(self.complete_inner(system, user))
    }
}

// ---- Test models ----------------------------------------------------------------------------

type Answerer = dyn Fn(&str, &str, Option<&str>) -> String + Send + Sync;

/// A model that answers every free-text and JSON call from `answer` (tests). Records the calls.
pub struct FakeModel {
    answer: Box<Answerer>,
    pub calls: std::sync::Mutex<Vec<(String, String, Option<String>)>>,
}

impl FakeModel {
    pub fn new(
        answer: impl Fn(&str, &str, Option<&str>) -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            answer: Box::new(answer),
            calls: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// The well-behaved designer of [`fake_designer_answer`].
    pub fn designer() -> Self {
        Self::new(|_, user, name| fake_designer_answer(name, user))
    }

    fn say(&self, system: &str, user: &str, name: Option<&str>) -> String {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((system.to_owned(), user.to_owned(), name.map(str::to_owned)));
        }
        (self.answer)(system, user, name)
    }
}

impl JsonModel for FakeModel {
    fn json(&self, request: JsonRequest) -> JsonFuture<'_> {
        let text = self.say(&request.system, &request.user, Some(&request.name));
        Box::pin(async move {
            Ok(JsonAnswer {
                value: parse_answer(Some(&Value::String(text)), "The fake model")?,
                usage: None,
            })
        })
    }
}

impl PaywallModel for FakeModel {
    fn provider(&self) -> &str {
        "Fake"
    }

    fn model(&self) -> &str {
        "fake-paywall-model"
    }

    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> AiFuture<'a, Result<String, String>> {
        let text = self.say(system, user, None);
        Box::pin(async move { Ok(text) })
    }
}

/// Answers the designer's structured calls like a well-behaved model (`fakeDesignerAnswer`): a
/// brief that keeps the offering's order, then a design titled `AI: <first 60 characters>`.
pub fn fake_designer_answer(name: Option<&str>, user: &str) -> String {
    static PACKAGE_LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)^- (\$?[\w.-]+) ""#).expect("package line"));
    static APP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"App name \(from the form\): (.*)").expect("app"));
    static ASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^Brief: (.*)$").expect("ask"));
    static BRIEF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)What the brief asks for \(read from it, follow it\): (.*)$")
            .expect("brief")
    });
    if name == Some("paywall_brief") {
        let order: Vec<String> = PACKAGE_LINE
            .captures_iter(user)
            .map(|c| c[1].to_owned())
            .filter(|p| !p.to_lowercase().contains("life"))
            .take(2)
            .collect();
        let app = APP
            .captures(user)
            .map(|c| c[1].to_owned())
            .unwrap_or_default();
        return json!({
            "app_name": app, "locale": "en_US", "extra_locales": [], "tone": "calm, friendly",
            "plans": {"order": order, "selected": order.first().cloned().unwrap_or_default(), "trial_packages": [], "trial_days": 0, "missing": []},
            "discount": {"percent": 0, "package_id": "", "limited_time": false}, "benefits": {"count": 0, "named": []},
            "look": {"appearance": "light", "gradient": false, "colors": [], "description": ""}, "sections": [], "facts": [],
        })
        .to_string();
    }
    if name == Some("paywall_translations") {
        return json!({"locales": []}).to_string();
    }
    let ask: String = ASK
        .captures(user)
        .map(|c| c[1].chars().take(60).collect())
        .unwrap_or_else(|| "Go Pro".to_owned());
    let brief: Value = BRIEF
        .captures(user)
        .and_then(|c| serde_json::from_str(&c[1]).ok())
        .unwrap_or_else(|| json!({}));
    let order: Vec<String> = brief
        .pointer("/plans/order")
        .and_then(Value::as_array)
        .map(|o| {
            o.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let app = brief
        .get("app_name")
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
        .map(|a| format!(" with {a}"))
        .unwrap_or_default();
    let items: Vec<Value> = order
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let bare = p.strip_prefix("$rc_").unwrap_or(p).replace('_', " ");
            let mut chars = bare.chars();
            let title = match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            };
            json!({"package_id": p, "title": title, "subtitle": "{{ product.price_per_period }}", "trial_subtitle": "", "badge": if i == 0 && order.len() > 1 { "BEST VALUE" } else { "" }, "trial": false})
        })
        .collect();
    let selected = brief
        .pointer("/plans/selected")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| order.first().cloned())
        .unwrap_or_default();
    json!({
        "name": "AI paywall", "locale": "en_US",
        "theme": {
            "appearance": "light", "background": {"style": "solid", "colors": ["#ffffff"], "angle": 180}, "accent": "#111111", "on_accent": "#ffffff", "text": "#111111",
            "secondary_text": "#52525b", "card": "#f4f4f5", "card_border": "#e4e4e7", "corners": "soft", "dark_mode": "adapt",
        },
        "close_button": "leading", "order": ["hero", "benefits", "plans"],
        "hero": {"art": "icon_glow", "icon": "star", "decoration": "none", "eyebrow": "", "title": format!("AI: {ask}"), "subtitle": format!("Everything you need{app}."), "align": "center"},
        "benefits": {"style": "list", "title": "", "items": [
            {"icon": "check_circle", "title": "Unlimited access", "description": ""}, {"icon": "lock", "title": "No ads", "description": ""}, {"icon": "devices", "title": "On all your devices", "description": ""},
        ]},
        "trial_timeline": null, "social_proof": null, "countdown": null, "comparison": null, "pages": null, "note": null,
        "plans": {"layout": "list", "title": "", "items": items, "selected": selected},
        "footer": {"cta": "Continue", "cta_trial": "", "reassurance": "No commitment, cancel anytime.", "disclosure": "{{ product.price_per_period }}, renews automatically. Cancel anytime.", "disclosure_trial": "", "restore": "Restore purchases"},
        "notes": [],
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use std::sync::Mutex;

    /// One recorded call: the URL, the headers and the JSON body.
    type Call = (String, Vec<(String, String)>, Value);

    /// An [`AiHttp`] that records the request and answers `body` with `status`.
    struct FakeHttp {
        status: u16,
        body: Value,
        calls: Mutex<Vec<Call>>,
    }

    impl FakeHttp {
        fn new(status: u16, body: Value) -> Arc<Self> {
            Arc::new(Self {
                status,
                body,
                calls: Mutex::new(Vec::new()),
            })
        }
        fn last(&self) -> (String, Vec<(String, String)>, Value) {
            self.calls.lock().unwrap().last().cloned().unwrap()
        }
    }

    impl AiHttp for FakeHttp {
        fn post(&self, request: AiHttpRequest) -> AiFuture<'_, Result<AiHttpResponse, String>> {
            self.calls.lock().unwrap().push((
                request.url.clone(),
                request.headers.clone(),
                serde_json::from_str(&request.body).unwrap(),
            ));
            let response = AiHttpResponse {
                status: self.status,
                body: self.body.to_string(),
            };
            Box::pin(async move { Ok(response) })
        }
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        }
    }

    fn schema() -> Value {
        json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"], "additionalProperties": false})
    }

    fn request() -> JsonRequest {
        JsonRequest {
            name: "x".to_owned(),
            system: "s".to_owned(),
            user: "u".to_owned(),
            schema: schema(),
            max_tokens: 100,
        }
    }

    #[test]
    fn picks_the_gateway_then_openai_then_anthropic_else_none() {
        let pick = |pairs: &[(&str, &str)]| {
            PaywallAiConfig::from_env(&env(pairs)).map(|c| (c.provider(), c.model))
        };
        assert_eq!(
            pick(&[("AI_GATEWAY_API_KEY", "g"), ("OPENAI_API_KEY", "o")]),
            Some((GATEWAY_PROVIDER, "openai/gpt-6-luna".to_owned()))
        );
        assert_eq!(
            pick(&[("OPENAI_API_KEY", "o"), ("ANTHROPIC_API_KEY", "a")]),
            Some(("OpenAI", "gpt-6-luna".to_owned()))
        );
        assert_eq!(
            pick(&[("ANTHROPIC_API_KEY", "a")]),
            Some(("Anthropic", "claude-sonnet-4-5".to_owned()))
        );
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn the_model_override_counts_with_the_gateway_only_as_a_gateway_id() {
        let model = |value: &str| {
            PaywallAiConfig::from_env(&env(&[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_PAYWALL_MODEL", value),
            ]))
            .unwrap()
            .model
        };
        assert_eq!(model("openai/gpt-6-sol"), "openai/gpt-6-sol");
        assert_eq!(model("gpt-4.1-mini"), "openai/gpt-6-luna");
    }

    #[test]
    fn the_gateway_authenticates_and_asks_for_the_schema_with_medium_reasoning() {
        let http = FakeHttp::new(
            200,
            json!({"choices": [{"message": {"content": "{\"a\":\"yes\"}"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 12, "completion_tokens": 7}}),
        );
        let config = PaywallAiConfig::from_env(&env(&[("AI_GATEWAY_API_KEY", "gw-key")])).unwrap();
        let model = HttpPaywallModel::new(config, http.clone());
        let answer = block_on(model.json(request())).unwrap();
        assert_eq!(answer.value, json!({"a": "yes"}));
        assert_eq!(
            answer.usage,
            Some(Usage {
                input: 12,
                output: 7
            })
        );
        let (url, headers, body) = http.last();
        assert_eq!(url, "https://ai-gateway.vercel.sh/v1/chat/completions");
        assert!(headers.contains(&("authorization".to_owned(), "Bearer gw-key".to_owned())));
        assert_eq!(body["reasoning_effort"], "medium");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        assert_eq!(body["max_completion_tokens"], 16_100);
    }

    #[test]
    fn openai_direct_strict_schema_reasoning_effort_and_base_url() {
        let http = FakeHttp::new(
            200,
            json!({"choices": [{"message": {"content": "{\"a\":\"b\"}"}, "finish_reason": "stop"}]}),
        );
        let config = PaywallAiConfig::from_env(&env(&[
            ("OPENAI_API_KEY", "sk"),
            ("OPENAI_BASE_URL", "https://proxy.example.com/v1/"),
        ]))
        .unwrap();
        let model = HttpPaywallModel::new(config, http.clone());
        block_on(model.json(request())).unwrap();
        let (url, _, body) = http.last();
        assert_eq!(url, "https://proxy.example.com/v1/chat/completions");
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["max_completion_tokens"], 16_100);
        assert_eq!(body["response_format"]["type"], "json_schema");
    }

    #[test]
    fn openai_older_models_get_max_tokens_and_no_reasoning_effort() {
        let http = FakeHttp::new(
            200,
            json!({"choices": [{"message": {"content": "{}"}, "finish_reason": "stop"}]}),
        );
        let config = PaywallAiConfig::from_env(&env(&[
            ("OPENAI_API_KEY", "sk"),
            ("FULLREVENUE_PAYWALL_MODEL", "gpt-4.1-mini"),
        ]))
        .unwrap();
        let model = HttpPaywallModel::new(config, http.clone());
        block_on(model.json(request())).unwrap();
        let (_, _, body) = http.last();
        assert_eq!(body["max_tokens"], 100);
        assert!(body.get("reasoning_effort").is_none());
        // A cut-off answer and an error status throw.
        let cut = FakeHttp::new(
            200,
            json!({"choices": [{"message": {"content": "{"}, "finish_reason": "length"}]}),
        );
        let config = PaywallAiConfig::from_env(&env(&[("OPENAI_API_KEY", "sk")])).unwrap();
        let error =
            block_on(HttpPaywallModel::new(config.clone(), cut).json(request())).unwrap_err();
        assert!(error.contains("ran out of output tokens"), "{error}");
        let denied = FakeHttp::new(401, json!({"error": {"message": "bad key"}}));
        let error = block_on(HttpPaywallModel::new(config, denied).json(request())).unwrap_err();
        assert_eq!(error, "OpenAI answered 401: bad key");
    }

    #[test]
    fn anthropic_is_a_forced_tool_call_whose_input_is_the_answer() {
        let http = FakeHttp::new(
            200,
            json!({"content": [{"type": "tool_use", "input": {"a": "z"}}], "stop_reason": "tool_use"}),
        );
        let config = PaywallAiConfig::from_env(&env(&[("ANTHROPIC_API_KEY", "ak")])).unwrap();
        let model = HttpPaywallModel::new(config, http.clone());
        let answer = block_on(model.json(request())).unwrap();
        assert_eq!(answer.value, json!({"a": "z"}));
        let (url, headers, body) = http.last();
        assert_eq!(url, "https://api.anthropic.com/v1/messages");
        assert!(headers.contains(&("x-api-key".to_owned(), "ak".to_owned())));
        assert_eq!(body["tool_choice"], json!({"type": "tool", "name": "x"}));
    }

    struct FakeAi(Value, Mutex<Vec<Value>>);

    impl WorkersAiRun for FakeAi {
        fn run<'a>(&'a self, _model: &'a str, input: Value) -> AiFuture<'a, Result<Value, String>> {
            self.1.lock().unwrap().push(input);
            let answer = self.0.clone();
            Box::pin(async move { Ok(answer) })
        }
    }

    #[test]
    fn workers_ai_is_a_forced_function_call_with_arguments_as_text_or_parsed() {
        let text = Arc::new(FakeAi(
            json!({"choices": [{"message": {"tool_calls": [{"function": {"arguments": "{\"a\":\"1\"}"}}]}}]}),
            Mutex::new(Vec::new()),
        ));
        let model = WorkersAiModel::new(text.clone(), None);
        assert_eq!(
            block_on(model.json(request())).unwrap().value,
            json!({"a": "1"})
        );
        let input = text.1.lock().unwrap()[0].clone();
        assert_eq!(input["tool_choice"]["function"]["name"], "x");
        assert_eq!(input["reasoning_effort"], "none");
        let parsed = Arc::new(FakeAi(
            json!({"tool_calls": [{"arguments": {"a": "2"}}]}),
            Mutex::new(Vec::new()),
        ));
        let model = WorkersAiModel::new(parsed, None);
        assert_eq!(
            block_on(model.json(request())).unwrap().value,
            json!({"a": "2"})
        );
        assert_eq!(model.model(), WORKERS_AI_PAYWALL_MODEL);
    }

    #[test]
    fn extract_json_tolerates_fences_prose_trailing_commas_and_a_cut_off_end() {
        assert_eq!(
            extract_json("Sure:\n```json\n{\"a\": 1,}\n```"),
            Some(json!({"a": 1}))
        );
        assert_eq!(extract_json("x {\"a\": [1, 2"), Some(json!({"a": [1, 2]})));
        assert_eq!(extract_json("no json"), None);
    }
}
