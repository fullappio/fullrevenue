//! The `ai_conversations` lookup the Worker's assistant route needs.
//!
//! Ported from the ownership join in `apps/server/src/assistant-agent.worker.ts`
//! (`routeAssistantAgent`): a conversation belongs to one user in one project, the signed-in user
//! must still be a member of that project, and only a `durable_object` conversation lives in the
//! Durable Object (a `postgres` one is served by the self-host SSE runtime). Another user's
//! conversation is indistinguishable from a missing one, so ids cannot be probed.
//!
//! The joined columns are exactly what the route puts in the owner headers the Durable Object
//! trusts (`x-fullrevenue-ai-{user,project,role,access,user-name,user-email,project-name}`); the
//! object is never asked to read the database itself.

use crate::db::Row;

use crate::Client;
use crate::models::QueryError;

/// One conversation plus its owner, membership and project fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationAccessRow {
    pub conversation_id: String,
    /// `ai_conversations.user_id`; the caller's id, since the query filters on it too.
    pub user_id: String,
    pub project_id: String,
    pub project_name: String,
    /// `projects.ai_access`: `read_write`, `read_only` or `disabled`.
    pub ai_access: String,
    /// The caller's role in the project: `admin`, `developer`, `viewer` or a custom role id.
    pub role: String,
    pub user_name: Option<String>,
    pub user_email: String,
}

fn access_row(row: &Row) -> ConversationAccessRow {
    ConversationAccessRow {
        conversation_id: row.get("conversation_id"),
        user_id: row.get("user_id"),
        project_id: row.get("project_id"),
        project_name: row.get("project_name"),
        ai_access: row.get("ai_access"),
        role: row.get("role"),
        user_name: row.get("user_name"),
        user_email: row.get("user_email"),
    }
}

/// The conversation if `user_id` owns it, is still a member of its project, and it runs in a
/// Durable Object; `None` otherwise (the route answers 404 "Conversation not found.").
pub async fn conversation_access(
    client: &Client,
    conversation_id: &str,
    user_id: &str,
) -> Result<Option<ConversationAccessRow>, QueryError> {
    let row = client
        .query_opt(
            "select c.id as conversation_id, c.user_id, c.project_id, \
                    p.name as project_name, p.ai_access, m.role, \
                    u.name as user_name, u.email as user_email \
             from ai_conversations c \
             join memberships m on m.project_id = c.project_id and m.user_id = c.user_id \
             join users u on u.id = c.user_id \
             join projects p on p.id = c.project_id \
             where c.id = $1 and c.user_id = $2 and c.runtime = 'durable_object' \
             limit 1",
            &[&conversation_id, &user_id],
        )
        .await?;
    Ok(row.as_ref().map(access_row))
}

// ---- Self-host conversations, transcript, streams, files, caps ---------------------------------
//
// The `/v2/projects/{id}/ai` routes on a self-hosted server keep everything in the database, like
// `apps/server/src/services/assistant/store.ts` and `limits.ts`. Conversations are listed in every
// edition; the transcript (`ai_messages`), the answer being written (`ai_streams` +
// `ai_stream_chunks`) and the uploaded files (`ai_files`) are the self-host runtime.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::db::Executor;
use crate::rate_limit::hit;

/// One `ai_conversations` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub project_id: String,
    pub user_id: String,
    pub title: String,
    /// `postgres` (self-host transcript) or `durable_object` (Cloud).
    pub runtime: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn conversation_row(row: &Row) -> Conversation {
    Conversation {
        id: row.get("id"),
        project_id: row.get("project_id"),
        user_id: row.get("user_id"),
        title: row.get("title"),
        runtime: row.get("runtime"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `createConversation`: a new row owned by `user_id`, titled `title` or "New conversation".
pub async fn create_conversation(
    client: &Client,
    id: &str,
    project_id: &str,
    user_id: &str,
    title: Option<&str>,
    runtime: &str,
    now: DateTime<Utc>,
) -> Result<Conversation, QueryError> {
    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("New conversation");
    let row = client
        .query_one(
            "insert into ai_conversations (id, project_id, user_id, title, runtime, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $6) \
             returning id, project_id, user_id, title, runtime, created_at, updated_at",
            &[&id, &project_id, &user_id, &title, &runtime, &now],
        )
        .await?;
    Ok(conversation_row(&row))
}

/// `listConversations`: this person's conversations in this project, newest first, optionally
/// filtered by a title search (`q` is matched case-insensitively, `%`/`_` escaped).
pub async fn list_conversations(
    client: &Client,
    project_id: &str,
    user_id: &str,
    q: Option<&str>,
    limit: i64,
) -> Result<Vec<Conversation>, QueryError> {
    let q = q.map(str::trim).filter(|q| !q.is_empty());
    let pattern = q.map(|q| format!("%{}%", escape_like(q)));
    let rows = client
        .query(
            "select id, project_id, user_id, title, runtime, created_at, updated_at \
             from ai_conversations \
             where project_id = $1 and user_id = $2 \
               and ($3::text is null or title ilike $3 escape '\\') \
             order by updated_at desc, id desc limit $4",
            &[&project_id, &user_id, &pattern, &limit],
        )
        .await?;
    Ok(rows.iter().map(conversation_row).collect())
}

/// `findConversation`: the row when this person owns it in this project; `None` answers 404 for
/// another member's conversation.
pub async fn find_conversation(
    client: &Client,
    id: &str,
    project_id: &str,
    user_id: &str,
) -> Result<Option<Conversation>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, user_id, title, runtime, created_at, updated_at \
             from ai_conversations \
             where id = $1 and project_id = $2 and user_id = $3 limit 1",
            &[&id, &project_id, &user_id],
        )
        .await?;
    Ok(row.as_ref().map(conversation_row))
}

/// `touchConversation`: moves `updated_at` (and the title, when one is given).
pub async fn touch_conversation(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
    title: Option<&str>,
) -> Result<(), QueryError> {
    match title {
        Some(title) => {
            client
                .execute(
                    "update ai_conversations set updated_at = $2, title = $3 where id = $1",
                    &[&id, &now, &title],
                )
                .await?;
        }
        None => {
            client
                .execute(
                    "update ai_conversations set updated_at = $2 where id = $1",
                    &[&id, &now],
                )
                .await?;
        }
    }
    Ok(())
}

/// `deleteConversation`: the transcript and streams cascade.
pub async fn delete_conversation(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from ai_conversations where id = $1", &[&id])
        .await?;
    Ok(())
}

/// `loadMessages`: the stored AI SDK messages, oldest first.
pub async fn load_messages(
    client: &Client,
    conversation_id: &str,
) -> Result<Vec<Value>, QueryError> {
    let rows = client
        .query(
            "select message from ai_messages where conversation_id = $1 order by position asc",
            &[&conversation_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("message")).collect())
}

/// `saveMessages`: upserts every message by `(conversation_id, id)` in order, then drops rows past
/// the transcript's end.
pub async fn save_messages(
    client: &Client,
    conversation_id: &str,
    messages: &[Value],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    for (position, message) in messages.iter().enumerate() {
        let id = message.get("id").and_then(Value::as_str).unwrap_or("");
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() || role.is_empty() {
            continue;
        }
        client
            .execute(
                "insert into ai_messages (conversation_id, id, position, role, message, created_at) \
                 values ($1, $2, $3, $4, $5, $6) \
                 on conflict (conversation_id, id) do update set \
                   position = excluded.position, role = excluded.role, message = excluded.message",
                &[
                    &conversation_id,
                    &id,
                    &(position as i32),
                    &role,
                    &message,
                    &now,
                ],
            )
            .await?;
    }
    client
        .execute(
            "delete from ai_messages where conversation_id = $1 and position >= $2",
            &[&conversation_id, &(messages.len() as i32)],
        )
        .await?;
    Ok(())
}

/// `startStream`: one answer at a time. `None` when the unique index
/// `ai_streams_one_running` already has a streaming row for this conversation.
pub async fn start_stream(
    client: &Client,
    id: &str,
    conversation_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "insert into ai_streams (id, conversation_id, status, created_at, updated_at) \
             values ($1, $2, 'streaming', $3, $3) \
             on conflict do nothing returning id",
            &[&id, &conversation_id, &now],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// `dropStream`: removes a stream that never started (a refused request).
pub async fn drop_stream(client: &Client, stream_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from ai_streams where id = $1", &[&stream_id])
        .await?;
    Ok(())
}

/// `appendChunks`: writes a flush of UI chunks starting at `from_seq`, and moves the stream's
/// `updated_at` so a stalled answer is detected.
pub async fn append_chunks(
    client: &Client,
    stream_id: &str,
    from_seq: i32,
    chunks: &[Value],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    for (index, chunk) in chunks.iter().enumerate() {
        let seq = from_seq + index as i32;
        client
            .execute(
                "insert into ai_stream_chunks (stream_id, seq, chunk) values ($1, $2, $3) \
                 on conflict do nothing",
                &[&stream_id, &seq, chunk],
            )
            .await?;
    }
    client
        .execute(
            "update ai_streams set updated_at = $2 where id = $1",
            &[&stream_id, &now],
        )
        .await?;
    Ok(())
}

/// `finishStream`: only a still-streaming row changes, so a late write cannot undo a Stop.
pub async fn finish_stream(
    client: &Client,
    stream_id: &str,
    status: &str,
    now: DateTime<Utc>,
    error: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update ai_streams set status = $3, updated_at = $2, error = $4 \
             where id = $1 and status = 'streaming'",
            &[&stream_id, &now, &status, &error],
        )
        .await?;
    Ok(())
}

/// One `ai_streams` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRow {
    pub id: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn stream_row(row: &Row) -> StreamRow {
    StreamRow {
        id: row.get("id"),
        status: row.get("status"),
        error: row.get("error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `activeStream`: the answer still being written, if any. A stream that has not moved for
/// [`STALE_STREAM_MS`] is marked `interrupted` and not returned.
pub async fn active_stream(
    client: &Client,
    conversation_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<StreamRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, status, error, created_at, updated_at from ai_streams \
             where conversation_id = $1 and status = 'streaming' \
             order by created_at desc limit 1",
            &[&conversation_id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let stream = stream_row(&row);
    if now.timestamp_millis() - stream.updated_at.timestamp_millis() > STALE_STREAM_MS {
        finish_stream(
            client,
            &stream.id,
            "interrupted",
            now,
            Some("The answer stopped before it finished (the server restarted or lost its connection)."),
        )
        .await?;
        return Ok(None);
    }
    Ok(Some(stream))
}

/// A stream with no new chunk for this long is treated as dead (the server restarted mid-answer).
pub const STALE_STREAM_MS: i64 = 60_000;

/// `streamStatus`: `streaming`, `done`, `error`, `stopped` or `interrupted`, or `None` when the
/// row is gone.
pub async fn stream_status(client: &Client, stream_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select status from ai_streams where id = $1 limit 1",
            &[&stream_id],
        )
        .await?;
    Ok(row.map(|row| row.get("status")))
}

/// `readChunks`: stored chunks after `after_seq`, at most 500.
pub async fn read_chunks(
    client: &Client,
    stream_id: &str,
    after_seq: i32,
) -> Result<Vec<(i32, Value)>, QueryError> {
    let rows = client
        .query(
            "select seq, chunk from ai_stream_chunks where stream_id = $1 and seq > $2 \
             order by seq asc limit 500",
            &[&stream_id, &after_seq],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get::<_, i32>("seq"), row.get("chunk")))
        .collect())
}

/// `lastStream`: the newest stream's end state, for the conversation view.
pub async fn last_stream(
    client: &Client,
    conversation_id: &str,
) -> Result<Option<(String, Option<String>)>, QueryError> {
    let row = client
        .query_opt(
            "select status, error from ai_streams where conversation_id = $1 \
             order by created_at desc limit 1",
            &[&conversation_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("status"), row.get("error"))))
}

/// One `ai_files` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiFile {
    pub id: String,
    pub project_id: String,
    pub user_id: String,
    pub name: String,
    pub media_type: String,
    pub size: i64,
    pub data_base64: String,
}

/// `POST /ai/files`: keeps an image or a `.storekit` file for the project's members.
#[allow(clippy::too_many_arguments)]
pub async fn insert_file(
    client: &Client,
    id: &str,
    project_id: &str,
    user_id: &str,
    name: &str,
    media_type: &str,
    size: usize,
    data_base64: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ai_files (id, project_id, user_id, name, media_type, size, data_base64, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &id,
                &project_id,
                &user_id,
                &name,
                &media_type,
                &(size as i32),
                &data_base64,
                &now,
            ],
        )
        .await?;
    Ok(())
}

/// One uploaded file of this project, or `None` (another project's file is a 404).
pub async fn find_file(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<AiFile>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, user_id, name, media_type, size, data_base64 from ai_files \
             where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| AiFile {
        id: row.get("id"),
        project_id: row.get("project_id"),
        user_id: row.get("user_id"),
        name: row.get("name"),
        media_type: row.get("media_type"),
        size: i64::from(row.get::<_, i32>("size")),
        data_base64: row.get("data_base64"),
    }))
}

/// `claimToolRun`: inserts the write's proof row; `false` when it already ran. A replayed approval
/// therefore never executes twice.
pub async fn claim_tool_run(
    client: &Client,
    conversation_id: &str,
    tool_call_id: &str,
    project_id: &str,
    tool_name: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "insert into ai_tool_runs (conversation_id, tool_call_id, project_id, tool_name, created_at) \
             values ($1, $2, $3, $4, $5) \
             on conflict (conversation_id, tool_call_id) do nothing returning tool_call_id",
            &[&conversation_id, &tool_call_id, &project_id, &tool_name, &now],
        )
        .await?;
    Ok(row.is_some())
}

/// One subject's usage today: turns and tokens (input + output).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageCount {
    pub turns: u64,
    pub tokens: u64,
}

/// The three counters one turn charges, as `usageToday` reports them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageToday {
    pub user: UsageCount,
    pub project: UsageCount,
    pub server: UsageCount,
}

fn usage_of(rows: &[Row], key: &str) -> UsageCount {
    rows.iter()
        .find(|row| row.get::<_, String>("key") == key)
        .map(|row| UsageCount {
            turns: u64::try_from(row.get::<_, i32>("turns")).unwrap_or(0),
            tokens: u64::try_from(
                row.get::<_, i64>("input_tokens") + row.get::<_, i64>("output_tokens"),
            )
            .unwrap_or(0),
        })
        .unwrap_or_default()
}

/// `usageToday`: this person's, the project's and the server's counters for `day`.
pub async fn usage_today(
    client: &Client,
    user_id: &str,
    project_id: &str,
    day: &str,
) -> Result<UsageToday, QueryError> {
    let keys: Vec<String> = vec![
        format!("user:{user_id}"),
        format!("project:{project_id}"),
        "server".to_owned(),
    ];
    let rows = client
        .query(
            "select key, turns, input_tokens, output_tokens from ai_usage \
             where day = $1 and key = any($2)",
            &[&day, &keys],
        )
        .await?;
    Ok(UsageToday {
        user: usage_of(&rows, &keys[0]),
        project: usage_of(&rows, &keys[1]),
        server: usage_of(&rows, &keys[2]),
    })
}

/// The caps `start_turn` checks, in the order `limits.ts` checks them (the strings are the same).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnCaps {
    pub user_per_minute: u64,
    pub user_turns_per_day: u64,
    pub user_tokens_per_day: u64,
    pub project_turns_per_day: u64,
    pub project_tokens_per_day: u64,
    pub server_turns_per_day: u64,
    pub server_tokens_per_day: u64,
}

/// Adds `turns`, `input_tokens` and `output_tokens` to the three rows for `day` in one statement
/// and returns the rows after the change.
async fn bump_usage(
    client: &Client,
    user_id: &str,
    project_id: &str,
    day: &str,
    turns: i32,
    input_tokens: i64,
    output_tokens: i64,
) -> Result<Vec<Row>, QueryError> {
    let keys: Vec<String> = vec![
        format!("user:{user_id}"),
        format!("project:{project_id}"),
        "server".to_owned(),
    ];
    Ok(client
        .query(
            // SQLite reads the array parameter as JSON text through `json_each` (`where true` keeps
            // `on conflict` from being parsed as part of the select).
            "insert into ai_usage (key, day, turns, input_tokens, output_tokens) \
                 select value, $2, $3, $4, $5 from json_each($1) where true \
                 on conflict (key, day) do update set \
                   turns = ai_usage.turns + excluded.turns, \
                   input_tokens = ai_usage.input_tokens + excluded.input_tokens, \
                   output_tokens = ai_usage.output_tokens + excluded.output_tokens \
                 returning key, turns, input_tokens, output_tokens",
            &[&keys, &day, &turns, &input_tokens, &output_tokens],
        )
        .await?)
}

/// `startTurn`: the per-minute limiter counts every attempt; the daily turn caps are taken
/// atomically and rolled back when any row went over. `Some(sentence)` is the refusal the chat
/// shows, `None` means the turn may run (and one turn is now counted on all three rows).
pub async fn start_turn(
    client: &Client,
    caps: &TurnCaps,
    user_id: &str,
    project_id: &str,
    day: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    if !hit(
        client,
        &format!("ai-turn:{user_id}"),
        i64::try_from(caps.user_per_minute).unwrap_or(i64::MAX),
        60_000,
        now,
    )
    .await?
    {
        return Ok(Some(format!(
            "You can ask {} questions a minute. Wait a moment and try again.",
            caps.user_per_minute
        )));
    }
    let usage = usage_today(client, user_id, project_id, day).await?;
    if usage.user.tokens >= caps.user_tokens_per_day {
        return Ok(Some(
            "You have used today's FullRevenue AI allowance. It resets at midnight UTC.".to_owned(),
        ));
    }
    if usage.project.tokens >= caps.project_tokens_per_day {
        return Ok(Some(
            "This project has used today's FullRevenue AI allowance. It resets at midnight UTC."
                .to_owned(),
        ));
    }
    if usage.server.tokens >= caps.server_tokens_per_day {
        return Ok(Some(
            "FullRevenue AI is busy today. Try again tomorrow.".to_owned(),
        ));
    }
    let rows = bump_usage(client, user_id, project_id, day, 1, 0, 0).await?;
    let user_turns = u64::try_from(
        rows.iter()
            .find(|row| row.get::<_, String>("key") == format!("user:{user_id}"))
            .map(|row| row.get::<_, i32>("turns"))
            .unwrap_or(0),
    )
    .unwrap_or(0);
    let project_turns = u64::try_from(
        rows.iter()
            .find(|row| row.get::<_, String>("key") == format!("project:{project_id}"))
            .map(|row| row.get::<_, i32>("turns"))
            .unwrap_or(0),
    )
    .unwrap_or(0);
    let server_turns = u64::try_from(
        rows.iter()
            .find(|row| row.get::<_, String>("key") == "server")
            .map(|row| row.get::<_, i32>("turns"))
            .unwrap_or(0),
    )
    .unwrap_or(0);
    let refused = if user_turns > caps.user_turns_per_day {
        Some(format!(
            "You have used today's {} questions. The limit resets at midnight UTC.",
            caps.user_turns_per_day
        ))
    } else if project_turns > caps.project_turns_per_day {
        Some(
            "This project has used today's FullRevenue AI allowance. It resets at midnight UTC."
                .to_owned(),
        )
    } else if server_turns > caps.server_turns_per_day {
        Some("FullRevenue AI is busy today. Try again tomorrow.".to_owned())
    } else {
        None
    };
    if refused.is_some() {
        bump_usage(client, user_id, project_id, day, -1, 0, 0).await?;
    }
    Ok(refused)
}

/// `addUsage`: adds this turn's tokens to the three rows (the turn itself was counted by
/// [`start_turn`]).
pub async fn add_usage(
    client: &Client,
    user_id: &str,
    project_id: &str,
    day: &str,
    input_tokens: u64,
    output_tokens: u64,
) -> Result<(), QueryError> {
    if input_tokens == 0 && output_tokens == 0 {
        return Ok(());
    }
    bump_usage(
        client,
        user_id,
        project_id,
        day,
        0,
        i64::try_from(input_tokens).unwrap_or(i64::MAX),
        i64::try_from(output_tokens).unwrap_or(i64::MAX),
    )
    .await?;
    Ok(())
}

/// `escapeLike`: backslash-escapes `%`, `_` and `\` so a search is a literal substring.
pub fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A source for the AI mentions picker: customers (prefix match) and offerings (substring).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRow {
    pub kind: &'static str,
    pub id: String,
    pub label: String,
    pub detail: String,
}

/// The customer suggestions (`customer_aliases.app_user_id`, prefix match, at most 5).
pub async fn mention_customers(
    client: &Client,
    project_id: &str,
    q: &str,
) -> Result<Vec<MentionRow>, QueryError> {
    let pattern = Some(format!("{}%", escape_like(q)));
    let rows = client
        .query(
            "select app_user_id from customer_aliases \
             where project_id = $1 and ($2::text is null or app_user_id ilike $2 escape '\\') \
             order by app_user_id asc limit 5",
            &[&project_id, &pattern],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let id: String = row.get("app_user_id");
            MentionRow {
                kind: "customer",
                label: id.clone(),
                id,
                detail: "Customer".to_owned(),
            }
        })
        .collect())
}

/// The offering suggestions (lookup key or display name, newest current first, at most 5).
pub async fn mention_offerings(
    client: &Client,
    project_id: &str,
    q: &str,
) -> Result<Vec<MentionRow>, QueryError> {
    let pattern = format!("%{}%", escape_like(q));
    let rows = client
        .query(
            "select id, lookup_key, display_name, is_current from offerings \
             where project_id = $1 and (lookup_key ilike $2 escape '\\' or display_name ilike $2 escape '\\') \
             order by is_current desc, lookup_key asc limit 5",
            &[&project_id, &pattern],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let lookup_key: String = row.get("lookup_key");
            let display_name: String = row.get("display_name");
            let current: bool = row.get("is_current");
            MentionRow {
                kind: "offering",
                id: row.get("id"),
                label: lookup_key,
                detail: format!(
                    "Offering · {display_name}{}",
                    if current { " · current" } else { "" }
                ),
            }
        })
        .collect())
}

/// The project's AI setting and this person's role, for `loadAssistantContext`.
pub async fn assistant_owner(
    client: &Client,
    project_id: &str,
    user_id: &str,
) -> Result<Option<OwnerRow>, QueryError> {
    let row = client
        .query_opt(
            "select m.role, u.email, u.name, p.name as project_name, p.ai_access \
             from memberships m \
             join users u on u.id = m.user_id \
             join projects p on p.id = m.project_id \
             where m.user_id = $1 and m.project_id = $2 limit 1",
            &[&user_id, &project_id],
        )
        .await?;
    Ok(row.map(|row| OwnerRow {
        role: row.get("role"),
        email: row.get("email"),
        name: row.get("name"),
        project_name: row.get("project_name"),
        ai_access: row.get("ai_access"),
    }))
}

/// The role, person and project fields one turn's instructions need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerRow {
    pub role: String,
    pub email: String,
    pub name: Option<String>,
    pub project_name: String,
    pub ai_access: String,
}

/// `projects.ai_access` for the status and settings route.
pub async fn project_ai_access(
    client: &Client,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select ai_access from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| row.get("ai_access")))
}

/// `POST /ai/settings`: sets `projects.ai_access`.
pub async fn set_project_ai_access(
    client: &Client,
    project_id: &str,
    access: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update projects set ai_access = $2 where id = $1",
            &[&project_id, &access],
        )
        .await?;
    Ok(())
}

/// `(name, email)` for the status route's greeting.
pub async fn user_profile(
    client: &Client,
    user_id: &str,
) -> Result<Option<(Option<String>, String)>, QueryError> {
    let row = client
        .query_opt(
            "select name, email from users where id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("name"), row.get("email"))))
}
