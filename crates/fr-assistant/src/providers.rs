//! Which model answers, and how the canonical request becomes each provider's HTTP body.
//!
//! Ported from `apps/server/src/services/assistant/models.ts` and `ai-gateway.ts` (PRD
//! `prd/ai-assistant/PRD.md` §1). Selection is the same precedence as the TypeScript:
//!
//! 1. `AI_GATEWAY_API_KEY` → the Vercel AI Gateway, `openai/gpt-6-luna` with `medium` reasoning
//!    unless `FULLREVENUE_ASSISTANT_MODEL` names another gateway id (`provider/model`);
//! 2. `ANTHROPIC_API_KEY` → Claude Opus 5.5 (`claude-opus-5-5`);
//! 3. `OPENAI_API_KEY` → GPT-6 Astra (`gpt-6-astra`, `OPENAI_BASE_URL` for a compatible proxy);
//! 4. on Cloud only, the Workers AI binding with `@cf/moonshotai/kimi-k2.6`.
//!
//! Without a model the assistant is hidden and its routes answer 503, exactly like the
//! TypeScript. A bare `FULLREVENUE_ASSISTANT_MODEL` (`claude-opus-5-5`) is not a gateway id; the
//! gateway keeps its default and the caller gets a warning to log, as `gatewayModelId` does.
//!
//! The request bodies are built here, not in the transport, so the same [`ModelRequest`] can be
//! sent over HTTP (gateway, Anthropic, OpenAI) or through the Workers AI binding. No temperature
//! is ever sent: Opus 5.5 rejects it. Tool choice stays automatic.

use std::fmt;

use serde_json::{Map, Value, json};

use crate::history::{ChatMessage, ChatRole};
use crate::tools::ToolSpec;

/// Workers AI's strongest tool-calling model on Cloud (`@cf/moonshotai/kimi-k2.6`).
pub const WORKERS_AI_ASSISTANT_MODEL: &str = "@cf/moonshotai/kimi-k2.6";

/// The self-host Anthropic default.
pub const ANTHROPIC_ASSISTANT_MODEL: &str = "claude-opus-5-5";

/// The self-host OpenAI default.
pub const OPENAI_ASSISTANT_MODEL: &str = "gpt-6-astra";

/// The shared AI Gateway default, the model every AI feature uses.
pub const GATEWAY_ASSISTANT_MODEL: &str = "openai/gpt-6-luna";

/// The gateway provider's label, as the dashboard shows it.
pub const GATEWAY_PROVIDER: &str = "Vercel AI Gateway";

/// The reasoning effort sent to OpenAI reasoning models (PRD: medium).
pub const DEFAULT_AI_REASONING: &str = "medium";

/// Where the Vercel AI Gateway's OpenAI-compatible API lives.
pub const GATEWAY_BASE_URL: &str = "https://ai-gateway.vercel.sh/v1";

/// OpenAI's API.
pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

/// Anthropic's API.
pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1";

/// The Anthropic API version header. Pinned because the request shape (`system` as blocks,
/// `tool_use`/`tool_result`) is the versioned Messages API.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// The provider behind an [`AssistantModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    /// The Vercel AI Gateway, OpenAI-compatible.
    Gateway,
    /// Anthropic's Messages API.
    Anthropic,
    /// An OpenAI-compatible Chat Completions API.
    OpenAi,
    /// Cloudflare Workers AI through the `AI` binding.
    WorkersAi,
}

impl Provider {
    /// The label the dashboard shows (`"Vercel AI Gateway"`, `"Anthropic"`, …).
    pub fn label(self) -> &'static str {
        match self {
            Self::Gateway => GATEWAY_PROVIDER,
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::WorkersAi => "Workers AI",
        }
    }

    /// Whether this provider speaks HTTP (everything except the Workers AI binding).
    pub fn is_http(self) -> bool {
        !matches!(self, Self::WorkersAi)
    }
}

/// An API key that cannot leak through a log line. `Debug` prints `[redacted]`; only
/// [`ApiKey::expose`] returns the value, and only the transport calls it.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The value, for the `Authorization`/`x-api-key` header. Never log the result.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// The model one server will use, with the endpoint and key its transport needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantModel {
    pub provider: Provider,
    /// The provider's model id (`openai/gpt-6-luna`, `claude-opus-5-5`, …).
    pub model: String,
    /// Whether the model reads images. The TypeScript sets this for every provider it supports.
    pub vision: bool,
    /// The reasoning effort for an OpenAI reasoning model; `None` for models that do not reason.
    pub reasoning: Option<String>,
    /// The API base URL, without a trailing slash.
    pub base_url: String,
    /// The API key; `None` only for Workers AI (the binding is the credential).
    pub api_key: Option<ApiKey>,
}

/// The chosen model plus anything worth logging about the choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenModel {
    pub model: AssistantModel,
    /// Non-fatal notes: today, a `FULLREVENUE_ASSISTANT_MODEL` that is not a gateway id.
    pub warnings: Vec<String>,
}

impl ChosenModel {
    fn new(model: AssistantModel) -> Self {
        Self {
            model,
            warnings: Vec::new(),
        }
    }
}

/// Choose the assistant's model from environment variables.
///
/// `lookup` is the environment (a `HashMap` in tests, `worker::Env`/`process.env` in the
/// adapters). `workers_ai` says whether an `AI` binding is available; on self-host it is false.
/// Returns `None` when no provider is configured: the assistant is hidden.
pub fn assistant_model_from_env(
    lookup: impl Fn(&str) -> Option<String>,
    workers_ai: bool,
) -> Option<ChosenModel> {
    let read = |name: &str| {
        lookup(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let requested = read("FULLREVENUE_ASSISTANT_MODEL");

    if let Some(key) = read("AI_GATEWAY_API_KEY") {
        let (model, ignored) = gateway_model_id(requested.as_deref());
        let mut chosen = ChosenModel::new(AssistantModel {
            provider: Provider::Gateway,
            model: model.clone(),
            vision: true,
            reasoning: Some(
                read("FULLREVENUE_AI_REASONING").unwrap_or_else(|| DEFAULT_AI_REASONING.to_owned()),
            ),
            base_url: base_url(read("AI_GATEWAY_BASE_URL"), GATEWAY_BASE_URL),
            api_key: Some(ApiKey::new(key)),
        });
        if let Some(ignored) = ignored {
            chosen.warnings.push(format!(
                "FULLREVENUE_ASSISTANT_MODEL \"{ignored}\" is not an AI Gateway model id (provider/model); using {model}."
            ));
        }
        return Some(chosen);
    }

    if let Some(key) = read("ANTHROPIC_API_KEY") {
        return Some(ChosenModel::new(AssistantModel {
            provider: Provider::Anthropic,
            model: requested.unwrap_or_else(|| ANTHROPIC_ASSISTANT_MODEL.to_owned()),
            vision: true,
            reasoning: None,
            base_url: base_url(read("ANTHROPIC_BASE_URL"), ANTHROPIC_BASE_URL),
            api_key: Some(ApiKey::new(key)),
        }));
    }

    if let Some(key) = read("OPENAI_API_KEY") {
        let model = requested.unwrap_or_else(|| OPENAI_ASSISTANT_MODEL.to_owned());
        let reasoning = is_reasoning_model(&model).then(|| {
            read("FULLREVENUE_AI_REASONING").unwrap_or_else(|| DEFAULT_AI_REASONING.to_owned())
        });
        return Some(ChosenModel::new(AssistantModel {
            provider: Provider::OpenAi,
            model,
            vision: true,
            reasoning,
            base_url: base_url(read("OPENAI_BASE_URL"), OPENAI_BASE_URL),
            api_key: Some(ApiKey::new(key)),
        }));
    }

    if workers_ai {
        return Some(ChosenModel::new(AssistantModel {
            provider: Provider::WorkersAi,
            model: requested.unwrap_or_else(|| WORKERS_AI_ASSISTANT_MODEL.to_owned()),
            vision: true,
            reasoning: None,
            base_url: String::new(),
            api_key: None,
        }));
    }

    None
}

/// The gateway's model id for an override.
///
/// The gateway needs `provider/model`; a bare id left over from a direct provider keeps the
/// default. Returns the id and, when it was ignored, the override so the caller can warn.
pub fn gateway_model_id(override_model: Option<&str>) -> (String, Option<String>) {
    match override_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(model) if model.contains('/') => (model.to_owned(), None),
        Some(model) => (GATEWAY_ASSISTANT_MODEL.to_owned(), Some(model.to_owned())),
        None => (GATEWAY_ASSISTANT_MODEL.to_owned(), None),
    }
}

/// Whether a model reasons, using the TypeScript's rule: `gpt-5` and later, or the o-series,
/// optionally behind an `openai/` prefix.
pub fn is_reasoning_model(model: &str) -> bool {
    let model = model.strip_prefix("openai/").unwrap_or(model);
    if let Some(rest) = model.strip_prefix("gpt-") {
        return rest
            .chars()
            .next()
            .is_some_and(|digit| matches!(digit, '5'..='9'));
    }
    let mut chars = model.chars();
    chars.next() == Some('o') && chars.next().is_some_and(|digit| digit.is_ascii_digit())
}

fn base_url(configured: Option<String>, default: &str) -> String {
    configured
        .unwrap_or_else(|| default.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

/// The provider-independent request the turn loop builds once per model step.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    /// The system prompt ([`crate::prompt::instructions`]).
    pub instructions: String,
    /// The window over the conversation, with tool calls and their results.
    pub messages: Vec<ChatMessage>,
    /// The tools this person may be offered. Write tools still stop for an approval.
    pub tools: Vec<ToolSpec>,
    /// The per-step output budget (16,000 in the TypeScript; reasoning spends from it too).
    pub max_output_tokens: u32,
}

/// A fully shaped outbound HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelHttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ModelHttpRequest {
    fn json(
        url: String,
        headers: Vec<(String, String)>,
        body: &Value,
    ) -> Result<Self, ProviderError> {
        let body = serde_json::to_vec(body)
            .map_err(|error| ProviderError::Serialize(error.to_string()))?;
        Ok(Self { url, headers, body })
    }
}

/// Why a request could not be built. Never contains a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("{provider} needs an API key; none is configured")]
    MissingApiKey { provider: &'static str },
    #[error("Workers AI runs through the AI binding, not an HTTP request")]
    NeedsWorkersAiBinding,
    #[error("the model request could not be serialized: {0}")]
    Serialize(String),
}

/// Build the HTTP request for a provider that speaks HTTP.
///
/// Workers AI has no HTTP form here: [`build_workers_ai_input`] builds the binding's input.
pub fn build_http_request(
    model: &AssistantModel,
    request: &ModelRequest,
) -> Result<ModelHttpRequest, ProviderError> {
    // Workers AI has no HTTP form here: the check comes before the key so a binding model reports
    // the actionable error even though it has no key.
    if model.provider == Provider::WorkersAi {
        return Err(ProviderError::NeedsWorkersAiBinding);
    }
    let key = model.api_key.as_ref().ok_or(ProviderError::MissingApiKey {
        provider: model.provider.label(),
    })?;
    match model.provider {
        Provider::Gateway | Provider::OpenAi => {
            let body = openai_body(model, request);
            ModelHttpRequest::json(
                format!("{}/chat/completions", model.base_url),
                vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("accept".to_owned(), "text/event-stream".to_owned()),
                    (
                        "authorization".to_owned(),
                        format!("Bearer {}", key.expose()),
                    ),
                ],
                &body,
            )
        }
        Provider::Anthropic => {
            let body = anthropic_body(&model.model, request);
            ModelHttpRequest::json(
                format!("{}/messages", model.base_url),
                vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("accept".to_owned(), "text/event-stream".to_owned()),
                    ("anthropic-version".to_owned(), ANTHROPIC_VERSION.to_owned()),
                    ("x-api-key".to_owned(), key.expose().to_owned()),
                ],
                &body,
            )
        }
        Provider::WorkersAi => Err(ProviderError::NeedsWorkersAiBinding),
    }
}

/// The OpenAI-compatible Chat Completions body (the gateway and OpenAI).
pub fn openai_body(model: &AssistantModel, request: &ModelRequest) -> Value {
    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    messages.push(json!({ "role": "system", "content": request.instructions }));
    messages.extend(request.messages.iter().map(openai_message));

    let mut body = Map::new();
    body.insert("model".to_owned(), json!(model.model));
    body.insert("messages".to_owned(), Value::Array(messages));
    body.insert("stream".to_owned(), json!(true));
    body.insert(
        "stream_options".to_owned(),
        json!({ "include_usage": true }),
    );
    body.insert("max_tokens".to_owned(), json!(request.max_output_tokens));
    if !request.tools.is_empty() {
        body.insert("tools".to_owned(), openai_tools(&request.tools));
        body.insert("tool_choice".to_owned(), json!("auto"));
    }
    if let Some(reasoning) = model
        .reasoning
        .as_deref()
        .filter(|_| is_reasoning_model(&model.model))
    {
        body.insert("reasoning_effort".to_owned(), json!(reasoning));
    }
    Value::Object(body)
}

fn openai_message(message: &ChatMessage) -> Value {
    match message.role {
        ChatRole::User if !message.images.is_empty() => {
            let mut content = Vec::new();
            if !message.text.is_empty() {
                content.push(json!({ "type": "text", "text": message.text }));
            }
            for image in &message.images {
                content
                    .push(json!({ "type": "image_url", "image_url": { "url": image.data_url() } }));
            }
            json!({ "role": "user", "content": content })
        }
        ChatRole::User => json!({ "role": "user", "content": message.text }),
        ChatRole::Assistant => {
            if message.tool_calls.is_empty() {
                json!({ "role": "assistant", "content": message.text })
            } else {
                let content = if message.text.is_empty() {
                    Value::Null
                } else {
                    json!(message.text)
                };
                json!({
                    "role": "assistant",
                    "content": content,
                    "tool_calls": message.tool_calls.iter().map(|call| json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": serde_json::to_string(&call.input).unwrap_or_else(|_| "{}".to_owned()),
                        },
                    })).collect::<Vec<_>>(),
                })
            }
        }
        ChatRole::Tool => {
            let mut value = json!({
                "role": "tool",
                "content": message.text,
            });
            if let Some(id) = &message.tool_call_id {
                value["tool_call_id"] = json!(id);
            }
            value
        }
    }
}

fn openai_tools(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    },
                })
            })
            .collect(),
    )
}

/// The Anthropic Messages body.
///
/// Anthropic separates the system prompt and needs `tool_use`/`tool_result` content blocks;
/// tool results belong to a **user** turn. Consecutive same-role turns are merged, which the API
/// would do itself but merging here keeps the request deterministic and testable.
pub fn anthropic_body(model_id: &str, request: &ModelRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    for message in &request.messages {
        let (role, blocks) = anthropic_message(message);
        if blocks.is_empty() {
            continue;
        }
        match messages.last_mut() {
            Some(last) if last["role"] == json!(role) => {
                if let Some(content) = last["content"].as_array_mut() {
                    content.extend(blocks);
                }
            }
            _ => messages.push(json!({ "role": role, "content": blocks })),
        }
    }

    let mut body = Map::new();
    body.insert("model".to_owned(), json!(model_id));
    body.insert(
        "system".to_owned(),
        json!([{ "type": "text", "text": request.instructions }]),
    );
    body.insert("messages".to_owned(), Value::Array(messages));
    body.insert("max_tokens".to_owned(), json!(request.max_output_tokens));
    body.insert("stream".to_owned(), json!(true));
    if !request.tools.is_empty() {
        body.insert(
            "tools".to_owned(),
            Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool.name,
                            "description": tool.description,
                            "input_schema": tool.input_schema,
                        })
                    })
                    .collect(),
            ),
        );
        body.insert("tool_choice".to_owned(), json!({ "type": "auto" }));
    }
    Value::Object(body)
}

fn anthropic_message(message: &ChatMessage) -> (&'static str, Vec<Value>) {
    match message.role {
        ChatRole::User => {
            let mut blocks = Vec::new();
            if !message.text.is_empty() {
                blocks.push(json!({ "type": "text", "text": message.text }));
            }
            for image in &message.images {
                blocks.push(json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": image.media_type,
                        "data": image.data_base64,
                    },
                }));
            }
            ("user", blocks)
        }
        ChatRole::Assistant => {
            let mut blocks = Vec::new();
            if !message.text.is_empty() {
                blocks.push(json!({ "type": "text", "text": message.text }));
            }
            for call in &message.tool_calls {
                blocks.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": call.input,
                }));
            }
            ("assistant", blocks)
        }
        ChatRole::Tool => {
            let Some(id) = &message.tool_call_id else {
                return ("user", Vec::new());
            };
            let mut block = json!({
                "type": "tool_result",
                "tool_use_id": id,
                "content": message.text,
            });
            if message.is_error {
                block["is_error"] = json!(true);
            }
            ("user", vec![block])
        }
    }
}

/// The Workers AI binding's input for a text-generation model.
///
/// Workers AI takes the flat tool shape (`{name, description, parameters}`) rather than OpenAI's
/// `{type: "function", function: …}` wrapper, and its tool messages carry the tool's name instead
/// of a call id. The transport passes this straight to `Ai::run_bytes`, which returns the
/// streaming `ReadableStream` when `stream: true`.
pub fn build_workers_ai_input(request: &ModelRequest) -> Value {
    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    messages.push(json!({ "role": "system", "content": request.instructions }));
    messages.extend(request.messages.iter().map(workers_ai_message));

    let mut body = Map::new();
    body.insert("messages".to_owned(), Value::Array(messages));
    body.insert("stream".to_owned(), json!(true));
    body.insert("max_tokens".to_owned(), json!(request.max_output_tokens));
    if !request.tools.is_empty() {
        body.insert(
            "tools".to_owned(),
            Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.input_schema,
                        })
                    })
                    .collect(),
            ),
        );
    }
    Value::Object(body)
}

fn workers_ai_message(message: &ChatMessage) -> Value {
    match message.role {
        // Workers AI's chat schema takes text only: a screenshot is named instead.
        ChatRole::User if !message.images.is_empty() => {
            let mut text = message.text.clone();
            for image in &message.images {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!(
                    "[The user attached a screenshot ({}); this model cannot read images.]",
                    image.name
                ));
            }
            json!({ "role": "user", "content": text })
        }
        ChatRole::User => json!({ "role": "user", "content": message.text }),
        ChatRole::Assistant if message.tool_calls.is_empty() => {
            json!({ "role": "assistant", "content": message.text })
        }
        ChatRole::Assistant => json!({
            "role": "assistant",
            "content": message.text,
            "tool_calls": message.tool_calls.iter().map(|call| json!({
                "name": call.name,
                "arguments": call.input,
            })).collect::<Vec<_>>(),
        }),
        ChatRole::Tool => {
            let mut value = json!({ "role": "tool", "content": message.text });
            if let Some(name) = &message.tool_name {
                value["name"] = json!(name);
            }
            value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::ChatMessage;
    use crate::tools::ToolCall;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn choose(pairs: &[(&str, &str)], workers_ai: bool) -> ChosenModel {
        let env = env(pairs);
        assistant_model_from_env(|name| env.get(name).cloned(), workers_ai)
            .expect("a model is configured")
    }

    fn request() -> ModelRequest {
        let call = ToolCall::new("call_1", "get-metrics", json!({ "chart": "mrr" }));
        ModelRequest {
            instructions: "You are FullRevenue AI.".to_owned(),
            messages: vec![
                ChatMessage::user("how is MRR?"),
                ChatMessage::assistant("let me look"),
                ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                ChatMessage::tool_result(&call, r#"{"mrr":123}"#),
            ],
            tools: vec![ToolSpec::read(
                "get-metrics",
                "Metrics",
                "Reads the cards",
                json!({ "type": "object", "properties": { "chart": { "type": "string" } } }),
            )],
            max_output_tokens: 16_000,
        }
    }

    /// A screenshot reaches the model as an image: an `image_url` data URL for OpenAI-compatible
    /// APIs, a base64 `image` block for Anthropic, a sentence for Workers AI (text only).
    #[test]
    fn user_images_are_sent_as_images() {
        let mut user = ChatMessage::user("what is wrong here?");
        user.images.push(crate::history::ImagePart {
            media_type: "image/png".to_owned(),
            data_base64: "iVBORw0KGgo=".to_owned(),
            name: "shot.png".to_owned(),
        });
        let request = ModelRequest {
            messages: vec![user.clone()],
            ..request()
        };
        let chosen = choose(&[("OPENAI_API_KEY", "o")], false);
        let body = openai_body(&chosen.model, &request);
        let content = &body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap()["content"];
        assert_eq!(
            content[0],
            json!({ "type": "text", "text": "what is wrong here?" })
        );
        assert_eq!(
            content[1],
            json!({ "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0KGgo=" } })
        );
        let body = anthropic_body("claude-opus-5-5", &request);
        assert_eq!(
            body["messages"][0]["content"][1],
            json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo=" } })
        );
        let text = workers_ai_message(&user)["content"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(text.ends_with(
            "[The user attached a screenshot (shot.png); this model cannot read images.]"
        ));
    }

    #[test]
    fn the_gateway_wins_over_every_provider_and_gets_the_gateway_model() {
        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("ANTHROPIC_API_KEY", "a"),
                ("OPENAI_API_KEY", "o"),
            ],
            true,
        );
        assert_eq!(chosen.model.provider, Provider::Gateway);
        assert_eq!(chosen.model.provider.label(), GATEWAY_PROVIDER);
        assert_eq!(chosen.model.model, "openai/gpt-6-luna");
        assert_eq!(chosen.model.reasoning.as_deref(), Some("medium"));
        assert_eq!(chosen.model.base_url, GATEWAY_BASE_URL);
        assert!(chosen.warnings.is_empty());
    }

    #[test]
    fn self_host_prefers_anthropic_then_openai_and_the_override_applies() {
        let chosen = choose(
            &[("ANTHROPIC_API_KEY", "a"), ("OPENAI_API_KEY", "o")],
            false,
        );
        assert_eq!(chosen.model.provider, Provider::Anthropic);
        assert_eq!(chosen.model.model, "claude-opus-5-5");
        assert_eq!(chosen.model.reasoning, None);

        let chosen = choose(
            &[
                ("OPENAI_API_KEY", "o"),
                ("FULLREVENUE_ASSISTANT_MODEL", "gpt-6.1-sol"),
            ],
            false,
        );
        assert_eq!(chosen.model.provider, Provider::OpenAi);
        assert_eq!(chosen.model.model, "gpt-6.1-sol");
        // GPT-6 is a reasoning model and the OpenAI direct path sends the effort.
        assert_eq!(chosen.model.reasoning.as_deref(), Some("medium"));

        // Whitespace-only keys are absent, like `?.trim()` in the TypeScript.
        assert!(assistant_model_from_env(|_| Some("  ".to_owned()), false).is_none());
    }

    #[test]
    fn a_bare_gateway_override_is_ignored_with_a_warning() {
        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_ASSISTANT_MODEL", "claude-opus-5-5"),
            ],
            false,
        );
        assert_eq!(chosen.model.model, GATEWAY_ASSISTANT_MODEL);
        assert_eq!(chosen.warnings.len(), 1);
        assert!(
            chosen.warnings[0].contains("not an AI Gateway model id"),
            "{chosen:?}"
        );

        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_ASSISTANT_MODEL", "openai/gpt-6-sol"),
            ],
            false,
        );
        assert_eq!(chosen.model.model, "openai/gpt-6-sol");
        assert!(chosen.warnings.is_empty());
    }

    #[test]
    fn reasoning_effort_comes_from_the_environment() {
        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_AI_REASONING", "high"),
            ],
            false,
        );
        assert_eq!(chosen.model.reasoning.as_deref(), Some("high"));
    }

    #[test]
    fn workers_ai_is_the_last_resort_and_needs_no_key() {
        let chosen = choose(&[], true);
        assert_eq!(chosen.model.provider, Provider::WorkersAi);
        assert_eq!(chosen.model.model, WORKERS_AI_ASSISTANT_MODEL);
        assert!(chosen.model.api_key.is_none());
        // With no binding and no key there is no assistant at all.
        assert!(assistant_model_from_env(|_| None, false).is_none());
    }

    #[test]
    fn reasoning_model_detection_matches_the_typescript_regex() {
        for model in [
            "gpt-5",
            "gpt-5.1",
            "gpt-9-mini",
            "gpt-6",
            "o1",
            "o4-mini",
            "openai/gpt-6",
        ] {
            assert!(is_reasoning_model(model), "{model}");
        }
        for model in ["gpt-4.1", "gpt-4o", "claude-opus-5-5", "openai/oops", "o"] {
            assert!(!is_reasoning_model(model), "{model}");
        }
    }

    #[test]
    fn base_urls_are_overridable_without_a_trailing_slash() {
        let chosen = choose(
            &[
                ("OPENAI_API_KEY", "o"),
                ("OPENAI_BASE_URL", "https://openai-proxy.example.com/v1/"),
            ],
            false,
        );
        assert_eq!(chosen.model.base_url, "https://openai-proxy.example.com/v1");
    }

    #[test]
    fn the_api_key_never_appears_in_debug_output() {
        let chosen = choose(&[("OPENAI_API_KEY", "sk-secret-value")], false);
        let debug = format!("{chosen:?}");
        assert!(!debug.contains("sk-secret-value"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");
        assert_eq!(
            chosen.model.api_key.as_ref().unwrap().expose(),
            "sk-secret-value"
        );
    }

    #[test]
    fn the_openai_body_is_openai_compatible_and_has_no_temperature() {
        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_AI_REASONING", "high"),
            ],
            false,
        );
        let http = build_http_request(&chosen.model, &request()).unwrap();
        assert_eq!(http.url, "https://ai-gateway.vercel.sh/v1/chat/completions");
        assert!(
            http.headers
                .iter()
                .any(|(name, value)| name == "authorization" && value == "Bearer g")
        );
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(body["model"], GATEWAY_ASSISTANT_MODEL);
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["max_tokens"], 16_000);
        assert_eq!(body["reasoning_effort"], "high");
        assert!(body.get("temperature").is_none());
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "You are FullRevenue AI.");
        assert_eq!(body["messages"][1]["role"], "user");
        // The assistant's tool call keeps its id and serializes its input as a JSON string.
        let assistant = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "assistant" && message.get("tool_calls").is_some())
            .unwrap();
        assert_eq!(assistant["tool_calls"][0]["id"], "call_1");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            r#"{"chart":"mrr"}"#
        );
        // The tool result is a tool message naming the call.
        let tool = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "tool")
            .unwrap();
        assert_eq!(tool["tool_call_id"], "call_1");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "get-metrics");
    }

    #[test]
    fn the_anthropic_body_uses_blocks_and_merges_tool_results_into_a_user_turn() {
        let chosen = choose(&[("ANTHROPIC_API_KEY", "a")], false);
        let http = build_http_request(&chosen.model, &request()).unwrap();
        assert_eq!(http.url, "https://api.anthropic.com/v1/messages");
        assert!(
            http.headers
                .iter()
                .any(|(name, value)| name == "x-api-key" && value == "a")
        );
        assert!(
            http.headers
                .iter()
                .any(|(name, value)| name == "anthropic-version" && value == ANTHROPIC_VERSION)
        );
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["system"][0]["type"], "text");
        assert_eq!(body["system"][0]["text"], "You are FullRevenue AI.");
        assert!(body.get("temperature").is_none());
        assert_eq!(body["messages"][0]["role"], "user");
        let assistant = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| {
                message["content"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_use"))
            })
            .unwrap();
        assert_eq!(assistant["content"][1]["type"], "tool_use");
        assert_eq!(assistant["content"][1]["id"], "call_1");
        // The tool result is the last user turn, as a tool_result block with is_error omitted.
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"][0]["type"], "tool_result");
        assert_eq!(last["content"][0]["tool_use_id"], "call_1");
        assert!(last["content"][0].get("is_error").is_none());
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["tool_choice"]["type"], "auto");
    }

    #[test]
    fn an_anthropic_error_result_carries_is_error() {
        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        let body = anthropic_body(
            "claude-opus-5-5",
            &ModelRequest {
                messages: vec![
                    ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                    ChatMessage::tool_error(&call, "403 from the API"),
                ],
                ..request()
            },
        );
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["content"][0]["is_error"], true);
        assert_eq!(last["content"][0]["content"], "403 from the API");
    }

    #[test]
    fn the_workers_ai_input_uses_the_flat_tool_shape() {
        let chosen = choose(&[], true);
        assert_eq!(
            build_http_request(&chosen.model, &request()),
            Err(ProviderError::NeedsWorkersAiBinding)
        );
        let input = build_workers_ai_input(&request());
        assert_eq!(input["stream"], true);
        assert_eq!(input["max_tokens"], 16_000);
        assert_eq!(input["messages"][0]["role"], "system");
        assert_eq!(input["tools"][0]["name"], "get-metrics");
        assert_eq!(input["tools"][0]["parameters"]["type"], "object");
        // The assistant's tool call passes arguments as an object, not a JSON string.
        let assistant = input["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message.get("tool_calls").is_some())
            .unwrap();
        assert_eq!(assistant["tool_calls"][0]["name"], "get-metrics");
        assert_eq!(assistant["tool_calls"][0]["arguments"]["chart"], "mrr");
        let tool = input["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "tool")
            .unwrap();
        assert_eq!(tool["name"], "get-metrics");
        assert!(tool.get("tool_call_id").is_none());
    }

    #[test]
    fn a_gateway_model_that_does_not_reason_sends_no_reasoning_effort() {
        let chosen = choose(
            &[
                ("AI_GATEWAY_API_KEY", "g"),
                ("FULLREVENUE_ASSISTANT_MODEL", "anthropic/claude-opus-5-5"),
            ],
            false,
        );
        let body = openai_body(&chosen.model, &request());
        assert!(body.get("reasoning_effort").is_none(), "{body}");
        assert_eq!(body["model"], "anthropic/claude-opus-5-5");
    }

    #[test]
    fn a_request_without_tools_has_no_tools_field_or_tool_choice() {
        let chosen = choose(&[("OPENAI_API_KEY", "o")], false);
        let body = openai_body(
            &chosen.model,
            &ModelRequest {
                tools: Vec::new(),
                ..request()
            },
        );
        assert!(body.get("tools").is_none());
        assert!(body.get("tool_choice").is_none());
        let anthropic = anthropic_body(
            "claude-opus-5-5",
            &ModelRequest {
                tools: Vec::new(),
                ..request()
            },
        );
        assert!(anthropic.get("tools").is_none());
        assert!(anthropic.get("tool_choice").is_none());
    }

    #[test]
    fn an_http_provider_without_a_key_is_a_named_error() {
        let model = AssistantModel {
            provider: Provider::OpenAi,
            model: "gpt-6-astra".to_owned(),
            vision: true,
            reasoning: None,
            base_url: OPENAI_BASE_URL.to_owned(),
            api_key: None,
        };
        let error = build_http_request(&model, &request()).unwrap_err();
        assert_eq!(error, ProviderError::MissingApiKey { provider: "OpenAI" });
        assert!(!error.to_string().contains("key="));
    }
}
