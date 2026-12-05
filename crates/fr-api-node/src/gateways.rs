//! The self-hosted binary's outbound seams: the store transports over `reqwest`, Google's OAuth
//! token source and OIDC key set, and the webhook delivery transport the interval tick sends through.
//!
//! Every transport is the `fr-stores` client (`AppleHttp`, `PlayHttp`, `StripeHttp`, `PaddleHttp`,
//! `GoogleServiceAccount`) wrapped behind the `fr-api` gateway traits, so the router never knows
//! whether it runs on Workers or on a plain TCP listener. The clients apply the same 15-second
//! timeout, no redirect following and redacted errors natively and on wasm; only the HTTP stack
//! differs.
//!
//! The webhook transport follows redirects (the TypeScript `fetch` default), times a whole attempt
//! out at 60 seconds, and keeps the first 4,096 characters of the answer for the delivery log.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use fr_api::{
    AppState, AppleFuture, AppleGateway, GoogleJwksSource, HttpFuture, HttpRequest, HttpResponse,
    JwksFuture, PaddleFuture, PaddleGateway, PlayFuture, PlayGateway, PlayTokenError,
    PlayTokenFuture, PlayTokenSource, StripeFuture, StripeGateway,
};
use fr_stores::apple::api::{AppleRequest, AppleTransport};
use fr_stores::google::api::{PlayRequest, PlayTransport, ServiceAccount};
use fr_stores::google_oidc::Jwks;
use fr_stores::http::{
    AppleHttp, GoogleServiceAccount, PaddleHttp, PlayHttp, REQUEST_TIMEOUT, StripeHttp, TokenHttp,
    USER_AGENT,
};
use fr_stores::paddle::api::{PaddleRequest, PaddleTransport};
use fr_stores::stripe::api::{StripeRequest, StripeTransport};

/// Google's OIDC signing keys, the URL the TypeScript fetches and caches for an hour.
pub const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// How long a fetched Google certificate set is reused.
pub const CERTS_TTL: Duration = Duration::from_secs(3_600);
/// One webhook attempt's whole-request timeout (`services/webhooks.ts`).
pub const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(60);
/// The answer prefix kept in a delivery's attempt log.
pub const RESPONSE_LOG_CHARS: usize = 4_096;
/// How often the self-hosted tick runs (the TypeScript cron's every minute).
pub const TICK_INTERVAL: Duration = Duration::from_secs(60);

// ---- Store transports --------------------------------------------------------------------------

/// `fr_stores::http::StripeHttp` as the router's `StripeGateway`.
pub struct HttpStripe {
    inner: StripeHttp,
}

impl HttpStripe {
    pub fn new() -> Result<Self, String> {
        StripeHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl StripeGateway for HttpStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(self.inner.send(request))
    }
}

/// `fr_stores::http::PaddleHttp` as the router's `PaddleGateway`.
pub struct HttpPaddle {
    inner: PaddleHttp,
}

impl HttpPaddle {
    pub fn new() -> Result<Self, String> {
        PaddleHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl PaddleGateway for HttpPaddle {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
        Box::pin(self.inner.send(request))
    }
}

/// `fr_stores::http::PlayHttp` as the router's `PlayGateway`.
pub struct HttpPlay {
    inner: PlayHttp,
}

impl HttpPlay {
    pub fn new() -> Result<Self, String> {
        PlayHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl PlayGateway for HttpPlay {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        Box::pin(self.inner.send(request))
    }
}

/// The service-account RS256 assertion and its one-hour token cache, as the router's
/// `PlayTokenSource`.
pub struct HttpPlayTokens {
    inner: GoogleServiceAccount<TokenHttp>,
}

impl HttpPlayTokens {
    pub fn new() -> Result<Self, String> {
        let transport = TokenHttp::new().map_err(|error| error.to_string())?;
        Ok(Self {
            inner: GoogleServiceAccount::new(transport),
        })
    }
}

impl PlayTokenSource for HttpPlayTokens {
    fn access_token<'a>(&'a self, account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        Box::pin(async move {
            self.inner
                .access_token(account, Utc::now())
                .await
                .map_err(play_token_error)
        })
    }
}

/// `fr_stores::http::AppleHttp` as the router's `AppleGateway`.
pub struct HttpApple {
    inner: AppleHttp,
}

impl HttpApple {
    pub fn new() -> Result<Self, String> {
        AppleHttp::new()
            .map(|inner| Self { inner })
            .map_err(|error| error.to_string())
    }
}

impl AppleGateway for HttpApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        Box::pin(self.inner.send(request))
    }
}

// ---- Google OIDC keys --------------------------------------------------------------------------

/// Google's OIDC certificate set over `reqwest`, cached for an hour. The notification route forces
/// a refresh by calling `fetch` again when a token names an unknown `kid`.
pub struct GoogleCerts {
    client: reqwest::Client,
    cache: Mutex<Option<(Jwks, Instant)>>,
}

impl GoogleCerts {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| format!("cannot build the Google certificates client: {error}"))?;
        Ok(Self {
            client,
            cache: Mutex::new(None),
        })
    }
}

impl GoogleJwksSource for GoogleCerts {
    fn fetch<'a>(&'a self) -> JwksFuture<'a> {
        Box::pin(async move {
            {
                let cache = self
                    .cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some((jwks, expires_at)) = cache.as_ref()
                    && Instant::now() < *expires_at
                {
                    return Ok(jwks.clone());
                }
            }
            let response = self
                .client
                .get(GOOGLE_CERTS_URL)
                .send()
                .await
                .map_err(|error| format!("Google's signing keys could not be fetched: {error}"))?;
            let status = response.status().as_u16();
            let body = response
                .text()
                .await
                .map_err(|error| format!("Google's signing keys could not be read: {error}"))?;
            if !(200..300).contains(&status) {
                return Err(format!("Google's signing keys answered HTTP {status}."));
            }
            let jwks: Jwks = serde_json::from_str(&body).map_err(|_| {
                "Google's signing keys are not the expected JSON document.".to_owned()
            })?;
            *self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some((jwks.clone(), Instant::now() + CERTS_TTL));
            Ok(jwks)
        })
    }
}

// ---- Single sign-on ---------------------------------------------------------------------------

/// The single sign-on transport: discovery, the token endpoint, the JWKS and DNS-over-HTTPS. `fetch`
/// in the TypeScript never follows a redirect (the `fr-ee` modules refuse a 3xx themselves) and a
/// 10-second timeout bounds the identity provider; DoH is given the same bound.
pub struct SsoReqwestTransport {
    client: reqwest::Client,
}

impl SsoReqwestTransport {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the single sign-on client: {error}"))?;
        Ok(Self { client })
    }
}

impl fr_api::SsoTransport for SsoReqwestTransport {
    fn send<'a>(&'a self, request: fr_api::SsoHttpRequest) -> fr_api::SsoFuture<'a> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
                .map_err(|_| format!("the {} method is not valid", request.method.as_str()))?;
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            let response = builder
                .body(request.body.unwrap_or_default())
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let status = response.status().as_u16();
            let body = response.bytes().await.map_err(|error| error.to_string())?;
            Ok(fr_api::SsoHttpResponse::new(status, body.to_vec()))
        })
    }
}

// ---- Webhook delivery --------------------------------------------------------------------------

/// The webhook delivery worker's transport: one POST with the shaped headers and body, following
/// redirects like the TypeScript `fetch`, timed out at 60 seconds, answer capped.
pub struct ReqwestTransport {
    client: reqwest::Client,
    /// Store notification forwards to a guarded URL: a 3xx is the answer (`redirect: "manual"`).
    no_redirects: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(WEBHOOK_TIMEOUT)
            .build()
            .map_err(|error| format!("cannot build the webhook client: {error}"))?;
        let no_redirects = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(WEBHOOK_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the forward client: {error}"))?;
        Ok(Self {
            client,
            no_redirects,
        })
    }

    /// One text request through `client` with a whole-request `timeout`.
    async fn send_text(
        client: &reqwest::Client,
        request: HttpRequest,
        timeout: Duration,
    ) -> Result<HttpResponse, fr_api::HttpError> {
        let started = Instant::now();
        let ms = |started: Instant| started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| {
            fr_api::HttpError {
                message: format!("the {} method is not valid", request.method),
                ms: ms(started),
            }
        })?;
        let mut builder = client.request(method, &request.url).timeout(timeout);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        let response =
            builder
                .body(request.body)
                .send()
                .await
                .map_err(|error| fr_api::HttpError {
                    message: if error.is_timeout() {
                        format!("the request timed out after {} ms", timeout.as_millis())
                    } else {
                        error.to_string()
                    },
                    ms: ms(started),
                })?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|error| fr_api::HttpError {
            message: format!("the answer could not be read: {error}"),
            ms: ms(started),
        })?;
        Ok(HttpResponse {
            status,
            body: text.chars().take(RESPONSE_LOG_CHARS).collect(),
            ms: ms(started),
        })
    }
}

impl fr_api::AdsTransport for ReqwestTransport {
    fn send<'a>(&'a self, request: fr_api::HttpRequest) -> fr_api::AdsFuture<'a> {
        Box::pin(fr_api::HttpTransport::send(self, request))
    }
}

/// `googleAccessToken(sa, BIGQUERY_SCOPE)`: the BigQuery integration's service-account token,
/// through the same cache and RS256 assertion as Play.
pub struct BigQueryAccounts {
    inner: GoogleServiceAccount<TokenHttp>,
}

impl BigQueryAccounts {
    pub fn new() -> Result<Self, String> {
        let transport = TokenHttp::new().map_err(|error| error.to_string())?;
        Ok(Self {
            inner: GoogleServiceAccount::new(transport),
        })
    }
}

impl fr_api::webhook_delivery::integration_delivery::BigQueryToken for BigQueryAccounts {
    fn access_token<'a>(
        &'a self,
        service_account_json: &'a str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> fr_api::webhook_delivery::integration_delivery::BigQueryTokenFuture<'a> {
        Box::pin(async move {
            let account = fr_stores::http::service_account_from_json(service_account_json)
                .map_err(|error| {
                    fr_api::webhook_delivery::integration_delivery::BigQueryAuthError {
                        message: error.to_string(),
                        transient: false,
                    }
                })?;
            self.inner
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

impl fr_api::webhook_delivery::ExportTransport for ReqwestTransport {
    fn send<'a>(
        &'a self,
        request: fr_api::HttpRequest,
    ) -> fr_api::webhook_delivery::ExportFuture<'a> {
        Box::pin(fr_api::HttpTransport::send(self, request))
    }

    /// A store notification forward: 10 s, and no redirect following unless asked.
    fn send_forward<'a>(
        &'a self,
        request: fr_api::HttpRequest,
        follow_redirects: bool,
    ) -> fr_api::webhook_delivery::ExportFuture<'a> {
        let client = if follow_redirects {
            &self.client
        } else {
            &self.no_redirects
        };
        Box::pin(Self::send_text(
            client,
            request,
            fr_api::webhook_delivery::FORWARD_TIMEOUT,
        ))
    }

    fn sleep<'a>(
        &'a self,
        ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(tokio::time::sleep(std::time::Duration::from_millis(ms)))
    }

    /// A data export's upload: the shaped request with its bytes untouched (a gzip CSV, a multipart
    /// part), and the answer's headers (`ETag`) kept for the multipart protocol.
    fn send_bytes<'a>(
        &'a self,
        request: fr_api::webhook_delivery::HttpBytesRequest,
    ) -> fr_api::webhook_delivery::ExportBytesFuture<'a> {
        Box::pin(async move {
            let started = Instant::now();
            let ms = |started: Instant| started.elapsed().as_millis().min(i64::MAX as u128) as i64;
            let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| {
                fr_api::HttpError {
                    message: format!("the {} method is not valid", request.method),
                    ms: ms(started),
                }
            })?;
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            let response =
                builder
                    .body(request.body)
                    .send()
                    .await
                    .map_err(|error| fr_api::HttpError {
                        message: if error.is_timeout() {
                            format!(
                                "the request timed out after {} ms",
                                WEBHOOK_TIMEOUT.as_millis()
                            )
                        } else {
                            error.to_string()
                        },
                        ms: ms(started),
                    })?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_owned(),
                        value.to_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            let body = response.bytes().await.map_err(|error| fr_api::HttpError {
                message: format!("the answer could not be read: {error}"),
                ms: ms(started),
            })?;
            Ok(fr_api::webhook_delivery::HttpBytesResponse {
                status,
                body: body.to_vec(),
                headers,
                ms: ms(started),
            })
        })
    }
}

impl fr_api::HttpTransport for ReqwestTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a> {
        Box::pin(Self::send_text(&self.client, request, WEBHOOK_TIMEOUT))
    }
}

// ---- State -------------------------------------------------------------------------------------

/// The mailer the data-export tick passes to `DataExportOptions`: the deployment's own (the
/// `send_email` binding, SMTP or the log driver). Without it, an email export records "The email with
/// the download links could not be sent." and retries transiently for ever.
pub fn export_mailer(state: &AppState) -> Option<&dyn fr_api::Mailer> {
    state
        .mailer()
        .map(|mailer| mailer.as_ref() as &dyn fr_api::Mailer)
}

/// The outbound seams the self-hosted router gets.
pub struct StoreGateways {
    pub stripe: Arc<dyn StripeGateway>,
    pub paddle: Arc<dyn PaddleGateway>,
    pub play: Arc<dyn PlayGateway>,
    pub play_tokens: Arc<dyn PlayTokenSource>,
    pub apple: Arc<dyn AppleGateway>,
    pub google_jwks: Arc<dyn GoogleJwksSource>,
}

impl StoreGateways {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            stripe: Arc::new(HttpStripe::new()?),
            paddle: Arc::new(HttpPaddle::new()?),
            play: Arc::new(HttpPlay::new()?),
            play_tokens: Arc::new(HttpPlayTokens::new()?),
            apple: Arc::new(HttpApple::new()?),
            google_jwks: Arc::new(GoogleCerts::new()?),
        })
    }
}

/// The Cloudflare for SaaS API over `reqwest`: GET, POST and DELETE, a 15-second whole-request
/// timeout and no redirect following, so the bearer token only goes to `api.cloudflare.com`.
pub struct HttpCloudflare {
    client: reqwest::Client,
}

impl HttpCloudflare {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the Cloudflare client: {error}"))?;
        Ok(Self { client })
    }
}

impl fr_api::CloudflareTransport for HttpCloudflare {
    fn send<'a>(
        &'a self,
        request: fr_api::CloudflareRequest,
    ) -> fr_api::CloudflareTransportFuture<'a> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|error| format!("the {} method is not valid: {error}", request.method))?;
            let mut outgoing = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                outgoing = outgoing.header(name, value);
            }
            if let Some(body) = &request.body {
                outgoing = outgoing.body(body.clone());
            }
            let answer = outgoing.send().await.map_err(|error| error.to_string())?;
            let status = answer.status().as_u16();
            let body = answer.text().await.map_err(|error| error.to_string())?;
            Ok(fr_api::CloudflareAnswer { status, body })
        })
    }
}

/// The Cloudflare for SaaS gateway, when the two variables are set.
pub fn cloudflare_from_env(
    read: &dyn Fn(&str) -> Option<String>,
) -> Option<Arc<dyn fr_api::CloudflareGateway>> {
    let config = fr_api::CloudflareConfig::from_vars(read)?;
    let transport = match HttpCloudflare::new() {
        Ok(transport) => transport,
        Err(error) => {
            eprintln!("fullrevenue: Cloudflare for SaaS is off: {error}");
            return None;
        }
    };
    Some(Arc::new(fr_api::CloudflareClient::new(
        config,
        Arc::new(transport),
    )))
}

/// The paywall and funnel AI's provider calls (`services/paywall-ai.ts`): one POST with a JSON
/// body, a 120-second whole-request timeout, no redirects (the key only goes to the provider), and
/// the whole answer read.
pub struct AiReqwest {
    client: reqwest::Client,
}

impl AiReqwest {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(fr_api::paywall_ai::TIMEOUT_SECONDS))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the AI client: {error}"))?;
        Ok(Self { client })
    }
}

impl fr_api::paywall_ai::AiHttp for AiReqwest {
    fn post(
        &self,
        request: fr_api::paywall_ai::AiHttpRequest,
    ) -> fr_api::paywall_ai::AiFuture<'_, Result<fr_api::paywall_ai::AiHttpResponse, String>> {
        Box::pin(async move {
            let mut builder = self.client.post(&request.url).body(request.body);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            let response = builder.send().await.map_err(|error| {
                if error.is_timeout() {
                    "The language model did not answer in time.".to_owned()
                } else {
                    format!(
                        "The language model could not be reached: {}",
                        error.without_url()
                    )
                }
            })?;
            let status = response.status().as_u16();
            let body = response.text().await.map_err(|error| {
                format!(
                    "The language model's answer could not be read: {}",
                    error.without_url()
                )
            })?;
            Ok(fr_api::paywall_ai::AiHttpResponse { status, body })
        })
    }
}

/// The state from an explicit variable lookup (tests and [`state_from_env`]).
pub fn state_from_lookup(
    read: &dyn Fn(&str) -> Option<String>,
    database_url: Option<String>,
) -> Result<AppState, String> {
    let mut state =
        AppState::from_vars(read, database_url, Utc::now).map_err(|error| error.to_string())?;
    let gateways = StoreGateways::new()?;
    state = state
        .with_stripe_gateway(gateways.stripe)
        .with_paddle_gateway(gateways.paddle)
        .with_play_gateway(gateways.play)
        .with_play_tokens(gateways.play_tokens)
        .with_apple_gateway(gateways.apple)
        .with_google_jwks(gateways.google_jwks)
        .with_sso_transport(std::sync::Arc::new(SsoReqwestTransport::new()?))
        .with_ads_transport(std::sync::Arc::new(ReqwestTransport::new()?))
        .with_export_transport(std::sync::Arc::new(ReqwestTransport::new()?))
        .with_ai_http(std::sync::Arc::new(AiReqwest::new()?));
    // Cloudflare for SaaS: a no-op unless the zone id and API token are both set.
    if let Some(gateway) = cloudflare_from_env(read) {
        state = state.with_cloudflare_gateway(gateway);
    }
    // Project moves reach the destination's import API over rustls; a 15-second timeout and no
    // redirects, so the import token only goes to the confirmed URL.
    state =
        state.with_move_transport(Arc::new(crate::move_transport::ReqwestMoveTransport::new()?));
    // Email: SMTP when `FULLREVENUE_SMTP_URL` is set, the log driver otherwise (`entry.node.ts`).
    state = state.with_mailer(crate::mailer::mailer_from_env(read)?);
    if let Some(store) = crate::archive::archive_store_from_env(read)? {
        state = state.with_archive_store(store);
    }
    Ok(state)
}

/// The self-hosted state: `FULLREVENUE_DATABASE_URL`, then `DATABASE_URL`, plus every setting
/// [`AppState::from_vars`] reads.
pub fn state_from_env() -> Result<AppState, String> {
    let database_url = ["FULLREVENUE_DATABASE_URL", "DATABASE_URL"]
        .iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        });
    state_from_lookup(&|name| std::env::var(name).ok(), database_url)
}

/// One log line for a maintenance phase that did something (or failed).
fn log_maintenance(
    what: &str,
    result: Result<fr_api::MaintenanceReport, fr_api::MaintenanceError>,
) {
    match result {
        Ok(report) if report.is_quiet() => {}
        Ok(report) => eprintln!(
            "{what}: {}",
            serde_json::to_string(&report).unwrap_or_default()
        ),
        Err(error) => eprintln!("{what}: {error}"),
    }
}

/// Starts the self-hosted tick on the current Tokio runtime: every minute, send due webhook
/// deliveries; once an hour, prune attempt logs older than 30 days. The task ends with the runtime.
pub fn spawn_delivery_tick(state: AppState) {
    let Some(database_url) = state.database_url().map(str::to_owned) else {
        eprintln!("fullrevenue: the webhook tick is off: no database URL");
        return;
    };
    let transport = match ReqwestTransport::new() {
        Ok(transport) => Arc::new(transport),
        Err(error) => {
            eprintln!("fullrevenue: the webhook tick is off: {error}");
            return;
        }
    };
    let state_for_ticks = state.clone();
    // BigQuery's service-account exchange, shared by every tick (its token cache lives inside).
    let bigquery = BigQueryAccounts::new().ok();
    // The billing tick's Stripe transport (Cloud only; a self-hosted deployment has no billing).
    let billing_stripe = HttpStripe::new().ok();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // `interval` fires immediately; the TypeScript cron's first run is a minute after boot.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let now = Utc::now();
            // Store-side jobs first (EXPIRATION, voided purchases, Refund Control answers), so the
            // events they record are delivered by this run. Forward retries are the Worker's only
            // (#167): here a forward always runs to its answer.
            let maintenance = fr_api::MaintenanceOptions {
                forward_retries: false,
            };
            log_maintenance(
                "store tick",
                fr_api::run_store_tick(&state_for_ticks, now, maintenance).await,
            );
            match fr_api::run_delivery_tick(Some(&database_url), transport.as_ref(), now).await {
                Ok(0) => {}
                Ok(sent) => eprintln!("webhook tick: {sent} delivery attempt(s)"),
                Err(error) => eprintln!("webhook tick: {error}"),
            }
            let secret_key = state_for_ticks.store_secret_key().ok().flatten();
            let runtime = fr_api::webhook_delivery::integration_delivery::IntegrationRuntime {
                secret_key: secret_key.as_ref(),
                dashboard_url: state_for_ticks.public_url().map(str::to_owned),
                strict_urls: false,
                bigquery: bigquery.as_ref().map(|accounts| {
                    accounts as &dyn fr_api::webhook_delivery::integration_delivery::BigQueryToken
                }),
            };
            match fr_api::webhook_delivery::integration_delivery::run_delivery_tick(
                Some(&database_url),
                transport.as_ref(),
                now,
                &runtime,
            )
            .await
            {
                Ok(0) => {}
                Ok(sent) => eprintln!("integration tick: {sent} delivery attempt(s)"),
                Err(error) => eprintln!("integration tick: {error}"),
            }
            // Scheduled data exports: queue the due jobs, write their files, email the links and
            // prune the seven-day-old email files. The transport is the same reqwest client.
            let link_material = std::env::var("FULLREVENUE_ENCRYPTION_KEY")
                .ok()
                .or_else(|| std::env::var("FULLREVENUE_SIGNING_KEY").ok());
            let secret_key = state_for_ticks.store_secret_key().ok().flatten();
            let export_mailer = export_mailer(&state_for_ticks);
            let tick_started = std::time::Instant::now();
            let tick_clock = move || tick_started.elapsed().as_secs_f64() * 1000.0;
            let exports = fr_api::webhook_delivery::DataExportOptions {
                transport: Some(transport.as_ref()),
                mailer: export_mailer,
                store: None,
                public_url: state_for_ticks
                    .public_url()
                    .unwrap_or("http://localhost:8787"),
                link_material: link_material.as_deref(),
                secret_key: secret_key.as_ref(),
                strict_urls: false,
                page_rows: None,
                min_part_bytes: None,
                limit: 5,
                part_rows: None,
                budget_ms: 20_000,
                clock_ms: Some(&tick_clock),
            };
            match fr_api::webhook_delivery::run_data_export_tick(Some(&database_url), now, &exports)
                .await
            {
                Ok(report) if report.queued == 0 && report.worked == 0 && report.pruned == 0 => {}
                Ok(report) => eprintln!(
                    "data export tick: {} queued, {} worked, {} pruned",
                    report.queued, report.worked, report.pruned
                ),
                Err(error) => eprintln!("data export tick: {error}"),
            }
            // The rest of the TypeScript tick: credentials, store prices, alerts, win-back,
            // payment recovery, AdMob, pruning and the funnel visitors' 7-day purge.
            log_maintenance(
                "maintenance tick",
                fr_api::run_maintenance_tick(&state_for_ticks, now, maintenance).await,
            );
            // FullRevenue Cloud billing (`services/billing/{meter,gate}.ts`): the go-live
            // gate's holds, releases and emails, then the meter and the Stripe reconcile.
            if state_for_ticks.billing().is_some() {
                let billing = fr_api::BillingTickDeps {
                    config: state_for_ticks.billing(),
                    stripe: billing_stripe
                        .as_ref()
                        .map(|stripe| stripe as &dyn StripeGateway),
                    mailer: crate::gateways::export_mailer(&state_for_ticks),
                    public_url: state_for_ticks.public_url(),
                    force: false,
                    hold_only: false,
                };
                match fr_api::run_gate_tick(Some(&database_url), now, &billing).await {
                    Ok(report) if report.work == 0 => {}
                    Ok(report) => eprintln!(
                        "gate tick: {} held, {} released, {} expired, {} live, {} notice(s)",
                        report.held,
                        report.released,
                        report.expired,
                        report.marked_live,
                        report.notices
                    ),
                    Err(error) => eprintln!("gate tick: {error}"),
                }
                match fr_api::run_billing_tick(Some(&database_url), now, &billing).await {
                    Ok(report) if report.work == 0 => {}
                    Ok(report) => eprintln!(
                        "billing tick: {} project(s), {} reported, {} reconciled, {} notice(s)",
                        report.projects, report.reported, report.reconciled, report.notices
                    ),
                    Err(error) => eprintln!("billing tick: {error}"),
                }
            }
            // The weekly insights digest (`services/insights/digest.ts`): after Monday 06:00 UTC,
            // one project a minute — a ready digest its Refresh wrote but never emailed, else a
            // project due its week. Cloud always runs it; a self-hosted server only with
            // `FULLREVENUE_INSIGHTS_DIGEST=on` and a model key (`insights_digest_enabled`).
            match fr_api::run_insights_digest(&state_for_ticks, Some(&database_url), now, false)
                .await
            {
                Ok(report) => {
                    if report.generated > 0 || report.emailed > 0 || report.failed > 0 {
                        eprintln!(
                            "insights digest: {} generated, {} emailed, {} failed ({})",
                            report.generated,
                            report.emailed,
                            report.failed,
                            report.project.as_deref().unwrap_or("-")
                        );
                    }
                }
                Err(error) => eprintln!("insights digest: {error}"),
            }
            if now.timestamp().rem_euclid(3_600) < TICK_INTERVAL.as_secs() as i64 {
                // Exchange rates: today's ECB and currency-API rates into `fx_rates`.
                match fr_api::fx::run_fx_refresh_tick(Some(&database_url), transport.as_ref(), now)
                    .await
                {
                    Ok(report) if report.ecb_days == 0 && report.usd_days == 0 => {}
                    Ok(report) => eprintln!(
                        "fx refresh: {} ECB day(s), {} currency-API day(s)",
                        report.ecb_days, report.usd_days
                    ),
                    Err(error) => eprintln!("fx refresh: {error}"),
                }
                match fr_api::run_delivery_prune_tick(Some(&database_url), now).await {
                    Ok(0) => {}
                    Ok(changed) => {
                        eprintln!("webhook attempt-log prune: {changed} delivery row(s) changed")
                    }
                    Err(error) => eprintln!("webhook attempt-log prune: {error}"),
                }
            }
            // Daily chart rollups last, within their budget (`services/scheduled.ts`).
            if let Some(budget_ms) = fr_api::rollup_budget(&|name| std::env::var(name).ok()) {
                match fr_api::run_rollup_tick(&state_for_ticks, now, budget_ms).await {
                    Ok(run) if run.is_quiet() => {}
                    Ok(run) => eprintln!(
                        "rollups: {}",
                        serde_json::to_string(&run).unwrap_or_default()
                    ),
                    Err(error) => eprintln!("rollups: {error}"),
                }
            }
        }
    });
}

/// Starts the archive half of the self-hosted tick on the current Tokio runtime: every minute,
/// carry due project moves forward (`processServerMoves`) and, once an hour, delete the files of
/// exports past their seven-day expiry. The task ends with the runtime.
pub fn spawn_archive_tick(state: AppState) {
    if state.database_url().is_none() {
        eprintln!("fullrevenue: the archive tick is off: no database URL");
        return;
    }
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(TICK_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // `interval` fires immediately; the TypeScript cron's first run is a minute after boot.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let now = Utc::now();
            match state.process_moves(10_000).await {
                Ok(0) => {}
                Ok(moved) => eprintln!("move tick: {moved} move(s) advanced"),
                Err(error) => eprintln!("move tick: {error}"),
            }
            // Enterprise: expired sign-in state, and the hourly audit log retention purge.
            match fr_api::run_enterprise_tick(&state, now).await {
                Ok(0) => {}
                Ok(purged) => eprintln!("enterprise tick: {purged} audit row(s) purged"),
                Err(error) => eprintln!("enterprise tick: {error}"),
            }
            if now.timestamp().rem_euclid(3_600) < TICK_INTERVAL.as_secs() as i64 {
                match state.cleanup_expired_exports(now, 50).await {
                    Ok(0) => {}
                    Ok(cleaned) => {
                        eprintln!("archive cleanup: {cleaned} expired export(s) removed")
                    }
                    Err(error) => eprintln!("archive cleanup: {error}"),
                }
            }
        }
    });
}

/// Nightly benchmarks: one project per hour step at/after 02:00 UTC, matching the Worker cron.
pub fn spawn_benchmark_tick(state: AppState) {
    if !state.benchmarks_enabled() {
        return;
    }
    let Some(database_url) = state.database_url().map(str::to_owned) else {
        return;
    };
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(3_600));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let now = Utc::now();
            if chrono::Timelike::hour(&now) != 2 {
                continue;
            }
            let options = fr_api::JobOptions {
                enabled: true,
                force: false,
                max_projects: Some(1),
                benchmark: None,
            };
            match fr_api::run_benchmark_tick(Some(&database_url), now, &options).await {
                Ok(report) if report.computed == 0 && !report.aggregated => {}
                Ok(report) => eprintln!(
                    "benchmark tick: {} computed, {} groups, aggregated {}",
                    report.computed, report.groups, report.aggregated
                ),
                Err(error) => eprintln!("benchmark tick: {error}"),
            }
        }
    });
}

/// `deps.kick()` in the self-hosted binary (`kick()` in `entry.node.ts`): the delivery halves of the
/// tick run as soon as a kicking request was answered, instead of waiting for the minute tick.
///
/// Requests only [`Notify::notify_one`]: a burst of kicks while a run is in progress coalesces into
/// one more run, like the TypeScript's single `kickTimer` plus `rerun`. A kicked run beside the
/// minute tick is safe: webhook and integration deliveries are claimed under a lease, so the second
/// run claims nothing it should not.
pub fn spawn_kick_listener(state: AppState) -> Arc<tokio::sync::Notify> {
    let kick = Arc::new(tokio::sync::Notify::new());
    let Some(database_url) = state.database_url().map(str::to_owned) else {
        return kick;
    };
    let transport = match ReqwestTransport::new() {
        Ok(transport) => transport,
        Err(error) => {
            eprintln!("fullrevenue: request-kicked deliveries are off: {error}");
            return kick;
        }
    };
    let bigquery = BigQueryAccounts::new().ok();
    let listener = kick.clone();
    tokio::spawn(async move {
        loop {
            listener.notified().await;
            let now = Utc::now();
            // Cloud's go-live gate holds a paused account's new production deliveries first; a
            // kicked run only holds, the minute tick releases (`runGate({ holdOnly })`).
            if state.billing().is_some() {
                let billing = fr_api::BillingTickDeps {
                    config: state.billing(),
                    stripe: None,
                    mailer: None,
                    public_url: state.public_url(),
                    force: false,
                    hold_only: true,
                };
                if let Err(error) = fr_api::run_gate_tick(Some(&database_url), now, &billing).await
                {
                    eprintln!("gate tick (kick): {error}");
                }
            }
            match fr_api::run_delivery_tick(Some(&database_url), &transport, now).await {
                Ok(0) => {}
                Ok(sent) => eprintln!("webhook tick (kick): {sent} delivery attempt(s)"),
                Err(error) => eprintln!("webhook tick (kick): {error}"),
            }
            let secret_key = state.store_secret_key().ok().flatten();
            let runtime = fr_api::webhook_delivery::integration_delivery::IntegrationRuntime {
                secret_key: secret_key.as_ref(),
                dashboard_url: state.public_url().map(str::to_owned),
                strict_urls: false,
                bigquery: bigquery.as_ref().map(|accounts| {
                    accounts as &dyn fr_api::webhook_delivery::integration_delivery::BigQueryToken
                }),
            };
            match fr_api::webhook_delivery::integration_delivery::run_delivery_tick(
                Some(&database_url),
                &transport,
                now,
                &runtime,
            )
            .await
            {
                Ok(0) => {}
                Ok(sent) => eprintln!("integration tick (kick): {sent} delivery attempt(s)"),
                Err(error) => eprintln!("integration tick (kick): {error}"),
            }
        }
    });
    kick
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
    const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

    fn lookup(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn every_gateway_is_injected_into_the_state() {
        let read = lookup(&[
            ("FULLREVENUE_EDITION", "cloud"),
            ("FULLREVENUE_SIGNING_KEY", SIGNING_KEY),
            ("FULLREVENUE_ENCRYPTION_KEY", KEY_A),
            ("FULLREVENUE_LICENSE_KEY", "dev"),
            // Keep the test's working tree clean: no `.data/archives` folder.
            ("FULLREVENUE_ARCHIVE_DIR", "db"),
        ]);
        let state = state_from_lookup(&read, Some("sqlite://example.db".to_owned()))
            .expect("the gateways build");
        assert_eq!(
            state.network_seams(),
            fr_api::NetworkSeams {
                stripe: true,
                paddle: true,
                apple: true,
                play: true,
                play_tokens: true,
                google_jwks: true,
            }
        );
        assert_eq!(state.edition(), fr_api::Edition::Cloud);
        assert!(state.enterprise().is_some());
        assert_eq!(state.store_secret_key().unwrap().unwrap().id(), "648aa5c5");
        assert!(
            export_mailer(&state).is_some(),
            "the log driver stands in when FULLREVENUE_SMTP_URL is unset"
        );
    }

    #[tokio::test]
    async fn an_email_export_reaches_the_deployment_mailer() {
        use fr_api::{MailFuture, Mailer, OutgoingMail};

        #[derive(Default)]
        struct Recording {
            sent: Mutex<Vec<OutgoingMail>>,
        }
        impl Mailer for Recording {
            fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
                Box::pin(async move {
                    self.sent.lock().unwrap().push(mail);
                    Ok(true)
                })
            }
        }

        let recording = Arc::new(Recording::default());
        let state = AppState::new(None, chrono::Utc::now)
            .with_mailer(Arc::clone(&recording) as Arc<dyn Mailer>);
        let mailer = export_mailer(&state).expect("the tick's mailer");
        assert!(
            mailer
                .send(OutgoingMail {
                    to: "ana@example.com".to_owned(),
                    subject: "Email export: data export for 2026-09-01 (1 file)".to_owned(),
                    text: "Download: https://up.vocostar.com/v2/data-exports/download/x".to_owned(),
                    html: "<p>Download</p>".to_owned(),
                    reply_to: None,
                    headers: Vec::new(),
                    from_name: None,
                    from: None,
                })
                .await
                .expect("the export email"),
            "the run's email is accepted instead of failing transiently"
        );
        assert_eq!(recording.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_bad_signing_key_is_reported_not_ignored() {
        let read = lookup(&[("FULLREVENUE_SIGNING_KEY", "not-base64")]);
        assert!(state_from_lookup(&read, None).is_err());
    }
}
