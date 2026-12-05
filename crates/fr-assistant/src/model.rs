//! The assistant's wire types, independent of the Workers runtime.
//!
//! Everything here is plain Rust + serde so `cargo test -p fr-assistant` can prove the JSON the
//! browser and the Durable Object exchange without workerd. [`Role`] is stored as a lowercase
//! string in SQLite, [`Message`] is one row, and [`ServerEvent`] / [`ClientEvent`] are the
//! WebSocket protocol documented in the crate README.

use serde::{Deserialize, Serialize};

/// The longest message content accepted, in bytes.
///
/// Cloudflare's SQLite-backed Durable Objects cap a row at 2 MB; 32 KiB is deliberately far
/// below that so a single chat turn (plus the assistant's reply) cannot push the object near the
/// limit. The TypeScript assistant truncates tool results for the same reason.
pub const MAX_CONTENT_BYTES: usize = 32 * 1024;

/// How many messages `GET /messages` returns when the caller does not ask.
pub const DEFAULT_HISTORY_LIMIT: usize = 50;

/// The largest page `GET /messages?limit=` may ask for.
pub const MAX_HISTORY_LIMIT: usize = 200;

/// Who wrote a message. Stored as `user` / `assistant` / `system` in SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
}

impl Role {
    /// The exact string stored in the `messages.role` column and sent on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }

    /// Parse a value read back from SQLite. Unknown roles are an error, never silently coerced.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

/// One stored message: a row of `messages`, in the order the client sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `messages.id`, autoincrement and the ordering key.
    pub id: i64,
    pub role: Role,
    pub content: String,
    /// RFC 3339 UTC, from `worker::Date::now()` (never `SystemTime`, which wasm does not have).
    pub created_at: String,
}

/// The body of `POST /messages`: `{"role":"user","content":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessage {
    pub role: Role,
    pub content: String,
}

impl NewMessage {
    /// Reject empty and oversized content before touching SQLite.
    pub fn validate(self) -> Result<Self, MessageError> {
        validate_content(self.content).map(|content| Self {
            role: self.role,
            content,
        })
    }
}

/// A message that cannot be appended, with the HTTP status the DO answers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MessageError {
    #[error("content must not be empty")]
    Empty,
    #[error("content is {actual} bytes; the maximum is {max}")]
    TooLong { max: usize, actual: usize },
}

impl MessageError {
    /// The status a rejected message deserves: both are caller mistakes.
    pub fn status(&self) -> u16 {
        400
    }
}

/// Validate content without consuming a [`NewMessage`]. Shared by HTTP and WebSocket paths.
pub fn validate_content(content: String) -> Result<String, MessageError> {
    if content.trim().is_empty() {
        return Err(MessageError::Empty);
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(MessageError::TooLong {
            max: MAX_CONTENT_BYTES,
            actual: content.len(),
        });
    }
    Ok(content)
}

/// `GET /messages?limit=` → a clamped page size. Pure so tests cover the edge cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryQuery {
    limit: usize,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_LIMIT)
    }
}

impl HistoryQuery {
    /// Clamp to `1..=MAX_HISTORY_LIMIT`. A zero limit asks for one message rather than none:
    /// an empty history page and a missing page are indistinguishable to a client.
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.clamp(1, MAX_HISTORY_LIMIT),
        }
    }

    /// Parse the `limit` query parameter. Absent, empty, negative or non-numeric → the default
    /// (this matches the TypeScript API's tolerant query parsing); too large → the maximum.
    pub fn from_param(raw: Option<&str>) -> Self {
        let parsed = raw
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(|value| value.parse::<usize>().ok());
        match parsed {
            Some(limit) => Self::new(limit),
            None => Self::default(),
        }
    }

    /// The page size, already clamped.
    pub fn limit(self) -> usize {
        self.limit
    }
}

/// A lifecycle frame sent by the Durable Object to a browser.
///
/// Serialized with `#[serde(tag = "type", rename_all = "snake_case")]`:
///
/// ```json
/// {"type":"ready","object":"<name>","messages":[...]}
/// {"type":"message","message":{"id":1,"role":"user","content":"hi","created_at":"..."}}
/// {"type":"error","error":"content must not be empty"}
/// {"type":"pong"}
/// ```
///
/// A chat turn does not use these: its frames are one [`crate::wire::UiChunk`] per socket message
/// (`{"type":"text-delta",…}`, tool cards, `finish`/`abort`/`error`), exactly the AI SDK stream.
/// `ready` still carries the display history, so a reconnect sees every stored message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    /// Sent once, right after the socket is accepted: the current history.
    Ready {
        object: String,
        messages: Vec<Message>,
    },
    /// An append from `POST /messages` or a hand-appended message, broadcast to every socket.
    Message { message: Message },
    /// A client frame that could not be handled.
    Error { error: String },
    /// Answer to `{"type":"ping"}`.
    Pong,
}

/// A frame a browser may send. A bare string is also accepted and treated as
/// `{"type":"message","content":"<the string>"}` so `wscat` works without JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClientEvent {
    /// `{"type":"message","content":"hi"}` (role defaults to `user`).
    Message {
        content: String,
        #[serde(default)]
        role: Option<Role>,
    },
    /// `{"type":"chat","message":"how is MRR?","model":"openai/gpt-6-luna"}`: one turn, streamed
    /// as AI SDK UI chunks. `toolApprovals` may be present instead of a message.
    Chat {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        tool_approvals: Vec<ApprovalRequest>,
    },
    /// `{"type":"approve","approvalId":"appr_call_1","approved":true}`: answer a write card and
    /// continue the turn with the tool's result.
    Approve {
        approval_id: String,
        #[serde(default = "approved_by_default")]
        approved: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    /// `{"type":"ping"}` → `{"type":"pong"}`.
    Ping,
}

/// One approval decision on the wire (`toolApprovals` entries and `{"type":"approve"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub approved: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

fn approved_by_default() -> bool {
    true
}

impl ClientEvent {
    /// Accept both the JSON protocol and a bare text frame.
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        match serde_json::from_str::<Self>(text) {
            Ok(event) => Ok(event),
            // A bare frame is the common `wscat` case; only treat it as text when it is not a
            // JSON object at all (so a malformed event still reports the parse error).
            Err(_) if !text.trim_start().starts_with('{') => Ok(Self::Message {
                content: text.to_owned(),
                role: None,
            }),
            Err(error) => Err(error),
        }
    }

    /// The message content and role, for the append path.
    pub fn into_message(self) -> Option<(Role, String)> {
        match self {
            Self::Message { content, role } => Some((role.unwrap_or(Role::User), content)),
            Self::Chat { .. } | Self::Approve { .. } | Self::Ping => None,
        }
    }

    /// A chat frame's request, or `None` for the other variants.
    pub fn into_chat(self) -> Option<crate::chat::ChatRequest> {
        match self {
            Self::Message { content, role } => {
                // A bare frame (or the old `message` frame) is a chat message from the user.
                matches!(role.unwrap_or(Role::User), Role::User).then(|| crate::chat::ChatRequest {
                    message: Some(content),
                    ..crate::chat::ChatRequest::default()
                })
            }
            Self::Chat {
                message,
                model,
                tool_approvals,
            } => Some(crate::chat::ChatRequest {
                message,
                model,
                tool_approvals,
            }),
            Self::Approve {
                approval_id,
                approved,
                reason,
            } => Some(crate::chat::ChatRequest {
                message: None,
                model: None,
                tool_approvals: vec![ApprovalRequest {
                    approval_id,
                    approved,
                    reason,
                }],
            }),
            Self::Ping => None,
        }
    }
}

/// RFC 3339 UTC from Unix milliseconds. Pure, so tests do not need `worker::Date`.
pub fn timestamp_iso(millis: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_round_trips_through_storage_and_json() {
        for (role, stored) in [
            (Role::User, "user"),
            (Role::Assistant, "assistant"),
            (Role::System, "system"),
        ] {
            assert_eq!(role.as_str(), stored);
            assert_eq!(Role::from_db(stored), Some(role));
            assert_eq!(
                serde_json::to_string(&role).unwrap(),
                format!("\"{stored}\"")
            );
            assert_eq!(
                serde_json::from_str::<Role>(&format!("\"{stored}\"")).unwrap(),
                role
            );
        }
        assert_eq!(Role::from_db("tool"), None);
        assert!(serde_json::from_str::<Role>("\"TOOL\"").is_err());
    }

    #[test]
    fn new_message_accepts_the_wire_shape_and_reports_unknown_roles() {
        let parsed: NewMessage =
            serde_json::from_str(r#"{"role":"user","content":"hello"}"#).unwrap();
        assert_eq!(parsed.role, Role::User);
        assert_eq!(parsed.content, "hello");

        // Extra fields are tolerated: clients add metadata and the server ignores it.
        let parsed: NewMessage =
            serde_json::from_str(r#"{"role":"assistant","content":"hi","trace_id":"t1"}"#).unwrap();
        assert_eq!(parsed.role, Role::Assistant);

        let error = serde_json::from_str::<NewMessage>(r#"{"role":"tool","content":"x"}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown variant"), "{error}");
    }

    #[test]
    fn empty_and_oversized_content_are_rejected_before_sqlite() {
        assert_eq!(
            NewMessage {
                role: Role::User,
                content: "   ".into()
            }
            .validate(),
            Err(MessageError::Empty)
        );
        let too_long = "x".repeat(MAX_CONTENT_BYTES + 1);
        assert_eq!(
            NewMessage {
                role: Role::User,
                content: too_long.clone()
            }
            .validate(),
            Err(MessageError::TooLong {
                max: MAX_CONTENT_BYTES,
                actual: too_long.len()
            })
        );
        assert_eq!(MessageError::Empty.status(), 400);
        // Exactly at the limit is allowed.
        assert!(
            NewMessage {
                role: Role::User,
                content: "x".repeat(MAX_CONTENT_BYTES)
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn history_limit_is_parsed_and_clamped() {
        assert_eq!(
            HistoryQuery::from_param(None).limit(),
            DEFAULT_HISTORY_LIMIT
        );
        assert_eq!(HistoryQuery::from_param(Some("10")).limit(), 10);
        assert_eq!(HistoryQuery::from_param(Some(" 7 ")).limit(), 7);
        assert_eq!(HistoryQuery::from_param(Some("0")).limit(), 1);
        assert_eq!(
            HistoryQuery::from_param(Some("100000")).limit(),
            MAX_HISTORY_LIMIT
        );
        assert_eq!(
            HistoryQuery::from_param(Some("-3")).limit(),
            DEFAULT_HISTORY_LIMIT
        );
        assert_eq!(
            HistoryQuery::from_param(Some("abc")).limit(),
            DEFAULT_HISTORY_LIMIT
        );
        assert_eq!(HistoryQuery::default().limit(), DEFAULT_HISTORY_LIMIT);
    }

    #[test]
    fn messages_serialize_with_the_documented_field_names() {
        let message = Message {
            id: 7,
            role: Role::User,
            content: "hello".into(),
            created_at: timestamp_iso(0),
        };
        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            serde_json::json!({
                "id": 7,
                "role": "user",
                "content": "hello",
                "created_at": "1970-01-01T00:00:00.000Z",
            })
        );
        assert_eq!(
            serde_json::from_value::<Message>(serde_json::to_value(&message).unwrap()).unwrap(),
            message
        );
    }

    #[test]
    fn timestamps_are_utc_rfc3339_with_milliseconds() {
        assert_eq!(timestamp_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(timestamp_iso(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn server_events_use_the_tagged_shape() {
        let message = Message {
            id: 1,
            role: Role::User,
            content: "hi".into(),
            created_at: timestamp_iso(0),
        };
        assert_eq!(
            serde_json::to_value(ServerEvent::Ready {
                object: "abc".into(),
                messages: vec![message.clone()],
            })
            .unwrap(),
            serde_json::json!({
                "type": "ready",
                "object": "abc",
                "messages": [{
                    "id": 1,
                    "role": "user",
                    "content": "hi",
                    "created_at": "1970-01-01T00:00:00.000Z",
                }],
            })
        );
        assert_eq!(
            serde_json::to_value(ServerEvent::Message {
                message: message.clone()
            })
            .unwrap()["type"],
            "message"
        );
        assert_eq!(
            serde_json::to_value(ServerEvent::Error {
                error: "nope".into()
            })
            .unwrap(),
            serde_json::json!({"type": "error", "error": "nope"})
        );
        assert_eq!(
            serde_json::to_value(ServerEvent::Pong).unwrap(),
            serde_json::json!({"type": "pong"})
        );
    }

    #[test]
    fn client_events_accept_json_and_bare_text() {
        assert_eq!(
            ClientEvent::parse(r#"{"type":"message","content":"hi"}"#).unwrap(),
            ClientEvent::Message {
                content: "hi".into(),
                role: None
            }
        );
        assert_eq!(
            ClientEvent::parse(r#"{"type":"message","content":"hi","role":"assistant"}"#).unwrap(),
            ClientEvent::Message {
                content: "hi".into(),
                role: Some(Role::Assistant)
            }
        );
        assert_eq!(
            ClientEvent::parse(r#"{"type":"ping"}"#).unwrap(),
            ClientEvent::Ping
        );
        assert_eq!(
            ClientEvent::parse("just text").unwrap(),
            ClientEvent::Message {
                content: "just text".into(),
                role: None
            }
        );
        // A malformed JSON object reports the underlying error instead of becoming a message.
        assert!(ClientEvent::parse(r#"{"type":"nope"}"#).is_err());
        assert_eq!(ClientEvent::Ping.into_message(), None);
        assert_eq!(
            ClientEvent::parse("hi").unwrap().into_message(),
            Some((Role::User, "hi".into()))
        );
        // Chat and approval frames are not the old append path.
        let chat = ClientEvent::parse(
            r#"{"type":"chat","message":"mrr?","model":"openai/gpt-6-luna","toolApprovals":[]}"#,
        )
        .unwrap();
        assert_eq!(
            chat.clone(),
            ClientEvent::Chat {
                message: Some("mrr?".into()),
                model: Some("openai/gpt-6-luna".into()),
                tool_approvals: Vec::new(),
            }
        );
        assert_eq!(chat.clone().into_message(), None);
        assert_eq!(
            chat.into_chat(),
            Some(crate::chat::ChatRequest {
                message: Some("mrr?".into()),
                model: Some("openai/gpt-6-luna".into()),
                tool_approvals: Vec::new(),
            })
        );

        let approve = ClientEvent::parse(
            r#"{"type":"approve","approvalId":"appr_call_1","approved":false,"reason":"no"}"#,
        )
        .unwrap();
        assert_eq!(
            approve,
            ClientEvent::Approve {
                approval_id: "appr_call_1".into(),
                approved: false,
                reason: Some("no".into()),
            }
        );
        // `approved` defaults to true when the frame omits it (a button press that only names the
        // card approves it); a caller that denies must say so.
        let approve =
            ClientEvent::parse(r#"{"type":"approve","approvalId":"appr_call_1"}"#).unwrap();
        assert_eq!(
            approve.into_chat(),
            Some(crate::chat::ChatRequest {
                message: None,
                model: None,
                tool_approvals: vec![crate::model::ApprovalRequest {
                    approval_id: "appr_call_1".into(),
                    approved: true,
                    reason: None,
                }],
            })
        );
        // A bare frame is a chat message too.
        assert_eq!(
            ClientEvent::parse("hi").unwrap().into_chat(),
            Some(crate::chat::ChatRequest {
                message: Some("hi".into()),
                ..crate::chat::ChatRequest::default()
            })
        );
        // A chat frame may carry only approvals (the `Chat` shape and `Approve` are equivalent).
        assert_eq!(
            ClientEvent::parse(
                r#"{"type":"chat","toolApprovals":[{"approvalId":"appr_call_1","approved":true}]}"#
            )
            .unwrap()
            .into_chat(),
            Some(crate::chat::ChatRequest {
                message: None,
                model: None,
                tool_approvals: vec![crate::model::ApprovalRequest {
                    approval_id: "appr_call_1".into(),
                    approved: true,
                    reason: None,
                }],
            })
        );
    }
}
