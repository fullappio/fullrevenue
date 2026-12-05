//! The output event stream the dashboard already knows how to read.
//!
//! The dashboard's chat is AI SDK 7's `useChat`/`useAgentChat` (pinned `ai@7.0.60`,
//! `@ai-sdk/react@4.0.63`, PRD `prd/ai-assistant/PRD.md` §1). Both transports carry the same
//! **UI message stream**: SSE frames of `data: <JSON>` where each JSON object has a `type` from
//! [`UiChunk`], followed by `data: [DONE]`. The TypeScript produces it with
//! `toUIMessageStream()`; this module produces byte-identical frames from [`TurnEvent`]s, so the
//! Leptos chat can render text, tool cards, approval cards, done and error without a translation
//! layer.
//!
//! The chunk vocabulary is the subset the assistant uses (AI SDK 7's `UIMessageChunk`):
//!
//! | Chunk | Meaning |
//! |---|---|
//! | `start` / `finish` | the answer's boundaries (`messageId` on start) |
//! | `start-step` / `finish-step` | one model step (up to 8 per turn) |
//! | `text-start` / `text-delta` / `text-end` | the answer's markdown, streamed |
//! | `tool-input-start` / `tool-input-delta` / `tool-input-available` | a tool card's arguments |
//! | `tool-approval-request` | a write card waiting for Approve/Deny |
//! | `tool-output-available` / `tool-output-error` / `tool-output-denied` | the card's result |
//! | `error` | the answer failed; `errorText` is shown above Retry |
//! | `abort` | the user pressed Stop |
//!
//! The headers (`x-vercel-ai-ui-message-stream: v1`, `content-type: text/event-stream`) are the
//! ones `createUIMessageStreamResponse` sets; [`SSE_HEADERS`] keeps them in one place.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::caps::TokenUsage;
use crate::dialect::FinishReason;

/// One frame of the AI SDK UI message stream.
///
/// Serialized as `{"type": "text-delta", "id": "…", "delta": "…"}`: the tag is kebab-case, the
/// fields are camelCase, exactly as the AI SDK's schema expects. Optional fields are omitted
/// rather than sent as `null`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum UiChunk {
    /// The answer begins. `messageId` lets the dashboard keep one message across a reconnect.
    Start {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    /// One model step begins.
    StartStep,
    TextStart {
        id: String,
    },
    TextDelta {
        id: String,
        delta: String,
    },
    TextEnd {
        id: String,
    },
    ToolInputStart {
        tool_call_id: String,
        tool_name: String,
    },
    ToolInputDelta {
        tool_call_id: String,
        input_text_delta: String,
    },
    /// The tool's arguments are complete and parse as JSON.
    ToolInputAvailable {
        tool_call_id: String,
        tool_name: String,
        input: Value,
    },
    /// The model sent arguments that are not JSON. The card shows the error; the model is told.
    ToolInputError {
        tool_call_id: String,
        tool_name: String,
        /// The raw argument text the model sent, for the card's detail view.
        input: Value,
        error_text: String,
    },
    /// A write is waiting for the user. `approval_id` is the id the browser sends back with its
    /// decision (a signature is remaining work; never trust this value as proof of approval).
    ToolApprovalRequest {
        approval_id: String,
        tool_call_id: String,
    },
    ToolOutputAvailable {
        tool_call_id: String,
        output: Value,
    },
    ToolOutputError {
        tool_call_id: String,
        error_text: String,
    },
    /// The user denied the write; nothing ran.
    ToolOutputDenied {
        tool_call_id: String,
    },
    /// One model step is over (after its tool calls and results).
    FinishStep,
    /// The answer is over. `finishReason` is `stop`, `tool-calls`, `length`, `content-filter` or
    /// `error`.
    Finish {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
    },
    /// The user pressed Stop; no `finish` follows.
    Abort {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The answer failed; the dashboard shows this text with Retry.
    Error {
        error_text: String,
    },
}

impl UiChunk {
    /// The `data: …` frame, including the blank line that ends it.
    pub fn to_sse(&self) -> String {
        let json = serde_json::to_string(self).expect("a UI chunk always serializes");
        format!("data: {json}\n\n")
    }

    /// The chunk's JSON, for storage and tests.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("a UI chunk always serializes")
    }
}

/// The last frame of every UI message stream, as `JsonToSseTransformStream` writes it.
pub const DONE_FRAME: &str = "data: [DONE]\n\n";

/// The response headers `createUIMessageStreamResponse` sets.
pub const SSE_HEADERS: [(&str, &str); 5] = [
    ("content-type", "text/event-stream"),
    ("cache-control", "no-cache"),
    ("connection", "keep-alive"),
    ("x-vercel-ai-ui-message-stream", "v1"),
    ("x-accel-buffering", "no"),
];

/// What one turn emits, before it is turned into [`UiChunk`]s.
///
/// The Durable Object can store these events in SQLite as they arrive (the resumable-stream
/// work) and encode them for the socket; the self-host SSE route encodes them directly. Usage is
/// carried here but not on the wire: the AI SDK reports usage to the client through message
/// metadata, which the assistant does not send.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnEvent {
    Start {
        message_id: String,
    },
    StepStart {
        step: usize,
    },
    TextStart {
        id: String,
    },
    TextDelta {
        id: String,
        delta: String,
    },
    TextEnd {
        id: String,
    },
    ToolInputStart {
        tool_call_id: String,
        tool_name: String,
    },
    ToolInputDelta {
        tool_call_id: String,
        input_text_delta: String,
    },
    ToolInputAvailable {
        tool_call_id: String,
        tool_name: String,
        input: Value,
    },
    ToolInputError {
        tool_call_id: String,
        tool_name: String,
        input: Value,
        error_text: String,
    },
    ToolApprovalRequest {
        approval_id: String,
        tool_call_id: String,
    },
    ToolOutputAvailable {
        tool_call_id: String,
        output: Value,
    },
    ToolOutputError {
        tool_call_id: String,
        error_text: String,
    },
    ToolOutputDenied {
        tool_call_id: String,
    },
    /// The step is over (after its tool calls and results). The usage is for the caller's daily
    /// counters; the UI chunk is `finish-step`.
    StepFinish {
        step: usize,
        usage: TokenUsage,
    },
    Finish {
        reason: FinishReason,
    },
    Abort {
        reason: Option<String>,
    },
    Error {
        error_text: String,
    },
}

impl TurnEvent {
    /// The UI chunks this event becomes: one chunk per event.
    pub fn chunks(&self) -> Vec<UiChunk> {
        match self {
            Self::Start { message_id } => vec![UiChunk::Start {
                message_id: Some(message_id.clone()),
            }],
            Self::StepStart { .. } => vec![UiChunk::StartStep],
            Self::TextStart { id } => vec![UiChunk::TextStart { id: id.clone() }],
            Self::TextDelta { id, delta } => vec![UiChunk::TextDelta {
                id: id.clone(),
                delta: delta.clone(),
            }],
            Self::TextEnd { id } => vec![UiChunk::TextEnd { id: id.clone() }],
            Self::ToolInputStart {
                tool_call_id,
                tool_name,
            } => vec![UiChunk::ToolInputStart {
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
            }],
            Self::ToolInputDelta {
                tool_call_id,
                input_text_delta,
            } => vec![UiChunk::ToolInputDelta {
                tool_call_id: tool_call_id.clone(),
                input_text_delta: input_text_delta.clone(),
            }],
            Self::ToolInputAvailable {
                tool_call_id,
                tool_name,
                input,
            } => vec![UiChunk::ToolInputAvailable {
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
                input: input.clone(),
            }],
            Self::ToolInputError {
                tool_call_id,
                tool_name,
                input,
                error_text,
            } => vec![UiChunk::ToolInputError {
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
                input: input.clone(),
                error_text: error_text.clone(),
            }],
            Self::ToolApprovalRequest {
                approval_id,
                tool_call_id,
            } => vec![UiChunk::ToolApprovalRequest {
                approval_id: approval_id.clone(),
                tool_call_id: tool_call_id.clone(),
            }],
            Self::ToolOutputAvailable {
                tool_call_id,
                output,
            } => vec![UiChunk::ToolOutputAvailable {
                tool_call_id: tool_call_id.clone(),
                output: output.clone(),
            }],
            Self::ToolOutputError {
                tool_call_id,
                error_text,
            } => vec![UiChunk::ToolOutputError {
                tool_call_id: tool_call_id.clone(),
                error_text: error_text.clone(),
            }],
            Self::ToolOutputDenied { tool_call_id } => vec![UiChunk::ToolOutputDenied {
                tool_call_id: tool_call_id.clone(),
            }],
            Self::StepFinish { .. } => vec![UiChunk::FinishStep],
            Self::Finish { reason } => vec![UiChunk::Finish {
                finish_reason: Some(reason.ui_label().to_owned()),
            }],
            Self::Abort { reason } => vec![UiChunk::Abort {
                reason: reason.clone(),
            }],
            Self::Error { error_text } => vec![UiChunk::Error {
                error_text: error_text.clone(),
            }],
        }
    }

    /// The event's SSE frames.
    pub fn to_sse(&self) -> String {
        self.chunks()
            .iter()
            .map(UiChunk::to_sse)
            .collect::<String>()
    }
}

/// Encode a whole turn, ending with `data: [DONE]` like the AI SDK response.
pub fn encode_events<'a>(events: impl IntoIterator<Item = &'a TurnEvent>) -> String {
    let mut out = String::new();
    for event in events {
        out.push_str(&event.to_sse());
    }
    out.push_str(DONE_FRAME);
    out
}

/// Merge adjacent text deltas of the same part into one, like `coalesce` in the self-host route.
///
/// The self-host server stores chunks as they stream; one row per token is wasteful, so it writes
/// one row per flush. The same rule applies to the Durable Object's resumable log.
pub fn coalesce(chunks: &[UiChunk]) -> Vec<UiChunk> {
    let mut out: Vec<UiChunk> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        match (out.last_mut(), chunk) {
            (
                Some(UiChunk::TextDelta {
                    id: previous_id,
                    delta: previous,
                }),
                UiChunk::TextDelta { id, delta },
            ) if previous_id == id => previous.push_str(delta),
            _ => out.push(chunk.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_chunks_match_the_ai_sdk_wire_names() {
        assert_eq!(
            UiChunk::TextStart { id: "t".into() }.to_json(),
            json!({"type": "text-start", "id": "t"})
        );
        assert_eq!(
            UiChunk::TextDelta {
                id: "t".into(),
                delta: "hi".into()
            }
            .to_json(),
            json!({"type": "text-delta", "id": "t", "delta": "hi"})
        );
        assert_eq!(
            UiChunk::Start {
                message_id: Some("msg_1".into())
            }
            .to_json(),
            json!({"type": "start", "messageId": "msg_1"})
        );
        assert_eq!(
            UiChunk::Finish {
                finish_reason: Some("tool-calls".into())
            }
            .to_json(),
            json!({"type": "finish", "finishReason": "tool-calls"})
        );
        assert_eq!(UiChunk::StartStep.to_json(), json!({"type": "start-step"}));
        assert_eq!(
            UiChunk::FinishStep.to_json(),
            json!({"type": "finish-step"})
        );
    }

    #[test]
    fn optional_fields_are_omitted_rather_than_null() {
        assert_eq!(
            UiChunk::Start { message_id: None }.to_json(),
            json!({"type": "start"})
        );
        assert_eq!(
            UiChunk::Finish {
                finish_reason: None
            }
            .to_json(),
            json!({"type": "finish"})
        );
        assert_eq!(
            UiChunk::Abort { reason: None }.to_json(),
            json!({"type": "abort"})
        );
    }

    #[test]
    fn tool_and_approval_chunks_use_camel_case_fields() {
        assert_eq!(
            UiChunk::ToolInputStart {
                tool_call_id: "call_1".into(),
                tool_name: "get-metrics".into()
            }
            .to_json(),
            json!({"type": "tool-input-start", "toolCallId": "call_1", "toolName": "get-metrics"})
        );
        assert_eq!(
            UiChunk::ToolInputDelta {
                tool_call_id: "call_1".into(),
                input_text_delta: "{\"a\":".into()
            }
            .to_json(),
            json!({"type": "tool-input-delta", "toolCallId": "call_1", "inputTextDelta": "{\"a\":"})
        );
        assert_eq!(
            UiChunk::ToolInputAvailable {
                tool_call_id: "call_1".into(),
                tool_name: "get-metrics".into(),
                input: json!({"chart": "mrr"})
            }
            .to_json(),
            json!({"type": "tool-input-available", "toolCallId": "call_1", "toolName": "get-metrics", "input": {"chart": "mrr"}})
        );
        assert_eq!(
            UiChunk::ToolApprovalRequest {
                approval_id: "appr_call_1".into(),
                tool_call_id: "call_1".into()
            }
            .to_json(),
            json!({"type": "tool-approval-request", "approvalId": "appr_call_1", "toolCallId": "call_1"})
        );
        assert_eq!(
            UiChunk::ToolOutputAvailable {
                tool_call_id: "call_1".into(),
                output: json!({"mrr": 123})
            }
            .to_json(),
            json!({"type": "tool-output-available", "toolCallId": "call_1", "output": {"mrr": 123}})
        );
        assert_eq!(
            UiChunk::ToolOutputError {
                tool_call_id: "call_1".into(),
                error_text: "nope".into()
            }
            .to_json(),
            json!({"type": "tool-output-error", "toolCallId": "call_1", "errorText": "nope"})
        );
        assert_eq!(
            UiChunk::ToolOutputDenied {
                tool_call_id: "call_1".into()
            }
            .to_json(),
            json!({"type": "tool-output-denied", "toolCallId": "call_1"})
        );
        assert_eq!(
            UiChunk::ToolInputError {
                tool_call_id: "call_1".into(),
                tool_name: "x".into(),
                input: json!("{oops"),
                error_text: "bad".into()
            }
            .to_json(),
            json!({"type": "tool-input-error", "toolCallId": "call_1", "toolName": "x", "input": "{oops", "errorText": "bad"})
        );
    }

    #[test]
    fn error_and_abort_chunks_match_their_text_fields() {
        assert_eq!(
            UiChunk::Error {
                error_text: "model down".into()
            }
            .to_json(),
            json!({"type": "error", "errorText": "model down"})
        );
        assert_eq!(
            UiChunk::Abort {
                reason: Some("Stopped".into())
            }
            .to_json(),
            json!({"type": "abort", "reason": "Stopped"})
        );
    }

    #[test]
    fn a_chunk_serializes_to_an_sse_frame_with_a_blank_line() {
        let frame = UiChunk::TextDelta {
            id: "t".into(),
            delta: "hello".into(),
        }
        .to_sse();
        assert_eq!(
            frame,
            "data: {\"type\":\"text-delta\",\"id\":\"t\",\"delta\":\"hello\"}\n\n"
        );
    }

    #[test]
    fn a_whole_turn_ends_with_the_done_frame() {
        let events = vec![
            TurnEvent::Start {
                message_id: "msg_1".into(),
            },
            TurnEvent::TextStart { id: "t".into() },
            TurnEvent::TextDelta {
                id: "t".into(),
                delta: "hi".into(),
            },
            TurnEvent::TextEnd { id: "t".into() },
            TurnEvent::Finish {
                reason: FinishReason::Stop,
            },
        ];
        let sse = encode_events(&events);
        assert!(sse.starts_with("data: {\"type\":\"start\""), "{sse}");
        assert!(sse.contains("data: {\"type\":\"text-delta\""), "{sse}");
        assert!(sse.ends_with("data: [DONE]\n\n"), "{sse}");
        assert_eq!(sse.matches("data: [DONE]").count(), 1);
    }

    #[test]
    fn step_finish_closes_the_step_and_keeps_usage_for_the_caller() {
        let event = TurnEvent::StepFinish {
            step: 0,
            usage: TokenUsage::new(10, 2),
        };
        assert_eq!(event.chunks(), vec![UiChunk::FinishStep]);
        assert_eq!(event.to_sse(), "data: {\"type\":\"finish-step\"}\n\n");
    }

    #[test]
    fn finish_reasons_use_the_ai_sdk_labels() {
        for (reason, label) in [
            (FinishReason::Stop, "stop"),
            (FinishReason::ToolCalls, "tool-calls"),
            (FinishReason::Length, "length"),
            (FinishReason::ContentFilter, "content-filter"),
            (FinishReason::Error, "error"),
        ] {
            let chunk = TurnEvent::Finish { reason }.chunks().pop().unwrap();
            assert_eq!(chunk.to_json()["finishReason"], label);
        }
    }

    #[test]
    fn adjacent_text_deltas_merge_and_other_chunks_do_not() {
        let chunks = vec![
            UiChunk::TextStart { id: "t".into() },
            UiChunk::TextDelta {
                id: "t".into(),
                delta: "a".into(),
            },
            UiChunk::TextDelta {
                id: "t".into(),
                delta: "b".into(),
            },
            UiChunk::TextDelta {
                id: "u".into(),
                delta: "c".into(),
            },
            UiChunk::TextDelta {
                id: "t".into(),
                delta: "d".into(),
            },
            UiChunk::TextEnd { id: "t".into() },
        ];
        let merged = coalesce(&chunks);
        assert_eq!(merged.len(), 5);
        assert_eq!(
            merged[1],
            UiChunk::TextDelta {
                id: "t".into(),
                delta: "ab".into()
            }
        );
        assert_eq!(merged[2], chunks[3]);
        assert_eq!(merged[3], chunks[4]);
    }

    #[test]
    fn the_response_headers_are_the_ai_sdk_ones() {
        assert_eq!(
            SSE_HEADERS,
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-cache"),
                ("connection", "keep-alive"),
                ("x-vercel-ai-ui-message-stream", "v1"),
                ("x-accel-buffering", "no"),
            ]
        );
    }

    #[test]
    fn a_ui_chunk_round_trips_through_json() {
        let chunk = UiChunk::ToolApprovalRequest {
            approval_id: "appr_call_1".into(),
            tool_call_id: "call_1".into(),
        };
        let text = serde_json::to_string(&chunk).unwrap();
        assert_eq!(serde_json::from_str::<UiChunk>(&text).unwrap(), chunk);
    }
}
