//! FullRevenue AI on a self-hosted server: conversations, the stored transcript, the SSE runtime,
//! attachments, `@` mentions and the project's AI setting.
//!
//! Ported from `apps/server/src/routes/v2/assistant.ts`, `services/assistant/store.ts`,
//! `services/assistant/agent.ts` and `services/assistant/limits.ts`, on top of the Rust turn loop
//! in `fr-assistant`:
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /v2/projects/{id}/ai` | model, runtime, access, role, greeting, tools, today's usage, caps |
//! | `POST …/ai/settings` | `{access}` (admins) |
//! | `GET/POST …/ai/conversations` | the signed-in person's conversations; create |
//! | `GET/POST/DELETE …/ai/conversations/{cid}` | with messages / rename / delete |
//! | `POST …/ai/conversations/{cid}/chat` | the turn as an AI SDK UI message stream (SSE) |
//! | `GET …/ai/conversations/{cid}/stream` | resume the answer being written (204 when none) |
//! | `POST …/ai/conversations/{cid}/stop` | stop the answer |
//! | `POST …/ai/conversations/{cid}/approve` | answer approval cards (the Durable Object's `/approve`) |
//! | `GET …/ai/mentions?q=` | customers, offerings and charts for `@` |
//! | `POST …/ai/files?name=` / `GET …/ai/files/{fid}` | uploads and reads |
//!
//! Conversations belong to one person; another member's conversation answers 404, exactly like the
//! TypeScript. Secret API keys can read the status and change the setting, nothing else.
//!
//! # Runtime
//!
//! The chat handler drives [`fr_assistant::run_turn`] against the state's
//! [`fr_assistant::AssistantRuntime`] and converts every [`TurnEvent`] into the AI SDK UI chunks
//! ([`fr_assistant::wire`]), storing the same chunks in `ai_stream_chunks` as it goes so a reload
//! resumes mid-answer. The tool executor is either injected (tests and the fake demo) or an HTTP
//! client against this server with the signed-in person's session cookie (the TypeScript's
//! in-process dispatch is not ported; the requests are the same REST API calls).
//!
//! # Known gaps versus the TypeScript (also in `prd/rust-migration/GAPS.md`)
//!
//! - images attached to a message are described to the model by filename, not sent as data URLs
//!   (the Rust model transcript is text-only);
//! - `@` mentions reach the model as ids and labels, not as loaded tool context;
//! - the `/stream` tail follows the writing process and otherwise returns the stored chunks once
//!   (the TypeScript polls Postgres every 200 ms from any process);
//! - the AI growth insights and first-sale card routes are not in this module.

// A Worker serves the chat from the conversation's Durable Object (see `chat_answer`); the
// self-host turn loop and its helpers are `not(wasm32)`, so the wasm build silences their dead code.
#![cfg_attr(
    target_arch = "wasm32",
    allow(dead_code, unused_imports, unused_variables)
)]

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use serde_json::{Map, Value, json};

use super::insights::{Generation, week_of};
use crate::AppState;
use crate::v2::{self, Principal, V2Error};
use fr_assistant::access::{AiAccess, allowed_tools, assistant_scope};
use fr_assistant::caps::AssistantCaps;
use fr_assistant::parts::{
    AttachmentText, apply_approvals, apply_events_to_message, assistant_message_from_events,
    file_id_in_url,
};
use fr_assistant::prompt::{PromptContext, first_name, instructions};
use fr_assistant::tools::{ToolCall, ToolSpec};
use fr_assistant::turn::{
    Approval, ApprovalDecision, TurnContext, TurnInput, TurnOutcome, TurnStatus, run_turn,
};
use fr_assistant::wire::{DONE_FRAME, SSE_HEADERS, TurnEvent, UiChunk};
use fr_db::Executor;

/// The AI SDK's image types and their leading bytes.
const IMAGE_TYPES: [(&str, &[u8]); 4] = [
    ("image/png", &[0x89, 0x50, 0x4e, 0x47]),
    ("image/jpeg", &[0xff, 0xd8, 0xff]),
    ("image/gif", &[0x47, 0x49, 0x46, 0x38]),
    ("image/webp", b"RIFF"),
];
const MAX_IMAGE: usize = 5 * 1024 * 1024;
const MAX_STOREKIT: usize = 1024 * 1024;
const MAX_FILES_PER_MESSAGE: usize = 4;
/// Stored chunks per answer (after merging text deltas); a longer answer ends with an error.
const MAX_STREAM_CHUNKS: usize = 20_000;
/// Uploads per person per hour (images are kept in the database).
const UPLOADS_PER_HOUR: i64 = 60;

/// The project's AI endpoints.
pub(crate) fn routes() -> Router<AppState> {
    const A: &str = "/v2/projects/{project_id}/ai";
    Router::new()
        .route(A, get(status))
        .route(&format!("{A}/settings"), post(settings))
        .route(
            &format!("{A}/conversations"),
            get(list_conversations).post(create_conversation),
        )
        .route(
            &format!("{A}/conversations/{{conversation_id}}"),
            get(conversation).post(rename).delete(delete),
        )
        .route(
            &format!("{A}/conversations/{{conversation_id}}/chat"),
            post(chat),
        )
        .route(
            &format!("{A}/conversations/{{conversation_id}}/approve"),
            post(approve),
        )
        .route(
            &format!("{A}/conversations/{{conversation_id}}/stream"),
            get(stream),
        )
        .route(
            &format!("{A}/conversations/{{conversation_id}}/stop"),
            post(stop),
        )
        .route(&format!("{A}/mentions"), get(mentions))
        .route(&format!("{A}/files"), post(upload))
        .route(&format!("{A}/files/{{file_id}}"), get(download))
        .route(&format!("{A}/storekit"), post(storekit))
        .route(&format!("{A}/first_sale"), get(first_sale))
        .route(&format!("{A}/first_sale/dismiss"), post(first_sale_dismiss))
        .route(&format!("{A}/insights"), get(insights))
        .route(&format!("{A}/insights/refresh"), post(insights_refresh))
}

// ---- Shared -----------------------------------------------------------------------------------

fn now(state: &AppState) -> DateTime<Utc> {
    v2::request_now(state)
}

async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    scope: Option<&str>,
) -> Result<(fr_db::Client, Principal), V2Error> {
    let client = v2::database(state).await?;
    let principal = v2::principal(&client, state, headers, project_id, now(state)).await?;
    if let Some(scope) = scope {
        v2::require_scope(&principal, scope)?;
    }
    Ok((client, principal))
}

/// `user(c)`: conversations belong to a signed-in person; a secret key is a 403.
fn require_user(principal: &Principal) -> Result<(&str, &str), V2Error> {
    match principal {
        Principal::User { user_id, role, .. } => Ok((user_id.as_str(), role.as_str())),
        Principal::Key { .. } => Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "FullRevenue AI conversations belong to a signed-in user. Secret API keys cannot use them.",
        )),
    }
}

fn require_conversation_user(principal: &Principal) -> Result<(), V2Error> {
    require_user(principal).map(|_| ())
}

/// `model()`: without a configured model the conversation routes answer 503 with the setup hint.
fn require_runtime(state: &AppState) -> Result<&fr_assistant::AssistantRuntime, V2Error> {
    state.assistant_runtime().ok_or_else(|| {
        V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "FullRevenue AI is not set up on this server. Set AI_GATEWAY_API_KEY, ANTHROPIC_API_KEY \
             or OPENAI_API_KEY and restart (prd/ai-assistant/PRD.md).",
        )
    })
}

fn conversation_shape(row: &fr_db::assistant::Conversation) -> Value {
    json!({
        "object": "ai_conversation",
        "id": row.id,
        "title": row.title,
        "runtime": row.runtime,
        "created_at": row.created_at.timestamp_millis(),
        "updated_at": row.updated_at.timestamp_millis(),
    })
}

fn new_id(prefix: &str, len: usize) -> Result<String, V2Error> {
    Ok(fr_core::ids::new_id(
        prefix,
        len,
        &crate::apps::random_bytes()?,
    ))
}

// ---- Status and settings ----------------------------------------------------------------------

async fn status(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match status_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn status_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let access = fr_db::assistant::project_ai_access(&client, project_id)
        .await?
        .unwrap_or_else(|| "read_write".to_owned());
    let (role, is_user, user_id) = match &principal {
        Principal::User { user_id, role, .. } => (role.clone(), true, Some(user_id.clone())),
        Principal::Key { .. } => ("api_key".to_owned(), false, None),
    };
    let scope = assistant_scope(
        AiAccess::from_db(&access),
        if is_user { &role } else { "admin" },
    );
    let runtime = state.assistant_runtime();
    let mut greeting: Option<String> = None;
    let mut usage: Value = Value::Null;
    if let Some(user_id) = user_id {
        if let Some(profile) = fr_db::assistant::user_profile(&client, &user_id).await? {
            greeting = Some(first_name(profile.0.as_deref(), &profile.1));
        }
        usage = usage_json(
            &fr_db::assistant::usage_today(
                &client,
                &user_id,
                project_id,
                &fr_assistant::caps::day_of(now(state)),
            )
            .await?,
        );
    }
    let caps = runtime.map(|runtime| runtime.caps).unwrap_or_default();
    let provider = runtime.map(|runtime| runtime.status().0);
    let model = runtime.map(|runtime| runtime.status().1);
    let configured = runtime.is_some();
    Ok(json!({
        "object": "ai_status",
        "configured": configured,
        "available": configured && scope.can_read,
        "provider": provider,
        "model": model,
        "runtime": "sse",
        "access": scope.access.as_str(),
        "role": role,
        "can_read": configured && scope.can_read,
        "can_write": configured && scope.can_write,
        "reason": if !configured { Some("No model is configured on this server.") } else { scope.reason },
        "greeting_name": greeting,
        "tools": runtime.map(|runtime| tool_names(runtime, scope)).unwrap_or_default(),
        "usage": usage,
        "caps": serde_json::to_value(caps).unwrap_or(Value::Null),
    }))
}

fn usage_json(usage: &fr_db::assistant::UsageToday) -> Value {
    let one = |count: &fr_db::assistant::UsageCount| json!({ "turns": count.turns, "tokens": count.tokens });
    json!({ "user": one(&usage.user), "project": one(&usage.project), "server": one(&usage.server) })
}

fn tool_names(
    runtime: &fr_assistant::AssistantRuntime,
    scope: fr_assistant::AssistantScope,
) -> Vec<Value> {
    allowed_tools(&runtime.tools, scope)
        .into_iter()
        .map(|tool| json!({ "name": tool.name, "title": tool.title, "write": tool.write }))
        .collect()
}

async fn settings(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match settings_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn settings_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    match &principal {
        Principal::User { role, .. } => {
            if role != "admin" {
                return Err(V2Error::new(
                    StatusCode::FORBIDDEN,
                    "authorization_error",
                    "Only project admins can change what FullRevenue AI may do.",
                ));
            }
        }
        Principal::Key { .. } => {
            v2::require_scope(&principal, "project_configuration:projects:read_write")?;
        }
    }
    let body = v2::read_json(body)?;
    let access = body.get("access").and_then(Value::as_str).ok_or_else(|| {
        v2::zod_issue(
            "access",
            "Invalid input: expected \"read_write\" | \"read_only\" | \"disabled\"",
        )
    })?;
    if !matches!(access, "read_write" | "read_only" | "disabled") {
        return Err(v2::zod_issue(
            "access",
            "Invalid option: expected one of \"read_write\"|\"read_only\"|\"disabled\"",
        ));
    }
    fr_db::assistant::set_project_ai_access(&client, project_id, access).await?;
    Ok(json!({ "object": "ai_settings", "access": access }))
}

// ---- Conversations ----------------------------------------------------------------------------

async fn list_conversations(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match list_conversations_answer(&state, &project_id, &query, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_conversations_answer(
    state: &AppState,
    project_id: &str,
    query: &[(String, String)],
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let q = v2::first(query, "q");
    let rows = fr_db::assistant::list_conversations(&client, project_id, user_id, q, 100).await?;
    Ok(json!({
        "object": "list",
        "items": rows.iter().map(conversation_shape).collect::<Vec<_>>(),
        "next_page": null,
        "url": uri.path(),
    }))
}

async fn create_conversation(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_conversation_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_conversation_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    require_runtime(state)?;
    let body = v2::read_json(body)?;
    let title = match body.get("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(title)) => {
            if v2::utf16_len(title) > 200 {
                return Err(v2::zod_issue(
                    "title",
                    "Too big: expected string to have <=200 characters",
                ));
            }
            Some(fr_assistant::title_from(title))
        }
        Some(other) => {
            return Err(v2::zod_issue(
                "title",
                format!(
                    "Invalid input: expected string, received {}",
                    v2::zod_type(other)
                ),
            ));
        }
    };
    let id = new_id("aic", 16)?;
    let row = fr_db::assistant::create_conversation(
        &client,
        &id,
        project_id,
        user_id,
        title.as_deref(),
        "postgres",
        now(state),
    )
    .await?;
    Ok(conversation_shape(&row))
}

/// The conversation this person owns in this project, or `Conversation not found.`
async fn owned_conversation(
    client: &fr_db::Client,
    project_id: &str,
    user_id: &str,
    conversation_id: &str,
) -> Result<fr_db::assistant::Conversation, V2Error> {
    fr_db::assistant::find_conversation(client, conversation_id, project_id, user_id)
        .await?
        .ok_or_else(|| v2::not_found("Conversation"))
}

async fn conversation(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match conversation_answer(&state, &project_id, &conversation_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn conversation_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    let (messages, streaming, last) = if row.runtime == "postgres" {
        let messages = fr_db::assistant::load_messages(&client, &row.id).await?;
        let active = fr_db::assistant::active_stream(&client, &row.id, now(state)).await?;
        let last = fr_db::assistant::last_stream(&client, &row.id).await?;
        (messages, active.is_some(), last)
    } else {
        (Vec::new(), false, None)
    };
    let mut body = conversation_shape(&row);
    body["messages"] = Value::Array(messages);
    body["streaming"] = json!(streaming);
    body["last_stream"] = if streaming {
        Value::Null
    } else {
        last.map(|(status, error)| json!({ "status": status, "error": error }))
            .unwrap_or(Value::Null)
    };
    Ok(body)
}

async fn rename(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rename_answer(&state, &project_id, &conversation_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rename_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    let body = v2::read_json(body)?;
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| {
            v2::zod_issue("title", "Too small: expected string to have >=1 characters")
        })?;
    if v2::utf16_len(title) > 200 {
        return Err(v2::zod_issue(
            "title",
            "Too big: expected string to have <=200 characters",
        ));
    }
    let title = fr_assistant::title_from(title);
    fr_db::assistant::touch_conversation(&client, &row.id, row.updated_at, Some(&title)).await?;
    let mut body = conversation_shape(&row);
    body["title"] = json!(title);
    Ok(body)
}

async fn delete(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_answer(&state, &project_id, &conversation_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    // Stop a turn this process is writing before its rows cascade away.
    if let Some(flag) = live::cancel_flag(&row.id) {
        flag.cancel();
    }
    fr_db::assistant::delete_conversation(&client, &row.id).await?;
    Ok(json!({ "object": "ai_conversation", "id": row.id, "deleted": true }))
}

async fn stop(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match stop_answer(&state, &project_id, &conversation_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn stop_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    if let Some(flag) = live::cancel_flag(&row.id) {
        flag.cancel();
    }
    let active = fr_db::assistant::active_stream(&client, &row.id, now(state)).await?;
    if let Some(active) = &active {
        fr_db::assistant::finish_stream(&client, &active.id, "stopped", now(state), None).await?;
        live::finish(&active.id);
    }
    Ok(json!({
        "object": "ai_conversation",
        "id": row.id,
        "stopped": active.is_some(),
    }))
}

// ---- The request body -------------------------------------------------------------------------

/// The chat body, validated the way the TypeScript's zod schema does.
#[derive(Debug, Clone, Default)]
struct ChatBody {
    trigger: Option<String>,
    message: Option<ChatIncoming>,
}

#[derive(Debug, Clone)]
struct ChatIncoming {
    id: String,
    role: String,
    parts: Vec<Value>,
    metadata: Option<Value>,
}

fn parse_chat_body(body: &Value) -> Result<ChatBody, V2Error> {
    let Some(object) = body.as_object() else {
        return Err(v2::zod_issue(
            "",
            format!(
                "Invalid input: expected object, received {}",
                v2::zod_type(body)
            ),
        ));
    };
    let trigger = match object.get("trigger") {
        None | Some(Value::Null) => None,
        Some(Value::String(trigger))
            if matches!(trigger.as_str(), "submit-message" | "regenerate-message") =>
        {
            Some(trigger.clone())
        }
        Some(_other) => {
            return Err(v2::zod_issue(
                "trigger",
                "Invalid option: expected one of \"submit-message\"|\"regenerate-message\""
                    .to_owned(),
            ));
        }
    };
    let message = match object.get("message") {
        None | Some(Value::Null) => None,
        Some(Value::Object(message)) => Some(parse_incoming(message)?),
        Some(other) => {
            return Err(v2::zod_issue(
                "message",
                format!(
                    "Invalid input: expected object, received {}",
                    v2::zod_type(other)
                ),
            ));
        }
    };
    Ok(ChatBody { trigger, message })
}

fn parse_incoming(message: &Map<String, Value>) -> Result<ChatIncoming, V2Error> {
    let id = message.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() || v2::utf16_len(id) > 100 {
        return Err(v2::zod_issue(
            "message.id",
            "Invalid input: string must be 1 to 100 characters",
        ));
    }
    let role = match message.get("role").and_then(Value::as_str) {
        Some(role @ ("user" | "assistant")) => role.to_owned(),
        _ => {
            return Err(v2::zod_issue(
                "message.role",
                "Invalid option: expected one of \"user\"|\"assistant\"",
            ));
        }
    };
    let parts = match message.get("parts") {
        Some(Value::Array(parts)) if parts.len() <= 200 => parts.clone(),
        Some(Value::Array(_)) => {
            return Err(v2::zod_issue(
                "message.parts",
                "Too big: expected array to have <=200 items",
            ));
        }
        _ => {
            return Err(v2::zod_issue(
                "message.parts",
                "Invalid input: expected array",
            ));
        }
    };
    let metadata = match message.get("metadata") {
        None | Some(Value::Null) => None,
        Some(Value::Object(metadata)) => Some(Value::Object(metadata.clone())),
        Some(other) => {
            return Err(v2::zod_issue(
                "message.metadata",
                format!(
                    "Invalid input: expected object, received {}",
                    v2::zod_type(other)
                ),
            ));
        }
    };
    Ok(ChatIncoming {
        id: id.to_owned(),
        role,
        parts,
        metadata,
    })
}

/// A validated `Mention` (type, id, optional label and chart params).
type Mention = (String, String, Option<String>, Option<Value>);

fn mentions_of(metadata: Option<&Value>) -> Vec<Mention> {
    let Some(mentions) = metadata
        .and_then(|metadata| metadata.get("mentions"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    mentions
        .iter()
        .take(5)
        .filter_map(|mention| {
            let kind = mention.get("type").and_then(Value::as_str)?;
            if !matches!(kind, "customer" | "offering" | "chart") {
                return None;
            }
            let id = mention.get("id").and_then(Value::as_str)?;
            if id.is_empty() || v2::utf16_len(id) > 200 {
                return None;
            }
            let label = mention
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| v2::utf16_len(label) <= 200)
                .map(str::to_owned);
            let params = mention
                .get("params")
                .and_then(Value::as_object)
                .map(|params| {
                    let kept: Map<String, Value> = params
                        .iter()
                        .filter(|(_, value)| {
                            value
                                .as_str()
                                .is_some_and(|text| v2::utf16_len(text) <= 4000)
                        })
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect();
                    Value::Object(kept)
                });
            Some((kind.to_owned(), id.to_owned(), label, params))
        })
        .collect()
}

// ---- Chat -------------------------------------------------------------------------------------

async fn chat(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match chat_answer(state, project_id, conversation_id, headers, body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

/// On a Worker the conversation's answer is written by its Durable Object (`/agents/assistant-agent`),
/// so the v2 chat route only names that transport, exactly like the TypeScript's `runtime !== "postgres"`
/// branch. The self-host runtime lives in the `not(wasm32)` function below.
#[cfg(target_arch = "wasm32")]
async fn chat_answer(
    _state: AppState,
    _project_id: String,
    _conversation_id: String,
    _headers: HeaderMap,
    _body: Bytes,
) -> Result<Response, V2Error> {
    Err(V2Error::param(
        "This conversation runs in a Durable Object; connect to /agents/assistant-agent/{id}.",
        "conversation_id",
    ))
}

#[cfg(not(target_arch = "wasm32"))]
async fn chat_answer(
    state: AppState,
    project_id: String,
    conversation_id: String,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, V2Error> {
    let client = v2::database(&state).await?;
    let principal = v2::principal(
        &client,
        &state,
        &headers,
        &project_id,
        v2::request_now(&state),
    )
    .await?;
    let (user_id, _) = require_user(&principal)?;
    let user_id = user_id.to_owned();
    let at = v2::request_now(&state);
    let row = owned_conversation(&client, &project_id, &user_id, &conversation_id).await?;
    if row.runtime != "postgres" {
        return Err(V2Error::param(
            "This conversation runs in a Durable Object; connect to /agents/assistant-agent/{id}.",
            "conversation_id",
        ));
    }
    let runtime = require_runtime(&state)?.clone();
    let request = parse_chat_body(&v2::read_json(&body)?)?;

    // One answer at a time: the streaming row is the lock, taken before the transcript is read.
    fr_db::assistant::active_stream(&client, &row.id, at).await?;
    let stream_id = new_id("ais", 16)?;
    if fr_db::assistant::start_stream(&client, &stream_id, &row.id, at)
        .await?
        .is_none()
    {
        return Err(V2Error::new(
            StatusCode::LOCKED,
            "resource_locked_error",
            "An answer is still being written. Wait for it or press Stop.",
        ));
    }

    let mut messages = fr_db::assistant::load_messages(&client, &row.id).await?;
    let mut title: Option<String> = None;
    let mut approvals_from_message: Vec<(ToolCall, Decision)> = Vec::new();
    match prepare_messages(
        &project_id,
        &row,
        &request,
        &mut messages,
        &mut title,
        &mut approvals_from_message,
    )
    .await
    {
        Ok(()) => {}
        Err(error) => {
            let _ = fr_db::assistant::drop_stream(&client, &stream_id).await;
            return Err(error);
        }
    }

    // Caps: the refusal is one error chunk (the TypeScript's `refusalResponse`), with no model call.
    let day = fr_assistant::caps::day_of(at);
    let usage = fr_db::assistant::usage_today(&client, &user_id, &project_id, &day).await?;
    let caps = runtime.caps;
    let caps_refusal =
        fr_db::assistant::start_turn(&client, &turn_caps(&caps), &user_id, &project_id, &day, at)
            .await?;
    if let Some(refusal) = caps_refusal {
        fr_db::assistant::drop_stream(&client, &stream_id).await?;
        return Ok(refusal_response(&refusal));
    }

    // A write runs once: claim each approved call before the turn; a call that already ran is
    // refused with the same sentence the TypeScript's executor throws.
    let mut approvals = Vec::new();
    for (call, decision) in approvals_from_message {
        let approved = decision.approved;
        if approved
            && !fr_db::assistant::claim_tool_run(
                &client,
                &row.id,
                &call.id,
                &project_id,
                &call.name,
                at,
            )
            .await?
        {
            approvals.push(Approval {
                call,
                decision: ApprovalDecision::Deny {
                    reason: Some(
                        "This change was already approved and run once. Ask again to make it again."
                            .to_owned(),
                    ),
                },
            });
            continue;
        }
        approvals.push(Approval {
            call,
            decision: if approved {
                ApprovalDecision::Approve
            } else {
                ApprovalDecision::Deny {
                    reason: decision.reason,
                }
            },
        });
    }

    // The model transcript: attachments resolved, screenshots as images, mentions loaded through
    // the tools; never read back into storage.
    let email = user_email(&client, &user_id).await?;
    let actor = crate::v2::audit::AssistantActor {
        user_id: user_id.clone(),
        email: Some(email.clone()),
        conversation_id: row.id.clone(),
    };
    let executor = executor_for(&state, &runtime, &project_id, actor.clone(), at);
    let api = runtime
        .executor
        .is_none()
        .then(|| InProcessApi::new(&state, &project_id, actor));
    let (attachments, images) =
        attachment_inputs(&client, &project_id, &runtime, &messages).await?;
    let mentions = mention_contexts(&executor, api.as_ref(), &project_id, &messages).await;
    let transcript = fr_assistant::parts::transcript_with(
        &messages,
        &fr_assistant::parts::ModelInputs {
            attachments,
            images,
            mentions,
        },
    );
    let access = fr_db::assistant::project_ai_access(&client, &project_id)
        .await?
        .unwrap_or_else(|| "read_write".to_owned());
    let role = user_id_role(&principal);
    let scope = assistant_scope(AiAccess::from_db(&access), &role);
    let project_name = project_name(&client, &project_id).await?;
    let prompt = PromptContext {
        project_id: &project_id,
        project_name: &project_name,
        user_name: None,
        user_email: &email,
        role: &role,
        can_write: scope.can_write,
        read_only_reason: scope.reason,
    };
    let system = instructions(&prompt, at);
    let tools: Vec<ToolSpec> = allowed_tools(&runtime.tools, scope)
        .into_iter()
        .cloned()
        .collect();
    let message_id = new_id("msg", 16)?;
    let cancel = fr_assistant::CancelFlag::new();
    live::register(&stream_id, &row.id, cancel.clone());

    let queue: FrameQueue = Arc::new(Mutex::new(VecDeque::new()));
    let body_queue = Arc::clone(&queue);
    let log: Arc<Mutex<Vec<TurnEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let logged = Arc::clone(&log);
    let turn_stream_id = stream_id.clone();
    let turn_conversation = row.id.clone();
    let turn_project = project_id.clone();
    let turn_user = user_id.clone();
    let turn_title = title.clone();
    let turn_day = day.clone();
    let turn_messages = messages;
    let turn_at = at;
    let turn_message_id = message_id;
    let approval = request
        .message
        .as_ref()
        .is_some_and(|message| message.role == "assistant");
    let turn_client = client;
    let persist_stream = stream_id.clone();
    let persist_at = at;
    let runtime_for_future = runtime.clone();
    let future = async move {
        let (tx, rx) = mpsc::unbounded::<TurnEvent>();
        let mut emit = move |event: TurnEvent| {
            logged
                .lock()
                .expect("the assistant event log is not poisoned")
                .push(event.clone());
            let _ = tx.unbounded_send(event);
        };
        let context = TurnContext {
            model: &runtime_for_future.model,
            instructions: &system,
            tools: &tools,
            caps: &runtime_for_future.caps,
        };
        let transport =
            fr_assistant::runtime::BoxedTransport::new(Arc::clone(&runtime_for_future.transport));
        let executor = fr_assistant::runtime::BoxedExecutor::new(executor);
        // The turn future owns the emit closure and drops it when the turn returns, closing the
        // channel, so the persistence loop ends and `join` cannot wait on itself.
        let finish_message_id = turn_message_id.clone();
        let turn = async move {
            let outcome = run_turn(
                &transport,
                &executor,
                &context,
                TurnInput {
                    message_id: turn_message_id.clone(),
                    messages: transcript,
                    usage: usage_today(&usage),
                    approvals,
                    minute_allowed: true,
                },
                &cancel,
                &mut emit,
            )
            .await;
            drop(emit);
            outcome
        };
        let persist = persist_events(
            turn_client,
            persist_stream,
            rx,
            Arc::clone(&queue),
            persist_at,
        );
        let (outcome, ()) = futures::future::join(turn, persist).await;
        let events = log
            .lock()
            .expect("the assistant event log is not poisoned")
            .clone();
        finish_turn(
            &state,
            FinishTurn {
                outcome,
                conversation_id: turn_conversation,
                project_id: turn_project,
                user_id: turn_user,
                stream_id: turn_stream_id,
                message_id: finish_message_id,
                messages: turn_messages,
                approval,
                title: turn_title,
                day: turn_day,
                events,
                queue,
                at: turn_at,
            },
        )
        .await;
    };
    Ok(sse_response(frames_queue_stream(
        Box::pin(future),
        body_queue,
    )))
}

/// What `prepare_messages` decided: the stored messages to answer (with this turn's user message or
/// the approval-responded answer) and the title to set.
async fn prepare_messages(
    project_id: &str,
    row: &fr_db::assistant::Conversation,
    request: &ChatBody,
    messages: &mut Vec<Value>,
    title: &mut Option<String>,
    approvals: &mut Vec<(ToolCall, Decision)>,
) -> Result<(), V2Error> {
    if request.trigger.as_deref() == Some("regenerate-message") {
        while messages
            .last()
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            == Some("assistant")
        {
            messages.pop();
        }
        if messages.is_empty() {
            return Err(V2Error::param("There is nothing to regenerate.", "trigger"));
        }
        return Ok(());
    }
    let Some(message) = &request.message else {
        return Err(V2Error::param("Send a message.", "message"));
    };
    match message.role.as_str() {
        "user" => {
            if messages
                .iter()
                .any(|stored| stored.get("id").and_then(Value::as_str) == Some(message.id.as_str()))
            {
                return Err(V2Error::param(
                    "This message was already sent.",
                    "message.id",
                ));
            }
            let parts = user_parts(project_id, message)?;
            let file_count = parts
                .iter()
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("file"))
                .count();
            if file_count > MAX_FILES_PER_MESSAGE {
                return Err(V2Error::param(
                    format!("Attach at most {MAX_FILES_PER_MESSAGE} files to one message."),
                    "message.parts",
                ));
            }
            let has_content = parts.iter().any(|part| {
                (part.get("type").and_then(Value::as_str) == Some("text")
                    && part
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| !text.trim().is_empty()))
                    || part.get("type").and_then(Value::as_str) == Some("file")
            });
            if !has_content {
                return Err(V2Error::param("The message is empty.", "message.parts"));
            }
            let mentions = mentions_of(message.metadata.as_ref());
            let mut stored = json!({ "id": message.id, "role": "user", "parts": parts });
            if !mentions.is_empty() {
                stored["metadata"] = json!({
                    "mentions": mentions.iter().map(|(kind, id, label, params)| {
                        let mut mention = json!({ "type": kind, "id": id });
                        if let Some(label) = label {
                            mention["label"] = json!(label);
                        }
                        if let Some(params) = params
                            && !params.as_object().is_some_and(Map::is_empty)
                        {
                            mention["params"] = params.clone();
                        }
                        mention
                    }).collect::<Vec<_>>()
                });
            }
            let is_first_user = !messages
                .iter()
                .any(|stored| stored.get("role").and_then(Value::as_str) == Some("user"));
            if is_first_user && row.title == "New conversation" {
                let text = parts
                    .iter()
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                *title = Some(fr_assistant::title_from(if text.trim().is_empty() {
                    "Attachment"
                } else {
                    &text
                }));
            }
            messages.push(stored);
            Ok(())
        }
        "assistant" => {
            let Some(last) = messages.last_mut() else {
                return Err(V2Error::param(
                    "Only the last answer's approvals can be answered.",
                    "message.id",
                ));
            };
            if last.get("role").and_then(Value::as_str) != Some("assistant")
                || last.get("id").and_then(Value::as_str) != Some(message.id.as_str())
            {
                return Err(V2Error::param(
                    "Only the last answer's approvals can be answered.",
                    "message.id",
                ));
            }
            if apply_approvals(last, &json!({ "parts": message.parts })) == 0 {
                return Err(V2Error::param(
                    "Nothing is waiting for approval in this answer.",
                    "message",
                ));
            }
            approvals.extend(approval_pairs(last));
            Ok(())
        }
        _ => Err(V2Error::param("Send a message.", "message")),
    }
}

/// The incoming user parts, validated and normalized (`IncomingPart` + the file URL check).
fn user_parts(project_id: &str, message: &ChatIncoming) -> Result<Vec<Value>, V2Error> {
    let mut parts = Vec::new();
    for raw in &message.parts {
        let Some(kind) = raw.get("type").and_then(Value::as_str) else {
            continue;
        };
        match kind {
            "text" => {
                if let Some(text) = raw.get("text").and_then(Value::as_str)
                    && v2::utf16_len(text) <= 20_000
                {
                    parts.push(json!({ "type": "text", "text": text }));
                }
            }
            "file" => {
                let Some(url) = raw.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let Some(media_type) = raw.get("mediaType").and_then(Value::as_str) else {
                    continue;
                };
                if v2::utf16_len(url) > 500 || v2::utf16_len(media_type) > 100 {
                    continue;
                }
                let filename = raw
                    .get("filename")
                    .and_then(Value::as_str)
                    .filter(|name| v2::utf16_len(name) <= 255);
                if file_id_in_url(url, project_id).is_none() {
                    return Err(V2Error::param(
                        "Attach files with POST /ai/files first.",
                        "message.parts",
                    ));
                }
                let mut part = json!({ "type": "file", "url": url, "mediaType": media_type });
                if let Some(filename) = filename {
                    part["filename"] = json!(filename);
                }
                parts.push(part);
            }
            _ => {}
        }
    }
    Ok(parts)
}

#[derive(Debug, Clone)]
struct Decision {
    approved: bool,
    reason: Option<String>,
}

/// The tool calls and decisions of an approval-responded answer, for `run_turn`.
fn approval_pairs(message: &Value) -> Vec<(ToolCall, Decision)> {
    message
        .get("parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|part| {
                    part.get("state").and_then(Value::as_str) == Some("approval-responded")
                })
                .filter_map(|part| {
                    let kind = part.get("type").and_then(Value::as_str)?;
                    let name = kind.strip_prefix("tool-")?;
                    let id = part.get("toolCallId").and_then(Value::as_str)?;
                    let approval = part.get("approval")?;
                    Some((
                        ToolCall::new(id, name, part.get("input").cloned().unwrap_or(Value::Null)),
                        Decision {
                            approved: approval.get("approved").and_then(Value::as_bool)?,
                            reason: approval
                                .get("reason")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        },
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn usage_today(usage: &fr_db::assistant::UsageToday) -> fr_assistant::UsageToday {
    let one = |count: &fr_db::assistant::UsageCount| fr_assistant::caps::Usage {
        turns: count.turns,
        tokens: count.tokens,
    };
    fr_assistant::UsageToday {
        user: one(&usage.user),
        project: one(&usage.project),
        server: one(&usage.server),
    }
}

pub(super) fn turn_caps(caps: &AssistantCaps) -> fr_db::assistant::TurnCaps {
    fr_db::assistant::TurnCaps {
        user_per_minute: caps.user_per_minute,
        user_turns_per_day: caps.user_turns_per_day,
        user_tokens_per_day: caps.user_tokens_per_day,
        project_turns_per_day: caps.project_turns_per_day,
        project_tokens_per_day: caps.project_tokens_per_day,
        server_turns_per_day: caps.server_turns_per_day,
        server_tokens_per_day: caps.server_tokens_per_day,
    }
}

/// How many of the latest user messages send their screenshots (`IMAGE_MESSAGES`); older ones are
/// named, not resent (each can be 5 MB).
const IMAGE_MESSAGES: usize = 3;

/// The attachment sentences and the images the model transcript carries for one conversation's
/// file parts (`toModelMessages`).
async fn attachment_inputs(
    client: &fr_db::Client,
    project_id: &str,
    runtime: &fr_assistant::AssistantRuntime,
    messages: &[Value],
) -> Result<(AttachmentText, fr_assistant::parts::AttachmentImages), V2Error> {
    let mut out = AttachmentText::new();
    let mut images = fr_assistant::parts::AttachmentImages::new();
    let users: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.get("role").and_then(Value::as_str) == Some("user"))
        .map(|(index, _)| index)
        .collect();
    let images_from = users
        .len()
        .checked_sub(IMAGE_MESSAGES)
        .map_or(0, |first| users[first]);
    for (index, message) in messages.iter().enumerate() {
        let Some(parts) = message.get("parts").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("file") {
                continue;
            }
            let Some(url) = part.get("url").and_then(Value::as_str) else {
                continue;
            };
            if out.contains_key(url) || images.contains_key(url) {
                continue;
            }
            let name = part
                .get("filename")
                .and_then(Value::as_str)
                .unwrap_or("file");
            let Some(file_id) = file_id_in_url(url, project_id) else {
                continue;
            };
            let Some(file) = fr_db::assistant::find_file(client, project_id, file_id).await? else {
                out.insert(
                    url.to_owned(),
                    format!("[The attachment {name} was deleted.]"),
                );
                continue;
            };
            let sentence = if file.media_type.starts_with("image/") {
                if index < images_from {
                    format!(
                        "[An earlier screenshot ({}) is not shown again.]",
                        file.name
                    )
                } else if runtime.model.vision {
                    images.insert(
                        url.to_owned(),
                        fr_assistant::ImagePart {
                            media_type: file.media_type.clone(),
                            data_base64: file.data_base64.clone(),
                            name: file.name.clone(),
                        },
                    );
                    continue;
                } else {
                    format!(
                        "[The user attached a screenshot ({name}); this model cannot read images.]"
                    )
                }
            } else {
                storekit_summary(&file)
            };
            out.insert(url.to_owned(), sentence);
        }
    }
    Ok((out, images))
}

/// A `.storekit` attachment as one line of products, like `storeKitSummary` in `agent.ts`.
fn storekit_summary(file: &fr_db::assistant::AiFile) -> String {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(file.data_base64.as_bytes())
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    match fr_core::parse_store_kit_config(&text) {
        Ok(config) => {
            let rows: Vec<Value> = config
                .products
                .iter()
                .take(200)
                .map(|product| {
                    json!({
                        "product_id": product.product_id,
                        "type": product.product_type,
                        "name": product.display_name.clone().unwrap_or_else(|| product.reference_name.clone()),
                        "price": product.price,
                        "duration": product.duration,
                        "group": product.group,
                        "intro_offer": product.intro_offer,
                    })
                })
                .collect();
            let more = if config.products.len() > rows.len() {
                format!(" (the first {} of {})", rows.len(), config.products.len())
            } else {
                String::new()
            };
            let warnings = if config.warnings.is_empty() {
                String::new()
            } else {
                format!("\nWarnings: {}", config.warnings.join(" "))
            };
            format!(
                "[Attached StoreKit configuration file \"{}\" (file_id {}, storefront {}). Products{}:\n{}{}]\nTo import them into the catalog, call import-storekit-products with this file_id and an App Store app id.",
                file.name,
                file.id,
                config.storefront.as_deref().unwrap_or("unknown"),
                more,
                serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_owned()),
                warnings
            )
        }
        Err(error) => format!(
            "[The user attached \"{}\", which could not be read as a StoreKit configuration: {}]",
            file.name, error
        ),
    }
}

async fn project_name(client: &fr_db::Client, project_id: &str) -> Result<String, V2Error> {
    let row = client
        .query_opt(
            "select name from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await
        .map_err(fr_db::models::QueryError::from)?;
    Ok(row.map(|row| row.get("name")).unwrap_or_default())
}

async fn user_email(client: &fr_db::Client, user_id: &str) -> Result<String, V2Error> {
    let row = client
        .query_opt("select email from users where id = $1 limit 1", &[&user_id])
        .await
        .map_err(fr_db::models::QueryError::from)?;
    Ok(row.map(|row| row.get("email")).unwrap_or_default())
}

fn user_id_role(principal: &Principal) -> String {
    match principal {
        Principal::User { role, .. } => role.clone(),
        Principal::Key { .. } => "api_key".to_owned(),
    }
}

// ---- The executor -----------------------------------------------------------------------------

/// The TypeScript's in-process client (`inProcessClient` with `ASSISTANT_CTX`): a tool's API call
/// goes through this server's own router, never the network. It carries the in-process header
/// (the project and the person the assistant acts for, see [`v2::IN_PROCESS_HEADER`]) instead of
/// a cookie or key, and the [`AssistantActor`](crate::v2::audit::AssistantActor) extension, so the
/// audit log names "assistant on behalf of …".
#[derive(Clone)]
pub(crate) struct InProcessApi {
    router: axum::Router,
    header: String,
    actor: crate::v2::audit::AssistantActor,
}

impl InProcessApi {
    pub(crate) fn new(
        state: &AppState,
        project_id: &str,
        actor: crate::v2::audit::AssistantActor,
    ) -> Self {
        Self {
            router: crate::router_with_state(state.clone()),
            header: v2::in_process_value(project_id, &actor.user_id),
            actor,
        }
    }

    async fn dispatch(
        &self,
        request: fr_assistant::http_tools::ApiRequest,
    ) -> Result<fr_assistant::http_tools::ApiResponse, fr_assistant::tools::ToolError> {
        use fr_assistant::tools::ToolError;
        use tower::ServiceExt as _;
        let mut uri = request.path.clone();
        if !request.query.is_empty() {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&request.query)
                .finish();
            uri.push('?');
            uri.push_str(&query);
        }
        let mut builder = axum::http::Request::builder()
            .method(request.method.as_str())
            .uri(uri);
        for (name, value) in &request.headers {
            // The in-process header replaces whatever credential the executor added.
            if name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("authorization") {
                continue;
            }
            builder = builder.header(name.as_str(), value.as_str());
        }
        builder = builder.header(v2::IN_PROCESS_HEADER, self.header.as_str());
        let body = match &request.body {
            Some(body) => Body::from(serde_json::to_vec(body).unwrap_or_default()),
            None => Body::empty(),
        };
        let mut http_request = builder
            .body(body)
            .map_err(|error| ToolError::new(format!("The request could not be built: {error}")))?;
        http_request.extensions_mut().insert(self.actor.clone());
        let response = match self.router.clone().oneshot(http_request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .map_err(|error| ToolError::new(format!("The answer could not be read: {error}")))?;
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Ok(fr_assistant::http_tools::ApiResponse { status, body })
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl fr_assistant::http_tools::ApiTransport for InProcessApi {
    fn send(
        &self,
        request: fr_assistant::http_tools::ApiRequest,
    ) -> impl std::future::Future<
        Output = Result<fr_assistant::http_tools::ApiResponse, fr_assistant::tools::ToolError>,
    > + Send {
        async move { self.dispatch(request).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(target_arch = "wasm32")]
impl fr_assistant::http_tools::ApiTransport for InProcessApi {
    fn send(
        &self,
        request: fr_assistant::http_tools::ApiRequest,
    ) -> impl std::future::Future<
        Output = Result<fr_assistant::http_tools::ApiResponse, fr_assistant::tools::ToolError>,
    > {
        async move { self.dispatch(request).await }
    }
}

/// The tool executor for this turn: the injected one (tests and the fake demo), else the REST API
/// tools over [`InProcessApi`].
pub(crate) fn executor_for(
    state: &AppState,
    runtime: &fr_assistant::AssistantRuntime,
    project_id: &str,
    actor: crate::v2::audit::AssistantActor,
    now: DateTime<Utc>,
) -> Arc<dyn fr_assistant::ExecutorHandle> {
    if let Some(executor) = &runtime.executor {
        return executor.clone();
    }
    let transport = InProcessApi::new(state, project_id, actor);
    // The credential is replaced by the in-process header in `dispatch`.
    let auth = fr_assistant::http_tools::ApiAuth::SessionCookie(String::new());
    Arc::new(fr_assistant::http_tools::HttpToolExecutor::new(
        transport, project_id, auth, now,
    ))
}

/// The Worker's Durable Object tools: the REST API v2 catalog and the in-process executor, acting
/// for `user_id` in `project_id` with `conversation_id` in the audit log (the self-host chat's
/// [`executor_for`] without an injected runtime).
pub(crate) fn in_process_tools(
    state: &AppState,
    project_id: &str,
    user_id: &str,
    email: Option<String>,
    conversation_id: &str,
    now: DateTime<Utc>,
) -> (
    Vec<fr_assistant::ToolSpec>,
    Arc<dyn fr_assistant::ExecutorHandle>,
) {
    let actor = crate::v2::audit::AssistantActor {
        user_id: user_id.to_owned(),
        email,
        conversation_id: conversation_id.to_owned(),
    };
    let transport = InProcessApi::new(state, project_id, actor);
    let auth = fr_assistant::http_tools::ApiAuth::SessionCookie(String::new());
    let executor =
        fr_assistant::http_tools::HttpToolExecutor::new(transport, project_id, auth, now);
    (fr_assistant::api_tools(), Arc::new(executor))
}

/// `chartView`: the chart page's view on a chart mention ("Ask AI" on a chart); only these keys, in
/// these formats, reach get-chart.
fn chart_view(params: Option<&Value>) -> Map<String, Value> {
    static PATTERNS: OnceLock<Vec<(&'static str, regex::Regex)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            ("start_date", r"^\d{4}-\d{2}-\d{2}$"),
            ("end_date", r"^\d{4}-\d{2}-\d{2}$"),
            ("resolution", r"^(day|week|month|quarter|year)$"),
            ("segment", r"^[a-z_]{1,40}$"),
            ("environment", r"^(production|sandbox)$"),
            ("filters", r"(?s)^\[.{0,2000}\]$"),
            ("selectors", r"(?s)^\{.{0,1000}\}$"),
        ]
        .into_iter()
        .map(|(key, pattern)| (key, regex::Regex::new(pattern).expect("a valid pattern")))
        .collect()
    });
    let mut out = Map::new();
    let Some(params) = params.and_then(Value::as_object) else {
        return out;
    };
    for (key, pattern) in patterns {
        let Some(value) = params.get(*key).and_then(Value::as_str) else {
            continue;
        };
        if !pattern.is_match(value) {
            continue;
        }
        if matches!(*key, "filters" | "selectors") && serde_json::from_str::<Value>(value).is_err()
        {
            continue;
        }
        out.insert((*key).to_owned(), json!(value));
    }
    out
}

/// `mentionContext`: what each user message's `@` mentions (at most five) load, keyed by the
/// message id: a customer through get-customer, a chart through get-chart with the chart page's
/// view, an offering with its packages and products.
async fn mention_contexts(
    executor: &Arc<dyn fr_assistant::ExecutorHandle>,
    api: Option<&InProcessApi>,
    project_id: &str,
    messages: &[Value],
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(message_id) = message.get("id").and_then(Value::as_str) else {
            continue;
        };
        let mentions = mentions_of(message.get("metadata"));
        if mentions.is_empty() {
            continue;
        }
        let mut lines = Vec::new();
        for (kind, id, label, params) in mentions.into_iter().take(5) {
            let loaded: Result<Value, String> = match kind.as_str() {
                "customer" | "chart" => {
                    let call = if kind == "customer" {
                        ToolCall::new("mention", "get-customer", json!({ "customer_id": id }))
                    } else {
                        let mut input = chart_view(params.as_ref());
                        input.insert("chart".to_owned(), json!(id));
                        ToolCall::new("mention", "get-chart", Value::Object(input))
                    };
                    executor.execute(&call).await.map_err(|error| error.message)
                }
                _ => match api {
                    Some(api) => {
                        let request = fr_assistant::http_tools::ApiRequest {
                            method: fr_assistant::http_tools::ApiMethod::Get,
                            path: format!(
                                "/v2/projects/{}/offerings/{}",
                                fr_assistant::http_tools::encode_path_segment(project_id),
                                fr_assistant::http_tools::encode_path_segment(&id)
                            ),
                            query: vec![("expand".to_owned(), "package.product".to_owned())],
                            body: None,
                            headers: vec![("accept".to_owned(), "application/json".to_owned())],
                        };
                        match api.dispatch(request).await {
                            Ok(response) if response.status < 300 => Ok(response.body),
                            Ok(response) => Err(response
                                .body
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("the offering could not be read")
                                .to_owned()),
                            Err(error) => Err(error.message),
                        }
                    }
                    None => Err("offerings cannot be loaded here".to_owned()),
                },
            };
            let name = label.unwrap_or_else(|| id.clone());
            lines.push(match loaded {
                Ok(value) => format!(
                    "@{name} ({kind} {id}): {}",
                    serde_json::to_string(&fr_assistant::tools::compact_result(&value, 4000))
                        .unwrap_or_default()
                ),
                Err(error) => format!("@{name} ({kind} {id}): could not be loaded ({error})."),
            });
        }
        out.insert(
            message_id.to_owned(),
            format!(
                "[Context the user attached with @ mentions]\n{}",
                lines.join("\n")
            ),
        );
    }
    out
}

// ---- Persisting the turn ----------------------------------------------------------------------

struct FinishTurn {
    outcome: TurnOutcome,
    conversation_id: String,
    project_id: String,
    user_id: String,
    stream_id: String,
    message_id: String,
    messages: Vec<Value>,
    approval: bool,
    title: Option<String>,
    day: String,
    events: Vec<TurnEvent>,
    queue: FrameQueue,
    at: DateTime<Utc>,
}

async fn finish_turn(state: &AppState, finish: FinishTurn) {
    let FinishTurn {
        outcome,
        conversation_id,
        project_id,
        user_id,
        stream_id,
        message_id,
        mut messages,
        approval,
        title,
        day,
        events,
        queue,
        at,
    } = finish;
    let client = match v2::database(state).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("assistant: save answer: {}", error.message);
            live::close(&stream_id, &conversation_id);
            queue_frame(&queue, Bytes::from_static(DONE_FRAME.as_bytes()));
            return;
        }
    };
    // The assistant message: a new answer, or the previous one continued after an approval.
    let has_content = events.iter().any(|event| {
        matches!(
            event,
            TurnEvent::TextStart { .. }
                | TurnEvent::ToolInputStart { .. }
                | TurnEvent::ToolInputAvailable { .. }
                | TurnEvent::ToolApprovalRequest { .. }
                | TurnEvent::ToolOutputAvailable { .. }
                | TurnEvent::ToolOutputError { .. }
                | TurnEvent::ToolOutputDenied { .. }
        )
    });
    if has_content {
        if approval {
            if let Some(stored) = messages
                .iter_mut()
                .rev()
                .find(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            {
                apply_events_to_message(stored, &events);
            }
        } else {
            messages.push(assistant_message_from_events(&message_id, &events));
        }
    }
    let store = async {
        fr_db::assistant::save_messages(&client, &conversation_id, &messages, at).await?;
        fr_db::assistant::touch_conversation(&client, &conversation_id, at, title.as_deref())
            .await?;
        fr_db::assistant::add_usage(
            &client,
            &user_id,
            &project_id,
            &day,
            outcome.usage.input_tokens,
            outcome.usage.output_tokens,
        )
        .await?;
        Ok::<(), V2Error>(())
    }
    .await;
    if let Err(error) = store {
        eprintln!("assistant: save answer: {}", error.message);
    }
    let (status, error) = match outcome.status {
        TurnStatus::Cancelled => ("stopped", None),
        TurnStatus::Error => ("error", outcome.error.as_deref()),
        _ => ("done", None),
    };
    let _ = fr_db::assistant::finish_stream(&client, &stream_id, status, at, error).await;
    live::close(&stream_id, &conversation_id);
    queue_frame(&queue, Bytes::from_static(DONE_FRAME.as_bytes()));
}

fn queue_frame(queue: &FrameQueue, frame: Bytes) {
    queue
        .lock()
        .expect("the assistant frame queue is not poisoned")
        .push_back(frame);
}

/// Writes each turn event's UI chunks to `ai_stream_chunks` as the answer runs, publishes them to
/// this process's `/stream` readers, and queues the SSE frames the response body drains.
async fn persist_events(
    client: fr_db::Client,
    stream_id: String,
    mut events: mpsc::UnboundedReceiver<TurnEvent>,
    queue: FrameQueue,
    at: DateTime<Utc>,
) {
    let mut seq = 0i32;
    while let Some(event) = events.next().await {
        for chunk in event.chunks() {
            if seq >= MAX_STREAM_CHUNKS as i32 {
                let text = "This answer is too long to keep. Ask a narrower question.";
                let error = UiChunk::Error {
                    error_text: text.to_owned(),
                };
                let value = error.to_json();
                live::publish(&stream_id, seq, &value);
                queue_frame(&queue, chunk_frame(&value));
                let _ =
                    fr_db::assistant::finish_stream(&client, &stream_id, "error", at, Some(text))
                        .await;
                live::finish(&stream_id);
                return;
            }
            let value = chunk.to_json();
            if let Err(error) = fr_db::assistant::append_chunks(
                &client,
                &stream_id,
                seq,
                std::slice::from_ref(&value),
                at,
            )
            .await
            {
                eprintln!("assistant: append chunks: {error}");
            }
            live::publish(&stream_id, seq, &value);
            queue_frame(&queue, chunk_frame(&value));
            seq += 1;
        }
    }
}

// ---- Live stream registry ---------------------------------------------------------------------

/// The answers being written in this process, so `/stream` can follow one and Stop can cancel it.
///
/// The database row is the cross-process state (the TypeScript polls it); this map is the
/// in-process tail. There is no timer in this crate, so following an answer written by another
/// process returns the stored chunks once — the documented gap.
pub(crate) mod live {
    use super::*;

    type Reader = mpsc::UnboundedSender<Option<(i32, Value)>>;

    static READERS: OnceLock<Mutex<HashMap<String, Vec<Reader>>>> = OnceLock::new();
    static CANCEL: OnceLock<Mutex<HashMap<String, fr_assistant::CancelFlag>>> = OnceLock::new();

    fn readers() -> &'static Mutex<HashMap<String, Vec<Reader>>> {
        READERS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn cancels() -> &'static Mutex<HashMap<String, fr_assistant::CancelFlag>> {
        CANCEL.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// Registers one answer, so Stop can cancel it and `/stream` can follow it.
    pub fn register(stream_id: &str, conversation_id: &str, cancel: fr_assistant::CancelFlag) {
        readers()
            .lock()
            .expect("the assistant live lock is not poisoned")
            .entry(stream_id.to_owned())
            .or_default();
        cancels()
            .lock()
            .expect("the assistant cancel lock is not poisoned")
            .insert(conversation_id.to_owned(), cancel);
    }

    /// The cancel switch of the answer being written for this conversation.
    pub fn cancel_flag(conversation_id: &str) -> Option<fr_assistant::CancelFlag> {
        cancels()
            .lock()
            .expect("the assistant cancel lock is not poisoned")
            .get(conversation_id)
            .cloned()
    }

    /// Pushes one stored UI chunk to every reader following this stream.
    pub fn publish(stream_id: &str, seq: i32, chunk: &Value) {
        let mut map = readers()
            .lock()
            .expect("the assistant live lock is not poisoned");
        let Some(list) = map.get_mut(stream_id) else {
            return;
        };
        list.retain_mut(|sender| sender.unbounded_send(Some((seq, chunk.clone()))).is_ok());
    }

    /// Ends every reader of one answer and forgets it.
    pub fn finish(stream_id: &str) {
        let mut map = readers()
            .lock()
            .expect("the assistant live lock is not poisoned");
        if let Some(list) = map.remove(stream_id) {
            for sender in list {
                let _ = sender.unbounded_send(None);
            }
        }
    }

    /// Forgets the answer of one conversation (the turn ended or was deleted).
    pub fn close(stream_id: &str, conversation_id: &str) {
        finish(stream_id);
        cancels()
            .lock()
            .expect("the assistant cancel lock is not poisoned")
            .remove(conversation_id);
    }

    /// Follows one answer being written in this process; `None` when another process writes it.
    pub fn subscribe(stream_id: &str) -> Option<mpsc::UnboundedReceiver<Option<(i32, Value)>>> {
        let mut map = readers()
            .lock()
            .expect("the assistant live lock is not poisoned");
        let list = map.get_mut(stream_id)?;
        let (tx, rx) = mpsc::unbounded();
        list.push(tx);
        Some(rx)
    }
}

// ---- SSE response bodies ----------------------------------------------------------------------

/// The queue the chat body drains while the turn future is polled.
type FrameQueue = Arc<Mutex<VecDeque<Bytes>>>;

/// A body stream that polls the turn future and yields the frames its emit closure queued.
struct TurnStream {
    future: Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    queue: FrameQueue,
    done: bool,
}

impl Stream for TurnStream {
    type Item = Result<Bytes, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            let next = this
                .queue
                .lock()
                .expect("the assistant frame queue is not poisoned")
                .pop_front();
            if let Some(bytes) = next {
                return Poll::Ready(Some(Ok(bytes)));
            }
            if this.done {
                return Poll::Ready(None);
            }
            match this.future.as_mut().poll(cx) {
                Poll::Ready(()) => this.done = true,
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

fn frames_queue_stream(
    future: Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    queue: FrameQueue,
) -> TurnStream {
    TurnStream {
        future,
        queue,
        done: false,
    }
}

fn sse_response(
    stream: impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static,
) -> Response {
    let mut response = Response::builder().status(StatusCode::OK);
    for (name, value) in SSE_HEADERS {
        response = response.header(name, value);
    }
    response
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// The frames for one UI chunk, as `JsonToSseTransformStream` writes them.
fn chunk_frame(chunk: &Value) -> Bytes {
    Bytes::from(format!(
        "data: {}\n\n",
        serde_json::to_string(chunk).unwrap_or_else(|_| "null".to_owned())
    ))
}

/// `refusalResponse`: one error chunk and `[DONE]`, status 200.
fn refusal_response(error_text: &str) -> Response {
    let body = format!(
        "{}{}",
        String::from_utf8_lossy(&chunk_frame(
            &json!({ "type": "error", "errorText": error_text })
        )),
        DONE_FRAME
    );
    sse_response(futures::stream::once(async move {
        Ok::<_, Infallible>(Bytes::from(body))
    }))
}

// ---- Resume -----------------------------------------------------------------------------------

async fn stream(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match stream_answer(&state, &project_id, &conversation_id, &headers).await {
        Ok(Some(response)) => response,
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
}

async fn stream_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
) -> Result<Option<Response>, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    if row.runtime != "postgres" {
        return Ok(None);
    }
    let Some(active) = fr_db::assistant::active_stream(&client, &row.id, now(state)).await? else {
        return Ok(None);
    };
    let receiver = live::subscribe(&active.id);
    let stream = futures::stream::unfold(
        TailState {
            client: Some(client),
            stream_id: active.id,
            next_seq: -1,
            receiver,
            finished: false,
        },
        |mut state| async move {
            if state.finished {
                return None;
            }
            // Everything stored so far, in pages (`>` the sequence, starting before zero).
            if state.next_seq < 0 {
                let mut frames = Vec::new();
                while let Some(client) = &state.client {
                    let rows =
                        fr_db::assistant::read_chunks(client, &state.stream_id, state.next_seq)
                            .await
                            .unwrap_or_default();
                    if rows.is_empty() {
                        break;
                    }
                    for (seq, chunk) in rows {
                        state.next_seq = seq + 1;
                        frames.push(chunk_frame(&chunk));
                    }
                }
                if !frames.is_empty() {
                    return Some((
                        Ok(Bytes::from(
                            frames
                                .into_iter()
                                .map(|f| String::from_utf8_lossy(&f).into_owned())
                                .collect::<String>(),
                        )),
                        state,
                    ));
                }
            }
            match state.receiver.as_mut() {
                Some(receiver) => loop {
                    match receiver.next().await {
                        Some(Some((seq, chunk))) if seq >= state.next_seq => {
                            state.next_seq = seq + 1;
                            return Some((Ok(chunk_frame(&chunk)), state));
                        }
                        Some(Some(_)) => continue,
                        Some(None) | None => {
                            // The writing process ended: one final read of what it stored.
                            state.receiver = None;
                            let mut frames = Vec::new();
                            if let Some(client) = &state.client {
                                loop {
                                    let rows = fr_db::assistant::read_chunks(
                                        client,
                                        &state.stream_id,
                                        state.next_seq,
                                    )
                                    .await
                                    .unwrap_or_default();
                                    if rows.is_empty() {
                                        break;
                                    }
                                    for (seq, chunk) in rows {
                                        state.next_seq = seq + 1;
                                        frames.push(chunk_frame(&chunk));
                                    }
                                }
                            }
                            if !frames.is_empty() {
                                return Some((
                                    Ok(Bytes::from(
                                        frames
                                            .into_iter()
                                            .map(|f| String::from_utf8_lossy(&f).into_owned())
                                            .collect::<String>(),
                                    )),
                                    state,
                                ));
                            }
                            state.finished = true;
                            return Some((Ok(Bytes::from_static(DONE_FRAME.as_bytes())), state));
                        }
                    }
                },
                None => {
                    // Another process is writing it: this is the snapshot the TypeScript polls.
                    state.finished = true;
                    Some((Ok(Bytes::from_static(DONE_FRAME.as_bytes())), state))
                }
            }
        },
    );
    Ok(Some(sse_response(stream)))
}

struct TailState {
    client: Option<fr_db::Client>,
    stream_id: String,
    next_seq: i32,
    receiver: Option<mpsc::UnboundedReceiver<Option<(i32, Value)>>>,
    finished: bool,
}

// ---- Approvals (the Durable Object's route) ---------------------------------------------------

async fn approve(
    State(state): State<AppState>,
    Path((project_id, conversation_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match approve_answer(&state, &project_id, &conversation_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `POST …/approve`: `{approval_id, approved, reason?}` for a card in the last answer. The same
/// decisions `POST …/chat` accepts, without resending the whole message.
async fn approve_answer(
    state: &AppState,
    project_id: &str,
    conversation_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    let row = owned_conversation(&client, project_id, user_id, conversation_id).await?;
    let body = v2::read_json(body)?;
    let approval_id = body
        .get("approval_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 100)
        .ok_or_else(|| {
            v2::zod_issue("approval_id", "Invalid input: expected a non-empty string")
        })?;
    let approved = body
        .get("approved")
        .and_then(Value::as_bool)
        .ok_or_else(|| v2::zod_issue("approved", "Invalid input: expected boolean"))?;
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .map(|reason| reason.chars().take(500).collect::<String>());
    let messages = fr_db::assistant::load_messages(&client, &row.id).await?;
    let answer = messages
        .iter()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
        .ok_or_else(|| {
            V2Error::param("Nothing is waiting for approval in this answer.", "message")
        })?;
    let mut decision = json!({
        "id": answer.get("id").cloned().unwrap_or(Value::Null),
        "role": "assistant",
        "parts": [{
            "type": tool_part_type(answer, approval_id),
            "toolCallId": tool_call_id_for(answer, approval_id).unwrap_or_default(),
            "approval": { "id": approval_id, "approved": approved },
        }],
    });
    if let Some(reason) = &reason {
        decision["parts"][0]["approval"]["reason"] = json!(reason);
    }
    let mut answer = answer.clone();
    if apply_approvals(&mut answer, &decision) == 0 {
        return Err(V2Error::param(
            "That change is no longer waiting for an answer.",
            "approval_id",
        ));
    }
    let (tool_call_id, tool_name, input) =
        approval_part(&answer, approval_id).ok_or_else(|| {
            V2Error::param(
                "That change is no longer waiting for an answer.",
                "approval_id",
            )
        })?;
    if approved
        && !fr_db::assistant::claim_tool_run(
            &client,
            &row.id,
            &tool_call_id,
            project_id,
            &tool_name,
            now(state),
        )
        .await?
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            "This change was already approved and run once. Ask again to make it again.",
        ));
    }
    // An approved write runs now, like the Durable Object's `/approve`: its result is in the answer
    // before the next `/chat` continues the conversation. (On a Worker the Durable Object runs it
    // in its `/approve` turn, with [`in_process_tools`].)
    #[cfg(not(target_arch = "wasm32"))]
    if approved && let Some(runtime) = state.assistant_runtime() {
        let actor = crate::v2::audit::AssistantActor {
            user_id: user_id.to_owned(),
            email: Some(user_email(&client, user_id).await?),
            conversation_id: row.id.clone(),
        };
        let executor = executor_for(state, runtime, project_id, actor, now(state));
        let call = ToolCall::new(&tool_call_id, &tool_name, input.clone());
        let event = match executor.execute(&call).await {
            Ok(output) => TurnEvent::ToolOutputAvailable {
                tool_call_id: tool_call_id.clone(),
                output,
            },
            Err(error) => TurnEvent::ToolOutputError {
                tool_call_id: tool_call_id.clone(),
                error_text: error.message,
            },
        };
        apply_events_to_message(&mut answer, &[event]);
    }
    // Persist the decision (and the result); the next `/chat` reads it.
    let mut updated = messages;
    if let Some(last) = updated
        .iter_mut()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
    {
        *last = answer;
    }
    fr_db::assistant::save_messages(&client, &row.id, &updated, now(state)).await?;
    Ok(json!({
        "object": "ai_approval",
        "conversation_id": row.id,
        "tool_call_id": tool_call_id,
        "tool_name": tool_name,
        "approval": { "id": approval_id, "approved": approved, "reason": reason },
        "input": input,
        "status": if approved { "approved" } else { "denied" },
    }))
}

fn approval_part(answer: &Value, approval_id: &str) -> Option<(String, String, Value)> {
    answer
        .get("parts")?
        .as_array()?
        .iter()
        .find(|part| {
            part.get("approval")
                .and_then(|approval| approval.get("id"))
                .and_then(Value::as_str)
                == Some(approval_id)
        })
        .and_then(|part| {
            let name = part
                .get("type")
                .and_then(Value::as_str)?
                .strip_prefix("tool-")?
                .to_owned();
            Some((
                part.get("toolCallId").and_then(Value::as_str)?.to_owned(),
                name,
                part.get("input").cloned().unwrap_or(Value::Null),
            ))
        })
}

fn tool_part_type(answer: &Value, approval_id: &str) -> Value {
    answer
        .get("parts")
        .and_then(Value::as_array)
        .and_then(|parts| {
            parts.iter().find(|part| {
                part.get("approval")
                    .and_then(|approval| approval.get("id"))
                    .and_then(Value::as_str)
                    == Some(approval_id)
            })
        })
        .and_then(|part| part.get("type"))
        .cloned()
        .unwrap_or_else(|| json!("tool-unknown"))
}

fn tool_call_id_for(answer: &Value, approval_id: &str) -> Option<String> {
    answer
        .get("parts")
        .and_then(Value::as_array)?
        .iter()
        .find(|part| {
            part.get("approval")
                .and_then(|approval| approval.get("id"))
                .and_then(Value::as_str)
                == Some(approval_id)
        })
        .and_then(|part| part.get("toolCallId").and_then(Value::as_str))
        .map(str::to_owned)
}

// ---- Mentions ---------------------------------------------------------------------------------

async fn mentions(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Response {
    match mentions_answer(&state, &project_id, &query, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn mentions_answer(
    state: &AppState,
    project_id: &str,
    query: &[(String, String)],
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, role) = require_user(&principal)?;
    let q = v2::first(query, "q")
        .unwrap_or("")
        .trim()
        .chars()
        .take(100)
        .collect::<String>();
    let mut items: Vec<Value> = Vec::new();
    let prole = Principal::User {
        user_id: user_id.to_owned(),
        role: role.to_owned(),
        permissions: match &principal {
            Principal::User { permissions, .. } => permissions.clone(),
            Principal::Key { .. } => None,
        },
    };
    if v2::allows(&prole, "customer_information:customers:read") {
        for row in fr_db::assistant::mention_customers(&client, project_id, &q).await? {
            items.push(
                json!({ "type": row.kind, "id": row.id, "label": row.label, "detail": row.detail }),
            );
        }
    }
    if v2::allows(&prole, "project_configuration:offerings:read") {
        for row in fr_db::assistant::mention_offerings(&client, project_id, &q).await? {
            items.push(
                json!({ "type": row.kind, "id": row.id, "label": row.label, "detail": row.detail }),
            );
        }
    }
    if v2::allows(&prole, "charts_metrics:charts:read") {
        let needle = q.to_lowercase();
        for chart in fr_charts::catalog::charts()
            .iter()
            .filter(|chart| {
                needle.is_empty()
                    || chart.name.contains(&needle)
                    || chart.display_name.to_lowercase().contains(&needle)
            })
            .take(5)
        {
            items.push(json!({
                "type": "chart",
                "id": chart.name,
                "label": chart.display_name,
                "detail": "Chart",
            }));
        }
    }
    Ok(json!({ "object": "list", "items": items }))
}

// ---- Files ------------------------------------------------------------------------------------

async fn upload(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match upload_answer(&state, &project_id, &query, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn upload_answer(
    state: &AppState,
    project_id: &str,
    query: &[(String, String)],
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (user_id, _) = require_user(&principal)?;
    require_runtime(state)?;
    let raw_name = v2::first(query, "name").unwrap_or("attachment");
    let name: String = raw_name
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect();
    let name = if name.is_empty() {
        "attachment".to_owned()
    } else {
        name
    };
    let declared = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let storekit = is_storekit_name(&name);
    let max = if storekit { MAX_STOREKIT } else { MAX_IMAGE };
    if let Some(length) = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        && length > max
    {
        return Err(V2Error::param(
            if storekit {
                "A .storekit file can be at most 1 MB."
            } else {
                "An image can be at most 5 MB."
            },
            "body",
        ));
    }
    if !fr_db::rate_limit::hit(
        &client,
        &format!("ai-upload:{user_id}"),
        UPLOADS_PER_HOUR,
        3_600_000,
        now(state),
    )
    .await?
    {
        return Err(V2Error::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            format!("You can attach {UPLOADS_PER_HOUR} files an hour. Try again later."),
        ));
    }
    if body.is_empty() {
        return Err(V2Error::param("The file is empty.", "body"));
    }
    let mut storekit_config: Option<fr_core::StoreKitConfig> = None;
    let media_type: &str;
    if storekit {
        if body.len() > MAX_STOREKIT {
            return Err(V2Error::param(
                "A .storekit file can be at most 1 MB.",
                "body",
            ));
        }
        let text = String::from_utf8_lossy(body);
        storekit_config = Some(
            fr_core::parse_store_kit_config(&text)
                .map_err(|error| V2Error::param(error.to_string(), "body"))?,
        );
        media_type = "application/x-storekit+json";
    } else if let Some((declared_type, magic)) = IMAGE_TYPES
        .iter()
        .find(|(media_type, _)| *media_type == declared)
    {
        if body.len() > MAX_IMAGE {
            return Err(V2Error::param("An image can be at most 5 MB.", "body"));
        }
        if !matches_magic(body, magic, declared_type) {
            return Err(V2Error::param(
                format!(
                    "This file is not a {} image.",
                    declared_type
                        .strip_prefix("image/")
                        .unwrap_or("")
                        .to_ascii_uppercase()
                ),
                "body",
            ));
        }
        media_type = declared_type;
    } else {
        return Err(V2Error::param(
            "Attach a PNG, JPEG, WebP or GIF image, or a .storekit file.",
            "content-type",
        ));
    }
    let id = new_id("aif", 16)?;
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(body);
    fr_db::assistant::insert_file(
        &client,
        &id,
        project_id,
        user_id,
        &name,
        media_type,
        body.len(),
        &data,
        now(state),
    )
    .await?;
    let mut answer = json!({
        "object": "ai_file",
        "id": id,
        "name": name,
        "media_type": media_type,
        "size": body.len(),
        "url": fr_assistant::parts::file_url(project_id, &id),
    });
    if let Some(config) = storekit_config {
        answer["storekit"] = serde_json::to_value(config).unwrap_or(Value::Null);
    }
    Ok(answer)
}

fn is_storekit_name(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".storekit")
}

/// The leading bytes of each image type, so a file is what its content type says.
fn matches_magic(bytes: &[u8], magic: &[u8], media_type: &str) -> bool {
    if media_type == "image/webp" {
        return bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
    }
    bytes.starts_with(magic)
}

async fn download(
    State(state): State<AppState>,
    Path((project_id, file_id)): Path<(String, String)>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Response {
    match download_answer(&state, &project_id, &file_id, &query, &headers).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn download_answer(
    state: &AppState,
    project_id: &str,
    file_id: &str,
    query: &[(String, String)],
    headers: &HeaderMap,
) -> Result<Response, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    require_conversation_user(&principal)?;
    let file = fr_db::assistant::find_file(&client, project_id, file_id)
        .await?
        .ok_or_else(|| v2::not_found("File"))?;
    let format = v2::first(query, "format");
    if matches!(format, Some("text") | Some("storekit")) {
        if file.media_type.starts_with("image/") {
            return Err(V2Error::param("This file is an image.", "format"));
        }
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file.data_base64.as_bytes())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if format == Some("text") {
            return Ok((
                StatusCode::OK,
                Json(json!({ "object": "ai_file_text", "id": file.id, "name": file.name, "text": text })),
            )
                .into_response());
        }
        let parsed = fr_core::parse_store_kit_config(&text)
            .map_err(|error| V2Error::param(error.to_string(), "format"))?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "object": "ai_file_storekit",
                "id": file.id,
                "name": file.name,
                "storekit": serde_json::to_value(parsed).unwrap_or(Value::Null),
            })),
        )
            .into_response());
    }
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(file.data_base64.as_bytes())
        .unwrap_or_default();
    let image = file.media_type.starts_with("image/");
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(
            axum::http::header::CONTENT_TYPE,
            if image {
                file.media_type.clone()
            } else {
                "application/octet-stream".to_owned()
            },
        )
        .header(axum::http::header::CACHE_CONTROL, "private, max-age=86400")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "default-src 'none'; sandbox");
    if !image {
        let filename: String = file
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        response = response.header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        );
    }
    response.body(Body::from(bytes)).map_err(V2Error::internal)
}

// ---- A parsed .storekit file ---------------------------------------------------------------

async fn storekit(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match storekit_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn storekit_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (_client, principal) = authorize(state, headers, project_id, None).await?;
    require_user(&principal)?;
    let declared = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if declared > MAX_STOREKIT {
        return Err(V2Error::param(
            "A .storekit file can be at most 1 MB.",
            "body",
        ));
    }
    let text = String::from_utf8_lossy(body);
    if text.len() > MAX_STOREKIT {
        return Err(V2Error::param(
            "A .storekit file can be at most 1 MB.",
            "body",
        ));
    }
    match fr_core::parse_store_kit_config(&text) {
        Ok(config) => {
            let mut out =
                serde_json::to_value(&config).unwrap_or_else(|_| Value::Object(Map::new()));
            if let Value::Object(map) = &mut out {
                map.insert("object".to_owned(), json!("storekit_config"));
            }
            Ok(out)
        }
        Err(error) => Err(V2Error::param(error.to_string(), "body")),
    }
}

// ---- First-sale card -------------------------------------------------------------------------

async fn first_sale(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match first_sale_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn first_sale_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    require_user(&principal)?;
    let card = client
        .query_opt(
            "select id, data from ai_share_cards where project_id = $1 and kind = 'first_sale' \
             limit 1",
            &[&project_id],
        )
        .await?;
    let dismissed: Option<DateTime<Utc>> = client
        .query_one(
            "select first_sale_dismissed_at from projects where id = $1",
            &[&project_id],
        )
        .await?
        .get(0);
    let Some(row) = card else {
        return Ok(json!({ "object": "first_sale", "card": null }));
    };
    let data: Value = row.get(1);
    if data.get("skipped") == Some(&Value::Bool(true)) {
        return Ok(json!({ "object": "first_sale", "card": null }));
    }
    let id: String = row.get(0);
    let origin = state
        .api_url()
        .or_else(|| state.public_url())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
        .trim_end_matches('/')
        .to_owned();
    let mut card = data;
    if let Value::Object(map) = &mut card {
        map.insert("id".to_owned(), json!(id));
        map.insert(
            "share_url".to_owned(),
            json!(format!("{origin}/share/first-sale/{id}")),
        );
        map.insert(
            "image_url".to_owned(),
            json!(format!("{origin}/share/first-sale/{id}.svg")),
        );
        map.insert("dismissed".to_owned(), json!(dismissed.is_some()));
    }
    Ok(json!({ "object": "first_sale", "card": card }))
}

async fn first_sale_dismiss(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match first_sale_dismiss_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn first_sale_dismiss_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(state, headers, project_id, None).await?;
    let (_, role) = require_user(&principal)?;
    if role == "viewer" {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
        ));
    }
    client
        .execute(
            "update projects set first_sale_dismissed_at = $2 where id = $1",
            &[&project_id, &now(state)],
        )
        .await?;
    Ok(json!({ "object": "first_sale", "dismissed": true }))
}

// ---- AI growth insights ----------------------------------------------------------------------

async fn insights(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match insights_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn insights_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(
        state,
        headers,
        project_id,
        Some("charts_metrics:charts:read"),
    )
    .await?;
    let now = now(state);
    let week = week_of(now);
    let access: String = client
        .query_one(
            "select ai_access from projects where id = $1",
            &[&project_id],
        )
        .await?
        .get(0);
    let (role, user_id) = match &principal {
        Principal::User { user_id, role, .. } => (role.clone(), Some(user_id.clone())),
        Principal::Key { .. } => ("api_key".to_owned(), None),
    };
    let scope = assistant_scope(AiAccess::from_db(&access), &role);
    let rows = fr_db::insights::recent_rows(&client, project_id).await?;
    let current = rows.iter().find(|row| row.week == week);
    let ready = rows.iter().find(|row| row.status == "ready");
    let mut subscribed: Option<bool> = None;
    if let Some(user_id) = &user_id {
        subscribed = Some(
            client
                .query_one(
                    "select insights_emails from users where id = $1",
                    &[&user_id],
                )
                .await?
                .get(0),
        );
    }
    let runtime = state.assistant_runtime().is_some();
    let available = runtime && scope.can_read;
    let reason = if runtime {
        scope.reason
    } else {
        Some("No model is configured on this server.")
    };
    Ok(json!({
        "object": "ai_insights",
        "available": available,
        "reason": reason,
        "week": week,
        "status": current.map(|row| row.status.clone()).unwrap_or_else(|| "none".to_owned()),
        "error": current.filter(|row| row.status == "error").and_then(|row| row.error.clone()),
        "insights_week": ready.map(|row| row.week.clone()),
        "stale": ready.is_some_and(|row| row.week != week),
        "generated_at": ready.and_then(|row| row.generated_at).map(|at| at.timestamp_millis()),
        "provider": ready.and_then(|row| row.provider.clone()),
        "model": ready.and_then(|row| row.model.clone()),
        "insights": ready.map(|row| row.insights.clone()).unwrap_or_else(|| json!([])),
        "can_refresh": available && role != "viewer" && role != "api_key",
        "digest": {
            "available": state.insights_digest_enabled() && runtime,
            "subscribed": subscribed,
        },
    }))
}

async fn insights_refresh(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match insights_refresh_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn insights_refresh_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let (client, principal) = authorize(
        state,
        headers,
        project_id,
        Some("charts_metrics:charts:read"),
    )
    .await?;
    let (user_id, role) = require_user(&principal)?;
    if role == "viewer" {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
        ));
    }
    let caps = require_runtime(state)?.caps;
    let now = now(state);
    let rows = fr_db::insights::recent_rows(&client, project_id).await?;
    if let Some(current) = rows.iter().find(|row| row.week == week_of(now))
        && current.status == "ready"
        && current
            .generated_at
            .is_some_and(|at| now.timestamp_millis() - at.timestamp_millis() < 3_600_000)
    {
        return Err(V2Error::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "These insights were written less than an hour ago. Refresh again later.",
        ));
    }
    // The Refresh is one FullRevenue AI turn: the same minute, daily-turn and token caps as a
    // question in the chat apply before any generation starts.
    let day = fr_assistant::caps::day_of(now);
    if let Some(refusal) = fr_db::assistant::start_turn(
        &client,
        &super::assistant::turn_caps(&caps),
        user_id,
        project_id,
        &day,
        now,
    )
    .await?
    {
        return Err(V2Error::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            refusal,
        ));
    }
    generate_insights(state, &client, project_id, user_id, role, now).await?;
    insights_answer(state, project_id, headers).await
}

/// Runs one generation. On the host the handler awaits it; in a Worker `worker::Fetch`'s future is
/// not `Send`, so it runs on the local task queue and the handler (which must stay `Send` for
/// axum) waits on a channel, keeping the request open until the digest is stored.
#[cfg(not(target_arch = "wasm32"))]
async fn generate_insights(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    user_id: &str,
    role: &str,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    let runtime = require_runtime(state)?;
    super::insights::generate(&Generation {
        client,
        state,
        project_id,
        user_id,
        role,
        now,
        runtime,
    })
    .await
}

#[cfg(target_arch = "wasm32")]
async fn generate_insights(
    state: &AppState,
    _client: &fr_db::Client,
    project_id: &str,
    user_id: &str,
    role: &str,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    let state = state.clone();
    let project_id = project_id.to_owned();
    let user_id = user_id.to_owned();
    let role = role.to_owned();
    let (sender, receiver) = futures::channel::oneshot::channel();
    wasm_bindgen_futures::spawn_local(async move {
        // A Worker's fetch future is not `Send`, so this task opens its own client: D1 ignores the
        // URL and `database` hands out the binding installed at startup.
        let result = async {
            let client = super::database(&state).await?;
            let runtime = state
                .assistant_runtime()
                .expect("require_runtime checked the model");
            super::insights::generate(&Generation {
                client: &client,
                state: &state,
                project_id: &project_id,
                user_id: &user_id,
                role: &role,
                now,
                runtime,
            })
            .await
        }
        .await;
        let _ = sender.send(result);
    });
    receiver
        .await
        .map_err(|_| V2Error::internal("the insights task ended without an answer"))?
}
