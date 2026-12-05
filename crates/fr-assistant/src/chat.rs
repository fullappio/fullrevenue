//! The chat pipeline shared by the Durable Object's HTTP and WebSocket routes.
//!
//! One `run` does what the self-host `POST …/chat` route does (PRD `prd/ai-assistant/PRD.md` §6):
//!
//! 1. refuse when the project's AI setting is off or no model is configured;
//! 2. claim the approvals the browser answered (once each), so a replayed approval is refused;
//! 3. append the user's message to the display chat and to the model transcript;
//! 4. check the per-minute limiter and load today's usage, then call `run_turn`;
//! 5. persist the assistant/tool messages, the new usage rows and the new approval cards.
//!
//! Everything is behind [`AssistantStore`], [`ModelTransport`] and
//! [`ToolExecutor`], so the whole flow runs natively with `MemoryStore` + `ScriptedTransport` +
//! `ScriptedExecutor`; the Durable Object only adapts SQLite and the Worker's sockets.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::access::{AiAccess, allowed_tools, assistant_scope};
use crate::caps::{AssistantCaps, Usage, UsageToday, day_of};
use crate::history::ChatMessage;
use crate::model::{Message, Role, validate_content};
use crate::prompt::{PromptContext, instructions};
use crate::providers::AssistantModel;
use crate::store::{ApprovalStatus, AssistantStore, Owner, PendingApproval, StoreError, user_key};
use crate::tools::{ToolCall, ToolExecutor, ToolSpec, approval_id};
use crate::transport::{ModelTransport, TransportError};
use crate::turn::{
    Approval, ApprovalDecision, NotCancelled, TurnContext, TurnInput, TurnOutcome, TurnStatus,
    run_turn,
};
use crate::wire::TurnEvent;

/// The body of `POST /chat` and the WebSocket's `{"type":"chat"}` frame.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    /// The user's question. Absent or empty when the request only answers approvals.
    #[serde(default)]
    pub message: Option<String>,
    /// A model id overriding `FULLREVENUE_ASSISTANT_MODEL` for this turn.
    #[serde(default)]
    pub model: Option<String>,
    /// Approval decisions from the last answer. Rejected together with `message`: a decision
    /// continues the same answer, a new message starts a new one.
    #[serde(default)]
    pub tool_approvals: Vec<ApprovalRequest>,
}

pub use crate::model::ApprovalRequest;

impl ChatRequest {
    /// The trimmed message, or `None` when it is absent/blank.
    pub fn text(&self) -> Option<&str> {
        self.message
            .as_deref()
            .map(str::trim)
            .filter(|message| !message.is_empty())
    }

    /// Validate lengths before touching storage. Tool approval ids and reasons are bounded too:
    /// they come from the browser.
    pub fn validate(&self) -> Result<(), ChatError> {
        if let Some(message) = self.text() {
            validate_content(message.to_owned())
                .map_err(|error| ChatError::BadMessage(error.to_string()))?;
        }
        if let Some(model) = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            && (model.len() > 200 || model.chars().any(char::is_control))
        {
            return Err(ChatError::BadMessage(
                "model must be at most 200 characters and printable".to_owned(),
            ));
        }
        if self.tool_approvals.len() > 20 {
            return Err(ChatError::BadMessage(
                "at most 20 approvals can be answered at once".to_owned(),
            ));
        }
        for approval in &self.tool_approvals {
            if approval.approval_id.is_empty() || approval.approval_id.len() > 100 {
                return Err(ChatError::BadMessage(
                    "approvalId must be 1 to 100 characters".to_owned(),
                ));
            }
            if approval
                .reason
                .as_deref()
                .is_some_and(|reason| reason.len() > 500)
            {
                return Err(ChatError::BadMessage(
                    "an approval reason must be at most 500 characters".to_owned(),
                ));
            }
        }
        if self.text().is_none() && self.tool_approvals.is_empty() {
            return Err(ChatError::Empty);
        }
        if self.text().is_some() && !self.tool_approvals.is_empty() {
            return Err(ChatError::MessageWithApprovals);
        }
        Ok(())
    }
}

/// Why a chat request could not run. The messages are user-visible.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChatError {
    #[error("FullRevenue AI has no model on this server.")]
    NoModel,
    #[error("FullRevenue AI is off for this project.")]
    Disabled,
    #[error("Send a message or answer a change.")]
    Empty,
    #[error("Send a new message, or answer the pending change; not both at once.")]
    MessageWithApprovals,
    #[error("{0}")]
    BadMessage(String),
    #[error("That change is no longer waiting for an answer.")]
    ApprovalNotFound,
    #[error("That change was already answered. Ask again to make a new one.")]
    ApprovalAlreadyDecided,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Transport(#[from] TransportError),
}

impl ChatError {
    /// The HTTP status the route answers. Bad input is 4xx; a missing model or a disabled project
    /// is a refusal rendered as an SSE error chunk (the TypeScript's `refusalResponse`).
    pub fn status(&self) -> u16 {
        match self {
            Self::NoModel | Self::Disabled => 200,
            Self::Empty | Self::MessageWithApprovals | Self::BadMessage(_) => 400,
            Self::ApprovalNotFound => 404,
            Self::ApprovalAlreadyDecided => 409,
            Self::Store(_) | Self::Transport(_) => 500,
        }
    }
}

/// What one chat produced, for the caller's socket broadcast and tests.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatResult {
    pub outcome: TurnOutcome,
    /// The stored user message, when the request carried one.
    pub user_message: Option<Message>,
    /// The assistant messages added to the display chat, in order (assistant text only; tool
    /// results live in the transcript).
    pub assistant_messages: Vec<Message>,
    /// Today's usage after the turn, to persist and to show on `GET /usage`.
    pub usage: UsageToday,
    /// Turns counted in this UTC minute, after this request.
    pub minute_turns: u64,
}

impl ChatResult {
    /// Whether the turn stopped at an approval card.
    pub fn awaits_approval(&self) -> bool {
        self.outcome.status == TurnStatus::AwaitingApproval
    }
}

/// Everything one chat needs that is not per-request.
pub struct ChatService<'a, S: AssistantStore, T: ModelTransport, E: ToolExecutor> {
    pub store: &'a S,
    pub transport: &'a T,
    pub executor: &'a E,
    /// The selected model and its endpoint/key. `None`: the assistant is hidden.
    pub model: Option<&'a AssistantModel>,
    /// The full tool catalog for this deployment; [`allowed_tools`] filters it per scope.
    pub tools: &'a [ToolSpec],
    pub caps: &'a AssistantCaps,
    pub now: DateTime<Utc>,
    pub owner: &'a Owner,
}

impl<'a, S, T, E> ChatService<'a, S, T, E>
where
    S: AssistantStore,
    T: ModelTransport,
    E: ToolExecutor,
{
    /// Run one request. Events are emitted as the model streams; the returned [`ChatResult`] has
    /// the stored rows and the same events for an SSE response.
    pub async fn run<F>(&self, request: ChatRequest, emit: &mut F) -> Result<ChatResult, ChatError>
    where
        F: FnMut(TurnEvent),
    {
        request.validate()?;
        let scope = assistant_scope(AiAccess::from_db(&self.owner.access), &self.owner.role);
        if !scope.can_read {
            return Err(ChatError::Disabled);
        }
        let Some(selected) = self.model else {
            return Err(ChatError::NoModel);
        };
        let mut model = selected.clone();
        if let Some(overridden) = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
        {
            model.model = overridden.to_owned();
        }

        let now = self.now;
        let created_at = crate::model::timestamp_iso(now.timestamp_millis());
        let day = day_of(now);
        let owner = self.owner;

        // Per-minute limiter: every attempt counts, refused or not (the TypeScript's `hit()`).
        let minute = (now.timestamp() / 60).to_string();
        let minute_key = user_key(&owner.user_id);
        let used_this_minute = self.store.minute_turns(&minute, &minute_key)?;
        let minute_allowed = used_this_minute < self.caps.user_per_minute;
        let minute_turns = self.store.bump_minute(&minute, &minute_key, &created_at)?;

        let usage_before = self.store.usage(&day, owner)?;

        // A cap that will refuse this turn must not consume an approval: nothing runs and the
        // card stays pending, so the user can answer it once the allowance resets.
        let caps_refuse =
            crate::caps::check_start(self.caps, usage_before, minute_allowed).is_err();

        // Claim the approvals before anything runs, so a replay cannot execute a write twice.
        let mut approvals = Vec::with_capacity(request.tool_approvals.len());
        for decision in request.tool_approvals.iter().filter(|_| !caps_refuse) {
            let row = self
                .store
                .approval(&decision.approval_id)?
                .ok_or(ChatError::ApprovalNotFound)?;
            if row.status != ApprovalStatus::Pending {
                return Err(ChatError::ApprovalAlreadyDecided);
            }
            let status = if decision.approved {
                ApprovalStatus::Approved
            } else {
                ApprovalStatus::Denied
            };
            if !self.store.decide_approval(
                &row.approval_id,
                status,
                decision.reason.as_deref(),
                &created_at,
            )? {
                return Err(ChatError::ApprovalAlreadyDecided);
            }
            approvals.push(Approval {
                call: row.call,
                decision: if decision.approved {
                    ApprovalDecision::Approve
                } else {
                    ApprovalDecision::Deny {
                        reason: decision.reason.clone(),
                    }
                },
            });
        }

        // The user's message goes into both the display chat and the model transcript.
        let user_message = match request.text() {
            Some(text) => {
                let stored = self.store.append_message(Role::User, text, &created_at)?;
                self.store
                    .append_transcript(&ChatMessage::user(text), &created_at)?;
                Some(stored)
            }
            None => None,
        };

        let transcript = self.store.transcript()?;
        let offered: Vec<ToolSpec> = allowed_tools(self.tools, scope)
            .into_iter()
            .cloned()
            .collect();
        let prompt = PromptContext {
            project_id: &owner.project_id,
            project_name: &owner.project_name,
            user_name: owner.user_name.as_deref(),
            user_email: &owner.user_email,
            role: &owner.role,
            can_write: scope.can_write,
            read_only_reason: scope.reason,
        };
        let instructions = instructions(&prompt, now);
        let message_id = format!(
            "msg_{}_{}",
            now.timestamp_millis(),
            usage_before.user.turns + 1
        );

        let outcome = run_turn(
            self.transport,
            self.executor,
            &TurnContext {
                model: &model,
                instructions: &instructions,
                tools: &offered,
                caps: self.caps,
            },
            TurnInput {
                message_id,
                messages: transcript,
                usage: usage_before,
                approvals,
                minute_allowed,
            },
            &NotCancelled,
            emit,
        )
        .await;

        // Persist what the turn added, even when it failed or was stopped: a partial answer is
        // still part of the conversation.
        let mut assistant_messages = Vec::new();
        for message in &outcome.new_messages {
            self.store.append_transcript(message, &created_at)?;
            if message.role == crate::history::ChatRole::Assistant
                && !message.text.trim().is_empty()
            {
                assistant_messages.push(self.store.append_message(
                    Role::Assistant,
                    &message.text,
                    &created_at,
                )?);
            }
        }
        self.store.save_usage(&day, owner, outcome.usage_today)?;

        let pending: Vec<PendingApproval> = outcome
            .pending_approvals
            .iter()
            .map(|call| {
                PendingApproval::pending(approval_id(&call.id), call.clone(), created_at.clone())
            })
            .collect();
        self.store.save_approvals(&pending)?;

        let usage = outcome.usage_today;
        Ok(ChatResult {
            outcome,
            user_message,
            assistant_messages,
            usage,
            minute_turns,
        })
    }

    /// The `GET /usage` view for this owner.
    pub fn usage(&self) -> Result<UsageView, StoreError> {
        usage_view(self.store, self.owner, self.caps, self.now)
    }
}

/// The `GET /usage` view: today's counters, this minute's turns and the caps.
pub fn usage_view<S: AssistantStore>(
    store: &S,
    owner: &Owner,
    caps: &AssistantCaps,
    now: DateTime<Utc>,
) -> Result<UsageView, StoreError> {
    let day = day_of(now);
    let usage = store.usage(&day, owner)?;
    let minute = (now.timestamp() / 60).to_string();
    let turns = store.minute_turns(&minute, &user_key(&owner.user_id))?;
    Ok(UsageView {
        object: "ai_usage",
        day,
        user: usage.user,
        project: usage.project,
        server: usage.server,
        minute: MinuteUsage {
            turns,
            limit: caps.user_per_minute,
        },
        caps: *caps,
    })
}

/// `GET /usage`: today's counters and the caps they are checked against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageView {
    pub object: &'static str,
    pub day: String,
    pub user: Usage,
    pub project: Usage,
    pub server: Usage,
    pub minute: MinuteUsage,
    pub caps: AssistantCaps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MinuteUsage {
    pub turns: u64,
    pub limit: u64,
}

/// The approval cards as `GET /approvals` returns them.
pub fn approval_json(approval: &PendingApproval) -> serde_json::Value {
    json!({
        "object": "ai_approval",
        "approval_id": approval.approval_id,
        "tool_call_id": approval.call.id,
        "tool_name": approval.call.name,
        "input": approval.call.input,
        "status": approval.status.as_str(),
        "reason": approval.reason,
        "created_at": approval.created_at,
        "decided_at": approval.decided_at,
    })
}

/// A tool call as the approval body names it.
pub fn call_json(call: &ToolCall) -> serde_json::Value {
    json!({ "id": call.id, "name": call.name, "input": call.input })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::AssistantCaps;
    use crate::providers::{ApiKey, GATEWAY_BASE_URL, Provider};
    use crate::store::MemoryStore;
    use crate::tools::{ScriptedExecutor, ToolSpec};
    use crate::transport::ScriptedTransport;
    use serde_json::json;

    fn model() -> AssistantModel {
        AssistantModel {
            provider: Provider::Gateway,
            model: "openai/gpt-6-luna".to_owned(),
            vision: true,
            reasoning: Some("medium".to_owned()),
            base_url: GATEWAY_BASE_URL.to_owned(),
            api_key: Some(ApiKey::new("test-key")),
        }
    }

    fn owner() -> Owner {
        Owner {
            user_id: "usr_1".to_owned(),
            project_id: "proj_1".to_owned(),
            user_name: Some("Kai".to_owned()),
            user_email: "kai@example.com".to_owned(),
            role: "developer".to_owned(),
            access: "read_write".to_owned(),
            project_name: "SuperScan".to_owned(),
        }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec::read(
                "get-metrics",
                "Metrics",
                "Reads the cards",
                json!({"type": "object"}),
            ),
            ToolSpec::write(
                "grant-customer-entitlement",
                "Grant",
                "Grants access",
                json!({"type": "object"}),
            ),
        ]
    }

    fn caps() -> AssistantCaps {
        AssistantCaps {
            user_per_minute: 100,
            ..AssistantCaps::default()
        }
    }

    fn step(chunks: &[serde_json::Value]) -> Vec<Vec<u8>> {
        let body: String = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect();
        vec![body.into_bytes()]
    }

    fn text_step(text: &str, input: u64, output: u64) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"content":text}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":input,"completion_tokens":output}}),
        ])
    }

    fn tool_step(name: &str, input: &str) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":name,"arguments":input}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":100,"completion_tokens":20}}),
        ])
    }

    async fn chat(
        store: &MemoryStore,
        transport: &ScriptedTransport,
        executor: &ScriptedExecutor,
        request: ChatRequest,
    ) -> (Result<ChatResult, ChatError>, Vec<TurnEvent>) {
        let model = model();
        let tools = tools();
        let caps = caps();
        let owner = owner();
        let service = ChatService {
            store,
            transport,
            executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            owner: &owner,
        };
        let mut events = Vec::new();
        let result = service.run(request, &mut |event| events.push(event)).await;
        (result, events)
    }

    fn message(text: &str) -> ChatRequest {
        ChatRequest {
            message: Some(text.to_owned()),
            ..ChatRequest::default()
        }
    }

    #[test]
    fn a_text_turn_persists_both_sides_and_the_usage_rows() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new().then_bytes(text_step("MRR is $1.", 100, 12));
        let executor = ScriptedExecutor::new();
        let (result, events) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            message("how is MRR?"),
        ));
        let result = result.unwrap();
        assert_eq!(result.outcome.status, TurnStatus::Completed);
        assert_eq!(result.user_message.as_ref().unwrap().content, "how is MRR?");
        assert_eq!(result.assistant_messages.len(), 1);
        assert_eq!(result.assistant_messages[0].content, "MRR is $1.");
        assert_eq!(result.usage.user.turns, 1);
        assert_eq!(result.usage.user.tokens, 112);
        assert_eq!(result.minute_turns, 1);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TurnEvent::Finish { .. }))
        );

        // The display chat has both rows; the transcript has both model messages too.
        let history = store
            .history(crate::model::HistoryQuery::default())
            .unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].role, Role::Assistant);
        let transcript = store.transcript().unwrap();
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[0].role, crate::history::ChatRole::User);
        assert_eq!(transcript[1].role, crate::history::ChatRole::Assistant);
        // Today's rows are the same snapshot `GET /usage` reads.
        let usage = store.usage("2026-11-30", &owner()).unwrap();
        assert_eq!(usage.user.turns, 1);
        assert_eq!(usage.project.tokens, 112);
        assert_eq!(usage.server.tokens, 112);
    }

    #[test]
    fn a_write_stops_at_an_approval_and_runs_once_when_approved() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step(
                "grant-customer-entitlement",
                r#"{"customer_id":"c1"}"#,
            ))
            .then_bytes(text_step("Done.", 10, 5));
        let executor = ScriptedExecutor::new().returns(
            "grant-customer-entitlement",
            json!({"entitlements": {"active": [{"lookup_key": "pro"}]}}),
        );
        let (result, events) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            message("grant pro to c1"),
        ));
        let result = result.unwrap();
        assert_eq!(result.outcome.status, TurnStatus::AwaitingApproval);
        assert!(result.awaits_approval());
        assert_eq!(result.outcome.pending_approvals.len(), 1);
        assert!(events.iter().any(|event| matches!(
            event,
            TurnEvent::ToolApprovalRequest { approval_id, .. } if approval_id == "appr_call_1"
        )));
        let pending = store.approvals(Some(ApprovalStatus::Pending)).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].approval_id, "appr_call_1");
        assert_eq!(pending[0].call.input["customer_id"], "c1");
        assert!(executor.calls().is_empty());

        // Approve: the decision is claimed, the tool runs once, the model sees its result.
        let (result, events) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            ChatRequest {
                tool_approvals: vec![ApprovalRequest {
                    approval_id: "appr_call_1".to_owned(),
                    approved: true,
                    reason: None,
                }],
                ..ChatRequest::default()
            },
        ));
        let result = result.unwrap();
        assert_eq!(result.outcome.status, TurnStatus::Completed);
        assert_eq!(result.outcome.tools_run, 1);
        assert_eq!(executor.calls().len(), 1);
        assert!(events.iter().any(|event| matches!(
            event,
            TurnEvent::ToolOutputAvailable { output, .. } if output["entitlements"]["active"][0]["lookup_key"] == "pro"
        )));
        // The transcript holds the assistant call and the tool result; the display chat does not.
        let transcript = store.transcript().unwrap();
        assert!(
            transcript
                .iter()
                .any(|message| message.role == crate::history::ChatRole::Tool)
        );
        let history = store
            .history(crate::model::HistoryQuery::default())
            .unwrap();
        assert!(
            !history
                .iter()
                .any(|message| message.content.contains("entitlements"))
        );
        // The second turn charged one more turn and its tokens.
        let usage = store.usage("2026-11-30", &owner()).unwrap();
        assert_eq!(usage.user.turns, 2);
        assert_eq!(usage.project.tokens, 135);

        // Replaying the approval is refused before the model runs.
        let (replay, _) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            ChatRequest {
                tool_approvals: vec![ApprovalRequest {
                    approval_id: "appr_call_1".to_owned(),
                    approved: true,
                    reason: None,
                }],
                ..ChatRequest::default()
            },
        ));
        assert_eq!(replay, Err(ChatError::ApprovalAlreadyDecided));
        assert_eq!(executor.calls().len(), 1);
    }

    #[test]
    fn a_denied_write_never_runs_and_the_model_is_told() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step(
                "grant-customer-entitlement",
                r#"{"customer_id":"c1"}"#,
            ))
            .then_bytes(text_step("OK, nothing changed.", 10, 5));
        let executor = ScriptedExecutor::new();
        let (result, _) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            message("grant pro to c1"),
        ));
        assert!(result.unwrap().awaits_approval());

        let (result, events) = futures::executor::block_on(chat(
            &store,
            &transport,
            &executor,
            ChatRequest {
                tool_approvals: vec![ApprovalRequest {
                    approval_id: "appr_call_1".to_owned(),
                    approved: false,
                    reason: Some("wrong customer".to_owned()),
                }],
                ..ChatRequest::default()
            },
        ));
        let result = result.unwrap();
        assert_eq!(result.outcome.tools_run, 0);
        assert!(executor.calls().is_empty());
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TurnEvent::ToolOutputDenied { .. }))
        );
        let transcript = store.transcript().unwrap();
        let denied = transcript
            .iter()
            .find(|message| message.role == crate::history::ChatRole::Tool)
            .unwrap();
        assert_eq!(denied.text, "execution-denied: wrong customer");
        assert!(denied.is_error);
    }

    #[test]
    fn the_per_minute_limiter_refuses_the_second_turn_of_a_minute() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new().then_bytes(text_step("one", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = AssistantCaps {
            user_per_minute: 1,
            ..AssistantCaps::default()
        };
        let owner = owner();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            owner: &owner,
        };
        let first = futures::executor::block_on(service.run(message("one"), &mut |_| {})).unwrap();
        assert_eq!(first.outcome.status, TurnStatus::Completed);
        let second = futures::executor::block_on(service.run(message("two"), &mut |_| {})).unwrap();
        assert_eq!(second.outcome.status, TurnStatus::Refused);
        assert!(second.outcome.error.unwrap().contains("questions a minute"));
        // The attempt still counted, and no second model call was made.
        assert_eq!(service.usage().unwrap().minute.turns, 2);
        assert_eq!(transport.requests().len(), 1);
    }

    #[test]
    fn a_daily_token_cap_refuses_before_the_model_and_keeps_the_usage() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new();
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = AssistantCaps {
            user_tokens_per_day: 10,
            ..caps()
        };
        let owner = owner();
        store
            .save_usage(
                "2026-11-30",
                &owner,
                UsageToday {
                    user: Usage {
                        turns: 1,
                        tokens: 10,
                    },
                    ..UsageToday::default()
                },
            )
            .unwrap();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            owner: &owner,
        };
        let result = futures::executor::block_on(service.run(message("one"), &mut |_| {})).unwrap();
        assert_eq!(result.outcome.status, TurnStatus::Refused);
        assert!(transport.requests().is_empty());
        // The refused turn did not add a daily turn, but the minute attempt counted.
        assert_eq!(store.usage("2026-11-30", &owner).unwrap().user.turns, 1);
        assert_eq!(service.usage().unwrap().minute.turns, 1);
    }

    #[test]
    fn a_disabled_project_or_a_missing_model_refuses_before_any_write() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new();
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let mut owner = owner();
        owner.access = "disabled".to_owned();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: Utc::now(),
            owner: &owner,
        };
        assert_eq!(
            futures::executor::block_on(service.run(message("hi"), &mut |_| {})),
            Err(ChatError::Disabled)
        );
        assert!(
            store
                .history(crate::model::HistoryQuery::default())
                .unwrap()
                .is_empty()
        );

        let owner = self::owner();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: None,
            tools: &tools,
            caps: &caps,
            now: Utc::now(),
            owner: &owner,
        };
        assert_eq!(
            futures::executor::block_on(service.run(message("hi"), &mut |_| {})),
            Err(ChatError::NoModel)
        );
        assert!(
            store
                .history(crate::model::HistoryQuery::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_viewer_gets_read_tools_only() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new().then_bytes(text_step("hi", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let mut owner = owner();
        owner.role = "viewer".to_owned();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: Utc::now(),
            owner: &owner,
        };
        futures::executor::block_on(service.run(message("hi"), &mut |_| {})).unwrap();
        let request = &transport.requests()[0].1;
        assert_eq!(request.tools.len(), 1);
        assert_eq!(request.tools[0].name, "get-metrics");
        // The prompt tells the model the viewer may only read.
        assert!(
            request.instructions.contains("role is Viewer"),
            "{}",
            request.instructions
        );
    }

    #[test]
    fn an_empty_request_is_rejected() {
        assert_eq!(ChatRequest::default().validate(), Err(ChatError::Empty));
        let both = ChatRequest {
            message: Some("hi".to_owned()),
            tool_approvals: vec![ApprovalRequest {
                approval_id: "appr_call_1".to_owned(),
                approved: true,
                reason: None,
            }],
            ..ChatRequest::default()
        };
        assert_eq!(both.validate(), Err(ChatError::MessageWithApprovals));
    }

    #[test]
    fn a_model_override_is_used_for_this_turn_only() {
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new().then_bytes(text_step("hi", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let owner = owner();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: Utc::now(),
            owner: &owner,
        };
        let request = ChatRequest {
            message: Some("hi".to_owned()),
            model: Some("openai/gpt-6-sol".to_owned()),
            ..ChatRequest::default()
        };
        futures::executor::block_on(service.run(request, &mut |_| {})).unwrap();
        // The request's model id is what the selected model clone carried into run_turn; the
        // transport records the model it was asked for.
        assert_eq!(transport.requests()[0].0.model, "openai/gpt-6-sol");
    }

    #[test]
    fn a_refused_turn_leaves_the_approval_pending() {
        // The first turn crosses the daily token cap exactly; approving afterwards must not
        // consume the decision, because no model step can run.
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step(
                "grant-customer-entitlement",
                r#"{"customer_id":"c1"}"#,
            ))
            .then_bytes(text_step("never", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = AssistantCaps {
            user_tokens_per_day: 120,
            ..caps()
        };
        let owner = owner();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            owner: &owner,
        };
        let first =
            futures::executor::block_on(service.run(message("grant pro to c1"), &mut |_| {}))
                .unwrap();
        assert!(first.awaits_approval());
        let pending = store.approvals(Some(ApprovalStatus::Pending)).unwrap();
        assert_eq!(pending.len(), 1);

        let refused = futures::executor::block_on(service.run(
            ChatRequest {
                tool_approvals: vec![ApprovalRequest {
                    approval_id: pending[0].approval_id.clone(),
                    approved: true,
                    reason: None,
                }],
                ..ChatRequest::default()
            },
            &mut |_| {},
        ))
        .unwrap();
        assert_eq!(refused.outcome.status, TurnStatus::Refused);
        assert_eq!(executor.calls().len(), 0);
        // The card is still there for a later attempt.
        assert_eq!(
            store
                .approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .len(),
            1
        );
        // The refusal did not consume a daily turn either.
        assert_eq!(store.usage("2026-11-30", &owner).unwrap().user.turns, 1);
    }

    #[test]
    fn the_demo_model_and_executor_run_the_whole_approval_flow() {
        // No provider, no network: the same path `FULLREVENUE_ASSISTANT_FAKE=1` uses in workerd.
        let store = MemoryStore::new();
        let transport = crate::fake::DemoTransport::new();
        let executor = crate::fake::DemoExecutor;
        let model = crate::fake::demo_model();
        let tools = crate::fake::demo_tools();
        let caps = caps();
        let owner = owner();
        let service = ChatService {
            store: &store,
            transport: &transport,
            executor: &executor,
            model: Some(&model),
            tools: &tools,
            caps: &caps,
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            owner: &owner,
        };

        let first =
            futures::executor::block_on(service.run(message("grant pro to alex"), &mut |_| {}))
                .unwrap();
        assert_eq!(first.outcome.status, TurnStatus::AwaitingApproval);
        let pending = store.approvals(Some(ApprovalStatus::Pending)).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].call.name, "grant-customer-entitlement");
        assert_eq!(pending[0].call.input["customer_id"], "alex");
        assert_eq!(pending[0].call.input["entitlement_id"], "pro");

        let second = futures::executor::block_on(service.run(
            ChatRequest {
                tool_approvals: vec![ApprovalRequest {
                    approval_id: pending[0].approval_id.clone(),
                    approved: true,
                    reason: None,
                }],
                ..ChatRequest::default()
            },
            &mut |_| {},
        ))
        .unwrap();
        assert_eq!(second.outcome.status, TurnStatus::Completed);
        assert_eq!(second.outcome.tools_run, 1);
        assert!(
            second
                .assistant_messages
                .last()
                .unwrap()
                .content
                .contains("Done")
        );
        assert!(
            store
                .approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .is_empty()
        );

        let usage = service.usage().unwrap();
        assert_eq!(usage.user.turns, 2);
        assert_eq!(usage.project.turns, 2);
        assert_eq!(usage.minute.turns, 2);
        assert!(usage.user.tokens > 0);
        assert_eq!(usage.minute.limit, caps.user_per_minute);

        // The approval JSON is the `GET /approvals` shape.
        let rows = store.approvals(None).unwrap();
        let json = approval_json(&rows[0]);
        assert_eq!(json["object"], "ai_approval");
        assert_eq!(json["status"], "approved");
        assert_eq!(json["tool_name"], "grant-customer-entitlement");
        assert_eq!(json["input"]["customer_id"], "alex");
    }

    #[test]
    fn a_partial_answer_is_persisted_as_an_assistant_message() {
        // A provider that fails mid-stream: the text before the failure is part of the chat.
        use crate::transport::TransportError;
        let store = MemoryStore::new();
        let transport = ScriptedTransport::new().then_stream_error(
            step(&[json!({"choices":[{"delta":{"content":"half an answer"}}]})]),
            TransportError::Timeout,
        );
        let executor = ScriptedExecutor::new();
        let (result, _) =
            futures::executor::block_on(chat(&store, &transport, &executor, message("hi")));
        let result = result.unwrap();
        assert_eq!(result.outcome.status, TurnStatus::Error);
        assert_eq!(result.assistant_messages.len(), 1);
        assert_eq!(result.assistant_messages[0].content, "half an answer");
        let transcript = store.transcript().unwrap();
        assert!(
            transcript
                .iter()
                .any(|message| message.text == "half an answer")
        );
    }
}
