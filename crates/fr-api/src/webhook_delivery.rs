//! The outbound webhook delivery worker: claim due deliveries under a lease, sign and POST each
//! one, record the answer, and schedule the next attempt.
//!
//! Source, ported literally: `apps/server/src/services/webhooks.ts` (`deliverDue`, `attempt`,
//! `signatureHeader`, `scrubSecrets`, `readCapped`, `RETRY_MINUTES`, `DELIVERY_LEASE_MS`,
//! `WEBHOOK_CONCURRENCY`, `ATTEMPT_LOG_MAX`, `RESPONSE_LOG_CHARS`).
//!
//! What the TypeScript guarantees, kept here:
//!
//! - **One attempt at a time per webhook, oldest first.** A run selects one batch of due deliveries,
//!   groups them by webhook and gives each webhook to one worker; a webhook's deliveries are sent in
//!   event order, never out of order. Different webhooks are sent in parallel
//!   ([`WEBHOOK_CONCURRENCY`] at once).
//! - **A claim is a lease, not a queue entry.** A delivery moves to `sending` with its
//!   `next_attempt_at` two minutes ahead, only while it is due and no other delivery of the webhook
//!   is `sending` under a live lease. A second run (another replica, or a request-kicked run next to
//!   the cron) claims nothing, and a run that dies leaves the claim to lapse, after which the
//!   delivery is due again. A claimed delivery whose run died goes first in the next run.
//! - **Only HTTP 200 is delivered.** A transport error (a timeout included) is an attempt with no
//!   status. Failures retry after 5, 10, 20, 40 then 80 minutes; a sixth failure ends `failed`.
//! - **The signature is re-signed every attempt**:
//!   `X-RevenueCat-Webhook-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>`.
//!   The body is the event's payload exactly as `JSON.stringify` prints it (the stored jsonb's own
//!   member order, compact separators) — the same bytes the delivery detail route shows.
//! - **Answers are capped and scrubbed.** The first 4,096 UTF-16 units of the answer and the first
//!   500 of an error are kept, with the webhook's own Authorization header and signing secret (and
//!   anything that looks like a credential) replaced by `[redacted]`; at most 10 attempts per
//!   delivery, each kept 30 days (see `fr_db::webhook_delivery::prune_attempt_logs`).
//!
//! The network is a seam: [`HttpTransport`] is implemented by the deployment (`worker::Fetch` on
//! Workers, `reqwest` self-hosted) and by a fake in tests. This crate owns no network stack, so the
//! worker builds natively and for wasm32 alike.
//!
//! A run claims nothing more once its sends took the 20-second budget (`budgetMs`), measured from
//! the transport's own request timings (this crate has no wall clock). Not ported yet (recorded in
//! the block report): the replica-draining `AbortSignal` and the Cloud go-live gate's `skip`
//! predicate. The scheduler is
//! an adapter concern: [`run_delivery_tick`] is the entry the Worker cron and the Node tick call.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use futures::stream::{FuturesUnordered, StreamExt};
use hmac::{Hmac, Mac};
use regex::Captures;
use regex::Regex;
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use fr_db::Client;
use fr_db::webhook_delivery::{
    ATTEMPT_LOG_MAX, AttemptRecord, AttemptTarget, attempt_target, claim_delivery, due_deliveries,
    record_attempt,
};

use crate::webhooks::compact_jsonb_text;

// The partner-integration delivery worker shares this module's transport seam and log helpers.
pub mod integration_delivery;

/// Retry schedule after a failed attempt: 5, 10, 20, 40, 80 minutes (RevenueCat's), then give up.
pub const RETRY_MINUTES: [i64; 5] = [5, 10, 20, 40, 80];

/// How long a claimed delivery is held by the run that claimed it: longer than one attempt's
/// 60-second timeout.
pub const DELIVERY_LEASE_MINUTES: i64 = 2;

/// Webhooks sent to at once by one job run (deliveries to the same webhook stay one at a time).
pub const WEBHOOK_CONCURRENCY: usize = 8;

/// Due deliveries selected per batch (`deliverDue`'s `limit`).
pub const DELIVERY_LIMIT: usize = 50;

/// How much of an answer is kept in the attempt log, in UTF-16 code units (`readCapped`'s 4 KB).
pub const RESPONSE_LOG_CHARS: usize = 4096;

/// How much of an error is kept (`error?.slice(0, 500)`).
pub const ERROR_LOG_CHARS: usize = 500;

// ---- Transport seam -------------------------------------------------------------------------

/// One outbound request, fully shaped by this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// Always `POST` for webhooks.
    pub method: String,
    pub url: String,
    /// In the order the TypeScript's `headers` object has them; names keep its casing
    /// (`content-type`, `user-agent`, `authorization`, `X-RevenueCat-Webhook-Signature`).
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// An HTTP answer. The adapter reads at most a bounded prefix of the body (the TypeScript reads
/// 4 KB and cancels the rest) and measures the elapsed time itself: a Worker has `worker::Date` and
/// a self-hosted binary `Instant`, and wasm32 has no `SystemTime`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    /// Wall-clock time the request took, from the adapter.
    pub ms: i64,
}

/// A failed request: the connection broke, DNS failed, or the timeout fired. It is an attempt with
/// no status, never a delivery failure by itself (the retry schedule applies).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub message: String,
    /// Wall-clock time before the failure, from the adapter.
    pub ms: i64,
}

/// The boxed future the transport returns.
///
/// Natively it is `Send`, so the self-hosted binary can run the tick on a `tokio::spawn`ed task. A
/// Worker is single-threaded and `worker::Fetch`'s future is a JS promise (not `Send`), so on wasm32
/// the bound is dropped: the scheduled handler awaits it directly.
#[cfg(not(target_arch = "wasm32"))]
pub type HttpFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, HttpError>> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
pub type HttpFuture<'a> = Pin<Box<dyn Future<Output = Result<HttpResponse, HttpError>> + 'a>>;

/// The network seam a deployment implements (`worker::Fetch` on Workers, `reqwest` self-hosted, or a
/// fake in tests). Redirects are the adapter's concern: the TypeScript follows the fetch default.
///
/// `Send + Sync` lets the self-hosted binary run a tick on a Tokio task; on wasm32 the method's
/// future may still be `!Send` (`worker::Fetch` is a JS promise), which only the scheduled handler
/// awaits, never a spawned task.
pub trait HttpTransport: Send + Sync {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a>;
}

/// The boxed future of an [`ExportTransport`]. Unlike [`HttpFuture`], it is `Send` on every target:
/// an axum handler's future must be `Send`, so the bucket check's adapter wraps the Worker's
/// `worker::Fetch` future in `SendFuture` (as the ads and move seams do).
pub type ExportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, HttpError>> + Send + 'a>>;

/// One outbound upload: like [`HttpRequest`], but the body is bytes (a gzip CSV or a Parquet file)
/// and the answer keeps its headers (an upload's `ETag`, a `content-length`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpBytesRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// An upload's answer with the headers the storage protocols read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpBytesResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    pub ms: i64,
}

impl HttpBytesResponse {
    /// One header's value, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The boxed future of [`ExportTransport::send_bytes`], `Send` on every target like [`ExportFuture`].
pub type ExportBytesFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpBytesResponse, HttpError>> + Send + 'a>>;

/// `STORE_FORWARD_TIMEOUT_MS` / `FORWARD_TIMEOUT_MS`: a store notification forward gives up after
/// 10 s and records 0.
pub const FORWARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The network seam a data export uses: the bucket check (`checkBucket`) and the file uploads
/// (PUT, multipart, blocks). The deployment adapters implement it over their HTTP client; a fake
/// does in tests.
pub trait ExportTransport: Send + Sync {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a>;

    /// A store notification forward (`forwardStoreNotification`, the Apple and Google `forward()`):
    /// the whole request gives up after [`FORWARD_TIMEOUT`], and with `follow_redirects` false a
    /// 3xx is the answer, never followed (`redirect: "manual"`), so a redirect target is never
    /// requested and the outbound guard checked the only URL sent to. The adapters override it; the
    /// default (test fakes) is [`send`](Self::send).
    fn send_forward<'a>(
        &'a self,
        request: HttpRequest,
        follow_redirects: bool,
    ) -> ExportFuture<'a> {
        let _ = follow_redirects;
        self.send(request)
    }

    /// Waits `ms` milliseconds between two attempts (the AdServices retries). The default returns
    /// at once, which is what an in-process fake wants; the deployment adapters wait for real.
    fn sleep<'a>(&'a self, ms: u64) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        let _ = ms;
        Box::pin(async {})
    }

    /// Sends bytes. The default reads the body as text for adapters that only implement [`send`]
    /// (the Worker cron overrides it with its binary fetch); storage uploads must override it.
    fn send_bytes<'a>(&'a self, request: HttpBytesRequest) -> ExportBytesFuture<'a> {
        let text = String::from_utf8_lossy(&request.body).into_owned();
        Box::pin(async move {
            let response = self
                .send(HttpRequest {
                    method: request.method,
                    url: request.url,
                    headers: request.headers,
                    body: text,
                })
                .await?;
            Ok(HttpBytesResponse {
                status: response.status,
                body: response.body.into_bytes(),
                headers: Vec::new(),
                ms: response.ms,
            })
        })
    }
}

// ---- Signature ------------------------------------------------------------------------------

/// `signatureHeader`: the `X-RevenueCat-Webhook-Signature` value for one attempt, re-signed with
/// the attempt's own timestamp.
pub fn signature_header(secret: &str, body: &str, now: DateTime<Utc>) -> String {
    let t = now.timestamp();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(format!("{t}.{body}").as_bytes());
    format!("t={t},v1={}", hex_lower(&mac.finalize().into_bytes()))
}

/// `verifySignature`: `true` when the header is well formed, its timestamp is within `tolerance`
/// seconds of `now`, and its HMAC matches. Exposed for delivery tests and for endpoints that
/// receive the same header.
pub fn verify_signature(
    secret: &str,
    body: &str,
    header: &str,
    tolerance_secs: i64,
    now: DateTime<Utc>,
) -> bool {
    let Some(captures) = timestamped_signature().captures(header) else {
        return false;
    };
    let (Some(timestamp), Some(signature)) = (captures.get(1), captures.get(2)) else {
        return false;
    };
    let Ok(t) = timestamp.as_str().parse::<i64>() else {
        return false;
    };
    if (now.timestamp() - t).abs() > tolerance_secs {
        return false;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(format!("{t}.{body}").as_bytes());
    let expected = hex_lower(&mac.finalize().into_bytes());
    expected
        .as_bytes()
        .ct_eq(signature.as_str().as_bytes())
        .into()
}

fn timestamped_signature() -> &'static Regex {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"t=(\d+),v1=([0-9a-f]+)").expect("static pattern"))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---- Scrubbing ------------------------------------------------------------------------------

/// The secret-looking names `scrubSecrets` redacts, as one alternation. Kept identical to the
/// TypeScript's `SECRET_FIELD` and `SECRET_PARAM`.
const SECRET_FIELD: &str = "[A-Za-z0-9_-]*(?:token|secret|password|passwd|api_?key|apikey|api-key|authorization|private_key|credentials?)";
const SECRET_PARAM: &str = concat!(
    "[A-Za-z0-9_-]*(?:token|secret|password|passwd|api_?key|apikey|api-key|authorization|private_key|credentials?)",
    "|[A-Za-z0-9_-]*(?:key|sig|signature)|x-amz-credential"
);

/// `scrubSecrets`: replaces the delivery's own secrets (an Authorization value also by its
/// credential alone) and anything that looks like one — bearer and basic credentials, URL
/// passwords, secret-looking JSON fields, query and form parameters, secret keys and well-known
/// token formats. For the attempt log and the dashboard, never for what is sent.
pub fn scrub_secrets(text: &str, secrets: &[Option<&str>]) -> String {
    let mut values: Vec<String> = Vec::new();
    for secret in secrets.iter().flatten() {
        if secret.is_empty() {
            continue;
        }
        values.push((*secret).to_owned());
        if let Some(credential) = credential_after_scheme(secret)
            && credential != *secret
        {
            values.push(credential);
        }
    }
    // Longest first, exactly like the TypeScript's sort: a shorter secret inside a longer one does
    // not leave part of the longer one visible.
    values.sort_by_key(|value| std::cmp::Reverse(utf16_len(value)));
    let mut out = text.to_owned();
    for value in values {
        if utf16_len(&value) >= 4 {
            out = out.replace(&value, "[redacted]");
        }
    }
    for (pattern, replacement) in scrub_patterns() {
        out = replace_matches(pattern, &out, |captures| replacement(captures));
    }
    out
}

/// `(\w+\s+(\S.*))`: the credential of an Authorization value ("Bearer abc" → "abc").
fn credential_after_scheme(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let word_end = trimmed
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    if word_end == 0 || word_end == trimmed.len() {
        return None;
    }
    let rest = &trimmed[word_end..];
    let spaces = rest.chars().take_while(|c| js_space(*c)).count();
    if spaces == 0 {
        return None;
    }
    let after = &rest[rest
        .char_indices()
        .nth(spaces)
        .map(|(index, _)| index)
        .unwrap_or(rest.len())..];
    (!after.is_empty()).then(|| after.to_owned())
}

/// JavaScript's `\s` (it also holds U+FEFF, which Rust's `char::is_whitespace` does not).
fn js_space(value: char) -> bool {
    matches!(
        value,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// The `SCRUB` list, in the TypeScript's order. Each entry's closure builds the replacement from
/// its captures (the original's `$1`/`$2`).
type Scrubber = &'static (dyn Fn(&Captures<'_>) -> String + Sync);

fn scrub_patterns() -> &'static [(Regex, Scrubber)] {
    static PATTERNS: std::sync::OnceLock<Vec<(Regex, Scrubber)>> = std::sync::OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            // https://user:password@host
            (
                regex(r#"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@:"']+:[^\s/@"']+@"#),
                &|captures: &Captures<'_>| format!("{}[redacted]@", &captures[1]),
            ),
            // "access_token": "…" in a JSON answer.
            (
                regex(&format!(
                    r#"(?i)("{SECRET_FIELD}"\s*:\s*)"(?:[^"\\]|\\.)*""#
                )),
                &|captures: &Captures<'_>| format!("{}\"[redacted]\"", &captures[1]),
            ),
            // ?token=…, &sig=…, form fields.
            (
                regex(&format!(
                    r#"(?i)(^|[?&;\s"'])((?:{SECRET_PARAM})=)[^&#;\s"'<>]+"#
                )),
                &|captures: &Captures<'_>| format!("{}{}[redacted]", &captures[1], &captures[2]),
            ),
            // "X-Api-Key: 3f9a…" (a value long enough, with a digit, to be a credential rather
            // than a word). The TypeScript uses lookarounds; this checks the same conditions on the
            // captured value.
            (
                regex(&format!(
                    r#"(?i)(^|[\s{{,;])({SECRET_FIELD}\s*:\s*)([^\s"',;}}]{{12,}})"#
                )),
                &|captures: &Captures<'_>| {
                    let value = &captures[3];
                    let scheme = starts_with_scheme(value, "Bearer") || starts_with_scheme(value, "Basic");
                    if scheme || !value.bytes().any(|byte| byte.is_ascii_digit()) {
                        format!("{}{}{}", &captures[1], &captures[2], value)
                    } else {
                        format!("{}{}[redacted]", &captures[1], &captures[2])
                    }
                },
            ),
            // Bearer and Basic credentials.
            (
                regex(r"(?i)\b(Bearer|Basic)(\s+)[A-Za-z0-9._~+/=-]{8,}"),
                &|captures: &Captures<'_>| format!("{}{}[redacted]", &captures[1], &captures[2]),
            ),
            // Secret keys (sk_, rk_, whsec_).
            (
                regex(r"\b(sk|rk|whsec)_[A-Za-z0-9_]{8,}"),
                &|captures: &Captures<'_>| format!("{}_[redacted]", &captures[1]),
            ),
            // JWTs.
            (
                regex(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+"),
                &|_: &Captures<'_>| "[redacted]".to_owned(),
            ),
            // Google API keys, Slack, GitHub and AWS access keys.
            (
                regex(
                    r"\b(?:AIza[0-9A-Za-z_-]{30,}|xox[abposr]-[A-Za-z0-9-]{10,}|gh[pousr]_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16})\b",
                ),
                &|_: &Captures<'_>| "[redacted]".to_owned(),
            ),
        ]
    })
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|error| panic!("static scrub pattern {pattern:?}: {error}"))
}

fn replace_matches<F>(pattern: &Regex, text: &str, replace: F) -> String
where
    F: Fn(&Captures<'_>) -> String,
{
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for captures in pattern.captures_iter(text) {
        let Some(matched) = captures.get(0) else {
            continue;
        };
        out.push_str(&text[last..matched.start()]);
        out.push_str(&replace(&captures));
        last = matched.end();
    }
    out.push_str(&text[last..]);
    out
}

/// `\b(Bearer|Basic)\b` at the start of the value, case-insensitively.
fn starts_with_scheme(value: &str, scheme: &str) -> bool {
    if value.len() < scheme.len() || !value[..scheme.len()].eq_ignore_ascii_case(scheme) {
        return false;
    }
    !value[scheme.len()..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `String.prototype.length`.
pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// `String.prototype.slice(0, max)`: the first `max` UTF-16 code units. A surrogate pair that would
/// be split is dropped whole, which `String` requires; every other case is byte-identical to the
/// TypeScript's slice.
pub fn truncate_utf16(value: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in value.chars() {
        let width = c.len_utf16();
        if used + width > max {
            break;
        }
        out.push(c);
        used += width;
    }
    out
}

// ---- Delivery run ---------------------------------------------------------------------------

/// How one run selects and sends deliveries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryOptions {
    /// Due deliveries per batch (the TypeScript's `limit`, 50).
    pub limit: usize,
    /// Webhooks sent to at once (the TypeScript's `WEBHOOK_CONCURRENCY`, 8).
    pub concurrency: usize,
    /// `budgetMs` (20 s): a worker whose sends took this long claims no more; the run ends after
    /// the attempts in flight.
    pub budget_ms: i64,
}

/// `deliverDue`'s default `budgetMs`.
pub const DELIVERY_BUDGET_MS: i64 = 20_000;

impl Default for DeliveryOptions {
    fn default() -> Self {
        Self {
            limit: DELIVERY_LIMIT,
            concurrency: WEBHOOK_CONCURRENCY,
            budget_ms: DELIVERY_BUDGET_MS,
        }
    }
}

/// Why a delivery tick could not run.
#[derive(Debug, thiserror::Error)]
pub enum DeliveryTickError {
    #[error(transparent)]
    Connect(#[from] fr_db::ConnectError),
    #[error(transparent)]
    Query(#[from] fr_db::models::QueryError),
    #[error("the database URL is missing")]
    NoDatabase,
}

/// `deliverDue` with the TypeScript's defaults: batches of 50, 8 webhooks at once, the oldest
/// delivery of each webhook first. Returns how many deliveries were attempted (each one recorded,
/// delivered or not).
pub async fn deliver_due(
    client: &Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
) -> Result<usize, fr_db::models::QueryError> {
    deliver_due_with(client, transport, now, DeliveryOptions::default()).await
}

/// `deliverDue` with explicit options (tests use a smaller batch or parallelism).
///
/// One batch is every due delivery of every enabled webhook, grouped per webhook; another batch is
/// selected when the previous one was full and something was claimed. The loop ends when a batch is
/// short or every candidate was already claimed by another run. A database error while sending one
/// delivery stops that webhook's queue for this run (its claim stays and lapses) but never the other
/// webhooks, like the TypeScript's `broken` set.
pub async fn deliver_due_with(
    client: &Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    options: DeliveryOptions,
) -> Result<usize, fr_db::models::QueryError> {
    let limit = options.limit.max(1);
    let concurrency = options.concurrency.max(1);
    let mut sent = 0usize;
    // The longest time one worker spent sending: workers run side by side, so the run's elapsed
    // time is the busiest worker's, not the sum.
    let spent = Arc::new(std::sync::atomic::AtomicI64::new(0));
    loop {
        let due = due_deliveries(client, now, limit as i64).await?;
        // The TypeScript's `Map`: webhooks keep the order their first due delivery has in the query
        // (oldest first), with each webhook's deliveries in event order.
        let mut queues: VecDeque<WebhookQueue> = VecDeque::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        for delivery in &due {
            match positions.get(&delivery.webhook_id) {
                Some(&position) => queues[position].1.push(delivery.id.clone()),
                None => {
                    positions.insert(delivery.webhook_id.clone(), queues.len());
                    queues.push_back((delivery.webhook_id.clone(), vec![delivery.id.clone()]));
                }
            }
        }
        let queue: SharedQueues = Arc::new(Mutex::new(queues));
        let workers = concurrency.min(due_worker_count(&queue));
        let mut running = FuturesUnordered::new();
        for _ in 0..workers {
            running.push(run_queues(
                client,
                transport,
                now,
                Arc::clone(&queue),
                Arc::clone(&spent),
                options.budget_ms,
            ));
        }
        let mut claimed_any = false;
        while let Some(result) = running.next().await {
            sent += result.sent;
            claimed_any |= result.claimed_any;
        }
        let out_of_time = spent.load(std::sync::atomic::Ordering::SeqCst) >= options.budget_ms;
        if due.len() < limit || !claimed_any || out_of_time {
            return Ok(sent);
        }
    }
}

fn due_worker_count(queues: &SharedQueues) -> usize {
    queues
        .lock()
        .expect("the queue lock is never poisoned")
        .len()
}

/// One webhook's ordered deliveries for this run.
type WebhookQueue = (String, Vec<String>);

/// The queues the run's workers take from, shared because a worker that finishes one webhook takes
/// the next; a standard mutex is enough (it is never held across an `await`).
type SharedQueues = Arc<Mutex<VecDeque<WebhookQueue>>>;

/// What one worker did: how many attempts it recorded and whether it claimed anything.
struct WorkerRun {
    sent: usize,
    claimed_any: bool,
}

/// One worker takes webhook queues until there are none left. A queue is one webhook's deliveries,
/// sent in order; a delivery another run already holds ends that webhook's queue for this run.
async fn run_queues(
    client: &Client,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
    queues: SharedQueues,
    spent: Arc<std::sync::atomic::AtomicI64>,
    budget_ms: i64,
) -> WorkerRun {
    let mut sent = 0;
    let mut claimed_any = false;
    let mut elapsed = spent.load(std::sync::atomic::Ordering::SeqCst);
    loop {
        let next = {
            queues
                .lock()
                .expect("the queue lock is never poisoned")
                .pop_front()
        };
        let Some((_, deliveries)) = next else {
            break;
        };
        for delivery_id in deliveries {
            // A run out of time finishes the attempts in flight and claims no more.
            if elapsed >= budget_ms {
                return WorkerRun { sent, claimed_any };
            }
            let lease = now + chrono::Duration::minutes(DELIVERY_LEASE_MINUTES);
            match claim_delivery(client, &delivery_id, now, lease).await {
                Ok(true) => {
                    claimed_any = true;
                    match attempt(client, transport, &delivery_id, now).await {
                        Ok(ms) => {
                            sent += 1;
                            elapsed += ms.max(0);
                            spent.fetch_max(elapsed, std::sync::atomic::Ordering::SeqCst);
                        }
                        // The claim stays and lapses: this delivery (and the rest of its webhook,
                        // whose result is now unknown) waits for a later run.
                        Err(error) => {
                            eprintln!("webhook delivery {delivery_id} failed: {error}");
                            break;
                        }
                    }
                }
                // Sent or being sent by another run, or the webhook is busy: the rest of its
                // deliveries wait for a later run so nothing overtakes the one in flight.
                Ok(false) => break,
                Err(error) => {
                    eprintln!("webhook delivery {delivery_id} could not be claimed: {error}");
                    break;
                }
            }
        }
    }
    WorkerRun { sent, claimed_any }
}

/// `attempt`: one send of one claimed delivery, then its record. Only HTTP 200 counts as delivered;
/// a failed attempt is `pending` while a retry is left and `failed` after the schedule is spent.
async fn attempt(
    client: &Client,
    transport: &dyn HttpTransport,
    delivery_id: &str,
    now: DateTime<Utc>,
) -> Result<i64, fr_db::models::QueryError> {
    let Some(target) = attempt_target(client, delivery_id).await? else {
        // Deleted between the claim and the send: nothing to do, the claim goes with the row.
        return Ok(0);
    };
    let body = compact_jsonb_text(&target.payload);
    let signature = signature_header(&target.signing_secret, &body, now);
    let request = request_for(&target, &body, &signature);

    let (status, error, response_body, ms) = match transport.send(request).await {
        Ok(answer) => {
            let status = answer.status;
            let error = (status != 200).then(|| format!("HTTP {status}"));
            (Some(i32::from(status)), error, Some(answer.body), answer.ms)
        }
        Err(failure) => (None, Some(failure.message), None, failure.ms),
    };
    let ms = i32::try_from(ms.clamp(0, i64::from(i32::MAX))).unwrap_or(i32::MAX);
    // Errors are shown to every role in the delivery log and answers to Admins and Developers:
    // neither may carry the webhook's credentials.
    let secrets = [
        target.authorization_header.as_deref(),
        Some(target.signing_secret.as_str()),
    ];
    let error =
        error.map(|error| truncate_utf16(&scrub_secrets(&error, &secrets), ERROR_LOG_CHARS));
    let response_body = response_body
        .map(|body| scrub_secrets(&truncate_utf16(&body, RESPONSE_LOG_CHARS), &secrets));

    let attempts = target.attempts + 1;
    let ok = status == Some(200);
    let retry_in = usize::try_from(attempts - 1)
        .ok()
        .and_then(|index| RETRY_MINUTES.get(index))
        .copied();
    let status_text = if ok {
        "delivered"
    } else if retry_in.is_none() {
        "failed"
    } else {
        "pending"
    };
    let next_attempt_at = match (ok, retry_in) {
        (true, _) | (false, None) => now,
        (false, Some(minutes)) => now + chrono::Duration::minutes(minutes),
    };
    let entry = json!({
        "at": now.timestamp_millis(),
        "status": status,
        "ms": ms,
        "error": error,
        "response_body": response_body,
        "signature": signature,
    });
    let attempt_log = append_attempt(&target.attempt_log, entry);

    record_attempt(
        client,
        &AttemptRecord {
            delivery_id: &target.delivery_id,
            webhook_id: &target.webhook_id,
            attempts,
            response_status: status,
            response_ms: ms,
            last_error: error.as_deref(),
            attempt_log: &attempt_log,
            status: status_text,
            next_attempt_at,
            delivered: ok,
        },
    )
    .await?;
    Ok(i64::from(ms))
}

/// The request one attempt sends: the same headers `webhookRequest` shows in the dashboard (the
/// Authorization value in full on the wire) and the exact body.
fn request_for(target: &AttemptTarget, body: &str, signature: &str) -> HttpRequest {
    let mut headers = vec![
        ("content-type".to_owned(), "application/json".to_owned()),
        (
            "user-agent".to_owned(),
            "FullRevenue-Webhooks/1.0".to_owned(),
        ),
    ];
    if let Some(authorization) = target
        .authorization_header
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        headers.push(("authorization".to_owned(), authorization.to_owned()));
    }
    headers.push((
        "X-RevenueCat-Webhook-Signature".to_owned(),
        signature.to_owned(),
    ));
    HttpRequest {
        method: "POST".to_owned(),
        url: target.url.clone(),
        headers,
        body: body.to_owned(),
    }
}

/// `[...(log ?? []), entry].slice(-ATTEMPT_LOG_MAX)`.
fn append_attempt(log: &Value, entry: Value) -> Value {
    let mut entries = match log {
        Value::Array(entries) => entries.clone(),
        _ => Vec::new(),
    };
    entries.push(entry);
    let keep_from = entries.len().saturating_sub(ATTEMPT_LOG_MAX);
    Value::Array(entries.split_off(keep_from))
}

// ---- Entry points for the scheduler ---------------------------------------------------------

/// The delivery half of the periodic tick: open one client for `database_url` (the D1 binding on
/// Workers), send every due delivery, close it. The Worker cron and the self-hosted Node
/// interval call this; the rest of the TypeScript tick is a later block.
pub async fn run_delivery_tick(
    database_url: Option<&str>,
    transport: &dyn HttpTransport,
    now: DateTime<Utc>,
) -> Result<usize, DeliveryTickError> {
    let database_url = database_url.ok_or(DeliveryTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let sent = deliver_due(&client, transport, now).await?;
    drop(client);
    Ok(sent)
}

/// The retention half of the periodic tick (`pruneAttemptLogs`): remove attempt details older than
/// 30 days. The TypeScript runs it from the cron only; returns how many deliveries changed.
pub async fn run_delivery_prune_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
) -> Result<u64, DeliveryTickError> {
    let database_url = database_url.ok_or(DeliveryTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let changed = fr_db::webhook_delivery::prune_attempt_logs(&client, now).await?;
    drop(client);
    Ok(changed)
}

/// The scheduled data-export tick shares this crate's public surface with the delivery tick: the
/// Worker cron and the self-hosted interval call both. (The module lives under `v2`, which is
/// crate-private; this module is the public seam the adapters already import.)
pub use crate::v2::data_exports::{DataExportOptions, DataExportTickReport, run_data_export_tick};

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(millis).expect("valid timestamp")
    }

    #[test]
    fn signature_is_the_typescript_header() {
        // Precomputed from `hmac.new(b"whsec_alpha_secret", b"1788264000." + body, sha256)`.
        let body = "{\"api_version\":\"1.0\",\"event\":{\"id\":\"evt_01\"}}";
        let now = at(1_788_264_000_000);
        assert_eq!(
            signature_header("whsec_alpha_secret", body, now),
            "t=1788264000,v1=a913ae4901f6c26e9d9f40c049ae811037347d410df60a9e2c10bee78a0d173b"
        );
        // Floors to the second, like `Math.floor(now.getTime() / 1000)`.
        assert!(signature_header("s", "{}", at(1_788_264_000_999)).starts_with("t=1788264000,"));
        assert!(verify_signature(
            "whsec_alpha_secret",
            body,
            "t=1788264000,v1=a913ae4901f6c26e9d9f40c049ae811037347d410df60a9e2c10bee78a0d173b",
            300,
            now
        ));
        assert!(!verify_signature(
            "whsec_alpha_secret",
            body,
            "t=1788264000,v1=0000000000000000000000000000000000000000000000000000000000000000",
            300,
            now
        ));
        assert!(!verify_signature(
            "whsec_alpha_secret",
            body,
            "t=1788264000,v1=a913ae4901f6c26e9d9f40c049ae811037347d410df60a9e2c10bee78a0d173b",
            300,
            at(1_788_264_000_000 + 301_000)
        ));
        assert!(!verify_signature("s", "{}", "nope", 300, now));
    }

    #[test]
    fn scrubbing_matches_the_typescript_cases() {
        let secret = "whsec_alpha_secret";
        let authorization = "Bearer supersecret-token-123";
        let leak = format!(
            "error: got {authorization} and sk_live_abcdefghijkl {secret}, bare \
             supersecret-token-123 {{\"access_token\":\"tok-9f8e7d6c5b\"}} \
             https://hooks.example.com/rc?token=qs-secret-1 {}",
            "x".repeat(200)
        );
        let scrubbed = scrub_secrets(&leak, &[Some(authorization), Some(secret)]);
        assert!(scrubbed.contains("got [redacted] and"), "{scrubbed}");
        assert!(scrubbed.contains("sk_[redacted]"), "{scrubbed}");
        assert!(scrubbed.contains("bare [redacted]"), "{scrubbed}");
        assert!(
            scrubbed.contains("{\"access_token\":\"[redacted]\"}"),
            "{scrubbed}"
        );
        assert!(scrubbed.contains("?token=[redacted]"), "{scrubbed}");
        assert!(!scrubbed.contains("supersecret"), "{scrubbed}");
        assert!(!scrubbed.contains(secret), "{scrubbed}");
        assert!(!scrubbed.contains("tok-9f8e7d6c5b"), "{scrubbed}");
        assert!(!scrubbed.contains("qs-secret-1"), "{scrubbed}");

        assert_eq!(
            scrub_secrets("x Bearer abcdefghijkl", &[]),
            "x Bearer [redacted]"
        );
        assert_eq!(
            scrub_secrets("Authorization: Bearer abcdefghijkl", &[]),
            "Authorization: Bearer [redacted]"
        );
        // A header-like value without a digit stays readable.
        assert_eq!(
            scrub_secrets("X-Api-Key: shortwordvalue", &[]),
            "X-Api-Key: shortwordvalue"
        );
        assert_eq!(
            scrub_secrets("X-Api-Key: 3f9a8b7c6d5e4f3a", &[]),
            "X-Api-Key: [redacted]"
        );
        // URL credentials and JWTs.
        assert_eq!(
            scrub_secrets("https://user:hunter2@example.com/x", &[]),
            "https://[redacted]@example.com/x"
        );
        assert_eq!(
            scrub_secrets("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJl", &[]),
            "[redacted]"
        );
        // A secret shorter than four characters is left alone, like the TypeScript.
        assert_eq!(scrub_secrets("abc and abc", &[Some("abc")]), "abc and abc");
    }

    #[test]
    fn response_caps_count_utf16_code_units() {
        assert_eq!(truncate_utf16("abcdef", 4), "abcd");
        assert_eq!(truncate_utf16("a😀b", 2), "a");
        assert_eq!(truncate_utf16("a😀b", 3), "a😀");
        assert_eq!(truncate_utf16("😀😀", 3), "😀");
        assert_eq!(utf16_len("a😀"), 3);
    }

    #[test]
    fn the_attempt_log_keeps_the_newest_ten() {
        let mut log = Value::Array(Vec::new());
        for index in 0..12 {
            log = append_attempt(&log, json!({ "at": index }));
        }
        let entries = log.as_array().expect("array");
        assert_eq!(entries.len(), ATTEMPT_LOG_MAX);
        assert_eq!(entries[0]["at"], json!(2));
        assert_eq!(entries[9]["at"], json!(11));
        // A non-array stored value is treated as an empty log.
        assert_eq!(
            append_attempt(&Value::Null, json!({"at": 1})),
            json!([{"at": 1}])
        );
    }

    #[test]
    fn requests_carry_the_typescript_headers_and_body() {
        let target = AttemptTarget {
            delivery_id: "d1".to_owned(),
            webhook_id: "w1".to_owned(),
            attempts: 0,
            attempt_log: json!([]),
            url: "https://example.com/hook".to_owned(),
            authorization_header: Some("Bearer abc123".to_owned()),
            signing_secret: "whsec_x".to_owned(),
            payload: "{}".to_owned(),
        };
        let request = request_for(&target, "{\"a\":1}", "t=1,v1=abc");
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://example.com/hook");
        assert_eq!(
            request.headers,
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                (
                    "user-agent".to_owned(),
                    "FullRevenue-Webhooks/1.0".to_owned()
                ),
                ("authorization".to_owned(), "Bearer abc123".to_owned()),
                (
                    "X-RevenueCat-Webhook-Signature".to_owned(),
                    "t=1,v1=abc".to_owned()
                ),
            ]
        );
        // An empty Authorization is no header, like `if (row.h.authorizationHeader)`.
        let empty = AttemptTarget {
            authorization_header: Some(String::new()),
            ..target
        };
        assert_eq!(request_for(&empty, "{}", "t=1,v1=abc").headers.len(), 3);
    }
}
