//! Archive jobs: import tokens, full exports and project moves.
//!
//! Sources, ported literally: `apps/server/src/services/archive/{import,export,server-move}.ts`
//! and the `project_imports`, `project_exports`, `project_moves` tables of
//! `packages/db/src/schema.ts`. Rows keep the database shape (`jsonb` as [`Value`], `timestamptz`
//! as [`DateTime<Utc>`]); the wire documents and the archive itself stay in `fr-api`.
//!
//! The functions here only read and write rows. The export's table pages, files and manifest are
//! built by `fr-api::exports` over [`crate::archive_rows`], and the passphrase key is sealed by
//! `fr-secrets` in the route, exactly like `services/secrets.ts` in the TypeScript.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::{QueryError, sha256_hex};

use crate::db::Executor;
use crate::db::Row;
/// One row of `project_imports`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportRow {
    pub id: String,
    pub user_id: String,
    pub token_hash: String,
    pub status: String,
    pub project_id: Option<String>,
    pub source_url: Option<String>,
    pub manifest: Option<Value>,
    pub files_done: Value,
    pub secret_key: Option<String>,
    pub report: Value,
    pub verify: Option<Value>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

fn import_from_row(row: &Row) -> ImportRow {
    ImportRow {
        id: row.get("id"),
        user_id: row.get("user_id"),
        token_hash: row.get("token_hash"),
        status: row.get("status"),
        project_id: row.get("project_id"),
        source_url: row.get("source_url"),
        manifest: row.get("manifest"),
        files_done: row
            .get::<_, Option<Value>>("files_done")
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        secret_key: row.get("secret_key"),
        report: row
            .get::<_, Option<Value>>("report")
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        verify: row.get("verify"),
        expires_at: row.get("expires_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        finished_at: row.get("finished_at"),
    }
}

/// The 24 hours an unused import token lasts (`createImportToken`).
pub const IMPORT_TOKEN_TTL_HOURS: i64 = 24;

/// `createImportToken`: inserts the row; the caller generated the id and the plaintext token.
pub async fn create_import_token(
    client: &Client,
    id: &str,
    user_id: &str,
    token_hash: &str,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let expires_at = now + Duration::hours(IMPORT_TOKEN_TTL_HOURS);
    let row = client
        .query_one(
            "insert into project_imports (id, user_id, token_hash, status, expires_at, created_at, updated_at) \
             values ($1, $2, $3, 'open', $4, $5, $5) returning *",
            &[&id, &user_id, &token_hash, &expires_at, &now],
        )
        .await?;
    Ok(import_from_row(&row))
}

/// `GET /v2/imports`: this user's imports, newest first, one page of at most 20.
pub async fn imports_for_user(
    client: &Client,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<ImportRow>, QueryError> {
    let rows = client
        .query(
            "select * from project_imports where user_id = $1 order by created_at desc",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(import_from_row)
        .filter(|row| row.status != "open" || row.expires_at > now)
        .take(20)
        .collect())
}

/// The import a session may open by id: only its owner's.
pub async fn import_by_id_for_user(
    client: &Client,
    id: &str,
    user_id: &str,
) -> Result<Option<ImportRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_imports where id = $1 and user_id = $2 limit 1",
            &[&id, &user_id],
        )
        .await?;
    Ok(row.as_ref().map(import_from_row))
}

/// The first manifest a token accepts (`beginImport`): the row becomes `importing` with the
/// manifest, the project id and — when the archive carries secrets — the sealed passphrase key.
pub async fn start_import(
    client: &Client,
    import_id: &str,
    project_id: &str,
    manifest: &Value,
    source_url: Option<&str>,
    secret_key: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let row = client
        .query_one(
            "update project_imports set status = 'importing', project_id = $2, manifest = $3, \
             source_url = $4, secret_key = $5, files_done = '{}'::jsonb, verify = null, \
             report = '{}'::jsonb, updated_at = $6, finished_at = null where id = $1 returning *",
            &[
                &import_id,
                &project_id,
                &manifest,
                &source_url,
                &secret_key,
                &now,
            ],
        )
        .await?;
    Ok(import_from_row(&row))
}

/// `importForToken`: `fri_` + 64 lowercase hex characters, looked up by SHA-256.
///
/// An unfinished import keeps working past the token's day (a big copy, a resumed move); a fresh
/// token expires. A cancelled token is refused.
pub async fn import_for_token(
    client: &Client,
    token: &str,
    now: DateTime<Utc>,
) -> Result<Option<ImportRow>, QueryError> {
    if !is_import_token(token) {
        return Ok(None);
    }
    let row = client
        .query_opt(
            "select * from project_imports where token_hash = $1 limit 1",
            &[&sha256_hex(token)],
        )
        .await?;
    Ok(row.as_ref().map(import_from_row).filter(|row| {
        row.status != "cancelled" && !(row.status == "open" && row.expires_at <= now)
    }))
}

/// `^fri_[0-9a-f]{64}$`.
pub fn is_import_token(token: &str) -> bool {
    token.len() == 68
        && token.starts_with("fri_")
        && token[4..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `users.email_verified_at`, for `needsVerification` on Cloud.
pub async fn user_email_verified_at(
    client: &Client,
    user_id: &str,
) -> Result<Option<DateTime<Utc>>, QueryError> {
    let row = client
        .query_opt(
            "select email_verified_at from users where id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get("email_verified_at")))
}

/// One row of `project_exports`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectExportRow {
    pub id: String,
    pub project_id: String,
    pub status: String,
    pub purpose: String,
    pub include_secrets: bool,
    pub secret_key: Option<String>,
    pub secret_salt: Option<String>,
    pub storage: String,
    pub tables: Value,
    pub progress: Option<Value>,
    pub manifest: Option<Value>,
    pub rows: i32,
    pub bytes: i64,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub error: Option<String>,
    pub requested_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

fn export_from_row(row: &Row) -> ProjectExportRow {
    ProjectExportRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        status: row.get("status"),
        purpose: row.get("purpose"),
        include_secrets: row.get("include_secrets"),
        secret_key: row.get("secret_key"),
        secret_salt: row.get("secret_salt"),
        storage: row.get("storage"),
        tables: row
            .get::<_, Option<Value>>("tables")
            .unwrap_or_else(|| Value::Array(Vec::new())),
        progress: row.get("progress"),
        manifest: row.get("manifest"),
        rows: row.get("rows"),
        bytes: row.get("bytes"),
        attempts: row.get("attempts"),
        next_attempt_at: row.get("next_attempt_at"),
        error: row.get("error"),
        requested_by: row.get("requested_by"),
        created_at: row.get("created_at"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
        expires_at: row.get("expires_at"),
    }
}

/// An order to create a full export (`createExport`).
#[derive(Debug, Clone)]
pub struct NewExport<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub purpose: &'a str,
    pub include_secrets: bool,
    pub secret_key: Option<&'a str>,
    pub secret_salt: Option<&'a str>,
    pub storage: &'a str,
    /// The initial `manifest.source` value.
    pub manifest: &'a Value,
    pub requested_by: Option<&'a str>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// The seven days an archive is kept (`ARCHIVE_TTL_MS`).
pub const EXPORT_TTL_DAYS: i64 = 7;

/// `createExport`'s insert. The caller has already looked for an open export it can hand back.
pub async fn insert_export(
    client: &Client,
    export: &NewExport<'_>,
) -> Result<ProjectExportRow, QueryError> {
    let row = client
        .query_one(
            "insert into project_exports \
             (id, project_id, status, purpose, include_secrets, secret_key, secret_salt, storage, tables, manifest, \
              next_attempt_at, requested_by, created_at, expires_at) \
             values ($1, $2, 'queued', $3, $4, $5, $6, $7, '[]'::jsonb, $8, $9, $10, $9, $11) returning *",
            &[
                &export.id,
                &export.project_id,
                &export.purpose,
                &export.include_secrets,
                &export.secret_key,
                &export.secret_salt,
                &export.storage,
                &export.manifest,
                &export.created_at,
                &export.requested_by,
                &export.expires_at,
            ],
        )
        .await?;
    Ok(export_from_row(&row))
}

/// The queued or running export of this project and purpose, as `createExport` answers a second
/// request (never when a passphrase was sent: the running one may use another passphrase).
pub async fn open_export(
    client: &Client,
    project_id: &str,
    purpose: &str,
) -> Result<Option<ProjectExportRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_exports where project_id = $1 and purpose = $2 \
             and status in ('queued', 'running') limit 1",
            &[&project_id, &purpose],
        )
        .await?;
    Ok(row.as_ref().map(export_from_row))
}

pub async fn export_by_id(
    client: &Client,
    project_id: &str,
    export_id: &str,
) -> Result<Option<ProjectExportRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_exports where id = $1 and project_id = $2 limit 1",
            &[&export_id, &project_id],
        )
        .await?;
    Ok(row.as_ref().map(export_from_row))
}

/// An export by id alone: the public download's signed token is its only auth.
pub async fn export_by_id_any(
    client: &Client,
    export_id: &str,
) -> Result<Option<ProjectExportRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_exports where id = $1 limit 1",
            &[&export_id],
        )
        .await?;
    Ok(row.as_ref().map(export_from_row))
}

/// `latestExports`: downloads and moves only, newest first.
pub async fn latest_exports(
    client: &Client,
    project_id: &str,
    limit: i64,
) -> Result<Vec<ProjectExportRow>, QueryError> {
    let rows = client
        .query(
            "select * from project_exports where project_id = $1 and purpose in ('download', 'move') \
             order by created_at desc limit $2",
            &[&project_id, &limit],
        )
        .await?;
    Ok(rows.iter().map(export_from_row).collect())
}

/// Claims an export for one bounded slice, with a two-minute lease. Returns the row unchanged when
/// another request holds the lease or the export is not queued/running.
pub async fn claim_export(
    client: &Client,
    export_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<ProjectExportRow>, QueryError> {
    let Some(current) = client
        .query_opt(
            "select * from project_exports where id = $1 limit 1",
            &[&export_id],
        )
        .await?
        .as_ref()
        .map(export_from_row)
    else {
        return Ok(None);
    };
    if current.status != "queued" && current.status != "running" {
        return Ok(Some(current));
    }
    let row = client
        .query_opt(
            "update project_exports set status = 'running', started_at = coalesce(started_at, $3), \
             next_attempt_at = $4, error = null, attempts = attempts + $5 \
             where id = $1 and status = $2 and next_attempt_at <= $3 returning *",
            &[
                &export_id,
                &current.status,
                &now,
                &(now + Duration::minutes(2)),
                &i32::from(current.status == "running"),
            ],
        )
        .await?;
    Ok(Some(row.as_ref().map(export_from_row).unwrap_or(current)))
}

/// Saves the state after a bounded slice: queued again (more work) or still running.
pub async fn save_export_progress(
    client: &Client,
    export_id: &str,
    status: &str,
    tables: &Value,
    progress: Option<&Value>,
    next_attempt_at: DateTime<Utc>,
    error: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update project_exports set status = $2, tables = $3, progress = $4, \
             next_attempt_at = $5, error = $6 where id = $1",
            &[
                &export_id,
                &status,
                &tables,
                &progress,
                &next_attempt_at,
                &error,
            ],
        )
        .await?;
    Ok(())
}

/// Marks an export succeeded and stores its final manifest, rows and byte size.
pub async fn finish_export(
    client: &Client,
    export_id: &str,
    tables: &Value,
    manifest: &Value,
    rows: i32,
    bytes: i64,
    now: DateTime<Utc>,
) -> Result<ProjectExportRow, QueryError> {
    let row = client
        .query_one(
            "update project_exports set status = 'succeeded', progress = null, tables = $2, \
             manifest = $3, rows = $4, bytes = $5, secret_key = null, finished_at = $6, \
             next_attempt_at = $6, error = null where id = $1 returning *",
            &[&export_id, &tables, &manifest, &rows, &bytes, &now],
        )
        .await?;
    Ok(export_from_row(&row))
}

pub async fn fail_export(
    client: &Client,
    export_id: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<ProjectExportRow, QueryError> {
    let row = client
        .query_one(
            "update project_exports set status = 'failed', error = $2, finished_at = $3, \
             secret_key = null where id = $1 returning *",
            &[&export_id, &message, &now],
        )
        .await?;
    Ok(export_from_row(&row))
}

pub async fn mark_export_expired(client: &Client, export_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update project_exports set status = 'expired', secret_key = null where id = $1",
            &[&export_id],
        )
        .await?;
    Ok(())
}

/// The downloadable exports whose seven days have passed and whose files are still there, as
/// `(export_id, project_id)`. `purpose = "verify"` jobs write no files and are skipped.
pub async fn expired_export_prefixes(
    client: &Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select id, project_id from project_exports \
             where status in ('succeeded', 'failed') and purpose <> 'verify' \
               and expires_at is not null and expires_at <= $1 \
             order by expires_at asc limit $2",
            &[&now, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("project_id")))
        .collect())
}

/// The running moves a tick may advance, oldest update first (`processServerMoves`).
pub async fn due_moves(
    client: &Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select id from project_moves \
             where status = 'running' and (lease_until is null or lease_until <= $1) \
             order by updated_at asc limit $2",
            &[&now, &limit],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("id")).collect())
}

/// The projects whose move state is set, for the request gate. Kept here so the gate and the move
/// routes read the same columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMoveStateRow {
    pub project_id: String,
    pub move_state: Option<String>,
    pub moved_to_url: Option<String>,
    pub moved_in_at: Option<DateTime<Utc>>,
    pub moved_in_from: Option<String>,
    pub move_updated_at: Option<DateTime<Utc>>,
}

pub async fn project_move_state(
    client: &Client,
    project_id: &str,
) -> Result<Option<ProjectMoveStateRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, move_state, moved_to_url, moved_in_at, moved_in_from, move_updated_at \
             from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| ProjectMoveStateRow {
        project_id: row.get("id"),
        move_state: row.get("move_state"),
        moved_to_url: row.get("moved_to_url"),
        moved_in_at: row.get("moved_in_at"),
        moved_in_from: row.get("moved_in_from"),
        move_updated_at: row.get("move_updated_at"),
    }))
}

/// One row of `project_moves`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectMoveRow {
    pub id: String,
    pub project_id: String,
    pub target_url: String,
    pub secrets: String,
    pub status: String,
    pub state: Value,
    pub error: Option<String>,
    pub lease_until: Option<DateTime<Utc>>,
    pub requested_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn move_from_row(row: &Row) -> ProjectMoveRow {
    ProjectMoveRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        target_url: row.get("target_url"),
        secrets: row.get("secrets"),
        status: row.get("status"),
        state: row
            .get::<_, Option<Value>>("state")
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
        error: row.get("error"),
        lease_until: row.get("lease_until"),
        requested_by: row.get("requested_by"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// The project's latest move. Among equal timestamps the non-cancelled one is newer, exactly as
/// `latestMove` orders them.
pub async fn latest_move(
    client: &Client,
    project_id: &str,
) -> Result<Option<ProjectMoveRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_moves where project_id = $1 \
             order by created_at desc, (status = 'cancelled') limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.as_ref().map(move_from_row))
}

pub async fn move_by_id(
    client: &Client,
    move_id: &str,
) -> Result<Option<ProjectMoveRow>, QueryError> {
    let row = client
        .query_opt(
            "select * from project_moves where id = $1 limit 1",
            &[&move_id],
        )
        .await?;
    Ok(row.as_ref().map(move_from_row))
}

/// `startServerMove`: a new row, and the earlier running/ready/copied moves cancelled.
#[allow(clippy::too_many_arguments)]
pub async fn create_move(
    client: &Client,
    id: &str,
    project_id: &str,
    target_url: &str,
    secrets: &str,
    status: &str,
    state: &Value,
    requested_by: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ProjectMoveRow, QueryError> {
    client
        .execute(
            "update project_moves set status = 'cancelled', updated_at = $2 \
             where project_id = $1 and status in ('running', 'ready', 'copied')",
            &[&project_id, &now],
        )
        .await?;
    let row = client
        .query_one(
            "insert into project_moves \
             (id, project_id, target_url, secrets, status, state, requested_by, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $8) returning *",
            &[
                &id,
                &project_id,
                &target_url,
                &secrets,
                &status,
                &state,
                &requested_by,
                &now,
            ],
        )
        .await?;
    Ok(move_from_row(&row))
}

/// Saves a move's status and state after a step (the execution loop calls this; the first slice
/// only uses it for the status-only controls).
pub async fn save_move(
    client: &Client,
    move_id: &str,
    status: &str,
    state: &Value,
    error: Option<&str>,
    now: DateTime<Utc>,
) -> Result<ProjectMoveRow, QueryError> {
    let row = client
        .query_one(
            "update project_moves set status = $2, state = $3, error = $4, updated_at = $5, \
             lease_until = null where id = $1 returning *",
            &[&move_id, &status, &state, &error, &now],
        )
        .await?;
    Ok(move_from_row(&row))
}

/// `setMoveState` when the URL is given (or explicitly cleared): the project's move state and the
/// URL a forwarded project sends traffic to.
pub async fn set_project_move_state(
    client: &Client,
    project_id: &str,
    state: Option<&str>,
    now: DateTime<Utc>,
    url: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update projects set move_state = $2, move_updated_at = $3, moved_to_url = $4 \
             where id = $1",
            &[&project_id, &state, &now, &url],
        )
        .await?;
    Ok(())
}

/// `setMoveState(db, id, state, now)` without a URL: keeps `moved_to_url` (the pause path).
pub async fn set_project_move_state_keep_url(
    client: &Client,
    project_id: &str,
    state: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update projects set move_state = $2, move_updated_at = $3 where id = $1",
            &[&project_id, &state, &now],
        )
        .await?;
    Ok(())
}

/// Cancels the moves that could still be resumed (`cancel`).
pub async fn cancel_open_moves(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update project_moves set status = 'cancelled', updated_at = $2 \
             where project_id = $1 and status in ('running', 'ready', 'copied')",
            &[&project_id, &now],
        )
        .await?;
    Ok(())
}

/// Marks one archive file applied: the digest is merged into `files_done` atomically, and the
/// skipped rows (when any) into `report.skipped_files`.
///
/// The JSON merge is `json_patch` (the TypeScript's Postgres uses `jsonb` `||`): SQLite's `||` is
/// string concatenation, which would leave invalid JSON in the column.
pub async fn merge_import_file(
    client: &Client,
    import_id: &str,
    name: &str,
    digest: &str,
    skipped: Option<&Value>,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let files = serde_json::json!({ name: digest });
    // `None` must bind SQL `NULL` (a `jsonb`/JSON `null` is a value, and the `case` would take the
    // merge branch), so the option itself is the parameter.
    let row = client
        .query_one(MERGE_IMPORT_FILE_SQL, &[&import_id, &files, &now, &skipped])
        .await?;
    Ok(import_from_row(&row))
}

const MERGE_IMPORT_FILE_SQL: &str = "update project_imports set files_done = json_patch(files_done, $2), updated_at = $3, \
     report = case when $4 is null then report else \
       json_set(report, '$.skipped_files', \
         json_patch(coalesce(json_extract(report, '$.skipped_files'), '{}'), $4)) end \
     where id = $1 returning *";

/// Replaces the import's report (members, then the final report at finish).
pub async fn set_import_report(
    client: &Client,
    import_id: &str,
    report: &Value,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let row = client
        .query_one(
            "update project_imports set report = $2, updated_at = $3 where id = $1 returning *",
            &[&import_id, &report, &now],
        )
        .await?;
    Ok(import_from_row(&row))
}

/// Stores the verification job and its result (`verify_{export_id,manifest_export,ok,at}`).
pub async fn set_import_verify(
    client: &Client,
    import_id: &str,
    verify: &Value,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let row = client
        .query_one(
            "update project_imports set verify = $2, updated_at = $3 where id = $1 returning *",
            &[&import_id, &verify, &now],
        )
        .await?;
    Ok(import_from_row(&row))
}

/// `finishImport`: the project is live and the import is finished.
pub async fn finish_import(
    client: &Client,
    import_id: &str,
    report: &Value,
    now: DateTime<Utc>,
) -> Result<ImportRow, QueryError> {
    let row = client
        .query_one(
            "update project_imports set status = 'finished', secret_key = null, finished_at = $2, \
             updated_at = $2, report = $3 where id = $1 returning *",
            &[&import_id, &now, &report],
        )
        .await?;
    Ok(import_from_row(&row))
}

/// One webhook still waiting for a signing secret after an import without secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptySecretWebhook {
    pub id: String,
    pub name: String,
    pub url: String,
}

pub async fn webhooks_with_empty_secret(
    client: &Client,
    project_id: &str,
) -> Result<Vec<EmptySecretWebhook>, QueryError> {
    let rows = client
        .query(
            "select id, name, url from webhooks where project_id = $1 and signing_secret = ''",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| EmptySecretWebhook {
            id: row.get("id"),
            name: row.get("name"),
            url: row.get("url"),
        })
        .collect())
}

pub async fn set_webhook_secret(
    client: &Client,
    webhook_id: &str,
    secret: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update webhooks set signing_secret = $2 where id = $1",
            &[&webhook_id, &secret],
        )
        .await?;
    Ok(())
}

/// The app columns `finishImport` reads to list missing store credentials.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishAppRow {
    pub id: String,
    pub name: String,
    pub app_type: String,
    pub credentials: Value,
    pub secrets: Option<String>,
}

pub async fn apps_for_finish(
    client: &Client,
    project_id: &str,
) -> Result<Vec<FinishAppRow>, QueryError> {
    let rows = client
        .query(
            "select id, name, type, credentials, secrets from apps where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| FinishAppRow {
            id: row.get("id"),
            name: row.get("name"),
            app_type: row.get("type"),
            credentials: row
                .get::<_, Option<Value>>("credentials")
                .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
            secrets: row.get("secrets"),
        })
        .collect())
}

/// The custom domains a new server has to verify again.
pub async fn custom_domains_for_finish(
    client: &Client,
    project_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select custom_domain from web_domains where project_id = $1 and custom_domain is not null \
             union all \
             select custom_domain from verified_pages where project_id = $1 and custom_domain is not null",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| row.get::<_, String>("custom_domain"))
        .collect())
}

/// Puts an imported project live on this server (`finishImport`).
pub async fn set_project_live(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update projects set move_state = null, move_updated_at = $2 where id = $1",
            &[&project_id, &now],
        )
        .await?;
    Ok(())
}

/// `users.email`, for the import's owner (members.json never adds them back).
pub async fn user_email(client: &Client, user_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt("select email from users where id = $1 limit 1", &[&user_id])
        .await?;
    Ok(row.map(|row| row.get("email")))
}

/// Claims a running move for one bounded slice (60 s lease).
pub async fn claim_move(
    client: &Client,
    move_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<ProjectMoveRow>, QueryError> {
    let claimed = client
        .query_opt(
            "update project_moves set lease_until = $2, updated_at = $3 \
             where id = $1 and status = 'running' \
               and (lease_until is null or lease_until <= $3) returning *",
            &[&move_id, &(now + Duration::minutes(1)), &now],
        )
        .await?;
    if let Some(row) = claimed {
        return Ok(Some(move_from_row(&row)));
    }
    let row = client
        .query_opt(
            "select * from project_moves where id = $1 limit 1",
            &[&move_id],
        )
        .await?;
    Ok(row.as_ref().map(move_from_row))
}

/// Saves the state after one move step, keeping the claim's lease.
pub async fn save_move_state(
    client: &Client,
    move_id: &str,
    state: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update project_moves set state = $2, updated_at = $3 where id = $1",
            &[&move_id, &state, &now],
        )
        .await?;
    Ok(())
}
