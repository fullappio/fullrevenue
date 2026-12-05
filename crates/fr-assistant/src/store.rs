//! The Durable Object's storage contract, and an in-memory implementation for tests.
//!
//! The object keeps five things in SQLite (the statements are in [`crate::sql`]):
//!
//! | Table | Rows |
//! |---|---|
//! | `messages` | the chat the browser shows: user and assistant text with timestamps |
//! | `transcript` | the conversation the model reads: user/assistant/tool, with tool calls and results |
//! | `owner` | one row: who and which project this conversation belongs to, plus the AI setting and role |
//! | `ai_usage` | per day and subject (`user:<id>`, `project:<id>`, `server`): turns and tokens |
//! | `ai_minute_usage` | per UTC minute and user: turns, so the 20-a-minute limiter survives hibernation |
//! | `approvals` | one row per write awaiting Approve/Deny, claimed once |
//!
//! [`AssistantStore`] is the seam. `SqliteStore` (in `agent.rs`, wasm-only) implements it over
//! `ctx.storage.sql`; [`MemoryStore`] implements it with a mutex so the whole chat pipeline can be
//! exercised natively. Nothing in this module needs workerd.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::caps::{Usage, UsageToday};
use crate::history::ChatMessage;
use crate::model::{HistoryQuery, Message, Role};
use crate::tools::ToolCall;

/// The subject key a daily usage row is stored under, exactly like `limits.ts`'s `keys()`.
pub fn user_key(user_id: &str) -> String {
    format!("user:{user_id}")
}

pub fn project_key(project_id: &str) -> String {
    format!("project:{project_id}")
}

pub const SERVER_KEY: &str = "server";

/// The three keys one turn charges, in the order the caps report refusals.
pub fn usage_keys(owner: &Owner) -> [String; 3] {
    [
        user_key(&owner.user_id),
        project_key(&owner.project_id),
        SERVER_KEY.to_owned(),
    ]
}

/// Who this conversation belongs to.
///
/// The Worker checks the dashboard session and passes these in headers the browser cannot set
/// (`x-fullrevenue-ai-user`, `-project`, `-role`, `-access`, `-user-name`, `-user-email`,
/// `-project-name`). The object stores the first set it sees and refuses a different user or
/// project afterwards. Session/ownership authentication at the Worker route is still a gap (see
/// the README); this type only carries the verified values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub user_id: String,
    pub project_id: String,
    pub user_name: Option<String>,
    pub user_email: String,
    /// `admin`, `developer`, `viewer` or a custom role id.
    pub role: String,
    /// `read_write`, `read_only` or `disabled`.
    pub access: String,
    pub project_name: String,
}

impl Owner {
    /// A local-development owner: a developer in a read-write project, so the approval flow can be
    /// exercised without the Worker's headers.
    pub fn local(object_name: &str) -> Self {
        Self {
            user_id: "local-user".to_owned(),
            project_id: "local-project".to_owned(),
            user_name: None,
            user_email: "local@localhost".to_owned(),
            role: "developer".to_owned(),
            access: "read_write".to_owned(),
            project_name: object_name.to_owned(),
        }
    }

    /// Whether a request that names a user and project may use this conversation. A header that is
    /// absent does not conflict; the stored value wins.
    pub fn permits(&self, user_id: Option<&str>, project_id: Option<&str>) -> bool {
        user_id.is_none_or(|user| user == self.user_id)
            && project_id.is_none_or(|project| project == self.project_id)
    }
}

/// A write waiting for (or given) a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
}

impl ApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// One approval card.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApproval {
    pub approval_id: String,
    pub call: ToolCall,
    pub status: ApprovalStatus,
    pub reason: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
}

impl PendingApproval {
    /// A new card, `pending`.
    pub fn pending(
        approval_id: impl Into<String>,
        call: ToolCall,
        created_at: impl Into<String>,
    ) -> Self {
        Self {
            approval_id: approval_id.into(),
            call,
            status: ApprovalStatus::Pending,
            reason: None,
            created_at: created_at.into(),
            decided_at: None,
        }
    }
}

/// Why a storage operation failed. The messages never contain a secret; they are for logs and a
/// 500, not for the chat.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("the conversation storage failed: {0}")]
    Backend(String),
    #[error("a stored row could not be decoded: {0}")]
    Row(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

/// What the chat pipeline needs from the Durable Object's storage.
pub trait AssistantStore {
    fn append_message(&self, role: Role, content: &str, created_at: &str) -> StoreResult<Message>;
    fn history(&self, query: HistoryQuery) -> StoreResult<Vec<Message>>;

    fn append_transcript(&self, message: &ChatMessage, created_at: &str) -> StoreResult<()>;
    fn transcript(&self) -> StoreResult<Vec<ChatMessage>>;

    fn owner(&self) -> StoreResult<Option<Owner>>;
    /// Store the owner if there is none. An existing owner is never replaced.
    fn save_owner(&self, owner: &Owner) -> StoreResult<()>;

    /// Today's three usage rows. Missing rows read as zero.
    fn usage(&self, day: &str, owner: &Owner) -> StoreResult<UsageToday>;
    /// Write the three usage rows to these absolute values (the object is serialised, so this is
    /// the turn's snapshot, not a delta).
    fn save_usage(&self, day: &str, owner: &Owner, usage: UsageToday) -> StoreResult<()>;

    /// Turns already counted in this UTC minute for a key (`user:<id>`).
    fn minute_turns(&self, minute: &str, key: &str) -> StoreResult<u64>;
    /// Count one attempt in this UTC minute and return the new count.
    fn bump_minute(&self, minute: &str, key: &str, now: &str) -> StoreResult<u64>;

    fn save_approvals(&self, approvals: &[PendingApproval]) -> StoreResult<()>;
    fn approvals(&self, status: Option<ApprovalStatus>) -> StoreResult<Vec<PendingApproval>>;
    fn approval(&self, approval_id: &str) -> StoreResult<Option<PendingApproval>>;
    /// Move a pending approval to `status`. Returns `false` when it was already decided: the
    /// caller then refuses the replay (this is the once-only claim, `ai_tool_runs`' equivalent).
    fn decide_approval(
        &self,
        approval_id: &str,
        status: ApprovalStatus,
        reason: Option<&str>,
        now: &str,
    ) -> StoreResult<bool>;
}

/// An in-memory [`AssistantStore`], for tests and local flows. Mirrors the SQLite behaviour,
/// including the "first owner wins" and "decide once" rules.
#[derive(Debug, Default)]
pub struct MemoryStore {
    state: Mutex<MemoryState>,
}

#[derive(Debug, Default)]
struct MemoryState {
    next_message_id: i64,
    messages: Vec<Message>,
    transcript: Vec<ChatMessage>,
    owner: Option<Owner>,
    usage: BTreeMap<(String, String), Usage>,
    minutes: BTreeMap<(String, String), u64>,
    approvals: Vec<PendingApproval>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl AssistantStore for MemoryStore {
    fn append_message(&self, role: Role, content: &str, created_at: &str) -> StoreResult<Message> {
        let mut state = self.state.lock().expect("memory store lock");
        state.next_message_id += 1;
        let message = Message {
            id: state.next_message_id,
            role,
            content: content.to_owned(),
            created_at: created_at.to_owned(),
        };
        state.messages.push(message.clone());
        Ok(message)
    }

    fn history(&self, query: HistoryQuery) -> StoreResult<Vec<Message>> {
        let state = self.state.lock().expect("memory store lock");
        let start = state.messages.len().saturating_sub(query.limit());
        Ok(state.messages[start..].to_vec())
    }

    fn append_transcript(&self, message: &ChatMessage, _created_at: &str) -> StoreResult<()> {
        self.state
            .lock()
            .expect("memory store lock")
            .transcript
            .push(message.clone());
        Ok(())
    }

    fn transcript(&self) -> StoreResult<Vec<ChatMessage>> {
        Ok(self
            .state
            .lock()
            .expect("memory store lock")
            .transcript
            .clone())
    }

    fn owner(&self) -> StoreResult<Option<Owner>> {
        Ok(self.state.lock().expect("memory store lock").owner.clone())
    }

    fn save_owner(&self, owner: &Owner) -> StoreResult<()> {
        let mut state = self.state.lock().expect("memory store lock");
        if state.owner.is_none() {
            state.owner = Some(owner.clone());
        }
        Ok(())
    }

    fn usage(&self, day: &str, owner: &Owner) -> StoreResult<UsageToday> {
        let state = self.state.lock().expect("memory store lock");
        let read = |key: &str| {
            state
                .usage
                .get(&(day.to_owned(), key.to_owned()))
                .copied()
                .unwrap_or_default()
        };
        Ok(UsageToday {
            user: read(&user_key(&owner.user_id)),
            project: read(&project_key(&owner.project_id)),
            server: read(SERVER_KEY),
        })
    }

    fn save_usage(&self, day: &str, owner: &Owner, usage: UsageToday) -> StoreResult<()> {
        let mut state = self.state.lock().expect("memory store lock");
        for (key, value) in [
            (user_key(&owner.user_id), usage.user),
            (project_key(&owner.project_id), usage.project),
            (SERVER_KEY.to_owned(), usage.server),
        ] {
            state.usage.insert((day.to_owned(), key), value);
        }
        Ok(())
    }

    fn minute_turns(&self, minute: &str, key: &str) -> StoreResult<u64> {
        Ok(self
            .state
            .lock()
            .expect("memory store lock")
            .minutes
            .get(&(minute.to_owned(), key.to_owned()))
            .copied()
            .unwrap_or(0))
    }

    fn bump_minute(&self, minute: &str, key: &str, _now: &str) -> StoreResult<u64> {
        let mut state = self.state.lock().expect("memory store lock");
        let count = state
            .minutes
            .entry((minute.to_owned(), key.to_owned()))
            .or_insert(0);
        *count += 1;
        Ok(*count)
    }

    fn save_approvals(&self, approvals: &[PendingApproval]) -> StoreResult<()> {
        let mut state = self.state.lock().expect("memory store lock");
        for approval in approvals {
            if !state.approvals.iter().any(|row| {
                row.approval_id == approval.approval_id || row.call.id == approval.call.id
            }) {
                state.approvals.push(approval.clone());
            }
        }
        Ok(())
    }

    fn approvals(&self, status: Option<ApprovalStatus>) -> StoreResult<Vec<PendingApproval>> {
        Ok(self
            .state
            .lock()
            .expect("memory store lock")
            .approvals
            .iter()
            .filter(|row| status.is_none_or(|status| row.status == status))
            .cloned()
            .collect())
    }

    fn approval(&self, approval_id: &str) -> StoreResult<Option<PendingApproval>> {
        Ok(self
            .state
            .lock()
            .expect("memory store lock")
            .approvals
            .iter()
            .find(|row| row.approval_id == approval_id)
            .cloned())
    }

    fn decide_approval(
        &self,
        approval_id: &str,
        status: ApprovalStatus,
        reason: Option<&str>,
        now: &str,
    ) -> StoreResult<bool> {
        let mut state = self.state.lock().expect("memory store lock");
        let Some(row) = state
            .approvals
            .iter_mut()
            .find(|row| row.approval_id == approval_id)
        else {
            return Ok(false);
        };
        if row.status != ApprovalStatus::Pending {
            return Ok(false);
        }
        row.status = status;
        row.reason = reason.map(str::to_owned);
        row.decided_at = Some(now.to_owned());
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::timestamp_iso;
    use serde_json::json;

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

    #[test]
    fn messages_are_appended_with_increasing_ids_and_read_newest_last() {
        let store = MemoryStore::new();
        let first = store
            .append_message(Role::User, "hello", &timestamp_iso(0))
            .unwrap();
        let second = store
            .append_message(Role::Assistant, "hi", &timestamp_iso(1))
            .unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(second.id, 2);
        assert_eq!(
            store.history(HistoryQuery::new(10)).unwrap(),
            vec![first, second]
        );
        // A page of one is the newest message, not the oldest.
        assert_eq!(
            store.history(HistoryQuery::new(1)).unwrap()[0].content,
            "hi"
        );
    }

    #[test]
    fn the_transcript_keeps_tool_calls_and_results() {
        let store = MemoryStore::new();
        let call = ToolCall::new("call_1", "get-metrics", json!({}));
        store
            .append_transcript(&ChatMessage::user("mrr?"), &timestamp_iso(0))
            .unwrap();
        store
            .append_transcript(
                &ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                &timestamp_iso(1),
            )
            .unwrap();
        store
            .append_transcript(
                &ChatMessage::tool_result(&call, "{\"mrr\":1}"),
                &timestamp_iso(2),
            )
            .unwrap();
        let transcript = store.transcript().unwrap();
        assert_eq!(transcript.len(), 3);
        assert_eq!(transcript[1].tool_calls[0].id, "call_1");
        assert_eq!(transcript[2].tool_call_id.as_deref(), Some("call_1"));
    }

    #[test]
    fn the_first_owner_wins() {
        let store = MemoryStore::new();
        assert_eq!(store.owner().unwrap(), None);
        store.save_owner(&owner()).unwrap();
        let mut other = owner();
        other.user_id = "usr_2".to_owned();
        store.save_owner(&other).unwrap();
        assert_eq!(store.owner().unwrap(), Some(owner()));
        assert!(owner().permits(Some("usr_1"), Some("proj_1")));
        assert!(owner().permits(None, None));
        assert!(!owner().permits(Some("usr_2"), None));
        assert!(!owner().permits(None, Some("proj_2")));
    }

    #[test]
    fn usage_round_trips_per_subject_and_day() {
        let store = MemoryStore::new();
        let owner = owner();
        let empty = store.usage("2026-11-30", &owner).unwrap();
        assert_eq!(empty, UsageToday::default());
        store
            .save_usage(
                "2026-11-30",
                &owner,
                UsageToday {
                    user: Usage {
                        turns: 2,
                        tokens: 100,
                    },
                    project: Usage {
                        turns: 5,
                        tokens: 400,
                    },
                    server: Usage {
                        turns: 9,
                        tokens: 900,
                    },
                },
            )
            .unwrap();
        let today = store.usage("2026-11-30", &owner).unwrap();
        assert_eq!(today.user.turns, 2);
        assert_eq!(today.project.tokens, 400);
        assert_eq!(today.server.turns, 9);
        // A new day starts at zero, like the TypeScript's day key.
        assert_eq!(
            store.usage("2026-12-01", &owner).unwrap(),
            UsageToday::default()
        );
    }

    #[test]
    fn the_minute_counter_counts_every_attempt() {
        let store = MemoryStore::new();
        let key = user_key("usr_1");
        assert_eq!(store.minute_turns("100", &key).unwrap(), 0);
        assert_eq!(store.bump_minute("100", &key, "").unwrap(), 1);
        assert_eq!(store.bump_minute("100", &key, "").unwrap(), 2);
        assert_eq!(store.minute_turns("100", &key).unwrap(), 2);
        // The next minute is a fresh window.
        assert_eq!(store.minute_turns("101", &key).unwrap(), 0);
    }

    #[test]
    fn an_approval_can_be_decided_exactly_once() {
        let store = MemoryStore::new();
        let call = ToolCall::new(
            "call_1",
            "grant-customer-entitlement",
            json!({"customer_id": "c1"}),
        );
        store
            .save_approvals(&[PendingApproval::pending(
                "appr_call_1",
                call.clone(),
                timestamp_iso(0),
            )])
            .unwrap();
        // Saving the same card twice (a retried turn) is a no-op.
        store
            .save_approvals(&[PendingApproval::pending(
                "appr_call_1",
                call,
                timestamp_iso(0),
            )])
            .unwrap();
        assert_eq!(
            store
                .approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .decide_approval(
                    "appr_call_1",
                    ApprovalStatus::Approved,
                    None,
                    &timestamp_iso(1)
                )
                .unwrap()
        );
        assert!(
            !store
                .decide_approval(
                    "appr_call_1",
                    ApprovalStatus::Denied,
                    None,
                    &timestamp_iso(2)
                )
                .unwrap()
        );
        let row = store.approval("appr_call_1").unwrap().unwrap();
        assert_eq!(row.status, ApprovalStatus::Approved);
        assert!(
            store
                .approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn approval_status_strings_match_the_sqlite_column() {
        for (status, text) in [
            (ApprovalStatus::Pending, "pending"),
            (ApprovalStatus::Approved, "approved"),
            (ApprovalStatus::Denied, "denied"),
        ] {
            assert_eq!(status.as_str(), text);
            assert_eq!(ApprovalStatus::from_db(text), Some(status));
        }
        assert_eq!(ApprovalStatus::from_db("gone"), None);
    }

    #[test]
    fn usage_keys_match_the_typescript_keys() {
        assert_eq!(
            usage_keys(&owner()),
            ["user:usr_1", "project:proj_1", "server"]
        );
    }
}
