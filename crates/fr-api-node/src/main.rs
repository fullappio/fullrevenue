//! Self-host entrypoint: the same `fr-api` router, served by axum on a plain TCP listener.
//!
//! This binary is the Docker/`docker compose` runtime of the Rust migration. Cloudflare uses
//! `fr-api-worker` instead; both mount `fr_api::router_with_state`, and both build their state with
//! `AppState::from_vars` so the setting names and defaults are identical.
//!
//! The network seams come from `gateways`: the `fr-stores` clients over rustls for Apple, Play,
//! Stripe and Google's OAuth/OIDC, and the webhook delivery transport. The delivery tick runs on a
//! Tokio task every minute, exactly like the Worker's cron.
//!
//! Data lives in one SQLite file (`FULLREVENUE_DATABASE_URL=/data/fullrevenue.db` or `sqlite:<path>`),
//! the same SQL the Worker runs on Cloudflare D1. The binary applies pending migrations at start.

mod archive;
mod gateways;
mod mailer;
mod move_transport;

use std::net::SocketAddr;

use fr_api::AppState;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let state: AppState = gateways::state_from_env()?;
    match state.database_url() {
        None => eprintln!("fullrevenue: FULLREVENUE_DATABASE_URL (or DATABASE_URL) is not set"),
        // Every `packages/db/migrations-sqlite/*.sql` file not yet recorded in `d1_migrations` runs
        // once, in order (the Enterprise file only with Enterprise on); a restart runs no DDL.
        Some(url) => {
            let client = fr_db::connect(url).await?;
            fr_db::migrations_sqlite::apply(&client, state.enterprise().is_some()).await?;
        }
    }
    if state.store_secret_key().is_err() {
        eprintln!(
            "fullrevenue: FULLREVENUE_ENCRYPTION_KEY / FULLREVENUE_SIGNING_KEY is unusable; \
             sealed store credentials cannot be opened"
        );
    }
    gateways::spawn_delivery_tick(state.clone());
    gateways::spawn_archive_tick(state.clone());
    gateways::spawn_benchmark_tick(state.clone());
    let kick = gateways::spawn_kick_listener(state.clone());
    // `deps.kick()`: a write that may have queued deliveries wakes the delivery task once answered.
    // Work a handler left for after the answer (a store notification's forward) runs on its own
    // task, like the promise the TypeScript leaves running on Node.
    let app = fr_api::router_with_state(state).layer(axum::middleware::from_fn(
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            let kick = kick.clone();
            async move {
                let method = request.method().clone();
                let path = request.uri().path().to_owned();
                let mut response = next.run(request).await;
                for job in fr_api::take_deferred(&mut response) {
                    tokio::spawn(job);
                }
                if fr_api::kicks(&method, &path, response.status()) {
                    kick.notify_one();
                }
                response
            }
        },
    ));
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("fullrevenue listening on http://{addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Resolves on Ctrl-C or SIGTERM: `docker stop`, Kubernetes and the Helm chart's drain all send
/// SIGTERM, and axum then finishes the requests in flight before `main` returns.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(terminate) => terminate,
            Err(error) => {
                eprintln!(
                    "fullrevenue: cannot listen for SIGTERM ({error}); stopping on Ctrl-C only"
                );
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => eprintln!("fullrevenue: Ctrl-C, draining"),
            _ = terminate.recv() => eprintln!("fullrevenue: SIGTERM, draining"),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
