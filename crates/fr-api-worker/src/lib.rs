//! `fr-api-worker`: the Cloudflare Worker that serves FullRevenue in production.
//!
//! One Rust Worker answers the API and the Leptos dashboard on Cloudflare, with its data in D1 (the
//! `DB` binding), exports in R2 (`EXPORTS`), email through `EMAIL` and FullRevenue AI in the
//! `ASSISTANT` Durable Object. The adapter is deliberately thin:
//!
//! - [`app`] is the route tree: `fr_api::router_with_state`, the same router the self-hosted binary
//!   serves.
//! - the `#[event(fetch)]` entrypoint in [`fetch`] installs the D1 client, hands API paths to that
//!   router through `tower_service::Service::call` and every other path to the `ASSETS` binding (the
//!   dashboard); `/agents/assistant/{id}` goes to the Durable Object after authentication.
//! - the `#[event(scheduled)]` entrypoint is the minute cron (deliveries, exports, billing, moves…).
//!
//! The deploy runbook is `prd/rust-migration/DEPLOY.md`.

#![forbid(unsafe_code)]

use axum::Router;
#[cfg(target_arch = "wasm32")]
use axum::{
    Json,
    extract::Extension,
    http::StatusCode,
    response::{IntoResponse, Response},
};
#[cfg(target_arch = "wasm32")]
use serde_json::json;
#[cfg(target_arch = "wasm32")]
use worker::Env;

pub mod assistant_auth;
/// Cloudflare Email Sending (`EMAIL`): the `send_email` binding as the router's `Mailer`, and the
/// log driver a Worker without the binding falls back to.
pub mod mailer;

#[cfg(target_arch = "wasm32")]
mod ai;
#[cfg(target_arch = "wasm32")]
mod archive;
#[cfg(target_arch = "wasm32")]
mod gateways;
#[cfg(target_arch = "wasm32")]
mod move_transport;

#[cfg(any(target_arch = "wasm32", test))]
use tower_service::Service;

// The Durable Object class must be exported from the Worker's wasm entrypoint: wrangler binds
// `class_name = "AssistantAgent"` to whatever the module exports under that name. The Rust
// re-export is here so the crate's public surface names it too; the actual JS export is generated
// by `#[durable_object]` inside `fr-assistant`, which only exists for wasm32.
#[cfg(target_arch = "wasm32")]
pub use fr_assistant::AssistantAgent;

/// The Worker's route tree: every shared route. Native `cargo test` exercises it without bindings.
pub fn app() -> Router {
    app_with_state(fr_api::AppState::from_env())
}

/// The route tree with an explicit state (the fetch entrypoint builds it once per isolate).
pub fn app_with_state(state: fr_api::AppState) -> Router {
    fr_api::router_with_state(state)
}

/// `/agents/assistant/{id}` → the `ASSISTANT` Durable Object stub, verbatim (wasm only).
///
/// This runs in the `fetch` entrypoint rather than in the axum router: `Stub::fetch_with_request`
/// awaits a `JsFuture`, whose future is `!Send`, and axum's `Handler` requires `Send`. The
/// entrypoint has no such bound.
///
/// The caller ([`assistant_auth::authorize`]) has already stripped every client-supplied
/// `x-fullrevenue-ai-*` header and, on the authenticated path, set the owner headers from the database.
/// Everything else (URL, body, cookie, upgrade) is forwarded unchanged: the WebSocket upgrade
/// answers 101 and `worker::Response` carries the accepted socket back through
/// `http::Response`'s extensions.
#[cfg(target_arch = "wasm32")]
async fn forward_to_agent(
    env: &Env,
    id: &str,
    req: worker::HttpRequest,
) -> worker::Result<axum::http::Response<axum::body::Body>> {
    let namespace = env.durable_object("ASSISTANT")?;
    // `id_from_name` is deterministic, so the browser's conversation id always reaches the same
    // object (and the same SQLite database) across hibernation and deploys.
    let stub = namespace.id_from_name(id)?.get_stub()?;
    let forwarded = worker::Request::try_from(req)?;
    let response = stub.fetch_with_request(forwarded).await?;
    Ok(response.into())
}

/// A 502 for a Durable Object that exists but could not answer.
#[cfg(target_arch = "wasm32")]
fn bad_gateway(reason: &str) -> Response {
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({ "ok": false, "error": reason })),
    )
        .into_response()
}

/// The isolate's state, created once, so the signer (and its intermediate Ed25519 key) survives
/// across requests instead of being re-minted per request.
///
/// Every non-network setting (edition, sign-up policy, licence/EE, signing and encryption keys,
/// Stripe Connect, paywall model) is read from the Worker's vars and secrets with
/// [`fr_api::AppState::from_vars`], exactly like the self-hosted binary reads its environment. The
/// outbound seams come from [`gateways::Gateways`].
#[cfg(target_arch = "wasm32")]
fn state_for(env: &Env) -> fr_api::AppState {
    use std::cell::OnceCell;
    thread_local! {
        static STATE: OnceCell<fr_api::AppState> = const { OnceCell::new() };
    }
    STATE.with(|cell| {
        cell.get_or_init(|| {
            let now = || {
                // `worker::Date` is the only clock in a Worker (no SystemTime).
                chrono::DateTime::from_timestamp_millis(worker::Date::now().as_millis() as i64)
                    .unwrap_or_else(chrono::Utc::now)
            };
            let read = |name: &str| env.var(name).ok().map(|value| value.to_string());
            // The D1 binding is installed before any query: every `connect` on this isolate returns
            // it, and no URL is opened.
            let client = fr_db::Client::from_env(env, "DB")
                .unwrap_or_else(|error| panic!("fullrevenue worker: D1 binding `DB`: {error}"));
            fr_db::install_d1(client);
            let database_url = Some("d1://database".to_owned());
            // A malformed FULLREVENUE_SIGNING_KEY throws here, like `resolveSigner` when the
            // TypeScript app is built: a Worker that cannot sign must not answer SDK requests.
            let state = fr_api::AppState::from_vars(&read, database_url, now)
                .unwrap_or_else(|error| panic!("fullrevenue worker: {error}"));
            let state = state.with_sso_transport(std::sync::Arc::new(gateways::WorkerSsoTransport));
            let state = match gateways::Gateways::new() {
                Ok(seams) => state
                    .with_stripe_gateway(seams.stripe)
                    .with_paddle_gateway(seams.paddle)
                    .with_play_gateway(seams.play)
                    .with_play_tokens(seams.play_tokens)
                    .with_apple_gateway(seams.apple)
                    .with_google_jwks(seams.google_jwks)
                    .with_ads_transport(std::sync::Arc::new(gateways::WorkerWebhookTransport))
                    .with_export_transport(std::sync::Arc::new(gateways::WorkerWebhookTransport)),
                Err(error) => {
                    worker::console_error!(
                        "fullrevenue worker: the outbound store transports are unavailable: {error}"
                    );
                    state
                }
            };
            // The `EXPORTS` R2 bucket and the move transport (`worker::Fetch`).
            let state = gateways::attach_worker_seams(state, env);
            // The paywall and funnel AI: keyed providers over `fetch`, else the `AI` binding.
            let state = ai::attach(state, env);
            // Cloudflare for SaaS: a no-op unless the zone id and API token are both set.
            let state = match gateways::cloudflare_from_env(env) {
                Some(gateway) => state.with_cloudflare_gateway(gateway),
                None => state,
            };
            // Email: the `EMAIL` send_email binding (Cloudflare Email Sending), else the log driver
            // `mailerFor` falls back to: a composed email never disappears silently.
            match mailer::WorkerEmail::from_env(env) {
                Ok(binding) => {
                    state.with_mailer(std::sync::Arc::new(mailer::CloudflareMailer::new(binding)))
                }
                Err(error) => {
                    worker::console_log!("email: {error}; every email is printed to this log");
                    state.with_mailer(std::sync::Arc::new(mailer::LogMailer::new()))
                }
            }
        })
        .clone()
    })
}

/// The Workers fetch entrypoint.
///
/// `worker::HttpRequest` is `http::Request<worker::Body>` under the `http` feature, and
/// `axum::body::Body` satisfies the `http_body::Body` bound the event macro expects back, so the
/// router answers the request directly with no conversion layer.
/// Once per isolate: the assistant Durable Object's tools run through this Worker's router in
/// process, like the self-host server's chat.
#[cfg(target_arch = "wasm32")]
#[worker::event(start)]
fn start() {
    fr_assistant::agent::set_tool_backend(assistant_tools);
}

#[cfg(target_arch = "wasm32")]
fn assistant_tools(
    env: &Env,
    owner: &fr_assistant::store::Owner,
    conversation_id: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<fr_assistant::agent::ToolBackend> {
    let state = state_for(env);
    let email = Some(owner.user_email.clone()).filter(|email| !email.is_empty());
    let (tools, executor) = fr_api::assistant_tool_backend(
        &state,
        &owner.project_id,
        &owner.user_id,
        email,
        conversation_id,
        now,
    );
    Some(fr_assistant::agent::ToolBackend { tools, executor })
}

#[cfg(target_arch = "wasm32")]
#[worker::event(fetch)]
pub async fn fetch(
    mut req: worker::HttpRequest,
    env: Env,
    ctx: worker::Context,
) -> worker::Result<axum::http::Response<axum::body::Body>> {
    let state = state_for(&env);
    // API paths go to the shared router; everything else (the Leptos SPA, favicons, CSS) is served
    // by the `ASSETS` binding, with the SPA fallback configured in wrangler.toml.
    let path = req.uri().path().to_owned();
    // Spike S2: the Durable Object route lives outside the axum tree because its future is !Send
    // (see `forward_to_agent`). Its URL is passed through untouched so the WebSocket handshake and
    // the DO's own `/messages` routing both work. Authentication and conversation ownership are
    // checked here, before anything reaches the object (see `assistant_auth`).
    if let Some(rest) = path.strip_prefix("/agents/assistant/") {
        let id = rest.split('/').next().unwrap_or_default();
        if id.is_empty() {
            // The TypeScript's path regex does not match a missing id either: same 404 body.
            return Ok(assistant_auth::Denial::not_found().into_response());
        }
        let owner = match assistant_auth::authorize(&env, &state, id, &req).await {
            assistant_auth::Verdict::Deny(denial) => return Ok(denial.into_response()),
            assistant_auth::Verdict::Local => None,
            assistant_auth::Verdict::Allow(owner) => Some(owner),
        };
        // The browser may have sent `x-fullrevenue-ai-*` headers of its own: they never reach the
        // object, authenticated or not.
        assistant_auth::apply_owner_headers(req.headers_mut(), owner.as_ref());
        return match forward_to_agent(&env, id, req).await {
            Ok(response) => Ok(response),
            Err(err) => Ok(bad_gateway(&format!(
                "assistant Durable Object failed: {err}"
            ))),
        };
    }
    // `api.` answers JSON at `/`; the dashboard host (app., localhost) gets the SPA, like the
    // TypeScript entrypoint's `dashboardHost` check.
    // Workers requests are origin-form: the URI often has no authority, so the Host header decides.
    let host = req
        .uri()
        .host()
        .map(str::to_owned)
        .or_else(|| {
            req.headers()
                .get("host")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    // `api.` is the API host: `/` answers JSON there. Every other host (app., a test hostname,
    // localhost, a one-host instance such as up.vocostar.com) gets the dashboard at `/`.
    let api_host = host.starts_with("api.");
    let route = route_for(&path, req.method(), api_host);
    if route == Route::Assets
        && let Ok(assets) = env.assets("ASSETS")
    {
        return serve_assets(&assets, req).await;
    }
    // A GET the router may or may not own (public pages, `/.well-known/*`, OAuth, SSO): ask the
    // router first and hand a 404/405 to the dashboard, so one host serves both.
    let fallback = (route == Route::ApiThenAssets).then(|| bodiless_copy(&req));
    // `Env` is Clone + Send + Sync, so the router can own it for the duration of one request.
    // `Router`'s error is `Infallible`; `worker::Error: From<Infallible>`, so `?` works directly.
    let method = req.method().clone();
    let env_assets = env.assets("ASSETS");
    let mut res = app_with_state(state.clone())
        .layer(Extension(env))
        .call(req)
        .await?;
    // Work the handler left for after the answer (a store notification's forward): on the
    // request's own `waitUntil`, like the TypeScript's `c.executionCtx.waitUntil`.
    for job in fr_api::take_deferred(&mut res) {
        ctx.wait_until(job);
    }
    // `deps.kick()`: a write that may have queued deliveries sends them after the response, on the
    // request's own `waitUntil`, instead of waiting for the next cron minute.
    if fr_api::kicks(&method, &path, res.status()) {
        ctx.wait_until(run_kicked_deliveries(state));
    }
    if let Some(copy) = fallback
        && matches!(
            res.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        )
        && let Ok(assets) = env_assets
    {
        return serve_assets(&assets, copy).await;
    }
    Ok(res)
}

/// The `ASSETS` binding's answer (the Leptos SPA, with its index.html fallback), as an axum body.
#[cfg(target_arch = "wasm32")]
async fn serve_assets(
    assets: &worker::Fetcher,
    req: worker::HttpRequest,
) -> worker::Result<axum::http::Response<axum::body::Body>> {
    let res = assets.fetch_request(req).await?;
    let (parts, body) = res.into_parts();
    Ok(axum::http::Response::from_parts(
        parts,
        axum::body::Body::new(body),
    ))
}

/// A GET/HEAD request rebuilt without its (empty) body, kept for the dashboard fallback.
#[cfg(target_arch = "wasm32")]
fn bodiless_copy(req: &worker::HttpRequest) -> worker::HttpRequest {
    let mut copy = axum::http::Request::new(worker::Body::empty());
    *copy.method_mut() = req.method().clone();
    *copy.uri_mut() = req.uri().clone();
    *copy.version_mut() = req.version();
    *copy.headers_mut() = req.headers().clone();
    copy
}

/// Where a request goes when one host serves the SDK API, the dashboard and the public pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The router only (SDK and dashboard API, health, writes).
    Api,
    /// The dashboard assets only (`/` on a non-API host).
    Assets,
    /// The router first; its 404/405 falls back to the dashboard (SPA routes, static files).
    ApiThenAssets,
}

/// Path prefixes that always belong to the router, whatever it answers.
const API_PREFIXES: [&str; 5] = ["/v1/", "/v2/", "/rcbilling/", "/auth/", "/agents/"];

/// [`Route`] for a request: `api_host` is true on an `api.` hostname, where `/` is JSON.
pub fn route_for(path: &str, method: &axum::http::Method, api_host: bool) -> Route {
    if path == "/" {
        return if api_host { Route::Api } else { Route::Assets };
    }
    if path == "/healthz" || path == "/readyz" || API_PREFIXES.iter().any(|p| path.starts_with(p)) {
        return Route::Api;
    }
    if method == axum::http::Method::GET || method == axum::http::Method::HEAD {
        Route::ApiThenAssets
    } else {
        Route::Api
    }
}

/// A request-kicked run (`runTick(env, db, "kick")`): the go-live gate's hold (Cloud billing only,
/// so a paused account's new production deliveries are held before they could go out), then the
/// delivery halves of the tick. Everything else waits for the cron, as in the TypeScript.
#[cfg(target_arch = "wasm32")]
async fn run_kicked_deliveries(state: fr_api::AppState) {
    let now = state.now();
    if state.billing().is_some() {
        let billing = fr_api::BillingTickDeps {
            config: state.billing(),
            stripe: None,
            mailer: None,
            public_url: state.public_url(),
            force: false,
            hold_only: true,
        };
        if let Err(error) = fr_api::run_gate_tick(state.database_url(), now, &billing).await {
            worker::console_error!("gate tick (kick): {error}");
        }
    }
    run_deliveries(&state, now, "kick").await;
}

/// The delivery halves of a tick: due webhook deliveries, then partner integration deliveries, on
/// the live `worker::Fetch` transport. The cron and a request-kicked run share it.
#[cfg(target_arch = "wasm32")]
async fn run_deliveries(state: &fr_api::AppState, now: chrono::DateTime<chrono::Utc>, why: &str) {
    let transport = gateways::WorkerWebhookTransport;
    match fr_api::run_delivery_tick(state.database_url(), &transport, now).await {
        Ok(0) => {}
        Ok(sent) => worker::console_log!("webhook tick ({why}): {sent} delivery attempt(s)"),
        Err(error) => worker::console_error!("webhook tick ({why}): {error}"),
    }
    let secret_key = state.store_secret_key().ok().flatten();
    let bigquery = gateways::WorkerBigQuery::new().ok();
    let integration_runtime = fr_api::webhook_delivery::integration_delivery::IntegrationRuntime {
        secret_key: secret_key.as_ref(),
        dashboard_url: state.public_url().map(str::to_owned),
        strict_urls: state.edition() == fr_api::Edition::Cloud,
        bigquery: bigquery.as_ref().map(|accounts| {
            accounts as &dyn fr_api::webhook_delivery::integration_delivery::BigQueryToken
        }),
    };
    match fr_api::webhook_delivery::integration_delivery::run_delivery_tick(
        state.database_url(),
        &transport,
        now,
        &integration_runtime,
    )
    .await
    {
        Ok(0) => {}
        Ok(sent) => worker::console_log!("integration tick ({why}): {sent} delivery attempt(s)"),
        Err(error) => worker::console_error!("integration tick ({why}): {error}"),
    }
}

/// Data export uploads over `worker::Fetch`: every HTTP method, a byte body and the answer's
/// headers (`ETag`, `content-length`). The webhook transport only speaks POST with a text body, so
/// the export tick gets this one instead; `worker::Fetch`'s promise is `!Send`, hence `SendFuture`.
#[cfg(target_arch = "wasm32")]
struct ExportFetch;

#[cfg(target_arch = "wasm32")]
async fn export_fetch(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
) -> Result<(u16, Vec<(String, String)>, Vec<u8>), String> {
    let method = match method {
        "GET" => worker::Method::Get,
        "HEAD" => worker::Method::Head,
        "POST" => worker::Method::Post,
        "PUT" => worker::Method::Put,
        "DELETE" => worker::Method::Delete,
        other => return Err(format!("the {other} method is not supported")),
    };
    let mut init = worker::RequestInit::new();
    init.with_method(method);
    let request_headers = worker::Headers::new();
    for (name, value) in headers {
        request_headers
            .set(name, value)
            .map_err(|error| format!("the {name} header is not valid: {error}"))?;
    }
    init.with_headers(request_headers);
    if !body.is_empty() {
        init.with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
    }
    let request = worker::Request::new_with_init(url, &init)
        .map_err(|error| format!("the export URL is not valid: {error}"))?;
    let mut response = worker::Fetch::Request(request)
        .send()
        .await
        .map_err(|error| format!("the export request failed: {error}"))?;
    let status = response.status_code();
    let headers = response.headers().entries().collect();
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("the export answer could not be read: {error}"))?;
    Ok((status, headers, body))
}

#[cfg(target_arch = "wasm32")]
impl fr_api::webhook_delivery::ExportTransport for ExportFetch {
    fn send<'a>(
        &'a self,
        request: fr_api::HttpRequest,
    ) -> fr_api::webhook_delivery::ExportFuture<'a> {
        Box::pin(worker::send::SendFuture::new(async move {
            let (status, _, body) =
                export_fetch(&request.method, &request.url, &request.headers, Vec::new())
                    .await
                    .map_err(|message| fr_api::HttpError { message, ms: 0 })?;
            Ok(fr_api::HttpResponse {
                status,
                body: String::from_utf8_lossy(&body).chars().take(4_096).collect(),
                ms: 0,
            })
        }))
    }

    fn sleep<'a>(
        &'a self,
        ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(worker::send::SendFuture::new(worker::Delay::from(
            std::time::Duration::from_millis(ms),
        )))
    }

    fn send_bytes<'a>(
        &'a self,
        request: fr_api::webhook_delivery::HttpBytesRequest,
    ) -> fr_api::webhook_delivery::ExportBytesFuture<'a> {
        Box::pin(worker::send::SendFuture::new(async move {
            let (status, headers, body) = export_fetch(
                &request.method,
                &request.url,
                &request.headers,
                request.body,
            )
            .await
            .map_err(|message| fr_api::HttpError { message, ms: 0 })?;
            Ok(fr_api::webhook_delivery::HttpBytesResponse {
                status,
                body,
                headers,
                ms: 0,
            })
        }))
    }
}

/// One log line for a maintenance phase that did something (or failed).
#[cfg(target_arch = "wasm32")]
fn log_maintenance(
    what: &str,
    cron: &str,
    result: Result<fr_api::MaintenanceReport, fr_api::MaintenanceError>,
) {
    match result {
        Ok(report) if report.is_quiet() => {}
        Ok(report) => worker::console_log!(
            "{what} ({cron}): {}",
            serde_json::to_string(&report).unwrap_or_default()
        ),
        Err(error) => worker::console_error!("{what} ({cron}): {error}"),
    }
}

/// The Workers scheduled entrypoint (the `* * * * *` cron in `wrangler.toml`): the delivery half of
/// the TypeScript tick. It sends every due webhook delivery and, once an hour, prunes attempt logs
/// older than 30 days. Every step reads and writes D1.
#[cfg(target_arch = "wasm32")]
#[worker::event(scheduled)]
pub async fn scheduled(event: worker::ScheduledEvent, env: Env, _ctx: worker::ScheduleContext) {
    let state = state_for(&env);
    let now = state.now();
    // Store-side jobs first (EXPIRATION, voided purchases, Refund Control answers, Apple forward
    // retries), so the events they record are delivered by this run, as in the TypeScript tick.
    let maintenance = fr_api::MaintenanceOptions {
        forward_retries: true,
    };
    log_maintenance(
        "store tick",
        &event.cron(),
        fr_api::run_store_tick(&state, now, maintenance).await,
    );
    // Webhooks and partner integrations: the same delivery halves a request-kicked run sends.
    run_deliveries(&state, now, &event.cron()).await;
    // The rest of the TypeScript tick: credentials, store prices, alerts, win-back, payment
    // recovery, AdMob, pruning and the funnel visitors' 7-day purge.
    log_maintenance(
        "maintenance tick",
        &event.cron(),
        fr_api::run_maintenance_tick(&state, now, maintenance).await,
    );
    // Scheduled data exports: queue the due jobs, write and upload their files, email the links,
    // prune the seven-day-old email files. Email files fall back to the database here (the R2 store is
    // not readable through the state); a bucket destination uses `ExportFetch`.
    let link_material = env
        .var("FULLREVENUE_ENCRYPTION_KEY")
        .ok()
        .map(|value| value.to_string())
        .or_else(|| {
            env.var("FULLREVENUE_SIGNING_KEY")
                .ok()
                .map(|value| value.to_string())
        });
    // `Date.now()`: the Worker's clock only moves across I/O, which is what the budget measures.
    fn worker_clock_ms() -> f64 {
        worker::js_sys::Date::now()
    }
    let export_key = state.store_secret_key().ok().flatten();
    let export_mailer = mailer::export_mailer(&state);
    let exports = fr_api::webhook_delivery::DataExportOptions {
        transport: Some(&ExportFetch),
        mailer: export_mailer,
        store: None,
        public_url: state.public_url().unwrap_or("http://localhost:8787"),
        link_material: link_material.as_deref(),
        secret_key: export_key.as_ref(),
        strict_urls: state.edition() == fr_api::Edition::Cloud,
        page_rows: None,
        min_part_bytes: None,
        limit: 5,
        part_rows: None,
        budget_ms: 20_000,
        clock_ms: Some(&worker_clock_ms),
    };
    match fr_api::webhook_delivery::run_data_export_tick(state.database_url(), now, &exports).await
    {
        Ok(report) if report.queued == 0 && report.worked == 0 && report.pruned == 0 => {}
        Ok(report) => worker::console_log!(
            "data export tick ({}): {} queued, {} worked, {} pruned",
            event.cron(),
            report.queued,
            report.worked,
            report.pruned
        ),
        Err(error) => worker::console_error!("data export tick ({}): {error}", event.cron()),
    }
    // Benchmarks: one project per cron step when the edition enables them.
    let options = fr_api::JobOptions {
        enabled: state.benchmarks_enabled(),
        force: false,
        max_projects: Some(1),
        benchmark: None,
    };
    match fr_api::run_benchmark_tick(state.database_url(), now, &options).await {
        Ok(report) if report.computed == 0 && !report.aggregated => {}
        Ok(report) => worker::console_log!(
            "benchmark tick ({}): {} project(s), {} group(s), aggregated {}",
            event.cron(),
            report.computed,
            report.groups,
            report.aggregated
        ),
        Err(error) => worker::console_error!("benchmark tick ({}): {error}", event.cron()),
    }
    // Enterprise: expired sign-in state, and the hourly audit log retention purge.
    match fr_api::run_enterprise_tick(&state, now).await {
        Ok(0) => {}
        Ok(purged) => worker::console_log!(
            "enterprise tick ({}): {purged} audit row(s) purged",
            event.cron()
        ),
        Err(error) => worker::console_error!("enterprise tick ({}): {error}", event.cron()),
    }
    // Project moves: carry the due running ones forward, bounded as the TypeScript tick does.
    match state.process_moves(10_000).await {
        Ok(0) => {}
        Ok(moved) => worker::console_log!("move tick ({}): {moved} move(s)", event.cron()),
        Err(error) => worker::console_error!("move tick ({}): {error}", event.cron()),
    }
    // FullRevenue Cloud billing (`services/billing/{meter,gate}.ts`): the go-live gate's holds,
    // releases and emails every minute, then the meter and Stripe reconcile (once an hour, once a
    // day on the month's first two). Self-hosted deployments have no billing and skip it.
    if state.billing().is_some() {
        let billing_stripe = match gateways::WorkerStripe::new() {
            Ok(stripe) => Some(stripe),
            Err(error) => {
                worker::console_error!("billing tick: no Stripe transport: {error}");
                None
            }
        };
        let billing = fr_api::BillingTickDeps {
            config: state.billing(),
            stripe: billing_stripe
                .as_ref()
                .map(|stripe| stripe as &dyn fr_api::StripeGateway),
            mailer: mailer::export_mailer(&state),
            public_url: state.public_url(),
            force: false,
            hold_only: false,
        };
        match fr_api::run_gate_tick(state.database_url(), now, &billing).await {
            Ok(report) if report.work == 0 => {}
            Ok(report) => worker::console_log!(
                "gate tick ({}): {} held, {} released, {} expired, {} live, {} notice(s)",
                event.cron(),
                report.held,
                report.released,
                report.expired,
                report.marked_live,
                report.notices
            ),
            Err(error) => worker::console_error!("gate tick ({}): {error}", event.cron()),
        }
        match fr_api::run_billing_tick(state.database_url(), now, &billing).await {
            Ok(report) if report.work == 0 => {}
            Ok(report) => worker::console_log!(
                "billing tick ({}): {} project(s), {} reported, {} reconciled, {} notice(s)",
                event.cron(),
                report.projects,
                report.reported,
                report.reconciled,
                report.notices
            ),
            Err(error) => worker::console_error!("billing tick ({}): {error}", event.cron()),
        }
    }
    // The weekly insights digest (`services/insights/digest.ts`): after Monday 06:00 UTC, one
    // project a minute — a ready digest its Refresh wrote but never emailed, else a project due its
    // week. Cloud always runs it; a self-hosted server only with `FULLREVENUE_INSIGHTS_DIGEST=on`
    // and a model key (`insights_digest_enabled`).
    match fr_api::run_insights_digest(&state, state.database_url(), now, false).await {
        Ok(report) if report.generated == 0 && report.emailed == 0 && report.failed == 0 => {}
        Ok(report) => worker::console_log!(
            "insights digest ({}): {} generated, {} emailed, {} failed ({})",
            event.cron(),
            report.generated,
            report.emailed,
            report.failed,
            report.project.as_deref().unwrap_or("-")
        ),
        Err(error) => worker::console_error!("insights digest ({}): {error}", event.cron()),
    }
    if now.timestamp().rem_euclid(3_600) < 60 {
        // Exchange rates: today's ECB and currency-API rates into `fx_rates` (`services/fx.ts`).
        match fr_api::fx::run_fx_refresh_tick(state.database_url(), &ExportFetch, now).await {
            Ok(report) if report.ecb_days == 0 && report.usd_days == 0 => {}
            Ok(report) => worker::console_log!(
                "fx refresh: {} ECB day(s), {} currency-API day(s)",
                report.ecb_days,
                report.usd_days
            ),
            Err(error) => worker::console_error!("fx refresh: {error}"),
        }
        match fr_api::run_delivery_prune_tick(state.database_url(), now).await {
            Ok(0) => {}
            Ok(changed) => {
                worker::console_log!("webhook attempt-log prune: {changed} delivery row(s) changed")
            }
            Err(error) => worker::console_error!("webhook attempt-log prune: {error}"),
        }
        // Expired archives (seven days) leave the bucket.
        match state.cleanup_expired_exports(now, 50).await {
            Ok(0) => {}
            Ok(cleaned) => worker::console_log!("archive cleanup: {cleaned} export(s) removed"),
            Err(error) => worker::console_error!("archive cleanup: {error}"),
        }
    }
    // Daily chart rollups last, within their budget (`services/scheduled.ts`): a long history
    // continues on the next run.
    let rollups = fr_api::rollup_budget(&|name| env.var(name).ok().map(|v| v.to_string()));
    if let Some(budget_ms) = rollups {
        match fr_api::run_rollup_tick(&state, now, budget_ms).await {
            Ok(run) if run.is_quiet() => {}
            Ok(run) => worker::console_log!(
                "rollups ({}): {}",
                event.cron(),
                serde_json::to_string(&run).unwrap_or_default()
            ),
            Err(error) => worker::console_error!("rollups ({}): {error}", event.cron()),
        }
    }
}

/// The Worker tree answers the shared routes without a Workers runtime.
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use axum::http::StatusCode;
    use serde_json::Value;

    async fn call(path: &str) -> (StatusCode, Value) {
        let res = app()
            .call(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .expect("axum never fails");
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn one_host_routing_sends_sdk_paths_to_the_router_and_the_rest_through_it_first() {
        use axum::http::Method;
        assert_eq!(route_for("/", &Method::GET, false), Route::Assets);
        assert_eq!(route_for("/", &Method::GET, true), Route::Api);
        for path in [
            "/v1/subscribers/x",
            "/v2/projects",
            "/rcbilling/v1/x",
            "/auth/config",
            "/healthz",
        ] {
            assert_eq!(route_for(path, &Method::GET, false), Route::Api, "{path}");
        }
        for path in [
            "/.well-known/fullrevenue-signing-key",
            "/.well-known/fullrevenue.json",
            "/.well-known/apple-app-site-association",
            "/.well-known/assetlinks.json",
            "/l/proj_1/summer",
            "/login",
            "/verified/acme",
            "/app.css",
        ] {
            assert_eq!(
                route_for(path, &Method::GET, false),
                Route::ApiThenAssets,
                "{path}"
            );
        }
        assert_eq!(
            route_for("/scim/v2/Users", &Method::POST, false),
            Route::Api
        );
    }

    #[tokio::test]
    async fn shared_routes_answer_through_the_worker_tree() {
        let (status, body) = call("/").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["name"], "FullRevenue");
    }

    #[tokio::test]
    async fn health_is_shared_with_self_host() {
        let (status, body) = call("/healthz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true);
    }
}
