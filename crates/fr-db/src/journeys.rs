//! The onboarding emails' queries (`journey_sends`, the candidates and each account's facts).
//!
//! Source: `apps/server/src/services/journeys.ts` (`runJourneys`' candidate query, `loadFacts`,
//! `contextFor`'s two reads and `sendStep`'s claim). The facts query is the TypeScript's one
//! statement spelled for SQLite: `interval '2 days'` is a `julianday` difference,
//! `json_build_object` is `json_object`, `json_object_agg` is `json_group_object` and
//! `->> 'enabled' = 'true'` is `json_extract(…) = 1`. The rules that read the facts are in
//! `fr-api`'s `journeys` module.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

/// One candidate of a pass.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub email: String,
    pub created_at: DateTime<Utc>,
}

/// `runJourneys`' candidates: anyone who may get product email and was not emailed since `gap`,
/// plus accounts created since `recent` (the welcome and the verification reminder ignore the
/// cap), newest first.
pub async fn candidates(
    client: &Client,
    recent: DateTime<Utc>,
    gap: DateTime<Utc>,
) -> Result<Vec<Candidate>, QueryError> {
    let rows = client
        .query(
            "select u.id, u.email, u.created_at from users u \
             where (u.product_emails or (u.email_verified_at is null and u.created_at >= $1)) \
               and (u.created_at >= $1 or not exists (select 1 from journey_sends js \
                 where js.user_id = u.id and js.sent_at >= $2)) \
             order by u.created_at desc",
            &[&recent, &gap],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| Candidate {
            id: row.get("id"),
            email: row.get("email"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// One account's facts as stored (`loadFacts`' row); `fr-api` turns it into the rules' `Facts`.
#[derive(Debug, Clone, PartialEq)]
pub struct FactsRow {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub email_verified_at: Option<DateTime<Utc>>,
    pub time_zone: Option<String>,
    pub journey_path: Option<String>,
    pub referral_code: Option<String>,
    pub product_emails: bool,
    pub owned: i64,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub first_app_at: Option<DateTime<Utc>>,
    pub test_purchase_at: Option<DateTime<Utc>>,
    pub sdk_first_at: Option<DateTime<Utc>>,
    pub sdk_last_at: Option<DateTime<Utc>>,
    /// `{platform, os, version}` of the first SDK seen.
    pub sdk: Option<Value>,
    pub store_connected: bool,
    pub live_at: Option<DateTime<Utc>>,
    pub last_sale_at: Option<DateTime<Utc>>,
    /// `{product, amount, currency, country, existing}` of the first live sale.
    pub first_sale: Option<Value>,
    pub rc_import_at: Option<DateTime<Utc>>,
    pub sdk_customers: i64,
    pub customers: i64,
    pub paywall_published_at: Option<DateTime<Utc>>,
    pub experiment_started_at: Option<DateTime<Utc>>,
    pub teammates: i64,
    pub recovery_on: bool,
    pub assistant_connected: bool,
    pub ba_plan: Option<String>,
    pub ba_status: Option<String>,
    pub ba_updated_at: Option<DateTime<Utc>>,
    pub ba_started: Option<DateTime<Utc>>,
    pub ba_sub: Option<String>,
    pub last_notification_at: Option<DateTime<Utc>>,
    pub referral_joined_at: Option<DateTime<Utc>>,
    pub tracked: f64,
    pub alert_at: Option<DateTime<Utc>>,
    /// `{project_id, project_name, inviter}` of the first project the account is a member of.
    pub member_of: Option<Value>,
    /// `{step: sent_at}`.
    pub sent: Option<Value>,
}

fn flag(row: &Row, name: &str) -> bool {
    row.get::<_, Option<i64>>(name).unwrap_or(0) != 0
}

fn json_column(row: &Row, name: &str) -> Option<Value> {
    match row.get::<_, Option<Value>>(name)? {
        Value::String(text) => serde_json::from_str(&text).ok(),
        Value::Null => None,
        value => Some(value),
    }
}

fn facts_from_row(row: &Row) -> FactsRow {
    FactsRow {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        created_at: row.get("created_at"),
        email_verified_at: row.get("email_verified_at"),
        time_zone: row.get("time_zone"),
        journey_path: row.get("journey_path"),
        referral_code: row.get("referral_code"),
        product_emails: flag(row, "product_emails"),
        owned: row.get::<_, Option<i64>>("owned").unwrap_or(0),
        project_id: row.get("project_id"),
        project_name: row.get("project_name"),
        first_app_at: row.get("first_app_at"),
        test_purchase_at: row.get("test_purchase_at"),
        sdk_first_at: row.get("sdk_first_at"),
        sdk_last_at: row.get("sdk_last_at"),
        sdk: json_column(row, "sdk"),
        store_connected: flag(row, "store_connected"),
        live_at: row.get("live_at"),
        last_sale_at: row.get("last_sale_at"),
        first_sale: json_column(row, "first_sale"),
        rc_import_at: row.get("rc_import_at"),
        sdk_customers: row.get::<_, Option<i64>>("sdk_customers").unwrap_or(0),
        customers: row.get::<_, Option<i64>>("customers").unwrap_or(0),
        paywall_published_at: row.get("paywall_published_at"),
        experiment_started_at: row.get("experiment_started_at"),
        teammates: row.get::<_, Option<i64>>("teammates").unwrap_or(0),
        recovery_on: flag(row, "recovery_on"),
        assistant_connected: flag(row, "assistant_connected"),
        ba_plan: row.get("ba_plan"),
        ba_status: row.get("ba_status"),
        ba_updated_at: row.get("ba_updated_at"),
        ba_started: row.get("ba_started"),
        ba_sub: row.get("ba_sub"),
        last_notification_at: row.get("last_notification_at"),
        referral_joined_at: row.get("referral_joined_at"),
        tracked: row.get::<_, Option<f64>>("tracked").unwrap_or(0.0),
        alert_at: row.get("alert_at"),
        member_of: json_column(row, "member_of"),
        sent: json_column(row, "sent"),
    }
}

/// A live sale: paid, production, recorded by FullRevenue (not an import) within 2 days of the
/// purchase, so a restored old receipt is not a sale.
const LIVE_SALE: &str = "t.source is null and not t.is_sandbox and t.revenue_usd > 0 \
     and t.kind in ('purchase','renewal','one_time') \
     and julianday(t.created_at) - julianday(t.purchased_at) < 2";

/// `loadFacts`: the facts of a set of users in one statement. `month` is `YYYY-MM` (this
/// month's tracked revenue).
pub async fn load_facts(
    client: &Client,
    user_ids: &[String],
    month: &str,
) -> Result<Vec<FactsRow>, QueryError> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let switcher = "(u.journey_path = 'revenuecat' or exists (select 1 from owned o \
         where o.uid = u.id and o.rc_import_at is not null)) \
         and not exists (select 1 from journey_sends js where js.user_id = u.id and js.step = 'cutover')";
    let sql = format!(
        "with owned as (select p.id, p.name, p.owner_user_id as uid, p.rc_import_at, \
                p.recovery_settings, p.created_at from projects p where p.owner_user_id = any($1)), \
         pm as (select o.id, o.uid, \
           (select t.created_at from transactions t where t.project_id = o.id and t.is_sandbox \
              order by t.created_at asc limit 1) as test_at, \
           (select t.id from transactions t where t.project_id = o.id and {LIVE_SALE} \
              order by t.created_at asc limit 1) as first_tx, \
           (select t.created_at from transactions t where t.project_id = o.id and {LIVE_SALE} \
              order by t.created_at desc limit 1) as last_at \
           from owned o), \
         firsts as (select pm.uid, t.project_id, t.customer_id, t.created_at, t.kind, \
             t.product_identifier, t.price_amount, t.price_currency, t.country_code \
           from pm join transactions t on t.id = pm.first_tx) \
         select u.id, u.email, u.name, u.created_at, u.email_verified_at, u.time_zone, \
           u.journey_path, u.referral_code, u.product_emails, \
           (select count(*) from owned o where o.uid = u.id) as owned, \
           (select o.id from owned o where o.uid = u.id order by exists (select 1 from sdk_versions s \
              where s.project_id = o.id) desc, o.created_at asc limit 1) as project_id, \
           (select o.name from owned o where o.uid = u.id order by exists (select 1 from sdk_versions s \
              where s.project_id = o.id) desc, o.created_at asc limit 1) as project_name, \
           (select min(a.created_at) from apps a join owned o on o.id = a.project_id \
              where o.uid = u.id) as first_app_at, \
           (select min(pm.test_at) from pm where pm.uid = u.id) as test_purchase_at, \
           (select min(s.first_seen_at) from sdk_versions s join owned o on o.id = s.project_id \
              where o.uid = u.id) as sdk_first_at, \
           (select max(s.last_seen_at) from sdk_versions s join owned o on o.id = s.project_id \
              where o.uid = u.id) as sdk_last_at, \
           (select json_object('platform', s.platform_flavor, 'os', s.platform, 'version', s.sdk_version) \
              from sdk_versions s join owned o on o.id = s.project_id where o.uid = u.id \
              order by s.first_seen_at asc limit 1) as sdk, \
           (select exists (select 1 from apps a join owned o on o.id = a.project_id where o.uid = u.id and ( \
              (a.type in ('app_store','mac_app_store','play_store','amazon') \
                and (a.secrets is not null or a.credentials_status = 'ok')) \
              or a.last_notification_at is not null \
              or exists (select 1 from stripe_connections sc where sc.app_id = a.id \
                and sc.status = 'connected')))) as store_connected, \
           (select min(f.created_at) from firsts f where f.uid = u.id) as live_at, \
           (select max(pm.last_at) from pm where pm.uid = u.id) as last_sale_at, \
           (select json_object('product', f.product_identifier, 'amount', f.price_amount, \
               'currency', f.price_currency, 'country', f.country_code, \
               'existing', f.kind = 'renewal' and not exists (select 1 from transactions t2 \
                 where t2.project_id = f.project_id and t2.customer_id = f.customer_id \
                 and t2.created_at < f.created_at)) \
              from firsts f where f.uid = u.id order by f.created_at asc limit 1) as first_sale, \
           (select min(o.rc_import_at) from owned o where o.uid = u.id) as rc_import_at, \
           case when {switcher} \
             then (select count(*) from (select 1 from customers c join owned o on o.id = c.project_id \
               where o.uid = u.id and c.last_seen_sdk_version is not null limit 25) x) \
             else 0 end as sdk_customers, \
           case when {switcher} \
             then (select count(*) from (select 1 from customers c join owned o on o.id = c.project_id \
               where o.uid = u.id limit 250) x) \
             else 0 end as customers, \
           (select min(pw.published_at) from paywalls pw join owned o on o.id = pw.project_id \
              where o.uid = u.id) as paywall_published_at, \
           (select min(e.started_at) from experiments e join owned o on o.id = e.project_id \
              where o.uid = u.id) as experiment_started_at, \
           (select count(*) from memberships m join owned o on o.id = m.project_id \
              where o.uid = u.id and m.user_id <> u.id) \
             + (select count(*) from invites i join owned o on o.id = i.project_id \
              where o.uid = u.id and i.revoked_at is null) as teammates, \
           (select exists (select 1 from owned o where o.uid = u.id \
              and json_extract(o.recovery_settings, '$.enabled') = 1)) as recovery_on, \
           (select exists (select 1 from api_keys k where k.created_by_user_id = u.id \
              and k.oauth_client_id is not null)) as assistant_connected, \
           ba.plan as ba_plan, ba.status as ba_status, ba.updated_at as ba_updated_at, \
           ba.standard_started_at as ba_started, ba.stripe_subscription_id as ba_sub, \
           (select max(a.last_notification_at) from apps a join owned o on o.id = a.project_id \
              where o.uid = u.id) as last_notification_at, \
           (select max(r.created_at) from users r where u.referral_code is not null \
              and r.referred_by = u.referral_code) as referral_joined_at, \
           (select coalesce(sum(bu.tracked_revenue_usd), 0) from billing_usage bu \
              where bu.owner_user_id = u.id and bu.month = $2) as tracked, \
           (select max(coalesce(al.last_notified_at, al.opened_at)) from alerts al \
              join owned o on o.id = al.project_id where o.uid = u.id) as alert_at, \
           (select json_object('project_id', p.id, 'project_name', p.name, 'inviter', iu.name) \
              from memberships m join projects p on p.id = m.project_id \
              left join invites i on i.project_id = p.id and i.accepted_by = u.id \
              left join users iu on iu.id = i.invited_by \
              where m.user_id = u.id order by p.created_at asc limit 1) as member_of, \
           (select json_group_object(js.step, js.sent_at) from journey_sends js \
              where js.user_id = u.id) as sent \
         from users u left join billing_accounts ba on ba.user_id = u.id \
         where u.id = any($1)"
    );
    let ids: Vec<String> = user_ids.to_vec();
    let rows = client.query(&sql, &[&ids, &month]).await?;
    Ok(rows.iter().map(facts_from_row).collect())
}

/// `sendStep`'s claim: false when another pass already sent this step.
pub async fn claim_send(
    client: &Client,
    user_id: &str,
    step: &str,
    token_hash: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "insert into journey_sends (user_id, step, token_hash, sent_at) values ($1, $2, $3, $4) \
             on conflict do nothing returning step",
            &[&user_id, &step, &token_hash, &now],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// A send that failed gives its claim back, so a later pass tries again.
pub async fn release_send(
    client: &Client,
    user_id: &str,
    step: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from journey_sends where user_id = $1 and step = $2 and sent_at = $3",
            &[&user_id, &step, &now],
        )
        .await?;
    Ok(())
}

/// The cutover's last 7 days of production revenue across the projects the user owns.
pub async fn revenue_since(
    client: &Client,
    user_id: &str,
    since: DateTime<Utc>,
) -> Result<f64, QueryError> {
    let row = client
        .query_one(
            "select coalesce(sum(t.revenue_usd), 0) as s from transactions t \
             join projects p on p.id = t.project_id \
             where p.owner_user_id = $1 and not t.is_sandbox and t.revenue_usd > 0 \
               and t.kind in ('purchase','renewal','one_time') and t.purchased_at >= $2",
            &[&user_id, &since],
        )
        .await?;
    Ok(row.get::<_, Option<f64>>("s").unwrap_or(0.0))
}

/// The side-by-side email's customers imported into the projects the user owns.
pub async fn imported_customers(client: &Client, user_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from customers c join projects p on p.id = c.project_id \
             where p.owner_user_id = $1 and p.rc_import_at is not null",
            &[&user_id],
        )
        .await?;
    Ok(row.get::<_, i64>("n"))
}
