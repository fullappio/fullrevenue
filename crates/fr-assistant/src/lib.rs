//! `fr-assistant`: FullRevenue AI on Rust (spike S2 + the model/turn loop).
//!
//! `AssistantAgent` (the Durable Object) proved the Cloudflare Durable Object half: SQLite storage
//! (`ctx.storage.sql`), WebSocket **hibernation** handlers, and a resumable-by-history chat. This
//! crate now also carries the half that decides what to say:
//!
//! | Module | What it ports (`apps/server/src/services/assistant/…`) |
//! |---|---|
//! | [`providers`] | `models.ts` + `ai-gateway.ts`: provider choice, model ids, request bodies for the AI Gateway, OpenAI, Anthropic and Workers AI |
//! | [`prompt`] | `instructionsFor`, `firstName`, `titleFrom` |
//! | [`history`] | `modelWindow`: the last 60 user/assistant turns, starting at a user message |
//! | [`caps`] | `limits.ts` as pure arithmetic: per person/minute/day, per project and per server |
//! | [`sse`] | the incremental SSE decoder every provider needs |
//! | [`dialect`] | provider stream chunks → one canonical event stream |
//! | [`tools`] | tool specs, the executor seam, approval ids and `compactResult` (redaction, readable dates, 12,000-character cut) |
//! | [`turn`] | `runAssistantTurn` + `streamText`: at most 8 steps, tool calls and results, approvals, stop, errors, usage |
//! | [`wire`] | the AI SDK UI message stream the dashboard reads (`text-delta`, tool cards, approvals, `finish`, `error`) |
//! | [`transport`] | the [`ModelTransport`] seam and its scripted test double |
//! | [`access`] | `access.ts`: the project's AI setting and the person's role decide read/write/tools |
//! | [`store`] | the Durable Object's storage contract (`AssistantStore`) and `MemoryStore` for tests |
//! | [`chat`] | the pipeline shared by `/chat`, `/approve` and the socket: refuse, claim approvals, persist, stream |
//! | [`fake`] | the deterministic model/executor/catalog behind `FULLREVENUE_ASSISTANT_FAKE=1` |
//! | [`sql`] | every SQLite statement, binding and row decoder |
//! | [`native`] | `reqwest` on the host (self-host binary, tests that want a real client) |
//! | `worker_transport` | `worker::Fetch` and the `AI` binding on wasm32 |
//! | `model`, `protocol`, `agent` | the wire types, route matching and the Durable Object itself (wasm32 only) |
//!
//! Nothing here reads the clock, opens a socket or touches a database on its own: a turn takes
//! today's [`caps::UsageToday`], a [`chrono::DateTime`] (in [`prompt::instructions`]) and a
//! [`transport::ModelTransport`], and returns the usage to persist. That is what lets the tests
//! cover eight steps, approval replays, stop, timeouts, malformed streams and caps with no
//! network and no workerd.
//!
//! # The turn, end to end
//!
//! ```text
//! caps::start_turn ──refused──▶ error chunk, no model call
//!        │ ok
//!        ▼
//! approvals from the last answer ──▶ tool result / denied, before the model sees the turn
//!        ▼
//! ┌─ step 1..=8 ─────────────────────────────────────────────────────────────┐
//! │ transport.send ─▶ sse::SseDecoder ─▶ dialect::StreamDecoder              │
//! │      │ text ──────────────────────▶ text-start/delta/end                  │
//! │      │ tool call ─────────────────▶ tool-input-* ─▶ ToolExecutor         │
//! │      │                                 │ read  ─▶ tool-output-available  │
//! │      │                                 └ write ─▶ tool-approval-request  │
//! │      │ usage ─▶ caps::add_tokens (stop after the step that crosses a cap) │
//! │      └ finish-step, then the model reads the tool results next step       │
//! └───────────────────────────────────────────────────────────────────────────┘
//!        ▼
//! finish(reason) | abort | error ──▶ wire::UiChunk ──▶ SSE `data: …` + `data: [DONE]`
//! ```
//!
//! `agent` is wasm32-only: `#[durable_object]` expands to `#[wasm_bindgen]` class bindings, which
//! do not compile for the host. It serves `POST /chat`, `POST /approve`, `GET /usage`,
//! `GET /approvals` and `GET`/`POST /messages` under `/agents/assistant/{id}`, plus the
//! hibernation-safe WebSocket. Everything testable without a runtime lives in the other modules,
//! so `cargo test -p fr-assistant` runs natively; the socket handshake, `SqlStorage` execution and
//! the Worker's dispatch need workerd (listed in the README).

#![forbid(unsafe_code)]

pub mod access;
#[cfg(target_arch = "wasm32")]
pub mod agent;
pub mod caps;
pub mod chat;
pub mod dialect;
pub mod fake;
pub mod history;
pub mod http_tools;
pub mod model;
#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
pub mod native;
pub mod parts;
pub mod prompt;
pub mod protocol;
pub mod providers;
pub mod runtime;
pub mod sql;
pub mod sse;
pub mod store;
pub mod tools;
pub mod transport;
pub mod turn;
pub mod wire;
#[cfg(target_arch = "wasm32")]
pub mod worker_transport;

pub use access::{AiAccess, AssistantScope, allowed_tools, assistant_scope};
#[cfg(target_arch = "wasm32")]
pub use agent::AssistantAgent;
pub use caps::{AssistantCaps, CapRefusal, CapSubject, TokenUsage, Usage, UsageToday};
pub use chat::{
    ApprovalRequest, ChatError, ChatRequest, ChatResult, ChatService, MinuteUsage, UsageView,
    approval_json, usage_view,
};
pub use dialect::{FinishReason, ProviderEvent, StreamDecoder, StreamError};
pub use fake::{DemoExecutor, DemoTransport, demo_model, demo_tools};
pub use history::{
    ChatMessage, ChatRole, ImagePart, MODEL_MESSAGES, drop_incomplete_tool_calls, model_window,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "native-http"))]
pub use http_tools::ReqwestApiTransport;
#[cfg(target_arch = "wasm32")]
pub use http_tools::WorkerFetchApiTransport;
pub use http_tools::{
    ApiAuth, ApiMethod, ApiRequest, ApiResponse, ApiToolExecutor, ApiTransport, HttpToolExecutor,
    api_tools,
};
pub use model::{
    ClientEvent, HistoryQuery, Message, MessageError, NewMessage, Role, ServerEvent, timestamp_iso,
    validate_content,
};
pub use parts::{
    AttachmentText, apply_approvals, apply_events_to_message, assistant_message_from_events,
    file_id_in_url, file_url, transcript_from_ui, transcript_with,
};
pub use prompt::{PromptContext, Role as PromptRole, first_name, instructions, title_from};
pub use providers::{AssistantModel, ChosenModel, Provider, assistant_model_from_env};
pub use runtime::{AssistantRuntime, ExecutorHandle, TransportHandle};
pub use sse::{SseDecoder, SseError, SseEvent};
pub use store::{
    ApprovalStatus, AssistantStore, MemoryStore, Owner, PendingApproval, StoreError, project_key,
    usage_keys, user_key,
};
pub use tools::{
    MAX_TOOL_RESULT_CHARS, ToolCall, ToolError, ToolExecutor, ToolSpec, approval_id,
    compact_result, redact_secrets,
};
pub use transport::{ModelResponse, ModelTransport, TransportError};
pub use turn::{
    Approval, ApprovalDecision, CancelFlag, Cancellation, MAX_OUTPUT_TOKENS, MAX_STEPS,
    NotCancelled, TurnContext, TurnInput, TurnOutcome, TurnStatus, run_turn,
};
pub use wire::{DONE_FRAME, SSE_HEADERS, TurnEvent, UiChunk, coalesce, encode_events};
