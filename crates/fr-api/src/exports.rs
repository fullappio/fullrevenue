//! Full project exports: the job, its bounded slices, the archive files and the signed download.
//!
//! Sources, ported literally: `apps/server/src/routes/v2/moves.ts` (the export routes),
//! `apps/server/src/routes/imports.ts` (the public download) and
//! `apps/server/src/services/archive/export.ts` (`createExport`, `advanceExport`, `exportTar`,
//! `latestExports`, the download token).
//!
//! A job reads every archive table (`fr-importer`'s 71) in primary-key order and writes gzip JSON
//! Lines parts of at most 5,000 rows or 8 MiB, plus a `secrets/<table>/0001.json.enc` per part when
//! the owner gave a passphrase. Each `advance` call does a bounded slice and saves where it
//! stopped, so a Worker never runs out of CPU. Files live in `archive_blobs` (the database
//! fallback) under `exports/<project>/<export id>/`; an R2/S3 store is a later deployment adapter.
//!
//! Files in the archive are exactly `fr-importer`'s: the manifest and checksums are verified by
//! `ArchiveReader::verify` in the tests, and a `fullrevenue-cli move` on the TS side can read them.

use std::collections::BTreeMap;
use std::time::Instant;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use fr_db::archive::{ArchiveBlobs, DbArchiveStore};
use fr_importer::{
    ARCHIVE_FORMAT, ARCHIVE_SCHEMA, ARCHIVE_TABLES, ARCHIVE_VERSION, ArchiveFileEntry,
    ArchiveTable, PART_BYTES, PART_ROWS, SecretFile, ZERO_SUM, add_rows, encrypt_json, gzip,
    lines_to_bytes, new_kdf, passphrase_key, sha256_hex, split_secrets,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::AppState;
use crate::imports::ImportApiError;
use crate::v2::{
    Principal, V2Error, authorize_principal, database, not_found, project_base, read_json,
    request_now, zod_issue, zod_type,
};

/// The archive store one request reads and writes: the deployment's R2 bucket, S3 bucket or folder
/// when [`AppState::with_archive_store`] injected one, else the `archive_blobs` table fallback.
/// One store, one writer: an export's files all land in the same place, whichever it is.
pub(crate) enum ArchiveStoreRef<'a> {
    Shared(&'a dyn ArchiveBlobs),
    Db(DbArchiveStore<'a>),
}

/// The store for this request, from the injected bucket or the database fallback.
pub(crate) fn archive_store<'a>(
    state: &'a AppState,
    client: &'a fr_db::Client,
) -> ArchiveStoreRef<'a> {
    match state.blob_store() {
        Some(store) => ArchiveStoreRef::Shared(store.as_ref()),
        None => ArchiveStoreRef::Db(DbArchiveStore::new(client)),
    }
}

impl ArchiveStoreRef<'_> {
    pub(crate) async fn put(
        &self,
        key: &str,
        bytes: &[u8],
    ) -> Result<(), fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.put(key, bytes).await,
            Self::Db(store) => store.put(key, bytes).await,
        }
    }

    pub(crate) async fn get(
        &self,
        key: &str,
    ) -> Result<Option<Vec<u8>>, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.get(key).await,
            Self::Db(store) => store.get(key).await,
        }
    }

    /// Bytes `start..end` of one file, when a caller streams a large archive without loading it.
    /// The bucket and disk answer a real range request; the database slices the bytes it read.
    #[allow(dead_code)]
    pub(crate) async fn get_range(
        &self,
        key: &str,
        start: u64,
        end: u64,
    ) -> Result<Option<Vec<u8>>, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.get_range(key, start, end).await,
            Self::Db(store) => store.get_range(key, start, end).await,
        }
    }

    pub(crate) async fn delete_prefix(
        &self,
        prefix: &str,
    ) -> Result<u64, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.delete_prefix(prefix).await,
            Self::Db(store) => store.delete_prefix(prefix).await,
        }
    }

    /// A pre-signed URL when the store is a bucket that signs one, else `None` (the caller streams
    /// the bytes through this server).
    pub(crate) async fn signed_url(
        &self,
        key: &str,
        expires_seconds: u64,
    ) -> Result<Option<String>, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.signed_url(key, expires_seconds).await,
            Self::Db(_) => Ok(None),
        }
    }
}

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/exports",
            get(list_exports).post(create_export),
        )
        .route("/v2/projects/{project_id}/export", get(latest_export))
        .route(
            "/v2/projects/{project_id}/exports/{export_id}",
            get(read_export).delete(delete_export),
        )
        .route(
            "/v2/projects/{project_id}/exports/{export_id}/actions/advance",
            post(advance_export),
        )
        .route(
            "/v2/projects/{project_id}/exports/{export_id}/files/{*name}",
            get(read_file),
        )
        // The public download, mounted outside `/v2/projects` because its signed token is its only
        // auth (`GET /v2/exports/download/{token}` in `routes/imports.ts`).
        .route("/v2/exports/download/{token}", get(download))
        // Scheduled data exports (`routes/v2/data-exports.ts` and
        // `routes/data-export-download.ts`), the feature the dashboard's Integrations → Exports page
        // uses. This module used to alias it to the archive export above.
        .merge(crate::v2::data_exports::routes())
}

const WRITE_SCOPE: &str = "project_configuration:projects:read_write";

/// `adminOnly`: a dashboard caller must be a project Admin; a secret key needs the write scope.
fn admin_only(principal: &Principal) -> Result<(), V2Error> {
    if let Principal::User { role, .. } = principal
        && role != "admin"
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Only project Admins can export or move a project.",
        ));
    }
    Ok(())
}

async fn database_for(state: &AppState) -> Result<fr_db::Client, V2Error> {
    database(state).await
}

/// `POST /v2/projects/{id}/exports`.
async fn create_export(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: axum::body::Bytes,
) -> Response {
    match create_export_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(row) => (
            StatusCode::ACCEPTED,
            Json(export_shape(&state, &row, &headers, &uri)),
        )
            .into_response(),
        Err(error) => error.into_response(),
    }
}

/// The zod `CreateExport` object, `.strict()`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CreateExport {
    purpose: String,
    include_secrets: bool,
    passphrase: Option<String>,
}

fn parse_create_export(body: &[u8]) -> Result<CreateExport, V2Error> {
    let value = read_json(body)?;
    let object = match value {
        Value::Object(object) => object,
        other => {
            return Err(V2Error::new(
                StatusCode::BAD_REQUEST,
                "parameter_error",
                format!("Expected object, received {}", zod_type(&other)),
            ));
        }
    };
    let unknown: Vec<&str> = object
        .keys()
        .filter(|key| !["purpose", "include_secrets", "passphrase"].contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        let listed = unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(V2Error::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            format!("Unrecognized key(s) in object: {listed}"),
        ));
    }
    let purpose = match object.get("purpose") {
        None => "download".to_owned(),
        Some(Value::String(text)) if text == "download" || text == "move" => text.clone(),
        Some(Value::String(text)) => {
            return Err(zod_issue(
                "purpose",
                format!("Invalid enum value. Expected 'download' | 'move', received '{text}'"),
            ));
        }
        Some(other) => {
            return Err(zod_issue(
                "purpose",
                format!("Expected 'download' | 'move', received {}", zod_type(other)),
            ));
        }
    };
    let include_secrets = match object.get("include_secrets") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(other) => {
            return Err(zod_issue(
                "include_secrets",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    let passphrase = match object.get("passphrase") {
        None => None,
        Some(Value::String(text)) => {
            let length = crate::v2::utf16_len(text);
            if length < 12 {
                return Err(zod_issue(
                    "passphrase",
                    "The export passphrase needs at least 12 characters.",
                ));
            }
            if length > 200 {
                return Err(zod_issue(
                    "passphrase",
                    "String must contain at most 200 character(s)",
                ));
            }
            Some(text.clone())
        }
        Some(other) => {
            return Err(zod_issue(
                "passphrase",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    Ok(CreateExport {
        purpose,
        include_secrets,
        passphrase,
    })
}

async fn create_export_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<fr_db::imports::ProjectExportRow, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let input = parse_create_export(body)?;
    if input.include_secrets && input.passphrase.is_none() {
        return Err(V2Error::param(
            "include_secrets needs a passphrase: the secrets are encrypted with it.",
            "passphrase",
        ));
    }
    let now = request_now(state);
    // A second request without a passphrase returns the plain export already running. With one it
    // never does: the running export may be encrypted with another passphrase.
    if let Some(open) = fr_db::imports::open_export(&client, project_id, &input.purpose).await?
        && input.purpose != "verify"
        && input.passphrase.is_none()
        && !open.include_secrets
    {
        return Ok(open);
    }
    create_export_job(
        state,
        &client,
        project_id,
        &input.purpose,
        input.passphrase.as_deref(),
        Some(&requested_by(&principal)),
        &api_origin(state, headers, uri),
        now,
    )
    .await
}

/// Creates a full export row (`createExport`), including the sealed passphrase key. Callers own
/// the open-export dedupe and the authorization.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_export_job(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    purpose: &str,
    passphrase: Option<&str>,
    requested_by: Option<&str>,
    source_url: &str,
    now: DateTime<Utc>,
) -> Result<fr_db::imports::ProjectExportRow, V2Error> {
    let random = crate::apps::random_bytes()?;
    let id = format!("exp_{}", base36(&random, 16));
    let (secret_key, secret_salt) = match passphrase {
        None => (None, None),
        Some(passphrase) => {
            let kdf = new_kdf().map_err(V2Error::internal)?;
            let raw = passphrase_key(passphrase, &kdf).map_err(V2Error::internal)?;
            let mut map = fr_secrets::SecretMap::new();
            map.insert("k".to_owned(), BASE64.encode(raw));
            let sealed = fr_secrets::seal_secrets(
                &map,
                state
                    .archive_secret_key()
                    .map_err(V2Error::internal)?
                    .as_ref(),
            )
            .map_err(V2Error::internal)?;
            (sealed, Some(kdf.salt))
        }
    };
    let source = json!({
        "url": source_url,
        "edition": state.edition().as_str(),
    });
    let manifest = json!({ "source": source });
    let export = fr_db::imports::NewExport {
        id: &id,
        project_id,
        purpose,
        include_secrets: passphrase.is_some(),
        secret_key: secret_key.as_deref(),
        secret_salt: secret_salt.as_deref(),
        storage: "db",
        manifest: &manifest,
        requested_by,
        created_at: now,
        expires_at: now + chrono::Duration::days(fr_db::imports::EXPORT_TTL_DAYS),
    };
    Ok(fr_db::imports::insert_export(client, &export).await?)
}

fn requested_by(principal: &Principal) -> String {
    match principal {
        Principal::Key { id, .. } => format!("key:{id}"),
        Principal::User { user_id, .. } => user_id.clone(),
    }
}

/// 16 lowercase base36 characters from random bytes (`newId("exp_", 16)`).
fn base36(bytes: &[u8], len: usize) -> String {
    const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    bytes
        .iter()
        .take(len)
        .map(|byte| BASE36[(byte % 36) as usize] as char)
        .collect()
}

/// `GET /v2/projects/{id}/exports`.
async fn list_exports(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match list_exports_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_exports_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let rows = fr_db::imports::latest_exports(&client, project_id, 20).await?;
    Ok(json!({
        "object": "list",
        "items": rows.iter().map(|row| export_shape(state, row, headers, uri)).collect::<Vec<_>>(),
        "next_page": null,
        "url": format!("{}/exports", project_base(project_id)),
    }))
}

async fn latest_export(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match latest_export_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn latest_export_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = fr_db::imports::latest_exports(&client, project_id, 1)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found("Export"))?;
    Ok(export_shape(state, &row, headers, uri))
}

async fn read_export(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match read_export_answer(&state, &project_id, &export_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn read_export_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = find_export(&client, project_id, export_id).await?;
    Ok(export_shape(state, &row, headers, uri))
}

async fn find_export(
    client: &fr_db::Client,
    project_id: &str,
    export_id: &str,
) -> Result<fr_db::imports::ProjectExportRow, V2Error> {
    match fr_db::imports::export_by_id(client, project_id, export_id).await? {
        Some(row) if row.purpose != "verify" => Ok(row),
        _ => Err(not_found("Export")),
    }
}

/// `POST …/exports/{export_id}/actions/advance`: one bounded slice now.
async fn advance_export(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match advance_export_answer(&state, &project_id, &export_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn advance_export_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = find_export(&client, project_id, export_id).await?;
    let Some(claimed) = fr_db::imports::claim_export(&client, &row.id, request_now(state)).await?
    else {
        return Err(not_found("Export"));
    };
    if claimed.status != "queued" && claimed.status != "running" {
        return Ok(export_shape(state, &claimed, headers, uri));
    }
    match advance_slice(state, &client, &claimed, 8_000).await {
        Ok(row) => Ok(export_shape(state, &row, headers, uri)),
        Err(message) => {
            let store = archive_store(state, &client);
            let _ = store
                .delete_prefix(&format!("exports/{}/{}", claimed.project_id, claimed.id))
                .await;
            let row =
                fr_db::imports::fail_export(&client, &claimed.id, &message, request_now(state))
                    .await?;
            Ok(export_shape(state, &row, headers, uri))
        }
    }
}

/// One table as `project_exports.tables` holds it: the TypeScript's `ArchiveTableEntry`, whose
/// secret files are `secretFiles` (the manifest calls them `secret_files`). Storing this shape
/// keeps a Rust-written row readable by the TypeScript server's download and CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredTable {
    name: String,
    columns: Vec<String>,
    rows: u64,
    checksum: String,
    files: Vec<ArchiveFileEntry>,
    #[serde(
        rename = "secretFiles",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    secret_files: Option<Vec<ArchiveFileEntry>>,
}

/// What a bounded slice reads and saves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExportProgress {
    table: usize,
    /// Primary-key values as JSON: a TypeScript-written cursor may hold numbers or strings.
    cursor: Option<Vec<Value>>,
    part: usize,
    rows: u64,
    sum: String,
}

/// A stored cursor's values as SQL text: strings as they are, numbers/booleans by their JSON
/// text (the `x.<pk>::text` form a Rust-written cursor already has).
fn cursor_text(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect()
}

impl ExportProgress {
    fn start() -> Self {
        Self {
            table: 0,
            cursor: None,
            part: 0,
            rows: 0,
            sum: ZERO_SUM.to_owned(),
        }
    }
}

/// Writes one bounded slice of an export. Returns the row as it is now (queued again, running or
/// succeeded).
pub(crate) async fn advance_slice(
    state: &AppState,
    client: &fr_db::Client,
    row: &fr_db::imports::ProjectExportRow,
    budget_ms: u64,
) -> Result<fr_db::imports::ProjectExportRow, String> {
    let started = Instant::now();
    let now = request_now(state);
    let store = archive_store(state, client);
    let shapes = fr_db::archive::table_shapes(client)
        .await
        .map_err(|error| error.to_string())?;
    let mut tables: Vec<StoredTable> =
        serde_json::from_value(row.tables.clone()).unwrap_or_default();
    let mut progress: ExportProgress = row
        .progress
        .as_ref()
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_else(ExportProgress::start);
    // A verify job computes counts and checksums only; nothing is written (`files = false`).
    let files = row.purpose != "verify";
    let against_columns: BTreeMap<String, Vec<String>> = row
        .manifest
        .as_ref()
        .and_then(|manifest| manifest.get("against"))
        .and_then(|against| against.get("tables"))
        .and_then(Value::as_array)
        .map(|tables| {
            tables
                .iter()
                .filter_map(|table| {
                    Some((
                        table.get("name")?.as_str()?.to_owned(),
                        table
                            .get("columns")?
                            .as_array()?
                            .iter()
                            .filter_map(|column| column.as_str().map(str::to_owned))
                            .collect(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let server_key = state
        .archive_secret_key()
        .map_err(|error| error.to_string())?;
    let raw_key = if row.include_secrets {
        let sealed = row
            .secret_key
            .as_deref()
            .ok_or_else(|| "The export has no passphrase key.".to_owned())?;
        let map = fr_secrets::unseal(Some(sealed), server_key.as_ref())
            .map_err(|error| error.to_string())?;
        let text = map
            .get("k")
            .ok_or_else(|| "The export's passphrase key is missing.".to_owned())?;
        let bytes = BASE64
            .decode(text)
            .map_err(|error| format!("The export's passphrase key is not base64: {error}"))?;
        Some(
            <[u8; 32]>::try_from(bytes.as_slice())
                .map_err(|_| "The export's passphrase key is not 32 bytes.".to_owned())?,
        )
    } else {
        None
    };
    let unseal = |sealed: &str| -> Option<Value> {
        fr_secrets::unseal(Some(sealed), server_key.as_ref())
            .ok()
            .and_then(|map| serde_json::to_value(map).ok())
    };
    let mut wrote = false;
    while progress.table < ARCHIVE_TABLES.len() {
        if wrote && started.elapsed().as_millis() as u64 >= budget_ms {
            let tables_value = serde_json::to_value(&tables).map_err(|error| error.to_string())?;
            let progress_value =
                serde_json::to_value(&progress).map_err(|error| error.to_string())?;
            fr_db::imports::save_export_progress(
                client,
                &row.id,
                "queued",
                &tables_value,
                Some(&progress_value),
                now,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
            return fr_db::imports::export_by_id(client, &row.project_id, &row.id)
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "Export not found.".to_owned());
        }
        let table: &ArchiveTable = &ARCHIVE_TABLES[progress.table];
        let shape = shapes
            .get(table.name)
            .ok_or_else(|| format!("archive table {} is missing", table.name))?;
        let mut columns = fr_db::archive::archive_columns(table, shape);
        if let Some(selected) = against_columns.get(table.name) {
            columns.retain(|column| selected.iter().any(|wanted| wanted == column));
        }
        let mut lines: Vec<String> = Vec::new();
        let mut bytes = 0usize;
        let mut cursor = progress.cursor.as_deref().map(cursor_text);
        let mut more = true;
        while more && lines.len() < PART_ROWS && bytes < PART_BYTES {
            let rows_left = PART_ROWS.saturating_sub(lines.len());
            let limit = table.page.unwrap_or(1_000).min(rows_left as u32).max(1);
            let page = fr_db::archive::read_page(
                client,
                &row.project_id,
                table,
                shape,
                &shapes,
                &columns,
                cursor.as_deref(),
                limit,
            )
            .await
            .map_err(|error| error.to_string())?;
            for item in &page {
                lines.push(item.json.clone());
                bytes += item.json.len();
            }
            if let Some(last) = page.last() {
                cursor = Some(last.key.clone());
            }
            more = page.len() == limit as usize;
        }
        let (lines, secrets) = split_secrets(table, &columns, &shape.pk, &lines, &unseal)
            .map_err(|error| error.to_string())?;
        let sum = add_rows(&progress.sum, &lines).map_err(|error| error.to_string())?;
        let entry = match tables.iter_mut().find(|entry| entry.name == table.name) {
            Some(entry) => entry,
            None => {
                tables.push(StoredTable {
                    name: table.name.to_owned(),
                    columns: columns.clone(),
                    rows: 0,
                    checksum: ZERO_SUM.to_owned(),
                    files: Vec::new(),
                    secret_files: None,
                });
                tables.last_mut().expect("just pushed")
            }
        };
        if files && (!lines.is_empty() || progress.part == 0) {
            let part = progress.part + 1;
            let gz = gzip(&lines_to_bytes(&lines)).map_err(|error| error.to_string())?;
            let name = format!("tables/{}/{:04}.jsonl.gz", table.name, part);
            let key = format!("exports/{}/{}/{}", row.project_id, row.id, name);
            store
                .put(&key, &gz)
                .await
                .map_err(|error| error.to_string())?;
            entry.files.push(ArchiveFileEntry {
                name: name.clone(),
                rows: lines.len() as u64,
                bytes: gz.len() as u64,
                sha256: sha256_hex(&gz),
            });
            if let Some(raw_key) = raw_key.as_ref()
                && !secrets.is_empty()
            {
                let file = SecretFile {
                    table: table.name.to_owned(),
                    pk: shape.pk.clone(),
                    rows: secrets,
                };
                let boxed = encrypt_json(raw_key, &file).map_err(|error| error.to_string())?;
                let secret_name = format!("secrets/{}/{:04}.json.enc", table.name, part);
                let secret_key = format!("exports/{}/{}/{}", row.project_id, row.id, secret_name);
                store
                    .put(&secret_key, &boxed)
                    .await
                    .map_err(|error| error.to_string())?;
                entry
                    .secret_files
                    .get_or_insert_with(Vec::new)
                    .push(ArchiveFileEntry {
                        name: secret_name,
                        rows: file.rows.len() as u64,
                        bytes: boxed.len() as u64,
                        sha256: sha256_hex(&boxed),
                    });
            }
        }
        progress.rows += lines.len() as u64;
        progress.part += 1;
        progress.sum = sum.clone();
        progress.cursor = cursor
            .as_ref()
            .map(|keys| keys.iter().cloned().map(Value::String).collect());
        if !more {
            entry.rows = progress.rows;
            entry.checksum = sum;
            progress.table += 1;
            progress.cursor = None;
            progress.part = 0;
            progress.rows = 0;
            progress.sum = ZERO_SUM.to_owned();
        }
        let tables_value = serde_json::to_value(&tables).map_err(|error| error.to_string())?;
        let progress_value = serde_json::to_value(&progress).map_err(|error| error.to_string())?;
        fr_db::imports::save_export_progress(
            client,
            &row.id,
            "running",
            &tables_value,
            Some(&progress_value),
            now + chrono::Duration::minutes(2),
            None,
        )
        .await
        .map_err(|error| error.to_string())?;
        wrote = true;
    }

    let info = fr_db::archive::archive_project_info(client, &row.project_id)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Project not found.".to_owned())?;
    if files {
        let members = fr_db::archive::export_members(client, &row.project_id)
            .await
            .map_err(|error| error.to_string())?;
        let members_bytes =
            serde_json::to_vec_pretty(&members).map_err(|error| error.to_string())?;
        store
            .put(
                &format!("exports/{}/{}/members.json", row.project_id, row.id),
                &members_bytes,
            )
            .await
            .map_err(|error| error.to_string())?;
    }
    let manifest = build_manifest(row, &tables, &info, now, files)?;
    if files {
        let manifest_bytes =
            serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
        store
            .put(
                &format!("exports/{}/{}/manifest.json", row.project_id, row.id),
                &manifest_bytes,
            )
            .await
            .map_err(|error| error.to_string())?;
    }
    let rows: i32 = tables
        .iter()
        .map(|table| table.rows)
        .sum::<u64>()
        .try_into()
        .unwrap_or(i32::MAX);
    let bytes: i64 = tables
        .iter()
        .flat_map(|table| {
            table
                .files
                .iter()
                .chain(table.secret_files.iter().flatten())
        })
        .map(|file| file.bytes)
        .sum::<u64>()
        .try_into()
        .unwrap_or(i64::MAX);
    let tables_value = serde_json::to_value(&tables).map_err(|error| error.to_string())?;
    fr_db::imports::finish_export(client, &row.id, &tables_value, &manifest, rows, bytes, now)
        .await
        .map_err(|error| error.to_string())
}

/// The manifest exactly as `finishManifest` writes it (`manifest.json`).
fn build_manifest(
    row: &fr_db::imports::ProjectExportRow,
    tables: &[StoredTable],
    info: &fr_db::archive::ArchiveProjectInfo,
    now: DateTime<Utc>,
    files: bool,
) -> Result<Value, String> {
    let source = row
        .manifest
        .as_ref()
        .and_then(|manifest| manifest.get("source"))
        .cloned()
        .unwrap_or(Value::Null);
    let secrets = if row.include_secrets {
        let salt = row
            .secret_salt
            .as_deref()
            .ok_or_else(|| "The export has no passphrase salt.".to_owned())?;
        json!({
            "included": true,
            "kdf": {
                "name": "PBKDF2",
                "hash": "SHA-256",
                "iterations": fr_importer::KDF_ITERATIONS,
                "salt": salt,
            },
            "columns": fr_importer::secret_columns(),
        })
    } else {
        json!({
            "included": false,
            "columns": fr_importer::secret_columns(),
        })
    };
    let excluded: Vec<Value> = fr_importer::tables::excluded_tables()
        .into_iter()
        .map(|(table, why)| json!({ "table": table, "why": why }))
        .collect();
    let tables: Vec<Value> = tables
        .iter()
        .map(|table| {
            let mut value = json!({
                "name": table.name,
                "columns": table.columns,
                "rows": table.rows,
                "checksum": table.checksum,
                "files": table.files,
            });
            if let Some(secret_files) = &table.secret_files {
                value["secret_files"] = json!(secret_files);
            }
            value
        })
        .collect();
    Ok(json!({
        "format": ARCHIVE_FORMAT,
        "version": ARCHIVE_VERSION,
        "schema": ARCHIVE_SCHEMA,
        "created_at": iso_ms(now),
        "export_id": row.id,
        "source": source,
        "project": { "id": row.project_id, "name": info.name },
        "summary": fr_db::archive::summary_value(info),
        "tables": tables,
        "secrets": secrets,
        "members": if files { Value::String("members.json".to_owned()) } else { Value::Null },
        "excluded": excluded,
    }))
}

/// `Date.prototype.toISOString`: milliseconds and `Z`.
fn iso_ms(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The API shape (`exportShape` in `runtime.ts`), with a fresh one-hour download link when the
/// export has succeeded.
fn export_shape(
    state: &AppState,
    row: &fr_db::imports::ProjectExportRow,
    headers: &HeaderMap,
    uri: &Uri,
) -> Value {
    let progress = row.progress.as_ref().and_then(|value| {
        let table = value.get("table")?.as_u64()?;
        let rows = value.get("rows")?.as_u64()?;
        Some(json!({ "table": table, "rows_in_table": rows }))
    });
    let tables_done = match &progress {
        Some(_) => row
            .progress
            .as_ref()
            .and_then(|value| value.get("table"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        None if row.status == "succeeded" => row.tables.as_array().map_or(0, Vec::len) as u64,
        None => 0,
    };
    let mut shape = json!({
        "object": "project_export",
        "id": row.id,
        "project_id": row.project_id,
        "status": row.status,
        "purpose": row.purpose,
        "include_secrets": row.include_secrets,
        "storage": row.storage,
        "rows": row.rows,
        "bytes": row.bytes,
        "tables_done": tables_done,
        "tables_total": ARCHIVE_TABLES.len(),
        "progress": progress,
        "error": row.error,
        "created_at": value_ms(row.created_at),
        "finished_at": row.finished_at.map(value_ms),
        "expires_at": row.expires_at.map(value_ms),
    });
    if row.status == "succeeded" && row.purpose != "verify" {
        if let Some(manifest) = &row.manifest {
            shape["manifest"] = manifest.clone();
        }
        let expires = request_now(state).timestamp_millis() + 3_600_000;
        if let Ok(token) = download_token(&row.id, expires, state.link_material()) {
            shape["download_url"] = json!(format!(
                "{}/v2/exports/download/{token}",
                api_origin(state, headers, uri)
            ));
            shape["download_expires_at"] = json!(expires);
        }
    }
    shape
}

fn value_ms(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

/// `apiOrigin` (`services/archive/runtime.ts`).
pub(crate) fn api_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
        .trim_end_matches('/')
        .to_owned()
}

/* ---- Download links (HMAC-SHA256, one hour, no other auth) ---- */

const DOWNLOAD_PREFIX: &str = "fullrevenue archive download v1|";

fn link_key(material: Option<&str>) -> Result<[u8; 32], V2Error> {
    let raw: [u8; 32] = match material {
        Some(material) => {
            let mut hasher = Sha256::new();
            hasher.update(DOWNLOAD_PREFIX.as_bytes());
            hasher.update(material.as_bytes());
            hasher.finalize().into()
        }
        None => {
            // A random per-process key, as `processKey ??= crypto.getRandomValues(32 bytes)`.
            static PROCESS_KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
            *PROCESS_KEY.get_or_init(|| crate::apps::random_bytes().unwrap_or([0u8; 32]))
        }
    };
    Ok(raw)
}

fn download_token(
    export_id: &str,
    expires_ms: i64,
    material: Option<&str>,
) -> Result<String, V2Error> {
    let key = link_key(material)?;
    let seconds = expires_ms.div_euclid(1000);
    let message = format!("{export_id}.{seconds}");
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)
        .map_err(|error| V2Error::internal(error.to_string()))?;
    mac.update(message.as_bytes());
    let signature = BASE64
        .encode(mac.finalize().into_bytes())
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned();
    Ok(format!("{message}.{signature}"))
}

fn check_download_token(
    token: &str,
    now: DateTime<Utc>,
    material: Option<&str>,
) -> Result<Option<String>, V2Error> {
    let mut parts = token.split('.');
    let Some(id) = parts.next() else {
        return Ok(None);
    };
    let Some(seconds) = parts.next() else {
        return Ok(None);
    };
    let Some(signature) = parts.next() else {
        return Ok(None);
    };
    if parts.next().is_some()
        || !id.starts_with("exp_")
        || id.len() <= 4
        || !id[4..]
            .bytes()
            .all(|byte: u8| byte.is_ascii_digit() || byte.is_ascii_lowercase())
        || seconds.is_empty()
        || !seconds.bytes().all(|byte| byte.is_ascii_digit())
        || signature.is_empty()
        || !signature
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Ok(None);
    }
    let Ok(seconds) = seconds.parse::<i64>() else {
        return Ok(None);
    };
    let Some(expires_ms) = seconds.checked_mul(1000) else {
        return Ok(None);
    };
    if expires_ms < now.timestamp_millis() {
        return Ok(None);
    }
    let want = download_token(id, expires_ms, material)?;
    let same: bool = token.as_bytes().ct_eq(want.as_bytes()).into();
    Ok(same.then(|| id.to_owned()))
}

/// `GET /v2/exports/download/{token}`: the whole archive as one tar.
async fn download(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match download_answer(&state, &token).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn download_answer(state: &AppState, token: &str) -> Result<Response, ImportApiError> {
    let now = request_now(state);
    let Some(export_id) =
        check_download_token(token, now, state.link_material()).map_err(|error| {
            eprintln!("download token: {}", error.message);
            ImportApiError {
                status: StatusCode::NOT_FOUND,
                kind: "resource_missing",
                message: "This download link has expired or is not valid. Open the export again for a new link.".to_owned(),
                retryable: false,
            }
        })?
    else {
        return Err(ImportApiError {
            status: StatusCode::NOT_FOUND,
            kind: "resource_missing",
            message: "This download link has expired or is not valid. Open the export again for a new link.".to_owned(),
            retryable: false,
        });
    };
    let client = database(state).await.map_err(ImportApiError::from)?;
    let Some(row) = fr_db::imports::export_by_id_any(&client, &export_id)
        .await
        .map_err(ImportApiError::from)?
    else {
        return Err(expired_export());
    };
    if row.status != "succeeded"
        || row.purpose == "verify"
        || row.expires_at.is_some_and(|expires| expires <= now)
    {
        return Err(expired_export());
    }
    let tables: Vec<StoredTable> = serde_json::from_value(row.tables.clone()).unwrap_or_default();
    let prefix = format!("exports/{}/{}/", row.project_id, row.id);
    // Manifest first, so a reader that stops early finds it at once; then every part, then the
    // members. A missing file is an empty entry, as in `exportTar`.
    let mut names = vec!["manifest.json".to_owned()];
    for table in &tables {
        for file in table
            .files
            .iter()
            .chain(table.secret_files.iter().flatten())
        {
            names.push(file.name.clone());
        }
    }
    names.push("members.json".to_owned());
    let mtime = row.finished_at.unwrap_or(row.created_at).timestamp_millis();
    // The first file is read before the answer starts, so a store that cannot be reached is a
    // proper error; the rest stream one file at a time (only one part is ever in memory).
    let owned = match state.blob_store() {
        Some(store) => OwnedArchiveStore::Shared(store.clone()),
        None => OwnedArchiveStore::Db(client.clone()),
    };
    let first = owned
        .get(&format!("{prefix}{}", names[0]))
        .await
        .map_err(ImportApiError::from)?
        .unwrap_or_default();
    let first = tar_entry_bytes(&names[0], first, mtime).map_err(|error| {
        eprintln!("export tar: {error}");
        tar_failed()
    })?;
    let day = row
        .finished_at
        .unwrap_or(row.created_at)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let filename = format!(
        "fullrevenue-{}-{}.tar",
        row.project_id,
        &day[..10.min(day.len())]
    );
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-tar")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(tar_stream(
            owned, prefix, names, mtime, first,
        )))
        .expect("valid response"))
}

/// An archive store the download stream owns (it outlives the request handler's borrows).
enum OwnedArchiveStore {
    Shared(std::sync::Arc<dyn ArchiveBlobs>),
    Db(fr_db::Client),
}

impl OwnedArchiveStore {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.get(key).await,
            Self::Db(client) => fr_db::archive::get_blob(client, key).await,
        }
    }
}

fn tar_failed() -> ImportApiError {
    ImportApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        kind: "server_error",
        message: "The import failed on the server. Try again; the copy resumes where it stopped."
            .to_owned(),
        retryable: true,
    }
}

/// One tar member: its ustar header, the bytes and the padding to the next 512-byte block.
fn tar_entry_bytes(
    name: &str,
    mut bytes: Vec<u8>,
    mtime_ms: i64,
) -> Result<Vec<u8>, fr_importer::FormatError> {
    let mut out = fr_importer::format::tar_header(name, bytes.len(), mtime_ms)?.to_vec();
    let pad = (512 - bytes.len() % 512) % 512;
    out.append(&mut bytes);
    out.resize(out.len() + pad, 0);
    Ok(out)
}

/// `exportTar` as a stream: the first member (already read), then one member per store read, then
/// the two zero blocks that end a tar. The bytes are exactly `fr_importer::tar`'s. A store failure after the
/// answer started ends the stream with an error, so the client sees a cut download, never a short
/// archive that looks complete.
fn tar_stream(
    store: OwnedArchiveStore,
    prefix: String,
    names: Vec<String>,
    mtime_ms: i64,
    first: Vec<u8>,
) -> impl futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>> + Send + 'static {
    futures::stream::unfold(
        (store, prefix, names, 0usize, Some(first)),
        move |(store, prefix, names, index, first)| async move {
            if let Some(first) = first {
                return Some((Ok(first.into()), (store, prefix, names, 1, None)));
            }
            if index > names.len() {
                return None;
            }
            if index == names.len() {
                let end = vec![0u8; 1024];
                return Some((Ok(end.into()), (store, prefix, names, index + 1, None)));
            }
            let name = &names[index];
            let chunk = match store.get(&format!("{prefix}{name}")).await {
                Ok(bytes) => tar_entry_bytes(name, bytes.unwrap_or_default(), mtime_ms)
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            match chunk {
                Ok(chunk) => Some((Ok(chunk.into()), (store, prefix, names, index + 1, None))),
                Err(error) => {
                    eprintln!("export tar: {error}");
                    // Stop after this error.
                    let stop = names.len() + 1;
                    Some((
                        Err(std::io::Error::other(error)),
                        (store, prefix, names, stop, None),
                    ))
                }
            }
        },
    )
}

fn expired_export() -> ImportApiError {
    ImportApiError {
        status: StatusCode::NOT_FOUND,
        kind: "resource_missing",
        message: "This export is no longer available (exports are kept for 7 days).".to_owned(),
        retryable: false,
    }
}

/// `GET …/exports/{export_id}/files/{name}`: one archive file (the CLI copies files one by one).
async fn read_file(
    State(state): State<AppState>,
    Path((project_id, export_id, name)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match read_file_answer(
        &state,
        &project_id,
        &export_id,
        name.trim_start_matches('/'),
        &headers,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn read_file_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    name: &str,
    headers: &HeaderMap,
) -> Result<Response, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = find_export(&client, project_id, export_id).await?;
    if row.status != "succeeded" {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            "The export is not finished yet.",
        ));
    }
    if !valid_archive_file_name(name) {
        return Err(not_found("File"));
    }
    let key = format!("exports/{}/{}/{}", row.project_id, row.id, name);
    let store = archive_store(state, &client);
    // A bucket that can sign a URL hands the bytes straight to the client; the database and the
    // disk stream through this server instead.
    if let Some(url) = store.signed_url(&key, 3_600).await? {
        return Ok(Response::builder()
            .status(StatusCode::FOUND)
            .header(header::LOCATION, url)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .expect("valid response"));
    }
    let Some(bytes) = store.get(&key).await? else {
        return Err(not_found("File"));
    };
    let content_type = if name.ends_with(".json") {
        "application/json"
    } else {
        "application/octet-stream"
    };
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .expect("valid response"))
}

/// `^(manifest\.json|members\.json|(tables|secrets)\/[a-z_]+\/\d{4}\.(jsonl\.gz|json\.enc))$`.
fn valid_archive_file_name(name: &str) -> bool {
    if name == "manifest.json" || name == "members.json" {
        return true;
    }
    let Some((folder, rest)) = name.split_once('/') else {
        return false;
    };
    if folder != "tables" && folder != "secrets" {
        return false;
    }
    let mut parts = rest.split('/');
    let Some(table) = parts.next() else {
        return false;
    };
    let Some(file) = parts.next() else {
        return false;
    };
    if parts.next().is_some()
        || table.is_empty()
        || !table
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        return false;
    }
    let number = match folder {
        "tables" => file.strip_suffix(".jsonl.gz"),
        "secrets" => file.strip_suffix(".json.enc"),
        _ => None,
    };
    let Some(number) = number else {
        return false;
    };
    number.len() == 4 && number.bytes().all(|byte| byte.is_ascii_digit())
}

/// `DELETE …/exports/{export_id}`: drops the files and marks the export expired.
async fn delete_export(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_export_answer(&state, &project_id, &export_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_export_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database_for(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = find_export(&client, project_id, export_id).await?;
    let store = archive_store(state, &client);
    store
        .delete_prefix(&format!("exports/{}/{}", row.project_id, row.id))
        .await?;
    fr_db::imports::mark_export_expired(&client, &row.id).await?;
    Ok(json!({ "object": "project_export", "id": row.id, "deleted": true }))
}

/// The verification job an import's `POST /v2/imports/{id}/verify` runs: a `purpose = "verify"`
/// export that counts and checksums each manifest table without writing files.
///
/// `existing` is `project_imports.verify.export_id` when the manifest is the same; the job is
/// resumed instead of recreated. The caller compares its `tables` with the manifest.
pub(crate) async fn verify_export(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    against: &[Value],
    existing: Option<&str>,
) -> Result<fr_db::imports::ProjectExportRow, V2Error> {
    let now = request_now(state);
    let mut row = match existing {
        Some(id) => fr_db::imports::export_by_id_any(client, id).await?,
        None => None,
    }
    .filter(|row| row.purpose == "verify" && row.project_id == project_id);
    if row.is_none() {
        let random = crate::apps::random_bytes()?;
        let id = format!("exp_{}", base36(&random, 16));
        let manifest = json!({
            "source": {
                "url": Value::Null,
                "edition": state.edition().as_str(),
            },
            "against": { "tables": against },
        });
        row = Some(
            fr_db::imports::insert_export(
                client,
                &fr_db::imports::NewExport {
                    id: &id,
                    project_id,
                    purpose: "verify",
                    include_secrets: false,
                    secret_key: None,
                    secret_salt: None,
                    storage: "db",
                    manifest: &manifest,
                    requested_by: None,
                    created_at: now,
                    expires_at: now + chrono::Duration::days(fr_db::imports::EXPORT_TTL_DAYS),
                },
            )
            .await?,
        );
    }
    let mut row = row.expect("created above");
    for _ in 0..120 {
        if matches!(row.status.as_str(), "succeeded" | "failed" | "expired") {
            break;
        }
        let Some(claimed) =
            fr_db::imports::claim_export(client, &row.id, request_now(state)).await?
        else {
            break;
        };
        row = claimed;
        if matches!(row.status.as_str(), "succeeded" | "failed" | "expired") {
            break;
        }
        match advance_slice(state, client, &row, 8_000).await {
            Ok(next) => row = next,
            Err(message) => {
                row = fr_db::imports::fail_export(client, &row.id, &message, request_now(state))
                    .await?;
                break;
            }
        }
    }
    Ok(row)
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use fr_db::archive::BlobFuture;
    use std::sync::{Arc, Mutex};

    /// A bucket that signs URLs and answers ranges from memory, like S3/R2 behind the trait.
    #[derive(Default)]
    struct FakeBucket {
        bytes: Mutex<Vec<u8>>,
    }

    impl ArchiveBlobs for FakeBucket {
        fn kind(&self) -> &'static str {
            "s3"
        }

        fn put<'a>(&'a self, _key: &'a str, bytes: &'a [u8]) -> BlobFuture<'a, ()> {
            Box::pin(async move {
                *self.bytes.lock().unwrap() = bytes.to_vec();
                Ok(())
            })
        }

        fn get<'a>(&'a self, _key: &'a str) -> BlobFuture<'a, Option<Vec<u8>>> {
            Box::pin(async move { Ok(Some(self.bytes.lock().unwrap().clone())) })
        }

        fn delete_prefix<'a>(&'a self, _prefix: &'a str) -> BlobFuture<'a, u64> {
            Box::pin(async move {
                self.bytes.lock().unwrap().clear();
                Ok(1)
            })
        }

        fn signed_url<'a>(
            &'a self,
            key: &'a str,
            expires_seconds: u64,
        ) -> BlobFuture<'a, Option<String>> {
            Box::pin(async move {
                Ok(Some(format!(
                    "https://bucket.example/{key}?X-Amz-Expires={expires_seconds}"
                )))
            })
        }
    }

    #[tokio::test]
    async fn an_injected_bucket_signs_urls_and_streams_ranges() {
        let bucket = FakeBucket::default();
        let store = ArchiveStoreRef::Shared(&bucket);
        store
            .put("exports/p/e/manifest.json", b"0123456789")
            .await
            .expect("the write");
        assert_eq!(
            store
                .get_range("exports/p/e/manifest.json", 2, 5)
                .await
                .expect("the range"),
            Some(b"234".to_vec())
        );
        assert_eq!(
            store
                .signed_url("exports/p/e/manifest.json", 3_600)
                .await
                .expect("the signed url"),
            Some("https://bucket.example/exports/p/e/manifest.json?X-Amz-Expires=3600".to_owned())
        );
        assert_eq!(
            store.delete_prefix("exports/p").await.expect("the delete"),
            1
        );
    }
    /// A bucket of named files; `fail` makes every read an error.
    #[derive(Default)]
    struct MapBucket {
        files: Mutex<BTreeMap<String, Vec<u8>>>,
        fail: bool,
    }

    impl ArchiveBlobs for MapBucket {
        fn kind(&self) -> &'static str {
            "s3"
        }

        fn put<'a>(&'a self, key: &'a str, bytes: &'a [u8]) -> BlobFuture<'a, ()> {
            Box::pin(async move {
                self.files
                    .lock()
                    .unwrap()
                    .insert(key.to_owned(), bytes.to_vec());
                Ok(())
            })
        }

        fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Option<Vec<u8>>> {
            Box::pin(async move {
                if self.fail {
                    return Err(fr_db::models::QueryError::Store {
                        message: "the bucket is down".to_owned(),
                    });
                }
                Ok(self.files.lock().unwrap().get(key).cloned())
            })
        }

        fn delete_prefix<'a>(&'a self, _prefix: &'a str) -> BlobFuture<'a, u64> {
            Box::pin(async move { Ok(0) })
        }

        fn signed_url<'a>(
            &'a self,
            _key: &'a str,
            _expires_seconds: u64,
        ) -> BlobFuture<'a, Option<String>> {
            Box::pin(async move { Ok(None) })
        }
    }

    async fn collect(
        stream: impl futures::Stream<Item = Result<axum::body::Bytes, std::io::Error>>,
    ) -> (Vec<u8>, usize, bool) {
        use futures::StreamExt as _;
        let mut out = Vec::new();
        let mut chunks = 0;
        let mut failed = false;
        let mut stream = std::pin::pin!(stream);
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    chunks += 1;
                    out.extend_from_slice(&bytes);
                }
                Err(_) => failed = true,
            }
        }
        (out, chunks, failed)
    }

    /// The streamed download is byte for byte the in-memory `tar`, one chunk per member plus the
    /// end blocks; a missing file is an empty member.
    #[tokio::test]
    async fn the_streamed_tar_is_exactly_the_in_memory_tar() {
        use fr_importer::{TarEntry, tar};
        let bucket = Arc::new(MapBucket::default());
        let part: Vec<u8> = (0..1_300u32).map(|n| (n % 251) as u8).collect();
        bucket
            .put("exports/p/e/manifest.json", b"{\"v\":1}")
            .await
            .unwrap();
        bucket
            .put("exports/p/e/tables/customers/0001.jsonl.gz", &part)
            .await
            .unwrap();
        bucket.put("exports/p/e/members.json", b"[]").await.unwrap();
        let names: Vec<String> = [
            "manifest.json",
            "tables/customers/0001.jsonl.gz",
            "tables/missing/0001.jsonl.gz",
            "members.json",
        ]
        .map(str::to_owned)
        .to_vec();
        let mtime = 1_788_264_000_000;
        let first = tar_entry_bytes("manifest.json", b"{\"v\":1}".to_vec(), mtime).unwrap();
        let shared: Arc<dyn ArchiveBlobs> = bucket.clone();
        let (bytes, chunks, failed) = collect(tar_stream(
            OwnedArchiveStore::Shared(shared),
            "exports/p/e/".to_owned(),
            names,
            mtime,
            first,
        ))
        .await;
        assert!(!failed);
        assert_eq!(chunks, 5);
        let expected = tar(
            &[
                TarEntry {
                    name: "manifest.json".into(),
                    bytes: b"{\"v\":1}".to_vec(),
                },
                TarEntry {
                    name: "tables/customers/0001.jsonl.gz".into(),
                    bytes: part,
                },
                TarEntry {
                    name: "tables/missing/0001.jsonl.gz".into(),
                    bytes: Vec::new(),
                },
                TarEntry {
                    name: "members.json".into(),
                    bytes: b"[]".to_vec(),
                },
            ],
            mtime,
        )
        .unwrap();
        assert_eq!(bytes, expected);
    }

    /// A store failure after the answer started cuts the stream with an error, never a tar that
    /// looks complete.
    #[tokio::test]
    async fn a_store_failure_mid_stream_ends_it_with_an_error() {
        let shared: Arc<dyn ArchiveBlobs> = Arc::new(MapBucket {
            fail: true,
            ..MapBucket::default()
        });
        let first = tar_entry_bytes("manifest.json", Vec::new(), 0).unwrap();
        let (bytes, chunks, failed) = collect(tar_stream(
            OwnedArchiveStore::Shared(shared),
            "exports/p/e/".to_owned(),
            vec!["manifest.json".to_owned(), "members.json".to_owned()],
            0,
            first,
        ))
        .await;
        assert!(failed);
        assert_eq!(chunks, 1);
        assert_eq!(bytes.len(), 512);
    }
}
