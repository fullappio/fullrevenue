//! The SQLite statements and row decoding, separated from the Durable Object so they can be
//! tested without workerd.
//!
//! The DO's SQLite API is `ctx.storage.sql` (bindings are positional `?` placeholders), not the
//! key-value storage API: `worker::State::storage().sql()` returns a `worker::SqlStorage`. That is
//! the same SQLite Cloudflare documents for `new_sqlite_classes`, and it survives hibernation
//! because the database lives beside the object, not in the isolate.
//!
//! Everything here is a constant or a pure function over `SqlStorageValue`; the adapter that
//! actually executes the statements is `SqliteStore` in `agent.rs`, and the in-memory equivalent
//! is `store::MemoryStore`. The schema is created with `IF NOT EXISTS` on every object start, so
//! an object that has never stored anything and one restored from hibernation take one path.

use crate::caps::Usage;
use crate::history::{ChatMessage, ChatRole};
use crate::model::{HistoryQuery, Message, Role};
use crate::store::{ApprovalStatus, Owner, PendingApproval};
use crate::tools::ToolCall;
use worker::SqlStorageValue;

/// Statements run once when the object starts (and again, idempotently, per request).
///
/// `messages` is the display chat the S2 spike introduced. `transcript` is the model's view, which
/// needs tool calls and results; `owner`, `ai_usage`, `ai_minute_usage` and `approvals` are the
/// turn loop's state. Creating all of them on first use keeps the DO self-contained until a real
/// schema-version table is added (listed as a gap in the README).
pub const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        role TEXT NOT NULL,
        content TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS messages_created_at ON messages (created_at)",
    "CREATE TABLE IF NOT EXISTS transcript (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        role TEXT NOT NULL,
        text TEXT NOT NULL,
        tool_calls TEXT NOT NULL DEFAULT '[]',
        tool_call_id TEXT,
        tool_name TEXT,
        is_error INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS owner (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        user_id TEXT NOT NULL,
        project_id TEXT NOT NULL,
        user_name TEXT,
        user_email TEXT NOT NULL,
        role TEXT NOT NULL,
        access TEXT NOT NULL,
        project_name TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS ai_usage (
        day TEXT NOT NULL,
        key TEXT NOT NULL,
        turns INTEGER NOT NULL DEFAULT 0,
        tokens INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (day, key)
    )",
    "CREATE TABLE IF NOT EXISTS ai_minute_usage (
        minute TEXT NOT NULL,
        key TEXT NOT NULL,
        turns INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (minute, key)
    )",
    "CREATE TABLE IF NOT EXISTS approvals (
        approval_id TEXT PRIMARY KEY,
        tool_call_id TEXT NOT NULL UNIQUE,
        tool_name TEXT NOT NULL,
        input TEXT NOT NULL,
        status TEXT NOT NULL,
        reason TEXT,
        created_at TEXT NOT NULL,
        decided_at TEXT
    )",
    "CREATE INDEX IF NOT EXISTS approvals_status ON approvals (status, created_at)",
];

// ---- messages ----------------------------------------------------------------------------------

/// Append one message and return the stored row, including the autoincrement id and timestamp.
pub const INSERT_SQL: &str = "INSERT INTO messages (role, content, created_at) \
     VALUES (?, ?, ?) \
     RETURNING id, role, content, created_at";

/// The last `limit` messages, oldest first.
///
/// The inner query walks the primary key backwards (index order, no sort of the whole table)
/// and the outer query restores chronological order. A single `ORDER BY id ASC LIMIT ?` would
/// return the *oldest* messages instead, which is the usual bug in a chat history endpoint.
pub const HISTORY_SQL: &str = "SELECT id, role, content, created_at FROM ( \
        SELECT id, role, content, created_at FROM messages ORDER BY id DESC LIMIT ? \
     ) ORDER BY id ASC";

// ---- transcript --------------------------------------------------------------------------------

pub const TRANSCRIPT_INSERT_SQL: &str = "INSERT INTO transcript \
     (role, text, tool_calls, tool_call_id, tool_name, is_error, created_at) \
     VALUES (?, ?, ?, ?, ?, ?, ?)";

pub const TRANSCRIPT_SELECT_SQL: &str = "SELECT role, text, tool_calls, tool_call_id, tool_name, \
     is_error FROM transcript ORDER BY seq ASC";

// ---- owner -------------------------------------------------------------------------------------

pub const OWNER_INSERT_SQL: &str = "INSERT INTO owner \
     (id, user_id, project_id, user_name, user_email, role, access, project_name, created_at) \
     VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?) \
     ON CONFLICT(id) DO NOTHING";

pub const OWNER_SELECT_SQL: &str = "SELECT user_id, project_id, user_name, user_email, role, \
     access, project_name, created_at FROM owner WHERE id = 1";

// ---- daily usage --------------------------------------------------------------------------------

/// An absolute upsert: the Durable Object is serialised, so the snapshot `run_turn` returns is
/// the truth, and re-writing a refused turn's unchanged snapshot is harmless.
pub const USAGE_UPSERT_SQL: &str = "INSERT INTO ai_usage (day, key, turns, tokens, updated_at) \
     VALUES (?, ?, ?, ?, ?) \
     ON CONFLICT(day, key) DO UPDATE SET \
       turns = excluded.turns, tokens = excluded.tokens, updated_at = excluded.updated_at";

pub const USAGE_SELECT_SQL: &str = "SELECT key, turns, tokens FROM ai_usage \
     WHERE day = ? AND key IN (?, ?, ?)";

// ---- per-minute rate limit ----------------------------------------------------------------------

pub const MINUTE_SELECT_SQL: &str =
    "SELECT turns FROM ai_minute_usage WHERE minute = ? AND key = ?";

/// Counts the attempt even when it is refused, like `hit()` in TypeScript.
pub const MINUTE_BUMP_SQL: &str = "INSERT INTO ai_minute_usage (minute, key, turns) VALUES (?, ?, 1) \
     ON CONFLICT(minute, key) DO UPDATE SET turns = ai_minute_usage.turns + 1 \
     RETURNING turns";

// ---- approvals ----------------------------------------------------------------------------------

/// `tool_call_id` is unique, so a retried turn cannot create two cards for one call.
pub const APPROVAL_INSERT_SQL: &str = "INSERT INTO approvals \
     (approval_id, tool_call_id, tool_name, input, status, reason, created_at, decided_at) \
     VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
     ON CONFLICT(tool_call_id) DO NOTHING";

const APPROVAL_COLUMNS: &str = "approval_id, tool_call_id, tool_name, input, status, reason, \
     created_at, decided_at";

pub const APPROVAL_SELECT_SQL: &str = "SELECT approval_id, tool_call_id, tool_name, input, \
     status, reason, created_at, decided_at FROM approvals WHERE approval_id = ?";

pub const APPROVALS_ALL_SQL: &str = "SELECT approval_id, tool_call_id, tool_name, input, \
     status, reason, created_at, decided_at FROM approvals ORDER BY created_at ASC";

pub const APPROVALS_BY_STATUS_SQL: &str = "SELECT approval_id, tool_call_id, tool_name, input, \
     status, reason, created_at, decided_at FROM approvals WHERE status = ? \
     ORDER BY created_at ASC";

/// The once-only claim: only a `pending` row moves, so a replayed approval updates zero rows.
pub const APPROVAL_DECIDE_SQL: &str = "UPDATE approvals SET status = ?, reason = ?, decided_at = ? \
     WHERE approval_id = ? AND status = 'pending' RETURNING approval_id";

/// Why a row could not be decoded. The DO turns this into a 500 (it means the schema and the
/// code disagree, never a caller mistake).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RowError {
    #[error("expected {expected} columns, got {actual}")]
    Shape { expected: usize, actual: usize },
    #[error("column {column} has the wrong SQLite type")]
    Type { column: &'static str },
    #[error("unknown role {0:?} in a storage row")]
    Role(String),
    #[error("unknown approval status {0:?} in a storage row")]
    ApprovalStatus(String),
    #[error("a stored JSON column is invalid: {0}")]
    Json(String),
}

/// Decode one `messages` row from the DO SQL API's positional values.
///
/// The SQL API returns `INTEGER` for `id` and `TEXT` for the other columns. Anything else is a
/// schema mismatch, except that an integer `role` (never written by this code) is still reported
/// as a role error so the message names the actual problem.
pub fn decode_message(values: &[SqlStorageValue]) -> Result<Message, RowError> {
    let [id, role, content, created_at] = values else {
        return Err(RowError::Shape {
            expected: 4,
            actual: values.len(),
        });
    };
    let SqlStorageValue::Integer(id) = id else {
        return Err(RowError::Type { column: "id" });
    };
    let SqlStorageValue::String(role) = role else {
        return Err(RowError::Type { column: "role" });
    };
    let SqlStorageValue::String(content) = content else {
        return Err(RowError::Type { column: "content" });
    };
    let SqlStorageValue::String(created_at) = created_at else {
        return Err(RowError::Type {
            column: "created_at",
        });
    };
    Ok(Message {
        id: *id,
        role: Role::from_db(role).ok_or_else(|| RowError::Role(role.clone()))?,
        content: content.clone(),
        created_at: created_at.clone(),
    })
}

/// Decode one `transcript` row into the model-facing message.
pub fn decode_transcript(values: &[SqlStorageValue]) -> Result<ChatMessage, RowError> {
    let [role, text, tool_calls, tool_call_id, tool_name, is_error] = values else {
        return Err(RowError::Shape {
            expected: 6,
            actual: values.len(),
        });
    };
    let SqlStorageValue::String(role) = role else {
        return Err(RowError::Type { column: "role" });
    };
    let SqlStorageValue::String(text) = text else {
        return Err(RowError::Type { column: "text" });
    };
    let SqlStorageValue::String(tool_calls) = tool_calls else {
        return Err(RowError::Type {
            column: "tool_calls",
        });
    };
    let calls: Vec<ToolCall> =
        serde_json::from_str(tool_calls).map_err(|error| RowError::Json(error.to_string()))?;
    let SqlStorageValue::Integer(is_error) = is_error else {
        return Err(RowError::Type { column: "is_error" });
    };
    Ok(ChatMessage {
        role: ChatRole::from_db(role).ok_or_else(|| RowError::Role(role.clone()))?,
        text: text.clone(),
        tool_calls: calls,
        tool_call_id: optional_text(tool_call_id, "tool_call_id")?,
        tool_name: optional_text(tool_name, "tool_name")?,
        is_error: *is_error != 0,
        // The Durable Object's transcript keeps text; screenshots are re-read from the files.
        images: Vec::new(),
    })
}

/// Decode the single `owner` row.
pub fn decode_owner(values: &[SqlStorageValue]) -> Result<Owner, RowError> {
    let [
        user_id,
        project_id,
        user_name,
        user_email,
        role,
        access,
        project_name,
        _created_at,
    ] = values
    else {
        return Err(RowError::Shape {
            expected: 8,
            actual: values.len(),
        });
    };
    Ok(Owner {
        user_id: required_text(user_id, "user_id")?,
        project_id: required_text(project_id, "project_id")?,
        user_name: optional_text(user_name, "user_name")?,
        user_email: required_text(user_email, "user_email")?,
        role: required_text(role, "role")?,
        access: required_text(access, "access")?,
        project_name: required_text(project_name, "project_name")?,
    })
}

/// Decode one `ai_usage` row: `(key, usage)`.
pub fn decode_usage(values: &[SqlStorageValue]) -> Result<(String, Usage), RowError> {
    let [key, turns, tokens] = values else {
        return Err(RowError::Shape {
            expected: 3,
            actual: values.len(),
        });
    };
    let SqlStorageValue::String(key) = key else {
        return Err(RowError::Type { column: "key" });
    };
    let SqlStorageValue::Integer(turns) = turns else {
        return Err(RowError::Type { column: "turns" });
    };
    let SqlStorageValue::Integer(tokens) = tokens else {
        return Err(RowError::Type { column: "tokens" });
    };
    Ok((
        key.clone(),
        Usage {
            turns: (*turns).max(0) as u64,
            tokens: (*tokens).max(0) as u64,
        },
    ))
}

/// Decode a `RETURNING turns` row from the per-minute counter.
pub fn decode_turns(values: &[SqlStorageValue]) -> Result<u64, RowError> {
    let [turns] = values else {
        return Err(RowError::Shape {
            expected: 1,
            actual: values.len(),
        });
    };
    let SqlStorageValue::Integer(turns) = turns else {
        return Err(RowError::Type { column: "turns" });
    };
    Ok((*turns).max(0) as u64)
}

/// Decode one `approvals` row.
pub fn decode_approval(values: &[SqlStorageValue]) -> Result<PendingApproval, RowError> {
    let [
        approval_id,
        tool_call_id,
        tool_name,
        input,
        status,
        reason,
        created_at,
        decided_at,
    ] = values
    else {
        return Err(RowError::Shape {
            expected: 8,
            actual: values.len(),
        });
    };
    let approval_id = required_text(approval_id, "approval_id")?;
    let tool_call_id = required_text(tool_call_id, "tool_call_id")?;
    let tool_name = required_text(tool_name, "tool_name")?;
    let input: serde_json::Value = serde_json::from_str(&required_text(input, "input")?)
        .map_err(|error| RowError::Json(error.to_string()))?;
    let status = required_text(status, "status")?;
    Ok(PendingApproval {
        approval_id,
        call: ToolCall::new(tool_call_id, tool_name, input),
        status: ApprovalStatus::from_db(&status)
            .ok_or_else(|| RowError::ApprovalStatus(status.clone()))?,
        reason: optional_text(reason, "reason")?,
        created_at: required_text(created_at, "created_at")?,
        decided_at: optional_text(decided_at, "decided_at")?,
    })
}

/// A required TEXT column.
fn required_text(value: &SqlStorageValue, column: &'static str) -> Result<String, RowError> {
    match value {
        SqlStorageValue::String(text) => Ok(text.clone()),
        _ => Err(RowError::Type { column }),
    }
}

/// A nullable TEXT column.
fn optional_text(
    value: &SqlStorageValue,
    column: &'static str,
) -> Result<Option<String>, RowError> {
    match value {
        SqlStorageValue::Null => Ok(None),
        SqlStorageValue::String(text) => Ok(Some(text.clone())),
        _ => Err(RowError::Type { column }),
    }
}

/// Bindings for [`INSERT_SQL`]: `(role, content, created_at)`.
pub fn insert_bindings(role: Role, content: &str, created_at: &str) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(role.as_str().to_owned()),
        SqlStorageValue::String(content.to_owned()),
        SqlStorageValue::String(created_at.to_owned()),
    ]
}

/// Bindings for [`HISTORY_SQL`]: the already-clamped page size.
pub fn history_bindings(query: HistoryQuery) -> Vec<SqlStorageValue> {
    vec![SqlStorageValue::Integer(query.limit() as i64)]
}

/// Bindings for [`TRANSCRIPT_INSERT_SQL`].
pub fn transcript_bindings(message: &ChatMessage, created_at: &str) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(message.role.as_str().to_owned()),
        SqlStorageValue::String(message.text.clone()),
        SqlStorageValue::String(
            serde_json::to_string(&message.tool_calls).unwrap_or_else(|_| "[]".to_owned()),
        ),
        optional_binding(message.tool_call_id.as_deref()),
        optional_binding(message.tool_name.as_deref()),
        SqlStorageValue::Integer(if message.is_error { 1 } else { 0 }),
        SqlStorageValue::String(created_at.to_owned()),
    ]
}

/// Bindings for [`OWNER_INSERT_SQL`].
pub fn owner_bindings(owner: &Owner, created_at: &str) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(owner.user_id.clone()),
        SqlStorageValue::String(owner.project_id.clone()),
        optional_binding(owner.user_name.as_deref()),
        SqlStorageValue::String(owner.user_email.clone()),
        SqlStorageValue::String(owner.role.clone()),
        SqlStorageValue::String(owner.access.clone()),
        SqlStorageValue::String(owner.project_name.clone()),
        SqlStorageValue::String(created_at.to_owned()),
    ]
}

/// Bindings for [`USAGE_UPSERT_SQL`]: `(day, key, turns, tokens, updated_at)`.
pub fn usage_bindings(
    day: &str,
    key: &str,
    usage: Usage,
    updated_at: &str,
) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(day.to_owned()),
        SqlStorageValue::String(key.to_owned()),
        SqlStorageValue::Integer(usage.turns as i64),
        SqlStorageValue::Integer(usage.tokens as i64),
        SqlStorageValue::String(updated_at.to_owned()),
    ]
}

/// Bindings for [`USAGE_SELECT_SQL`]: `(day, key, key, key)`.
pub fn usage_select_bindings(day: &str, keys: &[String; 3]) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(day.to_owned()),
        SqlStorageValue::String(keys[0].clone()),
        SqlStorageValue::String(keys[1].clone()),
        SqlStorageValue::String(keys[2].clone()),
    ]
}

/// Bindings for [`MINUTE_SELECT_SQL`] and [`MINUTE_BUMP_SQL`]: `(minute, key)`.
pub fn minute_bindings(minute: &str, key: &str) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(minute.to_owned()),
        SqlStorageValue::String(key.to_owned()),
    ]
}

/// Bindings for [`APPROVAL_INSERT_SQL`].
pub fn approval_bindings(approval: &PendingApproval) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(approval.approval_id.clone()),
        SqlStorageValue::String(approval.call.id.clone()),
        SqlStorageValue::String(approval.call.name.clone()),
        SqlStorageValue::String(
            serde_json::to_string(&approval.call.input).unwrap_or_else(|_| "{}".to_owned()),
        ),
        SqlStorageValue::String(approval.status.as_str().to_owned()),
        optional_binding(approval.reason.as_deref()),
        SqlStorageValue::String(approval.created_at.clone()),
        optional_binding(approval.decided_at.as_deref()),
    ]
}

/// Bindings for [`APPROVAL_SELECT_SQL`]: the approval id.
pub fn approval_id_bindings(approval_id: &str) -> Vec<SqlStorageValue> {
    vec![SqlStorageValue::String(approval_id.to_owned())]
}

/// Bindings for [`APPROVALS_BY_STATUS_SQL`]: the status name.
pub fn approval_status_bindings(status: ApprovalStatus) -> Vec<SqlStorageValue> {
    vec![SqlStorageValue::String(status.as_str().to_owned())]
}

/// Bindings for [`APPROVAL_DECIDE_SQL`]: `(status, reason, decided_at, approval_id)`.
pub fn decide_bindings(
    approval_id: &str,
    status: ApprovalStatus,
    reason: Option<&str>,
    now: &str,
) -> Vec<SqlStorageValue> {
    vec![
        SqlStorageValue::String(status.as_str().to_owned()),
        optional_binding(reason),
        SqlStorageValue::String(now.to_owned()),
        SqlStorageValue::String(approval_id.to_owned()),
    ]
}

fn optional_binding(value: Option<&str>) -> SqlStorageValue {
    match value {
        Some(value) => SqlStorageValue::String(value.to_owned()),
        None => SqlStorageValue::Null,
    }
}

/// The approval columns, for a test that keeps the SELECT and the decoder in sync.
pub fn approval_columns() -> &'static str {
    APPROVAL_COLUMNS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::timestamp_iso;
    use serde_json::json;

    #[test]
    fn schema_creates_every_table_idempotently() {
        assert_eq!(SCHEMA.len(), 8);
        for (index, table) in [
            "messages",
            "transcript",
            "owner",
            "ai_usage",
            "ai_minute_usage",
            "approvals",
        ]
        .iter()
        .enumerate()
        {
            assert!(
                SCHEMA.iter().any(|statement| statement
                    .contains(&format!("CREATE TABLE IF NOT EXISTS {table} ("))),
                "missing {table}"
            );
            let _ = index;
        }
        for column in [
            "id INTEGER PRIMARY KEY AUTOINCREMENT",
            "role TEXT NOT NULL",
            "content TEXT NOT NULL",
            "created_at TEXT NOT NULL",
        ] {
            assert!(
                SCHEMA[0].contains(column),
                "schema is missing {column}: {}",
                SCHEMA[0]
            );
        }
        // The transcript carries tool calls/results, and approvals are unique per tool call.
        assert!(SCHEMA[2].contains("tool_calls TEXT NOT NULL"));
        assert!(SCHEMA[6].contains("tool_call_id TEXT NOT NULL UNIQUE"));
        assert!(SCHEMA.iter().any(|s| s.contains("PRIMARY KEY (day, key)")));
        assert!(
            SCHEMA
                .iter()
                .any(|s| s.contains("PRIMARY KEY (minute, key)"))
        );
    }

    #[test]
    fn insert_returns_the_row_so_the_caller_does_not_re_read() {
        assert!(INSERT_SQL.starts_with("INSERT INTO messages (role, content, created_at)"));
        assert!(INSERT_SQL.contains("RETURNING id, role, content, created_at"));
        assert_eq!(
            insert_bindings(Role::User, "hi", "1970-01-01T00:00:00.000Z"),
            vec![
                SqlStorageValue::String("user".into()),
                SqlStorageValue::String("hi".into()),
                SqlStorageValue::String("1970-01-01T00:00:00.000Z".into()),
            ]
        );
    }

    #[test]
    fn history_is_the_last_page_in_chronological_order() {
        // The inner ORDER BY DESC picks the *newest* rows; the outer ASC restores chat order.
        let inner = HISTORY_SQL.find("ORDER BY id DESC LIMIT ?").unwrap();
        let outer = HISTORY_SQL.find(") ORDER BY id ASC").unwrap();
        assert!(inner < outer, "wrong nesting: {HISTORY_SQL}");
        assert!(HISTORY_SQL.starts_with("SELECT id, role, content, created_at FROM ("));
        assert_eq!(
            history_bindings(HistoryQuery::new(10)),
            vec![SqlStorageValue::Integer(10)]
        );
    }

    #[test]
    fn rows_decode_into_messages() {
        let values = vec![
            SqlStorageValue::Integer(42),
            SqlStorageValue::String("assistant".into()),
            SqlStorageValue::String("hello".into()),
            SqlStorageValue::String(timestamp_iso(1_700_000_000_123)),
        ];
        let message = decode_message(&values).unwrap();
        assert_eq!(message.id, 42);
        assert_eq!(message.role, Role::Assistant);
        assert_eq!(message.content, "hello");
        assert_eq!(message.created_at, "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn bad_rows_are_named_errors_not_silent_defaults() {
        assert_eq!(
            decode_message(&[]),
            Err(RowError::Shape {
                expected: 4,
                actual: 0
            })
        );
        assert_eq!(
            decode_message(&[
                SqlStorageValue::Integer(1),
                SqlStorageValue::String("user".into()),
                SqlStorageValue::String("hi".into()),
            ]),
            Err(RowError::Shape {
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(
            decode_message(&[
                SqlStorageValue::String("1".into()),
                SqlStorageValue::String("user".into()),
                SqlStorageValue::String("hi".into()),
                SqlStorageValue::String(timestamp_iso(0)),
            ]),
            Err(RowError::Type { column: "id" })
        );
        assert_eq!(
            decode_message(&[
                SqlStorageValue::Integer(1),
                SqlStorageValue::String("tool".into()),
                SqlStorageValue::String("hi".into()),
                SqlStorageValue::String(timestamp_iso(0)),
            ]),
            Err(RowError::Role("tool".into()))
        );
    }

    #[test]
    fn transcript_bindings_and_decoding_round_trip() {
        let call = ToolCall::new("call_1", "get-metrics", json!({"chart": "mrr"}));
        let assistant = ChatMessage::assistant_tool_calls("looking", vec![call]);
        let values = transcript_bindings(&assistant, &timestamp_iso(0));
        assert_eq!(values.len(), 7);
        assert_eq!(
            decode_transcript(&values[..6]).unwrap(),
            ChatMessage {
                role: ChatRole::Assistant,
                text: "looking".into(),
                tool_calls: vec![ToolCall::new(
                    "call_1",
                    "get-metrics",
                    json!({"chart": "mrr"})
                )],
                tool_call_id: None,
                tool_name: None,
                is_error: false,
                images: Vec::new(),
            }
        );

        let mut tool = ChatMessage::tool_result(
            &ToolCall::new("call_1", "get-metrics", json!({})),
            "{\"mrr\":1}",
        );
        tool.is_error = true;
        let values = transcript_bindings(&tool, &timestamp_iso(1));
        let decoded = decode_transcript(&values[..6]).unwrap();
        assert_eq!(decoded.role, ChatRole::Tool);
        assert_eq!(decoded.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(decoded.tool_name.as_deref(), Some("get-metrics"));
        assert!(decoded.is_error);
    }

    #[test]
    fn an_owner_row_round_trips() {
        let owner = Owner {
            user_id: "usr_1".into(),
            project_id: "proj_1".into(),
            user_name: Some("Kai".into()),
            user_email: "kai@example.com".into(),
            role: "developer".into(),
            access: "read_write".into(),
            project_name: "SuperScan".into(),
        };
        let decoded = decode_owner(&owner_bindings(&owner, &timestamp_iso(0))).unwrap();
        assert_eq!(decoded, owner);
        // A null name survives as None.
        let mut unnamed = owner;
        unnamed.user_name = None;
        assert_eq!(
            decode_owner(&owner_bindings(&unnamed, &timestamp_iso(0)))
                .unwrap()
                .user_name,
            None
        );
    }

    #[test]
    fn usage_rows_decode_and_bind_the_three_subjects() {
        let values = usage_bindings(
            "2026-11-30",
            "user:usr_1",
            Usage {
                turns: 2,
                tokens: 100,
            },
            &timestamp_iso(0),
        );
        assert_eq!(
            decode_usage(&values[1..4]).unwrap(),
            (
                "user:usr_1".to_owned(),
                Usage {
                    turns: 2,
                    tokens: 100
                }
            )
        );
        let keys = [
            "user:usr_1".to_owned(),
            "project:proj_1".to_owned(),
            "server".to_owned(),
        ];
        assert_eq!(usage_select_bindings("2026-11-30", &keys).len(), 4);
    }

    #[test]
    fn an_approval_row_round_trips_and_its_status_is_checked() {
        let row = PendingApproval::pending(
            "appr_call_1",
            ToolCall::new(
                "call_1",
                "grant-customer-entitlement",
                json!({"customer_id": "c1"}),
            ),
            timestamp_iso(0),
        );
        let decoded = decode_approval(&approval_bindings(&row)).unwrap();
        assert_eq!(decoded, row);
        // A decoded pending row gets approved exactly once.
        assert!(APPROVAL_DECIDE_SQL.contains("AND status = 'pending'"));
        assert_eq!(
            decide_bindings(
                "appr_call_1",
                ApprovalStatus::Approved,
                Some("ship it"),
                &timestamp_iso(1)
            ),
            vec![
                SqlStorageValue::String("approved".into()),
                SqlStorageValue::String("ship it".into()),
                SqlStorageValue::String(timestamp_iso(1)),
                SqlStorageValue::String("appr_call_1".into()),
            ]
        );
        assert_eq!(approval_columns().split(", ").count(), 8);
    }

    #[test]
    fn an_unknown_approval_status_is_a_named_error() {
        let mut values = approval_bindings(&PendingApproval::pending(
            "appr_call_1",
            ToolCall::new("call_1", "x", json!({})),
            timestamp_iso(0),
        ));
        values[4] = SqlStorageValue::String("maybe".into());
        assert_eq!(
            decode_approval(&values),
            Err(RowError::ApprovalStatus("maybe".into()))
        );
    }

    #[test]
    fn invalid_tool_calls_json_is_a_named_error() {
        let mut values = transcript_bindings(&ChatMessage::user("hi"), &timestamp_iso(0));
        values[2] = SqlStorageValue::String("{oops".into());
        assert!(matches!(
            decode_transcript(&values[..6]),
            Err(RowError::Json(_))
        ));
    }

    #[test]
    fn the_minute_bump_and_read_share_their_bindings() {
        let values = minute_bindings("29655555", "user:usr_1");
        assert_eq!(values.len(), 2);
        assert!(MINUTE_BUMP_SQL.contains("RETURNING turns"));
        assert!(MINUTE_BUMP_SQL.contains("ai_minute_usage.turns + 1"));
        assert_eq!(decode_turns(&[SqlStorageValue::Integer(3)]).unwrap(), 3);
    }
}
