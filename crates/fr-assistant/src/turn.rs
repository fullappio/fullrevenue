//! The turn loop: one question, up to eight model steps, tools, approvals, caps and the event
//! stream the dashboard reads.
//!
//! This is the Rust equivalent of `runAssistantTurn` + `streamText` from
//! `apps/server/src/services/assistant/agent.ts` (PRD `prd/ai-assistant/PRD.md` §1, §5):
//!
//! 1. refuse the turn before any model call when a cap or the minute limiter says no;
//! 2. run any approval decisions the browser sent, so the approved write happens before the model
//!    sees the conversation again (and a denied one tells the model nothing changed);
//! 3. repeat at most [`MAX_STEPS`] times: send the window, stream the answer as [`TurnEvent`]s,
//!    run the tool calls, append their results, and stop when there is nothing left to run;
//! 4. add every step's tokens to the daily counters and stop after the step that crossed a token
//!    cap, like `stopWhen: [isStepCount(8), () => overCap]`;
//! 5. a write that has not been approved stops the turn at a `tool-approval-request` card and is
//!    **not** executed; no tool result is invented for it.
//!
//! The loop is pure orchestration: the network is a [`ModelTransport`], tools are a
//! [`ToolExecutor`], the clock is a [`chrono::DateTime`] supplied by the caller, and every side
//! effect is an event handed to the caller's `emit`. That is why the tests can cover eight steps,
//! approval replays, stop, timeouts, malformed streams and caps without a network or a database.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;
use serde_json::Value;

use crate::caps::{AssistantCaps, TokenUsage, UsageToday, start_turn};
use crate::dialect::{FinishReason, ProviderEvent, StreamDecoder};
use crate::history::{
    ChatMessage, drop_incomplete_tool_calls, drop_orphan_tool_results, model_window,
};
use crate::providers::{AssistantModel, ModelRequest};
use crate::tools::{
    MAX_TOOL_RESULT_CHARS, ToolCall, ToolError, ToolExecutor, ToolSpec, approval_id, compact_result,
};
use crate::transport::ModelTransport;
use crate::wire::TurnEvent;

/// The most model steps one turn may run (`stopWhen: isStepCount(8)` in the TypeScript).
pub const MAX_STEPS: usize = 8;

/// The per-step output budget. A reasoning model spends its thinking from the same budget, so
/// 16,000 leaves room for an answer after a long think (the TypeScript's comment on 8,192).
pub const MAX_OUTPUT_TOKENS: u32 = 16_000;

/// One approval decision from the browser, for a tool call in the previous answer.
///
/// The caller loads the call from its own transcript (never from the browser) and pairs it with
/// only the decision the browser sent, as the self-host route does. The signature and the
/// `ai_tool_runs` claim are remaining work; until they exist the caller must not pass an approval
/// it did not record from its own signed approval request.
#[derive(Debug, Clone, PartialEq)]
pub struct Approval {
    pub call: ToolCall,
    pub decision: ApprovalDecision,
}

/// What the person did with the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Deny { reason: Option<String> },
}

/// Everything the turn needs that comes from configuration and the project.
#[derive(Debug)]
pub struct TurnContext<'a> {
    pub model: &'a AssistantModel,
    pub instructions: &'a str,
    pub tools: &'a [ToolSpec],
    pub caps: &'a AssistantCaps,
}

/// The conversation and counters the caller read before the turn.
#[derive(Debug)]
pub struct TurnInput {
    /// The id the dashboard gives the answer (`newId("msg")` in TypeScript).
    pub message_id: String,
    /// The stored transcript, oldest first, without the instructions (which are separate).
    pub messages: Vec<ChatMessage>,
    /// Today's usage, before this turn's one-turn charge.
    pub usage: UsageToday,
    /// Approval decisions from the previous answer, applied before the first model call.
    pub approvals: Vec<Approval>,
    /// Whether the per-minute limiter allows one more turn (the caller counts every attempt).
    pub minute_allowed: bool,
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStatus {
    /// The model finished its answer.
    Completed,
    /// A write is waiting for the user; the turn stops with the approval card.
    AwaitingApproval,
    /// A daily token cap was reached; the step that crossed it ran, nothing after it.
    OverCap,
    /// Eight model steps ran and the model still wanted tools.
    MaxSteps,
    /// The user pressed Stop (or the connection went away).
    Cancelled,
    /// The transport, the stream or the provider failed.
    Error,
    /// A cap or the minute limiter refused the turn before the model was called.
    Refused,
}

/// What the caller needs after a turn: what to persist, what to show, and what is pending.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOutcome {
    pub status: TurnStatus,
    pub message_id: String,
    /// Model steps actually run (0 when refused or stopped before the first step).
    pub steps: usize,
    /// Tool calls that executed (not the ones waiting for approval or denied).
    pub tools_run: usize,
    /// This turn's tokens, summed over its steps.
    pub usage: TokenUsage,
    /// Today's usage after the turn, to persist when `status != Refused`.
    pub usage_today: UsageToday,
    /// Write calls stopped at an approval card. The caller stores their approval ids and offers
    /// them on the next turn.
    pub pending_approvals: Vec<ToolCall>,
    /// The last step's finish reason, when there was one.
    pub finish_reason: Option<FinishReason>,
    /// The user-visible error, when `status` is `Error` or `Refused`.
    pub error: Option<String>,
    /// Messages appended to the transcript by this turn, in order (assistant text, tool calls,
    /// tool results, denied results). The user's own message is the caller's to append before the
    /// turn. A partial answer cut off by Stop or an error is included as plain assistant text.
    pub new_messages: Vec<ChatMessage>,
}

impl TurnOutcome {
    fn new(message_id: &str) -> Self {
        Self {
            status: TurnStatus::Completed,
            message_id: message_id.to_owned(),
            steps: 0,
            tools_run: 0,
            usage: TokenUsage::ZERO,
            usage_today: UsageToday::default(),
            pending_approvals: Vec::new(),
            finish_reason: None,
            error: None,
            new_messages: Vec::new(),
        }
    }
}

/// Asked between chunks and before every step. The Durable Object flips its flag from the Stop
/// route; a dropped socket can set it too.
pub trait Cancellation {
    fn is_cancelled(&self) -> bool;
}

/// A cancellation source that never fires.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotCancelled;

impl Cancellation for NotCancelled {
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// A cancellation flag shared between the turn loop and whoever presses Stop.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the running turn to stop after the current chunk.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Cancellation for CancelFlag {
    fn is_cancelled(&self) -> bool {
        self.is_cancelled()
    }
}

/// Run one turn, emitting [`TurnEvent`]s as they happen.
///
/// `emit` is a synchronous callback: the Durable Object writes the event to SQLite and the socket
/// in it, the self-host route writes it to its chunk log and the SSE response. The loop never
/// aggregates a whole answer before returning, so the first token reaches the browser as soon as
/// the provider sends it.
///
/// The function is total: every error becomes an `error` event (or a refusal) and a status, never
/// a panic. A caller that wants Retry reads [`TurnOutcome::error`].
pub async fn run_turn<T, E, C, F>(
    transport: &T,
    executor: &E,
    context: &TurnContext<'_>,
    input: TurnInput,
    cancel: &C,
    emit: &mut F,
) -> TurnOutcome
where
    T: ModelTransport,
    E: ToolExecutor,
    C: Cancellation + ?Sized,
    F: FnMut(TurnEvent),
{
    let TurnInput {
        message_id,
        messages,
        usage,
        approvals,
        minute_allowed,
    } = input;
    let mut outcome = TurnOutcome::new(&message_id);

    // 1. Caps first: a refused turn is one error chunk and no model call, like refusalResponse.
    match start_turn(context.caps, usage, minute_allowed) {
        Ok(after) => outcome.usage_today = after,
        Err(refusal) => {
            let message = refusal.message();
            emit(TurnEvent::Error {
                error_text: message.clone(),
            });
            outcome.status = TurnStatus::Refused;
            outcome.error = Some(message);
            outcome.usage_today = usage;
            return outcome;
        }
    }

    emit(TurnEvent::Start {
        message_id: message_id.clone(),
    });

    // 2. The transcript the model reads, and the approvals from the previous answer.
    let mut conversation = drop_orphan_tool_results(&model_window(&messages));
    for approval in approvals {
        if cancel.is_cancelled() {
            return stop(&mut outcome, emit);
        }
        let call = approval.call;
        emit(TurnEvent::ToolInputStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
        });
        emit(TurnEvent::ToolInputDelta {
            tool_call_id: call.id.clone(),
            input_text_delta: serde_json::to_string(&call.input)
                .unwrap_or_else(|_| "{}".to_owned()),
        });
        emit(TurnEvent::ToolInputAvailable {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            input: call.input.clone(),
        });
        match approval.decision {
            ApprovalDecision::Deny { reason } => {
                emit(TurnEvent::ToolOutputDenied {
                    tool_call_id: call.id.clone(),
                });
                remember(
                    &mut conversation,
                    &mut outcome,
                    ChatMessage::tool_denied(&call, reason.as_deref()),
                );
            }
            ApprovalDecision::Approve => {
                let result = execute_tool(executor, &call, emit).await;
                if !result.is_error {
                    outcome.tools_run += 1;
                }
                remember(&mut conversation, &mut outcome, result);
            }
        }
    }
    // A call still waiting for approval (or one an earlier stop cut off) has no result: providers
    // reject that, so it is dropped from what the model reads (`ignoreIncompleteToolCalls`).
    conversation = drop_incomplete_tool_calls(conversation);
    // The reverse: an approval whose call is not in this window would leave a result with no call.
    conversation = drop_orphan_tool_results(&conversation);

    // 3. At most MAX_STEPS model steps.
    let mut finish_reason = None;
    let mut pending = Vec::new();
    for step in 0..MAX_STEPS {
        if cancel.is_cancelled() {
            return stop(&mut outcome, emit);
        }
        emit(TurnEvent::StepStart { step });
        outcome.steps += 1;

        let request = ModelRequest {
            instructions: context.instructions.to_owned(),
            messages: conversation.clone(),
            tools: context.tools.to_vec(),
            max_output_tokens: MAX_OUTPUT_TOKENS,
        };
        let response = match transport.send(context.model, &request).await {
            Ok(response) => response,
            Err(error) => return fail(&mut outcome, error.user_message(), emit),
        };

        let mut stream = StepStream::new(step, context.model.provider);
        let mut body = response.body;
        let mut failed = false;
        while let Some(chunk) = body.next().await {
            if cancel.is_cancelled() {
                return stop_stream(&mut outcome, emit, &mut stream);
            }
            match chunk {
                Ok(bytes) => match stream.decoder.push(&bytes) {
                    Ok(events) => {
                        for event in events {
                            stream.apply(event, emit);
                            // Stop between events too: one network chunk can carry several text
                            // deltas, and pressing Stop must not deliver the rest of them.
                            if cancel.is_cancelled() {
                                return stop_stream(&mut outcome, emit, &mut stream);
                            }
                        }
                    }
                    Err(error) => {
                        return fail_stream(
                            &mut outcome,
                            emit,
                            &mut stream,
                            format!("The model's answer could not be read: {error}"),
                        );
                    }
                },
                Err(error) => {
                    return fail_stream(&mut outcome, emit, &mut stream, error.user_message());
                }
            }
            if stream.error.is_some() {
                failed = true;
                break;
            }
        }
        if failed {
            let message = stream.error.take().unwrap_or_else(|| {
                "The model provider reported an error while answering.".to_owned()
            });
            return fail_stream(&mut outcome, emit, &mut stream, message);
        }
        match stream.decoder.finish() {
            Ok(events) => {
                for event in events {
                    stream.apply(event, emit);
                }
            }
            Err(error) => {
                return fail_stream(
                    &mut outcome,
                    emit,
                    &mut stream,
                    format!("The model's answer could not be read: {error}"),
                );
            }
        }
        if let Some(error) = stream.error.take() {
            return fail_stream(&mut outcome, emit, &mut stream, error);
        }
        stream.close_text(emit);

        // 4. Finalize the step's tool calls: parse their arguments and emit the cards.
        let calls = stream.finish_calls(emit);
        let step_usage = stream.usage;
        let step_finish = stream.finish;
        let text = stream.text;
        if !text.is_empty() || !calls.is_empty() {
            let tool_calls = calls.iter().map(|call| call.call.clone()).collect();
            remember(
                &mut conversation,
                &mut outcome,
                ChatMessage::assistant_tool_calls(text, tool_calls),
            );
        }

        // 5. Run the calls: reads immediately, writes only after approval.
        for resolved in &calls {
            if cancel.is_cancelled() {
                return stop(&mut outcome, emit);
            }
            let call = &resolved.call;
            if let Some(error) = &resolved.error {
                // The card already shows tool-input-error; the model reads the same reason.
                remember(
                    &mut conversation,
                    &mut outcome,
                    ChatMessage::tool_error(call, error.clone()),
                );
                continue;
            }
            match find_tool(context.tools, &call.name) {
                None => {
                    let message = format!(
                        "No tool named \"{}\" is available in this conversation.",
                        call.name
                    );
                    emit(TurnEvent::ToolOutputError {
                        tool_call_id: call.id.clone(),
                        error_text: message.clone(),
                    });
                    remember(
                        &mut conversation,
                        &mut outcome,
                        ChatMessage::tool_error(call, message),
                    );
                }
                Some(spec) if spec.write => {
                    emit(TurnEvent::ToolApprovalRequest {
                        approval_id: approval_id(&call.id),
                        tool_call_id: call.id.clone(),
                    });
                    pending.push(call.clone());
                }
                Some(_) => {
                    let result = execute_tool(executor, call, emit).await;
                    if !result.is_error {
                        outcome.tools_run += 1;
                    }
                    remember(&mut conversation, &mut outcome, result);
                }
            }
        }
        if cancel.is_cancelled() {
            return stop(&mut outcome, emit);
        }

        emit(TurnEvent::StepFinish {
            step,
            usage: step_usage,
        });
        outcome.usage.accumulate(step_usage);
        let reached = outcome.usage_today.add_tokens(step_usage, context.caps);
        finish_reason = step_finish;
        outcome.finish_reason = step_finish;

        if !pending.is_empty() {
            outcome.status = TurnStatus::AwaitingApproval;
            break;
        }
        if reached.any() {
            outcome.status = TurnStatus::OverCap;
            break;
        }
        if calls.is_empty() {
            outcome.status = TurnStatus::Completed;
            break;
        }
        if step + 1 == MAX_STEPS {
            outcome.status = TurnStatus::MaxSteps;
            break;
        }
        // Tool results exist: let the model read them on the next step.
    }

    outcome.pending_approvals = pending;
    if !matches!(
        outcome.status,
        TurnStatus::Cancelled | TurnStatus::Error | TurnStatus::Refused
    ) {
        let reason = finish_reason.unwrap_or(if outcome.status == TurnStatus::AwaitingApproval {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
        emit(TurnEvent::Finish { reason });
    }
    outcome
}

/// The per-step stream state: text, partial tool calls, usage and the last finish reason.
struct StepStream {
    decoder: StreamDecoder,
    step: usize,
    text_id: String,
    text_parts: usize,
    text: String,
    text_open: bool,
    calls: BTreeMap<usize, PartialCall>,
    usage: TokenUsage,
    finish: Option<FinishReason>,
    error: Option<String>,
}

struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// A tool call whose arguments parsed, or the reason they did not.
struct ResolvedCall {
    call: ToolCall,
    error: Option<String>,
}

impl StepStream {
    fn new(step: usize, provider: crate::providers::Provider) -> Self {
        Self {
            decoder: StreamDecoder::new(provider, format!("{step}")),
            step,
            text_id: format!("text-{step}"),
            text_parts: 0,
            text: String::new(),
            text_open: false,
            calls: BTreeMap::new(),
            usage: TokenUsage::ZERO,
            finish: None,
            error: None,
        }
    }

    /// Handle one provider event: stream text, stream tool arguments, collect usage and errors.
    fn apply(&mut self, event: ProviderEvent, emit: &mut impl FnMut(TurnEvent)) {
        match event {
            ProviderEvent::TextDelta(delta) => {
                if !self.text_open {
                    self.text_open = true;
                    // A new text part after a tool call (Anthropic can interleave blocks) gets its
                    // own id, as the AI SDK does; the first part keeps the simple `text-<step>`.
                    self.text_id = if self.text_parts == 0 {
                        format!("text-{}", self.step)
                    } else {
                        format!("text-{}-{}", self.step, self.text_parts)
                    };
                    self.text_parts += 1;
                    emit(TurnEvent::TextStart {
                        id: self.text_id.clone(),
                    });
                }
                self.text.push_str(&delta);
                emit(TurnEvent::TextDelta {
                    id: self.text_id.clone(),
                    delta,
                });
            }
            ProviderEvent::ToolCallStart { index, id, name } => {
                self.close_text(emit);
                self.calls.insert(
                    index,
                    PartialCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: String::new(),
                    },
                );
                emit(TurnEvent::ToolInputStart {
                    tool_call_id: id,
                    tool_name: name,
                });
            }
            ProviderEvent::ToolCallDelta { index, delta } => {
                if let Some(call) = self.calls.get_mut(&index) {
                    call.arguments.push_str(&delta);
                }
                if !delta.is_empty()
                    && let Some(call) = self.calls.get(&index)
                {
                    emit(TurnEvent::ToolInputDelta {
                        tool_call_id: call.id.clone(),
                        input_text_delta: delta,
                    });
                }
            }
            // Completion is decided after the stream, so a provider that completes calls early
            // and one that completes them at the end take the same path.
            ProviderEvent::ToolCallComplete { .. } => {}
            ProviderEvent::Usage(usage) => {
                // Anthropic reports usage twice (message_start, then a cumulative output count in
                // message_delta); the larger value per direction is the step's total. OpenAI and
                // Workers AI report once.
                self.usage = TokenUsage::new(
                    self.usage.input_tokens.max(usage.input_tokens),
                    self.usage.output_tokens.max(usage.output_tokens),
                );
            }
            ProviderEvent::Finish(reason) => self.finish = Some(reason),
            ProviderEvent::Error(message) => self.error = Some(message),
        }
    }

    fn close_text(&mut self, emit: &mut impl FnMut(TurnEvent)) {
        if self.text_open {
            self.text_open = false;
            emit(TurnEvent::TextEnd {
                id: self.text_id.clone(),
            });
        }
    }

    /// Parse every call's arguments and emit its `tool-input-available` (or `tool-input-error`).
    fn finish_calls(&mut self, emit: &mut impl FnMut(TurnEvent)) -> Vec<ResolvedCall> {
        let calls = std::mem::take(&mut self.calls);
        calls
            .into_values()
            .map(|partial| {
                let raw = partial.arguments.trim();
                let parsed = if raw.is_empty() {
                    Ok(Value::Object(serde_json::Map::new()))
                } else {
                    serde_json::from_str::<Value>(raw)
                };
                match parsed {
                    Ok(input) if input.is_object() => {
                        emit(TurnEvent::ToolInputAvailable {
                            tool_call_id: partial.id.clone(),
                            tool_name: partial.name.clone(),
                            input: input.clone(),
                        });
                        ResolvedCall {
                            call: ToolCall {
                                id: partial.id,
                                name: partial.name,
                                input,
                            },
                            error: None,
                        }
                    }
                    other => {
                        let error = match other {
                            Ok(_) => "The tool call's input is not a JSON object.".to_owned(),
                            Err(error) => {
                                format!("The tool call's arguments are not valid JSON: {error}")
                            }
                        };
                        emit(TurnEvent::ToolInputError {
                            tool_call_id: partial.id.clone(),
                            tool_name: partial.name.clone(),
                            input: Value::String(partial.arguments.clone()),
                            error_text: error.clone(),
                        });
                        ResolvedCall {
                            call: ToolCall {
                                id: partial.id,
                                name: partial.name,
                                input: Value::Null,
                            },
                            error: Some(error),
                        }
                    }
                }
            })
            .collect()
    }
}

/// Run one tool and turn its answer into the card event and the model's tool result.
async fn execute_tool<E: ToolExecutor, F: FnMut(TurnEvent)>(
    executor: &E,
    call: &ToolCall,
    emit: &mut F,
) -> ChatMessage {
    match executor.execute(call).await {
        Ok(value) => {
            let compact = compact_result(&value, MAX_TOOL_RESULT_CHARS);
            emit(TurnEvent::ToolOutputAvailable {
                tool_call_id: call.id.clone(),
                output: compact.clone(),
            });
            ChatMessage::tool_result(call, compact.to_string())
        }
        Err(ToolError { message }) => {
            emit(TurnEvent::ToolOutputError {
                tool_call_id: call.id.clone(),
                error_text: message.clone(),
            });
            ChatMessage::tool_error(call, message)
        }
    }
}

fn find_tool<'a>(tools: &'a [ToolSpec], name: &str) -> Option<&'a ToolSpec> {
    tools.iter().find(|tool| tool.name == name)
}

/// Append a message to the model's conversation and to the outcome's new-message log, which the
/// Durable Object persists once the turn is over.
fn remember(conversation: &mut Vec<ChatMessage>, outcome: &mut TurnOutcome, message: ChatMessage) {
    conversation.push(message.clone());
    outcome.new_messages.push(message);
}

/// Emit `abort` and mark the turn cancelled.
fn stop<F: FnMut(TurnEvent)>(outcome: &mut TurnOutcome, emit: &mut F) -> TurnOutcome {
    emit(TurnEvent::Abort { reason: None });
    outcome.status = TurnStatus::Cancelled;
    outcome.clone()
}

/// Emit `error` and mark the turn failed.
fn fail<F: FnMut(TurnEvent)>(
    outcome: &mut TurnOutcome,
    message: String,
    emit: &mut F,
) -> TurnOutcome {
    emit(TurnEvent::Error {
        error_text: message.clone(),
    });
    outcome.status = TurnStatus::Error;
    outcome.error = Some(message);
    outcome.clone()
}

/// Stop mid-step: close the text part, keep what the model already said as a partial assistant
/// message (a stopped answer is still part of the conversation), then emit `abort`.
fn stop_stream<F: FnMut(TurnEvent)>(
    outcome: &mut TurnOutcome,
    emit: &mut F,
    stream: &mut StepStream,
) -> TurnOutcome {
    stream.close_text(emit);
    if !stream.text.is_empty() {
        outcome
            .new_messages
            .push(ChatMessage::assistant(std::mem::take(&mut stream.text)));
    }
    stop(outcome, emit)
}

/// Fail mid-step: keep the partial answer, then emit the error.
fn fail_stream<F: FnMut(TurnEvent)>(
    outcome: &mut TurnOutcome,
    emit: &mut F,
    stream: &mut StepStream,
    message: String,
) -> TurnOutcome {
    stream.close_text(emit);
    if !stream.text.is_empty() {
        outcome
            .new_messages
            .push(ChatMessage::assistant(std::mem::take(&mut stream.text)));
    }
    fail(outcome, message, emit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{ApiKey, GATEWAY_BASE_URL, Provider};
    use crate::tools::ScriptedExecutor;
    use crate::transport::{ScriptedTransport, TransportError};
    use serde_json::json;

    fn model() -> AssistantModel {
        AssistantModel {
            provider: Provider::Gateway,
            model: "openai/gpt-6-luna".to_owned(),
            vision: true,
            reasoning: Some("medium".to_owned()),
            base_url: GATEWAY_BASE_URL.to_owned(),
            api_key: Some(ApiKey::new("test-gateway-key")),
        }
    }

    fn caps() -> AssistantCaps {
        AssistantCaps {
            user_per_minute: 100,
            ..AssistantCaps::default()
        }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec::read(
                "get-metrics",
                "Metrics",
                "Reads the overview cards",
                json!({"type": "object"}),
            ),
            ToolSpec::write(
                "grant-customer-entitlement",
                "Grant entitlement",
                "Grants access",
                json!({"type": "object"}),
            ),
        ]
    }

    fn input(messages: Vec<ChatMessage>) -> TurnInput {
        TurnInput {
            message_id: "msg_1".to_owned(),
            messages,
            usage: UsageToday::default(),
            approvals: Vec::new(),
            minute_allowed: true,
        }
    }

    /// One complete OpenAI-style step: optional text, optional tool calls, usage and finish.
    fn step(chunks: &[Value]) -> Vec<Vec<u8>> {
        let body: String = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect();
        vec![body.into_bytes()]
    }

    fn text_step(text: &str, finish: &str, input_tokens: u64, output_tokens: u64) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"content":text}}]}),
            json!({"choices":[{"delta":{},"finish_reason":finish}],"usage":{"prompt_tokens":input_tokens,"completion_tokens":output_tokens}}),
        ])
    }

    fn tool_step(name: &str, arguments: &str, id: &str) -> Vec<Vec<u8>> {
        step(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":""}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":arguments}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":100,"completion_tokens":20}}),
        ])
    }

    fn context<'a>(
        model: &'a AssistantModel,
        tools: &'a [ToolSpec],
        caps: &'a AssistantCaps,
    ) -> TurnContext<'a> {
        TurnContext {
            model,
            instructions: "You are FullRevenue AI.",
            tools,
            caps,
        }
    }

    fn run(
        transport: &ScriptedTransport,
        executor: &ScriptedExecutor,
        context: &TurnContext<'_>,
        input: TurnInput,
    ) -> (TurnOutcome, Vec<TurnEvent>) {
        let mut events = Vec::new();
        let outcome = futures::executor::block_on(run_turn(
            transport,
            executor,
            context,
            input,
            &NotCancelled,
            &mut |event| events.push(event),
        ));
        (outcome, events)
    }

    #[test]
    fn a_text_turn_streams_deltas_and_finishes_with_usage() {
        let transport = ScriptedTransport::new().then_bytes(step(&[
            json!({"choices":[{"delta":{"content":"MRR is "}}]}),
            json!({"choices":[{"delta":{"content":"$12."}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":12}}),
        ]));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("how is MRR?")]),
        );

        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.steps, 1);
        assert_eq!(outcome.usage, TokenUsage::new(100, 12));
        assert_eq!(outcome.usage_today.user.turns, 1);
        assert_eq!(outcome.usage_today.project.tokens, 112);
        assert_eq!(outcome.usage_today.project.turns, 1);
        assert_eq!(outcome.usage_today.server.tokens, 112);
        assert_eq!(outcome.finish_reason, Some(FinishReason::Stop));
        assert_eq!(
            events,
            vec![
                TurnEvent::Start {
                    message_id: "msg_1".to_owned()
                },
                TurnEvent::StepStart { step: 0 },
                TurnEvent::TextStart {
                    id: "text-0".to_owned()
                },
                TurnEvent::TextDelta {
                    id: "text-0".to_owned(),
                    delta: "MRR is ".to_owned()
                },
                TurnEvent::TextDelta {
                    id: "text-0".to_owned(),
                    delta: "$12.".to_owned()
                },
                TurnEvent::TextEnd {
                    id: "text-0".to_owned()
                },
                TurnEvent::StepFinish {
                    step: 0,
                    usage: TokenUsage::new(100, 12)
                },
                TurnEvent::Finish {
                    reason: FinishReason::Stop
                },
            ]
        );
        // The transcript the model read is the window plus the system prompt built by the caller.
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].1.max_output_tokens, MAX_OUTPUT_TOKENS);
        assert_eq!(requests[0].1.messages[0].text, "how is MRR?");
    }

    #[test]
    fn a_tool_step_runs_the_tool_and_the_next_step_reads_its_result() {
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step("get-metrics", "{}", "call_read"))
            .then_bytes(text_step("MRR is $1.", "stop", 80, 10));
        let executor = ScriptedExecutor::new().returns("get-metrics", json!({"mrr": 1}));
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("mrr?")]),
        );

        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.steps, 2);
        assert_eq!(outcome.tools_run, 1);
        assert_eq!(outcome.usage, TokenUsage::new(180, 30));
        assert_eq!(executor.calls().len(), 1);
        assert_eq!(executor.calls()[0].name, "get-metrics");

        // The card gets start → arguments → result.
        assert!(events.contains(&TurnEvent::ToolInputStart {
            tool_call_id: "call_read".to_owned(),
            tool_name: "get-metrics".to_owned()
        }));
        assert!(events.contains(&TurnEvent::ToolInputAvailable {
            tool_call_id: "call_read".to_owned(),
            tool_name: "get-metrics".to_owned(),
            input: json!({})
        }));
        assert!(events.contains(&TurnEvent::ToolOutputAvailable {
            tool_call_id: "call_read".to_owned(),
            output: json!({"mrr": 1})
        }));
        assert!(events.contains(&TurnEvent::Finish {
            reason: FinishReason::Stop
        }));

        // The second request carries the assistant's tool call and the tool's result.
        let requests = transport.requests();
        assert_eq!(requests.len(), 2);
        let messages = &requests[1].1.messages;
        assert!(messages.iter().any(|message| {
            message.role == crate::history::ChatRole::Assistant && !message.tool_calls.is_empty()
        }));
        let result = messages
            .iter()
            .find(|message| message.role == crate::history::ChatRole::Tool)
            .unwrap();
        assert_eq!(result.tool_call_id.as_deref(), Some("call_read"));
        assert_eq!(result.text, "{\"mrr\":1}");
        assert!(!result.is_error);
    }

    #[test]
    fn a_write_waits_for_an_approval_and_runs_once_approved() {
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step(
                "grant-customer-entitlement",
                r#"{"customer_id":"c1"}"#,
                "call_write",
            ))
            .then_bytes(text_step("Done.", "stop", 20, 5));
        let executor = ScriptedExecutor::new().returns(
            "grant-customer-entitlement",
            json!({"entitlements": {"active": []}}),
        );
        let model = model();
        let tools = tools();
        let caps = caps();
        let ctx = context(&model, &tools, &caps);

        let (outcome, events) = run(
            &transport,
            &executor,
            &ctx,
            input(vec![ChatMessage::user("grant pro to c1")]),
        );
        assert_eq!(outcome.status, TurnStatus::AwaitingApproval);
        assert_eq!(outcome.steps, 1);
        assert_eq!(outcome.tools_run, 0);
        assert_eq!(outcome.pending_approvals.len(), 1);
        assert_eq!(outcome.pending_approvals[0].id, "call_write");
        assert!(events.contains(&TurnEvent::ToolApprovalRequest {
            approval_id: "appr_call_write".to_owned(),
            tool_call_id: "call_write".to_owned()
        }));
        assert!(events.contains(&TurnEvent::Finish {
            reason: FinishReason::ToolCalls
        }));
        // Nothing ran before the approval.
        assert!(executor.calls().is_empty());

        // The approved continuation: the stored assistant turn, the decision, then the model.
        let call = ToolCall::new(
            "call_write",
            "grant-customer-entitlement",
            json!({"customer_id":"c1"}),
        );
        let (outcome, events) = run(
            &transport,
            &executor,
            &ctx,
            TurnInput {
                approvals: vec![Approval {
                    call: call.clone(),
                    decision: ApprovalDecision::Approve,
                }],
                messages: vec![
                    ChatMessage::user("grant pro to c1"),
                    ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                ],
                ..input(Vec::new())
            },
        );
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.tools_run, 1);
        assert_eq!(executor.calls().len(), 1);
        assert!(events.contains(&TurnEvent::ToolOutputAvailable {
            tool_call_id: "call_write".to_owned(),
            output: json!({"entitlements": {"active": []}})
        }));
        // The model's first request already contains the executed result.
        let requests = transport.requests();
        let last = requests.last().unwrap();
        let result = last
            .1
            .messages
            .iter()
            .find(|message| message.role == crate::history::ChatRole::Tool)
            .unwrap();
        assert_eq!(result.tool_call_id.as_deref(), Some("call_write"));
    }

    #[test]
    fn a_denied_write_is_reported_to_the_model_and_never_runs() {
        let transport = ScriptedTransport::new().then_bytes(text_step(
            "OK, I did not change anything.",
            "stop",
            10,
            5,
        ));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let call = ToolCall::new(
            "call_write",
            "grant-customer-entitlement",
            json!({"customer_id":"c1"}),
        );
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            TurnInput {
                approvals: vec![Approval {
                    call: call.clone(),
                    decision: ApprovalDecision::Deny {
                        reason: Some("not this customer".to_owned()),
                    },
                }],
                messages: vec![
                    ChatMessage::user("grant pro to c1"),
                    ChatMessage::assistant_tool_calls("", vec![call]),
                ],
                ..input(Vec::new())
            },
        );
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.tools_run, 0);
        assert!(executor.calls().is_empty());
        assert!(events.contains(&TurnEvent::ToolOutputDenied {
            tool_call_id: "call_write".to_owned()
        }));
        let request = &transport.requests()[0].1;
        let result = request
            .messages
            .iter()
            .find(|message| message.role == crate::history::ChatRole::Tool)
            .unwrap();
        assert_eq!(result.text, "execution-denied: not this customer");
        assert!(result.is_error);
    }

    #[test]
    fn at_most_eight_model_steps_run() {
        let mut transport = ScriptedTransport::new();
        for index in 0..10 {
            transport =
                transport.then_bytes(tool_step("get-metrics", "{}", &format!("call_{index}")));
        }
        let executor = ScriptedExecutor::new().returns("get-metrics", json!({}));
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("loop")]),
        );
        assert_eq!(outcome.status, TurnStatus::MaxSteps);
        assert_eq!(outcome.steps, MAX_STEPS);
        assert_eq!(transport.requests().len(), MAX_STEPS);
        assert_eq!(executor.calls().len(), MAX_STEPS);
        // The last step still emitted its finish-step and the turn ended with finish(tool-calls).
        assert!(events.contains(&TurnEvent::StepFinish {
            step: MAX_STEPS - 1,
            usage: TokenUsage::new(100, 20)
        }));
        assert_eq!(
            events.last(),
            Some(&TurnEvent::Finish {
                reason: FinishReason::ToolCalls
            })
        );
    }

    #[test]
    fn a_token_cap_stops_the_turn_after_the_step_that_crossed_it() {
        // Mirrors the TypeScript test: a tool every step, 150 tokens a step, a 200-token cap → two
        // model calls, not three.
        let transport = ScriptedTransport::new()
            .then_bytes(step(&[
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"get-metrics","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":100,"completion_tokens":50}}),
            ]))
            .then_bytes(step(&[
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_2","function":{"name":"get-metrics","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":100,"completion_tokens":50}}),
            ]))
            .then_bytes(text_step("never", "stop", 1, 1));
        let executor = ScriptedExecutor::new().returns("get-metrics", json!({}));
        let model = model();
        let tools = tools();
        let caps = AssistantCaps {
            user_tokens_per_day: 200,
            ..caps()
        };
        let (outcome, _) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("loop")]),
        );
        assert_eq!(outcome.status, TurnStatus::OverCap);
        assert_eq!(outcome.steps, 2);
        assert_eq!(transport.requests().len(), 2);
        assert_eq!(outcome.usage, TokenUsage::new(200, 100));
        assert_eq!(outcome.usage_today.user.tokens, 300);
    }

    #[test]
    fn a_refused_turn_makes_no_model_call_and_shows_the_cap_message() {
        let transport = ScriptedTransport::new();
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = AssistantCaps {
            user_tokens_per_day: 10,
            ..caps()
        };
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            TurnInput {
                usage: UsageToday {
                    user: crate::caps::Usage {
                        turns: 0,
                        tokens: 10,
                    },
                    ..UsageToday::default()
                },
                ..input(vec![ChatMessage::user("hi")])
            },
        );
        assert_eq!(outcome.status, TurnStatus::Refused);
        assert!(outcome.error.unwrap().contains("allowance"));
        assert!(transport.requests().is_empty());
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], TurnEvent::Error { .. }));
    }

    #[test]
    fn the_minute_limiter_refuses_before_the_daily_counters() {
        let transport = ScriptedTransport::new();
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            TurnInput {
                minute_allowed: false,
                ..input(vec![ChatMessage::user("hi")])
            },
        );
        assert_eq!(outcome.status, TurnStatus::Refused);
        let text = match &events[0] {
            TurnEvent::Error { error_text } => error_text.clone(),
            other => panic!("expected an error, got {other:?}"),
        };
        assert!(text.contains("questions a minute"), "{text}");
        assert_eq!(outcome.usage_today.user.turns, 0);
    }

    #[test]
    fn a_provider_http_error_is_mapped_without_the_raw_body() {
        let transport = ScriptedTransport::new().then_status(
            401,
            r#"{"error":{"message":"Incorrect key sk-live-secret"}}"#,
        );
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("hi")]),
        );
        assert_eq!(outcome.status, TurnStatus::Error);
        let text = outcome.error.unwrap();
        assert!(text.contains("refused the API key"), "{text}");
        assert!(!text.contains("sk-live-secret"), "{text}");
        assert!(matches!(events.last(), Some(TurnEvent::Error { .. })));
        // No finish after an error.
        assert!(!events.contains(&TurnEvent::Finish {
            reason: FinishReason::Stop
        }));
    }

    #[test]
    fn a_timeout_mid_stream_is_an_error_after_the_text_it_delivered() {
        let transport = ScriptedTransport::new().then_stream_error(
            step(&[
                json!({"choices":[{"delta":{"content":"half an answer"}}]}),
                json!({"choices":[{"delta":{"content":" and more"}}]}),
            ]),
            TransportError::Timeout,
        );
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("hi")]),
        );
        assert_eq!(outcome.status, TurnStatus::Error);
        assert_eq!(
            outcome.error.as_deref(),
            Some("The model took too long to answer. Try again.")
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, TurnEvent::TextDelta { .. }))
                .count(),
            2
        );
        assert!(matches!(events.last(), Some(TurnEvent::Error { .. })));
    }

    #[test]
    fn malformed_sse_stops_the_turn_with_an_error() {
        let transport = ScriptedTransport::new().then_bytes(vec![b"data: {not json\n\n".to_vec()]);
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("hi")]),
        );
        assert_eq!(outcome.status, TurnStatus::Error);
        assert!(outcome.error.unwrap().contains("could not be read"));
        assert!(matches!(events.last(), Some(TurnEvent::Error { .. })));
    }

    #[test]
    fn stop_before_the_first_step_aborts_without_a_request() {
        let transport = ScriptedTransport::new();
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let cancel = CancelFlag::new();
        cancel.cancel();
        let mut events = Vec::new();
        let outcome = futures::executor::block_on(run_turn(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("hi")]),
            &cancel,
            &mut |event| events.push(event),
        ));
        assert_eq!(outcome.status, TurnStatus::Cancelled);
        assert_eq!(outcome.steps, 0);
        assert!(transport.requests().is_empty());
        assert_eq!(events.last(), Some(&TurnEvent::Abort { reason: None }));
    }

    #[test]
    fn stop_mid_stream_keeps_the_text_already_shown_and_sends_no_finish() {
        let transport = ScriptedTransport::new().then_bytes(step(&[
            json!({"choices":[{"delta":{"content":"first "}}]}),
            json!({"choices":[{"delta":{"content":"second"}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
        ]));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let cancel = CancelFlag::new();
        let mut events = Vec::new();
        let outcome = futures::executor::block_on(run_turn(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("hi")]),
            &cancel,
            &mut |event| {
                // Press Stop as soon as the first token reaches the browser.
                if matches!(event, TurnEvent::TextDelta { .. }) {
                    cancel.cancel();
                }
                events.push(event);
            },
        ));
        assert_eq!(outcome.status, TurnStatus::Cancelled);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, TurnEvent::TextDelta { .. }))
                .count(),
            1
        );
        assert_eq!(events.last(), Some(&TurnEvent::Abort { reason: None }));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TurnEvent::Finish { .. }))
        );
    }

    #[test]
    fn an_unknown_tool_and_invalid_arguments_are_tool_errors_the_model_reads() {
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step("delete-everything", "{}", "call_unknown"))
            .then_bytes(tool_step("get-metrics", "{not json", "call_bad"))
            .then_bytes(text_step("I could not do that.", "stop", 5, 5));
        let executor = ScriptedExecutor::new().returns("get-metrics", json!({}));
        let model = model();
        let tools = tools();
        let caps = caps();
        let (outcome, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("go")]),
        );
        assert_eq!(outcome.status, TurnStatus::Completed);
        assert_eq!(outcome.steps, 3);
        assert_eq!(outcome.tools_run, 0);
        assert!(events.contains(&TurnEvent::ToolOutputError {
            tool_call_id: "call_unknown".to_owned(),
            error_text:
                "No tool named \"delete-everything\" is available in this conversation.".to_owned()
        }));
        assert!(events
            .iter()
            .any(|event| matches!(event, TurnEvent::ToolInputError { tool_call_id, .. } if tool_call_id == "call_bad")));
        // Both errors reached the model as tool results.
        let requests = transport.requests();
        let last = requests.last().unwrap();
        let errors = last
            .1
            .messages
            .iter()
            .filter(|message| message.role == crate::history::ChatRole::Tool && message.is_error)
            .count();
        assert_eq!(errors, 2);
        assert!(executor.calls().is_empty());
    }

    #[test]
    fn the_model_reads_the_window_and_leading_tool_orphans_are_dropped() {
        let transport = ScriptedTransport::new().then_bytes(text_step("ok", "stop", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let call = ToolCall::new("call_old", "get-metrics", json!({}));
        let mut messages = Vec::new();
        messages.push(ChatMessage::tool_result(&call, "{}"));
        for index in 0..(crate::history::MODEL_MESSAGES + 10) {
            messages.push(if index % 2 == 0 {
                ChatMessage::user(format!("u{index}"))
            } else {
                ChatMessage::assistant(format!("a{index}"))
            });
        }
        let (_, _) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(messages),
        );
        let request = &transport.requests()[0].1;
        assert!(request.messages.len() <= crate::history::MODEL_MESSAGES);
        assert_eq!(request.messages[0].role, crate::history::ChatRole::User);
        assert!(
            !request
                .messages
                .iter()
                .any(|message| message.tool_call_id.as_deref() == Some("call_old"))
        );
    }

    #[test]
    fn a_write_left_waiting_for_approval_is_dropped_from_the_next_question() {
        // The previous answer stopped at an approval card the user did not answer; asking a new
        // question must not send an assistant tool call with no result (providers reject that).
        let transport = ScriptedTransport::new().then_bytes(text_step("sure", "stop", 1, 1));
        let executor = ScriptedExecutor::new();
        let model = model();
        let tools = tools();
        let caps = caps();
        let call = ToolCall::new(
            "call_waiting",
            "grant-customer-entitlement",
            json!({"customer_id":"c1"}),
        );
        let (outcome, _) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![
                ChatMessage::user("grant pro to c1"),
                ChatMessage::assistant_tool_calls("", vec![call]),
                ChatMessage::user("never mind, what is MRR?"),
            ]),
        );
        assert_eq!(outcome.status, TurnStatus::Completed);
        let messages = &transport.requests()[0].1.messages;
        assert!(
            !messages
                .iter()
                .any(|message| !message.tool_calls.is_empty())
        );
        assert!(
            !messages
                .iter()
                .any(|message| message.role == crate::history::ChatRole::Tool)
        );
        assert_eq!(messages.last().unwrap().text, "never mind, what is MRR?");
    }

    #[test]
    fn a_tool_result_is_compacted_before_the_model_and_the_card_see_it() {
        let transport = ScriptedTransport::new()
            .then_bytes(tool_step("get-metrics", "{}", "call_read"))
            .then_bytes(text_step("ok", "stop", 1, 1));
        let executor = ScriptedExecutor::new().returns(
            "get-metrics",
            json!({
                "api_key": "sk_live_1234567890abcdef",
                "items": (0..100).map(|i| json!({"id": i, "name": "x".repeat(200)})).collect::<Vec<_>>()
            }),
        );
        let model = model();
        let tools = tools();
        let caps = caps();
        let (_, events) = run(
            &transport,
            &executor,
            &context(&model, &tools, &caps),
            input(vec![ChatMessage::user("mrr?")]),
        );
        let output = events
            .iter()
            .find_map(|event| match event {
                TurnEvent::ToolOutputAvailable { output, .. } => Some(output.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(output["api_key"], "[hidden]");
        assert!(output["items"].as_array().unwrap().len() < 100);
        // The model's tool message holds the same compacted JSON.
        let request = &transport.requests()[1].1;
        let result = request
            .messages
            .iter()
            .find(|message| message.role == crate::history::ChatRole::Tool)
            .unwrap();
        assert!(result.text.contains("[hidden]"));
        assert!(!result.text.contains("sk_live_1234567890abcdef"));
    }
}
