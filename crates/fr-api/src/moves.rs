//! Project moves, the source side: the project's move state, the dashboard's "Move this project"
//! start, pause, forward, cancel and finish.
//!
//! Sources, ported literally: `apps/server/src/routes/v2/moves.ts` (the move routes) and
//! `apps/server/src/services/archive/server-move.ts` (`startServerMove`, `finishServerMove`,
//! `moveShape`, `checkTargetUrl`), with the state file of `packages/importer/src/move/core.ts`
//! ([`fr_importer::MoveState`]).
//!
//! The step machine is [`run_move_steps`] (a port of `runMove`): export from this server, plan and
//! begin the import on the target, copy every archive file, apply members, verify counts and
//! checksums, then (finish mode) pause, copy again, go live and forward. Each call is bounded; the
//! state is saved after every step so `actions/advance` resumes. The outbound network is the
//! [`crate::move_client::MoveTransport`] seam (a fake in tests; the Worker/self-host adapters are
//! a later block). [`forwarding_gate`] ports the request gate (`services/archive/gate.ts`).

use axum::Json;
use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use std::time::Instant;

use chrono::{DateTime, Utc};
use fr_importer::{
    FinishReport, MoveMode, MoveState, MoveVerifyTable, Phase, Plan, new_move_state,
    random_passphrase,
};
use serde_json::{Map, Value, json};
use url::Url;

use crate::AppState;
use crate::exports::api_origin;
use crate::move_client::{MoveHttpRequest, MoveTransport};
use crate::v2::{
    Principal, V2Error, authorize_principal, database, not_found, read_json, request_now,
    zod_issue, zod_type,
};
use fr_db::Executor;

const WRITE_SCOPE: &str = "project_configuration:projects:read_write";
const READ_SCOPE: &str = "project_configuration:projects:read";

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/move",
            get(move_state).post(start_move),
        )
        .route("/v2/projects/{project_id}/move/pause", post(pause_move))
        .route("/v2/projects/{project_id}/move/forward", post(forward_move))
        .route("/v2/projects/{project_id}/move/cancel", post(cancel_move))
        .route(
            "/v2/projects/{project_id}/move/actions/advance",
            post(advance_move),
        )
        .route("/v2/projects/{project_id}/move/finish", post(finish_move))
}

/// `adminOnly` (`moves.ts`): a dashboard caller must be a project Admin; a secret key needs the
/// write scope.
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

fn ms(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

async fn move_state(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match move_state_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn move_state_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize_principal(&client, state, headers, project_id, READ_SCOPE).await?;
    state_shape(&client, project_id).await
}

/// `stateShape` in `moves.ts`.
async fn state_shape(client: &fr_db::Client, project_id: &str) -> Result<Value, V2Error> {
    let project = fr_db::imports::project_move_state(client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let latest = fr_db::imports::latest_move(client, project_id).await?;
    Ok(json!({
        "object": "project_move_state",
        "project_id": project.project_id,
        "state": project.move_state,
        "moved_to_url": project.moved_to_url,
        "moved_in_at": project.moved_in_at.map(ms),
        "moved_in_from": project.moved_in_from,
        "updated_at": project.move_updated_at.map(ms),
        "move": latest.as_ref().map(move_shape),
    }))
}

/// `moveShape` (`server-move.ts`). The state's plan/verify/report are stored as JSON, so they pass
/// through unchanged; `files_copied` is the number of entries in `done`.
fn move_shape(row: &fr_db::imports::ProjectMoveRow) -> Value {
    let state = &row.state;
    let done = state.get("done").and_then(Value::as_object);
    json!({
        "object": "project_move",
        "id": row.id,
        "status": row.status,
        "target_url": row.target_url,
        "mode": state.get("mode").cloned().unwrap_or(json!("copy")),
        "dry_run": state.get("dryRun").and_then(Value::as_bool).unwrap_or(false),
        "phase": state.get("phase").cloned().unwrap_or(Value::Null),
        "files_copied": done.map_or(0, Map::len),
        "plan": state.get("plan").cloned().unwrap_or(Value::Null),
        "verify": state.get("verify").cloned().unwrap_or(Value::Null),
        "report": state.get("report").cloned().unwrap_or(Value::Null),
        "error": row.error,
        "created_at": ms(row.created_at),
        "updated_at": ms(row.updated_at),
    })
}

async fn start_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: axum::body::Bytes,
) -> Response {
    match start_move_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::ACCEPTED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `{ to_url, to_token, dry_run? }` (zod object, unknown keys stripped).
struct StartMove {
    to_url: String,
    to_token: String,
    dry_run: bool,
}

fn parse_start_move(body: &[u8]) -> Result<StartMove, V2Error> {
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
    let to_url = match object.get("to_url") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        Some(Value::String(_)) => {
            return Err(zod_issue(
                "to_url",
                "String must contain at least 1 character(s)",
            ));
        }
        Some(other) => {
            return Err(zod_issue(
                "to_url",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
        None => return Err(zod_issue("to_url", "Required")),
    };
    let to_token = match object.get("to_token") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        Some(Value::String(_)) => {
            return Err(zod_issue(
                "to_token",
                "String must contain at least 1 character(s)",
            ));
        }
        Some(other) => {
            return Err(zod_issue(
                "to_token",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
        None => return Err(zod_issue("to_token", "Required")),
    };
    let dry_run = match object.get("dry_run") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(other) => {
            return Err(zod_issue(
                "dry_run",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    Ok(StartMove {
        to_url,
        to_token,
        dry_run,
    })
}

async fn start_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let input = parse_start_move(body)?;
    let self_url = api_origin(state, headers, uri);
    let project = fr_db::imports::project_move_state(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    if let Some(current) = &project.move_state {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            format!("The project is {current}."),
        ));
    }
    let target = check_target_url(state, input.to_url.trim(), &self_url)
        .map_err(|message| V2Error::param(message, "to_url"))?;
    if !fr_db::imports::is_import_token(input.to_token.trim()) {
        return Err(V2Error::param(
            "Paste the import token from the destination (Receive a project), which starts with fri_.",
            "to_token",
        ));
    }
    let server_key = state.archive_secret_key().map_err(V2Error::internal)?;
    let mut secrets = fr_secrets::SecretMap::new();
    secrets.insert("token".to_owned(), input.to_token.trim().to_owned());
    let passphrase = random_passphrase().map_err(V2Error::internal)?;
    secrets.insert("passphrase".to_owned(), passphrase);
    let sealed = fr_secrets::seal_secrets(&secrets, server_key.as_ref())
        .map_err(V2Error::internal)?
        .ok_or_else(|| V2Error::internal("the move secrets could not be sealed"))?;
    let random = crate::apps::random_bytes()?;
    let id = fr_core::ids::new_id("mov_", 16, &random);
    let mut move_state = new_move_state(self_url, target, MoveMode::Copy, input.dry_run);
    move_state.project_id = Some(project_id.to_owned());
    let state_value = serde_json::to_value(&move_state).map_err(V2Error::internal)?;
    // `requestedBy`: the dashboard's user id; a secret key has no account to name.
    let requested_by = match &principal {
        Principal::User { user_id, .. } => Some(user_id.as_str()),
        Principal::Key { .. } => None,
    };
    let row = fr_db::imports::create_move(
        &client,
        &id,
        project_id,
        move_state.target.as_str(),
        &sealed,
        "running",
        &state_value,
        requested_by,
        request_now(state),
    )
    .await?;
    let row = if state.move_transport().is_some() {
        advance_server_move(state, &client, &row.id, 6_000)
            .await
            .unwrap_or(row)
    } else {
        row
    };
    Ok(move_shape(&row))
}

async fn pause_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match pause_move_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn pause_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let project = fr_db::imports::project_move_state(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    if project.move_state.as_deref() == Some("forwarded")
        || project.move_state.as_deref() == Some("incoming")
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            format!(
                "The project is {}; it cannot be paused.",
                project.move_state.unwrap_or_default()
            ),
        ));
    }
    fr_db::imports::set_project_move_state_keep_url(
        &client,
        project_id,
        Some("paused"),
        request_now(state),
    )
    .await?;
    state_shape(&client, project_id).await
}

async fn forward_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: axum::body::Bytes,
) -> Response {
    match forward_move_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn forward_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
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
    let to_url = match object.get("to_url") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            return Err(zod_issue(
                "to_url",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
        None => return Err(zod_issue("to_url", "Required")),
    };
    if Url::parse(&to_url).is_err() {
        return Err(zod_issue("to_url", "Invalid url"));
    }
    let url = check_target_url(state, &to_url, &api_origin(state, headers, uri))
        .map_err(|message| V2Error::param(message, "to_url"))?;
    let project = fr_db::imports::project_move_state(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    if project.move_state.as_deref() != Some("paused") {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            "Pause the project and copy it before forwarding (fullrevenue-cli move --finish does both).",
        ));
    }
    fr_db::imports::set_project_move_state(
        &client,
        project_id,
        Some("forwarded"),
        request_now(state),
        Some(&url),
    )
    .await?;
    state_shape(&client, project_id).await
}

async fn cancel_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match cancel_move_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn cancel_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let project = fr_db::imports::project_move_state(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    if project.move_state.as_deref() == Some("incoming") {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            "This project is being copied in; cancel the move on the server it comes from, or delete this copy.",
        ));
    }
    let now = request_now(state);
    fr_db::imports::cancel_open_moves(&client, project_id, now).await?;
    fr_db::imports::set_project_move_state(&client, project_id, None, now, None).await?;
    state_shape(&client, project_id).await
}

/// `POST …/move/actions/advance`: the step machine is a later block; the row is returned as is.
async fn advance_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match advance_move_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn advance_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = fr_db::imports::latest_move(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Move"))?;
    let row = if row.status == "running" && state.move_transport().is_some() {
        advance_server_move(state, &client, &row.id, 8_000)
            .await
            .unwrap_or(row)
    } else {
        row
    };
    Ok(move_shape(&row))
}

async fn finish_move(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match finish_move_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::ACCEPTED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn finish_move_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, WRITE_SCOPE).await?;
    admin_only(&principal)?;
    let row = fr_db::imports::latest_move(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Move"))?;
    if row.status != "copied" && row.status != "ready" {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_locked_error",
            if row.status == "finished" {
                "This move is finished.".to_owned()
            } else {
                "Copy the data first; finish after the copy is verified.".to_owned()
            },
        ));
    }
    let mut state_value: MoveState = serde_json::from_value(row.state.clone())
        .map_err(|error| V2Error::internal(format!("project_moves.state: {error}")))?;
    state_value.mode = MoveMode::Finish;
    state_value.dry_run = false;
    state_value.phase = fr_importer::Phase::Paused;
    state_value.paused_at = None;
    state_value.export_id = None;
    state_value.verify = None;
    let value = serde_json::to_value(&state_value).map_err(V2Error::internal)?;
    let next = fr_db::imports::save_move(
        &client,
        &row.id,
        "running",
        &value,
        None,
        request_now(state),
    )
    .await?;
    let next = if state.move_transport().is_some() {
        advance_server_move(state, &client, &next.id, 6_000)
            .await
            .unwrap_or(next)
    } else {
        next
    };
    Ok(move_shape(&next))
}

/* ---- The step machine (runMove / advanceServerMove) ------------------------------------- */

struct MoveSecrets {
    token: String,
    passphrase: String,
}

async fn unseal_move_secrets(
    state: &AppState,
    row: &fr_db::imports::ProjectMoveRow,
) -> Result<MoveSecrets, String> {
    let key = state
        .archive_secret_key()
        .map_err(|error| error.to_string())?;
    let map =
        fr_secrets::unseal(Some(&row.secrets), key.as_ref()).map_err(|error| error.to_string())?;
    let token = map
        .get("token")
        .cloned()
        .ok_or_else(|| "The move has no import token.".to_owned())?;
    let passphrase = map
        .get("passphrase")
        .cloned()
        .ok_or_else(|| "The move has no passphrase.".to_owned())?;
    Ok(MoveSecrets { token, passphrase })
}

/// One JSON request to the target's import API.
struct TargetHttp<'a> {
    base: String,
    token: String,
    transport: &'a dyn MoveTransport,
}

impl TargetHttp<'_> {
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base.trim_end_matches('/'), path)
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(u16, Vec<u8>), String> {
        let request = MoveHttpRequest {
            method: method.to_owned(),
            url: self.url(path),
            headers: vec![
                ("authorization".to_owned(), format!("Bearer {}", self.token)),
                ("accept".to_owned(), "application/json".to_owned()),
                ("content-type".to_owned(), content_type.to_owned()),
            ],
            body,
        };
        let response = self
            .transport
            .send(request)
            .await
            .map_err(|error| error.message)?;
        if !(200..300).contains(&response.status) {
            return Err(target_error(response.status, &response.body));
        }
        Ok((response.status, response.body))
    }

    async fn json(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let bytes = body
            .map(|body| serde_json::to_vec(body).map_err(|error| error.to_string()))
            .transpose()?
            .unwrap_or_default();
        let (_, body) = self.send(method, path, bytes, "application/json").await?;
        serde_json::from_slice(&body).map_err(|error| error.to_string())
    }

    async fn plan(&self, manifest: &fr_importer::Manifest) -> Result<Plan, String> {
        let value = self
            .json(
                "POST",
                "/v2/imports",
                Some(&json!({ "manifest": manifest, "dry_run": true })),
            )
            .await?;
        serde_json::from_value(
            value
                .get("plan")
                .cloned()
                .ok_or_else(|| "The target answered no plan.".to_owned())?,
        )
        .map_err(|error| error.to_string())
    }

    async fn begin(
        &self,
        manifest: &fr_importer::Manifest,
        passphrase: Option<&str>,
    ) -> Result<(String, serde_json::Map<String, Value>), String> {
        let value = self
            .json(
                "POST",
                "/v2/imports",
                Some(&json!({
                    "manifest": manifest,
                    "passphrase": passphrase,
                    "replace": true,
                })),
            )
            .await?;
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "The target answered no import id.".to_owned())?
            .to_owned();
        let files_done = value
            .get("files_done")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        Ok((id, files_done))
    }

    async fn put_file(&self, import_id: &str, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.send(
            "PUT",
            &format!("/v2/imports/{import_id}/files/{name}"),
            bytes,
            "application/octet-stream",
        )
        .await
        .map(|_| ())
    }

    async fn members(&self, import_id: &str, members: &Value) -> Result<(), String> {
        self.json(
            "POST",
            &format!("/v2/imports/{import_id}/members"),
            Some(&json!({ "members": members })),
        )
        .await
        .map(|_| ())
    }

    async fn verify(&self, import_id: &str) -> Result<(bool, Vec<MoveVerifyTable>), String> {
        let value = self
            .json("POST", &format!("/v2/imports/{import_id}/verify"), None)
            .await?;
        let done = value.get("done").and_then(Value::as_bool).unwrap_or(false);
        let tables = value
            .get("tables")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        Ok((done, tables))
    }

    async fn finish(&self, import_id: &str) -> Result<FinishReport, String> {
        let value = self
            .json("POST", &format!("/v2/imports/{import_id}/finish"), None)
            .await?;
        serde_json::from_value(value).map_err(|error| error.to_string())
    }
}

/// The target's error document's `message`, or its status.
fn target_error(status: u16, body: &[u8]) -> String {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    parsed
        .as_ref()
        .and_then(|value| value.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("The destination answered HTTP {status}."))
}

enum MoveOutcome {
    Done,
    More,
    Waiting,
}

async fn persist_move(
    client: &fr_db::Client,
    move_id: &str,
    state: &MoveState,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let value = serde_json::to_value(state).map_err(|error| error.to_string())?;
    fr_db::imports::save_move_state(client, move_id, &value, now)
        .await
        .map_err(|error| error.to_string())
}

/// One file of this server's own export, from whichever store the deployment writes to (the same
/// store [`crate::exports`] used, so the move reads what the export wrote).
async fn source_file(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    export_id: &str,
    name: &str,
) -> Result<Vec<u8>, String> {
    let key = format!("exports/{project_id}/{export_id}/{name}");
    crate::exports::archive_store(state, client)
        .get(&key)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("The archive file {name} is missing."))
}

async fn source_manifest(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    export_id: &str,
) -> Result<fr_importer::Manifest, String> {
    let bytes = source_file(state, client, project_id, export_id, "manifest.json").await?;
    fr_importer::Manifest::parse(&bytes).map_err(|error| error.to_string())
}

/// Starts a `move` export for this project, then advances it one bounded slice.
async fn start_source_export(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    source_url: &str,
    passphrase: &str,
) -> Result<fr_db::imports::ProjectExportRow, String> {
    let now = request_now(state);
    let row = crate::exports::create_export_job(
        state,
        client,
        project_id,
        "move",
        Some(passphrase),
        None,
        source_url,
        now,
    )
    .await
    .map_err(|error| error.message)?;
    advance_source_export(state, client, &row.id).await
}

async fn advance_source_export(
    state: &AppState,
    client: &fr_db::Client,
    export_id: &str,
) -> Result<fr_db::imports::ProjectExportRow, String> {
    let now = request_now(state);
    let Some(claimed) = fr_db::imports::claim_export(client, export_id, now)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Err("The export disappeared.".to_owned());
    };
    if claimed.status != "queued" && claimed.status != "running" {
        return Ok(claimed);
    }
    match crate::exports::advance_slice(state, client, &claimed, 5_000).await {
        Ok(row) => Ok(row),
        Err(message) => fr_db::imports::fail_export(client, &claimed.id, &message, now)
            .await
            .map_err(|error| error.to_string()),
    }
}

async fn set_source_pause(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<(), String> {
    fr_db::imports::set_project_move_state_keep_url(client, project_id, Some("paused"), now)
        .await
        .map_err(|error| error.to_string())
}

async fn set_source_forward(
    client: &fr_db::Client,
    project_id: &str,
    url: &str,
    now: DateTime<Utc>,
) -> Result<(), String> {
    fr_db::imports::set_project_move_state(client, project_id, Some("forwarded"), now, Some(url))
        .await
        .map_err(|error| error.to_string())
}

async fn set_source_cancel(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<(), String> {
    fr_db::imports::set_project_move_state(client, project_id, None, now, None)
        .await
        .map_err(|error| error.to_string())
}

/// `runMove` over one server's own archive and the target's import API. Steps run until `budget_ms`
/// is spent; every completed step is saved so a later call resumes exactly there.
async fn run_move_steps(
    state: &AppState,
    client: &fr_db::Client,
    move_id: &str,
    project_id: &str,
    move_state: &mut MoveState,
    secrets: MoveSecrets,
    budget_ms: u64,
) -> Result<MoveOutcome, String> {
    let started = Instant::now();
    let transport = state
        .move_transport()
        .ok_or_else(|| "No move transport is configured on this server.".to_owned())?;
    let target = TargetHttp {
        base: move_state.target.clone(),
        token: secrets.token.clone(),
        transport: transport.as_ref(),
    };
    let mut manifest: Option<fr_importer::Manifest> = None;
    while move_state.phase != Phase::Done {
        if started.elapsed().as_millis() as u64 >= budget_ms {
            return Ok(MoveOutcome::More);
        }
        let now = request_now(state);
        match move_state.phase {
            Phase::Paused => {
                if move_state.paused_at.is_none() {
                    set_source_pause(client, project_id, now).await?;
                    move_state.paused_at = Some(now.timestamp_millis());
                    persist_move(client, move_id, move_state, now).await?;
                }
                let drain_ms = state.move_drain_seconds().saturating_mul(1_000);
                let waited =
                    now.timestamp_millis() - move_state.paused_at.unwrap_or(now.timestamp_millis());
                if drain_ms as i64 - waited > 0 {
                    return Ok(MoveOutcome::Waiting);
                }
                move_state.phase = Phase::Export;
                move_state.export_id = None;
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Export => {
                if move_state.export_id.is_none() {
                    let project = fr_db::imports::project_move_state(client, project_id)
                        .await
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| "The project disappeared.".to_owned())?;
                    move_state.project_id = Some(project.project_id);
                    let export = start_source_export(
                        state,
                        client,
                        project_id,
                        &move_state.source,
                        &secrets.passphrase,
                    )
                    .await?;
                    move_state.export_id = Some(export.id);
                    persist_move(client, move_id, move_state, now).await?;
                }
                let export_id = move_state.export_id.clone().expect("set above");
                let export = advance_source_export(state, client, &export_id).await?;
                if export.status == "failed" || export.status == "expired" {
                    return Err(format!(
                        "The export failed on {}: {}",
                        move_state.source,
                        export.error.as_deref().unwrap_or(&export.status)
                    ));
                }
                if export.status != "succeeded" {
                    if started.elapsed().as_millis() as u64 >= budget_ms {
                        return Ok(MoveOutcome::More);
                    }
                    continue;
                }
                move_state.phase = Phase::Plan;
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Plan => {
                let export_id = move_state
                    .export_id
                    .clone()
                    .ok_or_else(|| "The export id is missing.".to_owned())?;
                let m = match &manifest {
                    Some(manifest) => manifest.clone(),
                    None => source_manifest(state, client, project_id, &export_id).await?,
                };
                manifest = Some(m.clone());
                let plan = target.plan(&m).await?;
                move_state.plan = Some(plan.clone());
                let replaceable = plan.needs_replace
                    && plan
                        .conflicts
                        .iter()
                        .all(|conflict| conflict.contains("already exists"));
                let blocking = !plan.conflicts.is_empty() && !replaceable;
                if blocking {
                    return Err(format!(
                        "The target cannot take this project:\n  - {}",
                        plan.conflicts.join("\n  - ")
                    ));
                }
                if move_state.dry_run {
                    move_state.phase = Phase::Done;
                    persist_move(client, move_id, move_state, now).await?;
                    return Ok(MoveOutcome::Done);
                }
                let passphrase = m.secrets.included.then_some(secrets.passphrase.as_str());
                let (import_id, files_done) = target.begin(&m, passphrase).await?;
                move_state.import_id = Some(import_id);
                move_state.done = files_done
                    .into_iter()
                    .filter_map(|(name, digest)| {
                        digest.as_str().map(|digest| (name, digest.to_owned()))
                    })
                    .collect();
                move_state.phase = Phase::Copy;
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Copy => {
                let export_id = move_state
                    .export_id
                    .clone()
                    .ok_or_else(|| "The export id is missing.".to_owned())?;
                let m = match &manifest {
                    Some(manifest) => manifest.clone(),
                    None => source_manifest(state, client, project_id, &export_id).await?,
                };
                manifest = Some(m.clone());
                let all = m.tables.iter().flat_map(|table| table.all_files());
                let todo: Vec<(String, String)> = all
                    .filter(|file| move_state.done.get(&file.name) != Some(&file.sha256))
                    .map(|file| (file.name.clone(), file.sha256.clone()))
                    .collect();
                if todo.is_empty() {
                    move_state.phase = Phase::Members;
                    persist_move(client, move_id, move_state, now).await?;
                    continue;
                }
                let (name, digest) = &todo[0];
                let import_id = move_state
                    .import_id
                    .clone()
                    .ok_or_else(|| "The import id is missing.".to_owned())?;
                let bytes = source_file(state, client, project_id, &export_id, name).await?;
                target.put_file(&import_id, name, bytes).await?;
                move_state.done.insert(name.clone(), digest.clone());
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Members => {
                let export_id = move_state
                    .export_id
                    .clone()
                    .ok_or_else(|| "The export id is missing.".to_owned())?;
                let m = match &manifest {
                    Some(manifest) => manifest.clone(),
                    None => source_manifest(state, client, project_id, &export_id).await?,
                };
                manifest = Some(m.clone());
                if m.members.is_some() {
                    let raw =
                        source_file(state, client, project_id, &export_id, "members.json").await?;
                    let members: Value = serde_json::from_slice(&raw)
                        .map_err(|error| format!("members.json: {error}"))?;
                    let import_id = move_state
                        .import_id
                        .clone()
                        .ok_or_else(|| "The import id is missing.".to_owned())?;
                    target.members(&import_id, &members).await?;
                }
                move_state.phase = Phase::Verify;
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Verify => {
                let import_id = move_state
                    .import_id
                    .clone()
                    .ok_or_else(|| "The import id is missing.".to_owned())?;
                let (done, tables) = target.verify(&import_id).await?;
                if !done {
                    return Ok(MoveOutcome::Waiting);
                }
                move_state.verify = Some(tables.clone());
                let bad: Vec<&str> = tables
                    .iter()
                    .filter(|table| !table.matches)
                    .map(|table| table.name.as_str())
                    .collect();
                if !bad.is_empty() {
                    move_state.error = Some(format!(
                        "Verification found differences in {}.",
                        bad.join(", ")
                    ));
                    persist_move(client, move_id, move_state, now).await?;
                    if move_state.mode == MoveMode::Finish {
                        let _ = set_source_cancel(client, project_id, now).await;
                    }
                    return Err(format!(
                        "{}{}",
                        move_state.error.clone().unwrap_or_default(),
                        if move_state.mode == MoveMode::Finish {
                            format!(" {} serves the project again.", move_state.source)
                        } else {
                            String::new()
                        }
                    ));
                }
                move_state.phase = if move_state.mode == MoveMode::Finish {
                    Phase::Finish
                } else {
                    Phase::Done
                };
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Finish => {
                if move_state.report.is_none() {
                    let import_id = move_state
                        .import_id
                        .clone()
                        .ok_or_else(|| "The import id is missing.".to_owned())?;
                    move_state.report = Some(target.finish(&import_id).await?);
                    persist_move(client, move_id, move_state, now).await?;
                }
                set_source_forward(client, project_id, &move_state.target, now).await?;
                move_state.phase = Phase::Done;
                persist_move(client, move_id, move_state, now).await?;
            }
            Phase::Done => break,
        }
    }
    Ok(MoveOutcome::Done)
}

/// `advanceServerMove`: claims the row, runs a slice, and stores the status the step machine
/// reached. A failure becomes `status = "failed"` with the message, never a 500.
async fn advance_server_move(
    state: &AppState,
    client: &fr_db::Client,
    move_id: &str,
    budget_ms: u64,
) -> Result<fr_db::imports::ProjectMoveRow, V2Error> {
    let now = request_now(state);
    let Some(row) = fr_db::imports::claim_move(client, move_id, now).await? else {
        return Err(not_found("Move"));
    };
    if row.status != "running" {
        return Ok(row);
    }
    let secrets = match unseal_move_secrets(state, &row).await {
        Ok(secrets) => secrets,
        Err(message) => {
            return fr_db::imports::save_move(
                client,
                &row.id,
                "failed",
                &row.state,
                Some(&message),
                request_now(state),
            )
            .await
            .map_err(V2Error::from);
        }
    };
    let mut outcome_state: MoveState = serde_json::from_value(row.state.clone())
        .map_err(|error| V2Error::internal(format!("project_moves.state: {error}")))?;
    let outcome = run_move_steps(
        state,
        client,
        &row.id,
        &row.project_id,
        &mut outcome_state,
        secrets,
        budget_ms,
    )
    .await;
    let (status, error) = match &outcome {
        Ok(MoveOutcome::Done) => (
            if outcome_state.mode == MoveMode::Finish {
                "finished"
            } else if outcome_state.dry_run {
                "ready"
            } else {
                "copied"
            },
            None,
        ),
        Ok(MoveOutcome::More | MoveOutcome::Waiting) => ("running", None),
        Err(message) => {
            if outcome_state.mode == MoveMode::Finish
                && outcome_state.phase != Phase::Done
                && outcome_state.report.is_none()
            {
                let _ = set_source_cancel(client, &row.project_id, request_now(state)).await;
            }
            ("failed", Some(message.clone()))
        }
    };
    let value = serde_json::to_value(&outcome_state).map_err(V2Error::internal)?;
    fr_db::imports::save_move(
        client,
        &row.id,
        status,
        &value,
        error.as_deref(),
        request_now(state),
    )
    .await
    .map_err(V2Error::from)
}

/// `processServerMoves`: the cron/interval tick. Up to three running moves whose lease is free,
/// oldest update first, each capped by what is left of `budget_ms` (at least one second). A move
/// that fails is saved as `failed` by [`advance_server_move`]; the tick still moves on to the next.
/// Returns how many moves were attempted.
pub(crate) async fn process_server_moves(
    state: &AppState,
    budget_ms: u64,
) -> Result<usize, String> {
    let client = crate::v2::database(state)
        .await
        .map_err(|error| error.message)?;
    let due = fr_db::imports::due_moves(&client, request_now(state), 3)
        .await
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    for id in &due {
        let left = budget_ms.saturating_sub(started.elapsed().as_millis() as u64);
        if left < 1_000 {
            break;
        }
        // A step failure is saved as `status = "failed"` inside; only an infrastructure error
        // (the row vanished, a query failed) stops the tick, as it stops `processServerMoves`.
        advance_server_move(state, &client, id, left)
            .await
            .map_err(|error| error.message)?;
    }
    Ok(due.len())
}

/// `checkTargetUrl`: the outbound URL guard, and the destination may not be this server.
pub(crate) fn check_target_url(
    state: &AppState,
    raw: &str,
    self_url: &str,
) -> Result<String, String> {
    let strict = state.edition() == crate::Edition::Cloud;
    if let Some(problem) = outbound_url_problem(raw, strict) {
        return Err(format!("The destination {problem}."));
    }
    let url = Url::parse(raw).map_err(|_| "The destination is not a valid URL.".to_owned())?;
    let self_parsed =
        Url::parse(self_url).map_err(|_| "This server's URL is invalid.".to_owned())?;
    if url.origin() == self_parsed.origin() {
        return Err("The destination is this server.".to_owned());
    }
    Ok(format!(
        "{}{}",
        url.origin().ascii_serialization(),
        url.path().trim_end_matches('/')
    ))
}

/// `outboundUrlProblem` (`services/outbound.ts`): always refused schemes, credentials, link-local
/// and metadata addresses; Cloud (`strict`) also refuses plain http and private/loopback hosts.
pub(crate) fn outbound_url_problem(raw: &str, strict: bool) -> Option<&'static str> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Some("must be an https URL");
    }
    if strict && url.scheme() != "https" {
        return Some("must be an https URL");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some("must not contain a user name or password");
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return Some("has no host");
    }
    let bracketed = host.starts_with('[').then(|| host.trim_matches(['[', ']']));
    let kind = bracketed
        .map(classify_v6)
        .or_else(|| ipv4(host).map(classify_v4))
        .unwrap_or(None);
    const METADATA_HOSTS: [&str; 5] = [
        "metadata.google.internal",
        "metadata",
        "metadata.goog",
        "instance-data",
        "instance-data.ec2.internal",
    ];
    if kind == Some("never") || METADATA_HOSTS.contains(&host) {
        return Some("points at an address the server must not call");
    }
    if strict {
        if kind == Some("private") {
            return Some("points at a private network address");
        }
        if host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".lan")
            || host.ends_with(".home")
            || host.ends_with(".intranet")
            || host.ends_with(".corp")
            || (!host.contains('.') && bracketed.is_none())
        {
            return Some("points at a private network address");
        }
    }
    None
}

fn ipv4(host: &str) -> Option<[u8; 4]> {
    let mut parts = host.split('.');
    let mut out = [0u8; 4];
    for part in &mut out {
        *part = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn classify_v4(ip: [u8; 4]) -> Option<&'static str> {
    let [a, b, ..] = ip;
    if a == 0 || a >= 224 {
        return Some("never");
    }
    if a == 169 && b == 254 {
        return Some("never");
    }
    if ip == [100, 100, 100, 200] {
        return Some("never");
    }
    if a == 127
        || a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
    {
        return Some("private");
    }
    None
}

fn classify_v6(host: &str) -> Option<&'static str> {
    let host = host.to_ascii_lowercase();
    if let Some(rest) = host.strip_prefix("::ffff:") {
        if let Some(ip) = ipv4(rest) {
            return classify_v4(ip);
        }
        let mut halves = rest.split(':');
        if let (Some(high), Some(low), None) = (halves.next(), halves.next(), halves.next())
            && let (Ok(high), Ok(low)) =
                (u16::from_str_radix(high, 16), u16::from_str_radix(low, 16))
        {
            return classify_v4([
                (high >> 8) as u8,
                (high & 0xff) as u8,
                (low >> 8) as u8,
                (low & 0xff) as u8,
            ]);
        }
    }
    if host == "::"
        || host.starts_with("ff")
        || host.starts_with("fe8")
        || host.starts_with("fe9")
        || host.starts_with("fea")
        || host.starts_with("feb")
        || host.starts_with("fd00:ec2::")
    {
        return Some("never");
    }
    if host == "::1" || host.starts_with("fc") || host.starts_with("fd") {
        return Some("private");
    }
    None
}

/* ---- The move gate: forwarded requests, paused writes ------------------------------------- */

/// The request gate of `services/archive/gate.ts`: a project that is being moved (or has moved)
/// answers here. SDK, store notification and secret-key v2 requests for a forwarded project are
/// proxied to its new server with `x-fullrevenue-moved-to` on the answer; writes to a paused or
/// incoming project wait (SDK 503 with `Retry-After`, v2 423).
pub(crate) async fn forwarding_gate(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let sdk = path == "/v1"
        || path.starts_with("/v1/")
        || path == "/rcbilling"
        || path.starts_with("/rcbilling/");
    let v2 = path.starts_with("/v2/projects/");
    if !sdk && !v2 {
        return next.run(request).await;
    }
    let headers = request.headers().clone();
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_owned();
    let via_key = authorization
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("sk_"));
    // The gate's read is the last use of its connection: release it before `next` runs. Keeping it
    // would make every request hold two connections at once (the gate's and the handler's), and a
    // pool as large as the concurrency limit would starve itself, each handler waiting for a slot
    // its own gate still holds.
    let gate = {
        let Ok(client) = crate::v2::database(&state).await else {
            return next.run(request).await;
        };
        moving_project(&client, &path, &authorization).await
    };
    let Some((project_id, moving)) = gate else {
        return next.run(request).await;
    };
    let write = !matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS");
    // The move's own controls always answer (cancel, the state, exports for the last copy).
    if v2
        && (rest_after_project(&path, &project_id).starts_with("move")
            || rest_after_project(&path, &project_id).starts_with("export"))
    {
        return next.run(request).await;
    }
    // A copy that never finished (a lost import token, a move given up) can still be deleted here.
    if v2
        && moving.move_state.as_deref() == Some("incoming")
        && method.as_str() == "DELETE"
        && path == format!("/v2/projects/{project_id}")
    {
        return next.run(request).await;
    }
    let Some(move_state) = moving.move_state.as_deref() else {
        return next.run(request).await;
    };
    if move_state == "forwarded"
        && let Some(url) = moving.moved_to_url.as_deref()
        && (sdk || via_key)
    {
        if headers.contains_key("x-fullrevenue-forwarded") {
            return json_error(
                StatusCode::LOOP_DETECTED,
                "This project was forwarded in a loop between servers. Check where it moved.",
            );
        }
        let Some(transport) = state.move_transport() else {
            return json_error(
                StatusCode::BAD_GATEWAY,
                "The server this project moved to did not answer. Try again.",
            );
        };
        let mut url = format!("{}{}", url.trim_end_matches('/'), path);
        if let Some(query) = query {
            url.push('?');
            url.push_str(&query);
        }
        let body = if write {
            match to_bytes(request.into_body(), 10 * 1024 * 1024).await {
                Ok(bytes) => bytes.to_vec(),
                Err(_) => {
                    return json_error(StatusCode::BAD_REQUEST, "The request body is too large.");
                }
            }
        } else {
            Vec::new()
        };
        let mut request_headers = Vec::new();
        for (name, value) in &headers {
            let name = name.as_str();
            if name.starts_with("host")
                || name.starts_with("content-length")
                || name.starts_with("connection")
                || name.starts_with("cookie")
                || name.starts_with("accept-encoding")
                || name.starts_with("transfer-encoding")
                || name.starts_with("cf-")
                || name.starts_with("x-forwarded-")
                || name.starts_with("x-real-ip")
            {
                continue;
            }
            if let Ok(value) = value.to_str() {
                request_headers.push((name.to_owned(), value.to_owned()));
            }
        }
        request_headers.push(("x-fullrevenue-forwarded".to_owned(), "1".to_owned()));
        let answer = transport
            .send(crate::move_client::MoveHttpRequest {
                method: method.as_str().to_owned(),
                url: url.clone(),
                headers: request_headers,
                body,
            })
            .await;
        return match answer {
            Ok(answer) => {
                let origin = Url::parse(url.as_str())
                    .map(|url| url.origin().ascii_serialization())
                    .unwrap_or_else(|_| url.clone());
                let mut response = Response::builder().status(answer.status);
                for (name, value) in &answer.headers {
                    let lower = name.to_ascii_lowercase();
                    if lower.starts_with("content-encoding")
                        || lower.starts_with("content-length")
                        || lower.starts_with("transfer-encoding")
                        || lower.starts_with("connection")
                    {
                        continue;
                    }
                    response = response.header(name, value);
                }
                response = response.header("x-fullrevenue-moved-to", origin);
                response
                    .body(axum::body::Body::from(answer.body))
                    .unwrap_or_else(|_| {
                        json_error(StatusCode::BAD_GATEWAY, "The destination answered no body.")
                    })
            }
            Err(_) => json_error(
                StatusCode::BAD_GATEWAY,
                "The server this project moved to did not answer. Try again.",
            ),
        };
    }
    if !write {
        return next.run(request).await;
    }
    if sdk {
        let mut response = json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            if move_state == "forwarded" {
                "This project moved to another server."
            } else {
                "This project is moving to another server. Try again in a minute."
            },
        );
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("60"),
        );
        return response;
    }
    let message = if move_state == "forwarded" {
        format!(
            "This project moved to {}. Make changes there.",
            moving
                .moved_to_url
                .as_deref()
                .and_then(|url| Url::parse(url).ok())
                .map(|url| url.origin().ascii_serialization())
                .unwrap_or_else(|| "another server".to_owned())
        )
    } else if move_state == "incoming" {
        "This project is being copied in from another server. Changes are possible once the move finishes.".to_owned()
    } else {
        "This project is moving to another server. Changes are possible again once the move finishes or is cancelled.".to_owned()
    };
    (
        StatusCode::LOCKED,
        Json(json!({
            "object": "error",
            "type": "resource_locked_error",
            "message": message,
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/move-projects.md",
            "retryable": move_state != "forwarded",
        })),
    )
        .into_response()
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "code": 7110, "message": message }))).into_response()
}

fn rest_after_project<'a>(path: &'a str, project_id: &str) -> &'a str {
    let prefix = format!("/v2/projects/{project_id}/");
    path.strip_prefix(&prefix).unwrap_or("")
}

/// The moving project a request names: the v2 path id, the notification's app, or the SDK key.
async fn moving_project(
    client: &fr_db::Client,
    path: &str,
    authorization: &str,
) -> Option<(String, fr_db::imports::ProjectMoveStateRow)> {
    let project_id = if let Some(rest) = path.strip_prefix("/v2/projects/") {
        rest.split('/').next()?.to_owned()
    } else if let Some(rest) = path.strip_prefix("/v1/notifications/") {
        let app_id = rest.split('/').nth(1)?;
        client
            .query_opt(
                "select project_id from apps where id = $1 limit 1",
                &[&app_id],
            )
            .await
            .ok()??
            .get::<_, String>("project_id")
    } else {
        let key = authorization
            .strip_prefix("Bearer ")
            .or_else(|| authorization.strip_prefix("bearer "))
            .unwrap_or("")
            .trim();
        // `resolveKey(...)?.projectId`: subscriber tokens included.
        crate::sdk::sdk_auth::resolve_key(client, key)
            .await
            .ok()??
            .project_id()
            .to_owned()
    };
    let moving = fr_db::imports::project_move_state(client, &project_id)
        .await
        .ok()??;
    Some((project_id, moving))
}
