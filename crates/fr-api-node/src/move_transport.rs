//! The self-hosted move transport: `reqwest` against the destination's import API.
//!
//! One request per call, the `Authorization: Bearer fri_…` header the move built kept exactly, a
//! 15-second whole-request timeout and no redirect following: the move's import token goes to the
//! URL an Admin confirmed, and a 3xx would send it somewhere else.

use std::time::Duration;

use fr_api::{MoveHttpError, MoveHttpFuture, MoveHttpRequest, MoveHttpResponse, MoveTransport};

/// The whole-request timeout `HttpTarget`'s `fetch` gets in the TypeScript.
pub const MOVE_TIMEOUT: Duration = Duration::from_secs(15);

pub struct ReqwestMoveTransport {
    client: reqwest::Client,
    /// A token added when the caller did not set an `authorization` header. The move sets its own;
    /// this only exists for callers that hand a bare request to the transport.
    token: Option<String>,
}

impl ReqwestMoveTransport {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("fullrevenue/", env!("CARGO_PKG_VERSION")))
            .timeout(MOVE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the move client: {error}"))?;
        Ok(Self {
            client,
            token: None,
        })
    }

    /// Adds a bearer token to requests that do not carry one. The move always sets its own, so
    /// this is here for a caller that hands the transport a bare request.
    #[allow(dead_code)]
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }
}

impl MoveTransport for ReqwestMoveTransport {
    fn send<'a>(&'a self, request: MoveHttpRequest) -> MoveHttpFuture<'a> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| {
                MoveHttpError {
                    message: format!("the {} method is not valid", request.method),
                }
            })?;
            let mut builder = self.client.request(method, &request.url);
            let mut has_authorization = false;
            for (name, value) in &request.headers {
                has_authorization |= name.eq_ignore_ascii_case("authorization");
                builder = builder.header(name, value);
            }
            if !has_authorization && let Some(token) = &self.token {
                builder = builder.header("authorization", format!("Bearer {token}"));
            }
            let response =
                builder
                    .body(request.body)
                    .send()
                    .await
                    .map_err(|error| MoveHttpError {
                        message: if error.is_timeout() {
                            format!(
                                "the destination timed out after {} s",
                                MOVE_TIMEOUT.as_secs()
                            )
                        } else if error.is_redirect() {
                            "the destination answered a redirect, which is not followed".to_owned()
                        } else {
                            // `reqwest`'s Display never includes the request headers.
                            error.to_string()
                        },
                    })?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect();
            let body = response.bytes().await.map_err(|error| MoveHttpError {
                message: format!("the destination answer could not be read: {error}"),
            })?;
            Ok(MoveHttpResponse {
                status,
                headers,
                body: body.to_vec(),
            })
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use fr_db::Executor;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::Router;
    use axum::extract::State;
    use axum::http::{HeaderMap as AxumHeaders, StatusCode};
    use axum::routing::post;
    use chrono::{DateTime, Utc};
    use fr_api::AppState;
    use fr_db::archive::{ArchiveBlobs, DiskArchiveStore};
    use serde_json::{Value, json};

    const NOW: DateTime<Utc> = match DateTime::from_timestamp(1_788_264_000, 0) {
        Some(value) => value,
        None => panic!("the test clock is valid"),
    };

    fn unique_suffix() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before the epoch")
            .as_nanos()
    }

    /// A temporary SQLite database file with the schema applied, deleted on drop.
    struct TempDatabase {
        path: PathBuf,
        url: String,
    }

    impl TempDatabase {
        async fn start() -> Self {
            let path = std::env::temp_dir().join(format!("fr-move-{}.db", unique_suffix()));
            let url = path.to_string_lossy().into_owned();
            let client = fr_db::connect(&url).await.expect("the database");
            fr_db::migrations_sqlite::apply(&client, true)
                .await
                .expect("the schema");
            Self { path, url }
        }
    }

    impl Drop for TempDatabase {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
            }
        }
    }

    /// What the fake destination received.
    #[derive(Debug, Clone)]
    struct Seen {
        path: String,
        authorization: Option<String>,
        body: Value,
    }

    /// The destination's import API, for a dry run: `POST /v2/imports` answers a plan.
    async fn plan(
        State(seen): State<Arc<Mutex<Vec<Seen>>>>,
        headers: AxumHeaders,
        body: axum::body::Bytes,
    ) -> (StatusCode, axum::Json<Value>) {
        seen.lock().unwrap().push(Seen {
            path: "/v2/imports".to_owned(),
            authorization: headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        });
        (
            StatusCode::OK,
            axum::Json(json!({
                "plan": {
                    "project": {"id": "proj_move", "name": "Mover", "exists": false, "state": null},
                    "conflicts": [],
                    "needs_replace": false,
                    "tables": [],
                    "secrets_included": false,
                }
            })),
        )
    }

    /// A listening axum target, its base URL, and the requests it saw.
    async fn target() -> (String, Arc<Mutex<Vec<Seen>>>) {
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let app = Router::new()
            .route("/v2/imports", post(plan))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a local port");
        let addr = listener.local_addr().expect("the bound address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), seen)
    }

    fn manifest() -> Value {
        json!({
            "format": fr_importer::ARCHIVE_FORMAT,
            "version": fr_importer::ARCHIVE_VERSION,
            "schema": fr_importer::ARCHIVE_SCHEMA,
            "created_at": NOW.to_rfc3339(),
            "project": {"id": "proj_move", "name": "Mover"},
            "tables": [],
            "secrets": {"included": false, "columns": []},
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_real_http_target_carries_a_dry_run_move_and_the_tick_runs_it() {
        let database = TempDatabase::start().await;
        let client = fr_db::connect(&database.url).await.expect("the database");
        client
            .execute(
                "insert into users (id, email, name, email_verified_at) \
                 values ('usr_move', 'move@example.com', 'Mo Mover', '2026-01-01T00:00:00Z')",
                &[],
            )
            .await
            .expect("the user");
        client
            .execute(
                "insert into projects (id, name, owner_user_id) \
                 values ('proj_move', 'Mover', 'usr_move')",
                &[],
            )
            .await
            .expect("the project");

        let (base, seen) = target().await;
        let archive_dir = std::env::temp_dir().join(format!("fr-r2-move-{}", unique_suffix()));
        let disk = DiskArchiveStore::new(&archive_dir).expect("the archive folder");
        disk.put(
            "exports/proj_move/exp_move_1/manifest.json",
            &serde_json::to_vec(&manifest()).unwrap(),
        )
        .await
        .expect("the manifest");

        // The state `startServerMove` leaves after its export step: the plan is next.
        let mut move_state = fr_importer::new_move_state(
            "http://api.self".to_owned(),
            base.clone(),
            fr_importer::MoveMode::Copy,
            true,
        );
        move_state.project_id = Some("proj_move".to_owned());
        move_state.export_id = Some("exp_move_1".to_owned());
        move_state.phase = fr_importer::Phase::Plan;
        let mut secrets = fr_secrets::SecretMap::new();
        secrets.insert("token".to_owned(), format!("fri_{}", "b".repeat(64)));
        secrets.insert("passphrase".to_owned(), "cobalt-orbit-7".to_owned());
        let sealed = fr_secrets::seal_secrets(&secrets, None)
            .expect("sealing without a key")
            .expect("two values");
        fr_db::imports::create_move(
            &client,
            "mov_r2_tick",
            "proj_move",
            &base,
            &sealed,
            "running",
            &serde_json::to_value(&move_state).unwrap(),
            Some("usr_move"),
            NOW,
        )
        .await
        .expect("the move row");

        let state = AppState::with_clock(database.url.clone(), NOW)
            .with_move_transport(Arc::new(ReqwestMoveTransport::new().expect("the client")))
            .with_archive_store(Arc::new(disk.clone()));

        // The tick picks the due move, runs the plan step against the real HTTP target and saves
        // the dry run as `ready`.
        assert_eq!(state.process_moves(5_000).await.expect("the tick"), 1);
        let row = fr_db::imports::move_by_id(&client, "mov_r2_tick")
            .await
            .expect("the row")
            .expect("the move");
        assert_eq!(row.status, "ready", "{:?}", row.error);
        assert_eq!(row.state["phase"], json!("done"));
        assert_eq!(row.state["plan"]["needs_replace"], json!(false));
        assert_eq!(row.state["plan"]["conflicts"], json!([]));

        // The destination saw one authenticated, body-carrying plan request, exactly as
        // `HttpTarget` sends it.
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert_eq!(seen[0].path, "/v2/imports");
            assert_eq!(
                seen[0].authorization.as_deref(),
                Some(format!("Bearer fri_{}", "b".repeat(64)).as_str())
            );
            assert_eq!(seen[0].body["dry_run"], json!(true));
            assert_eq!(
                seen[0].body["manifest"]["project"]["id"],
                json!("proj_move")
            );
        }

        // The tick finds nothing due the second time: the move left `running`.
        assert_eq!(state.process_moves(5_000).await.expect("the tick"), 0);

        // Expired archives leave the store and are marked expired.
        client
            .execute(
                "insert into project_exports \
                 (id, project_id, status, purpose, include_secrets, storage, tables, manifest, \
                  created_at, expires_at, finished_at) \
                 values ('exp_old', 'proj_move', 'succeeded', 'download', false, 'db', \
                         '[]'::jsonb, '{}'::jsonb, $1, $2, $1)",
                &[&NOW, &(NOW - chrono::Duration::days(8))],
            )
            .await
            .expect("the expired export");
        disk.put("exports/proj_move/exp_old/manifest.json", b"{}")
            .await
            .expect("the expired file");
        assert_eq!(
            state
                .cleanup_expired_exports(NOW, 10)
                .await
                .expect("the cleanup"),
            1
        );
        assert_eq!(
            disk.get("exports/proj_move/exp_old/manifest.json")
                .await
                .expect("the read"),
            None
        );
        let status: String = client
            .query_one(
                "select status from project_exports where id = 'exp_old'",
                &[],
            )
            .await
            .expect("the row")
            .get(0);
        assert_eq!(status, "expired");
        let _ = std::fs::remove_dir_all(&archive_dir);
    }
}
