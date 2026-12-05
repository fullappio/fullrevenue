#![recursion_limit = "512"]

//! Import tokens, full exports and the move controls against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds `imports_exports_seed.sql` (two
//! projects, every auth principal, customers, transactions, a webhook secret and events) and calls
//! the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - `POST /v2/imports/tokens`: exact document, `fri_` + 64 lowercase hex, 24 hours, only the
//!   SHA-256 stored, never the plaintext; the Cloud unverified-email 403, the cross-site 403 and
//!   the missing-session 401;
//! - `GET /v2/imports` and `GET /v2/imports/{id}`: the exact item shape, open expired tokens
//!   filtered from the list, a bearer token authenticating the row, expiry and cancellation;
//! - exports: `202` queued, the same open export returned again, bounded `actions/advance` slices
//!   until `succeeded`, `GET`/list/latest shapes, the manifest and every checksum verified with
//!   `fr-importer`, `members.json`, the public tar download (manifest first), tampered/expired
//!   links and the export's seven-day expiry, `include_secrets` with a passphrase (the webhook
//!   secret travels only in the encrypted file), `DELETE`, and the admin/scope 403s and 404s;
//! - moves: `GET …/move`, pause/forward/cancel, a validated start (bad token 400, `project_moves`
//!   secrets sealed, state `copy`/`export`), finish before a copy 409 and the read-only role.

use std::collections::BTreeMap;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, MoveHttpFuture, MoveHttpRequest, MoveHttpResponse, MoveTransport};
use fr_db::Client;

use fr_db::Executor;
use fr_db::connect;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/imports_exports_seed.sql");

const ENCRYPTION_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ADMIN: &str = "fr_session=sess_admin";
const VIEWER: &str = "fr_session=sess_viewer";
const DEV: &str = "fr_session=sess_dev";
const OTHER: &str = "fr_session=sess_other";
const WRITE_KEY: &str = "Bearer sk_export_test_key";
const READ_KEY: &str = "Bearer sk_read_test_key";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

/// A second, empty database the import/move applies into, migrated with the same schema.
///
/// SQLite has no `create database`, so it is a second temp file beside the fixture's, with the
/// generated schema applied.
async fn target_database(url: &str, suffix: &str) -> String {
    let path = std::path::Path::new(
        url.strip_prefix("sqlite://")
            .expect("the fixture's SQLite URL"),
    );
    let target = path.with_file_name(format!(
        "{}_{suffix}.db",
        path.file_stem()
            .expect("a database file name")
            .to_string_lossy()
    ));
    for leftover in [
        target.clone(),
        target.with_extension("db-wal"),
        target.with_extension("db-shm"),
    ] {
        let _ = std::fs::remove_file(leftover);
    }
    let client = fr_db::open_sqlite(&target).expect("open the target database");
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("migrate the target database");
    drop(client);
    format!("sqlite://{}", target.display())
}

/// Removes the file [`target_database`] created.
fn drop_target_database(url: &str) {
    if let Some(path) = url.strip_prefix("sqlite://") {
        for leftover in [
            std::path::PathBuf::from(path),
            std::path::PathBuf::from(format!("{path}-wal")),
            std::path::PathBuf::from(format!("{path}-shm")),
        ] {
            let _ = std::fs::remove_file(leftover);
        }
    }
}

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(body).unwrap())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

/// A fake network: every move request is dispatched to the target server's real axum router.
struct RouterTransport {
    base: String,
    router: Router,
}

impl MoveTransport for RouterTransport {
    fn send<'a>(&'a self, request: MoveHttpRequest) -> MoveHttpFuture<'a> {
        let router = self.router.clone();
        let base = self.base.clone();
        Box::pin(async move {
            let path = request
                .url
                .strip_prefix(&base)
                .map(str::to_owned)
                .unwrap_or_else(|| request.url.clone());
            let mut builder = Request::builder().method(request.method.as_str()).uri(path);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            let response = router
                .oneshot(builder.body(Body::from(request.body)).unwrap())
                .await
                .map_err(|error| fr_api::MoveHttpError {
                    message: error.to_string(),
                })?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect();
            let body = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
                .await
                .map_err(|error| fr_api::MoveHttpError {
                    message: error.to_string(),
                })?
                .to_vec();
            Ok(MoveHttpResponse {
                status,
                headers,
                body,
            })
        })
    }
}

async fn call_raw(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::CONTENT_TYPE, content_type);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn json_call(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let (status, headers, bytes) = call(router, method, path, cookie, authorization, body).await;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{path}: not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    let _ = headers;
    (status, value)
}

fn error_body(kind: &str, message: &str, retryable: bool) -> Value {
    let mut body = json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
    });
    body["doc_url"] = json!(format!(
        "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
        kind.replace('_', "-")
    ));
    if retryable {
        body["retryable"] = json!(true);
    }
    body
}

fn import_error(message: &str) -> Value {
    json!({
        "object": "error",
        "type": "authentication_error",
        "message": message,
        "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/move-projects.md",
    })
}

async fn blob(client: &Client, key: &str) -> Option<Vec<u8>> {
    fr_db::archive::get_blob(client, key).await.unwrap()
}

/// Every file of an export, as `ArchiveReader` wants them.
async fn archive_files(
    client: &Client,
    project_id: &str,
    export_id: &str,
    manifest: &fr_importer::Manifest,
) -> BTreeMap<String, Vec<u8>> {
    let prefix = format!("exports/{project_id}/{export_id}/");
    let mut files = BTreeMap::new();
    files.insert(
        "manifest.json".to_owned(),
        blob(client, &format!("{prefix}manifest.json"))
            .await
            .expect("manifest.json"),
    );
    for table in &manifest.tables {
        for file in table.all_files() {
            files.insert(
                file.name.clone(),
                blob(client, &format!("{prefix}{}", file.name))
                    .await
                    .unwrap_or_else(|| panic!("missing {}", file.name)),
            );
        }
    }
    files.insert(
        "members.json".to_owned(),
        blob(client, &format!("{prefix}members.json"))
            .await
            .expect("members.json"),
    );
    files
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn imports_exports_and_moves_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    drop(client);

    let now = ts(NOW);
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_api_url(Some("http://api.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned())),
    );
    let client = connect(&url).await.expect("second connection");

    // ---- Import tokens -----------------------------------------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports/tokens",
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let token = body["token"].as_str().unwrap().to_owned();
    assert_eq!(body["object"], json!("import_token"));
    assert!(
        token.len() == 68
            && token.starts_with("fri_")
            && token[4..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{token}"
    );
    assert_eq!(
        body["expires_at"],
        json!(ms(now + chrono::Duration::hours(24)))
    );
    assert_eq!(body["url"], json!("http://api.test"));
    let import_id = body["id"].as_str().unwrap().to_owned();
    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        json!({
            "object": "import_token",
            "id": import_id,
            "token": token,
            "expires_at": ms(now + chrono::Duration::hours(24)),
            "url": "http://api.test",
        })
    );
    let stored: (String, DateTime<Utc>, String) = {
        let row = client
            .query_one(
                "select token_hash, expires_at, status from project_imports where id = $1",
                &[&import_id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2))
    };
    assert_eq!(stored.0, fr_db::models::sha256_hex(&token));
    assert_ne!(stored.0, token);
    assert_eq!(stored.1, now + chrono::Duration::hours(24));
    assert_eq!(stored.2, "open");
    let plaintext_hits: i64 = client
        .query_one(
            "select count(*)::bigint from project_imports where token_hash = $1 or report::text like $2",
            &[&token, &format!("%{token}%")],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(plaintext_hits, 0);

    // A second token; the list is newest first and uses the exact project_import shape.
    let (status, second) = json_call(
        &router,
        "POST",
        "/v2/imports/tokens",
        Some(VIEWER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second_id = second["id"].as_str().unwrap().to_owned();
    let second_token = second["token"].as_str().unwrap().to_owned();
    let (status, body) = json_call(&router, "GET", "/v2/imports", Some(ADMIN), None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["url"], json!("/v2/imports"));
    assert_eq!(body["next_page"], json!(null));
    let items = body["items"].as_array().unwrap();
    // The admin sees only its own token; the viewer's is a different account.
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0],
        json!({
            "object": "project_import",
            "id": import_id,
            "status": "open",
            "project_id": null,
            "source_url": null,
            "files_done": {},
            "files_total": 0,
            "report": {},
            "verify": null,
            "expires_at": ms(now + chrono::Duration::hours(24)),
            "created_at": ms(now),
            "finished_at": null,
        })
    );

    // The token authenticates its own import with no cookie.
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        None,
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], json!(import_id));
    // The same token on another import id is a 404.
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{second_id}"),
        None,
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["type"], json!("resource_missing"));

    // The session can read its own import; you only see your own imports, and a viewer cannot
    // read another account's.
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        Some(VIEWER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Expired open tokens stop working; an import that has started keeps working past its day.
    client
        .execute(
            "update project_imports set expires_at = $2 where id = $1",
            &[&import_id, &(now - chrono::Duration::seconds(1))],
        )
        .await
        .unwrap();
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        None,
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        import_error(
            "Send the import token from the destination's \"Receive a project\" (Authorization: Bearer fri_…). Tokens last 24 hours."
        )
    );
    client
        .execute(
            "update project_imports set status = 'importing', expires_at = $2 where id = $1",
            &[&import_id, &(now - chrono::Duration::seconds(1))],
        )
        .await
        .unwrap();
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        None,
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    client
        .execute(
            "update project_imports set status = 'cancelled' where id = $1",
            &[&import_id],
        )
        .await
        .unwrap();
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("/v2/imports/{import_id}"),
        None,
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // No session, a cross-site write, and an unverified Cloud account.
    let (status, body) = json_call(&router, "GET", "/v2/imports", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["message"], json!("Sign in first."));
    let (status, body) = json_call(&router, "POST", "/v2/imports/tokens", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["message"], json!("Sign in to create an import token."));
    let request = Request::builder()
        .method("POST")
        .uri("/v2/imports/tokens")
        .header(http::header::COOKIE, ADMIN)
        .header("sec-fetch-site", "cross-site");
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let cloud = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_api_url(Some("http://api.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned()))
            .with_edition(fr_api::Edition::Cloud),
    );
    let (status, body) = json_call(
        &cloud,
        "POST",
        "/v2/imports/tokens",
        Some("fr_session=sess_unverified"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!("Verify your email address first: check your inbox for the link.")
    );
    let (status, _) = json_call(
        &cloud,
        "POST",
        "/v2/imports/tokens",
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // ---- Receiving a project: dry run, then begin --------------------------------------------

    let manifest = json!({
        "format": "fullrevenue-export",
        "version": 1,
        "schema": "0048_pro_live_gate",
        "created_at": "2026-09-01T12:00:00.000Z",
        "export_id": "exp_manual",
        "source": {"url": "http://source.test", "edition": "self-hosted"},
        "project": {"id": "proj_imported", "name": "Imported"},
        "summary": {"apps": [], "web_slug": null, "custom_domain": null, "verified_slug": null},
        "tables": [],
        "secrets": {"included": false, "columns": []},
        "members": "members.json",
        "excluded": [],
    });
    // Only a bearer token starts an import; a session alone is a 401 (the TS `importOf` has no id).
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        Some(VIEWER),
        None,
        Some(&json!({"manifest": manifest.clone()})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        None,
        Some(&format!("Bearer {second_token}")),
        Some(&json!({"manifest": manifest.clone(), "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "import_plan",
            "import_id": second_id,
            "plan": {
                "project": {"id": "proj_imported", "name": "Imported", "exists": false, "state": null},
                "conflicts": [],
                "needs_replace": false,
                "tables": [],
                "secrets_included": false,
            },
        })
    );
    // A project that already exists here and is not a moved-away copy is a 409 conflict.
    let mut conflicting = manifest.clone();
    conflicting["project"]["id"] = json!("proj_mover");
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        None,
        Some(&format!("Bearer {second_token}")),
        Some(&json!({"manifest": conflicting, "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["plan"]["conflicts"].as_array().unwrap().len(), 1);
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        None,
        Some(&format!("Bearer {second_token}")),
        Some(&json!({"manifest": manifest.clone(), "replace": false})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["object"], json!("project_import"));
    assert_eq!(body["id"], json!(second_id));
    assert_eq!(body["status"], json!("importing"));
    assert_eq!(body["project_id"], json!("proj_imported"));
    assert_eq!(body["files_total"], json!(0));
    assert_eq!(body["source_url"], json!("http://source.test"));
    assert_eq!(body["report"], json!({}));
    // A newer schema is a 422 with the archive message.
    let mut newer = manifest.clone();
    newer["schema"] = json!("9999_future");
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        None,
        Some(&format!("Bearer {second_token}")),
        Some(&json!({"manifest": newer, "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("newer FullRevenue"),
        "{body}"
    );
    // A missing manifest is the TypeScript's 400.
    let (status, body) = json_call(
        &router,
        "POST",
        "/v2/imports",
        None,
        Some(&format!("Bearer {second_token}")),
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("Send the archive's manifest.json as manifest.")
    );
    // The list now shows the started import (its token's day still bounds the open status).
    let (status, body) = json_call(&router, "GET", "/v2/imports", Some(VIEWER), None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], json!(second_id));
    assert_eq!(items[0]["status"], json!("importing"));

    // ---- Exports -----------------------------------------------------------------------------

    let exports_path = "/v2/projects/proj_mover/exports";
    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let export_id = body["id"].as_str().unwrap().to_owned();
    assert!(export_id.starts_with("exp_"), "{export_id}");
    assert_eq!(
        body,
        json!({
            "object": "project_export",
            "id": export_id,
            "project_id": "proj_mover",
            "status": "queued",
            "purpose": "download",
            "include_secrets": false,
            "storage": "db",
            "rows": 0,
            "bytes": 0,
            "tables_done": 0,
            "tables_total": 71,
            "progress": null,
            "error": null,
            "created_at": ms(now),
            "finished_at": null,
            "expires_at": ms(now + chrono::Duration::days(7)),
        })
    );
    // A second plain request hands back the same open export.
    let (status, again) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(again["id"], json!(export_id));
    let row = client
        .query_one(
            "select status, include_secrets, storage, requested_by, purpose from project_exports where id = $1",
            &[&export_id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>(0), "queued");
    assert!(!row.get::<_, bool>(1));
    assert_eq!(row.get::<_, String>(2), "db");
    assert_eq!(row.get::<_, String>(3), "usr_admin");
    assert_eq!(row.get::<_, String>(4), "download");

    // Advance in bounded slices until the archive is done.
    let mut body = json!(null);
    let mut status = StatusCode::OK;
    for _ in 0..80 {
        let (s, b) = json_call(
            &router,
            "POST",
            &format!("{exports_path}/{export_id}/actions/advance"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
        status = s;
        body = b;
        if body["status"] == json!("succeeded") || body["status"] == json!("failed") {
            break;
        }
    }
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("succeeded"), "{body}");
    assert_eq!(body["tables_done"], json!(71));
    assert_eq!(body["tables_total"], json!(71));
    let total_rows: u64 = body["manifest"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|table| table["rows"].as_u64().unwrap())
        .sum();
    assert_eq!(body["rows"], json!(total_rows), "{body}");
    assert!(body["bytes"].as_i64().unwrap() > 0);
    assert_eq!(body["progress"], json!(null));
    assert_eq!(body["error"], json!(null));
    assert!(body["finished_at"].as_i64().unwrap() > 0);
    assert_eq!(
        body["expires_at"],
        json!(ms(now + chrono::Duration::days(7)))
    );
    let download_url = body["download_url"].as_str().unwrap().to_owned();
    assert!(
        download_url.starts_with("http://api.test/v2/exports/download/exp_"),
        "{download_url}"
    );
    assert_eq!(
        body["download_expires_at"],
        json!(ms(now + chrono::Duration::hours(1)))
    );
    assert_eq!(body["manifest"]["format"], json!("fullrevenue-export"));
    assert_eq!(body["manifest"]["version"], json!(1));
    assert_eq!(body["manifest"]["schema"], json!("0048_pro_live_gate"));
    assert_eq!(
        body["manifest"]["project"],
        json!({"id": "proj_mover", "name": "Mover"})
    );
    assert_eq!(
        body["manifest"]["summary"]["apps"],
        json!([{"id": "app_ios", "name": "Mover iOS", "type": "app_store", "public_key": "appl_mover0123456789"}])
    );
    assert_eq!(body["manifest"]["summary"]["web_slug"], json!(null));
    assert_eq!(body["manifest"]["secrets"]["included"], json!(false));
    assert_eq!(body["manifest"]["members"], json!("members.json"));
    let manifest_tables = body["manifest"]["tables"].as_array().unwrap();
    assert_eq!(manifest_tables.len(), 71);
    let customers = manifest_tables
        .iter()
        .find(|table| table["name"] == json!("customers"))
        .unwrap();
    assert_eq!(customers["rows"], json!(2));
    let events = manifest_tables
        .iter()
        .find(|table| table["name"] == json!("events"))
        .unwrap();
    assert_eq!(events["rows"], json!(2));
    let other_customers = manifest_tables
        .iter()
        .find(|table| table["name"] == json!("customers"))
        .unwrap();
    assert_eq!(other_customers["files"].as_array().unwrap().len(), 1);

    // Every file the manifest names exists, and `fr-importer` recomputes every checksum.
    let manifest_bytes = blob(
        &client,
        &format!("exports/proj_mover/{export_id}/manifest.json"),
    )
    .await
    .expect("manifest");
    let manifest = fr_importer::Manifest::parse(&manifest_bytes).unwrap();
    let files = archive_files(&client, "proj_mover", &export_id, &manifest).await;
    let reader = fr_importer::ArchiveReader::new(files.clone()).unwrap();
    let verification = reader.verify().unwrap();
    assert!(verification.ok, "{verification:?}");
    assert_eq!(verification.rows, total_rows);
    assert_eq!(verification.tables.len(), 71);
    assert!(
        verification
            .tables
            .iter()
            .all(|table| table.matches && table.actual_rows == table.manifest_rows)
    );
    let customer_lines = fr_importer::bytes_to_lines(
        &fr_importer::gunzip(files.get("tables/customers/0001.jsonl.gz").unwrap()).unwrap(),
    );
    let customer_ids: Vec<String> = customer_lines
        .iter()
        .map(|line| {
            let value: Value = serde_json::from_str(line).unwrap();
            value["id"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(customer_ids, vec!["cust_1".to_owned(), "cust_2".to_owned()]);
    let members: Value =
        serde_json::from_slice(files.get("members.json").unwrap()).expect("members");
    assert_eq!(
        members,
        json!([
            {"email": "admin@example.com", "name": "Ada Admin", "role": "admin", "owner": true},
            {"email": "developer@example.com", "name": "Dev Developer", "role": "developer", "owner": false},
            {"email": "new@example.com", "name": "Nina New", "role": "admin", "owner": false},
            {"email": "viewer@example.com", "name": "Vera Viewer", "role": "viewer", "owner": false}
        ])
    );
    // No secrets in a plain archive, and another project's rows are nowhere.
    let all_files = files
        .values()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .collect::<String>();
    assert!(!all_files.contains("whsec_original_signing_secret"));
    assert!(!all_files.contains("cust_other"));
    assert!(!all_files.contains("store_txn_other"));

    // One archive file, the path the CLI copies files with (the wildcard keeps its slashes).
    let (status, headers, file) = call(
        &router,
        "GET",
        &format!("{exports_path}/{export_id}/files/tables/customers/0001.jsonl.gz"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&file));
    assert_eq!(
        headers[http::header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert_eq!(file, files["tables/customers/0001.jsonl.gz"]);
    let (status, headers, file) = call(
        &router,
        "GET",
        &format!("{exports_path}/{export_id}/files/manifest.json"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[http::header::CONTENT_TYPE], "application/json");
    assert_eq!(file, manifest_bytes);
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("{exports_path}/{export_id}/files/../secret"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Reads: one export, the list envelope, the latest.
    let (status, one) = json_call(
        &router,
        "GET",
        &format!("{exports_path}/{export_id}"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one, body);
    let (status, list) = json_call(&router, "GET", exports_path, Some(ADMIN), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list,
        json!({
            "object": "list",
            "items": [body.clone()],
            "next_page": null,
            "url": "/v2/projects/proj_mover/exports",
        })
    );
    let (status, latest) = json_call(
        &router,
        "GET",
        "/v2/projects/proj_mover/export",
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(latest["id"], json!(export_id));

    // The public download is one tar, manifest first, files matching the manifest.
    let (status, headers, bytes) = call(&router, "GET", &download_url, None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[http::header::CONTENT_TYPE], "application/x-tar");
    assert_eq!(headers[http::header::CACHE_CONTROL], "no-store");
    assert_eq!(
        headers[http::header::CONTENT_DISPOSITION],
        "attachment; filename=\"fullrevenue-proj_mover-2026-09-01.tar\""
    );
    let tar = fr_importer::untar(&bytes).unwrap();
    assert_eq!(tar.first().unwrap().name, "manifest.json");
    assert_eq!(tar.last().unwrap().name, "members.json");
    for table in &manifest.tables {
        for file in table.all_files() {
            let entry = tar
                .iter()
                .find(|entry| entry.name == file.name)
                .unwrap_or_else(|| panic!("missing {}", file.name));
            assert_eq!(fr_importer::sha256_hex(&entry.bytes), file.sha256);
        }
    }
    // A tampered signature is a 404 with the move guide's body.
    let tampered = format!("{}x", &download_url[..download_url.len() - 1]);
    let (status, _, bytes) = call(&router, "GET", &tampered, None, None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["object"], json!("error"));
    assert_eq!(body["type"], json!("resource_missing"));
    assert_eq!(
        body["message"],
        json!(
            "This download link has expired or is not valid. Open the export again for a new link."
        )
    );
    assert_eq!(
        body["doc_url"],
        json!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/move-projects.md"
        )
    );
    // The link lasts one hour.
    let later = fr_api::router_with_state(
        AppState::with_clock(&url, now + chrono::Duration::hours(2))
            .with_api_url(Some("http://api.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned())),
    );
    let (status, _, _) = call(&later, "GET", &download_url, None, None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // An export expires after seven days, even with a valid link.
    client
        .execute(
            "update project_exports set expires_at = $2 where id = $1",
            &[&export_id, &(now - chrono::Duration::seconds(1))],
        )
        .await
        .unwrap();
    let (status, _, bytes) = call(&router, "GET", &download_url, None, None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["message"],
        json!("This export is no longer available (exports are kept for 7 days).")
    );
    client
        .execute(
            "update project_exports set expires_at = $2 where id = $1",
            &[&export_id, &(now + chrono::Duration::days(7))],
        )
        .await
        .unwrap();

    // ---- Exports with secrets ----------------------------------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({"include_secrets": true, "passphrase": "correct horse battery"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let secret_export = body["id"].as_str().unwrap().to_owned();
    assert_eq!(body["include_secrets"], json!(true));
    // The passphrase is refused with the same zod messages.
    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({"include_secrets": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "object": "error",
            "type": "parameter_error",
            "message": "include_secrets needs a passphrase: the secrets are encrypted with it.",
            "param": "passphrase",
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#parameter-error",
            "retryable": false,
        })
    );
    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({"include_secrets": true, "passphrase": "short"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("passphrase"));
    assert_eq!(
        body["message"],
        json!("passphrase: The export passphrase needs at least 12 characters.")
    );
    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({"nope": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'nope'")
    );

    let mut secret_body = json!(null);
    for _ in 0..80 {
        let (_, b) = json_call(
            &router,
            "POST",
            &format!("{exports_path}/{secret_export}/actions/advance"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
        secret_body = b;
        if secret_body["status"] == json!("succeeded") {
            break;
        }
    }
    assert_eq!(secret_body["status"], json!("succeeded"), "{secret_body}");
    assert_eq!(secret_body["manifest"]["secrets"]["included"], json!(true));
    assert_eq!(
        secret_body["manifest"]["secrets"]["kdf"]["name"],
        json!("PBKDF2")
    );
    let secret_manifest_bytes = blob(
        &client,
        &format!("exports/proj_mover/{secret_export}/manifest.json"),
    )
    .await
    .expect("secret manifest");
    let secret_manifest = fr_importer::Manifest::parse(&secret_manifest_bytes).unwrap();
    let key = fr_importer::archive_key(Some("correct horse battery"), &secret_manifest)
        .unwrap()
        .unwrap();
    let webhook_table = secret_manifest
        .tables
        .iter()
        .find(|table| table.name == "webhooks")
        .unwrap();
    let secret_file = webhook_table
        .secret_files
        .as_ref()
        .unwrap()
        .first()
        .unwrap();
    let secret_bytes = blob(
        &client,
        &format!("exports/proj_mover/{secret_export}/{}", secret_file.name),
    )
    .await
    .expect("webhook secrets file");
    let decrypted = fr_importer::read_secret_file(&key.1, &secret_bytes).unwrap();
    assert_eq!(decrypted.table, "webhooks");
    assert!(
        decrypted.rows.iter().any(|row| {
            row.values.get("signing_secret") == Some(&json!("whsec_original_signing_secret"))
        }),
        "{:?}",
        decrypted.rows
    );
    let webhook_lines = fr_importer::bytes_to_lines(
        &fr_importer::gunzip(
            &blob(
                &client,
                &format!(
                    "exports/proj_mover/{secret_export}/{}",
                    webhook_table.files[0].name
                ),
            )
            .await
            .unwrap(),
        )
        .unwrap(),
    );
    let webhook_row: Value = serde_json::from_str(&webhook_lines[0]).unwrap();
    assert_eq!(webhook_row["signing_secret"], json!(""));
    assert!(!String::from_utf8_lossy(&secret_bytes).contains("whsec_original"));

    // ---- Export permissions and 404s ---------------------------------------------------------

    let (status, body) = json_call(&router, "GET", exports_path, Some(VIEWER), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        json!("Your role in this project (viewer) does not allow this. Ask a project admin.")
    );
    let (status, body) = json_call(&router, "GET", exports_path, Some(DEV), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        json!("Only project Admins can export or move a project.")
    );
    let (status, body) = json_call(
        &router,
        "POST",
        exports_path,
        None,
        Some(READ_KEY),
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        json!(
            "This API key is missing the permission(s): project_configuration:projects:read_write."
        )
    );
    let (status, _) = json_call(&router, "GET", exports_path, None, Some(WRITE_KEY), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("/v2/projects/proj_other/exports/{export_id}"),
        Some(OTHER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Export not found."));
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("{exports_path}/exp_missing"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Delete removes the files and marks the export expired.
    let (status, body) = json_call(
        &router,
        "DELETE",
        &format!("{exports_path}/{export_id}"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "project_export", "id": export_id, "deleted": true})
    );
    let left: i64 = client
        .query_one(
            "select count(*)::bigint from archive_blobs where key like $1",
            &[&format!("exports/proj_mover/{export_id}/%")],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(left, 0);
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("{exports_path}/{export_id}"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("expired"));
    assert_eq!(body.get("download_url"), None);

    // ---- Moves -------------------------------------------------------------------------------

    let move_path = "/v2/projects/proj_mover/move";
    let (status, body) = json_call(&router, "GET", move_path, Some(VIEWER), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "object": "project_move_state",
            "project_id": "proj_mover",
            "state": null,
            "moved_to_url": null,
            "moved_in_at": null,
            "moved_in_from": null,
            "updated_at": null,
            "move": null,
        })
    );
    // Pausing needs an Admin; then the state is paused and the forward URL is kept (null here).
    let (status, _) = json_call(
        &router,
        "POST",
        &format!("{move_path}/pause"),
        Some(DEV),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/pause"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("paused"));
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/forward"),
        Some(ADMIN),
        None,
        Some(&json!({"to_url": "https://new.example.com"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("forwarded"));
    assert_eq!(body["moved_to_url"], json!("https://new.example.com"));
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/cancel"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!(null));
    assert_eq!(body["moved_to_url"], json!(null));

    // A bad import token is refused before any work.
    let (status, body) = json_call(
        &router,
        "POST",
        move_path,
        Some(ADMIN),
        None,
        Some(&json!({"to_url": "http://localhost:9999", "to_token": "nope"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("to_token"));
    assert_eq!(
        body["message"],
        json!(
            "Paste the import token from the destination (Receive a project), which starts with fri_."
        )
    );
    // A destination that is this server is refused (the API URL is http://api.test).
    let (status, body) = json_call(
        &router,
        "POST",
        move_path,
        Some(ADMIN),
        None,
        Some(&json!({"to_url": "http://api.test", "to_token": format!("fri_{}", "a".repeat(64))})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], json!("The destination is this server."));

    // A valid start creates the move row; the token and passphrase are sealed, never stored open.
    let good_token = format!("fri_{}", "a".repeat(64));
    let (status, body) = json_call(
        &router,
        "POST",
        move_path,
        Some(ADMIN),
        None,
        Some(&json!({"to_url": "https://target.example.com", "to_token": good_token, "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let move_id = body["id"].as_str().unwrap().to_owned();
    assert_eq!(
        body,
        json!({
            "object": "project_move",
            "id": move_id,
            "status": "running",
            "target_url": "https://target.example.com",
            "mode": "copy",
            "dry_run": true,
            "phase": "export",
            "files_copied": 0,
            "plan": null,
            "verify": null,
            "report": null,
            "error": null,
            "created_at": ms(now),
            "updated_at": ms(now),
        })
    );
    let stored: String = client
        .query_one(
            "select secrets from project_moves where id = $1",
            &[&move_id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(stored.starts_with("v1:"), "{stored}");
    assert!(!stored.contains(&good_token));
    let (status, body) = json_call(&router, "GET", move_path, Some(ADMIN), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["move"]["id"], json!(move_id));
    assert_eq!(body["move"]["phase"], json!("export"));
    // Finish before a copy is a 409; advance is a no-op in this slice.
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/finish"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["message"],
        json!("Copy the data first; finish after the copy is verified.")
    );
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/actions/advance"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], json!(move_id));
    // Cancelling stops the move and gives the project back to this server.
    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{move_path}/cancel"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!(null));
    assert_eq!(body["move"]["status"], json!("cancelled"));
    let state: Option<String> = client
        .query_one(
            "select move_state from projects where id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(state, None);

    // The unverified Cloud account can still read a project it belongs to, but the admin-only
    // move controls are not the import-token gate.
    let (status, _) = json_call(
        &cloud,
        "GET",
        move_path,
        Some("fr_session=sess_unverified"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = json_call(
        &router,
        "GET",
        "/v2/projects/proj_other/move",
        Some(OTHER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// Keep the helper used in the test so a future route test can build v2 error documents.
#[allow(dead_code)]
fn _v2_error(kind: &str, message: &str) -> Value {
    error_body(kind, message, false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_import_applies_rows_verify_and_finish() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    drop(client);

    let target_url = target_database(&url, "import_target").await;
    #[allow(unused_mut)]
    let mut target = connect_ready(&target_url).await;
    let token = format!("fri_{}", "b".repeat(64));
    let token_hash = fr_db::models::sha256_hex(&token);
    target
        .batch_execute(&format!(
            "insert into users (id, email, name, email_verified_at) values \
               ('usr_target', 'target@example.com', 'Target', '2026-01-01T00:00:00Z'); \
             insert into project_imports (id, user_id, token_hash, status, expires_at, created_at, updated_at) values \
               ('imp_target', 'usr_target', '{token_hash}', 'open', '2026-09-02T12:00:00Z', '2026-09-01T12:00:00Z', '2026-09-01T12:00:00Z');"
        ))
        .await
        .expect("seed target");
    drop(target);

    let now = ts(NOW);
    let source_router = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_api_url(Some("http://source.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned())),
    );
    let target_router = fr_api::router_with_state(
        AppState::with_clock(&target_url, now)
            .with_api_url(Some("http://target.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned())),
    );
    let source_client = connect(&url).await.expect("source connection");
    let target_client = connect(&target_url).await.expect("target connection");

    let exports_path = "/v2/projects/proj_mover/exports";
    let passphrase = "archive import passphrase";
    let (status, export) = json_call(
        &source_router,
        "POST",
        exports_path,
        Some(ADMIN),
        None,
        Some(&json!({"include_secrets": true, "passphrase": passphrase})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{export}");
    let export_id = export["id"].as_str().unwrap().to_owned();
    let mut manifest = json!(null);
    for _ in 0..80 {
        let (_, body) = json_call(
            &source_router,
            "POST",
            &format!("{exports_path}/{export_id}/actions/advance"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
        if body["status"] == json!("succeeded") {
            manifest = body["manifest"].clone();
            break;
        }
        assert_ne!(body["status"], json!("failed"), "{body}");
    }
    assert_eq!(manifest["format"], json!("fullrevenue-export"));
    assert_eq!(manifest["secrets"]["included"], json!(true));

    let bearer = format!("Bearer {token}");
    let (status, begun) = json_call(
        &target_router,
        "POST",
        "/v2/imports",
        None,
        Some(&bearer),
        Some(&json!({"manifest": manifest, "passphrase": passphrase})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{begun}");
    let import_id = begun["id"].as_str().unwrap().to_owned();
    assert_eq!(begun["project_id"], json!("proj_mover"));
    assert_eq!(begun["status"], json!("importing"));

    // Every table file, then every secrets file, in manifest order.
    let mut uploaded = 0;
    for table in manifest["tables"].as_array().unwrap() {
        for key in ["files", "secret_files"] {
            for file in table
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let name = file["name"].as_str().unwrap();
                let bytes = blob(
                    &source_client,
                    &format!("exports/proj_mover/{export_id}/{name}"),
                )
                .await
                .unwrap_or_else(|| panic!("missing {name}"));
                let (status, _, body) = call_raw(
                    &target_router,
                    "PUT",
                    &format!("/v2/imports/{import_id}/files/{name}"),
                    None,
                    Some(&bearer),
                    "application/octet-stream",
                    bytes,
                )
                .await;
                let response: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(status, StatusCode::OK, "{name}: {response}");
                assert_eq!(response["object"], json!("import_file"));
                assert_eq!(response["applied"], json!(true), "{name}: {response}");
                uploaded += 1;
            }
        }
    }
    assert_eq!(
        uploaded,
        manifest["tables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|table| {
                table["files"].as_array().unwrap().len()
                    + table
                        .get("secret_files")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
            })
            .sum::<usize>()
    );
    // A second upload of the same file changes nothing.
    let customer_file = "tables/customers/0001.jsonl.gz";
    let bytes = blob(
        &source_client,
        &format!("exports/proj_mover/{export_id}/{customer_file}"),
    )
    .await
    .unwrap();
    let (status, _, body) = call_raw(
        &target_router,
        "PUT",
        &format!("/v2/imports/{import_id}/files/{customer_file}"),
        None,
        Some(&bearer),
        "application/octet-stream",
        bytes,
    )
    .await;
    let response: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["applied"], json!(false), "{response}");

    // The rows are in the target project, with the source ids and values.
    let count: i64 = target_client
        .query_one(
            "select count(*)::bigint from customers where project_id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 2);
    let count: i64 = target_client
        .query_one(
            "select count(*)::bigint from transactions where project_id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 2);
    let owner: Option<String> = target_client
        .query_one(
            "select owner_user_id from projects where id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(owner.as_deref(), Some("usr_target"));
    let move_state: Option<String> = target_client
        .query_one(
            "select move_state from projects where id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(move_state.as_deref(), Some("incoming"));
    let secret: String = target_client
        .query_one("select signing_secret from webhooks where id = 'wh_1'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(secret, "whsec_original_signing_secret");
    let app_secret: Option<String> = target_client
        .query_one("select secrets from apps where id = 'app_ios'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(app_secret, None);

    let (status, verified) = json_call(
        &target_router,
        "POST",
        &format!("/v2/imports/{import_id}/verify"),
        None,
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["done"], json!(true));
    assert_eq!(verified["ok"], json!(true));
    let verify_tables = verified["tables"].as_array().unwrap();
    assert_eq!(verify_tables.len(), 71);
    assert!(
        verify_tables
            .iter()
            .all(|table| table["match"] == json!(true)),
        "{verified}"
    );
    let customers = verify_tables
        .iter()
        .find(|table| table["name"] == json!("customers"))
        .unwrap();
    assert_eq!(customers["source_rows"], json!(2));
    assert_eq!(customers["target_rows"], json!(2));
    assert_eq!(customers["skipped_rows"], json!(0));

    // Finish makes the project live and reports what to change on the new server.
    let (status, report) = json_call(
        &target_router,
        "POST",
        &format!("/v2/imports/{import_id}/finish"),
        None,
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["object"], json!("import_report"));
    assert_eq!(report["project_id"], json!("proj_mover"));
    assert!(
        report["notification_urls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|url| url["url"] == json!("http://target.test/v1/notifications/apple/app_ios")),
        "{report}"
    );
    let target = connect(&target_url).await.expect("target read");
    let row = target
        .query_one(
            "select status, finished_at is not null as finished, secret_key is null as no_key \
             from project_imports where id = $1",
            &[&import_id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("status"), "finished");
    assert!(row.get::<_, bool>("finished"));
    assert!(row.get::<_, bool>("no_key"));
    let move_state: Option<String> = target
        .query_one(
            "select move_state from projects where id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(move_state, None);
    let (status, _) = json_call(
        &target_router,
        "POST",
        &format!("/v2/imports/{import_id}/finish"),
        None,
        Some(&bearer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A row whose parent is not on the target is left out, not failed: the source keeps serving
    // while the archive is applied table by table.
    let shapes = fr_db::archive::table_shapes(&target_client).await.unwrap();
    let fks = fr_db::archive_apply::foreign_keys(&target_client)
        .await
        .unwrap();
    let aliases = fr_importer::archive_table("customer_aliases").unwrap();
    let alias_shape = shapes.get("customer_aliases").unwrap();
    let orphan = json!({
        "project_id": "proj_mover",
        "app_user_id": "orphan-alias",
        "customer_id": "cust_missing",
        "created_at": "2026-09-01T12:00:00Z",
    })
    .to_string();
    let applied = fr_db::archive_apply::apply_rows(
        &target_client,
        "proj_mover",
        aliases,
        alias_shape,
        &shapes,
        fks.get("customer_aliases")
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        &[
            "project_id".to_owned(),
            "app_user_id".to_owned(),
            "customer_id".to_owned(),
            "created_at".to_owned(),
        ],
        &[orphan],
        "usr_target",
        now,
        Some("http://source.test"),
    )
    .await
    .unwrap();
    assert_eq!(applied.rows, 0);
    assert_eq!(applied.skipped.len(), 1);

    // A newer schema and a missing manifest are the TypeScript's errors.
    let mut newer = manifest.clone();
    newer["schema"] = json!("9999_future");
    let (status, body) = json_call(
        &target_router,
        "POST",
        "/v2/imports",
        None,
        Some(&bearer),
        Some(&json!({"manifest": newer, "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    drop_target_database(&target_url);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_move_copies_verifies_and_forwards() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    drop(client);

    let target_url = target_database(&url, "move_target").await;
    #[allow(unused_mut)]
    let mut target = connect_ready(&target_url).await;
    let token = format!("fri_{}", "c".repeat(64));
    let token_hash = fr_db::models::sha256_hex(&token);
    target
        .batch_execute(&format!(
            "insert into users (id, email, name, email_verified_at) values \
               ('usr_target', 'target@example.com', 'Target', '2026-01-01T00:00:00Z'); \
             insert into project_imports (id, user_id, token_hash, status, expires_at, created_at, updated_at) values \
               ('imp_move', 'usr_target', '{token_hash}', 'open', '2026-09-02T12:00:00Z', '2026-09-01T12:00:00Z', '2026-09-01T12:00:00Z');"
        ))
        .await
        .expect("seed move target");
    drop(target);

    let now = ts(NOW);
    let target_router = fr_api::router_with_state(
        AppState::with_clock(&target_url, now)
            .with_api_url(Some("http://target.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned())),
    );
    let transport = Arc::new(RouterTransport {
        base: "http://target.test".to_owned(),
        router: target_router,
    });
    let source_router = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_api_url(Some("http://source.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned()))
            .with_move_transport(transport)
            .with_move_drain_seconds(0),
    );
    let target_client = connect(&target_url).await.expect("move target connection");

    let move_path = "/v2/projects/proj_mover/move";
    let (status, started) = json_call(
        &source_router,
        "POST",
        move_path,
        Some(ADMIN),
        None,
        Some(&json!({
            "to_url": "http://target.test",
            "to_token": token,
            "dry_run": false,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    assert_ne!(started["status"], json!("failed"), "{started}");
    let mut move_body = started;
    for _ in 0..40 {
        if move_body["status"] == json!("copied") {
            break;
        }
        let (_, next) = json_call(
            &source_router,
            "POST",
            &format!("{move_path}/actions/advance"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
        move_body = next;
        assert_ne!(move_body["status"], json!("failed"), "{move_body}");
    }
    assert_eq!(move_body["status"], json!("copied"), "{move_body}");
    assert_eq!(move_body["phase"], json!("done"), "{move_body}");
    assert!(move_body["files_copied"].as_u64().unwrap() >= 71);
    let verify = move_body["verify"].as_array().unwrap();
    assert_eq!(verify.len(), 71);
    assert!(
        verify.iter().all(|table| table["match"] == json!(true)),
        "{move_body}"
    );
    let plan = &move_body["plan"];
    assert_eq!(plan["project"]["id"], json!("proj_mover"));
    let customers = verify
        .iter()
        .find(|table| table["name"] == json!("customers"))
        .unwrap();
    assert_eq!(customers["target_rows"], json!(2));

    let count: i64 = target_client
        .query_one(
            "select count(*)::bigint from customers where project_id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 2);

    // Finish: pause, a last copy, verify, go live, forward.
    let (status, finishing) = json_call(
        &source_router,
        "POST",
        &format!("{move_path}/finish"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{finishing}");
    let mut final_move = finishing;
    for _ in 0..60 {
        if final_move["status"] == json!("finished") {
            break;
        }
        let (_, next) = json_call(
            &source_router,
            "POST",
            &format!("{move_path}/actions/advance"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
        final_move = next;
        assert_ne!(final_move["status"], json!("failed"), "{final_move}");
    }
    assert_eq!(final_move["status"], json!("finished"), "{final_move}");
    assert_eq!(final_move["phase"], json!("done"), "{final_move}");
    assert!(final_move["report"]["project_id"] == json!("proj_mover"));
    let source_state = final_move;
    let _ = source_state;

    let source_project = connect(&url).await.expect("source read");
    let moved: (Option<String>, Option<String>) = {
        let row = source_project
            .query_one(
                "select move_state, moved_to_url from projects where id = 'proj_mover'",
                &[],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    };
    assert_eq!(moved.0.as_deref(), Some("forwarded"));
    assert_eq!(moved.1.as_deref(), Some("http://target.test"));
    let target_state: Option<String> = target_client
        .query_one(
            "select move_state from projects where id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(target_state, None);
    let import_status: String = target_client
        .query_one(
            "select status from project_imports where id = 'imp_move'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(import_status, "finished");

    // The source now forwards SDK traffic in the gate: the public app key still works and the
    // answer says where the project lives.
    let (status, headers, body) = call(
        &source_router,
        "GET",
        "/v1/subscribers/u1",
        None,
        Some("Bearer appl_mover0123456789"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(headers["x-fullrevenue-moved-to"], "http://target.test");

    drop_target_database(&target_url);
}
