//! The Durable Object: SQLite storage, the AI SDK chat routes and the hibernation-safe WebSocket.
//!
//! workers-rs surface used (worker 0.9.0, verified against the crate source):
//!
//! | Workers API | Rust |
//! |---|---|
//! | `export class AssistantAgent` | `#[durable_object(websocket)] pub struct AssistantAgent` |
//! | `ctx.storage.sql.exec(sql, ...bind)` | `state.storage().sql().exec(sql, bindings)` |
//! | `ctx.acceptWebSocket(server)` | `state.accept_web_socket(&pair.server)` |
//! | `ctx.getWebSockets()` | `state.get_websockets()` |
//! | `webSocketMessage(ws, msg)` | `DurableObject::websocket_message(&self, ws, msg)` |
//! | `webSocketClose(ws, code, reason, clean)` | `DurableObject::websocket_close(...)` |
//! | `new Response(null, {status:101, webSocket: client})` | `Response::from_websocket(pair.client)` |
//! | `ctx.blockConcurrencyWhile(fn)` | `state.block_concurrency_while(fut)` (the constructor idiom) |
//!
//! The object is reached at `/agents/assistant/{id}` by the Worker and serves:
//!
//! | Route | Response |
//! |---|---|
//! | `POST …/chat` `{message, model?, toolApprovals?}` | an AI SDK UI message stream over SSE (`wire::encode_events`) |
//! | `POST …/approve` `{approvalId, approved, reason?}` | the continuation, as the same SSE stream |
//! | `GET …/usage` | today's turns/tokens per person, project and server, this minute, and the caps |
//! | `GET …/approvals?status=pending` | the approval cards |
//! | `POST …/messages` | append a display message (also into the model transcript) |
//! | `GET …/messages?limit=50` | the stored chat |
//! | any `…` with `Upgrade: websocket` | `101`; `ready`, then `chat`/`approve` frames stream UI chunks |
//!
//! The chat pipeline itself is in [`crate::chat`], the SQL in [`crate::sql`] and the in-memory
//! store in [`crate::store`]; this module is only the adapter. That is why the tests can prove the
//! SQL, usage, approvals and streaming without workerd. What still needs workerd: the socket
//! handshake, `SqlStorage` execution, and the Worker's `fetch` dispatch.
//!
//! Tools: the Worker installs a [`ToolBackendFactory`] at start ([`set_tool_backend`]) that builds
//! the REST API v2 tools (`api_tools`) over its own router in process, the executor the self-host
//! server's chat uses. `/approve` claims the approval and the turn runs the approved call through
//! that executor before the model continues, so the write happens on approval like the self-host
//! `approve` route.

use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Utc};
use serde_json::json;
use worker::{
    DurableObject, Env, Request, Response, ResponseBody, Result, SqlStorage, SqlStorageValue,
    State, WebSocket, WebSocketIncomingMessage, WebSocketPair, durable_object,
};

use crate::caps::{AssistantCaps, UsageToday, caps_from_env};
use crate::chat::{
    ApprovalRequest, ChatError, ChatRequest, ChatResult, ChatService, approval_json, usage_view,
};
use crate::fake::{DemoExecutor, DemoTransport, demo_model, demo_tools};
use crate::history::ChatMessage;
use crate::model::{
    ClientEvent, HistoryQuery, Message, NewMessage, Role, ServerEvent, timestamp_iso,
    validate_content,
};
use crate::providers::{AssistantModel, ModelRequest, Provider, assistant_model_from_env};
use crate::runtime::{BoxedExecutor, ExecutorHandle};
use crate::sql;
use crate::store::{
    ApprovalStatus, AssistantStore, Owner, PendingApproval, StoreError, StoreResult, usage_keys,
};
use crate::transport::{ModelTransport, TransportError};
use crate::wire::{SSE_HEADERS, TurnEvent, encode_events};
use crate::worker_transport::{WorkerFetchTransport, WorkersAiTransport};

/// The FullRevenue AI conversation object.
/// The REST API tools a conversation offers and the executor that runs them. The Worker builds both
/// over its own router in process (the same `HttpToolExecutor` the self-host server uses), so an
/// approved write runs inside this object's `/approve` turn, before the model continues.
pub struct ToolBackend {
    pub tools: Vec<crate::tools::ToolSpec>,
    pub executor: Arc<dyn ExecutorHandle>,
}

/// Builds the [`ToolBackend`] for one owner and conversation (the object name); `None` leaves the
/// conversation without tools.
pub type ToolBackendFactory = fn(&Env, &Owner, &str, DateTime<Utc>) -> Option<ToolBackend>;

static TOOL_BACKEND: OnceLock<ToolBackendFactory> = OnceLock::new();

/// Install the factory once per isolate (the Worker's `#[event(start)]`). A second call is ignored.
pub fn set_tool_backend(factory: ToolBackendFactory) {
    let _ = TOOL_BACKEND.set(factory);
}

#[durable_object(websocket)]
pub struct AssistantAgent {
    state: State,
    env: Env,
}

impl AssistantAgent {
    /// The Worker's `ASSISTANT` binding creates these; the name is what `/agents/assistant/{id}`
    /// addresses (`ObjectNamespace::id_from_name`), so it is stable across hibernation.
    pub fn object_name(&self) -> String {
        let id = self.state.id();
        id.name().unwrap_or_else(|| id.to_string())
    }

    /// Create every table if this object has never been used. `IF NOT EXISTS` makes it a no-op
    /// after the first call, so every event can call it.
    fn ensure_schema(&self) -> Result<()> {
        let storage = self.state.storage().sql();
        for statement in sql::SCHEMA {
            storage.exec(statement, Vec::new())?;
        }
        Ok(())
    }

    fn store(&self) -> SqliteStore {
        SqliteStore {
            sql: self.state.storage().sql(),
        }
    }

    fn now(&self) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp_millis(worker::Date::now().as_millis() as i64)
            .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
    }

    fn fake(&self) -> bool {
        let value = self
            .env
            .var("FULLREVENUE_ASSISTANT_FAKE")
            .ok()
            .map(|value| value.to_string());
        value.as_deref().map(str::trim) == Some("1")
    }

    fn caps(&self) -> AssistantCaps {
        let raw = self
            .env
            .var("FULLREVENUE_ASSISTANT_CAPS")
            .ok()
            .map(|value| value.to_string());
        caps_from_env(raw.as_deref())
    }

    fn model(&self) -> Option<AssistantModel> {
        if self.fake() {
            return Some(demo_model());
        }
        let env = &self.env;
        let chosen = assistant_model_from_env(
            |name| env.var(name).ok().map(|value| value.to_string()),
            env.ai("AI").is_ok(),
        )?;
        for warning in &chosen.warnings {
            worker::console_warn!("assistant: {warning}");
        }
        Some(chosen.model)
    }

    /// The real tools for this owner: the Worker's in-process REST API executor. The demo, a local
    /// owner (no Worker headers, so no real project) and a Worker that installed no factory get none.
    fn tool_backend(&self, owner: &Owner) -> Option<ToolBackend> {
        if self.fake() || *owner == Owner::local(&self.object_name()) {
            return None;
        }
        let factory = TOOL_BACKEND.get()?;
        factory(&self.env, owner, &self.object_name(), self.now())
    }

    fn transport(
        &self,
        model: &AssistantModel,
    ) -> std::result::Result<RuntimeTransport, TransportError> {
        if self.fake() {
            return Ok(RuntimeTransport::Demo(DemoTransport::new()));
        }
        match model.provider {
            Provider::WorkersAi => {
                WorkersAiTransport::new(&self.env, "AI").map(RuntimeTransport::WorkersAi)
            }
            _ => Ok(RuntimeTransport::Fetch(WorkerFetchTransport::new())),
        }
    }

    /// The owner this conversation belongs to. The first set of headers wins and is stored; a later
    /// request that names a different user or project is refused. Without headers (local dev) the
    /// object uses a local owner. The Worker is responsible for authenticating the session and
    /// setting these headers; doing that at the Worker route is a documented gap.
    fn owner_for(&self, req: &Request) -> std::result::Result<Owner, Response> {
        let store = self.store();
        let header_user = header(req, "x-fullrevenue-ai-user");
        let header_project = header(req, "x-fullrevenue-ai-project");
        match store.owner() {
            Ok(Some(stored)) => {
                if stored.permits(header_user.as_deref(), header_project.as_deref()) {
                    Ok(stored)
                } else {
                    Err(deny(
                        403,
                        "This conversation belongs to another user or project.",
                    ))
                }
            }
            Ok(None) => {
                let mut owner = Owner::local(&self.object_name());
                if let Some(value) = header_user {
                    owner.user_id = value;
                }
                if let Some(value) = header_project {
                    owner.project_id = value;
                }
                if let Some(value) = header(req, "x-fullrevenue-ai-role") {
                    owner.role = value;
                }
                if let Some(value) = header(req, "x-fullrevenue-ai-access") {
                    owner.access = value;
                }
                if let Some(value) = header(req, "x-fullrevenue-ai-user-name") {
                    owner.user_name = Some(value);
                }
                if let Some(value) = header(req, "x-fullrevenue-ai-user-email") {
                    owner.user_email = value;
                }
                if let Some(value) = header(req, "x-fullrevenue-ai-project-name") {
                    owner.project_name = value;
                }
                if let Err(error) = store.save_owner(&owner) {
                    return Err(store_response(error));
                }
                store
                    .owner()
                    .map_err(store_response)?
                    .ok_or_else(|| deny(500, "The conversation owner could not be stored."))
            }
            Err(error) => Err(store_response(error)),
        }
    }

    /// Run one chat/approval request with the selected model, transport and tool catalog.
    async fn run_chat<F>(
        &self,
        owner: &Owner,
        request: ChatRequest,
        emit: &mut F,
    ) -> std::result::Result<ChatResult, ChatError>
    where
        F: FnMut(TurnEvent),
    {
        let Some(model) = self.model() else {
            return Err(ChatError::NoModel);
        };
        let transport = self.transport(&model).map_err(ChatError::Transport)?;
        let caps = self.caps();
        let (catalog, executor) = match self.tool_backend(owner) {
            Some(backend) => (backend.tools, BoxedExecutor::new(backend.executor)),
            None if self.fake() => (demo_tools(), BoxedExecutor::new(Arc::new(DemoExecutor))),
            None => (Vec::new(), BoxedExecutor::new(Arc::new(DemoExecutor))),
        };
        let store = self.store();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &catalog,
            caps: &caps,
            now: self.now(),
            owner,
        };
        service.run(request, emit).await
    }

    // ---- HTTP routes ---------------------------------------------------------------------------

    /// `POST /chat` and `POST /approve`: run the turn (or the approval continuation) and return
    /// its frames as an SSE body. The socket path streams incrementally; this route buffers the
    /// events, which keeps the Durable Object's fetch free of a spawned stream (the live Cloud
    /// path is the WebSocket).
    async fn sse_chat(&self, owner: &Owner, request: ChatRequest) -> Result<Response> {
        let mut events = Vec::new();
        match self
            .run_chat(owner, request, &mut |event| events.push(event))
            .await
        {
            Ok(_) => sse_response(encode_events(&events)),
            // A refusal (no model, AI off) is an error chunk inside a normal stream, like the
            // TypeScript's `refusalResponse`.
            Err(error) if matches!(error, ChatError::NoModel | ChatError::Disabled) => {
                let events = vec![TurnEvent::Error {
                    error_text: error.to_string(),
                }];
                sse_response(encode_events(&events))
            }
            Err(error) => error_response(error.status(), &error.to_string()),
        }
    }

    fn usage_response(&self, owner: &Owner) -> Result<Response> {
        let store = self.store();
        let caps = self.caps();
        match usage_view(&store, owner, &caps, self.now()) {
            Ok(view) => Response::from_json(&view),
            Err(error) => Ok(store_response(error)),
        }
    }

    fn approvals_response(&self, status: Option<ApprovalStatus>) -> Result<Response> {
        let store = self.store();
        match store.approvals(status) {
            Ok(rows) => Response::from_json(&json!({
                "object": "list",
                "items": rows.iter().map(approval_json).collect::<Vec<_>>(),
                "status": status.map(ApprovalStatus::as_str),
            })),
            Err(error) => Ok(store_response(error)),
        }
    }

    /// `GET /messages` → `{"object","messages","count","limit"}`.
    fn list_messages(&self, limit: Option<&str>) -> Result<Response> {
        let query = HistoryQuery::from_param(limit);
        let messages = self.store().history(query).map_err(store_error)?;
        Response::from_json(&json!({
            "object": self.object_name(),
            "messages": messages,
            "count": messages.len(),
            "limit": query.limit(),
        }))
    }

    /// `POST /messages`: append a display message (and the model transcript for user/assistant),
    /// broadcast it, and return the stored row. Chats normally arrive through `/chat`; this keeps
    /// the S2 endpoint and lets a client add context by hand.
    fn post_message(&self, body: NewMessage) -> Result<Response> {
        let body = match body.validate() {
            Ok(body) => body,
            Err(error) => return error_response(error.status(), &error.to_string()),
        };
        let created_at = timestamp_iso(worker::Date::now().as_millis() as i64);
        let store = self.store();
        let message = store
            .append_message(body.role, &body.content, &created_at)
            .map_err(store_error)?;
        if matches!(body.role, Role::User | Role::Assistant) {
            let transcript = if body.role == Role::User {
                ChatMessage::user(&body.content)
            } else {
                ChatMessage::assistant(&body.content)
            };
            store
                .append_transcript(&transcript, &created_at)
                .map_err(store_error)?;
        }
        self.broadcast(&ServerEvent::Message {
            message: message.clone(),
        })?;
        Ok(Response::from_json(&message)?.with_status(201))
    }

    /// Accept the upgrade, send the history snapshot, hand the client end back as a 101.
    ///
    /// Every socket is accepted through `ctx.acceptWebSocket`, never `ws.accept()`: that is what
    /// makes the socket survive eviction. The object keeps **no in-memory list** of sockets; after
    /// hibernation `get_websockets()` is the only source of truth.
    fn accept_websocket(&self) -> Result<Response> {
        let ready = ServerEvent::Ready {
            object: self.object_name(),
            messages: self
                .store()
                .history(HistoryQuery::default())
                .map_err(store_error)?,
        };
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        pair.server.send(&ready)?;
        Response::from_websocket(pair.client)
    }

    fn owner_stored(&self) -> std::result::Result<Owner, StoreError> {
        let store = self.store();
        if let Some(owner) = store.owner()? {
            return Ok(owner);
        }
        let owner = Owner::local(&self.object_name());
        store.save_owner(&owner)?;
        store.owner()?.ok_or_else(|| {
            StoreError::Row("the owner row disappeared after it was saved".to_owned())
        })
    }

    /// JSON to every live socket. `get_websockets()` includes hibernated sockets: the runtime
    /// rehydrates the object to deliver the frame, which is the property S2 proved.
    fn broadcast(&self, event: &ServerEvent) -> Result<()> {
        let payload = serde_json::to_string(event)?;
        for socket in self.state.get_websockets() {
            if let Err(error) = socket.send_with_str(&payload) {
                worker::console_warn!("assistant: dropping a failed websocket send: {error}");
            }
        }
        Ok(())
    }
}

/// The transport chosen for one request: the demo, `worker::Fetch`, or the `AI` binding.
enum RuntimeTransport {
    Demo(DemoTransport),
    Fetch(WorkerFetchTransport),
    WorkersAi(WorkersAiTransport),
}

impl ModelTransport for RuntimeTransport {
    async fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> std::result::Result<crate::transport::ModelResponse, TransportError> {
        match self {
            Self::Demo(transport) => transport.send(model, request).await,
            Self::Fetch(transport) => transport.send(model, request).await,
            Self::WorkersAi(transport) => transport.send(model, request).await,
        }
    }
}

/// The SQLite implementation of [`AssistantStore`], a thin adapter over `ctx.storage.sql`.
struct SqliteStore {
    sql: SqlStorage,
}

impl SqliteStore {
    fn rows(
        &self,
        query: &str,
        bindings: Vec<SqlStorageValue>,
    ) -> StoreResult<Vec<Vec<SqlStorageValue>>> {
        let cursor = self.sql.exec(query, bindings).map_err(backend)?;
        cursor.raw().map(|row| row.map_err(backend)).collect()
    }

    fn one(
        &self,
        query: &str,
        bindings: Vec<SqlStorageValue>,
    ) -> StoreResult<Option<Vec<SqlStorageValue>>> {
        Ok(self.rows(query, bindings)?.into_iter().next())
    }
}

fn backend(error: worker::Error) -> StoreError {
    StoreError::Backend(error.to_string())
}

impl AssistantStore for SqliteStore {
    fn append_message(&self, role: Role, content: &str, created_at: &str) -> StoreResult<Message> {
        let row = self
            .one(
                sql::INSERT_SQL,
                sql::insert_bindings(role, content, created_at),
            )?
            .ok_or_else(|| StoreError::Row("INSERT ... RETURNING gave no row".to_owned()))?;
        sql::decode_message(&row).map_err(|error| StoreError::Row(error.to_string()))
    }

    fn history(&self, query: HistoryQuery) -> StoreResult<Vec<Message>> {
        self.rows(sql::HISTORY_SQL, sql::history_bindings(query))?
            .iter()
            .map(|row| sql::decode_message(row).map_err(|error| StoreError::Row(error.to_string())))
            .collect()
    }

    fn append_transcript(&self, message: &ChatMessage, created_at: &str) -> StoreResult<()> {
        self.rows(
            sql::TRANSCRIPT_INSERT_SQL,
            sql::transcript_bindings(message, created_at),
        )?;
        Ok(())
    }

    fn transcript(&self) -> StoreResult<Vec<ChatMessage>> {
        self.rows(sql::TRANSCRIPT_SELECT_SQL, Vec::new())?
            .iter()
            .map(|row| {
                sql::decode_transcript(row).map_err(|error| StoreError::Row(error.to_string()))
            })
            .collect()
    }

    fn owner(&self) -> StoreResult<Option<Owner>> {
        self.one(sql::OWNER_SELECT_SQL, Vec::new())?
            .map(|row| sql::decode_owner(&row).map_err(|error| StoreError::Row(error.to_string())))
            .transpose()
    }

    fn save_owner(&self, owner: &Owner) -> StoreResult<()> {
        let created_at = timestamp_iso(worker::Date::now().as_millis() as i64);
        self.rows(
            sql::OWNER_INSERT_SQL,
            sql::owner_bindings(owner, &created_at),
        )?;
        Ok(())
    }

    fn usage(&self, day: &str, owner: &Owner) -> StoreResult<UsageToday> {
        let keys = usage_keys(owner);
        let rows = self.rows(
            sql::USAGE_SELECT_SQL,
            sql::usage_select_bindings(day, &keys),
        )?;
        let mut usage = UsageToday::default();
        for row in &rows {
            let (key, value) =
                sql::decode_usage(row).map_err(|error| StoreError::Row(error.to_string()))?;
            if key == keys[0] {
                usage.user = value;
            } else if key == keys[1] {
                usage.project = value;
            } else if key == keys[2] {
                usage.server = value;
            }
        }
        Ok(usage)
    }

    fn save_usage(&self, day: &str, owner: &Owner, usage: UsageToday) -> StoreResult<()> {
        let updated_at = timestamp_iso(worker::Date::now().as_millis() as i64);
        let keys = usage_keys(owner);
        for (key, value) in [
            (&keys[0], usage.user),
            (&keys[1], usage.project),
            (&keys[2], usage.server),
        ] {
            self.rows(
                sql::USAGE_UPSERT_SQL,
                sql::usage_bindings(day, key, value, &updated_at),
            )?;
        }
        Ok(())
    }

    fn minute_turns(&self, minute: &str, key: &str) -> StoreResult<u64> {
        match self.one(sql::MINUTE_SELECT_SQL, sql::minute_bindings(minute, key))? {
            Some(row) => {
                sql::decode_turns(&row).map_err(|error| StoreError::Row(error.to_string()))
            }
            None => Ok(0),
        }
    }

    fn bump_minute(&self, minute: &str, key: &str, _now: &str) -> StoreResult<u64> {
        let row = self
            .one(sql::MINUTE_BUMP_SQL, sql::minute_bindings(minute, key))?
            .ok_or_else(|| StoreError::Row("the minute counter returned no row".to_owned()))?;
        sql::decode_turns(&row).map_err(|error| StoreError::Row(error.to_string()))
    }

    fn save_approvals(&self, approvals: &[PendingApproval]) -> StoreResult<()> {
        for approval in approvals {
            self.rows(sql::APPROVAL_INSERT_SQL, sql::approval_bindings(approval))?;
        }
        Ok(())
    }

    fn approvals(&self, status: Option<ApprovalStatus>) -> StoreResult<Vec<PendingApproval>> {
        let (query, bindings) = match status {
            Some(status) => (
                sql::APPROVALS_BY_STATUS_SQL,
                sql::approval_status_bindings(status),
            ),
            None => (sql::APPROVALS_ALL_SQL, Vec::new()),
        };
        self.rows(query, bindings)?
            .iter()
            .map(|row| {
                sql::decode_approval(row).map_err(|error| StoreError::Row(error.to_string()))
            })
            .collect()
    }

    fn approval(&self, approval_id: &str) -> StoreResult<Option<PendingApproval>> {
        self.one(
            sql::APPROVAL_SELECT_SQL,
            sql::approval_id_bindings(approval_id),
        )?
        .map(|row| sql::decode_approval(&row).map_err(|error| StoreError::Row(error.to_string())))
        .transpose()
    }

    fn decide_approval(
        &self,
        approval_id: &str,
        status: ApprovalStatus,
        reason: Option<&str>,
        now: &str,
    ) -> StoreResult<bool> {
        let rows = self.rows(
            sql::APPROVAL_DECIDE_SQL,
            sql::decide_bindings(approval_id, status, reason, now),
        )?;
        Ok(!rows.is_empty())
    }
}

impl DurableObject for AssistantAgent {
    fn new(state: State, env: Env) -> Self {
        // Async constructor: `blockConcurrencyWhile` gates every event until the schema exists.
        let storage = state.storage();
        let _init = state.block_concurrency_while(async move {
            for statement in sql::SCHEMA {
                if let Err(error) = storage.sql().exec(statement, Vec::new()) {
                    // Returning Err would reset the object in a loop; log and let the first
                    // request surface the real error with its SQL statement.
                    worker::console_error!("assistant: schema init failed: {error}");
                }
            }
            Ok(())
        });
        Self { state, env }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        self.ensure_schema()?;
        let upgrade = req.headers().get("Upgrade")?;
        if crate::protocol::is_websocket_upgrade(upgrade) {
            let owner = match self.owner_for(&req) {
                Ok(owner) => owner,
                Err(response) => return Ok(response),
            };
            let _ = owner;
            return self.accept_websocket();
        }

        let method = req.method().clone();
        let url = req.url()?;
        let path = url.path().to_owned();
        let limit = url
            .query_pairs()
            .find(|(key, _)| key == "limit")
            .map(|(_, value)| value.into_owned());
        let status = url
            .query_pairs()
            .find(|(key, _)| key == "status")
            .map(|(_, value)| value.into_owned());

        // Every route after the upgrade check belongs to one owner; a request naming another
        // user or project is refused before it can read or write anything.
        let owner = match self.owner_for(&req) {
            Ok(owner) => owner,
            Err(response) => return Ok(response),
        };

        if crate::protocol::is_messages_path(&path) {
            return match method {
                worker::Method::Get => self.list_messages(limit.as_deref()),
                worker::Method::Post => match req.json::<NewMessage>().await {
                    Ok(body) => self.post_message(body),
                    Err(error) => error_response(400, &format!("invalid message body: {error}")),
                },
                ref method => error_response(
                    405,
                    &format!("{method} is not allowed; use GET or POST /messages"),
                ),
            };
        }

        if crate::protocol::is_usage_path(&path) {
            if method != worker::Method::Get {
                return error_response(405, "use GET /usage");
            }
            return self.usage_response(&owner);
        }

        if crate::protocol::is_approvals_path(&path) {
            if method != worker::Method::Get {
                return error_response(405, "use GET /approvals");
            }
            let filter = match status.as_deref() {
                None | Some("pending") | Some("") => Some(ApprovalStatus::Pending),
                Some("approved") => Some(ApprovalStatus::Approved),
                Some("denied") => Some(ApprovalStatus::Denied),
                Some("all") => None,
                Some(other) => {
                    return error_response(
                        400,
                        &format!("status must be pending, approved, denied or all, not {other:?}"),
                    );
                }
            };
            return self.approvals_response(filter);
        }

        if crate::protocol::is_chat_path(&path) {
            if method != worker::Method::Post {
                return error_response(405, "use POST /chat");
            }
            return match req.json::<ChatRequest>().await {
                Ok(body) => self.sse_chat(&owner, body).await,
                Err(error) => error_response(400, &format!("invalid chat body: {error}")),
            };
        }

        if crate::protocol::is_approve_path(&path) {
            if method != worker::Method::Post {
                return error_response(405, "use POST /approve");
            }
            return match req.json::<ApprovalRequest>().await {
                Ok(approval) => {
                    let request = ChatRequest {
                        message: None,
                        model: None,
                        tool_approvals: vec![approval],
                    };
                    self.sse_chat(&owner, request).await
                }
                Err(error) => error_response(400, &format!("invalid approval body: {error}")),
            };
        }

        error_response(
            404,
            &format!(
                "no route for {method} {path}; this object serves /messages, /chat, /approve, \
                 /approvals, /usage and a WebSocket upgrade"
            ),
        )
    }

    /// Text frame: `chat`/`approve` run a turn and stream UI chunks to the sender; a bare text
    /// frame or the old `message` frame is a chat question; `ping` answers `pong`.
    ///
    /// Every frame a turn produces is one JSON `UiChunk` (`{"type":"text-delta",…}`), exactly as
    /// `wire.rs` encodes it, followed by `finish`/`abort`/`error`. No `ServerEvent::Message` is
    /// broadcast for the turn: the AI SDK client owns the optimistic user message and the stream
    /// owns the answer; the user row is still stored, so a reconnect's `ready` has it.
    async fn websocket_message(
        &self,
        socket: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        self.ensure_schema()?;
        let WebSocketIncomingMessage::String(text) = message else {
            return send_error(&socket, "binary frames are not supported; send JSON text");
        };

        let event = match ClientEvent::parse(&text) {
            Ok(event) => event,
            Err(error) => return send_error(&socket, &format!("invalid frame: {error}")),
        };
        if event == ClientEvent::Ping {
            return socket.send(&ServerEvent::Pong);
        }

        if let Some(request) = event.clone().into_chat() {
            let owner = match self.owner_stored() {
                Ok(owner) => owner,
                Err(error) => return send_error(&socket, &error.to_string()),
            };
            let mut send = |turn_event: TurnEvent| {
                for chunk in turn_event.chunks() {
                    match serde_json::to_string(&chunk) {
                        Ok(payload) => {
                            if let Err(error) = socket.send_with_str(&payload) {
                                worker::console_warn!(
                                    "assistant: dropping a failed chunk send: {error}"
                                );
                            }
                        }
                        Err(error) => {
                            worker::console_warn!("assistant: cannot encode a chunk: {error}");
                        }
                    }
                }
            };
            return match self.run_chat(&owner, request, &mut send).await {
                Ok(_) => Ok(()),
                Err(error) => {
                    // No model, AI off, a bad body or a store failure: one error chunk, which the
                    // dashboard renders above Retry.
                    send(TurnEvent::Error {
                        error_text: error.to_string(),
                    });
                    Ok(())
                }
            };
        }

        if let Some((role, content)) = event.into_message() {
            // An assistant/system message appended by hand: keep the old append endpoint's
            // behaviour without running a model.
            let content = match validate_content(content) {
                Ok(content) => content,
                Err(error) => return send_error(&socket, &error.to_string()),
            };
            let created_at = timestamp_iso(worker::Date::now().as_millis() as i64);
            let store = self.store();
            let stored = match store.append_message(role, &content, &created_at) {
                Ok(stored) => stored,
                Err(error) => return send_error(&socket, &error.to_string()),
            };
            if matches!(role, Role::User | Role::Assistant) {
                let transcript = if role == Role::User {
                    ChatMessage::user(&content)
                } else {
                    ChatMessage::assistant(&content)
                };
                if let Err(error) = store.append_transcript(&transcript, &created_at) {
                    return send_error(&socket, &error.to_string());
                }
            }
            self.broadcast(&ServerEvent::Message { message: stored })?;
        }
        Ok(())
    }

    /// Hibernation-safe close: the runtime already removed the socket from `get_websockets()`.
    /// Nothing to clean up in the object; log so `wrangler dev` shows the lifecycle.
    async fn websocket_close(
        &self,
        _socket: WebSocket,
        code: usize,
        reason: String,
        was_clean: bool,
    ) -> Result<()> {
        worker::console_log!(
            "assistant: websocket closed code={code} clean={was_clean} reason={reason:?}"
        );
        Ok(())
    }

    async fn websocket_error(&self, _socket: WebSocket, error: worker::Error) -> Result<()> {
        worker::console_warn!("assistant: websocket error: {error}");
        Ok(())
    }
}

/// A request header, trimmed; empty becomes absent.
fn header(req: &Request, name: &str) -> Option<String> {
    req.headers()
        .get(name)
        .ok()
        .flatten()
        .map(|value| value.trim().to_owned())
        .filter(|value| {
            !value.is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
        })
}

/// A 4xx/5xx with `{"error": "..."}`, the shape every DO route uses for a caller mistake.
fn error_response(status: u16, message: &str) -> Result<Response> {
    Ok(Response::from_json(&json!({ "error": message }))?.with_status(status))
}

/// A 403/500 for the owner check, as a `Response` the caller returns directly.
///
/// The body is built from a string that always serializes, so this cannot fail in practice; an
/// error response helper that returned `Result` would make every caller's error path awkward.
fn deny(status: u16, message: &str) -> Response {
    let body = serde_json::to_string(&json!({ "error": message }))
        .unwrap_or_else(|_| "{\"error\":\"internal error\"}".to_owned());
    let mut response = Response::from_body(ResponseBody::Body(body.into_bytes()))
        .expect("a Durable Object response always builds");
    let _ = response
        .headers_mut()
        .set("content-type", "application/json");
    response.with_status(status)
}

/// A storage failure as the `worker::Result` error a `?` carries to the runtime (logged as a 500).
fn store_error(error: StoreError) -> worker::Error {
    worker::Error::RustError(error.to_string())
}

/// A storage failure as a JSON 500 response.
fn store_response(error: StoreError) -> Response {
    deny(500, &error.to_string())
}

/// An AI SDK UI message stream response.
fn sse_response(body: String) -> Result<Response> {
    let mut response = Response::from_body(ResponseBody::Body(body.into_bytes()))?;
    for (name, value) in SSE_HEADERS {
        response.headers_mut().set(name, value)?;
    }
    Ok(response)
}

/// Report a bad WebSocket frame without closing: the client can send a valid one next.
fn send_error(socket: &WebSocket, message: &str) -> Result<()> {
    socket.send(&ServerEvent::Error {
        error: message.to_owned(),
    })
}
