//! The Worker's outbound seams: the store transports over `worker::Fetch`, Google's OAuth token
//! source and OIDC key set, and the webhook delivery transport the cron tick sends through.
//!
//! `fr-api` deliberately owns no network stack. Its gateways take boxed `Send` futures, while
//! `worker::Fetch` returns a JS promise (`!Send`). A Workers isolate is single-threaded, so the
//! adapters wrap those futures in [`worker::send::SendFuture`] (the same construct the `worker`
//! crate uses internally) and keep the token caches in [`worker::send::SendWrapper`]. The webhook
//! transport is the exception: its trait has no `Send` bound on wasm32, so it hands the fetch future
//! over directly.
//!
//! Every error message is a plain string; none of them includes an `Authorization` header, a Stripe
//! key or a body. The store clients and the OAuth exchange never format those into an error.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use fr_api::{
    AppleFuture, AppleGateway, GoogleJwksSource, HttpFuture, HttpRequest, HttpResponse, JwksFuture,
    PaddleFuture, PaddleGateway, PlayFuture, PlayGateway, PlayTokenError, PlayTokenFuture,
    PlayTokenSource, StripeFuture, StripeGateway,
};
use fr_stores::apple::api::{AppleRequest, AppleTransport};
use fr_stores::google::api::{PlayRequest, PlayTransport, ServiceAccount};
use fr_stores::google_oidc::Jwks;
use fr_stores::http::{
    AppleHttp, GoogleServiceAccount, PaddleHttp, PlayHttp, StripeHttp, TokenHttp,
};
use fr_stores::paddle::api::{PaddleRequest, PaddleTransport};
use fr_stores::stripe::api::{StripeRequest, StripeTransport};
use futures_util::future::{Either, select};
use worker::Env;
use worker::send::{SendFuture, SendWrapper};

/// Google's OIDC signing keys, the URL the TypeScript fetches and caches for an hour.
pub const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// How long a fetched Google certificate set is reused.
pub const CERTS_TTL_SECONDS: i64 = 3_600;
/// One webhook attempt's whole-request timeout (`services/webhooks.ts`).
pub const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(60);
/// The answer prefix kept in a delivery's attempt log.
pub const RESPONSE_LOG_CHARS: usize = 4_096;
/// One Cloudflare for SaaS call's whole-request timeout.
pub const CLOUDFLARE_TIMEOUT: Duration = Duration::from_secs(15);

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(worker::Date::now().as_millis() as i64).unwrap_or_else(Utc::now)
}

// ---- Stripe ------------------------------------------------------------------------------------

/// `fr_stores::http::StripeHttp` as the router's `StripeGateway`.
pub struct WorkerStripe {
    inner: StripeHttp,
}

impl WorkerStripe {
    pub fn new() -> Result<Self, String> {
        StripeHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl StripeGateway for WorkerStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(SendFuture::new(
            async move { self.inner.send(request).await },
        ))
    }
}

// ---- Paddle ------------------------------------------------------------------------------------

/// `fr_stores::http::PaddleHttp` as the router's `PaddleGateway`.
pub struct WorkerPaddle {
    inner: PaddleHttp,
}

impl WorkerPaddle {
    pub fn new() -> Result<Self, String> {
        PaddleHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl PaddleGateway for WorkerPaddle {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
        Box::pin(SendFuture::new(
            async move { self.inner.send(request).await },
        ))
    }
}

// ---- Google Play -------------------------------------------------------------------------------

/// `fr_stores::http::PlayHttp` as the router's `PlayGateway`.
pub struct WorkerPlay {
    inner: PlayHttp,
}

impl WorkerPlay {
    pub fn new() -> Result<Self, String> {
        PlayHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl PlayGateway for WorkerPlay {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        Box::pin(SendFuture::new(
            async move { self.inner.send(request).await },
        ))
    }
}

/// The service-account RS256 assertion and its one-hour token cache, as the router's
/// `PlayTokenSource`.
pub struct WorkerPlayTokens {
    inner: SendWrapper<GoogleServiceAccount<TokenHttp>>,
}

impl WorkerPlayTokens {
    pub fn new() -> Result<Self, String> {
        let transport = TokenHttp::new().map_err(|error| error.to_string())?;
        Ok(Self {
            inner: SendWrapper::new(GoogleServiceAccount::new(transport)),
        })
    }
}

impl PlayTokenSource for WorkerPlayTokens {
    fn access_token<'a>(&'a self, account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        let tokens = &self.inner;
        Box::pin(SendFuture::new(async move {
            tokens
                .access_token(account, now())
                .await
                .map_err(play_token_error)
        }))
    }
}

// ---- Apple -------------------------------------------------------------------------------------

/// `fr_stores::http::AppleHttp` as the router's `AppleGateway`.
pub struct WorkerApple {
    inner: AppleHttp,
}

impl WorkerApple {
    pub fn new() -> Result<Self, String> {
        AppleHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl AppleGateway for WorkerApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        Box::pin(SendFuture::new(
            async move { self.inner.send(request).await },
        ))
    }
}

// ---- Google OIDC keys --------------------------------------------------------------------------

/// Google's OIDC certificate set over `worker::Fetch`, cached for an hour. The notification route
/// forces a refresh by calling `fetch` again when a token names an unknown `kid`; a Worker isolates
/// the cache per isolate, exactly like the TypeScript client.
pub struct WorkerGoogleJwks {
    cache: SendWrapper<RefCell<Option<(Jwks, i64)>>>,
}

impl WorkerGoogleJwks {
    pub fn new() -> Self {
        Self {
            cache: SendWrapper::new(RefCell::new(None)),
        }
    }
}

impl Default for WorkerGoogleJwks {
    fn default() -> Self {
        Self::new()
    }
}

impl GoogleJwksSource for WorkerGoogleJwks {
    fn fetch<'a>(&'a self) -> JwksFuture<'a> {
        Box::pin(SendFuture::new(async move {
            let now = now().timestamp();
            let cached = {
                let cache = self.cache.borrow();
                cache
                    .as_ref()
                    .filter(|(_, expires_at)| now < *expires_at)
                    .map(|(jwks, _)| jwks.clone())
            };
            if let Some(jwks) = cached {
                return Ok(jwks);
            }
            let jwks = fetch_google_certs().await?;
            *self.cache.borrow_mut() = Some((jwks.clone(), now + CERTS_TTL_SECONDS));
            Ok(jwks)
        }))
    }
}

async fn fetch_google_certs() -> Result<Jwks, String> {
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Get);
    let request = worker::Request::new_with_init(GOOGLE_CERTS_URL, &init)
        .map_err(|error| format!("Google's certificate URL is invalid: {error}"))?;
    let mut response = worker::Fetch::Request(request)
        .send()
        .await
        .map_err(|error| format!("Google's signing keys could not be fetched: {error}"))?;
    let status = response.status_code();
    let body = response
        .text()
        .await
        .map_err(|error| format!("Google's signing keys could not be read: {error}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("Google's signing keys answered HTTP {status}."));
    }
    serde_json::from_str(&body)
        .map_err(|_| "Google's signing keys are not the expected JSON document.".to_owned())
}

// ---- Single sign-on ---------------------------------------------------------------------------

/// The single sign-on transport: identity provider discovery, the token endpoint, the JWKS and
/// DNS-over-HTTPS. Redirects are not followed (`RequestRedirect::Error`): the `fr-ee` modules
/// refuse a 3xx answer themselves, and following one would hide it. Each call is bounded at 10 s.
pub struct WorkerSsoTransport;

impl fr_api::SsoTransport for WorkerSsoTransport {
    fn send<'a>(&'a self, request: fr_api::SsoHttpRequest) -> fr_api::SsoFuture<'a> {
        Box::pin(SendFuture::new(async move {
            let method = match request.method.as_str() {
                "GET" => worker::Method::Get,
                "POST" => worker::Method::Post,
                other => return Err(format!("the {other} method is not supported")),
            };
            let headers = worker::Headers::new();
            for (name, value) in &request.headers {
                headers
                    .set(name, value)
                    .map_err(|error| format!("the {name} header is not valid: {error}"))?;
            }
            let mut init = worker::RequestInit::new();
            init.with_method(method);
            init.with_headers(headers);
            init.with_redirect(worker::RequestRedirect::Error);
            if let Some(body) = request.body.clone() {
                init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(&body)));
            }
            let request = worker::Request::new_with_init(&request.url, &init)
                .map_err(|error| format!("the identity provider URL is not valid: {error}"))?;
            let controller = worker::AbortController::default();
            let signal = controller.signal();
            let fetch = worker::Fetch::Request(request);
            let send = fetch.send_with_signal(&signal);
            let timeout = worker::Delay::from(std::time::Duration::from_secs(10));
            futures_util::pin_mut!(send, timeout);
            let mut response = match select(send, timeout).await {
                Either::Left((Ok(response), _)) => response,
                Either::Left((Err(error), _)) => return Err(error.to_string()),
                Either::Right((_, _)) => {
                    controller.abort();
                    return Err("the request timed out after 10000 ms".to_owned());
                }
            };
            let status = response.status_code();
            let bytes = response.bytes().await.map_err(|error| error.to_string())?;
            Ok(fr_api::SsoHttpResponse::new(status, bytes))
        }))
    }
}

// ---- Archive storage and project moves -------------------------------------------------------

/// The two seams the shared router needs on Workers: the `EXPORTS` R2 bucket for archive files
/// (when the binding exists; otherwise exports fall back to the database) and the `worker::Fetch`
/// transport a project move uses to reach its destination's import API. `state_for` in `lib.rs`
/// applies both, so the fetch entrypoint and the cron share them.
pub fn attach_worker_seams(state: fr_api::AppState, env: &Env) -> fr_api::AppState {
    let state =
        state.with_move_transport(Arc::new(crate::move_transport::WorkerMoveTransport::new()));
    match crate::archive::WorkerR2Store::new(env) {
        Ok(store) => state.with_archive_store(Arc::new(store)),
        Err(error) => {
            worker::console_log!("archive store: {error}; exports use the database");
            state
        }
    }
}

// ---- Webhook delivery --------------------------------------------------------------------------

/// The webhook delivery worker's transport: one POST with the shaped headers and body, following
/// redirects like the TypeScript `fetch`, with a 60-second whole-request timeout and a bounded answer.
pub struct WorkerWebhookTransport;

/// One text request with a whole-request `timeout`; `follow_redirects` false answers a 3xx as is
/// (`redirect: "manual"`).
async fn worker_send(
    request: HttpRequest,
    timeout: Duration,
    follow_redirects: bool,
) -> Result<HttpResponse, fr_api::HttpError> {
    let started = worker::Date::now().as_millis() as i64;
    let elapsed = || (worker::Date::now().as_millis() as i64 - started).max(0);
    let method = match request.method.as_str() {
        "POST" => worker::Method::Post,
        "GET" => worker::Method::Get,
        other => {
            return Err(fr_api::HttpError {
                message: format!("the {other} method is not supported"),
                ms: elapsed(),
            });
        }
    };
    let mut init = worker::RequestInit::new();
    init.with_method(method);
    let headers = worker::Headers::new();
    for (name, value) in &request.headers {
        if let Err(error) = headers.set(name, value) {
            return Err(fr_api::HttpError {
                message: format!("the {name} header is not valid: {error}"),
                ms: elapsed(),
            });
        }
    }
    init.with_headers(headers);
    if !follow_redirects {
        init.with_redirect(worker::RequestRedirect::Manual);
    }
    init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(&request.body)));
    let request = match worker::Request::new_with_init(&request.url, &init) {
        Ok(request) => request,
        Err(error) => {
            return Err(fr_api::HttpError {
                message: format!("the webhook URL is not valid: {error}"),
                ms: elapsed(),
            });
        }
    };
    let controller = worker::AbortController::default();
    let signal = controller.signal();
    let fetch = worker::Fetch::Request(request);
    let send = fetch.send_with_signal(&signal);
    let timeout_delay = worker::Delay::from(timeout);
    futures_util::pin_mut!(send, timeout_delay);
    let mut response = match select(send, timeout_delay).await {
        Either::Left((Ok(response), _)) => response,
        Either::Left((Err(error), _)) => {
            return Err(fr_api::HttpError {
                message: error.to_string(),
                ms: elapsed(),
            });
        }
        Either::Right(((), _)) => {
            controller.abort();
            return Err(fr_api::HttpError {
                message: format!("the request timed out after {} ms", timeout.as_millis()),
                ms: elapsed(),
            });
        }
    };
    let status = response.status_code();
    let body = match response.text().await {
        Ok(body) => body,
        Err(error) => {
            return Err(fr_api::HttpError {
                message: format!("the answer could not be read: {error}"),
                ms: elapsed(),
            });
        }
    };
    let body: String = body.chars().take(RESPONSE_LOG_CHARS).collect();
    Ok(HttpResponse {
        status,
        body,
        ms: elapsed(),
    })
}

impl fr_api::HttpTransport for WorkerWebhookTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a> {
        Box::pin(worker_send(request, WEBHOOK_TIMEOUT, true))
    }
}

/// Every gateway this Worker injects, in one place so the state builder reads as one list.
pub struct Gateways {
    pub stripe: Arc<dyn StripeGateway>,
    pub paddle: Arc<dyn PaddleGateway>,
    pub play: Arc<dyn PlayGateway>,
    pub play_tokens: Arc<dyn PlayTokenSource>,
    pub apple: Arc<dyn AppleGateway>,
    pub google_jwks: Arc<dyn GoogleJwksSource>,
}

impl Gateways {
    /// Builds the seams. A transport constructor only fails on a broken platform HTTP client,
    /// which a Worker cannot have; the message is returned so the caller can log it without the
    /// router losing the other seams.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            stripe: Arc::new(WorkerStripe::new()?),
            paddle: Arc::new(WorkerPaddle::new()?),
            play: Arc::new(WorkerPlay::new()?),
            play_tokens: Arc::new(WorkerPlayTokens::new()?),
            apple: Arc::new(WorkerApple::new()?),
            google_jwks: Arc::new(WorkerGoogleJwks::new()),
        })
    }
}

impl fr_api::AdsTransport for WorkerWebhookTransport {
    fn send<'a>(&'a self, request: fr_api::HttpRequest) -> fr_api::AdsFuture<'a> {
        Box::pin(worker::send::SendFuture::new(fr_api::HttpTransport::send(
            self, request,
        )))
    }
}

impl fr_api::webhook_delivery::ExportTransport for WorkerWebhookTransport {
    fn send<'a>(
        &'a self,
        request: fr_api::HttpRequest,
    ) -> fr_api::webhook_delivery::ExportFuture<'a> {
        Box::pin(worker::send::SendFuture::new(fr_api::HttpTransport::send(
            self, request,
        )))
    }

    /// A store notification forward: 10 s, and no redirect following unless asked.
    fn send_forward<'a>(
        &'a self,
        request: fr_api::HttpRequest,
        follow_redirects: bool,
    ) -> fr_api::webhook_delivery::ExportFuture<'a> {
        Box::pin(worker::send::SendFuture::new(worker_send(
            request,
            fr_api::webhook_delivery::FORWARD_TIMEOUT,
            follow_redirects,
        )))
    }
}

/// The Cloudflare for SaaS API over `worker::Fetch`: GET, POST and DELETE, no redirect following,
/// a 15-second whole-request timeout and the answer body read whole (Cloudflare's JSON envelope).
pub struct WorkerCloudflare;

impl fr_api::CloudflareTransport for WorkerCloudflare {
    fn send<'a>(
        &'a self,
        request: fr_api::CloudflareRequest,
    ) -> fr_api::CloudflareTransportFuture<'a> {
        Box::pin(worker::send::SendFuture::new(async move {
            let method = match request.method.as_str() {
                "GET" => worker::Method::Get,
                "POST" => worker::Method::Post,
                "DELETE" => worker::Method::Delete,
                other => return Err(format!("the {other} method is not supported")),
            };
            let mut init = worker::RequestInit::new();
            init.with_method(method);
            let headers = worker::Headers::new();
            for (name, value) in &request.headers {
                headers
                    .set(name, value)
                    .map_err(|error| format!("the {name} header is not valid: {error}"))?;
            }
            init.with_headers(headers);
            init.with_redirect(worker::RequestRedirect::Error);
            if let Some(body) = &request.body {
                init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(body)));
            }
            let request = worker::Request::new_with_init(&request.url, &init)
                .map_err(|error| format!("the Cloudflare URL is not valid: {error}"))?;
            let controller = worker::AbortController::default();
            let signal = controller.signal();
            let fetch = worker::Fetch::Request(request);
            let send = fetch.send_with_signal(&signal);
            let timeout = worker::Delay::from(CLOUDFLARE_TIMEOUT);
            futures_util::pin_mut!(send, timeout);
            let mut response = match select(send, timeout).await {
                Either::Left((Ok(response), _)) => response,
                Either::Left((Err(error), _)) => return Err(error.to_string()),
                Either::Right(((), _)) => {
                    controller.abort();
                    return Err(format!(
                        "the request timed out after {} ms",
                        CLOUDFLARE_TIMEOUT.as_millis()
                    ));
                }
            };
            let status = response.status_code();
            let body = response.text().await.map_err(|error| error.to_string())?;
            Ok(fr_api::CloudflareAnswer { status, body })
        }))
    }
}

/// The Cloudflare for SaaS gateway, when both `FULLREVENUE_CF_SAAS_ZONE_ID` and
/// `FULLREVENUE_CF_SAAS_API_TOKEN` are set on this Worker.
pub fn cloudflare_from_env(env: &Env) -> Option<Arc<dyn fr_api::CloudflareGateway>> {
    let config = fr_api::CloudflareConfig::from_vars(&|name| {
        env.var(name).ok().map(|value| value.to_string())
    })?;
    Some(Arc::new(fr_api::CloudflareClient::new(
        config,
        Arc::new(WorkerCloudflare),
    )))
}

/// `googleAccessToken(sa, BIGQUERY_SCOPE)` in the Worker: the same `TokenHttp` the Play tokens use.
pub struct WorkerBigQuery {
    inner: SendWrapper<GoogleServiceAccount<TokenHttp>>,
}

impl WorkerBigQuery {
    pub fn new() -> Result<Self, String> {
        let transport = TokenHttp::new().map_err(|error| error.to_string())?;
        Ok(Self {
            inner: SendWrapper::new(GoogleServiceAccount::new(transport)),
        })
    }
}

impl fr_api::webhook_delivery::integration_delivery::BigQueryToken for WorkerBigQuery {
    fn access_token<'a>(
        &'a self,
        service_account_json: &'a str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> fr_api::webhook_delivery::integration_delivery::BigQueryTokenFuture<'a> {
        let tokens = &self.inner;
        Box::pin(async move {
            let account = fr_stores::http::service_account_from_json(service_account_json)
                .map_err(|error| {
                    fr_api::webhook_delivery::integration_delivery::BigQueryAuthError {
                        message: error.to_string(),
                        transient: false,
                    }
                })?;
            tokens
                .access_token_for(&account, fr_stores::http::BIGQUERY_SCOPE, now)
                .await
                .map_err(|error| {
                    fr_api::webhook_delivery::integration_delivery::BigQueryAuthError {
                        message: error.to_string(),
                        transient: error.is_transient(),
                    }
                })
        })
    }
}

/// A refused service account is a credentials problem; an outage is transient.
fn play_token_error(error: fr_stores::http::GoogleTokenError) -> PlayTokenError {
    match error {
        fr_stores::http::GoogleTokenError::Credentials { message, .. } => {
            PlayTokenError::Credentials(message)
        }
        fr_stores::http::GoogleTokenError::Transient { message, .. } => {
            PlayTokenError::Transient(message)
        }
    }
}
