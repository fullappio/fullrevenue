//! Runtime state shared by the router's handlers.
//!
//! The database URL, the clock and the deployment's sign-in policy are the only things the ported
//! routes need, and all three are injected: the clock so tests are deterministic and Workers can use
//! `worker::Date`, the URL so no handler reads the environment or owns a pool. A handler opens one
//! client per request and drops it before answering: on Workers it is the D1 binding installed at
//! startup (`fr_db::install_d1`), and the self-hosted binary opens the SQLite file the URL names.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::apple_client::AppleGateway;
use crate::cloudflare::CloudflareGateway;
use crate::google_client::{GoogleJwksSource, PlayGateway, PlayTokenSource};

// Declared here, not in `lib.rs`: these seams belong to the state that holds them.
#[path = "amazon_client.rs"]
pub(crate) mod amazon_client;
#[path = "galaxy_client.rs"]
pub(crate) mod galaxy_client;
use crate::paddle_client::PaddleGateway;
use crate::signing::{SeedError, Signer};
use crate::sso::SsoTransport;
use crate::stripe_client::StripeGateway;

/// `FULLREVENUE_EDITION=cloud` is FullRevenue Cloud; anything else (the default) is self-hosted, the
/// same two values `Deps.edition` takes in `apps/server/src/context.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    SelfHosted,
    Cloud,
}

impl Edition {
    /// The string in every dashboard answer (`account.edition`, `GET /auth/config`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfHosted => "self-hosted",
            Self::Cloud => "cloud",
        }
    }
}

/// `deps.assistant` on this deployment: the demo when `FULLREVENUE_ASSISTANT_FAKE=1`, else the
/// provider key (`assistantModelFromEnv`) with the real tool catalog and the `reqwest` transport.
/// A Worker builds its own (the `AI` binding and `Fetch`); this helper is the self-host half.
fn assistant_runtime_from_env(
    read: &dyn Fn(&str) -> Option<String>,
) -> Option<fr_assistant::AssistantRuntime> {
    let value = |name: &str| {
        read(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if value("FULLREVENUE_ASSISTANT_FAKE").as_deref() == Some("1") {
        let mut runtime = fr_assistant::AssistantRuntime::demo();
        runtime.caps =
            fr_assistant::caps::caps_from_env(value("FULLREVENUE_ASSISTANT_CAPS").as_deref());
        return Some(runtime);
    }
    let chosen = fr_assistant::assistant_model_from_env(read, false)?;
    for warning in &chosen.warnings {
        eprintln!("assistant: {warning}");
    }
    let caps = fr_assistant::caps::caps_from_env(value("FULLREVENUE_ASSISTANT_CAPS").as_deref());
    #[cfg(not(target_arch = "wasm32"))]
    {
        let transport = fr_assistant::native::ReqwestTransport::new().ok()?;
        Some(fr_assistant::AssistantRuntime {
            provider: chosen.model.provider.label().to_owned(),
            model: chosen.model.clone(),
            transport: std::sync::Arc::new(transport),
            executor: None,
            tools: fr_assistant::api_tools(),
            caps,
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (chosen, caps);
        None
    }
}

/// Who may create an account, from `apps/server/src/entry.node.ts`: `FULLREVENUE_ALLOW_SIGNUP=true`
/// opens it, the self-hosted default lets only the first account (the owner) sign up, and Cloud is
/// always open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignupMode {
    Open,
    OwnerOnly,
}

/// The paywall AI model this deployment has, as `paywallModelFromEnv` picks it (`services/paywall-ai.ts`):
/// `AI_GATEWAY_API_KEY` first (Vercel AI Gateway), then `OPENAI_API_KEY`, then (self-host)
/// `ANTHROPIC_API_KEY`. The Workers AI binding is not wired yet, so a Cloud worker without either key
/// answers "no model" where the TypeScript would use Kimi K2.6.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaywallAi {
    /// The string the dashboard shows: "Vercel AI Gateway", "OpenAI" or "Anthropic".
    pub provider: &'static str,
    pub model: String,
}

/// The provider and model id of `paywallModelFromEnv` for a keyed provider (the Worker adds the
/// Workers AI binding when none is set).
fn paywall_model_from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<PaywallAi> {
    crate::paywall_ai::PaywallAiConfig::from_env(env).map(|config| PaywallAi {
        provider: config.provider(),
        model: config.model,
    })
}

/// The `&'static` label of a provider name.
fn provider_label(provider: &str) -> &'static str {
    match provider {
        crate::paywall_ai::GATEWAY_PROVIDER => crate::paywall_ai::GATEWAY_PROVIDER,
        "OpenAI" => "OpenAI",
        "Anthropic" => "Anthropic",
        "Workers AI" => "Workers AI",
        "Fake" => "Fake",
        _ => "Custom",
    }
}

/// The Stripe Connect platform configuration (`services/stripe-connect-config.ts`).
/// Without a client id, a secret key and a webhook secret, Connect is unavailable; the platform
/// `stripe-connect` endpoint then answers 404 like the TypeScript.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StripeConnectConfig {
    /// The platform's OAuth client id (`ca_…`).
    pub client_id: Option<String>,
    /// The platform's live secret key (`sk_live_…`).
    pub secret_key: Option<String>,
    /// Optional `sk_test_…`: connections in test mode act with it.
    pub test_secret_key: Option<String>,
    /// Signing secrets of the platform's Connect webhook endpoints (live and test).
    pub webhook_secrets: Vec<String>,
}

impl StripeConnectConfig {
    /// `stripeConnectFromEnv`: `undefined` when nothing is configured.
    fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<Self> {
        let read = |name: &str| {
            env(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let config = Self {
            client_id: read("FULLREVENUE_STRIPE_CONNECT_CLIENT_ID"),
            secret_key: read("FULLREVENUE_STRIPE_CONNECT_SECRET_KEY"),
            test_secret_key: read("FULLREVENUE_STRIPE_CONNECT_TEST_SECRET_KEY"),
            webhook_secrets: env("FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|secret| !secret.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        (config.client_id.is_some()
            || config.secret_key.is_some()
            || config.test_secret_key.is_some()
            || !config.webhook_secrets.is_empty())
        .then_some(config)
    }
}

/// FullRevenue's own Stripe account for Cloud billing (`services/billing/stripe.ts`, `BillingConfig`).
/// Not the developers' Stripe accounts: the platform bills the plan, never an app's purchases.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BillingConfig {
    /// `FULLREVENUE_BILLING_STRIPE_SECRET_KEY`.
    pub secret_key: String,
    /// `FULLREVENUE_BILLING_STRIPE_WEBHOOK_SECRET`.
    pub webhook_secret: String,
    /// `FULLREVENUE_BILLING_PRICE_PRO` (Pro's old name: `FULLREVENUE_BILLING_PRICE_STANDARD`).
    pub price_pro: String,
    /// `FULLREVENUE_BILLING_METER_EVENT`, the Billing Meter's event name.
    pub meter_event: String,
    /// True only in production, with live keys (`FULLREVENUE_BILLING_LIVE=true`).
    pub live: bool,
    /// `FULLREVENUE_BILLING_PLANS`: the plan table as JSON.
    pub plans_json: Option<String>,
}

/// `DEFAULT_METER_EVENT` in `services/billing/stripe.ts`.
pub const DEFAULT_BILLING_METER_EVENT: &str = "fullrevenue_cloud_bill_cents";

impl BillingConfig {
    /// `billingConfigFromEnv`: `None` when neither a key nor a plan table is set.
    fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<Self> {
        let read = |name: &str| {
            env(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let secret_key = read("FULLREVENUE_BILLING_STRIPE_SECRET_KEY");
        let plans_json = read("FULLREVENUE_BILLING_PLANS");
        let Some(secret_key) = secret_key else {
            return plans_json.map(|plans_json| Self {
                secret_key: String::new(),
                webhook_secret: String::new(),
                price_pro: String::new(),
                meter_event: DEFAULT_BILLING_METER_EVENT.to_owned(),
                live: false,
                plans_json: Some(plans_json),
            });
        };
        Some(Self {
            secret_key,
            webhook_secret: read("FULLREVENUE_BILLING_STRIPE_WEBHOOK_SECRET").unwrap_or_default(),
            price_pro: read("FULLREVENUE_BILLING_PRICE_PRO")
                .or_else(|| read("FULLREVENUE_BILLING_PRICE_STANDARD"))
                .unwrap_or_default(),
            meter_event: read("FULLREVENUE_BILLING_METER_EVENT")
                .unwrap_or_else(|| DEFAULT_BILLING_METER_EVENT.to_owned()),
            live: read("FULLREVENUE_BILLING_LIVE").as_deref() == Some("true"),
            plans_json,
        })
    }

    /// Why Stripe cannot be used now (`stripeProblem`), `None` when billing is ready.
    pub fn problem(&self) -> Option<&'static str> {
        if self.secret_key.is_empty() {
            return Some("Billing is not set up on this server yet (no Stripe key).");
        }
        if (self.secret_key.starts_with("sk_live_") || self.secret_key.starts_with("rk_live_"))
            && !self.live
        {
            return Some(
                "A live Stripe key is set without FULLREVENUE_BILLING_LIVE=true; billing stays off \
                 so nobody is charged by accident.",
            );
        }
        if self.price_pro.is_empty() {
            return Some("Billing is not set up on this server yet (no Pro price).");
        }
        None
    }
}

/// One outbound email. A deployment's mailer (`deps.mailer` in the TypeScript) sends it; tests keep
/// it in memory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutgoingMail {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    pub reply_to: Option<String>,
    /// Extra headers (`MailMessage.headers`): RFC 8058 `List-Unsubscribe` and
    /// `List-Unsubscribe-Post` on a win-back email. The driver sanitises each name and value, so a
    /// value built from user text cannot add a header line.
    pub headers: Vec<(String, String)>,
    /// A display name instead of the configured sender's (`MailMessage.fromName`): the win-back
    /// email speaks for the app, the address stays the deployment's.
    pub from_name: Option<String>,
    /// A whole sender, `Name <address>`, instead of the configured one (`MailMessage.from`):
    /// onboarding emails come from a person. The Cloud binding must allow the address.
    pub from: Option<String>,
}

/// The network seam a deployment implements for email (`worker` fetch to a provider, `reqwest`, or
/// a test fake). A send answers whether the provider accepted it, like `trySend`.
pub type MailFuture<'a> = Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;

/// The outgoing mail transport.
pub trait Mailer: Send + Sync {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a>;
}

/// How long a fetched SNS signing certificate is reused (`certCache` in `stores/amazon/sns.ts`).
const SNS_CERTIFICATE_REUSE_HOURS: i64 = 24;

/// The store protocol caches the TypeScript keeps in module or client state.
#[derive(Debug, Default)]
pub(crate) struct StoreCaches {
    /// SNS signing certificates (PEM) by `SigningCertURL`, with the time they were fetched.
    sns_certificates: std::sync::Mutex<std::collections::HashMap<String, (String, DateTime<Utc>)>>,
    /// Galaxy access tokens by service account (`GalaxyClient.tokens`).
    pub(crate) galaxy_tokens: Arc<fr_stores::galaxy::GalaxyTokenCache>,
}

impl StoreCaches {
    /// A certificate fetched less than 24 hours before `now`.
    pub(crate) fn sns_certificate(&self, url: &str, now: DateTime<Utc>) -> Option<String> {
        let certificates = self.sns_certificates.lock().ok()?;
        let (pem, at) = certificates.get(url)?;
        (now - *at < chrono::Duration::hours(SNS_CERTIFICATE_REUSE_HOURS)).then(|| pem.clone())
    }

    /// Keep a certificate that verified a message.
    pub(crate) fn keep_sns_certificate(&self, url: &str, pem: &str, now: DateTime<Utc>) {
        if let Ok(mut certificates) = self.sns_certificates.lock() {
            certificates.insert(url.to_owned(), (pem.to_owned(), now));
        }
    }
}

/// Router state. Cloneable because axum clones it into every request.
#[derive(Clone)]
pub struct AppState {
    database_url: Option<String>,
    now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    edition: Edition,
    signup: SignupMode,
    signer: Option<Signer>,
    /// `deps.apiUrl` (`FULLREVENUE_API_URL`): the public API origin setup health and asset URLs use.
    api_url: Option<String>,
    /// `deps.ai` (`paywallModelFromEnv`): the paywall designer's model, when one is configured.
    paywall_ai: Option<PaywallAi>,
    /// The keyed provider behind `paywall_ai` (its key stays here, never in a log).
    paywall_config: Option<crate::paywall_ai::PaywallAiConfig>,
    /// A model injected by the deployment (the Worker's Workers AI binding) or a test.
    paywall_model: Option<Arc<dyn crate::paywall_ai::PaywallModel>>,
    /// The outbound transport the keyed providers send through.
    ai_http: Option<Arc<dyn crate::paywall_ai::AiHttp>>,
    /// `INLINE_LIMIT` of `services/customer-counts.ts`: projects with at most this many customers
    /// are counted inline; larger ones by the tick. Tests lower it.
    count_inline_limit: i64,
    /// `journeyConfig` (`services/journeys.ts`): the onboarding emails, Cloud only.
    journeys: Option<crate::journeys::JourneyConfig>,
    /// `deps.payUrl` (`FULLREVENUE_PAY_URL`): where hosted web pages live. Unset: `<request origin>/pay`.
    pay_url: Option<String>,
    /// `deps.customDomainTarget` (`FULLREVENUE_CUSTOM_DOMAIN_TARGET`): the CNAME custom domains point at.
    /// Unset: the pay base's host.
    custom_domain_target: Option<String>,
    /// The outbound transport a project move uses to reach its target's import API. The Worker and
    /// self-host adapters inject one; without it a move cannot advance.
    move_transport: Option<Arc<dyn crate::move_client::MoveTransport>>,
    /// The outbound transport a data export's bucket check uses (`checkBucket`). The Worker and
    /// self-host adapters inject one; without it a check answers `ok: false` naming the missing
    /// transport, never a false success.
    export_transport: Option<Arc<dyn crate::webhook_delivery::ExportTransport>>,
    /// Where archive files live (`services/archive/store.ts`): the Worker's R2 binding, the
    /// self-hosted folder or S3 bucket. `None` keeps the database's `archive_blobs` fallback.
    archive_store: Option<Arc<dyn fr_db::archive::ArchiveBlobs>>,
    /// `deps.moveDrainSeconds` (`FULLREVENUE_MOVE_DRAIN_SECONDS`): seconds to let every process see
    /// the pause before the final copy. Default 10.
    move_drain_seconds: u64,
    /// DER roots replacing Apple Root CA - G3 for App Store JWS verification. Only tests set this,
    /// like `setAppleRootsForTesting` in the TypeScript adapter; production keeps the embedded root.
    apple_roots: Option<Vec<Vec<u8>>>,
    /// The outbound Stripe transport. The Worker and self-host adapters inject one; without it, a
    /// Stripe read answers 500 so Stripe retries instead of a wrong status.
    stripe_gateway: Option<Arc<dyn StripeGateway>>,
    /// The outbound Paddle Billing transport. Without one, a Paddle credential check answers
    /// `unreachable` and a Paddle listing names the missing transport; never a made-up answer.
    paddle_gateway: Option<Arc<dyn PaddleGateway>>,
    /// Cloudflare for SaaS (`deps.cloudflareSaas`): the custom hostnames a customer's web domain
    /// needs for its TLS certificate. `None` keeps a self-hosted server (and a Cloud deployment
    /// without the zone token) on DNS-only domains, the manual step `docs/cloud.md` documents.
    cloudflare: Option<Arc<dyn CloudflareGateway>>,
    /// The outbound mail transport (`deps.mailer`). Without one, no email is sent: the redemption
    /// link stays on the success page and the row records no `redemption_sent_at`.
    mailer: Option<Arc<dyn Mailer>>,
    /// `deps.stripeConnect`: the platform Connect configuration, when the environment has one.
    stripe_connect: Option<StripeConnectConfig>,
    /// `deps.billing`: FullRevenue's own Stripe (Cloud billing), when the environment has one.
    billing: Option<BillingConfig>,
    /// The outbound App Store Server API transport. Injected by the Worker and self-host adapters and
    /// used by the Refund Control paths as they are ported; without it, an Apple read is reported as
    /// a store problem instead of being attempted.
    apple_gateway: Option<Arc<dyn AppleGateway>>,
    /// The outbound Play Developer API transport. Without it, a Play read answers 500 so Pub/Sub
    /// retries.
    play_gateway: Option<Arc<dyn PlayGateway>>,
    /// The outbound Amazon RVS transport. Without it, an Amazon receipt is a store problem the
    /// device retries, never a 4xx.
    amazon_gateway: Option<Arc<dyn amazon_client::AmazonGateway>>,
    /// The outbound Samsung Developer API transport. Without it, a Galaxy action is a store problem
    /// the caller retries.
    galaxy_gateway: Option<Arc<dyn galaxy_client::GalaxyGateway>>,
    /// The Play OAuth token source (the service-account assertion and its cache live in the
    /// deployment; see `google_client`).
    play_tokens: Option<Arc<dyn PlayTokenSource>>,
    /// Process caches the store protocols share across requests (the Worker keeps one state per
    /// isolate, the self-hosted binary one per process): SNS signing certificates and Galaxy access
    /// tokens.
    store_caches: Arc<StoreCaches>,
    /// Google's OIDC signing keys for Pub/Sub push authentication, when a deployment configures
    /// them. Tests inject a fixed set; a deployment fetches and caches Google's certificate URL.
    google_jwks: Option<Arc<dyn GoogleJwksSource>>,
    /// The enterprise extension (`ee/`): `None` when the environment does not ask for it. A loaded
    /// extension always answers `GET /v2/enterprise`; the organization routes need [`EeConfig::enabled`].
    enterprise: Option<crate::ee::EeConfig>,
    /// `FULLREVENUE_ENCRYPTION_KEY`: the AES-256-GCM key ring that seals archive passphrase keys
    /// (`deps.encryptionKey` in `services/archive/runtime.ts`).
    encryption_key: Option<String>,
    /// `FULLREVENUE_SIGNING_KEY`: also signs archive download links and derives a sealing key when no
    /// encryption key is set, exactly like `linkMaterial` and `secretKeyFrom`.
    signing_key_material: Option<String>,
    /// `deps.googleOAuth`: the server-wide Google Cloud OAuth client for "Connect AdMob"
    /// (`FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID` / `_SECRET`).
    google_oauth_client_id: Option<String>,
    google_oauth_client_secret: Option<String>,
    /// `deps.benchmarks`: true on FullRevenue Cloud and on a server started with
    /// `FULLREVENUE_BENCHMARKS=e2e` (the cutover harness answers like the e2e server); false on a
    /// self-hosted server, which computes and shares nothing.
    benchmarks: bool,
    /// `deps.benchmarkOptions`: a lower k and smaller minimum samples for tests.
    benchmark_options: Option<Arc<fr_charts::benchmarks::BenchmarkOptions>>,
    /// `deps.insightsDigest`: Cloud always; a self-hosted server only with
    /// `FULLREVENUE_INSIGHTS_DIGEST=on` (the digest spends the owner's model key).
    insights_digest: bool,
    /// `deps.assistant`: a model key is configured (`assistantModelFromEnv`), without which the
    /// digest cannot run even where it is on.
    assistant_configured: bool,
    /// `deps.assistant`: the model, transport, tools and caps the `/ai` routes run with. `None`
    /// hides the assistant (no provider key); a test injects a scripted one.
    assistant_runtime: Option<fr_assistant::AssistantRuntime>,
    /// `deps.publicUrl` (`FULLREVENUE_PUBLIC_URL`): the dashboard origin single sign-on links,
    /// redirect URIs and SP entity ids carry. Unset: the request's own origin.
    public_url: Option<String>,
    /// The outbound transport single sign-on uses for identity provider discovery, the token
    /// endpoint, the JWKS and DNS-over-HTTPS. Injected by the Worker and self-host adapters; tests
    /// inject a fake identity provider.
    sso_transport: Option<Arc<dyn SsoTransport>>,
    /// Discovery and JWKS documents, cached for ten minutes like the TypeScript's per-fetch caches.
    /// A handler takes the cache out for its awaits and puts it back, so no lock is held across one.
    sso_caches: Arc<std::sync::Mutex<fr_ee::sso::oidc::OidcCaches>>,
    /// The outbound transport the AdMob and Apple Search Ads calls use (
    /// [`crate::ads::AdsTransport`]). Injected by the Worker and self-host adapters; tests inject a
    /// fake Google or Apple.
    ads_http: Option<Arc<dyn crate::ads::AdsTransport>>,
    /// Google's AdMob SSV verifier keys, kept like the TypeScript's per-isolate cache (24 hours, a
    /// key id it does not know refetches at most once a minute). Shared by every clone of the state,
    /// so one isolate fetches once.
    admob_keys: Arc<std::sync::Mutex<crate::ads::AdMobKeyCache>>,
}

impl AppState {
    /// Reads `FULLREVENUE_DATABASE_URL`, then `DATABASE_URL` (the self-host name), plus the edition
    /// and sign-up policy of `apps/server/src/entry.node.ts`.
    pub fn from_env() -> Self {
        let database_url = ["FULLREVENUE_DATABASE_URL", "DATABASE_URL"]
            .iter()
            .find_map(|name| {
                std::env::var(name)
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
            });
        Self::from_vars(&|name| std::env::var(name).ok(), database_url, Utc::now)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// The state both runtimes build: every non-network setting is read through `read`, so the
    /// self-hosted binary passes `std::env::var` and the Worker passes `env.var` (vars and secrets).
    ///
    /// The only error is a malformed `FULLREVENUE_SIGNING_KEY`, which `resolveSigner` also rejects when
    /// the TypeScript app is built. The deployment adapters then inject their network seams
    /// ([`Self::with_stripe_gateway`], [`Self::with_play_gateway`], [`Self::with_play_tokens`],
    /// [`Self::with_apple_gateway`], [`Self::with_google_jwks`]).
    pub fn from_vars(
        read: &dyn Fn(&str) -> Option<String>,
        database_url: Option<String>,
        now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Result<Self, SeedError> {
        let value = |name: &str| {
            read(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let edition = match value("FULLREVENUE_EDITION").as_deref() {
            Some("cloud") => Edition::Cloud,
            _ => Edition::SelfHosted,
        };
        let signup = match value("FULLREVENUE_ALLOW_SIGNUP").as_deref() {
            Some("true") => SignupMode::Open,
            _ => SignupMode::OwnerOnly,
        };
        let mut state = Self::new(database_url, now)
            .with_edition(edition)
            .with_signup(signup)
            .with_api_url(value("FULLREVENUE_API_URL"))
            .with_paywall_ai(paywall_model_from_env(read))
            .with_paywall_config(crate::paywall_ai::PaywallAiConfig::from_env(read))
            .with_pay_url(value("FULLREVENUE_PAY_URL"))
            .with_custom_domain_target(value("FULLREVENUE_CUSTOM_DOMAIN_TARGET"))
            .with_public_url(value("FULLREVENUE_PUBLIC_URL"));
        state.encryption_key = value("FULLREVENUE_ENCRYPTION_KEY");
        state.signing_key_material = value("FULLREVENUE_SIGNING_KEY");
        state.google_oauth_client_id = value("FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID");
        state.google_oauth_client_secret = value("FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET");
        // The e2e server sets `deps.benchmarks` without loading the enterprise extension; the cutover
        // harness turns them on in a release build with `FULLREVENUE_BENCHMARKS=e2e`, answering exactly
        // like that server. Unset (the normal self-hosted deployment) still shares nothing.
        state.benchmarks =
            edition == Edition::Cloud || value("FULLREVENUE_BENCHMARKS").as_deref() == Some("e2e");
        // `deps.insightsDigest` and `deps.assistant`: Cloud has both; a self-hosted server runs the
        // digest only when asked (`FULLREVENUE_INSIGHTS_DIGEST=on`) and only with a model key.
        state.insights_digest = edition == Edition::Cloud
            || value("FULLREVENUE_INSIGHTS_DIGEST").as_deref() == Some("on");
        state.assistant_configured = ["AI_GATEWAY_API_KEY", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"]
            .iter()
            .any(|name| value(name).is_some());
        state.assistant_runtime = assistant_runtime_from_env(read);
        state.stripe_connect = StripeConnectConfig::from_env(read);
        state.billing = BillingConfig::from_env(read);
        state.enterprise =
            crate::ee::EeConfig::from_env(read, edition, state.now().timestamp_millis());
        // `resolveSigner` throws on a malformed key when the app is built, so a bad
        // FULLREVENUE_SIGNING_KEY fails here too instead of silently turning signing off.
        state.journeys = crate::journeys::JourneyConfig::from_env(read, edition);
        state.signer = crate::signing::resolve_signer(read, Arc::clone(&state.now))?;
        Ok(state)
    }

    /// State with an explicit URL and clock. `database_url = None` answers SDK requests with 500.
    /// The defaults are the self-hosted ones of `entry.node.ts` (no edition, owner-only sign-up).
    pub fn new(
        database_url: Option<String>,
        now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Self {
        Self {
            database_url,
            now: Arc::new(now),
            edition: Edition::SelfHosted,
            signup: SignupMode::OwnerOnly,
            signer: None,
            api_url: None,
            paywall_ai: None,
            paywall_config: None,
            paywall_model: None,
            ai_http: None,
            count_inline_limit: crate::customer_counts::INLINE_LIMIT,
            journeys: None,
            pay_url: None,
            custom_domain_target: None,
            move_transport: None,
            export_transport: None,
            archive_store: None,
            move_drain_seconds: 10,
            apple_roots: None,
            stripe_gateway: None,
            paddle_gateway: None,
            cloudflare: None,
            mailer: None,
            stripe_connect: None,
            billing: None,
            apple_gateway: None,
            play_gateway: None,
            amazon_gateway: None,
            galaxy_gateway: None,
            play_tokens: None,
            store_caches: Arc::default(),
            google_jwks: None,
            enterprise: None,
            encryption_key: None,
            signing_key_material: None,
            google_oauth_client_id: None,
            google_oauth_client_secret: None,
            benchmarks: false,
            benchmark_options: None,
            insights_digest: false,
            assistant_configured: false,
            assistant_runtime: None,
            public_url: None,
            sso_transport: None,
            sso_caches: Arc::default(),
            ads_http: None,
            admob_keys: Arc::default(),
        }
    }

    /// State pointing at a database with a fixed clock (tests, and adapters that own time elsewhere).
    pub fn with_clock(database_url: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self::new(Some(database_url.into()), move || now)
    }

    /// The edition the dashboard shows (`self-hosted` unless the deployment is Cloud).
    pub fn with_edition(mut self, edition: Edition) -> Self {
        self.edition = edition;
        self
    }

    /// Who may create an account (Cloud is open whatever this says).
    pub fn with_signup(mut self, signup: SignupMode) -> Self {
        self.signup = signup;
        self
    }

    /// `deps.apiUrl` (`FULLREVENUE_API_URL`): the public API origin, when configured.
    pub fn with_api_url(mut self, api_url: Option<String>) -> Self {
        self.api_url = api_url;
        self
    }

    /// `deps.ai` (`paywallModelFromEnv`): the paywall designer's model, when configured.
    pub fn with_paywall_ai(mut self, paywall_ai: Option<PaywallAi>) -> Self {
        self.paywall_ai = paywall_ai;
        self
    }

    /// The keyed paywall provider (`paywallModelFromEnv`); its model is built per request over
    /// [`Self::with_ai_http`].
    pub fn with_paywall_config(
        mut self,
        config: Option<crate::paywall_ai::PaywallAiConfig>,
    ) -> Self {
        self.paywall_config = config;
        self
    }

    /// A paywall model (the Worker's Workers AI binding, or a test's fake). Also sets what
    /// `GET /paywalls/ai` reports.
    pub fn with_paywall_model(mut self, model: Arc<dyn crate::paywall_ai::PaywallModel>) -> Self {
        self.paywall_ai = Some(PaywallAi {
            provider: provider_label(model.provider()),
            model: model.model().to_owned(),
        });
        self.paywall_model = Some(model);
        self
    }

    /// The outbound HTTP transport the keyed paywall providers use.
    pub fn with_ai_http(mut self, http: Arc<dyn crate::paywall_ai::AiHttp>) -> Self {
        self.ai_http = Some(http);
        self
    }

    /// The paywall model for one request: the injected one, else the keyed provider over the
    /// injected transport.
    pub(crate) fn paywall_model(&self) -> Option<Arc<dyn crate::paywall_ai::PaywallModel>> {
        if let Some(model) = &self.paywall_model {
            return Some(Arc::clone(model));
        }
        let config = self.paywall_config.clone()?;
        let http = Arc::clone(self.ai_http.as_ref()?);
        Some(Arc::new(crate::paywall_ai::HttpPaywallModel::new(
            config, http,
        )))
    }

    /// Customer counts above this size go to the tick (`INLINE_LIMIT`).
    pub fn with_count_inline_limit(mut self, limit: i64) -> Self {
        self.count_inline_limit = limit;
        self
    }

    pub(crate) fn count_inline_limit(&self) -> i64 {
        self.count_inline_limit
    }

    /// `journeyConfig`: the onboarding emails.
    pub fn with_journeys(mut self, journeys: Option<crate::journeys::JourneyConfig>) -> Self {
        self.journeys = journeys;
        self
    }

    pub(crate) fn journeys(&self) -> Option<&crate::journeys::JourneyConfig> {
        self.journeys.as_ref()
    }

    /// Response signing with an explicit base64 seed (`deps.signingKey` in the TypeScript). The
    /// signer reads the same injected clock, so tests pin both.
    pub fn with_signing_key(mut self, seed_b64: &str) -> Result<Self, SeedError> {
        let now = Arc::clone(&self.now);
        self.signer = Some(Signer::new(seed_b64, now)?);
        // The same value signs archive links and derives the sealing key (`deps.signingKey`).
        self.signing_key_material = Some(seed_b64.to_owned());
        Ok(self)
    }

    /// `FULLREVENUE_ENCRYPTION_KEY` (or `deps.encryptionKey`) for the archive passphrase keys.
    pub fn with_encryption_key(mut self, encryption_key: Option<String>) -> Self {
        self.encryption_key = encryption_key
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    /// `exportKey`'s material (`ee/server/exports.ts`): `FULLREVENUE_SIGNING_KEY` first, else
    /// `FULLREVENUE_ENCRYPTION_KEY`.
    pub(crate) fn export_key_material(&self) -> Option<(&str, &str)> {
        self.signing_key_material
            .as_deref()
            .map(|signing| (signing, self.encryption_key.as_deref().unwrap_or("")))
    }

    /// `digestKey`: the key the weekly insights digest's unsubscribe links are signed with:
    /// `FULLREVENUE_ENCRYPTION_KEY` first, else `FULLREVENUE_SIGNING_KEY`.
    pub(crate) fn digest_key(&self) -> Option<&str> {
        self.encryption_key
            .as_deref()
            .or(self.signing_key_material.as_deref())
    }

    /// The root of the Auth identity key (`identitySigner`): `FULLREVENUE_SIGNING_KEY`, else
    /// `FULLREVENUE_ENCRYPTION_KEY`.
    pub(crate) fn identity_key_material(&self) -> Option<&str> {
        self.signing_key_material
            .as_deref()
            .or(self.encryption_key.as_deref())
    }

    /// What signs archive download links: the encryption key, else the signing key, else a random
    /// per-process key (`linkMaterial`).
    pub(crate) fn link_material(&self) -> Option<&str> {
        self.encryption_key
            .as_deref()
            .or(self.signing_key_material.as_deref())
    }

    /// `depsSecretKey`: the AES key ring for archive passphrase keys, or `None` (values are then
    /// stored as `plain:`, like the TypeScript without a key).
    pub(crate) fn archive_secret_key(
        &self,
    ) -> Result<Option<fr_secrets::SecretKey>, fr_secrets::SecretError> {
        self.store_secret_key()
    }

    /// `depsSecretKey` for every sealed column (`apps.secrets`, `integrations.secrets`, archive
    /// passphrase keys): `FULLREVENUE_ENCRYPTION_KEY` first, else a key derived from
    /// `FULLREVENUE_SIGNING_KEY`, else `None` (values are then written as `plain:`).
    ///
    /// Resolved on every call, like `depsSecretKey`: the TypeScript caches the imported key, but a
    /// bad setting fails each call the same way and no caller holds a stale ring after a rotation.
    pub fn store_secret_key(
        &self,
    ) -> Result<Option<fr_secrets::SecretKey>, fr_secrets::SecretError> {
        fr_secrets::secret_key_from(
            self.encryption_key.as_deref(),
            self.signing_key_material.as_deref(),
        )
    }

    /// The database URL (a SQLite path, or a placeholder on the D1 Worker), when this deployment
    /// has one.
    pub fn database_url(&self) -> Option<&str> {
        self.database_url.as_deref()
    }

    /// The request time, read once per request.
    pub fn now(&self) -> DateTime<Utc> {
        (self.now)()
    }

    /// `deps.edition` (`None` is self-hosted).
    pub fn edition(&self) -> Edition {
        self.edition
    }

    /// `deps.signup`.
    pub fn signup(&self) -> SignupMode {
        self.signup
    }

    /// The response signer, when `FULLREVENUE_SIGNING_KEY` (or `with_signing_key`) configured one.
    pub fn signer(&self) -> Option<&Signer> {
        self.signer.as_ref()
    }

    /// `deps.apiUrl`, when the deployment names its public API origin.
    pub fn api_url(&self) -> Option<&str> {
        self.api_url.as_deref()
    }

    /// `deps.ai`: the paywall designer's model, when this deployment has one.
    pub fn paywall_ai(&self) -> Option<&PaywallAi> {
        self.paywall_ai.as_ref()
    }

    /// `deps.payUrl`: the configured hosted-pages base, when this deployment names one.
    pub fn with_pay_url(mut self, pay_url: Option<String>) -> Self {
        self.pay_url = pay_url;
        self
    }

    /// `deps.payUrl`.
    pub(crate) fn pay_url(&self) -> Option<&str> {
        self.pay_url.as_deref()
    }

    /// `deps.customDomainTarget`: the host custom domains must CNAME to, when configured.
    pub fn with_custom_domain_target(mut self, target: Option<String>) -> Self {
        self.custom_domain_target = target;
        self
    }

    /// `deps.customDomainTarget`.
    pub(crate) fn custom_domain_target(&self) -> Option<&str> {
        self.custom_domain_target.as_deref()
    }

    /// The outbound transport project moves use.
    pub fn with_move_transport(
        mut self,
        transport: Arc<dyn crate::move_client::MoveTransport>,
    ) -> Self {
        self.move_transport = Some(transport);
        self
    }

    pub(crate) fn move_transport(&self) -> Option<&Arc<dyn crate::move_client::MoveTransport>> {
        self.move_transport.as_ref()
    }

    /// The outbound transport data export bucket checks use (`checkBucket`).
    pub fn with_export_transport(
        mut self,
        transport: Arc<dyn crate::webhook_delivery::ExportTransport>,
    ) -> Self {
        self.export_transport = Some(transport);
        self
    }

    pub(crate) fn export_transport(
        &self,
    ) -> Option<&Arc<dyn crate::webhook_delivery::ExportTransport>> {
        self.export_transport.as_ref()
    }

    /// `deps.moveDrainSeconds`: how long a finish-mode move waits after pausing writes.
    pub fn with_move_drain_seconds(mut self, seconds: u64) -> Self {
        self.move_drain_seconds = seconds;
        self
    }

    pub(crate) fn move_drain_seconds(&self) -> u64 {
        self.move_drain_seconds
    }

    /// Where archive files live: the Worker's R2 binding, the self-hosted folder or S3 bucket.
    /// Without one, exports and moves use the database's `archive_blobs` fallback.
    pub fn with_archive_store(mut self, store: Arc<dyn fr_db::archive::ArchiveBlobs>) -> Self {
        self.archive_store = Some(store);
        self
    }

    pub(crate) fn blob_store(&self) -> Option<&Arc<dyn fr_db::archive::ArchiveBlobs>> {
        self.archive_store.as_ref()
    }

    /// Carries due project moves forward, bounded by `budget_ms`
    /// (`processServerMoves`): the Worker cron and the self-hosted interval call this. Returns how
    /// many moves were attempted.
    pub async fn process_moves(&self, budget_ms: u64) -> Result<usize, String> {
        crate::moves::process_server_moves(self, budget_ms).await
    }

    /// Deletes the files of exports past their seven-day expiry (`cleanup_expired`). Returns how
    /// many exports were cleaned.
    pub async fn cleanup_expired_exports(
        &self,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<usize, String> {
        let client = crate::v2::database(self)
            .await
            .map_err(|error| error.message)?;
        match self.blob_store() {
            Some(store) => fr_db::archive::cleanup_expired(&client, store.as_ref(), now, limit)
                .await
                .map_err(|error| error.to_string()),
            None => {
                let store = fr_db::archive::DbArchiveStore::new(&client);
                fr_db::archive::cleanup_expired(&client, &store, now, limit)
                    .await
                    .map_err(|error| error.to_string())
            }
        }
    }

    /// Trusts these DER roots instead of Apple Root CA - G3 for App Store JWS verification. Tests
    /// only, like `setAppleRootsForTesting` in `apps/server/src/stores/apple/jws.ts`.
    pub fn with_apple_test_roots(mut self, roots: Vec<Vec<u8>>) -> Self {
        self.apple_roots = Some(roots);
        self
    }

    /// The App Store roots this deployment trusts: the test override, or `None` for Apple's.
    pub(crate) fn apple_test_roots(&self) -> Option<&[Vec<u8>]> {
        self.apple_roots.as_deref()
    }

    /// The outbound Stripe transport the notification routes read through. The deployment adapters
    /// inject `worker::Fetch` or `reqwest`; tests inject a fake.
    pub fn with_stripe_gateway(mut self, gateway: Arc<dyn StripeGateway>) -> Self {
        self.stripe_gateway = Some(gateway);
        self
    }

    pub(crate) fn stripe_gateway(&self) -> Option<&Arc<dyn StripeGateway>> {
        self.stripe_gateway.as_ref()
    }

    /// The outbound Paddle Billing transport the setup and import routes read through. The
    /// deployment adapters inject `worker::Fetch` or `reqwest`; tests inject a fake.
    pub fn with_paddle_gateway(mut self, gateway: Arc<dyn PaddleGateway>) -> Self {
        self.paddle_gateway = Some(gateway);
        self
    }

    pub(crate) fn paddle_gateway(&self) -> Option<&Arc<dyn PaddleGateway>> {
        self.paddle_gateway.as_ref()
    }

    /// Cloudflare for SaaS: the custom-hostname client. The deployment adapters inject one only
    /// when `FULLREVENUE_CF_SAAS_ZONE_ID` and `FULLREVENUE_CF_SAAS_API_TOKEN` are both set.
    pub fn with_cloudflare_gateway(mut self, gateway: Arc<dyn CloudflareGateway>) -> Self {
        self.cloudflare = Some(gateway);
        self
    }

    pub(crate) fn cloudflare_gateway(&self) -> Option<&Arc<dyn CloudflareGateway>> {
        self.cloudflare.as_ref()
    }

    /// `deps.mailer`: the outbound mail transport, when this deployment has one.
    pub fn with_mailer(mut self, mailer: Arc<dyn Mailer>) -> Self {
        self.mailer = Some(mailer);
        self
    }

    /// `deps.mailer`: the transport this deployment injected. The Worker and self-host adapters
    /// build it (`send_email` binding, SMTP or the log driver) and pass it to the ticks that email
    /// (scheduled data exports).
    pub fn mailer(&self) -> Option<&Arc<dyn Mailer>> {
        self.mailer.as_ref()
    }

    /// `deps.stripeConnect`: the platform Connect keys and webhook secrets.
    pub fn with_stripe_connect(mut self, config: Option<StripeConnectConfig>) -> Self {
        self.stripe_connect = config;
        self
    }

    pub(crate) fn stripe_connect(&self) -> Option<&StripeConnectConfig> {
        self.stripe_connect.as_ref()
    }

    /// `deps.billing`: FullRevenue's own Stripe account, when configured.
    pub fn with_billing(mut self, billing: Option<BillingConfig>) -> Self {
        self.billing = billing;
        self
    }

    /// `deps.billing`.
    pub fn billing(&self) -> Option<&BillingConfig> {
        self.billing.as_ref()
    }

    /// `platformKeyFor(deps.stripeConnect, mode)`: the platform secret key a Connect-connected app
    /// acts with, or `None` when this deployment has no key for that mode.
    pub(crate) fn platform_key_for(&self, mode_test: bool) -> Option<&str> {
        let config = self.stripe_connect.as_ref()?;
        if mode_test {
            config.test_secret_key.as_deref().or_else(|| {
                config
                    .secret_key
                    .as_deref()
                    .filter(|key| key.starts_with("sk_test_"))
            })
        } else {
            config
                .secret_key
                .as_deref()
                .filter(|key| !key.starts_with("sk_test_"))
        }
    }

    /// The outbound App Store Server API transport. The deployment adapters inject `AppleHttp`;
    /// tests inject a fake.
    pub fn with_apple_gateway(mut self, gateway: Arc<dyn AppleGateway>) -> Self {
        self.apple_gateway = Some(gateway);
        self
    }

    /// The Apple transport this deployment injected, when it has one.
    pub fn apple_gateway(&self) -> Option<&Arc<dyn AppleGateway>> {
        self.apple_gateway.as_ref()
    }

    /// The outbound Play Developer API transport the Google notification route reads through. The
    /// deployment adapters inject `worker::Fetch` or `reqwest`; tests inject a fake.
    pub fn with_play_gateway(mut self, gateway: Arc<dyn PlayGateway>) -> Self {
        self.play_gateway = Some(gateway);
        self
    }

    pub(crate) fn play_gateway(&self) -> Option<&Arc<dyn PlayGateway>> {
        self.play_gateway.as_ref()
    }

    /// The outbound Amazon RVS transport. The deployment adapters inject `worker::Fetch` or
    /// `reqwest`; tests inject a fake.
    pub fn with_amazon_gateway(mut self, gateway: Arc<dyn amazon_client::AmazonGateway>) -> Self {
        self.amazon_gateway = Some(gateway);
        self
    }

    pub(crate) fn amazon_gateway(&self) -> Option<&Arc<dyn amazon_client::AmazonGateway>> {
        self.amazon_gateway.as_ref()
    }

    /// The outbound Samsung Developer API transport. The deployment adapters inject `worker::Fetch`
    /// or `reqwest`; tests inject a fake.
    pub fn with_galaxy_gateway(mut self, gateway: Arc<dyn galaxy_client::GalaxyGateway>) -> Self {
        self.galaxy_gateway = Some(gateway);
        self
    }

    pub(crate) fn galaxy_gateway(&self) -> Option<&Arc<dyn galaxy_client::GalaxyGateway>> {
        self.galaxy_gateway.as_ref()
    }

    /// The Play OAuth token source: the service-account assertion and token cache, supplied by the
    /// deployment (this crate does not sign Google assertions yet).
    pub fn with_play_tokens(mut self, tokens: Arc<dyn PlayTokenSource>) -> Self {
        self.play_tokens = Some(tokens);
        self
    }

    pub(crate) fn play_tokens(&self) -> Option<&Arc<dyn PlayTokenSource>> {
        self.play_tokens.as_ref()
    }

    pub(crate) fn store_caches(&self) -> &StoreCaches {
        &self.store_caches
    }

    /// Google's OIDC certificate set for Pub/Sub push authentication, when a deployment injects one.
    pub fn with_google_jwks(mut self, jwks: Arc<dyn GoogleJwksSource>) -> Self {
        self.google_jwks = Some(jwks);
        self
    }

    pub(crate) fn google_jwks(&self) -> Option<&Arc<dyn GoogleJwksSource>> {
        self.google_jwks.as_ref()
    }

    /// `deps.googleOAuth`: the server-wide Google OAuth client, when the environment has one.
    pub fn with_google_oauth(
        mut self,
        client_id: Option<String>,
        client_secret: Option<String>,
    ) -> Self {
        self.google_oauth_client_id = client_id
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self.google_oauth_client_secret = client_secret
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    /// `deps.googleOAuth`: `Some((client id, client secret))` only when both are set.
    pub fn google_oauth(&self) -> Option<(&str, &str)> {
        match (
            self.google_oauth_client_id.as_deref(),
            self.google_oauth_client_secret.as_deref(),
        ) {
            (Some(id), Some(secret)) => Some((id, secret)),
            _ => None,
        }
    }

    /// `deps.benchmarks`: on Cloud, and where the environment asks for the e2e answer.
    pub fn with_benchmarks(mut self, benchmarks: bool) -> Self {
        self.benchmarks = benchmarks;
        self
    }

    pub fn benchmarks_enabled(&self) -> bool {
        // `deps.benchmarks` is true on the Cloud Worker whatever the environment says.
        self.benchmarks || self.edition == Edition::Cloud
    }

    /// `deps.insightsDigest`: on Cloud, or on a self-hosted server started with
    /// `FULLREVENUE_INSIGHTS_DIGEST=on`.
    pub fn with_insights_digest(mut self, insights_digest: bool) -> Self {
        self.insights_digest = insights_digest;
        self
    }

    /// `deps.assistant`: whether a model key is configured.
    pub fn with_assistant(mut self, assistant_configured: bool) -> Self {
        self.assistant_configured = assistant_configured;
        self
    }

    /// `deps.assistant`: the model, transport, tools and caps the `/ai` routes run with. Tests
    /// inject a scripted runtime; a deployment builds one from the environment (or the demo).
    pub fn with_assistant_runtime(
        mut self,
        runtime: Option<fr_assistant::AssistantRuntime>,
    ) -> Self {
        self.assistant_configured = runtime.is_some() || self.assistant_configured;
        self.assistant_runtime = runtime;
        self
    }

    /// The deployment's assistant runtime, when one is configured.
    pub fn assistant_runtime(&self) -> Option<&fr_assistant::AssistantRuntime> {
        self.assistant_runtime.as_ref()
    }

    /// `!!deps.insightsDigest && !!deps.assistant`: the digest needs both a switch and a model.
    /// Cloud always has both (`worker-deps.ts`); a self-hosted server needs the environment.
    pub fn insights_digest_enabled(&self) -> bool {
        self.edition == Edition::Cloud || (self.insights_digest && self.assistant_configured)
    }

    /// `deps.benchmarkOptions`.
    pub fn with_benchmark_options(
        mut self,
        options: Option<fr_charts::benchmarks::BenchmarkOptions>,
    ) -> Self {
        self.benchmark_options = options.map(Arc::new);
        self
    }

    pub fn benchmark_options(&self) -> Option<&fr_charts::benchmarks::BenchmarkOptions> {
        self.benchmark_options.as_deref()
    }

    /// The enterprise extension, when this deployment loaded one (`FULLREVENUE_EE_DEV`,
    /// `FULLREVENUE_LICENSE_KEY`, or `FULLREVENUE_EDITION=cloud`).
    pub fn enterprise(&self) -> Option<&crate::ee::EeConfig> {
        self.enterprise.as_ref()
    }

    /// Loads (or removes) the enterprise extension explicitly: tests and adapters that read the
    /// environment themselves. `None` is a server without `ee/`, exactly like an unset licence.
    pub fn with_enterprise(mut self, enterprise: Option<crate::ee::EeConfig>) -> Self {
        self.enterprise = enterprise;
        self
    }

    /// `deps.publicUrl`: the dashboard origin, when the deployment names it.
    pub fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }

    /// `deps.publicUrl` (`FULLREVENUE_PUBLIC_URL`): single sign-on links and redirect URIs.
    pub fn with_public_url(mut self, public_url: Option<String>) -> Self {
        self.public_url = public_url
            .map(|value| value.trim().trim_end_matches('/').to_owned())
            .filter(|value| !value.is_empty());
        self
    }

    /// The outbound transport single sign-on uses (`deps.fetch` in the TypeScript).
    pub fn sso_transport(&self) -> Option<&dyn SsoTransport> {
        self.sso_transport.as_deref()
    }

    /// Injects the single sign-on transport (the Worker and self-host adapters build one).
    pub fn with_sso_transport(mut self, transport: Arc<dyn SsoTransport>) -> Self {
        self.sso_transport = Some(transport);
        self
    }

    /// Injects the outbound transport the AdMob OAuth, the ad-unit sync and the Apple Search Ads
    /// sync ride (the deployment's `worker::Fetch` or `reqwest`; a fake in tests). Without one,
    /// those routes answer 502 like the TypeScript with an unreachable Google or Apple.
    pub fn with_ads_transport(mut self, transport: Arc<dyn crate::ads::AdsTransport>) -> Self {
        self.ads_http = Some(transport);
        self
    }

    pub(crate) fn ads_http_transport(&self) -> Option<&Arc<dyn crate::ads::AdsTransport>> {
        self.ads_http.as_ref()
    }

    /// Google's AdMob SSV verifier keys, cached per isolate like the TypeScript's module global.
    pub(crate) fn admob_keys(&self) -> &Arc<std::sync::Mutex<crate::ads::AdMobKeyCache>> {
        &self.admob_keys
    }

    /// Takes the discovery/JWKS cache for one sign-in step; [`Self::restore_sso_caches`] puts it
    /// back, so a slow identity provider never holds the lock.
    pub(crate) fn take_sso_caches(&self) -> fr_ee::sso::oidc::OidcCaches {
        match self.sso_caches.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    pub(crate) fn restore_sso_caches(&self, caches: fr_ee::sso::oidc::OidcCaches) {
        match self.sso_caches.lock() {
            Ok(mut guard) => *guard = caches,
            Err(poisoned) => *poisoned.into_inner() = caches,
        }
    }

    /// Which outbound seams this deployment injected. No secret, no value: a diagnostic for the
    /// adapters' tests and for a readiness report.
    pub fn network_seams(&self) -> NetworkSeams {
        NetworkSeams {
            stripe: self.stripe_gateway.is_some(),
            paddle: self.paddle_gateway.is_some(),
            apple: self.apple_gateway.is_some(),
            play: self.play_gateway.is_some(),
            play_tokens: self.play_tokens.is_some(),
            google_jwks: self.google_jwks.is_some(),
        }
    }
}

/// The outbound transports a deployment configured, as booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkSeams {
    pub stripe: bool,
    pub paddle: bool,
    pub apple: bool,
    pub play: bool,
    pub play_tokens: bool,
    pub google_jwks: bool,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the URL: it carries the database password.
        f.debug_struct("AppState")
            .field(
                "database_url",
                &self.database_url.as_ref().map(|_| "<configured>"),
            )
            .field("edition", &self.edition)
            .field("signup", &self.signup)
            .field("signing", &self.signer.is_some())
            .field("enterprise", &self.enterprise.as_ref().map(|ee| ee.mode))
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Key A of `fr-secrets/vectors/vectors.json` (Node/WebCrypto-sealed values use it).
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
    fn from_vars_reads_the_cloud_and_enterprise_settings() {
        let read = lookup(&[
            ("FULLREVENUE_EDITION", "cloud"),
            ("FULLREVENUE_ALLOW_SIGNUP", "true"),
            ("FULLREVENUE_API_URL", "https://up.vocostar.com"),
            ("FULLREVENUE_ENCRYPTION_KEY", KEY_A),
            ("FULLREVENUE_SIGNING_KEY", SIGNING_KEY),
            ("FULLREVENUE_STRIPE_CONNECT_CLIENT_ID", "ca_Platform"),
            ("FULLREVENUE_STRIPE_CONNECT_SECRET_KEY", "sk_live_platform"),
            (
                "FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET",
                "whsec_one, whsec_two",
            ),
            ("FULLREVENUE_REGION", "eu"),
            (
                "FULLREVENUE_REGIONS",
                r#"{"eu":{"api":"https://eu.api","app":"https://eu.app"}}"#,
            ),
        ]);
        let state = AppState::from_vars(&read, Some("sqlite://example.db".to_owned()), || {
            DateTime::from_timestamp_millis(1_788_264_000_000).unwrap()
        })
        .expect("a valid signing key");
        assert_eq!(state.edition(), Edition::Cloud);
        assert_eq!(state.signup(), SignupMode::Open);
        assert_eq!(state.api_url(), Some("https://up.vocostar.com"));
        assert!(state.signer().is_some());
        assert_eq!(state.store_secret_key().unwrap().unwrap().id(), "648aa5c5");
        assert_eq!(state.enterprise().unwrap().mode, crate::ee::EeMode::Cloud);
        assert_eq!(state.enterprise().unwrap().regions.current, "eu");
        assert_eq!(
            state.stripe_connect().unwrap().webhook_secrets,
            vec!["whsec_one".to_owned(), "whsec_two".to_owned()]
        );
        assert_eq!(
            state.platform_key_for(true),
            None,
            "a live key is not used for a test-mode connection"
        );
        assert_eq!(state.platform_key_for(false), Some("sk_live_platform"));
        assert_eq!(
            state.network_seams(),
            NetworkSeams {
                stripe: false,
                paddle: false,
                apple: false,
                play: false,
                play_tokens: false,
                google_jwks: false,
            }
        );
    }

    #[test]
    fn from_vars_without_settings_is_a_self_hosted_owner_only_server() {
        let state = AppState::from_vars(&|_| None, None, Utc::now).expect("no signing key is fine");
        assert_eq!(state.edition(), Edition::SelfHosted);
        assert_eq!(state.signup(), SignupMode::OwnerOnly);
        assert!(state.enterprise().is_none());
        assert!(state.store_secret_key().unwrap().is_none());
        // The Cloud-only features stay off on a self-hosted server, exactly like `entry.node.ts`.
        assert!(!state.benchmarks_enabled());
        assert!(!state.insights_digest_enabled());
    }

    #[test]
    fn the_e2e_environment_turns_benchmarks_and_the_digest_on() {
        let read = lookup(&[
            ("FULLREVENUE_BENCHMARKS", "e2e"),
            ("FULLREVENUE_INSIGHTS_DIGEST", "on"),
            ("OPENAI_API_KEY", "dummy"),
        ]);
        let state = AppState::from_vars(&read, None, Utc::now).expect("no signing key is fine");
        assert_eq!(state.edition(), Edition::SelfHosted);
        assert!(state.benchmarks_enabled());
        assert!(state.insights_digest_enabled());
    }

    #[test]
    fn the_digest_needs_a_model_as_well_as_the_switch() {
        let read = lookup(&[("FULLREVENUE_INSIGHTS_DIGEST", "on")]);
        let state = AppState::from_vars(&read, None, Utc::now).expect("no signing key is fine");
        assert!(
            !state.insights_digest_enabled(),
            "`!!deps.insightsDigest && !!deps.assistant`"
        );
    }

    #[test]
    fn cloud_has_benchmarks_and_the_digest_without_any_environment() {
        let read = lookup(&[("FULLREVENUE_EDITION", "cloud")]);
        let state = AppState::from_vars(&read, None, Utc::now).expect("no signing key is fine");
        assert!(state.benchmarks_enabled());
        assert!(state.insights_digest_enabled());
    }

    #[test]
    fn the_signing_key_derives_the_sealing_key_like_the_typescript() {
        let read = lookup(&[("FULLREVENUE_SIGNING_KEY", SIGNING_KEY)]);
        let state = AppState::from_vars(&read, None, Utc::now).expect("valid seed");
        assert_eq!(
            state.store_secret_key().unwrap().unwrap().id(),
            "94737f0c",
            "the HKDF key id of fr-secrets/vectors/vectors.json"
        );
    }

    #[test]
    fn a_bad_setting_is_an_error_not_a_silent_no_signer() {
        let read = lookup(&[("FULLREVENUE_SIGNING_KEY", "not-base64")]);
        assert!(AppState::from_vars(&read, None, Utc::now).is_err());
    }
}
