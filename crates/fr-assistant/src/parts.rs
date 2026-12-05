//! The AI SDK `UIMessage` shapes the self-host transcript stores, and their model-facing view.
//!
//! `apps/server/src/services/assistant/store.ts` stores one AI SDK `UIMessage` per `ai_messages`
//! row (`{id, role, parts, metadata?}`). The dashboard reads those parts back verbatim, so the Rust
//! route must write the same shape. This module is the pure half:
//!
//! - [`transcript_from_ui`] turns stored messages into the [`ChatMessage`] view `run_turn` reads
//!   (text, images, tool calls, tool results), like `convertToModelMessages`;
//! - [`apply_approvals`] applies only the decisions from a browser-sent assistant message, like the
//!   route's `applyApprovals`;
//! - [`assistant_message_from_events`] / [`apply_events_to_message`] build or continue the stored
//!   assistant message from the turn's [`TurnEvent`]s, with the same part states
//!   (`input-available`, `output-available`, `output-error`, `output-denied`, `approval-requested`,
//!   `approval-responded`).
//!
//! No I/O and no clock: attachments and `@` mentions are resolved by the caller and passed in.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::history::{ChatMessage, ChatRole, ImagePart};
use crate::tools::ToolCall;
use crate::wire::TurnEvent;

/// The URL a file part carries: `/v2/projects/{project}/ai/files/{id}`.
pub fn file_url(project_id: &str, file_id: &str) -> String {
    format!("/v2/projects/{project_id}/ai/files/{file_id}")
}

/// The file id in a file part URL, when the URL belongs to this project.
pub fn file_id_in_url<'a>(url: &'a str, project_id: &str) -> Option<&'a str> {
    let prefix = format!("/v2/projects/{project_id}/ai/files/");
    let id = url.strip_prefix(&prefix)?;
    (!id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
    .then_some(id)
}

/// What a user message says to the model about one attachment, keyed by the file part URL.
///
/// The TypeScript loads the file from `ai_files` and appends either a data URL (an image the model
/// can see) or a StoreKit summary. The Rust transcript is text-only, so the caller supplies the
/// sentence to embed (the image's filename, or the `.storekit` product summary).
pub type AttachmentText = HashMap<String, String>;

/// Images the model sees, keyed by the file part URL (the last few user messages' screenshots).
pub type AttachmentImages = HashMap<String, ImagePart>;

/// What the caller resolved for the model's view of the transcript: attachment sentences, images,
/// and each user message's `@` mention context (`mentionContext`), keyed by the message id.
#[derive(Debug, Clone, Default)]
pub struct ModelInputs {
    pub attachments: AttachmentText,
    pub images: AttachmentImages,
    pub mentions: HashMap<String, String>,
}

/// The transcript the model reads: user and assistant messages only, with their tool calls and
/// results, in order.
///
/// The windowing rules (`model_window`) are applied by `run_turn`; this function keeps the whole
/// stored transcript so the caller's approval handling can see the full history.
pub fn transcript_from_ui(messages: &[Value], attachments: &AttachmentText) -> Vec<ChatMessage> {
    transcript_with(
        messages,
        &ModelInputs {
            attachments: attachments.clone(),
            ..ModelInputs::default()
        },
    )
}

/// [`transcript_from_ui`] with images and resolved `@` mention context.
pub fn transcript_with(messages: &[Value], inputs: &ModelInputs) -> Vec<ChatMessage> {
    let attachments = &inputs.attachments;
    let mut out = Vec::new();
    for message in messages {
        let role = message.get("role").and_then(Value::as_str);
        let parts = message
            .get("parts")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        match role {
            Some("user") => {
                let mut text = String::new();
                let mut images = Vec::new();
                for part in parts {
                    match part.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                                push_text(&mut text, chunk);
                            }
                        }
                        Some("file") => {
                            let url = part.get("url").and_then(Value::as_str).unwrap_or("");
                            if let Some(image) = inputs.images.get(url) {
                                images.push(image.clone());
                                continue;
                            }
                            let filename = part
                                .get("filename")
                                .and_then(Value::as_str)
                                .or_else(|| part.get("mediaType").and_then(Value::as_str))
                                .unwrap_or("file");
                            let sentence = attachments.get(url).cloned().unwrap_or_else(|| {
                                format!("[An attachment that could not be read: {filename}]")
                            });
                            push_text(&mut text, &sentence);
                        }
                        _ => {}
                    }
                }
                let resolved = message
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| inputs.mentions.get(id));
                if let Some(context) = resolved {
                    push_text(&mut text, context);
                } else if let Some(mentions) = message
                    .get("metadata")
                    .and_then(|metadata| metadata.get("mentions"))
                    .and_then(Value::as_array)
                    .filter(|mentions| !mentions.is_empty())
                {
                    let mut lines = String::from("[Context the user attached with @ mentions]");
                    for mention in mentions.iter().take(5) {
                        let kind = mention
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("item");
                        let id = mention.get("id").and_then(Value::as_str).unwrap_or("");
                        let label = mention
                            .get("label")
                            .and_then(Value::as_str)
                            .filter(|label| !label.is_empty())
                            .unwrap_or(id);
                        lines.push_str(&format!("\n@{label} ({kind} {id})"));
                    }
                    push_text(&mut text, &lines);
                }
                let mut user = ChatMessage::user(text);
                user.images = images;
                out.push(user);
            }
            Some("assistant") => {
                let mut text = String::new();
                let mut calls = Vec::new();
                let mut results: Vec<ChatMessage> = Vec::new();
                for part in parts {
                    let Some(kind) = part.get("type").and_then(Value::as_str) else {
                        continue;
                    };
                    if kind == "text" {
                        if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                            push_text(&mut text, chunk);
                        }
                        continue;
                    }
                    let Some(name) = kind.strip_prefix("tool-") else {
                        continue;
                    };
                    let Some(id) = part.get("toolCallId").and_then(Value::as_str) else {
                        continue;
                    };
                    if id.is_empty() || name.is_empty() || name == "dynamic-tool" {
                        continue;
                    }
                    let input = part.get("input").cloned().unwrap_or(Value::Null);
                    let call = ToolCall::new(id, name, input);
                    let state = part.get("state").and_then(Value::as_str).unwrap_or("");
                    match state {
                        "output-available" => {
                            let output = part.get("output").cloned().unwrap_or(Value::Null);
                            results.push(ChatMessage::tool_result(
                                &call,
                                serde_json::to_string(&output)
                                    .unwrap_or_else(|_| "null".to_owned()),
                            ));
                        }
                        "output-error" => {
                            let error = part
                                .get("errorText")
                                .and_then(Value::as_str)
                                .unwrap_or("The tool failed.");
                            results.push(ChatMessage::tool_error(&call, error));
                        }
                        "output-denied" => {
                            let reason = part
                                .get("approval")
                                .and_then(|approval| approval.get("reason"))
                                .and_then(Value::as_str);
                            results.push(ChatMessage::tool_denied(&call, reason));
                        }
                        // `input-available`, `approval-requested` and `approval-responded`: the call
                        // is there; `drop_incomplete_tool_calls` removes it when no result follows.
                        _ => {}
                    }
                    calls.push(call);
                }
                if !text.trim().is_empty() || !calls.is_empty() {
                    out.push(ChatMessage::assistant_tool_calls(text, calls));
                }
                out.extend(results);
            }
            _ => {}
        }
    }
    out
}

fn push_text(target: &mut String, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push('\n');
    }
    target.push_str(chunk);
}

/// Applies only the approval decisions from a browser-sent message (`applyApprovals`).
///
/// Every other field comes from the stored transcript, so a client cannot change tool inputs,
/// results or earlier messages. Returns how many decisions applied.
pub fn apply_approvals(stored: &mut Value, incoming: &Value) -> usize {
    let incoming_parts = incoming
        .get("parts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(stored_parts) = stored.get_mut("parts").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut applied = 0;
    for part in incoming_parts {
        let Some(approval) = part.get("approval") else {
            continue;
        };
        let Some(approval_id) = approval.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(approved) = approval.get("approved").and_then(Value::as_bool) else {
            continue;
        };
        let tool_call_id = part.get("toolCallId").and_then(Value::as_str);
        for target in stored_parts.iter_mut() {
            if target.get("toolCallId").and_then(Value::as_str) != tool_call_id
                || target.get("state").and_then(Value::as_str) != Some("approval-requested")
                || target
                    .get("approval")
                    .and_then(|value| value.get("id"))
                    .and_then(Value::as_str)
                    != Some(approval_id)
            {
                continue;
            }
            target["state"] = json!("approval-responded");
            let mut decided = Map::new();
            decided.insert("id".to_owned(), json!(approval_id));
            decided.insert("approved".to_owned(), json!(approved));
            if let Some(reason) = approval.get("reason").and_then(Value::as_str) {
                decided.insert(
                    "reason".to_owned(),
                    json!(reason.chars().take(500).collect::<String>()),
                );
            }
            if let Some(signature) = target
                .get("approval")
                .and_then(|value| value.get("signature"))
                .cloned()
            {
                decided.insert("signature".to_owned(), signature);
            }
            target["approval"] = Value::Object(decided);
            applied += 1;
            break;
        }
    }
    applied
}

/// A stored assistant message (`{id, role:"assistant", parts:[]}`) built from this turn's events.
pub fn assistant_message_from_events(id: &str, events: &[TurnEvent]) -> Value {
    let mut message = json!({ "id": id, "role": "assistant", "parts": [] });
    apply_events_to_message(&mut message, events);
    message
}

/// Applies the turn's events to an assistant message, creating the parts they name.
///
/// A later turn that answers an approval calls this on the previous answer, so the tool part keeps
/// its card and gains its `output-available` result in place, exactly like the TypeScript's
/// continued message.
pub fn apply_events_to_message(message: &mut Value, events: &[TurnEvent]) {
    if !message.get("parts").is_some_and(Value::is_array) {
        message["parts"] = json!([]);
    }
    // Text part ids (`text-0`, …) → part index, so deltas land in the part they started.
    let mut text_parts: HashMap<String, usize> = HashMap::new();
    for event in events {
        match event {
            TurnEvent::TextStart { id } => {
                let Some(parts) = message.get_mut("parts").and_then(Value::as_array_mut) else {
                    continue;
                };
                parts.push(json!({ "type": "text", "text": "" }));
                text_parts.insert(id.clone(), parts.len() - 1);
            }
            TurnEvent::TextDelta { id, delta } => {
                let Some(parts) = message.get_mut("parts").and_then(Value::as_array_mut) else {
                    continue;
                };
                let index = match text_parts.get(id) {
                    Some(index) if *index < parts.len() => *index,
                    _ => {
                        parts.push(json!({ "type": "text", "text": "" }));
                        text_parts.insert(id.clone(), parts.len() - 1);
                        parts.len() - 1
                    }
                };
                let part = &mut parts[index];
                let mut text = part
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                text.push_str(delta);
                part["text"] = json!(text);
            }
            TurnEvent::ToolInputStart {
                tool_call_id,
                tool_name,
            }
            | TurnEvent::ToolInputAvailable {
                tool_call_id,
                tool_name,
                ..
            } => {
                let input = match event {
                    TurnEvent::ToolInputAvailable { input, .. } => Some(input.clone()),
                    _ => None,
                };
                upsert_tool_part(message, tool_call_id, tool_name, input, None);
            }
            TurnEvent::ToolInputError {
                tool_call_id,
                tool_name,
                input,
                error_text,
            } => {
                upsert_tool_part(
                    message,
                    tool_call_id,
                    tool_name,
                    Some(input.clone()),
                    Some(("output-error", Some(error_text.clone()))),
                );
            }
            TurnEvent::ToolApprovalRequest {
                approval_id,
                tool_call_id,
            } => {
                if let Some(part) = tool_part_mut(message, tool_call_id) {
                    part["state"] = json!("approval-requested");
                    part["approval"] = json!({ "id": approval_id });
                }
            }
            TurnEvent::ToolOutputAvailable {
                tool_call_id,
                output,
            } => {
                if let Some(part) = tool_part_mut(message, tool_call_id) {
                    part["state"] = json!("output-available");
                    part["output"] = output.clone();
                    remove_key(part, "errorText");
                }
            }
            TurnEvent::ToolOutputError {
                tool_call_id,
                error_text,
            } => {
                if let Some(part) = tool_part_mut(message, tool_call_id) {
                    part["state"] = json!("output-error");
                    part["errorText"] = json!(error_text);
                    remove_key(part, "output");
                }
            }
            TurnEvent::ToolOutputDenied { tool_call_id } => {
                if let Some(part) = tool_part_mut(message, tool_call_id) {
                    part["state"] = json!("output-denied");
                    remove_key(part, "output");
                    let reason = part
                        .get("approval")
                        .and_then(|approval| approval.get("reason"))
                        .cloned();
                    if let Some(Value::Object(mut approval)) = part.get("approval").cloned() {
                        approval.insert("approved".to_owned(), json!(false));
                        if let Some(reason) = reason {
                            approval.insert("reason".to_owned(), reason);
                        }
                        part["approval"] = Value::Object(approval);
                    } else {
                        part["approval"] = json!({ "id": "", "approved": false });
                    }
                }
            }
            TurnEvent::ToolInputDelta { .. }
            | TurnEvent::Start { .. }
            | TurnEvent::StepStart { .. }
            | TurnEvent::StepFinish { .. }
            | TurnEvent::TextEnd { .. }
            | TurnEvent::Finish { .. }
            | TurnEvent::Abort { .. }
            | TurnEvent::Error { .. } => {}
        }
    }
}

fn upsert_tool_part(
    message: &mut Value,
    tool_call_id: &str,
    tool_name: &str,
    input: Option<Value>,
    final_state: Option<(&str, Option<String>)>,
) {
    let Some(parts) = message.get_mut("parts").and_then(Value::as_array_mut) else {
        return;
    };
    let index = parts
        .iter()
        .position(|part| part.get("toolCallId").and_then(Value::as_str) == Some(tool_call_id));
    let index = match index {
        Some(index) => index,
        None => {
            parts.push(json!({
                "type": format!("tool-{tool_name}"),
                "toolCallId": tool_call_id,
                "state": "input-available",
                "input": input.clone().unwrap_or(Value::Null),
            }));
            parts.len() - 1
        }
    };
    let part = &mut parts[index];
    part["type"] = json!(format!("tool-{tool_name}"));
    if let Some(input) = input {
        part["input"] = input;
    }
    match final_state {
        Some(("output-error", Some(error))) => {
            part["state"] = json!("output-error");
            part["errorText"] = json!(error);
        }
        Some((state, _)) => part["state"] = json!(state),
        None => {
            // A new call replaces whatever an earlier attempt left on the card, except a decision
            // the browser already made in this turn (approval-responded keeps its approval).
            if part.get("state").and_then(Value::as_str) != Some("approval-responded") {
                part["state"] = json!("input-available");
            }
        }
    }
}

fn tool_part_mut<'a>(message: &'a mut Value, tool_call_id: &str) -> Option<&'a mut Value> {
    message
        .get_mut("parts")?
        .as_array_mut()?
        .iter_mut()
        .find(|part| part.get("toolCallId").and_then(Value::as_str) == Some(tool_call_id))
}

fn remove_key(part: &mut Value, key: &str) {
    if let Some(object) = part.as_object_mut() {
        object.remove(key);
    }
}

/// Whether a role is one the model transcript keeps (`user` or `assistant`).
pub fn is_chat_role(role: &str) -> bool {
    matches!(role, "user" | "assistant")
}

/// The role stored in `ai_messages`; unknown roles are rejected by the route before this point.
pub fn chat_role(role: &str) -> Option<ChatRole> {
    match role {
        "user" => Some(ChatRole::User),
        "assistant" => Some(ChatRole::Assistant),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolCall;
    use crate::wire::TurnEvent;

    fn text_events() -> Vec<TurnEvent> {
        vec![
            TurnEvent::Start {
                message_id: "msg_1".into(),
            },
            TurnEvent::StepStart { step: 0 },
            TurnEvent::TextStart {
                id: "text-0".into(),
            },
            TurnEvent::TextDelta {
                id: "text-0".into(),
                delta: "MRR is ".into(),
            },
            TurnEvent::TextDelta {
                id: "text-0".into(),
                delta: "$1.".into(),
            },
            TurnEvent::TextEnd {
                id: "text-0".into(),
            },
            TurnEvent::StepFinish {
                step: 0,
                usage: crate::caps::TokenUsage::ZERO,
            },
            TurnEvent::Finish {
                reason: crate::dialect::FinishReason::Stop,
            },
        ]
    }

    #[test]
    fn a_text_answer_is_one_text_part() {
        let message = assistant_message_from_events("msg_1", &text_events());
        assert_eq!(
            message,
            json!({
                "id": "msg_1",
                "role": "assistant",
                "parts": [{ "type": "text", "text": "MRR is $1." }]
            })
        );
    }

    #[test]
    fn a_tool_answer_keeps_the_card_and_its_result() {
        let events = vec![
            TurnEvent::ToolInputStart {
                tool_call_id: "call_1".into(),
                tool_name: "get-metrics".into(),
            },
            TurnEvent::ToolInputAvailable {
                tool_call_id: "call_1".into(),
                tool_name: "get-metrics".into(),
                input: json!({}),
            },
            TurnEvent::ToolOutputAvailable {
                tool_call_id: "call_1".into(),
                output: json!({ "mrr": 1 }),
            },
            TurnEvent::ToolInputAvailable {
                tool_call_id: "call_2".into(),
                tool_name: "grant-customer-entitlement".into(),
                input: json!({ "customer_id": "c1" }),
            },
            TurnEvent::ToolApprovalRequest {
                approval_id: "appr_call_2".into(),
                tool_call_id: "call_2".into(),
            },
            TurnEvent::Finish {
                reason: crate::dialect::FinishReason::ToolCalls,
            },
        ];
        let message = assistant_message_from_events("msg_1", &events);
        let parts = message["parts"].as_array().unwrap();
        assert_eq!(
            parts[0],
            json!({
                "type": "tool-get-metrics",
                "toolCallId": "call_1",
                "state": "output-available",
                "input": {},
                "output": { "mrr": 1 }
            })
        );
        assert_eq!(parts[1]["state"], "approval-requested");
        assert_eq!(parts[1]["approval"], json!({ "id": "appr_call_2" }));

        // Approving continues the same message: the card becomes output-available in place.
        let mut message = message;
        assert_eq!(
            apply_approvals(
                &mut message,
                &json!({
                    "id": "msg_1", "role": "assistant",
                    "parts": [{ "type": "tool-grant-customer-entitlement", "toolCallId": "call_2", "state": "approval-responded", "approval": { "id": "appr_call_2", "approved": true } }]
                })
            ),
            1
        );
        assert_eq!(message["parts"][1]["state"], "approval-responded");
        apply_events_to_message(
            &mut message,
            &[
                TurnEvent::ToolInputStart {
                    tool_call_id: "call_2".into(),
                    tool_name: "grant-customer-entitlement".into(),
                },
                TurnEvent::ToolInputAvailable {
                    tool_call_id: "call_2".into(),
                    tool_name: "grant-customer-entitlement".into(),
                    input: json!({ "customer_id": "c1" }),
                },
                TurnEvent::ToolOutputAvailable {
                    tool_call_id: "call_2".into(),
                    output: json!({ "ok": true }),
                },
                TurnEvent::TextStart {
                    id: "text-0".into(),
                },
                TurnEvent::TextDelta {
                    id: "text-0".into(),
                    delta: "Done.".into(),
                },
            ],
        );
        assert_eq!(message["parts"][1]["state"], "output-available");
        assert_eq!(message["parts"][1]["output"], json!({ "ok": true }));
        assert_eq!(message["parts"][1]["approval"]["approved"], true);
        assert_eq!(message["parts"][2]["text"], "Done.");
    }

    #[test]
    fn a_denied_write_becomes_output_denied() {
        let mut message = json!({
            "id": "m", "role": "assistant",
            "parts": [{ "type": "tool-grant", "toolCallId": "c", "state": "approval-requested", "input": {}, "approval": { "id": "a" } }]
        });
        assert_eq!(
            apply_approvals(
                &mut message,
                &json!({
                    "parts": [{ "toolCallId": "c", "approval": { "id": "a", "approved": false, "reason": "not now" } }]
                })
            ),
            1
        );
        apply_events_to_message(
            &mut message,
            &[TurnEvent::ToolOutputDenied {
                tool_call_id: "c".into(),
            }],
        );
        assert_eq!(message["parts"][0]["state"], "output-denied");
        assert_eq!(message["parts"][0]["approval"]["approved"], false);
        assert_eq!(message["parts"][0]["approval"]["reason"], "not now");
    }

    #[test]
    fn only_matching_approval_decisions_apply_and_inputs_are_ignored() {
        let mut stored = json!({
            "id": "m", "role": "assistant",
            "parts": [{ "type": "tool-grant", "toolCallId": "c", "state": "approval-requested", "input": { "real": true }, "approval": { "id": "a" } }]
        });
        // Edited input and an unknown approval id are ignored; the stored input wins.
        assert_eq!(
            apply_approvals(
                &mut stored,
                &json!({
                    "parts": [{ "toolCallId": "c", "input": { "real": false }, "approval": { "id": "made-up", "approved": true } }]
                })
            ),
            0
        );
        assert_eq!(stored["parts"][0]["input"], json!({ "real": true }));
        assert_eq!(stored["parts"][0]["state"], "approval-requested");
    }

    #[test]
    fn a_stored_transcript_becomes_model_messages() {
        let messages = vec![
            json!({ "id": "u1", "role": "user", "parts": [{ "type": "text", "text": "How is MRR?" }],
                "metadata": { "mentions": [{ "type": "chart", "id": "mrr", "label": "MRR" }] } }),
            json!({ "id": "a1", "role": "assistant", "parts": [
                { "type": "tool-get-metrics", "toolCallId": "call_1", "state": "output-available", "input": {}, "output": { "mrr": 1 } },
                { "type": "text", "text": "MRR is $1." }
            ] }),
        ];
        let transcript = transcript_from_ui(&messages, &AttachmentText::new());
        assert_eq!(transcript.len(), 3);
        assert_eq!(transcript[0].role, ChatRole::User);
        assert!(transcript[0].text.contains("How is MRR?"));
        assert!(transcript[0].text.contains("@MRR (chart mrr)"));
        assert_eq!(transcript[1].role, ChatRole::Assistant);
        assert_eq!(transcript[1].tool_calls.len(), 1);
        assert_eq!(transcript[1].tool_calls[0].name, "get-metrics");
        assert_eq!(transcript[1].text, "MRR is $1.");
        assert_eq!(transcript[2].role, ChatRole::Tool);
        assert_eq!(transcript[2].tool_call_id.as_deref(), Some("call_1"));
    }

    #[test]
    fn a_file_part_is_replaced_by_the_callers_sentence() {
        let url = file_url("proj_1", "aif123");
        assert_eq!(file_id_in_url(&url, "proj_1"), Some("aif123"));
        assert_eq!(file_id_in_url(&url, "proj_2"), None);
        let mut attachments = AttachmentText::new();
        attachments.insert(url.clone(), "[Attached image shot.png]".to_owned());
        let transcript = transcript_from_ui(
            &[json!({ "role": "user", "parts": [
                { "type": "text", "text": "what is this?" },
                { "type": "file", "url": url, "mediaType": "image/png", "filename": "shot.png" }
            ] })],
            &attachments,
        );
        assert_eq!(
            transcript[0].text,
            "what is this?\n[Attached image shot.png]"
        );
        let missing = transcript_from_ui(
            &[json!({ "role": "user", "parts": [
                { "type": "file", "url": "/v2/projects/proj_1/ai/files/aifgone", "filename": "gone.png" }
            ] })],
            &attachments,
        );
        assert!(missing[0].text.contains("could not be read"));
    }

    #[test]
    fn an_unanswered_call_is_dropped_by_the_transcript_rules() {
        let messages = vec![
            json!({ "role": "user", "parts": [{ "type": "text", "text": "grant" }] }),
            json!({ "role": "assistant", "parts": [
                { "type": "tool-grant", "toolCallId": "c", "state": "approval-requested", "input": {}, "approval": { "id": "a" } }
            ] }),
        ];
        let transcript = transcript_from_ui(&messages, &AttachmentText::new());
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript[1].tool_calls[0].id, "c");
        let kept = crate::history::drop_incomplete_tool_calls(transcript);
        assert_eq!(kept.len(), 1);
        assert!(is_chat_role("user") && chat_role("assistant") == Some(ChatRole::Assistant));
        let _ = ToolCall::new("c", "grant", json!({}));
    }
}
