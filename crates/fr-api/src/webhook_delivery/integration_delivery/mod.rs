//! Partner integration delivery: build the partner's request from a stored event, send it over an
//! injected HTTP transport, record the attempt and schedule the next one; and the fan-out that
//! queues every event to each enabled integration whose filters match.
//!
//! Sources, ported literally:
//! - `apps/server/src/services/integrations/deliver.ts` (`deliverDueIntegrations`,
//!   `attemptIntegration`, `integrationCurl`, the claim lease, `PER_INTEGRATION`, `CONCURRENCY`,
//!   `LOG_BODY`, `LOG_RESPONSE`, `LOG_REQUEST`);
//! - `apps/server/src/services/integrations/queue.ts` (`queueIntegrationDeliveries`, `matches`);
//! - `packages/core/src/integrations/*`: the 36 partner payload builders (see [`builders`]) and
//!   `responseError`/`retryableStatus` (see [`builders::catalog`]).
//!
//! Wire rules kept exactly:
//! - **Retry schedule is the webhooks' one** (5, 10, 20, 40 then 80 minutes). A timeout, 429 and a
//!   5xx retry; any other 4xx fails at once, because resending the same request cannot succeed (fix
//!   the settings, then replay). A sixth attempt ends `failed`.
//! - **A builder with nothing to send** (no device id, no key for sandbox, an event the partner does
//!   not take) marks the delivery `skipped` with the reason, and the claim does not count as an
//!   attempt.
//! - **A claim is a lease on `next_attempt_at`** (`sending`, 10 minutes): overlapping ticks never
//!   send the same delivery twice, and a tick that dies leaves the claim to lapse, after which the
//!   delivery is due again.
//! - **At most 10 due deliveries per integration** are taken in one tick, so a large replay of one
//!   project cannot starve the others; `CONCURRENCY` deliveries are sent at once.
//! - **Redirects are not followed and private addresses are refused** (Cloud): the URL guard runs
//!   before each request, like the TypeScript's `outboundUrlProblem`.
//! - **The delivery log keeps what a retry needs**: the request line(s) (URL scrubbed of
//!   credentials), the body (capped at 4,000 UTF-16 units), the partner's answer (capped at 4,096,
//!   of which 1,000 go in the attempt entry) and up to 10 attempts, all scrubbed of the
//!   integration's own secrets.
//!
//! The network is a seam: [`HttpTransport`] (shared with the webhook worker) is implemented by the
//! deployment — `worker::Fetch` on Workers, `reqwest` self-hosted — and by a fake in tests. The
//! Google service account exchange is a second seam, [`BigQueryToken`], because signing the OAuth
//! assertion lives in `fr-stores`' Google client, which this block does not change.
//!
//! Not ported yet (recorded in the block report): the per-tick time budget (`budgetMs`, 15 s); the
//! `deps.kick()` that would run a tick immediately after a test/retry/replay, which is an adapter
//! concern. The Cloud go-live gate's `skip` (`pausedProject`) is applied in [`queue_deliveries`]:
//! a paused project's production events queue nothing. The dashboard's cURL preview is
//! [`integration_curl`], the same command the webhook drawer shows.

pub mod builders;
pub mod common;

#[cfg(test)]
mod partner_tests;

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use fr_db::models::QueryError;
use fr_secrets::SecretKey;
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::{Map, Value, json};

use crate::webhook_delivery::{
    DeliveryTickError, HttpError, HttpRequest, HttpResponse, HttpTransport, RESPONSE_LOG_CHARS,
    RETRY_MINUTES, scrub_secrets, truncate_utf16, utf16_len,
};

pub use builders::catalog;
pub use common::{Concept, Event};

/// How long a claimed delivery is held by the tick that claimed it: longer than one attempt's
/// 20-second timeout, so a tick that dies leaves its claim to lapse.
pub const LEASE_MINUTES: i64 = 10;
/// Due deliveries taken from any one integration per tick.
pub const PER_INTEGRATION: i64 = 10;
/// Deliveries sent at once by one tick.
pub const CONCURRENCY: usize = 4;
/// Due deliveries selected per batch (the TypeScript's `limit`, 50).
pub const DELIVERY_LIMIT: i64 = 50;

const LOG_BODY: usize = 4000;
const LOG_RESPONSE: usize = 1000;
const LOG_REQUEST: usize = 2000;
const ERROR_LOG_CHARS: usize = 500;
const LAST_ERROR_CHARS: usize = 1000;

// ---- Plan -----------------------------------------------------------------------------------

/// One outbound request, fully shaped by a builder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutRequest {
    pub method: &'static str,
    pub url: String,
    /// In the order the TypeScript's `headers` object has them; names keep its casing.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// What a builder decided: send these requests, or skip with a reason.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Skip(String),
    Send {
        name: String,
        requests: Vec<OutRequest>,
        /// Secret values to scrub from anything the delivery log keeps.
        redact: Vec<String>,
    },
}

/// `skip(reason)`.
pub fn skip(reason: &str) -> Plan {
    Plan::Skip(reason.to_owned())
}

/// One request with the given headers (after `content-type: application/json`).
pub fn json_request(
    method: &'static str,
    url: &str,
    body: &Value,
    extra: Vec<(String, String)>,
) -> OutRequest {
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    headers.extend(extra);
    request(method, url, headers, &common::json_body(body))
}

/// One request exactly as given.
pub fn request(
    method: &'static str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
) -> OutRequest {
    OutRequest {
        method,
        url: url.to_owned(),
        headers,
        body: body.to_owned(),
    }
}

/// Where the event came from, for builders that send device and app details.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventContext {
    pub project_id: Option<String>,
    /// Dashboard origin for links in Slack and Discord messages.
    pub dashboard_url: Option<String>,
    /// The app's bundle id or package name.
    pub bundle_id: Option<String>,
    pub app_version: Option<String>,
    pub platform_version: Option<String>,
    pub platform: Option<String>,
    pub locale: Option<String>,
    /// BigQuery: the OAuth access token the adapter fetched with the service account.
    pub access_token: Option<String>,
}

/// Everything one builder reads: the event, the integration's settings and secrets, its event-name
/// overrides, the context the adapter looked up, and the tick's clock.
pub struct BuildInput<'a> {
    pub kind: &'a str,
    pub event: &'a Event,
    pub settings: &'a Map<String, Value>,
    pub secrets: &'a std::collections::BTreeMap<String, String>,
    pub event_names: &'a Map<String, Value>,
    pub context: &'a EventContext,
    pub now: DateTime<Utc>,
}

impl<'a> BuildInput<'a> {
    /// `secrets[key]` when it is not empty.
    pub fn secret(&self, key: &str) -> Option<&'a str> {
        self.secrets
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    /// `settings[key]` when it is a string.
    pub fn setting(&self, key: &str) -> Option<&'a str> {
        self.settings.get(key).and_then(Value::as_str)
    }

    /// `String(settings[key] ?? "").trim()`.
    pub fn setting_text(&self, key: &str) -> String {
        common::setting_text(self.settings, key)
    }

    /// `settings[key] === true`.
    pub fn setting_bool(&self, key: &str) -> bool {
        self.settings.get(key).and_then(Value::as_bool) == Some(true)
    }

    /// `!!String(settings[key] ?? "").trim()`.
    pub fn setting_set(&self, key: &str) -> bool {
        common::setting_set(self.settings, key)
    }

    /// `settings.reporting`.
    pub fn reporting(&self) -> Option<&'a str> {
        common::reporting(self.settings)
    }

    /// `sendsEvent(kind, event)`: whether this kind sends this step at all.
    pub fn sends(&self, concept: Concept) -> bool {
        catalog::sends(self.kind, concept)
    }

    /// The event name for a step: the override, else the partner's default, else `rc_*_event`.
    pub fn name(&self, concept: Concept) -> String {
        common::name_for(
            concept,
            |concept| catalog::default_name(self.kind, concept),
            self.event_names,
        )
    }

    /// `JSON.stringify(event)` for builders that embed the whole event.
    pub fn event_json(&self) -> String {
        serde_json::to_string(self.event).unwrap_or_else(|_| "{}".to_owned())
    }
}

/// Build the partner's requests for one delivery (`buildIntegration`).
pub fn build(kind: &str, input: &BuildInput<'_>) -> Plan {
    use builders::{analytics, attribution, connections, core, marketing, webhook};
    match kind {
        "slack" => core::build_slack(input),
        "segment" => core::build_segment(input),
        "amplitude" => core::build_amplitude(input),
        "mixpanel" => core::build_mixpanel(input),
        "posthog" => core::build_posthog(input),
        "firebase" => core::build_firebase(input),
        "bigquery" => core::build_bigquery(input),
        "appsflyer" => core::build_appsflyer(input),
        "adjust" => core::build_adjust(input),
        "meta" => core::build_meta(input),
        "mparticle" => analytics::build_mparticle(input),
        "statsig" => analytics::build_statsig(input),
        "telemetrydeck" => analytics::build_telemetrydeck(input),
        "superwall" => webhook::build_superwall(input),
        "appstack" => webhook::build_appstack(input),
        "solarengine" => webhook::build_solarengine(input),
        "splitmetrics" => webhook::build_splitmetrics(input),
        "asapty" => attribution::build_asapty(input),
        "branch" => attribution::build_branch(input),
        "google_tag_manager" => attribution::build_google_tag_manager(input),
        "kochava" => attribution::build_kochava(input),
        "airbridge" => attribution::build_airbridge(input),
        "singular" => attribution::build_singular(input),
        "tenjin" => attribution::build_tenjin(input),
        "airship" => marketing::build_airship(input),
        "braze" => marketing::build_braze(input),
        "clevertap" => marketing::build_clevertap(input),
        "customerio" => marketing::build_customerio(input),
        "discord" => marketing::build_discord(input),
        "intercom" => marketing::build_intercom(input),
        "iterable" => marketing::build_iterable(input),
        "onesignal" => marketing::build_onesignal(input),
        "admob" | "apple_search_ads" | "intercom_inbox" | "zendesk" => {
            connections::build_connection(input)
        }
        _ => skip(&format!("Unknown integration {kind}.")),
    }
}

// ---- Runtime seams -------------------------------------------------------------------------=

/// Why a BigQuery access token could not be fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigQueryAuthError {
    pub message: String,
    /// A network or Google-side failure (retry), against a credential Google refused (do not retry).
    pub transient: bool,
}

/// The boxed future the token provider returns (the same `Send` rule as [`HttpTransport`]).
#[cfg(not(target_arch = "wasm32"))]
pub type BigQueryTokenFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<String, BigQueryAuthError>> + Send + 'a>,
>;
#[cfg(target_arch = "wasm32")]
pub type BigQueryTokenFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, BigQueryAuthError>> + 'a>>;

/// The Google service-account exchange, implemented by the deployment (`fr-stores`'
/// `GoogleServiceAccount` with the BigQuery scope) and by a fake in tests.
pub trait BigQueryToken: Send + Sync {
    fn access_token<'a>(
        &'a self,
        service_account_json: &'a str,
        now: DateTime<Utc>,
    ) -> BigQueryTokenFuture<'a>;
}

/// What one tick reads besides the clock.
#[derive(Default)]
pub struct IntegrationRuntime<'a> {
    /// The key the integration's secrets were sealed with; `None` on a deployment without one.
    pub secret_key: Option<&'a SecretKey>,
    /// Dashboard origin for links in Slack and Discord messages.
    pub dashboard_url: Option<String>,
    /// FullRevenue Cloud: also refuse URLs on private networks (`outbound_problem`).
    pub strict_urls: bool,
    /// BigQuery's service-account exchange; without it BigQuery deliveries fail with that reason.
    pub bigquery: Option<&'a dyn BigQueryToken>,
}

// ---- One attempt ----------------------------------------------------------------------------

/// `scrub(s, secrets)`: the integration's own secrets only, values of at least four characters.
fn scrub(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets {
        if utf16_len(secret) >= 4 {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

/// `deliverDueIntegrations`: send every due delivery, fairly across integrations. Returns how many
/// deliveries were attempted (each one recorded, delivered or not).
pub async fn deliver_due(
    client: &fr_db::Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    runtime: &IntegrationRuntime<'_>,
) -> Result<usize, QueryError> {
    deliver_due_with(client, transport, now, runtime, DELIVERY_LIMIT).await
}

/// `deliverDueIntegrations` with an explicit batch size (tests use a smaller one).
///
/// One batch is every due delivery of every enabled integration whose project is not moving, at most
/// [`PER_INTEGRATION`] per integration, oldest first. Another batch follows while a batch was full
/// and something was claimed, so a large backlog drains in one call; a claim held by another tick
/// ends the loop, like the TypeScript's empty claim.
pub async fn deliver_due_with(
    client: &fr_db::Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    runtime: &IntegrationRuntime<'_>,
    limit: i64,
) -> Result<usize, QueryError> {
    let limit = limit.max(1);
    let mut attempted = 0usize;
    loop {
        let due = fr_db::integration_delivery::due(client, now, PER_INTEGRATION, limit).await?;
        if due.is_empty() {
            return Ok(attempted);
        }
        let lease = now + chrono::Duration::minutes(LEASE_MINUTES);
        let next = Arc::new(Mutex::new(0usize));
        let mut running = FuturesUnordered::new();
        for _ in 0..CONCURRENCY.min(due.len()) {
            running.push(run_worker(
                client,
                transport,
                now,
                runtime,
                &due,
                lease,
                Arc::clone(&next),
            ));
        }
        let mut claimed_any = false;
        while let Some(result) = running.next().await {
            attempted += result.attempted;
            claimed_any |= result.claimed_any;
        }
        if (due.len() as i64) < limit || !claimed_any {
            return Ok(attempted);
        }
    }
}

/// What one worker did.
struct WorkerRun {
    attempted: usize,
    claimed_any: bool,
}

/// One worker takes the next due delivery until the batch is used up. A delivery another tick holds
/// is skipped (the claim update matches nothing), and one that throws is logged and counted like the
/// TypeScript, which never lets one delivery stop the others.
async fn run_worker(
    client: &fr_db::Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    runtime: &IntegrationRuntime<'_>,
    due: &[fr_db::integration_delivery::DueDelivery],
    lease: DateTime<Utc>,
    next: Arc<Mutex<usize>>,
) -> WorkerRun {
    let mut attempted = 0usize;
    let mut claimed_any = false;
    loop {
        let index = {
            let mut next = next.lock().expect("the index lock is never poisoned");
            let index = *next;
            *next += 1;
            index
        };
        let Some(delivery) = due.get(index) else {
            break;
        };
        let claimed =
            match fr_db::integration_delivery::claim(client, &delivery.id, now, lease).await {
                Ok(claimed) => claimed,
                Err(error) => {
                    eprintln!(
                        "integration delivery {} could not be claimed: {error}",
                        delivery.id
                    );
                    continue;
                }
            };
        let Some(attempts) = claimed else {
            continue;
        };
        claimed_any = true;
        attempted += 1;
        // A delivery that keeps killing the tick never reaches the record path; stop after the
        // normal number of attempts.
        if attempts > RETRY_MINUTES.len() as i32 + 1 {
            let reason = "Gave up: the delivery stopped the sender on every attempt.";
            match fr_db::integration_delivery::give_up(client, &delivery.id, reason, now).await {
                Ok(_) => {}
                Err(error) => eprintln!(
                    "integration delivery {} could not be given up: {error}",
                    delivery.id
                ),
            }
            continue;
        }
        if let Err(error) = attempt_integration(
            client,
            transport,
            &delivery.id,
            now,
            runtime,
            Some(attempts),
        )
        .await
        {
            eprintln!("integration delivery {} failed: {error}", delivery.id);
        }
    }
    WorkerRun {
        attempted,
        claimed_any,
    }
}

/// `attemptIntegration`: one attempt at one delivery; `attempts` counts this one (set when the tick
/// claimed it, or read from the row for a manual retry).
pub async fn attempt_integration(
    client: &fr_db::Client,
    transport: &dyn HttpTransport,
    delivery_id: &str,
    now: DateTime<Utc>,
    runtime: &IntegrationRuntime<'_>,
    attempts: Option<i32>,
) -> Result<(), QueryError> {
    let Some(target) = fr_db::integration_delivery::attempt_target(client, delivery_id).await?
    else {
        return Ok(());
    };
    let attempt = attempts.unwrap_or(target.attempts + 1);
    let mut elapsed_ms = 0i64;
    let mut redact: Vec<String> = Vec::new();

    // `unseal(row.i.secrets, rt.secretKey)`: a deploy that lost its key retries on the usual
    // schedule, so its deliveries wait for the key rather than failing at once.
    let secrets = match fr_secrets::unseal(target.secrets.as_deref(), runtime.secret_key) {
        Ok(secrets) => secrets,
        Err(error) => {
            return fail(
                client,
                &target,
                attempt,
                now,
                &format!("The saved credentials could not be read: {error}"),
                FailOptions {
                    retry: true,
                    ..FailOptions::default()
                },
                &[],
            )
            .await;
        }
    };
    redact.extend(secrets.values().cloned());

    // The stored event with the customer's current attributes laid over the ones it was recorded
    // with, so a delivery skipped for a missing attribution id goes through once the app has sent it.
    let mut event = target
        .payload
        .get("event")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(customer_id) = target.customer_id.as_deref()
        && target.event_type != "TRANSFER"
    {
        {
            let current = fr_db::models::attributes_for(client, customer_id).await?;
            if !current.is_empty() {
                let mut attributes = event
                    .get("subscriber_attributes")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for attribute in current {
                    let had = attributes
                        .get(&attribute.key)
                        .and_then(|value| value.get("updated_at_ms"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    if had < attribute.updated_at_ms {
                        attributes.insert(
                            attribute.key,
                            json!({
                                "value": attribute.value,
                                "updated_at_ms": attribute.updated_at_ms,
                            }),
                        );
                    }
                }
                event.insert(
                    "subscriber_attributes".to_owned(),
                    Value::Object(attributes),
                );
            }
        }
    }

    // `contextFor`: the app's bundle id and the customer's last-reported platform.
    let mut context = EventContext {
        project_id: Some(target.project_id.clone()),
        dashboard_url: runtime.dashboard_url.clone(),
        ..EventContext::default()
    };
    if let Some(app_id) = target.app_id.as_deref() {
        context.bundle_id = fr_db::integration_delivery::app_bundle_id(client, app_id).await?;
    }
    if let Some(customer_id) = target.customer_id.as_deref()
        && let Some(customer) =
            fr_db::integration_delivery::customer_context(client, customer_id).await?
    {
        context.app_version = customer.app_version;
        context.platform = customer.platform;
        context.platform_version = customer.platform_version;
    }

    let mut settings = target.settings.as_object().cloned().unwrap_or_default();
    if target.kind == "bigquery" {
        let service_account = secrets
            .get("service_account_json")
            .cloned()
            .unwrap_or_default();
        let project_id = serde_json::from_str::<Value>(&service_account)
            .ok()
            .and_then(|value| {
                value
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        if !common::setting_set(&settings, "project_id")
            && let Some(project_id) = project_id
        {
            settings.insert("project_id".to_owned(), json!(project_id));
        }
        let Some(provider) = runtime.bigquery else {
            return fail(
                client,
                &target,
                attempt,
                now,
                "BigQuery needs a Google service account token, and this deployment has no Google OAuth adapter.",
                FailOptions {
                    retry: false,
                    ..FailOptions::default()
                },
                &redact,
            )
            .await;
        };
        match provider.access_token(&service_account, now).await {
            Ok(token) => context.access_token = Some(token),
            Err(error) => {
                redact.push(error.message.clone());
                return fail(
                    client,
                    &target,
                    attempt,
                    now,
                    &error.message,
                    FailOptions {
                        retry: error.transient,
                        ..FailOptions::default()
                    },
                    &redact,
                )
                .await;
            }
        }
    }

    let event_names = target.event_names.as_object().cloned().unwrap_or_default();
    let input = BuildInput {
        kind: &target.kind,
        event: &event,
        settings: &settings,
        secrets: &secrets,
        event_names: &event_names,
        context: &context,
        now,
    };
    let plan = build(&target.kind, &input);
    let (name, requests, plan_redact) = match plan {
        Plan::Skip(reason) => {
            // Nothing was sent, so the claim does not count as an attempt.
            fr_db::integration_delivery::record_skip(
                client,
                delivery_id,
                attempt - 1,
                &reason,
                now,
            )
            .await?;
            return Ok(());
        }
        Plan::Send {
            name,
            requests,
            redact,
        } => (name, requests, redact),
    };
    redact.extend(plan_redact);
    if let Some(token) = context.access_token.clone() {
        redact.push(token);
    }

    let mut lines: Vec<String> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    let mut last = Sent::default();
    for request in &requests {
        lines.push(format!(
            "{} {}",
            request.method,
            scrub_for_log(&request.url, &redact)
        ));
        bodies.push(scrub(&request.body, &redact));
        if let Some(problem) =
            crate::integrations_partners::outbound_problem(&request.url, runtime.strict_urls)
        {
            return fail(
                client,
                &target,
                attempt,
                now,
                &format!(
                    "The {} URL {problem}. Fix the integration's settings, then replay.",
                    target.kind
                ),
                FailOptions {
                    retry: false,
                    request: Some(lines.join("\n")),
                    sent_as: Some(name.clone()),
                    ..FailOptions::default()
                },
                &redact,
            )
            .await;
        }
        last = send(transport, request).await;
        elapsed_ms = elapsed_ms.saturating_add(last.ms);
        // BigQuery: create the table with FullRevenue's schema the first time, then insert again.
        if target.kind == "bigquery"
            && last.status == Some(404)
            && last.body.to_lowercase().contains("not found: table")
            && let Some(token) = context.access_token.as_deref()
        {
            let create = core_create_table(&settings, token);
            let created = send(transport, &create).await;
            elapsed_ms = elapsed_ms.saturating_add(created.ms);
            if created.status.is_some_and(|status| status < 300) || created.status == Some(409) {
                last = send(transport, request).await;
                elapsed_ms = elapsed_ms.saturating_add(last.ms);
            }
        }
        let error = match (last.error.clone(), last.status) {
            (Some(error), _) => Some(error),
            (None, None) => Some("No answer.".to_owned()),
            (None, Some(status)) => catalog::response_error(&target.kind, status, &last.body),
        };
        let answer = truncate_utf16(&scrub_for_log(&last.body, &redact), RESPONSE_LOG_CHARS);
        if let Some(error) = error {
            let retry = last.error.is_some() || catalog::retryable_status(last.status);
            return fail(
                client,
                &target,
                attempt,
                now,
                &error,
                FailOptions {
                    retry,
                    status: last.status,
                    request: Some(lines.join("\n")),
                    request_body: Some(truncate_utf16(&bodies.join("\n"), LOG_BODY)),
                    response_body: Some(truncate_utf16(&answer, LOG_RESPONSE)),
                    sent_as: Some(name.clone()),
                    answer: Some(answer),
                    elapsed_ms,
                },
                &redact,
            )
            .await;
        }
    }
    let answer = truncate_utf16(&scrub_for_log(&last.body, &redact), RESPONSE_LOG_CHARS);
    let entry = json!({
        "at": now.timestamp_millis(),
        "ms": elapsed_ms,
        "status": last.status,
        "error": Value::Null,
        "response_body": answer,
        "request": truncate_utf16(&lines.join("\n"), LOG_REQUEST),
    });
    let attempt_log = append_attempt(&target.attempt_log, entry);
    let response_ms = clamp_ms(elapsed_ms);
    fr_db::integration_delivery::record_attempt(
        client,
        &fr_db::integration_delivery::AttemptRecord {
            delivery_id,
            integration_id: &target.integration_id,
            attempts: attempt,
            status: "delivered",
            next_attempt_at: now,
            last_error: None,
            response_status: last.status.map(i32::from),
            response_ms,
            attempt_log: &attempt_log,
            request: Some(&lines.join("\n")),
            request_body: Some(&truncate_utf16(&bodies.join("\n"), LOG_BODY)),
            response_body: Some(&truncate_utf16(&answer, LOG_RESPONSE)),
            sent_as: Some(&name),
            delivered: true,
            terminal_failure: false,
        },
        now,
    )
    .await?;
    Ok(())
}

/// One request's outcome.
#[derive(Debug, Clone, Default)]
struct Sent {
    status: Option<u16>,
    body: String,
    error: Option<String>,
    ms: i64,
}

/// `send`: one request over the transport; a redirect is an error because the URL guard only
/// checked this URL, and the adapter reports a timeout as an `HttpError`.
async fn send(transport: &dyn HttpTransport, request: &OutRequest) -> Sent {
    let request = HttpRequest {
        method: request.method.to_owned(),
        url: request.url.clone(),
        headers: request.headers.clone(),
        body: request.body.clone(),
    };
    match transport.send(request).await {
        Ok(HttpResponse { status, body, ms }) => {
            if (300..400).contains(&status) {
                return Sent {
                    status: Some(status),
                    body: String::new(),
                    error: Some(
                        "The partner answered with a redirect, which is not followed. Use the final URL."
                            .to_owned(),
                    ),
                    ms,
                };
            }
            Sent {
                status: Some(status),
                body,
                error: None,
                ms,
            }
        }
        Err(HttpError { message, ms }) => Sent {
            status: None,
            body: String::new(),
            error: Some(message),
            ms,
        },
    }
}

/// The options a failed attempt records.
#[derive(Debug, Default)]
struct FailOptions {
    retry: bool,
    status: Option<u16>,
    request: Option<String>,
    request_body: Option<String>,
    response_body: Option<String>,
    sent_as: Option<String>,
    /// The scrubbed answer, which the attempt entry's `response_body` keeps.
    answer: Option<String>,
    elapsed_ms: i64,
}

/// `fail`: record the attempt, its retry (or its end) and the integration's counters.
#[allow(clippy::too_many_arguments)]
async fn fail(
    client: &fr_db::Client,
    target: &fr_db::integration_delivery::AttemptTarget,
    attempt: i32,
    now: DateTime<Utc>,
    error: &str,
    options: FailOptions,
    redact: &[String],
) -> Result<(), QueryError> {
    let retry_in = if options.retry {
        usize::try_from(attempt - 1)
            .ok()
            .and_then(|index| RETRY_MINUTES.get(index))
            .copied()
    } else {
        None
    };
    let message = scrub_for_log(error, redact);
    let message = truncate_utf16(&message, ERROR_LOG_CHARS);
    let response_ms = clamp_ms(options.elapsed_ms);
    let entry = json!({
        "at": now.timestamp_millis(),
        "ms": response_ms,
        "status": options.status,
        "error": message,
        "response_body": options.answer.clone().or(options.response_body.clone()),
        "request": options.request.as_deref().map(|request| truncate_utf16(request, LOG_REQUEST)),
    });
    let attempt_log = append_attempt(&target.attempt_log, entry);
    let status = if retry_in.is_none() {
        "failed"
    } else {
        "pending"
    };
    let next_attempt_at = match retry_in {
        Some(minutes) => now + chrono::Duration::minutes(minutes),
        None => now,
    };
    let last_error = truncate_utf16(&message, LAST_ERROR_CHARS);
    fr_db::integration_delivery::record_attempt(
        client,
        &fr_db::integration_delivery::AttemptRecord {
            delivery_id: &target.delivery_id,
            integration_id: &target.integration_id,
            attempts: attempt,
            status,
            next_attempt_at,
            last_error: Some(&last_error),
            response_status: options.status.map(i32::from),
            response_ms,
            attempt_log: &attempt_log,
            request: options.request.as_deref(),
            request_body: options.request_body.as_deref(),
            response_body: options.response_body.as_deref(),
            sent_as: options.sent_as.as_deref(),
            delivered: false,
            terminal_failure: retry_in.is_none(),
        },
        now,
    )
    .await?;
    Ok(())
}

/// The BigQuery table-creation request, kept here so the worker does not depend on the builder
/// module's internals.
fn core_create_table(settings: &Map<String, Value>, access_token: &str) -> OutRequest {
    builders::core::bigquery_create_table(settings, access_token)
}

/// `scrubSecrets`: the integration's own secrets plus anything that looks like a credential.
fn scrub_for_log(text: &str, redact: &[String]) -> String {
    let secrets: Vec<Option<&str>> = redact.iter().map(|secret| Some(secret.as_str())).collect();
    scrub_secrets(text, &secrets)
}

fn clamp_ms(ms: i64) -> i32 {
    i32::try_from(ms.clamp(0, i64::from(i32::MAX))).unwrap_or(i32::MAX)
}

/// `[...(log ?? []), entry].slice(-ATTEMPT_LOG_MAX)`.
fn append_attempt(log: &Value, entry: Value) -> Value {
    let mut entries = match log {
        Value::Array(entries) => entries.clone(),
        _ => Vec::new(),
    };
    entries.push(entry);
    let keep_from = entries
        .len()
        .saturating_sub(fr_db::webhook_delivery::ATTEMPT_LOG_MAX);
    Value::Array(entries.split_off(keep_from))
}

// ---- Fan-out --------------------------------------------------------------------------------

/// One event queued to every matching integration (`queueIntegrationDeliveries`).
pub struct QueueInput<'a> {
    pub project_id: &'a str,
    pub event_id: &'a str,
    pub event_type: &'a str,
    pub environment: &'a str,
    pub app_id: Option<&'a str>,
    pub event: &'a Event,
    pub now: DateTime<Utc>,
}

/// `matches(i, o)`: the integration's environment, app and event-type filters, and whether the kind
/// sends this event at all.
///
/// Opt-in event types (paywall, funnel, experiment, transfer …) are sent only when named. Paywall
/// types named in the filter add to the other events instead of narrowing it, so ticking "Send
/// paywall events" keeps every purchase event flowing; every other named type narrows the filter.
pub fn matches(
    integration: &fr_db::integration_delivery::QueueIntegration,
    input: &QueueInput<'_>,
) -> bool {
    if integration.environment != "both" && integration.environment != input.environment {
        return false;
    }
    if let Some(app_id) = integration.app_id.as_deref()
        && Some(app_id) != input.app_id
    {
        return false;
    }
    let filter = integration.event_types.as_deref().unwrap_or_default();
    if fr_core::is_opt_in_event_type(input.event_type) {
        if !filter.iter().any(|kind| kind == input.event_type) {
            return false;
        }
    } else {
        let regular: Vec<&String> = filter
            .iter()
            .filter(|kind| !fr_core::PAYWALL_WEBHOOK_TYPES.contains(&kind.as_str()))
            .collect();
        if !regular.is_empty() && !regular.iter().any(|kind| kind.as_str() == input.event_type) {
            return false;
        }
    }
    catalog::sends_event(&integration.kind, input.event)
}

/// `queueIntegrationDeliveries`: every event that webhooks get is also queued to each enabled
/// integration of the project whose filters match. Returns how many deliveries were queued.
pub async fn queue_deliveries(
    client: &fr_db::Client,
    input: &QueueInput<'_>,
) -> Result<usize, QueryError> {
    // Cloud's go-live gate (`pausedProject`): a paused project's live events queue nothing, so no
    // partner is sent data while the account has no plan. Sandbox apps still queue, like the TS's
    // `pausedEvent` (which only holds production, non-TEST events).
    if input.environment == "production"
        && input.event_type != "TEST"
        && fr_db::billing::project_paused(client, input.project_id, input.now).await?
    {
        return Ok(0);
    }
    let integrations =
        fr_db::integration_delivery::enabled_integrations(client, input.project_id).await?;
    let mut queued = 0;
    for integration in &integrations {
        if !matches(integration, input) {
            continue;
        }
        let id = uuid_v4();
        fr_db::integration_delivery::queue(client, &id, &integration.id, input.event_id, input.now)
            .await?;
        queued += 1;
    }
    Ok(queued)
}

/// A v4 UUID from the OS CSPRNG (`crypto.randomUUID()`'s job).
fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("the OS entropy source is available");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

// ---- Entry points for the scheduler ---------------------------------------------------------

/// The delivery half of the periodic tick: open one client for `database_url` (the D1 binding on
/// Workers), send every due integration delivery, close it. The Worker cron and the
/// self-hosted Node interval call this.
pub async fn run_delivery_tick(
    database_url: Option<&str>,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    runtime: &IntegrationRuntime<'_>,
) -> Result<usize, DeliveryTickError> {
    let database_url = database_url.ok_or(DeliveryTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let sent = deliver_due(&client, transport, now, runtime).await?;
    drop(client);
    Ok(sent)
}

/// The retention half of the periodic tick (`pruneAttemptLogs`): the shared webhook pruner already
/// removes integration deliveries' old attempts, so the cron's existing tick covers this table too.
pub async fn run_prune_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
) -> Result<u64, DeliveryTickError> {
    let database_url = database_url.ok_or(DeliveryTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let changed = fr_db::webhook_delivery::prune_attempt_logs(&client, now).await?;
    drop(client);
    Ok(changed)
}

/// `integrationCurl`: a cURL that repeats a delivery's request, with the partner's credentials as
/// placeholders. Null when the delivery sent nothing yet, sent several requests, or sent a body
/// longer than the log keeps (the command would send a cut body).
pub fn integration_curl(request: Option<&str>, body: Option<&str>) -> Option<String> {
    let lines: Vec<&str> = request
        .unwrap_or("")
        .split('\n')
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() != 1 {
        return None;
    }
    let (method, url) = lines[0].split_once(' ')?;
    // A URL that is itself a secret (Slack's) is logged as [redacted]: there is nothing to repeat.
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let body = body.unwrap_or("");
    if body.len() >= LOG_BODY {
        return None;
    }
    let data = if body.is_empty() || method == "GET" || method == "HEAD" {
        None
    } else {
        Some(body)
    };
    let json = data.is_some_and(|data| serde_json::from_str::<Value>(data).is_ok());
    let mut headers = Vec::new();
    if data.is_some() {
        headers.push((
            "Content-Type".to_owned(),
            if json {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            }
            .to_owned(),
        ));
    }
    headers.push((
        "Authorization".to_owned(),
        "<partner credentials>".to_owned(),
    ));
    Some(crate::webhooks::curl_for(method, url, &headers, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_caps_match_the_typescript() {
        assert_eq!(truncate_utf16("abcdef", 4), "abcd");
        assert_eq!(truncate_utf16("a😀b", 2), "a");
    }

    #[test]
    fn a_curl_repeats_one_request_with_a_placeholder() {
        let curl = integration_curl(
            Some("POST https://hooks.test/segment/v1/track"),
            Some("{\"a\":1}"),
        )
        .expect("a curl");
        assert!(curl.starts_with("curl -X POST 'https://hooks.test/segment/v1/track'"));
        assert!(curl.contains("-H 'Content-Type: application/json'"));
        assert!(curl.contains("-H 'Authorization: <partner credentials>'"));
        assert!(curl.contains("--data-binary @- <<'BODY'"));
        assert!(curl.ends_with("{\"a\":1}\nBODY"), "{curl}");
        // Several requests, a redacted URL, a GET and an oversized body have no cURL.
        assert_eq!(
            integration_curl(Some("POST https://a\nPOST https://b"), Some("{}")),
            None
        );
        assert_eq!(integration_curl(Some("POST [redacted]"), Some("{}")), None);
        assert_eq!(
            integration_curl(Some("GET https://a/x"), None).map(|curl| curl.contains("BODY")),
            Some(false)
        );
        assert_eq!(
            integration_curl(Some("POST https://a"), Some(&"x".repeat(4000))),
            None
        );
    }

    #[test]
    fn the_attempt_log_keeps_the_newest_ten() {
        let mut log = Value::Array(Vec::new());
        for index in 0..12 {
            log = append_attempt(&log, json!({ "at": index }));
        }
        let entries = log.as_array().expect("array");
        assert_eq!(entries.len(), fr_db::webhook_delivery::ATTEMPT_LOG_MAX);
        assert_eq!(entries[0]["at"], json!(2));
    }

    #[test]
    fn scrubbing_removes_the_integrations_own_secrets() {
        let scrubbed = scrub(
            "key wk_live_123 and ab",
            &["wk_live_123".to_owned(), "ab".to_owned()],
        );
        // A secret shorter than four characters is left alone, like the TypeScript.
        assert_eq!(scrubbed, "key [redacted] and ab");
    }
}
