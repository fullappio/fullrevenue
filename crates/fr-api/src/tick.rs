//! The periodic maintenance jobs of the TypeScript tick (`services/tick.ts`) that are not deliveries,
//! exports, billing or moves (those have their own entry points): one entry, [`run_maintenance_tick`],
//! which the Worker's minute cron and the self-hosted binary's minute interval both call.
//!
//! Order and guards follow the TypeScript. Every job is fenced: an error is recorded in the report
//! (and logged by the adapter) and never stops the next job.
//!
//! | Job | TypeScript | Cadence |
//! |---|---|---|
//! | EXPIRATION events | `recordDueExpirations` | every run, 500 at most |
//! | Google Play voided purchases | `scanDueVoidedPurchases` | per app, once a day |
//! | Refund Control answers | `retryDueConsumption` | every run, 20 at most |
//! | Apple forward retries | `retryAppleForwards` (#167) | every run (Worker cron only), 20 at most |
//! | credentials re-check | `recheckDueCredentials` | failing apps hourly, others daily |
//! | store prices | `refreshDueStorePrices` | per app, once a day |
//! | alert emails | `runAlerts` | every run |
//! | win-back campaigns | `runDueCampaigns` | each campaign once a day at its hour |
//! | large projects' exact counts | `runCountJobs` | every run, within 15 s ([`crate::customer_counts`]) |
//! | payment recovery | `runPaymentRecovery` | every run |
//! | AdMob ad units | `refreshDueAdMob` | per connection, once a day |
//! | rejected notifications, rate limits, AI streams | `pruneRejected`, `pruneRateLimits`, `pruneStreams` | hourly, minute 7 |
//! | funnel visitors' IP and user agent | `purgeFunnelClientContext` | hourly, minute 7 |
//! | onboarding emails (Cloud, `FULLREVENUE_JOURNEYS=on`) | `runJourneys` | every 5 minutes ([`crate::journeys`]) |
//! | daily chart rollups | `runRollupJob` (`services/scheduled.ts`) | every run, within a budget ([`run_rollup_tick`]) |
//!
//! The adapters call [`run_store_tick`] before the delivery tick (so the EXPIRATION and refund events
//! it records go out in the same run, as in the TypeScript), [`run_maintenance_tick`] after it, and
//! [`run_rollup_tick`] last.

use std::sync::atomic::{AtomicI64, Ordering};

use chrono::{DateTime, Timelike, Utc};
use serde::Serialize;

use crate::AppState;
use crate::state::Edition;

mod credentials;
mod forwards;
mod pruning;
mod rollups;
mod store_prices;
mod voided;

pub use forwards::{FORWARD_RETRY_AFTER_MS, FORWARD_RETRY_FAILED, FORWARD_RETRY_WITHIN_MS};
pub use rollups::RollupRun;

/// The rollup job's default budget per run (`FULLREVENUE_CHART_ROLLUP_BUDGET_MS`, 20 s).
pub const ROLLUP_BUDGET_MS: i64 = 20_000;

/// Which optional jobs this run does.
#[derive(Debug, Clone, Copy, Default)]
pub struct MaintenanceOptions {
    /// Apple notification forwards that got no answer get one more try (#167). The TypeScript does
    /// it from the Worker's cron only: on Node the forward is never cancelled before its answer.
    pub forward_retries: bool,
}

/// What one run did; `errors` names the jobs that failed (each with its error).
#[derive(Debug, Clone, Default, Serialize)]
pub struct MaintenanceReport {
    pub expired: usize,
    pub voided: usize,
    pub consumption_answers: usize,
    pub forward_retries: usize,
    pub credentials_checked: usize,
    pub store_prices: usize,
    pub alerts_opened: usize,
    pub alerts_reminded: usize,
    pub alerts_resolved: usize,
    pub winback_sent: i64,
    pub count_pages: usize,
    pub journeys_sent: usize,
    pub recovery_sent: usize,
    pub recovery_failed: usize,
    pub recovery_closed: usize,
    pub admob_refreshed: usize,
    pub funnel_clients_purged: u64,
    pub pruned: u64,
    pub errors: Vec<String>,
}

impl MaintenanceReport {
    /// Nothing happened and nothing failed: the adapters log nothing.
    pub fn is_quiet(&self) -> bool {
        self.expired == 0
            && self.voided == 0
            && self.consumption_answers == 0
            && self.forward_retries == 0
            && self.credentials_checked == 0
            && self.store_prices == 0
            && self.alerts_opened == 0
            && self.alerts_reminded == 0
            && self.alerts_resolved == 0
            && self.winback_sent == 0
            && self.count_pages == 0
            && self.journeys_sent == 0
            && self.recovery_sent == 0
            && self.recovery_failed == 0
            && self.recovery_closed == 0
            && self.admob_refreshed == 0
            && self.funnel_clients_purged == 0
            && self.pruned == 0
            && self.errors.is_empty()
    }

    fn fail(&mut self, job: &str, error: impl std::fmt::Display) {
        self.errors.push(format!("{job}: {error}"));
    }
}

/// Why the maintenance tick could not run at all.
#[derive(Debug, thiserror::Error)]
pub enum MaintenanceError {
    #[error(transparent)]
    Connect(#[from] fr_db::ConnectError),
    #[error("the database URL is missing")]
    NoDatabase,
    #[error(transparent)]
    Query(#[from] fr_db::models::QueryError),
}

/// The hour (ms / 3,600,000) the hourly jobs last ran in this process, like the TypeScript's
/// module-level `lastFunnelPurgeHour` / `lastRejectedPruneHour`.
static LAST_PRUNE_HOUR: AtomicI64 = AtomicI64::new(-1);
static LAST_FUNNEL_PURGE_HOUR: AtomicI64 = AtomicI64::new(-1);

/// Whether an hourly job runs now: minute 7 of the hour, once per hour per process.
fn hourly_due(now: DateTime<Utc>, last: &AtomicI64) -> bool {
    let hour = now.timestamp_millis().div_euclid(3_600_000);
    now.minute() == 7 && last.swap(hour, Ordering::Relaxed) != hour
}

async fn connect(state: &AppState) -> Result<fr_db::Client, MaintenanceError> {
    let database_url = state.database_url().ok_or(MaintenanceError::NoDatabase)?;
    Ok(fr_db::connect(database_url).await?)
}

/// The jobs the TypeScript tick runs before it sends deliveries (EXPIRATION, voided purchases,
/// Refund Control answers, Apple forward retries), so the events they record go out in the same
/// run. The adapters call it, then the delivery tick, then [`run_maintenance_tick`].
pub async fn run_store_tick(
    state: &AppState,
    now: DateTime<Utc>,
    options: MaintenanceOptions,
) -> Result<MaintenanceReport, MaintenanceError> {
    let mut client = connect(state).await?;
    let mut report = MaintenanceReport::default();
    match crate::receipts::record_due_expirations(&client, now, None).await {
        Ok(expired) => report.expired = expired,
        Err(error) => report.fail("expirations", error),
    }
    match voided::scan_due_voided_purchases(state, &mut client, now).await {
        Ok(applied) => report.voided = applied,
        Err(error) => report.fail("voided purchases", error),
    }
    // Refund Control answers that failed for a passing reason, inside Apple's 12-hour window.
    match crate::refunds::retry_due_consumption(state, &client, now).await {
        Ok(sent) => report.consumption_answers = sent,
        Err(error) => report.fail("consumption answers", error),
    }
    if options.forward_retries {
        let strict = state.edition() == Edition::Cloud;
        match state.export_transport() {
            Some(transport) => {
                match forwards::retry_apple_forwards(&client, transport.as_ref(), now, strict, 20)
                    .await
                {
                    Ok(sent) => report.forward_retries = sent,
                    Err(error) => report.fail("forward retries", error),
                }
            }
            None => report.fail("forward retries", "no outbound transport"),
        }
    }
    Ok(report)
}

/// The jobs the TypeScript tick runs after deliveries, in its order (see the module table).
pub async fn run_maintenance_tick(
    state: &AppState,
    now: DateTime<Utc>,
    _options: MaintenanceOptions,
) -> Result<MaintenanceReport, MaintenanceError> {
    let mut client = connect(state).await?;
    let mut report = MaintenanceReport::default();
    match credentials::recheck_due_credentials(
        state,
        &client,
        now,
        credentials::CREDENTIALS_PER_RUN,
    )
    .await
    {
        Ok(checked) => report.credentials_checked = checked,
        Err(error) => report.fail("credentials re-check", error),
    }
    match store_prices::refresh_due_store_prices(
        state,
        &client,
        now,
        store_prices::PRICE_APPS_PER_RUN,
        store_prices::PRICE_BUDGET_MS,
    )
    .await
    {
        Ok(read) => report.store_prices = read,
        Err(error) => report.fail("store prices", error),
    }
    match crate::alerts::run_alerts(state, &client, now).await {
        Ok(run) => {
            report.alerts_opened = run.opened;
            report.alerts_reminded = run.reminded;
            report.alerts_resolved = run.resolved;
        }
        Err(error) => report.fail("alerts", error.message),
    }
    match crate::lifecycle::run_due_campaigns(state, &client, now).await {
        Ok(sent) => report.winback_sent = sent,
        Err(error) => report.fail("win-back campaigns", error.message),
    }
    // Exact counts of large projects' lists, previews and policies, within a time budget.
    match crate::customer_counts::run_count_jobs(
        &client,
        now,
        crate::customer_counts::COUNT_BUDGET_MS,
        crate::customer_counts::COUNT_PAGE_SIZE,
        &rollups::wall_ms,
    )
    .await
    {
        Ok(run) => report.count_pages = run.pages,
        Err(error) => report.fail("customer counts", error),
    }
    match crate::lifecycle::run_payment_recovery(
        state,
        &client,
        now,
        state.public_url(),
        None,
        crate::lifecycle::RECOVERY_SENDS_PER_TICK,
    )
    .await
    {
        Ok(run) => {
            report.recovery_sent = run.sent;
            report.recovery_failed = run.failed;
            report.recovery_closed = run.closed;
        }
        Err(error) => report.fail("payment recovery", error.message),
    }
    if hourly_due(now, &LAST_PRUNE_HOUR) {
        match pruning::prune(&client, now).await {
            Ok(pruned) => report.pruned = pruned,
            Err(error) => report.fail("pruning", error),
        }
    }
    match crate::ads::refresh_due_admob(state, &mut client, now, crate::ads::ADMOB_PER_RUN).await {
        Ok(refreshed) => report.admob_refreshed = refreshed,
        Err(error) => report.fail("AdMob refresh", error),
    }
    if hourly_due(now, &LAST_FUNNEL_PURGE_HOUR) {
        match pruning::purge_funnel_client_context(&client, now).await {
            Ok(purged) => report.funnel_clients_purged = purged,
            Err(error) => report.fail("funnel visitor purge", error),
        }
    }
    // Onboarding and growth emails to Cloud accounts, every 5 minutes.
    match crate::journeys::run_due_journeys(state, &client, now, &rollups::wall_ms).await {
        Ok(sent) => report.journeys_sent = sent,
        Err(error) => report.fail("journey emails", error),
    }
    Ok(report)
}

/// The daily chart rollups (`runRollupJob`, run last by `services/scheduled.ts`): builds within
/// `budget_ms` of wall-clock time; a long history continues on the next run. The adapters turn it
/// off with `FULLREVENUE_CHART_ROLLUPS=off` and set the budget with
/// `FULLREVENUE_CHART_ROLLUP_BUDGET_MS`.
pub async fn run_rollup_tick(
    state: &AppState,
    now: DateTime<Utc>,
    budget_ms: i64,
) -> Result<RollupRun, MaintenanceError> {
    let client = connect(state).await?;
    Ok(rollups::run_rollup_job(&client, now, budget_ms, None).await?)
}

/// The rollup settings from the environment: `None` when `FULLREVENUE_CHART_ROLLUPS=off`, else
/// the budget (`FULLREVENUE_CHART_ROLLUP_BUDGET_MS`, default [`ROLLUP_BUDGET_MS`]).
pub fn rollup_budget(lookup: &dyn Fn(&str) -> Option<String>) -> Option<i64> {
    if lookup("FULLREVENUE_CHART_ROLLUPS").is_some_and(|v| v.trim().eq_ignore_ascii_case("off")) {
        return None;
    }
    Some(
        lookup("FULLREVENUE_CHART_ROLLUP_BUDGET_MS")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .filter(|ms| *ms > 0)
            .unwrap_or(ROLLUP_BUDGET_MS),
    )
}

#[cfg(test)]
mod outreach_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod tests;
