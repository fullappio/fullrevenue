//! Rows behind FullRevenue Cloud billing (`prd/cloud-billing/PRD.md`).
//!
//! Sources, ported literally:
//! - `apps/server/src/services/billing/meter.ts` (`accountOf`, `accountUsage`, `meterMonth`);
//! - `apps/server/src/services/billing/webhook.ts` (`syncCustomer`'s writes, `accountFor`,
//!   `upsertInvoice`, `claim`);
//! - `apps/server/src/routes/billing.ts` (the invoices and owned projects of the Billing page).
//!
//! Every function takes a [`Client`]: the handler owns the connection and drops it before answering.
//! Self-hosted servers never reach these rows (the routes answer 404 first).

use crate::db::Row;
use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One `billing_accounts` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillingAccountRow {
    pub user_id: String,
    pub plan: String,
    pub status: String,
    pub stripe_customer_id: Option<String>,
    pub stripe_subscription_id: Option<String>,
    pub current_period_end: Option<DateTime<Utc>>,
    pub cancel_at: Option<DateTime<Utc>>,
    pub standard_started_at: Option<DateTime<Utc>>,
    pub live_at: Option<DateTime<Utc>>,
    pub grace_ends_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const ACCOUNT_COLUMNS: &str = "user_id, plan, status, stripe_customer_id, stripe_subscription_id, \
     current_period_end, cancel_at, standard_started_at, live_at, grace_ends_at, updated_at, \
     created_at";

fn account_from_row(row: &Row) -> BillingAccountRow {
    BillingAccountRow {
        user_id: row.get("user_id"),
        plan: row.get("plan"),
        status: row.get("status"),
        stripe_customer_id: row.get("stripe_customer_id"),
        stripe_subscription_id: row.get("stripe_subscription_id"),
        current_period_end: row.get("current_period_end"),
        cancel_at: row.get("cancel_at"),
        standard_started_at: row.get("standard_started_at"),
        live_at: row.get("live_at"),
        grace_ends_at: row.get("grace_ends_at"),
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    }
}

/// `accountOf`: the account's billing row, or `None` (no plan, no customer, not live).
pub async fn account(
    client: &Client,
    user_id: &str,
) -> Result<Option<BillingAccountRow>, QueryError> {
    let sql = format!("select {ACCOUNT_COLUMNS} from billing_accounts where user_id = $1 limit 1");
    let row = client.query_opt(&sql, &[&user_id]).await?;
    Ok(row.as_ref().map(account_from_row))
}

/// `accountFor(db, customer)`: the account a Stripe customer belongs to.
pub async fn account_by_customer(
    client: &Client,
    customer: &str,
) -> Result<Option<BillingAccountRow>, QueryError> {
    let sql = format!(
        "select {ACCOUNT_COLUMNS} from billing_accounts where stripe_customer_id = $1 limit 1"
    );
    let row = client.query_opt(&sql, &[&customer]).await?;
    Ok(row.as_ref().map(account_from_row))
}

/// `billingAccounts` insert in Checkout: the customer id on the account, created when missing.
pub async fn set_customer(
    client: &Client,
    user_id: &str,
    customer: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into billing_accounts (user_id, stripe_customer_id, created_at, updated_at) \
             values ($1, $2, $3, $3) \
             on conflict (user_id) do update set stripe_customer_id = $2, updated_at = $3",
            &[&user_id, &customer, &now],
        )
        .await?;
    Ok(())
}

/// `syncCustomer`'s write: the plan, status, subscription, period end and end date, plus the same
/// plan on the user row. Only a real change touches the rows (`changed` in the webhook service).
#[derive(Debug, Clone)]
pub struct AccountState<'a> {
    pub plan: &'a str,
    pub status: &'a str,
    pub stripe_customer_id: &'a str,
    pub stripe_subscription_id: &'a str,
    pub current_period_end: Option<DateTime<Utc>>,
    pub cancel_at: Option<DateTime<Utc>>,
    /// `standard_started_at` is set once, when the account first starts Pro.
    pub start_pro: bool,
}

/// Writes a subscription's state from Stripe and copies the plan to the user row.
pub async fn sync_account(
    client: &Client,
    user_id: &str,
    state: &AccountState<'_>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update billing_accounts set plan = $2, status = $3, stripe_customer_id = $4, \
             stripe_subscription_id = $5, current_period_end = $6, cancel_at = $7, \
             standard_started_at = case when $8 and standard_started_at is null then $9 \
             else standard_started_at end, updated_at = $9 where user_id = $1",
            &[
                &user_id,
                &state.plan,
                &state.status,
                &state.stripe_customer_id,
                &state.stripe_subscription_id,
                &state.current_period_end,
                &state.cancel_at,
                &state.start_pro,
                &now,
            ],
        )
        .await?;
    client
        .execute(
            "update users set plan = $2 where id = $1",
            &[&user_id, &state.plan],
        )
        .await?;
    Ok(())
}

/// `syncCustomer` when Stripe no longer has the customer: no plan, canceled, the customer id kept.
pub async fn clear_plan(
    client: &Client,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update billing_accounts set plan = 'none', status = 'canceled', cancel_at = null, \
             updated_at = $2 where user_id = $1",
            &[&user_id, &now],
        )
        .await?;
    client
        .execute("update users set plan = 'none' where id = $1", &[&user_id])
        .await?;
    Ok(())
}

/// `billingAccounts` insert by `syncCustomer` when the customer is not known yet (Checkout).
pub async fn link_customer(
    client: &Client,
    user_id: &str,
    customer: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    set_customer(client, user_id, customer, now).await
}

/// One `billing_invoices` row as the Billing page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillingInvoiceRow {
    pub id: String,
    pub number: Option<String>,
    pub status: String,
    pub amount_due: i32,
    pub amount_paid: i32,
    pub currency: String,
    pub period_start: Option<DateTime<Utc>>,
    pub period_end: Option<DateTime<Utc>>,
    pub hosted_invoice_url: Option<String>,
    pub invoice_pdf: Option<String>,
    pub created_at: DateTime<Utc>,
}

const INVOICE_COLUMNS: &str = "id, number, status, amount_due, amount_paid, currency, \
     period_start, period_end, hosted_invoice_url, invoice_pdf, created_at";

fn invoice_from_row(row: &Row) -> BillingInvoiceRow {
    BillingInvoiceRow {
        id: row.get("id"),
        number: row.get("number"),
        status: row.get("status"),
        amount_due: row.get("amount_due"),
        amount_paid: row.get("amount_paid"),
        currency: row.get("currency"),
        period_start: row.get("period_start"),
        period_end: row.get("period_end"),
        hosted_invoice_url: row.get("hosted_invoice_url"),
        invoice_pdf: row.get("invoice_pdf"),
        created_at: row.get("created_at"),
    }
}

/// `db.select().from(billingInvoices)…orderBy(desc(createdAt)).limit(24)`.
pub async fn invoices(
    client: &Client,
    user_id: &str,
    limit: i64,
) -> Result<Vec<BillingInvoiceRow>, QueryError> {
    let sql = format!(
        "select {INVOICE_COLUMNS} from billing_invoices where user_id = $1 \
         order by created_at desc limit $2"
    );
    let rows = client.query(&sql, &[&user_id, &limit]).await?;
    Ok(rows.iter().map(invoice_from_row).collect())
}

/// One invoice as Stripe has it, inserted or updated by id (`upsertInvoice`).
#[derive(Debug, Clone)]
pub struct NewInvoice<'a> {
    pub id: &'a str,
    pub user_id: &'a str,
    pub number: Option<&'a str>,
    pub status: &'a str,
    pub amount_due: i32,
    pub amount_paid: i32,
    pub currency: &'a str,
    pub period_start: Option<DateTime<Utc>>,
    pub period_end: Option<DateTime<Utc>>,
    pub hosted_invoice_url: Option<&'a str>,
    pub invoice_pdf: Option<&'a str>,
    pub created_at: DateTime<Utc>,
}

/// `upsertInvoice`'s insert/update by invoice id.
pub async fn upsert_invoice(
    client: &Client,
    invoice: &NewInvoice<'_>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into billing_invoices (id, user_id, number, status, amount_due, amount_paid, \
             currency, period_start, period_end, hosted_invoice_url, invoice_pdf, created_at, \
             updated_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             on conflict (id) do update set user_id = $2, number = $3, status = $4, \
             amount_due = $5, amount_paid = $6, currency = $7, period_start = $8, \
             period_end = $9, hosted_invoice_url = $10, invoice_pdf = $11, updated_at = $13",
            &[
                &invoice.id,
                &invoice.user_id,
                &invoice.number,
                &invoice.status,
                &invoice.amount_due,
                &invoice.amount_paid,
                &invoice.currency,
                &invoice.period_start,
                &invoice.period_end,
                &invoice.hosted_invoice_url,
                &invoice.invoice_pdf,
                &invoice.created_at,
                &now,
            ],
        )
        .await?;
    Ok(())
}

/// One `billing_usage` row: a project's tracked revenue in one month (UTC `YYYY-MM`).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRow {
    pub project_id: String,
    pub month: String,
    pub owner_user_id: Option<String>,
    pub project_name: Option<String>,
    pub tracked_revenue_usd: f64,
    pub transactions: i32,
    pub computed_at: DateTime<Utc>,
}

const USAGE_COLUMNS: &str = "project_id, month, owner_user_id, project_name, tracked_revenue_usd, transactions, computed_at";

fn usage_from_row(row: &Row) -> UsageRow {
    UsageRow {
        project_id: row.get("project_id"),
        month: row.get("month"),
        owner_user_id: row.get("owner_user_id"),
        project_name: row.get("project_name"),
        tracked_revenue_usd: row.get("tracked_revenue_usd"),
        transactions: row.get("transactions"),
        computed_at: row.get("computed_at"),
    }
}

/// `accountUsage`: the account's rows for one month (sorted in the route, like `meter.ts`).
pub async fn account_usage(
    client: &Client,
    user_id: &str,
    month: &str,
) -> Result<Vec<UsageRow>, QueryError> {
    let sql = format!(
        "select {USAGE_COLUMNS} from billing_usage where owner_user_id = $1 and month = $2"
    );
    let rows = client.query(&sql, &[&user_id, &month]).await?;
    Ok(rows.iter().map(usage_from_row).collect())
}

/// `meterMonth`: recomputes every project's tracked revenue for a month (production money, refunds
/// not subtracted, imported and moved-in history left out). Returns how many projects it wrote.
pub async fn meter_month(
    client: &Client,
    month: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    // `round(numeric, 2)` is Postgres-only for a `double precision` sum: SQLite rounds a REAL
    // directly, and its `round` returns a REAL.
    let tracked = "round(coalesce(sum(t.revenue_usd) filter (where t.id is not null), 0), 2)";
    let written = client
        .execute(
            &format!(
                "insert into billing_usage (project_id, month, owner_user_id, project_name, \
                 tracked_revenue_usd, transactions, computed_at) \
                 select p.id, $1, p.owner_user_id, p.name, \
                 {tracked}, \
                 count(t.id)::int, $4 \
                 from projects p join transactions t on t.project_id = p.id \
                 and t.purchased_at >= $2 and t.purchased_at < $3 and t.is_sandbox = false \
                 and t.revenue_usd > 0 and t.source is null \
                 and t.kind in ('purchase', 'renewal', 'one_time') \
                 and (p.moved_in_at is null or t.created_at >= p.moved_in_at) \
                 group by p.id, p.name, p.owner_user_id \
                 on conflict (project_id, month) do update set owner_user_id = excluded.owner_user_id, \
                 project_name = excluded.project_name, \
                 tracked_revenue_usd = excluded.tracked_revenue_usd, \
                 transactions = excluded.transactions, computed_at = excluded.computed_at"
            ),
            &[&month, &start, &end, &now],
        )
        .await?;
    Ok(written)
}

/// The last bill reported to Stripe's meter for one account and month (`billing_meter_reports`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeterReportRow {
    pub cents: i32,
    pub identifier: String,
}

/// The account's meter report for a month, when one was sent.
pub async fn meter_report(
    client: &Client,
    user_id: &str,
    month: &str,
) -> Result<Option<MeterReportRow>, QueryError> {
    let row = client
        .query_opt(
            "select cents, identifier from billing_meter_reports \
             where user_id = $1 and month = $2 limit 1",
            &[&user_id, &month],
        )
        .await?;
    Ok(row.map(|row| MeterReportRow {
        cents: row.get("cents"),
        identifier: row.get("identifier"),
    }))
}

/// Records the bill that went to the meter, so an equal bill is not reported twice.
pub async fn save_meter_report(
    client: &Client,
    user_id: &str,
    month: &str,
    cents: i32,
    identifier: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into billing_meter_reports (user_id, month, cents, identifier, reported_at) \
             values ($1, $2, $3, $4, $5) \
             on conflict (user_id, month) do update set cents = $3, identifier = $4, \
             reported_at = $5",
            &[&user_id, &month, &cents, &identifier, &now],
        )
        .await?;
    Ok(())
}

/// The projects the account owns (the Billing page shows them at $0 until they earn).
pub async fn owned_projects(
    client: &Client,
    user_id: &str,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select id, name from projects where owner_user_id = $1",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("name")))
        .collect())
}

/// `claim`: a system gate won once (`billing_notices`' primary key). True when this call inserted it.
pub async fn claim(
    client: &Client,
    user_id: &str,
    key: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let inserted = client
        .execute(
            "insert into billing_notices (user_id, key, sent_at) values ($1, $2, $3) \
             on conflict do nothing",
            &[&user_id, &key, &now],
        )
        .await?;
    Ok(inserted > 0)
}

/// Whether a notice was already sent (`billing_notices` has the key).
pub async fn notice_sent(client: &Client, user_id: &str, key: &str) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from billing_notices where user_id = $1 and key = $2 limit 1",
            &[&user_id, &key],
        )
        .await?;
    Ok(row.is_some())
}

/// Accounts a reconcile pass reads: a Stripe customer, not Enterprise, and unsettled (a live status
/// or changed in the last seven days), oldest user id first.
pub async fn reconcile_candidates(
    client: &Client,
    since: DateTime<Utc>,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select user_id, stripe_customer_id from billing_accounts \
             where stripe_customer_id is not null and plan <> 'enterprise' \
             and (status in ('active', 'past_due', 'unpaid', 'incomplete', 'paused') \
             or updated_at >= $1) order by user_id",
            &[&since],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            (
                row.get::<_, String>("user_id"),
                row.get::<_, Option<String>>("stripe_customer_id")
                    .unwrap_or_default(),
            )
        })
        .collect())
}

// ---- The go-live gate (`services/billing/gate.ts`) --------------------------------------------

/// One account a live notice may go to (`liveNotices`): no plan yet, live, with a grace end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveNoticeAccount {
    pub user_id: String,
    pub plan: String,
    pub status: String,
    pub live_at: Option<DateTime<Utc>>,
    pub grace_ends_at: Option<DateTime<Utc>>,
    pub email: String,
}

/// `liveNotices`' select: accounts without a plan that are live (`none` and the old `free`).
pub async fn live_notice_accounts(client: &Client) -> Result<Vec<LiveNoticeAccount>, QueryError> {
    let rows = client
        .query(
            "select a.user_id, a.plan, a.status, a.live_at, a.grace_ends_at, u.email \
             from billing_accounts a inner join users u on u.id = a.user_id \
             where a.plan in ('none', 'free') and a.live_at is not null \
             and a.grace_ends_at is not null",
            &[],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| LiveNoticeAccount {
            user_id: row.get("user_id"),
            plan: row.get("plan"),
            status: row.get("status"),
            live_at: row.get("live_at"),
            grace_ends_at: row.get("grace_ends_at"),
            email: row.get("email"),
        })
        .collect())
}

/// The project's owner and billing account, for the gate (`projectGate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOwnerAccount {
    pub owner_id: String,
    pub name: Option<String>,
    pub email: String,
    /// `None` when the owner has no `billing_accounts` row.
    pub plan: Option<String>,
    pub live_at: Option<DateTime<Utc>>,
    pub grace_ends_at: Option<DateTime<Utc>>,
}

/// `projectGate`'s read: the owner's name and email and their account, or `None` for a project
/// without an owner.
pub async fn project_owner_account(
    client: &Client,
    project_id: &str,
) -> Result<Option<ProjectOwnerAccount>, QueryError> {
    let row = client
        .query_opt(
            "select p.owner_user_id as owner_id, u.name, u.email, b.plan, b.live_at, \
             b.grace_ends_at \
             from projects p \
             left join users u on u.id = p.owner_user_id \
             left join billing_accounts b on b.user_id = p.owner_user_id \
             where p.id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let owner_id: Option<String> = row.get("owner_id");
    let Some(owner_id) = owner_id else {
        return Ok(None);
    };
    Ok(Some(ProjectOwnerAccount {
        owner_id,
        name: row.get("name"),
        email: row.get::<_, Option<String>>("email").unwrap_or_default(),
        plan: row.get("plan"),
        live_at: row.get("live_at"),
        grace_ends_at: row.get("grace_ends_at"),
    }))
}

/// `markLive`: owners of a project with a live sale and no `live_at` yet are marked live now, with
/// `grace_days` (or `existing_grace_days` when the first sale came before the gate shipped).
/// Returns the accounts marked.
pub async fn mark_live(
    client: &Client,
    now: DateTime<Utc>,
    gate_shipped: DateTime<Utc>,
    grace_days: i32,
    existing_grace_days: i32,
) -> Result<Vec<String>, QueryError> {
    // The owner's first live sale, one row per owner. Postgres uses `cross join lateral` over the
    // projects of the owner; SQLite has no lateral join, so the same "first sale of the owner" is a
    // correlated scalar subquery aggregated with `min` under the same `group by`. The ISO text
    // timestamps compare and sort as strings, and `min` of them is the earliest.
    let sql = "with owners as ( \
           select p.owner_user_id as owner, \
             min((select min(t.created_at) from transactions t where t.project_id = p.id \
               and t.created_at >= coalesce(p.moved_in_at, '0001-01-01T00:00:00.000Z') \
               and t.source is null and not t.is_sandbox and t.revenue_usd > 0 \
               and t.kind in ('purchase', 'renewal', 'one_time'))) as first \
           from projects p \
           where p.owner_user_id is not null \
           and not exists (select 1 from billing_accounts b where b.user_id = p.owner_user_id \
             and b.live_at is not null) \
           group by p.owner_user_id \
         ) \
         insert into billing_accounts (user_id, live_at, grace_ends_at, created_at, updated_at) \
         select owner, $1, strftime('%Y-%m-%dT%H:%M:%fZ', $1, '+' || \
         (case when first < $2 then $4 else $3 end) || ' days'), \
         $1, $1 from owners where true \
         on conflict (user_id) do update set live_at = excluded.live_at, \
         grace_ends_at = excluded.grace_ends_at \
         where billing_accounts.live_at is null \
         returning user_id";
    let rows = client
        .query(
            sql,
            &[&now, &gate_shipped, &grace_days, &existing_grace_days],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("user_id")).collect())
}

/// What `holdAndRelease` change counts: held, released and expired deliveries together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeldReport {
    pub held: u64,
    pub released: u64,
    pub expired: u64,
}

const HELD_ERROR: &str = "Held: the project owner has no plan. Start Pro to send it.";
const EXPIRED_ERROR: &str = "Held for 30 days while the account had no plan, then dropped.";

/// Accounts paused now, as a subquery: no plan, live, past their days. "standard" is Pro's old id.
pub(crate) const PAUSED_OWNERS: &str = "select b.user_id from billing_accounts b \
     where b.plan not in ('pro', 'standard', 'enterprise') and b.grace_ends_at is not null \
     and b.grace_ends_at <= $1";

/// `pausedProject`: a project whose owner's account has no plan and is past its grace days. A
/// project without an owner is never paused. Self-hosted databases have no `billing_accounts` rows,
/// so this is false there without needing an edition.
pub async fn project_paused(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let sql = format!(
        "select 1 from projects p where p.id = $2 and p.owner_user_id in ({PAUSED_OWNERS}) limit 1"
    );
    let row = client.query_opt(&sql, &[&now, &project_id]).await?;
    Ok(row.is_some())
}

/// `holdAndRelease`: holds production deliveries of paused projects; with `release`, also sends
/// held ones whose project is no longer paused and fails held ones older than `hold_days`.
pub async fn hold_and_release(
    client: &Client,
    now: DateTime<Utc>,
    hold_days: i32,
    release: bool,
) -> Result<HeldReport, QueryError> {
    let oldest = now - chrono::Duration::days(i64::from(hold_days));
    let paused = format!("({PAUSED_OWNERS})");
    let mut report = HeldReport::default();
    if release {
        let expired_webhooks = client
            .execute(
                &format!(
                    "update webhook_deliveries set status = 'failed', last_error = '{EXPIRED_ERROR}' \
                     where status = 'held' and created_at < $1"
                ),
                &[&oldest],
            )
            .await?;
        let expired_integrations = client
            .execute(
                &format!(
                    "update integration_deliveries set status = 'failed', \
                     last_error = '{EXPIRED_ERROR}' where status = 'held' and created_at < $1"
                ),
                &[&oldest],
            )
            .await?;
        report.expired = expired_webhooks + expired_integrations;
        let released_webhooks = client
            .execute(
                &format!(
                    "update webhook_deliveries as d set status = 'pending', \
                     next_attempt_at = d.created_at, last_error = null \
                     from webhooks w join projects p on p.id = w.project_id \
                     where d.status = 'held' and d.webhook_id = w.id \
                     and (p.owner_user_id is null or p.owner_user_id not in {paused})"
                ),
                &[&now],
            )
            .await?;
        let released_integrations = client
            .execute(
                &format!(
                    "update integration_deliveries as d set status = 'pending', \
                     next_attempt_at = d.created_at, last_error = null \
                     from integrations i join projects p on p.id = i.project_id \
                     where d.status = 'held' and d.integration_id = i.id \
                     and (p.owner_user_id is null or p.owner_user_id not in {paused})"
                ),
                &[&now],
            )
            .await?;
        report.released = released_webhooks + released_integrations;
    }
    let held_webhooks = client
        .execute(
            &format!(
                "update webhook_deliveries as d set status = 'held', last_error = '{HELD_ERROR}' \
                 from webhooks w, projects p, events e \
                 where d.status = 'pending' and d.webhook_id = w.id and p.id = w.project_id \
                 and e.id = d.event_id and e.environment = 'production' and e.type <> 'TEST' \
                 and p.owner_user_id in {paused}"
            ),
            &[&now],
        )
        .await?;
    let held_integrations = client
        .execute(
            &format!(
                "update integration_deliveries as d set status = 'held', last_error = '{HELD_ERROR}' \
                 from integrations i, projects p, events e \
                 where d.status = 'pending' and d.integration_id = i.id and p.id = i.project_id \
                 and e.id = d.event_id and e.environment = 'production' and e.type <> 'TEST' \
                 and p.owner_user_id in {paused}"
            ),
            &[&now],
        )
        .await?;
    report.held = held_webhooks + held_integrations;
    Ok(report)
}

// ---- The meter tick's reads -------------------------------------------------------------------

/// The accounts with usage in a month (`selectDistinct({ id: U.ownerUserId })`).
pub async fn usage_owners(client: &Client, month: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select distinct owner_user_id from billing_usage \
             where month = $1 and owner_user_id is not null order by owner_user_id",
            &[&month],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("owner_user_id")).collect())
}

/// When the month's usage was last computed (`max(computed_at)`), for the once-an-hour limit.
pub async fn last_usage_computed_at(
    client: &Client,
    month: &str,
) -> Result<Option<DateTime<Utc>>, QueryError> {
    let row = client
        .query_one(
            "select max(computed_at) as at from billing_usage where month = $1",
            &[&month],
        )
        .await?;
    Ok(row.get("at"))
}

/// Drops an account's notices older than `before` (the hourly reconcile's seven-day prune).
pub async fn expire_notices(
    client: &Client,
    user_id: &str,
    before: DateTime<Utc>,
) -> Result<u64, QueryError> {
    let deleted = client
        .execute(
            "delete from billing_notices where user_id = $1 and sent_at < $2",
            &[&user_id, &before],
        )
        .await?;
    Ok(deleted)
}
