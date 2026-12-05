//! The conversation the model reads, and the window over it.
//!
//! Ported from `modelWindow` and the shape `toModelMessages` produces in
//! `apps/server/src/services/assistant/agent.ts`. The dashboard stores UI messages with parts; the
//! turn loop only needs the model-facing view: a user/assistant text, an assistant's tool calls, a
//! tool result. Attachments and `@` mentions are expanded by the caller before the turn, exactly
//! like the TypeScript prepares them, so this module stays pure and small.
//!
//! Windowing rules, matching the TypeScript:
//!
//! - only `user` and `assistant` messages count towards the 60-message limit (tool results travel
//!   with their assistant turn and never push a user message out on their own);
//! - the window starts at a **user** message, so the model never sees a dangling answer;
//! - the newest messages are always kept.

use crate::tools::ToolCall;

/// How many user/assistant messages the model reads (`MODEL_MESSAGES` in TypeScript).
pub const MODEL_MESSAGES: usize = 60;

/// Who wrote a model-facing message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChatRole {
    #[default]
    User,
    Assistant,
    /// A tool result. Providers encode it as a tool message (OpenAI) or a user turn with a
    /// `tool_result` block (Anthropic).
    Tool,
}

impl ChatRole {
    /// The string stored in the `transcript.role` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }

    /// Parse a stored role. Unknown values are an error, never silently coerced.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

/// One message in the model's view.
///
/// A flat shape is deliberate: it round-trips through the Durable Object's SQLite and the
/// self-host database without a second representation, and each provider encoder reads the fields
/// it needs. `text` is empty for a tool result; `tool_calls` is non-empty only for an assistant
/// message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    /// The calls the assistant asked for in this message (the next message carries their results).
    pub tool_calls: Vec<ToolCall>,
    /// Set on a [`ChatRole::Tool`] message: the call this result answers.
    pub tool_call_id: Option<String>,
    /// The tool's name, for providers that want it on a tool message.
    pub tool_name: Option<String>,
    /// Whether the tool failed; the model reads the text as the error.
    pub is_error: bool,
    /// Screenshots a user message carries (`file` parts the model can see), after its text.
    pub images: Vec<ImagePart>,
}

/// One image a user attached, as the provider receives it (a base64 data URL in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImagePart {
    pub media_type: String,
    pub data_base64: String,
    pub name: String,
}

impl ImagePart {
    /// `data:<media type>;base64,<data>`.
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.data_base64)
    }
}

impl ChatMessage {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            text: text.into(),
            ..Self::default()
        }
    }

    /// An assistant turn that asks for tools, with or without text alongside.
    pub fn assistant_tool_calls(text: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: ChatRole::Assistant,
            text: text.into(),
            tool_calls,
            ..Self::default()
        }
    }

    /// A successful tool result, already compacted by the caller.
    pub fn tool_result(call: &ToolCall, output: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Tool,
            text: output.into(),
            tool_call_id: Some(call.id.clone()),
            tool_name: Some(call.name.clone()),
            is_error: false,
            tool_calls: Vec::new(),
            images: Vec::new(),
        }
    }

    /// A failed tool result. The text is the API's or executor's own message.
    pub fn tool_error(call: &ToolCall, error: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::tool_result(call, error)
        }
    }

    /// A denied approval, encoded the way the AI SDK does (`execution-denied`).
    pub fn tool_denied(call: &ToolCall, reason: Option<&str>) -> Self {
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        let text = match reason {
            Some(reason) => format!("execution-denied: {reason}"),
            None => "execution-denied".to_owned(),
        };
        Self {
            is_error: true,
            ..Self::tool_result(call, text)
        }
    }
}

/// The part of a transcript the model reads: the newest [`MODEL_MESSAGES`] user/assistant
/// messages, starting at a user message, with every tool result that follows them.
///
/// A transcript that already fits is returned unchanged (messages of other roles are not
/// produced by [`ChatMessage`], so there is nothing to filter). An empty transcript stays empty.
pub fn model_window(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let turns = messages
        .iter()
        .filter(|message| matches!(message.role, ChatRole::User | ChatRole::Assistant))
        .count();
    if turns <= MODEL_MESSAGES {
        return messages.to_vec();
    }

    // Index of the (turns - MODEL_MESSAGES)-th user/assistant message: the first one to keep.
    let mut seen = 0usize;
    let mut start = 0usize;
    for (index, message) in messages.iter().enumerate() {
        if matches!(message.role, ChatRole::User | ChatRole::Assistant) {
            if seen == turns - MODEL_MESSAGES {
                start = index;
                break;
            }
            seen += 1;
        }
    }

    // Move forward to a user message. The TypeScript stops at `len - 1`, so a transcript whose
    // tail is an assistant message still yields that answer rather than nothing.
    while start < messages.len().saturating_sub(1) && messages[start].role != ChatRole::User {
        start += 1;
    }
    messages[start..].to_vec()
}

/// Whether a message is a tool result whose call is not in the same slice.
///
/// The turn loop uses this to drop leading orphaned tool results before sending a request: some
/// providers reject a tool message whose assistant turn fell out of the window. The TypeScript's
/// `ignoreIncompleteToolCalls` has the same effect.
pub fn drop_orphan_tool_results(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut out = Vec::with_capacity(messages.len());
    let mut available: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for message in messages {
        match message.role {
            ChatRole::Assistant => {
                for call in &message.tool_calls {
                    available.insert(call.id.as_str());
                }
                out.push(message.clone());
            }
            ChatRole::Tool => {
                if message
                    .tool_call_id
                    .as_deref()
                    .is_some_and(|id| available.contains(id))
                {
                    out.push(message.clone());
                }
            }
            ChatRole::User => out.push(message.clone()),
        }
    }
    out
}

/// Drop assistant tool calls that have no result in this transcript.
///
/// This is the TypeScript's `ignoreIncompleteToolCalls: true`: a write that is still waiting for
/// an approval, or an answer that was stopped before its tool ran, leaves an assistant message
/// with a `tool_call` and no `tool_result`. OpenAI and Anthropic reject that on the next turn, so
/// the call is removed. The message's text is kept; an assistant message with neither text nor
/// calls left is removed entirely.
///
/// Call it **after** the approved calls' results were appended: a call with a result stays.
pub fn drop_incomplete_tool_calls(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let answered: std::collections::HashSet<String> = messages
        .iter()
        .filter(|message| message.role == ChatRole::Tool)
        .filter_map(|message| message.tool_call_id.clone())
        .collect();
    let mut out = Vec::with_capacity(messages.len());
    for mut message in messages {
        if message.role == ChatRole::Assistant && !message.tool_calls.is_empty() {
            message
                .tool_calls
                .retain(|call| answered.contains(call.id.as_str()));
            if message.tool_calls.is_empty() && message.text.trim().is_empty() {
                continue;
            }
        }
        out.push(message);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_constructors_produce_the_provider_shapes() {
        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        assert_eq!(ChatMessage::user("hi").role, ChatRole::User);
        assert_eq!(ChatMessage::assistant("hello").text, "hello");
        let assistant = ChatMessage::assistant_tool_calls("one moment", vec![call.clone()]);
        assert_eq!(assistant.tool_calls.len(), 1);
        let result = ChatMessage::tool_result(&call, "{}");
        assert_eq!(result.role, ChatRole::Tool);
        assert_eq!(result.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(result.tool_name.as_deref(), Some("get-metrics"));
        assert!(!result.is_error);
        let error = ChatMessage::tool_error(&call, "nope");
        assert!(error.is_error);
        assert_eq!(error.text, "nope");
        let denied = ChatMessage::tool_denied(&call, Some(" not now "));
        assert_eq!(denied.text, "execution-denied: not now");
        assert!(denied.is_error);
        assert_eq!(
            ChatMessage::tool_denied(&call, None).text,
            "execution-denied"
        );
    }

    fn conversation(len: usize) -> Vec<ChatMessage> {
        (0..len)
            .map(|index| {
                if index % 2 == 0 {
                    ChatMessage::user(format!("u{index}"))
                } else {
                    ChatMessage::assistant(format!("a{index}"))
                }
            })
            .collect()
    }

    #[test]
    fn a_short_transcript_is_kept_whole() {
        let messages = conversation(4);
        assert_eq!(model_window(&messages), messages);
        assert!(model_window(&[]).is_empty());
    }

    #[test]
    fn the_window_is_the_last_sixty_turns_and_starts_at_a_user_message() {
        let messages = conversation(MODEL_MESSAGES + 15);
        let window = model_window(&messages);
        // The cut lands on an assistant turn, so the window backs off to the next user message:
        // 59 messages, not 60 (the TypeScript's `modelWindow` does the same).
        assert_eq!(window.len(), MODEL_MESSAGES - 1);
        assert_eq!(window.first().unwrap().role, ChatRole::User);
        assert_eq!(window.first().unwrap().text, "u16");
        assert_eq!(window.last().unwrap().text, messages.last().unwrap().text);
    }

    #[test]
    fn an_odd_start_moves_forward_to_the_next_user_message() {
        // 62 turns: the 60th from the end is index 2 (a user message). With 61 turns the cut lands
        // on an assistant message, which must be dropped.
        let messages = conversation(61);
        let window = model_window(&messages);
        assert_eq!(window.len(), MODEL_MESSAGES - 1);
        assert_eq!(window.first().unwrap().role, ChatRole::User);
        assert_eq!(window.first().unwrap().text, "u2");
        assert_eq!(window.last().unwrap().text, "u60");
    }

    #[test]
    fn tool_results_stay_with_their_assistant_turn() {
        let mut messages = conversation(2 * MODEL_MESSAGES);
        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        messages.push(ChatMessage::assistant_tool_calls("", vec![call.clone()]));
        messages.push(ChatMessage::tool_result(&call, "{}"));
        let window = model_window(&messages);
        assert!(window.len() <= MODEL_MESSAGES + 1);
        assert_eq!(window.first().unwrap().role, ChatRole::User);
        assert_eq!(window.last().unwrap().role, ChatRole::Tool);
    }

    #[test]
    fn orphaned_tool_results_are_dropped_before_a_request() {
        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        let kept = drop_orphan_tool_results(&[
            ChatMessage::tool_result(&call, "{}"),
            ChatMessage::user("hi"),
            ChatMessage::assistant_tool_calls("", vec![call.clone()]),
            ChatMessage::tool_result(&call, "{}"),
        ]);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].role, ChatRole::User);
        assert_eq!(kept[2].role, ChatRole::Tool);
    }

    #[test]
    fn chat_roles_round_trip_through_the_transcript_column() {
        for (role, stored) in [
            (ChatRole::User, "user"),
            (ChatRole::Assistant, "assistant"),
            (ChatRole::Tool, "tool"),
        ] {
            assert_eq!(role.as_str(), stored);
            assert_eq!(ChatRole::from_db(stored), Some(role));
        }
        assert_eq!(ChatRole::from_db("system"), None);
    }

    #[test]
    fn an_empty_tool_call_id_is_never_matched() {
        let mut message = ChatMessage::tool_result(&ToolCall::new("", "x", json!({})), "{}");
        message.tool_call_id = None;
        let kept = drop_orphan_tool_results(&[message]);
        assert!(kept.is_empty());
    }

    #[test]
    fn incomplete_tool_calls_are_dropped_but_answered_ones_stay() {
        let answered = ToolCall::new("call_answered", "get-metrics", json!({}));
        let waiting = ToolCall::new("call_waiting", "grant-customer-entitlement", json!({}));
        let messages = vec![
            ChatMessage::user("do two things"),
            ChatMessage::assistant_tool_calls("on it", vec![answered.clone(), waiting]),
            ChatMessage::tool_result(&answered, "{}"),
        ];
        let kept = drop_incomplete_tool_calls(messages);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[1].tool_calls.len(), 1);
        assert_eq!(kept[1].tool_calls[0].id, "call_answered");
        assert_eq!(kept[1].text, "on it");
    }

    #[test]
    fn an_assistant_message_with_only_an_unanswered_call_is_removed() {
        let waiting = ToolCall::new("call_waiting", "grant-customer-entitlement", json!({}));
        let kept = drop_incomplete_tool_calls(vec![
            ChatMessage::user("grant it"),
            ChatMessage::assistant_tool_calls("", vec![waiting]),
        ]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].role, ChatRole::User);
    }
}
