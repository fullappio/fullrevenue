//! The target side of a move, outside the project-scoped v2 routes: account-level import tokens
//! (`fri_`), the "Receive a project" flow and the imports in progress.
//!
//! Sources, ported literally: `apps/server/src/routes/imports.ts` and
//! `apps/server/src/services/archive/import.ts` (`createImportToken`, `importForToken`,
//! `applyFile`, `applyRows`, `applySecrets`, `applyMembers`, `finishImport`).
//!
//! Wire rules kept exactly:
//! - a token is `fri_` plus 32 random bytes in lowercase hex, shown once; only its SHA-256 is
//!   stored, and it lasts 24 hours (`project_imports.expires_at`);
//! - an unfinished import keeps working past the token's day (a big copy, a resumed move); a fresh
//!   token expires, a cancelled one is refused;
//! - the list is the signed-in user's imports, newest first, one page of at most 20, with open
//!   tokens that already expired filtered out;
//! - `POST /v2/imports/tokens` needs the dashboard session cookie (not an API key), refuses a
//!   cross-site/same-site browser write and, on Cloud, an unverified email;
//! - errors are the move guide's document (`{object,type,message,doc_url}`), not the v2 API error.
//!
//! The whole receive-project flow is here: token creation and listing, the manifest plan/begin,
//! `PUT …/files` (rows upserted in FK order with orphan skipping), `POST …/members`, `…/verify`
//! and `…/finish`. Dynamic SQL lives in `fr-db::archive_apply`; the archive format stays in
//! `fr-importer`.

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use fr_db::archive_apply::{ApplyError, ForeignKey};
use fr_importer::{
    BeginOptions, ExistingProject, ImportError, ImportErrorCode, Manifest, TargetState, ZERO_SUM,
    add_rows, add_sums, bytes_to_lines, check_begin, check_manifest, gunzip, plan_import,
    read_secret_file, sha256_hex,
};
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{database, request_now, session_cookie};
use fr_db::Executor;

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/imports/tokens", post(create_token))
        .route("/v2/imports", get(list_imports).post(begin_import))
        .route("/v2/imports/{id}", get(get_import))
        .route("/v2/imports/{id}/files/{*name}", put(upload_file))
        .route("/v2/imports/{id}/members", post(import_members))
        .route("/v2/imports/{id}/verify", post(verify_import))
        .route("/v2/imports/{id}/finish", post(finish_import))
        // One table part can be 8 MiB, and a CLI upload is one part per request.
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
}

/// The move guide's error document (`err` in `routes/imports.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportApiError {
    pub(crate) status: StatusCode,
    pub(crate) kind: &'static str,
    pub(crate) message: String,
    pub(crate) retryable: bool,
}

impl ImportApiError {
    fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            retryable: status.is_server_error(),
        }
    }

    fn body(&self) -> Value {
        let mut body = json!({
            "object": "error",
            "type": self.kind,
            "message": self.message,
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/move-projects.md",
        });
        if self.retryable {
            body["retryable"] = json!(true);
        }
        body
    }
}

impl IntoResponse for ImportApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

impl From<fr_db::models::QueryError> for ImportApiError {
    fn from(error: fr_db::models::QueryError) -> Self {
        eprintln!("imports: {error}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "The import failed on the server. Try again; the copy resumes where it stopped.",
        )
    }
}

impl From<fr_db::ConnectError> for ImportApiError {
    fn from(error: fr_db::ConnectError) -> Self {
        eprintln!("imports: {error}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "The import failed on the server. Try again; the copy resumes where it stopped.",
        )
    }
}

impl From<crate::v2::V2Error> for ImportApiError {
    fn from(error: crate::v2::V2Error) -> Self {
        Self {
            status: error.status,
            kind: error.kind,
            message: error.message,
            retryable: error.retryable,
        }
    }
}

/// `importErr`: a conflict or a state error is a 409, a newer schema a 422, everything else a 400
/// (`routes/imports.ts`).
impl From<ApplyError> for ImportApiError {
    fn from(error: ApplyError) -> Self {
        match error {
            ApplyError::Query(error) => Self::from(error),
            ApplyError::Import(error) => import_error(error),
            ApplyError::Secret(error) => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                format!("The archive secrets could not be sealed: {error}"),
            ),
        }
    }
}

fn import_error(error: ImportError) -> ImportApiError {
    let (status, kind) = match error.code {
        ImportErrorCode::Conflict => (StatusCode::CONFLICT, "resource_already_exists"),
        ImportErrorCode::State => (StatusCode::CONFLICT, "resource_locked_error"),
        ImportErrorCode::Schema => (StatusCode::UNPROCESSABLE_ENTITY, "parameter_error"),
        ImportErrorCode::Invalid | ImportErrorCode::Passphrase | ImportErrorCode::Checksum => {
            (StatusCode::BAD_REQUEST, "parameter_error")
        }
    };
    ImportApiError::new(status, kind, error.message)
}

/// The account a session cookie names, with the email verification `needsVerification` reads.
struct SessionUser {
    id: String,
    email_verified_at: Option<DateTime<Utc>>,
}

async fn session_user(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<SessionUser>, ImportApiError> {
    let Some(session_id) = session_cookie(headers) else {
        return Ok(None);
    };
    let Some(user) = fr_db::ee::session_user(client, &session_id, request_now(state)).await? else {
        return Ok(None);
    };
    let verified = fr_db::imports::user_email_verified_at(client, &user.id).await?;
    Ok(Some(SessionUser {
        id: user.id,
        email_verified_at: verified,
    }))
}

/// `needsVerification`: Cloud only, and only until the address is confirmed.
fn needs_verification(state: &AppState, user: &SessionUser) -> bool {
    state.edition() == crate::Edition::Cloud && user.email_verified_at.is_none()
}

/// The dashboard's own origin only: SameSite=Lax still rides along on sibling hosts, and a token
/// grants moving a project into this account.
fn cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("cross-site") || value.eq_ignore_ascii_case("same-site")
        })
}

fn ms(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

async fn create_token(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    match create_token_answer(&state, &headers, &uri).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_token_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let Some(user) = session_user(&client, state, headers).await? else {
        return Err(ImportApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in to create an import token.",
        ));
    };
    if cross_site(headers) {
        return Err(ImportApiError::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }
    if needs_verification(state, &user) {
        return Err(ImportApiError::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Verify your email address first: check your inbox for the link.",
        ));
    }
    let token_random = crate::apps::random_bytes().map_err(|_| {
        ImportApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "The import failed on the server. Try again; the copy resumes where it stopped.",
        )
    })?;
    let id_random = crate::apps::random_bytes().map_err(|_| {
        ImportApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "The import failed on the server. Try again; the copy resumes where it stopped.",
        )
    })?;
    let token = format!("fri_{}", hex(&token_random));
    let id = fr_core::ids::new_id("imp_", 16, &id_random);
    let now = request_now(state);
    let row = fr_db::imports::create_import_token(
        &client,
        &id,
        &user.id,
        &fr_db::models::sha256_hex(&token),
        now,
    )
    .await?;
    Ok(json!({
        "object": "import_token",
        "id": row.id,
        "token": token,
        "expires_at": ms(row.expires_at),
        "url": api_origin(state, headers, uri),
    }))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `apiOrigin`: `deps.apiUrl`, else the forwarded host, else the request's origin.
fn api_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
    origin.trim_end_matches('/').to_owned()
}

async fn list_imports(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    match list_imports_answer(&state, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_imports_answer(
    state: &AppState,
    headers: &HeaderMap,
    _uri: &Uri,
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let Some(user) = session_user(&client, state, headers).await? else {
        return Err(ImportApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in first.",
        ));
    };
    let rows = fr_db::imports::imports_for_user(&client, &user.id, request_now(state)).await?;
    Ok(json!({
        "object": "list",
        "items": rows.iter().map(import_shape).collect::<Vec<_>>(),
        "next_page": null,
        "url": "/v2/imports",
    }))
}

/// `shape` in `routes/imports.ts`.
fn import_shape(row: &fr_db::imports::ImportRow) -> Value {
    json!({
        "object": "project_import",
        "id": row.id,
        "status": row.status,
        "project_id": row.project_id,
        "source_url": row.source_url,
        "files_done": row.files_done,
        "files_total": files_total(row.manifest.as_ref()),
        "report": row.report,
        "verify": row.verify,
        "expires_at": ms(row.expires_at),
        "created_at": ms(row.created_at),
        "finished_at": row.finished_at.map(ms),
    })
}

/// `manifest.tables.reduce((n,t) => n + t.files.length + (t.secret_files?.length ?? 0), 0)`.
fn files_total(manifest: Option<&Value>) -> usize {
    manifest
        .and_then(Value::as_object)
        .and_then(|manifest| manifest.get("tables"))
        .and_then(Value::as_array)
        .map(|tables| {
            tables
                .iter()
                .map(|table| {
                    table
                        .get("files")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
                        + table
                            .get("secret_files")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len)
                })
                .sum()
        })
        .unwrap_or(0)
}

/// `POST /v2/imports`: the dry run (a plan) or the start of loading a manifest. Only an import
/// token authorizes it (`importOf(c)` has no id here in the TypeScript, so a session alone is not
/// enough). Applying files is the next block.
async fn begin_import(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    match begin_import_answer(&state, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn begin_import_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), ImportApiError> {
    let client = database(state).await?;
    let now = request_now(state);
    let Some(import) = (match bearer_token(headers) {
        Some(token) => fr_db::imports::import_for_token(&client, token, now).await?,
        None => None,
    }) else {
        return Err(ImportApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Send the import token from the destination's \"Receive a project\" (Authorization: Bearer fri_…). Tokens last 24 hours.",
        ));
    };
    let value: Value = serde_json::from_slice(body).map_err(|_| {
        ImportApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "The body must be JSON: { manifest, passphrase?, dry_run?, replace? }.",
        )
    })?;
    let object = value.as_object().cloned().unwrap_or_default();
    let Some(manifest_value) = object.get("manifest").filter(|value| truthy(value)) else {
        return Err(ImportApiError::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            "Send the archive's manifest.json as manifest.",
        ));
    };
    // `checkManifest` first: anything that is not this format is the same message, before the
    // typed manifest has a chance to fail on a missing member.
    if manifest_value.get("format").and_then(Value::as_str) != Some("fullrevenue-export")
        || manifest_value.get("version").and_then(Value::as_u64) != Some(1)
    {
        return Err(import_error(ImportError::invalid(
            "This is not a FullRevenue export (manifest.json format fullrevenue-export, version 1).",
        )));
    }
    let manifest: Manifest = serde_json::from_value(manifest_value.clone()).map_err(|error| {
        import_error(ImportError::invalid(format!(
            "The archive's manifest.json is not valid: {error}"
        )))
    })?;
    check_manifest(&manifest).map_err(import_error)?;
    let shapes = fr_db::archive::table_shapes(&client).await?;
    for table in &manifest.tables {
        let shape = shapes.get(&table.name).ok_or_else(|| {
            import_error(ImportError::schema(format!(
                "The archive has a table this server does not know: {}. Upgrade this server first.",
                table.name
            )))
        })?;
        let source = fr_importer::archive_table(&table.name).expect("checked by check_manifest");
        let known = fr_db::archive::archive_columns(source, shape);
        let unknown: Vec<&str> = table
            .columns
            .iter()
            .map(String::as_str)
            .filter(|column| !known.iter().any(|known| known == column))
            .collect();
        if !unknown.is_empty() {
            return Err(import_error(ImportError::schema(format!(
                "The archive's {} has columns this server does not know ({}). Upgrade this server first.",
                table.name,
                unknown.join(", ")
            ))));
        }
    }
    if import.status == "finished" {
        return Err(import_error(ImportError::state(
            "This import is finished. Create a new import token to move the project again.",
        )));
    }
    if let Some(project_id) = &import.project_id
        && project_id != &manifest.project.id
    {
        return Err(import_error(ImportError::state(format!(
            "This import token is already loading project {project_id}. Create a new token for another project."
        ))));
    }
    let target = target_state(&client, &manifest, &import.id, &import.user_id, &shapes).await?;
    let plan = plan_import(&manifest, &target).map_err(import_error)?;
    if truthy(object.get("dry_run").unwrap_or(&Value::Null)) {
        return Ok((
            StatusCode::OK,
            json!({
                "object": "import_plan",
                "import_id": import.id,
                "plan": serde_json::to_value(&plan).map_err(ImportApiError::from)?,
            }),
        ));
    }
    let replace = truthy(object.get("replace").unwrap_or(&Value::Null));
    let passphrase = object
        .get("passphrase")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    check_begin(
        &manifest,
        &plan,
        BeginOptions {
            replace,
            passphrase,
        },
    )
    .map_err(import_error)?;
    // `beginImport`'s replace path: only an admin of the moved-away copy may replace it, and only
    // a forwarded copy is deleted.
    if plan.needs_replace && replace {
        let admin: bool = client
            .query_opt(
                "select 1 from memberships where project_id = $1 and user_id = $2 and role = 'admin'",
                &[&manifest.project.id, &import.user_id],
            )
            .await
            .map_err(db_error)?
            .is_some();
        if !admin {
            return Err(import_error(ImportError::conflict(
                "Only an admin of the moved-away copy on this server can replace it.",
            )));
        }
        let forwarded: bool = client
            .query_opt(
                "select 1 from projects where id = $1 and move_state = 'forwarded'",
                &[&manifest.project.id],
            )
            .await
            .map_err(db_error)?
            .is_some();
        if forwarded {
            client
                .execute(
                    "delete from projects where id = $1",
                    &[&manifest.project.id],
                )
                .await
                .map_err(db_error)?;
        }
    }
    // A new copy replaces the last one: rows deleted on the source since then must not linger
    // here, so the project this import created starts over. A resumed copy of the same export
    // never comes here (the CLI uploads only the files it has not sent).
    if import.project_id.as_deref() == Some(manifest.project.id.as_str())
        && import.status == "importing"
    {
        client
            .execute(
                "delete from projects where id = $1 and move_state = 'incoming'",
                &[&manifest.project.id],
            )
            .await
            .map_err(db_error)?;
    }
    let secret_key = if manifest.secrets.included {
        let Some(passphrase) = passphrase else {
            return Err(import_error(ImportError::passphrase(
                "The archive has encrypted secrets: send the export passphrase.",
            )));
        };
        let Some((_, raw)) =
            fr_importer::archive_key(Some(passphrase), &manifest).map_err(import_error)?
        else {
            return Err(import_error(ImportError::passphrase(
                "The archive says its secrets are included but names no key derivation; it is damaged.",
            )));
        };
        let mut map = fr_secrets::SecretMap::new();
        map.insert("k".to_owned(), BASE64.encode(raw));
        fr_secrets::seal_secrets(
            &map,
            state
                .archive_secret_key()
                .map_err(ImportApiError::from)?
                .as_ref(),
        )
        .map_err(ImportApiError::from)?
    } else {
        None
    };
    let manifest_value = serde_json::to_value(&manifest).map_err(ImportApiError::from)?;
    let source_url = manifest
        .source
        .as_ref()
        .and_then(|source| source.url.clone());
    let row = fr_db::imports::start_import(
        &client,
        &import.id,
        &manifest.project.id,
        &manifest_value,
        source_url.as_deref(),
        secret_key.as_deref(),
        now,
    )
    .await?;
    Ok((StatusCode::CREATED, import_shape(&row)))
}

/// JavaScript truthiness for the JSON members `dry_run` and `replace`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value
            .as_f64()
            .is_some_and(|value| value != 0.0 && !value.is_nan()),
        Value::String(value) => !value.is_empty(),
        // JavaScript objects and arrays are truthy even when empty.
        Value::Array(_) | Value::Object(_) => true,
    }
}

impl From<fr_importer::FormatError> for ImportApiError {
    fn from(error: fr_importer::FormatError) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            format!("The archive could not be prepared: {error}"),
        )
    }
}

impl From<fr_secrets::SecretError> for ImportApiError {
    fn from(error: fr_secrets::SecretError) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            format!("The archive secrets could not be sealed: {error}"),
        )
    }
}

/// A direct database call's error, as the same internal failure a `QueryError` answers.
fn db_error<E>(error: E) -> ImportApiError
where
    fr_db::models::QueryError: From<E>,
{
    ImportApiError::from(fr_db::models::QueryError::from(error))
}

impl From<serde_json::Error> for ImportApiError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            format!("The archive could not be prepared: {error}"),
        )
    }
}

/// The target state `planImport` reads: the existing project (if the caller may see it), the SDK
/// keys, slugs and row counts of the tables in the manifest.
async fn target_state(
    client: &fr_db::Client,
    manifest: &Manifest,
    import_id: &str,
    user_id: &str,
    shapes: &BTreeMap<String, fr_db::archive::TableShape>,
) -> Result<TargetState, ImportApiError> {
    let mut target = TargetState::default();
    if let Some(row) = client
        .query_opt(
            "select id, name, move_state from projects where id = $1 limit 1",
            &[&manifest.project.id],
        )
        .await
        .map_err(db_error)?
    {
        let created_by_import = client
            .query_opt(
                "select 1 from project_imports where id = $1 and project_id = $2",
                &[&import_id, &manifest.project.id],
            )
            .await
            .map_err(db_error)?
            .is_some();
        let user_is_admin = client
            .query_opt(
                "select 1 from memberships where project_id = $1 and user_id = $2 and role = 'admin'",
                &[&manifest.project.id, &user_id],
            )
            .await
            .map_err(db_error)?
            .is_some();
        target.existing = Some(ExistingProject {
            id: row.get("id"),
            name: row.get("name"),
            move_state: row.get("move_state"),
            created_by_import,
            user_is_admin,
        });
    }
    for key in manifest.public_keys() {
        let taken = client
            .query_opt(
                "select 1 from apps where public_key = $1 and project_id <> $2 limit 1",
                &[&key, &manifest.project.id],
            )
            .await
            .map_err(db_error)?
            .is_some();
        if taken {
            target.taken_public_keys.push(key.to_owned());
        }
    }
    if let Some(slug) = manifest
        .summary
        .as_ref()
        .and_then(|s| s.web_slug.as_deref())
    {
        target.web_slug_taken = client
            .query_opt(
                "select 1 from web_domains where slug = $1 and project_id <> $2 limit 1",
                &[&slug, &manifest.project.id],
            )
            .await
            .map_err(db_error)?
            .is_some();
    }
    if let Some(slug) = manifest
        .summary
        .as_ref()
        .and_then(|s| s.verified_slug.as_deref())
    {
        target.verified_slug_taken = client
            .query_opt(
                "select 1 from verified_pages where slug = $1 and project_id <> $2 limit 1",
                &[&slug, &manifest.project.id],
            )
            .await
            .map_err(db_error)?
            .is_some();
    }
    if target.visible() {
        for table in &manifest.tables {
            let Some(source) = fr_importer::archive_table(&table.name) else {
                continue;
            };
            let count =
                fr_db::archive::count_in_project(client, &manifest.project.id, source, shapes)
                    .await?;
            target
                .target_rows
                .insert(table.name.clone(), u64::try_from(count).unwrap_or(0));
        }
    }
    Ok(target)
}

/// `^Bearer\s+(\S+)$` with the `i` flag: a bearer with extra words is not an import token.
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, rest) = raw.split_once(char::is_whitespace)?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    // `\s+(\S+)$`: extra spaces after the scheme are fine; the token itself has none, and a
    // trailing blank fails the match.
    let token = rest.trim_start();
    if token.is_empty() || token.trim() != token || token.chars().any(char::is_whitespace) {
        return None;
    }
    Some(token)
}

async fn get_import(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match get_import_answer(&state, &id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn get_import_answer(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let row = import_of(&client, state, headers, id).await?;
    Ok(import_shape(&row))
}

/// `importOf(c, id)`: the `fri_` bearer token, or the signed-in user who created the import.
async fn import_of(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
) -> Result<fr_db::imports::ImportRow, ImportApiError> {
    let now = request_now(state);
    let row = if let Some(token) = bearer_token(headers) {
        fr_db::imports::import_for_token(client, token, now).await?
    } else {
        let Some(user) = session_user(client, state, headers).await? else {
            return Err(import_unauthorized());
        };
        fr_db::imports::import_by_id_for_user(client, id, &user.id).await?
    };
    let Some(row) = row else {
        return Err(import_unauthorized());
    };
    if row.id != id {
        return Err(ImportApiError::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Import not found.",
        ));
    }
    Ok(row)
}

fn import_unauthorized() -> ImportApiError {
    ImportApiError::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Send the import token from the destination's \"Receive a project\" (Authorization: Bearer fri_…). Tokens last 24 hours.",
    )
}

/* ---- Applying an import: files, members, verify, finish ---------------------------------- */

/// `PUT /v2/imports/{id}/files/{name}`: one gzip JSON Lines table file, or one encrypted secrets
/// file. Answers `{object,name,applied,rows,skipped?}`.
async fn upload_file(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match upload_file_answer(&state, &id, name.trim_start_matches('/'), &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn upload_file_answer(
    state: &AppState,
    id: &str,
    name: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let row = import_of(&client, state, headers, id).await?;
    let manifest = importing_manifest(&row)?;
    let Some(file) = manifest.file(name) else {
        return Err(import_error(ImportError::invalid(format!(
            "{name} is not in the manifest."
        ))));
    };
    let digest = sha256_hex(body);
    if digest != file.file.sha256 {
        return Err(import_error(ImportError::checksum(format!(
            "{name} does not match the manifest's checksum (damaged or from another export)."
        ))));
    }
    if row
        .files_done
        .get(name)
        .and_then(Value::as_str)
        .is_some_and(|done| done == digest)
    {
        return Ok(json!({
            "object": "import_file",
            "name": name,
            "applied": false,
            "rows": 0,
        }));
    }
    // Tables load in manifest order (foreign keys): a file needs every earlier table's files done.
    let at = manifest
        .tables
        .iter()
        .position(|table| table.name == file.table.name)
        .ok_or_else(|| import_error(ImportError::state("The table is not in the manifest.")))?;
    let missing = manifest
        .tables
        .iter()
        .take(at)
        .flat_map(|table| table.files.iter())
        .map(|file| file.name.as_str())
        .find(|name| {
            row.files_done
                .get(*name)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        });
    if let Some(missing) = missing {
        return Err(import_error(ImportError::state(format!(
            "Send {missing} before {name} (tables load in the manifest's order)."
        ))));
    }
    let now = request_now(state);
    let project_id = row
        .project_id
        .as_deref()
        .ok_or_else(|| import_error(ImportError::state("Nothing was imported yet.")))?;
    let (rows, skipped) = if file.secret {
        if !file.table.files.iter().all(|file| {
            row.files_done
                .get(&file.name)
                .and_then(Value::as_str)
                .is_some_and(|done| !done.is_empty())
        }) {
            return Err(import_error(ImportError::state(format!(
                "Send the {} table files before its secrets.",
                file.table.name
            ))));
        }
        let sealed = row.secret_key.as_deref().ok_or_else(|| {
            import_error(ImportError::passphrase(
                "The archive has encrypted secrets: send the export passphrase.",
            ))
        })?;
        let server_key = state.archive_secret_key().map_err(ImportApiError::from)?;
        let raw = import_secret_key(sealed, server_key.as_ref())?;
        let secret_file = read_secret_file(&raw, body)
            .map_err(|error| import_error(ImportError::passphrase(error.to_string())))?;
        let table = fr_importer::archive_table(&file.table.name).ok_or_else(|| {
            import_error(ImportError::schema(format!(
                "The archive has a table this server does not know: {}.",
                file.table.name
            )))
        })?;
        let shapes = fr_db::archive::table_shapes(&client).await?;
        let rows = fr_db::archive_apply::apply_secrets(
            &client,
            project_id,
            table,
            &shapes,
            &secret_file.rows,
            server_key.as_ref(),
        )
        .await?;
        (rows, Vec::new())
    } else {
        let table = fr_importer::archive_table(&file.table.name).ok_or_else(|| {
            import_error(ImportError::schema(format!(
                "The archive has a table this server does not know: {}.",
                file.table.name
            )))
        })?;
        let shapes = fr_db::archive::table_shapes(&client).await?;
        let shape = shapes.get(table.name).ok_or_else(|| {
            import_error(ImportError::schema(format!(
                "archive table {} is missing from the database",
                table.name
            )))
        })?;
        let fks = fr_db::archive_apply::foreign_keys(&client).await?;
        let empty: Vec<ForeignKey> = Vec::new();
        let lines = bytes_to_lines(&gunzip(body).map_err(|error| {
            import_error(ImportError::invalid(format!("{name} is not gzip: {error}")))
        })?);
        let applied = fr_db::archive_apply::apply_rows(
            &client,
            project_id,
            table,
            shape,
            &shapes,
            fks.get(table.name).unwrap_or(&empty),
            &file.table.columns,
            &lines,
            &row.user_id,
            now,
            manifest
                .source
                .as_ref()
                .and_then(|source| source.url.as_deref()),
        )
        .await?;
        (applied.rows, applied.skipped)
    };
    let skip = if skipped.is_empty() {
        None
    } else {
        let sum = add_rows(ZERO_SUM, &skipped)
            .map_err(|error| import_error(ImportError::invalid(error.to_string())))?;
        Some(json!({
            name: {
                "table": file.table.name,
                "rows": skipped.len(),
                "sum": sum,
            }
        }))
    };
    fr_db::imports::merge_import_file(&client, &row.id, name, &digest, skip.as_ref(), now).await?;
    let mut out = json!({
        "object": "import_file",
        "name": name,
        "applied": true,
        "rows": rows,
    });
    if !skipped.is_empty() {
        out["skipped"] = json!(skipped.len());
    }
    Ok(out)
}

/// The manifest of an import that has begun; the same state error the TypeScript answers.
fn importing_manifest(row: &fr_db::imports::ImportRow) -> Result<Manifest, ImportApiError> {
    if row.status != "importing" || row.manifest.is_none() || row.project_id.is_none() {
        return Err(import_error(ImportError::state(
            "Send the manifest first (POST /v2/imports).",
        )));
    }
    let manifest = row.manifest.as_ref().expect("checked above");
    serde_json::from_value(manifest.clone()).map_err(|error| {
        import_error(ImportError::invalid(format!(
            "The import's manifest is not valid: {error}"
        )))
    })
}

/// The passphrase-derived AES key stored sealed on the import row.
fn import_secret_key(
    sealed: &str,
    server_key: Option<&fr_secrets::SecretKey>,
) -> Result<[u8; 32], ImportApiError> {
    let map = fr_secrets::unseal(Some(sealed), server_key).map_err(|error| {
        import_error(ImportError::passphrase(format!(
            "The archive's passphrase key cannot be opened: {error}"
        )))
    })?;
    let text = map.get("k").ok_or_else(|| {
        import_error(ImportError::passphrase(
            "The archive has encrypted secrets: send the export passphrase.",
        ))
    })?;
    let bytes = BASE64.decode(text).map_err(|error| {
        import_error(ImportError::passphrase(format!(
            "The archive's passphrase key is not base64: {error}"
        )))
    })?;
    <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
        import_error(ImportError::passphrase(
            "The archive's passphrase key is not 32 bytes.",
        ))
    })
}

/// `POST /v2/imports/{id}/members`: lists `members.json` as invitations, adding nobody.
async fn import_members(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match import_members_answer(&state, &id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn import_members_answer(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let row = import_of(&client, state, headers, id).await?;
    if row.project_id.is_none() || row.status != "importing" {
        return Err(import_error(ImportError::state(
            if row.status == "finished" {
                "This import is already finished."
            } else {
                "Send the manifest first."
            },
        )));
    }
    let value: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
    let members = value
        .get("members")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let owner = row.user_id.as_str();
    let owner_email = fr_db::imports::user_email(&client, owner).await?;
    let mut invite = Vec::new();
    for member in members.iter().take(500) {
        let Some(email) = member.get("email").and_then(Value::as_str) else {
            continue;
        };
        if !email.contains('@') {
            continue;
        }
        let email = email.trim().to_lowercase();
        if owner_email
            .as_deref()
            .is_some_and(|mine| mine.to_lowercase() == email)
        {
            continue;
        }
        let role = member
            .get("role")
            .and_then(Value::as_str)
            .filter(|role| matches!(*role, "admin" | "developer" | "viewer"))
            .unwrap_or("viewer");
        invite.push(json!({ "email": email, "role": role }));
    }
    let mut report = row.report.as_object().cloned().unwrap_or_default();
    report.insert("members_added".to_owned(), json!([]));
    report.insert("members_to_invite".to_owned(), Value::Array(invite.clone()));
    fr_db::imports::set_import_report(&client, &row.id, &Value::Object(report), request_now(state))
        .await?;
    Ok(json!({
        "object": "import_members",
        "added": [],
        "invite": invite,
    }))
}

/// `POST /v2/imports/{id}/verify`: counts and checksums of the copy, recomputed here, against
/// the manifest.
async fn verify_import(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match verify_import_answer(&state, &id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn verify_import_answer(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let row = import_of(&client, state, headers, id).await?;
    let Some(project_id) = row.project_id.as_deref() else {
        return Err(import_error(ImportError::state(
            "Nothing was imported yet.",
        )));
    };
    let Some(manifest_value) = row.manifest.as_ref() else {
        return Err(import_error(ImportError::state(
            "Nothing was imported yet.",
        )));
    };
    let manifest: Manifest = serde_json::from_value(manifest_value.clone()).map_err(|error| {
        import_error(ImportError::invalid(format!(
            "The import's manifest is not valid: {error}"
        )))
    })?;
    let existing = row.verify.as_ref().and_then(|verify| {
        let export_id = verify.get("export_id")?.as_str()?;
        let same = verify
            .get("manifest_export")
            .cloned()
            .unwrap_or(Value::Null)
            == serde_json::to_value(&manifest.export_id).unwrap_or(Value::Null);
        same.then_some(export_id)
    });
    let against: Vec<Value> = manifest
        .tables
        .iter()
        .map(|table| json!({ "name": table.name, "columns": table.columns }))
        .collect();
    let export =
        crate::exports::verify_export(state, &client, project_id, &against, existing).await?;
    if export.status == "failed" {
        return Err(ImportApiError::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            format!(
                "Verification failed: {}",
                export.error.as_deref().unwrap_or("unknown")
            ),
        ));
    }
    if export.status != "succeeded" {
        let done = export
            .progress
            .as_ref()
            .and_then(|progress| progress.get("table"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        return Ok(json!({
            "object": "import_verify",
            "done": false,
            "tables_done": done,
        }));
    }
    let target_tables: BTreeMap<String, (u64, String)> = export
        .tables
        .as_array()
        .map(|tables| {
            tables
                .iter()
                .filter_map(|table| {
                    Some((
                        table.get("name")?.as_str()?.to_owned(),
                        (
                            table.get("rows")?.as_u64()?,
                            table.get("checksum")?.as_str()?.to_owned(),
                        ),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut skipped: BTreeMap<String, (u64, String)> = BTreeMap::new();
    if let Some(files) = row.report.get("skipped_files").and_then(Value::as_object) {
        for file in files.values() {
            let (Some(table), Some(rows), Some(sum)) = (
                file.get("table").and_then(Value::as_str),
                file.get("rows").and_then(Value::as_u64),
                file.get("sum").and_then(Value::as_str),
            ) else {
                continue;
            };
            let (count, checksum) = skipped
                .entry(table.to_owned())
                .or_insert_with(|| (0, ZERO_SUM.to_owned()));
            *count += rows;
            *checksum = add_sums(checksum, sum).unwrap_or_else(|_| ZERO_SUM.to_owned());
        }
    }
    let mut tables = Vec::with_capacity(manifest.tables.len());
    let mut ok = true;
    for table in &manifest.tables {
        let target = target_tables.get(&table.name);
        let (skipped_rows, skipped_sum) = skipped
            .get(&table.name)
            .cloned()
            .unwrap_or_else(|| (0, ZERO_SUM.to_owned()));
        let target_rows = target.map_or(0, |target| target.0);
        let target_checksum = target.map(|target| target.1.clone()).unwrap_or_default();
        let matches = target.is_some()
            && target_rows + skipped_rows == table.rows
            && add_sums(&target_checksum, &skipped_sum).is_ok_and(|sum| sum == table.checksum);
        ok = ok && matches;
        tables.push(json!({
            "name": table.name,
            "source_rows": table.rows,
            "target_rows": target_rows,
            "skipped_rows": skipped_rows,
            "source_checksum": table.checksum,
            "target_checksum": target_checksum,
            "match": matches,
        }));
    }
    let now = request_now(state);
    fr_db::imports::set_import_verify(
        &client,
        &row.id,
        &json!({
            "export_id": export.id,
            "manifest_export": manifest.export_id,
            "ok": ok,
            "at": ms(now),
        }),
        now,
    )
    .await?;
    Ok(json!({
        "object": "import_verify",
        "done": true,
        "ok": ok,
        "tables": tables,
    }))
}

/// `POST /v2/imports/{id}/finish`: the project goes live, then the report lists what to change.
async fn finish_import(
    State(state): State<AppState>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    match finish_import_answer(&state, &id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn finish_import_answer(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, ImportApiError> {
    let client = database(state).await?;
    let row = import_of(&client, state, headers, id).await?;
    if row.status != "importing" || row.project_id.is_none() || row.manifest.is_none() {
        return Err(import_error(ImportError::state(
            if row.status == "finished" {
                "This import is already finished."
            } else {
                "Nothing was imported yet."
            },
        )));
    }
    let manifest: Manifest = serde_json::from_value(row.manifest.clone().expect("checked above"))
        .map_err(|error| {
        import_error(ImportError::invalid(format!(
            "The import's manifest is not valid: {error}"
        )))
    })?;
    let not_done: Vec<&str> = manifest
        .tables
        .iter()
        .flat_map(|table| {
            table
                .files
                .iter()
                .chain(table.secret_files.iter().flatten())
        })
        .map(|file| file.name.as_str())
        .filter(|name| {
            row.files_done
                .get(*name)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        })
        .collect();
    if let Some(first) = not_done.first() {
        return Err(import_error(ImportError::state(format!(
            "{} file(s) are not loaded yet, first: {first}.",
            not_done.len()
        ))));
    }
    let project_id = row.project_id.as_deref().expect("checked above");
    let now = request_now(state);
    let hooks = fr_db::imports::webhooks_with_empty_secret(&client, project_id).await?;
    for hook in &hooks {
        let random = crate::apps::random_bytes()?;
        fr_db::imports::set_webhook_secret(
            &client,
            &hook.id,
            &format!("whsec_{}", hex(&random[..24])),
        )
        .await?;
    }
    let apps = fr_db::imports::apps_for_finish(&client, project_id).await?;
    let need_credentials: Vec<&fr_db::imports::FinishAppRow> = apps
        .iter()
        .filter(|app| {
            matches!(
                app.app_type.as_str(),
                "app_store"
                    | "mac_app_store"
                    | "play_store"
                    | "amazon"
                    | "stripe"
                    | "paddle"
                    | "roku"
                    | "galaxy"
            )
        })
        .filter(|app| {
            app.credentials
                .as_object()
                .is_none_or(|credentials| credentials.is_empty())
                && app.secrets.as_deref().is_none_or(str::is_empty)
        })
        .collect();
    let domains = fr_db::imports::custom_domains_for_finish(&client, project_id).await?;
    fr_db::imports::set_project_live(&client, project_id, now).await?;
    let base = api_origin(state, headers, uri);
    let report = json!({
        "project_id": project_id,
        "webhooks_with_new_secrets": hooks.iter().map(|hook| json!({
            "id": hook.id,
            "name": hook.name,
            "url": hook.url,
        })).collect::<Vec<_>>(),
        "apps_needing_credentials": need_credentials.iter().map(|app| json!({
            "id": app.id,
            "name": app.name,
            "type": app.app_type,
        })).collect::<Vec<_>>(),
        "members_added": row.report.get("members_added").cloned().unwrap_or_else(|| json!([])),
        "members_to_invite": row.report.get("members_to_invite").cloned().unwrap_or_else(|| json!([])),
        "notification_urls": notification_urls(&apps, &base),
        "domains_to_verify": domains,
    });
    fr_db::imports::finish_import(&client, &row.id, &report, now).await?;
    let mut out = report;
    out["object"] = json!("import_report");
    Ok(out)
}

/// `notificationUrls`: the store notification URL to change on the new server.
fn notification_urls(apps: &[fr_db::imports::FinishAppRow], base: &str) -> Vec<Value> {
    let base = base.trim_end_matches('/');
    apps.iter()
        .filter_map(|app| {
            let (path, where_) = store_notification(&app.app_type)?;
            Some(json!({
                "app_id": app.id,
                "app_name": app.name,
                "store": app.app_type,
                "url": format!("{base}/v1/notifications/{path}/{}", app.id),
                "where": where_,
            }))
        })
        .collect()
}

/// `STORE_OF` in `import.ts`.
fn store_notification(app_type: &str) -> Option<(&'static str, &'static str)> {
    Some(match app_type {
        "app_store" | "mac_app_store" => (
            "apple",
            "App Store Connect → your app → App Information → App Store Server Notifications: set the Production and Sandbox URLs.",
        ),
        "play_store" => (
            "google",
            "Google Cloud Console → Pub/Sub → Subscriptions → the push subscription of your Real-time developer notifications topic: set the endpoint URL.",
        ),
        "amazon" => (
            "amazon",
            "Amazon Developer Console → your app → Real-time Notifications: subscribe this URL (SNS confirms it automatically).",
        ),
        "stripe" => (
            "stripe",
            "Stripe Dashboard → Developers → Webhooks → your endpoint: set the URL (the signing secret stays the same).",
        ),
        "paddle" => (
            "paddle",
            "Paddle → Developer tools → Notifications → your destination: set the URL, or click Apply in Paddle on the app's page (the secret key stays the same).",
        ),
        "roku" => (
            "roku",
            "Roku developer dashboard → Roku Pay web services: set the push notification URL.",
        ),
        "galaxy" => (
            "galaxy",
            "Samsung Seller Portal → your app → In App Purchase: set the Instant Server Notification URL.",
        ),
        _ => return None,
    })
}
