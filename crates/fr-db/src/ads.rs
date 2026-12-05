//! SQL behind the Ads routes (`apps/server/src/routes/v2/ads.ts` and
//! `apps/server/src/services/ads/*`): the Overview aggregation, reward rules, the rewards ledger,
//! the AdMob connection's rows and the Apple Search Ads report.
//!
//! The JSON and the arithmetic live in `fr-api::ads`; this module returns rows. Every function
//! takes a [`Client`]; the handler owns the connection and drops it before answering.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

/// `AD_EVENT_TYPES` in `packages/core/src/ads/index.ts`.
pub const AD_EVENT_TYPES: [&str; 5] = [
    "rc_ads_ad_revenue",
    "rc_ads_ad_displayed",
    "rc_ads_ad_opened",
    "rc_ads_ad_loaded",
    "rc_ads_ad_failed_to_load",
];

/// `ANY_AD_EVENT`: every ad event the SDKs send, the rewarded-ad ones included.
pub const ANY_AD_EVENT: [&str; 9] = [
    "rc_ads_ad_revenue",
    "rc_ads_ad_displayed",
    "rc_ads_ad_opened",
    "rc_ads_ad_loaded",
    "rc_ads_ad_failed_to_load",
    "rc_ads_ad_reward_sdk_earned",
    "rc_ads_ad_reward_sdk_granted",
    "rc_ads_ad_reward_sdk_verified",
    "rc_ads_ad_reward_sdk_failed_to_verify",
];

/// One group of SDK ad events, as `groups()` aggregates them.
#[derive(Debug, Clone, PartialEq)]
pub struct AdEventGroupRow {
    pub day: String,
    pub kind: String,
    pub currency: Option<String>,
    pub network: Option<String>,
    pub format: Option<String>,
    pub placement: Option<String>,
    pub ad_unit_id: Option<String>,
    pub mediator: Option<String>,
    pub count: i64,
    pub micros: f64,
}

/// `groups()`: one row per day, type and dimension combination, one environment and app.
pub async fn event_groups(
    client: &Client,
    project_id: &str,
    sandbox: bool,
    app_id: Option<&str>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<AdEventGroupRow>, QueryError> {
    // `to_char(at time zone 'UTC', …)` is `strftime` over the ISO UTC text SQLite stores; the
    // TypeScript's `revenue_micros` guard exists because a bad cast raises on Postgres; SQLite's
    // CAST never raises and a malformed value contributes 0.
    let day = "strftime('%Y-%m-%d', occurred_at)";
    let json = |key: &str| format!("json_extract(payload, '$.{key}')");
    let revenue_micros = json("revenue_micros");
    let micros = format!("case when type = $6 then cast({revenue_micros} as real) else 0 end");
    let rows = client
        .query(
            &format!(
                "select {day} as day, type, \
                 {currency} as currency, {network} as network, \
                 {ad_format} as format, {placement} as placement, \
                 {ad_unit_id} as ad_unit_id, {mediator} as mediator, \
                 count(*)::int as n, \
                 coalesce(sum({micros}), 0) as micros \
                 from sdk_events where project_id = $1 and is_sandbox = $2 \
                 and type = any($3::text[]) and occurred_at >= $4 and occurred_at < $5 \
                 and ($7::text is null or app_id = $7) \
                 group by 1, 2, 3, 4, 5, 6, 7, 8",
                currency = json("currency"),
                network = json("network_name"),
                ad_format = json("ad_format"),
                placement = json("placement"),
                ad_unit_id = json("ad_unit_id"),
                mediator = json("mediator_name"),
            ),
            &[
                &project_id,
                &sandbox,
                &AD_EVENT_TYPES
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>(),
                &start,
                &end,
                &AD_EVENT_TYPES[0],
                &app_id,
            ],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| AdEventGroupRow {
            day: row.get("day"),
            kind: row.get("type"),
            currency: row.get("currency"),
            network: row.get("network"),
            format: row.get("format"),
            placement: row.get("placement"),
            ad_unit_id: row.get("ad_unit_id"),
            mediator: row.get("mediator"),
            count: i64::from(row.get::<_, i32>("n")),
            micros: row.get("micros"),
        })
        .collect())
}

/// Subscription revenue (`transactions.revenue_usd`) per UTC day, in `[from, to)`.
pub async fn subscription_revenue_by_day(
    client: &Client,
    project_id: &str,
    sandbox: bool,
    app_id: Option<&str>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<(String, f64)>, QueryError> {
    let day = "strftime('%Y-%m-%d', purchased_at)";
    let rows = client
        .query(
            &format!(
                "select {day} as day, \
                 coalesce(sum(revenue_usd), 0) as usd from transactions \
                 where project_id = $1 and is_sandbox = $2 and purchased_at >= $3 \
                 and purchased_at < $4 and ($5::text is null or app_id = $5) group by 1"
            ),
            &[&project_id, &sandbox, &from, &to, &app_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get("day"), row.get("usd")))
        .collect())
}

/// `count(distinct coalesce(customer_id, app_user_id))` over the ad events of a period.
pub async fn ad_customer_count(
    client: &Client,
    project_id: &str,
    sandbox: bool,
    app_id: Option<&str>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(distinct coalesce(customer_id, app_user_id))::int as n from sdk_events \
             where project_id = $1 and is_sandbox = $2 and type = any($3::text[]) \
             and occurred_at >= $4 and occurred_at < $5 and ($6::text is null or app_id = $6)",
            &[
                &project_id,
                &sandbox,
                &AD_EVENT_TYPES
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>(),
                &start,
                &end,
                &app_id,
            ],
        )
        .await?;
    Ok(i64::from(row.get::<_, i32>("n")))
}

/// Whether the app has ever sent an ad event (`has_ad_events`), whatever the environment.
pub async fn has_any_ad_event(client: &Client, project_id: &str) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from sdk_events where project_id = $1 and type = any($2::text[]) limit 1",
            &[
                &project_id,
                &ANY_AD_EVENT
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>(),
            ],
        )
        .await?;
    Ok(row.is_some())
}

/// One `ad_units` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdUnitRow {
    pub ad_unit_id: String,
    pub display_name: String,
    pub format: Option<String>,
    pub account_id: Option<String>,
    pub network_app_id: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// Every ad unit of the project (`select * from ad_units where project_id = $1`).
pub async fn ad_units(client: &Client, project_id: &str) -> Result<Vec<AdUnitRow>, QueryError> {
    let rows = client
        .query(
            "select ad_unit_id, display_name, format, account_id, network_app_id, updated_at \
             from ad_units where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| AdUnitRow {
            ad_unit_id: row.get("ad_unit_id"),
            display_name: row.get("display_name"),
            format: row.get("format"),
            account_id: row.get("account_id"),
            network_app_id: row.get("network_app_id"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

/// The AdMob ad units, in display-name order (the AdMob page's table).
pub async fn admob_ad_units(
    client: &Client,
    project_id: &str,
) -> Result<Vec<AdUnitRow>, QueryError> {
    let rows = client
        .query(
            "select ad_unit_id, display_name, format, account_id, network_app_id, updated_at \
             from ad_units where project_id = $1 and network = 'admob' order by display_name asc",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| AdUnitRow {
            ad_unit_id: row.get("ad_unit_id"),
            display_name: row.get("display_name"),
            format: row.get("format"),
            account_id: row.get("account_id"),
            network_app_id: row.get("network_app_id"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

/// One `integrations` row, as the AdMob and Apple Search Ads reads use it.
#[derive(Debug, Clone, PartialEq)]
pub struct IntegrationRow {
    pub id: String,
    pub settings: Value,
    pub secret_hints: Value,
}

pub async fn integration(
    client: &Client,
    project_id: &str,
    kind: &str,
) -> Result<Option<IntegrationRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, settings, secret_hints from integrations \
             where project_id = $1 and kind = $2 limit 1",
            &[&project_id, &kind],
        )
        .await?;
    Ok(row.map(|row| IntegrationRow {
        id: row.get("id"),
        settings: row.get("settings"),
        secret_hints: row.get("secret_hints"),
    }))
}

/// One `integrations` row with its sealed secrets, for the OAuth and sync paths.
#[derive(Debug, Clone, PartialEq)]
pub struct IntegrationState {
    pub id: String,
    pub settings: Value,
    /// `integrations.secrets`: the sealed map ([`fr_secrets`]), never sent to a client.
    pub secrets: Option<String>,
    pub secret_hints: Value,
}

pub async fn integration_state(
    client: &Client,
    project_id: &str,
    kind: &str,
) -> Result<Option<IntegrationState>, QueryError> {
    let row = client
        .query_opt(
            "select id, settings, secrets, secret_hints from integrations \
             where project_id = $1 and kind = $2 limit 1",
            &[&project_id, &kind],
        )
        .await?;
    Ok(row.map(|row| IntegrationState {
        id: row.get("id"),
        settings: row.get("settings"),
        secrets: row.get("secrets"),
        secret_hints: row.get("secret_hints"),
    }))
}

/// `refreshDueAdMob`'s select: projects whose enabled AdMob connection has a refresh token and
/// last loaded its ad units before `before_ms` (`settings.last_sync_at`, epoch ms).
pub async fn admob_due_projects(
    client: &Client,
    before_ms: i64,
    limit: i64,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select project_id from integrations where kind = 'admob' and enabled = true \
             and json_extract(secret_hints, '$.refresh_token') is not null \
             and coalesce(cast(json_extract(settings, '$.last_sync_at') as integer), 0) < $1 \
             order by id limit $2",
            &[&before_ms, &limit],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("project_id")).collect())
}

/// Inserts a connection row the first time a project starts an OAuth flow.
#[allow(clippy::too_many_arguments)]
pub async fn insert_integration(
    client: &Client,
    id: &str,
    project_id: &str,
    kind: &str,
    name: &str,
    settings: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, environment, settings, \
             created_at) values ($1, $2, $3, $4, true, 'both', $5, $6)",
            &[&id, &project_id, &kind, &name, settings, &now],
        )
        .await?;
    Ok(())
}

/// Writes the settings of a connection (`update(I).set({ settings })`).
pub async fn save_integration_settings(
    client: &Client,
    id: &str,
    settings: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update integrations set settings = $2, updated_at = $3 where id = $1",
            &[&id, &settings, &now],
        )
        .await?;
    Ok(())
}

/// Writes the settings, the sealed secrets and their hints at once (a connect's saved client, the
/// refresh token after Google's redirect).
pub async fn save_integration_secrets(
    client: &Client,
    id: &str,
    settings: &Value,
    secrets: Option<&str>,
    secret_hints: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update integrations set settings = $2, secrets = $3, secret_hints = $4, \
             updated_at = $5, enabled = true where id = $1",
            &[&id, &settings, &secrets, &secret_hints, &now],
        )
        .await?;
    Ok(())
}

/// Consumes a pending OAuth state atomically: removes `settings.pending` only when its stored hash is
/// the one this request names. `false` means another request got there first (or the state never was
/// this project's), which the caller answers as an invalid state.
pub async fn consume_integration_pending(
    client: &Client,
    id: &str,
    state_hash: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "update integrations set settings = settings - 'pending', updated_at = $3 \
             where id = $1 and settings->'pending'->>'state' = $2 returning id",
            &[&id, &state_hash, &now],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// Records one sync: the new settings, the error (or none) and the failure counter the dashboard
/// shows. `last_delivered_at` moves on success only.
pub async fn save_integration_sync(
    client: &Client,
    id: &str,
    settings: &Value,
    error: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let ok = error.is_none();
    client
        .execute(
            "update integrations set settings = $2, last_error = $3, \
             consecutive_failures = case when $4 then 0 else consecutive_failures + 1 end, \
             last_delivered_at = case when $4 then $5 else last_delivered_at end, \
             updated_at = $5 where id = $1",
            &[&id, &settings, &error, &ok, &now],
        )
        .await?;
    Ok(())
}

/// One ad unit of a sync (`AdMob adUnits.list`): the fields `ad_units` stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdUnitWrite {
    pub ad_unit_id: String,
    pub display_name: String,
    pub format: Option<String>,
    pub account_id: Option<String>,
    pub network_app_id: Option<String>,
}

/// Replaces the project's AdMob ad units: upserts each row and drops the ones the account no longer
/// lists (every one when the account lists none), like `syncAdMob`'s insert + `notInArray` delete.
///
/// The upserts and the delete are one [`Client::batch`]: atomic on SQLite/D1, which have no
/// interactive transaction.
pub async fn replace_admob_ad_units(
    client: &mut Client,
    project_id: &str,
    units: &[AdUnitWrite],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    use crate::db::{IntoValue, Statement};
    let mut statements: Vec<Statement> = units
        .iter()
        .map(|unit| {
            Statement::new(
                "insert into ad_units (project_id, network, ad_unit_id, account_id, \
                 network_app_id, display_name, format, updated_at) \
                 values ($1, 'admob', $2, $3, $4, $5, $6, $7) \
                 on conflict (project_id, network, ad_unit_id) do update set \
                 display_name = excluded.display_name, format = excluded.format, \
                 account_id = excluded.account_id, network_app_id = excluded.network_app_id, \
                 updated_at = excluded.updated_at",
                vec![
                    project_id.into_value(),
                    unit.ad_unit_id.as_str().into_value(),
                    unit.account_id.clone().into_value(),
                    unit.network_app_id.clone().into_value(),
                    unit.display_name.as_str().into_value(),
                    unit.format.clone().into_value(),
                    now.into_value(),
                ],
            )
        })
        .collect();
    let keep: Vec<String> = units.iter().map(|unit| unit.ad_unit_id.clone()).collect();
    statements.push(Statement::new(
        "delete from ad_units where project_id = $1 and network = 'admob' \
         and not (ad_unit_id = any($2::text[]))",
        // A text-array parameter: the dialect drops the `::text[]` cast and reads it as JSON.
        vec![project_id.into_value(), crate::db::Value::TextArray(keep)],
    ));
    client.batch(&statements).await?;
    Ok(())
}

/// `disconnectAdMob`: removes the loaded ad units and the connection row.
pub async fn disconnect_admob(client: &Client, project_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ad_units where project_id = $1 and network = 'admob'",
            &[&project_id],
        )
        .await?;
    client
        .execute(
            "delete from integrations where project_id = $1 and kind = 'admob'",
            &[&project_id],
        )
        .await?;
    Ok(())
}

/// One campaign of the Apple Search Ads report.
#[derive(Debug, Clone, PartialEq)]
pub struct AppleCampaignRow {
    pub campaign_id: String,
    pub customers: i64,
    pub paying_customers: i64,
    pub revenue: f64,
}

/// `appleAdsReport`: customers first seen in `[start, end)` with an Apple Search Ads campaign, and
/// their production revenue to date.
pub async fn apple_ads_report(
    client: &Client,
    project_id: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<AppleCampaignRow>, QueryError> {
    let rows = client
        .query(
            "select a.value as campaign_id, count(distinct c.id)::int as customers, \
             count(distinct t.customer_id) filter (where t.revenue_usd > 0)::int as paying, \
             coalesce(sum(t.revenue_usd), 0) as revenue \
             from customer_attributes a inner join customers c on c.id = a.customer_id \
             left join transactions t on t.customer_id = c.id and t.is_sandbox = false \
             where c.project_id = $1 and a.key = '$appleAdsCampaignId' \
             and c.first_seen >= $2 and c.first_seen < $3 group by a.value",
            &[&project_id, &start, &end],
        )
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            row.get::<_, Option<String>>("campaign_id")
                .filter(|id| !id.is_empty())
                .map(|campaign_id| AppleCampaignRow {
                    campaign_id,
                    customers: i64::from(row.get::<_, i32>("customers")),
                    paying_customers: i64::from(row.get::<_, i32>("paying")),
                    revenue: row.get("revenue"),
                })
        })
        .collect())
}

// ---- Reward rules -----------------------------------------------------------------------------

/// One `ad_reward_rules` row.
#[derive(Debug, Clone, PartialEq)]
pub struct RewardRuleRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub enabled: bool,
    pub position: i32,
    pub app_id: Option<String>,
    pub ad_unit_id: Option<String>,
    pub reward_item: Option<String>,
    pub kind: String,
    pub currency_code: Option<String>,
    pub amount: Option<i32>,
    pub multiplier: Option<f64>,
    pub entitlement_id: Option<String>,
    pub duration_minutes: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

const RULE_COLUMNS: &str = "id, project_id, name, enabled, position, app_id, ad_unit_id, \
     reward_item, kind, currency_code, amount, multiplier, entitlement_id, duration_minutes, \
     created_at, updated_at";

fn rule_row(row: &Row) -> RewardRuleRow {
    RewardRuleRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        position: row.get("position"),
        app_id: row.get("app_id"),
        ad_unit_id: row.get("ad_unit_id"),
        reward_item: row.get("reward_item"),
        kind: row.get("kind"),
        currency_code: row.get("currency_code"),
        amount: row.get("amount"),
        multiplier: row.get("multiplier"),
        entitlement_id: row.get("entitlement_id"),
        duration_minutes: row.get("duration_minutes"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

pub async fn reward_rules(
    client: &Client,
    project_id: &str,
) -> Result<Vec<RewardRuleRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {RULE_COLUMNS} from ad_reward_rules where project_id = $1 \
                 order by position asc, created_at asc"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(rule_row).collect())
}

pub async fn find_rule(
    client: &Client,
    project_id: &str,
    rule_id: &str,
) -> Result<Option<RewardRuleRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {RULE_COLUMNS} from ad_reward_rules \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &rule_id],
        )
        .await?;
    Ok(row.as_ref().map(rule_row))
}

/// The project's rule positions and count, for the 200-rule limit and the next position.
pub async fn rule_positions(client: &Client, project_id: &str) -> Result<Vec<i32>, QueryError> {
    let rows = client
        .query(
            "select position from ad_reward_rules where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("position")).collect())
}

/// `insert(R).values(...)`: every column of a new rule.
pub async fn insert_rule(
    client: &Client,
    project_id: &str,
    id: &str,
    position: i32,
    now: DateTime<Utc>,
    rule: &RewardRuleWrite,
) -> Result<RewardRuleRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into ad_reward_rules (id, project_id, name, enabled, position, app_id, \
                 ad_unit_id, reward_item, kind, currency_code, amount, multiplier, \
                 entitlement_id, duration_minutes, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
                 returning {RULE_COLUMNS}"
            ),
            &[
                &id,
                &project_id,
                &rule.name,
                &rule.enabled,
                &position,
                &rule.app_id,
                &rule.ad_unit_id,
                &rule.reward_item,
                &rule.kind,
                &rule.currency_code,
                &rule.amount,
                &rule.multiplier,
                &rule.entitlement_id,
                &rule.duration_minutes,
                &now,
            ],
        )
        .await?;
    Ok(rule_row(&row))
}

/// The fields a rule stores (`columns(b)`, `exclusive` applied by the caller).
#[derive(Debug, Clone, PartialEq)]
pub struct RewardRuleWrite {
    pub name: String,
    pub enabled: bool,
    pub app_id: Option<String>,
    pub ad_unit_id: Option<String>,
    pub reward_item: Option<String>,
    pub kind: String,
    pub currency_code: Option<String>,
    pub amount: Option<i32>,
    pub multiplier: Option<f64>,
    pub entitlement_id: Option<String>,
    pub duration_minutes: Option<i32>,
    /// Kept as the row's current position when updating.
    pub position: i32,
}

pub async fn update_rule(
    client: &Client,
    project_id: &str,
    id: &str,
    rule: &RewardRuleWrite,
    now: DateTime<Utc>,
) -> Result<Option<RewardRuleRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update ad_reward_rules set name = $3, enabled = $4, position = $5, app_id = $6, \
                 ad_unit_id = $7, reward_item = $8, kind = $9, currency_code = $10, amount = $11, \
                 multiplier = $12, entitlement_id = $13, duration_minutes = $14, updated_at = $15 \
                 where project_id = $1 and id = $2 returning {RULE_COLUMNS}"
            ),
            &[
                &project_id,
                &id,
                &rule.name,
                &rule.enabled,
                &rule.position,
                &rule.app_id,
                &rule.ad_unit_id,
                &rule.reward_item,
                &rule.kind,
                &rule.currency_code,
                &rule.amount,
                &rule.multiplier,
                &rule.entitlement_id,
                &rule.duration_minutes,
                &now,
            ],
        )
        .await?;
    Ok(row.as_ref().map(rule_row))
}

pub async fn delete_rule(
    client: &Client,
    project_id: &str,
    rule_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "delete from ad_reward_rules where project_id = $1 and id = $2 returning id",
            &[&project_id, &rule_id],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// Writes each rule's new position, then returns the list in position order.
pub async fn reorder_rules(
    client: &Client,
    project_id: &str,
    rule_ids: &[String],
    now: DateTime<Utc>,
) -> Result<Vec<RewardRuleRow>, QueryError> {
    for (index, id) in rule_ids.iter().enumerate() {
        client
            .execute(
                "update ad_reward_rules set position = $3, updated_at = $4 \
                 where project_id = $1 and id = $2",
                &[&project_id, id, &(index as i32), &now],
            )
            .await?;
    }
    let rows = client
        .query(
            &format!(
                "select {RULE_COLUMNS} from ad_reward_rules where project_id = $1 \
                 order by position asc"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(rule_row).collect())
}

/// Whether an app belongs to the project (`checkRule`'s `app_id`).
pub async fn app_in_project(
    client: &Client,
    project_id: &str,
    app_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from apps where project_id = $1 and id = $2 limit 1",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(row.is_some())
}

/// Whether an in-app currency exists in the project (`checkRule`'s `currency_code`).
pub async fn currency_in_project(
    client: &Client,
    project_id: &str,
    code: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from virtual_currencies where project_id = $1 and code = $2 limit 1",
            &[&project_id, &code],
        )
        .await?;
    Ok(row.is_some())
}

/// Whether an entitlement exists in the project (`checkRule`'s `entitlement_id`, a lookup key).
pub async fn entitlement_in_project(
    client: &Client,
    project_id: &str,
    lookup_key: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from entitlements where project_id = $1 and lookup_key = $2 limit 1",
            &[&project_id, &lookup_key],
        )
        .await?;
    Ok(row.is_some())
}

// ---- Reward verifications --------------------------------------------------------------------

/// One `ad_reward_verifications` row.
#[derive(Debug, Clone, PartialEq)]
pub struct VerificationRow {
    pub id: String,
    pub app_id: Option<String>,
    pub customer_id: Option<String>,
    pub app_user_id: String,
    pub client_transaction_id: String,
    pub network: String,
    pub network_transaction_id: String,
    pub ad_unit_id: Option<String>,
    pub impression_id: Option<String>,
    pub reward_item: Option<String>,
    pub reward_amount: Option<i32>,
    pub status: String,
    pub failure_reason: Option<String>,
    pub rule_id: Option<String>,
    pub rewards: Value,
    pub is_sandbox: bool,
    pub occurred_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const VERIFICATION_COLUMNS: &str = "id, app_id, customer_id, app_user_id, client_transaction_id, \
     network, network_transaction_id, ad_unit_id, impression_id, reward_item, reward_amount, \
     status, failure_reason, rule_id, rewards, is_sandbox, occurred_at, created_at";

fn verification_row(row: &Row) -> VerificationRow {
    VerificationRow {
        id: row.get("id"),
        app_id: row.get("app_id"),
        customer_id: row.get("customer_id"),
        app_user_id: row.get("app_user_id"),
        client_transaction_id: row.get("client_transaction_id"),
        network: row.get("network"),
        network_transaction_id: row.get("network_transaction_id"),
        ad_unit_id: row.get("ad_unit_id"),
        impression_id: row.get("impression_id"),
        reward_item: row.get("reward_item"),
        reward_amount: row.get("reward_amount"),
        status: row.get("status"),
        failure_reason: row.get("failure_reason"),
        rule_id: row.get("rule_id"),
        rewards: row.get("rewards"),
        is_sandbox: row.get("is_sandbox"),
        occurred_at: row.get("occurred_at"),
        created_at: row.get("created_at"),
    }
}

pub async fn find_verification(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<VerificationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {VERIFICATION_COLUMNS} from ad_reward_verifications \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(verification_row))
}

/// One page of the ledger: `status` already mapped (`pending` → `granting`), newest first, after
/// the `(created_at, id)` cursor.
pub async fn verification_page(
    client: &Client,
    project_id: &str,
    status: Option<&str>,
    app_user_id: Option<&str>,
    cursor: Option<(DateTime<Utc>, String)>,
    limit: usize,
) -> Result<Vec<VerificationRow>, QueryError> {
    let (cursor_at, cursor_id) = match &cursor {
        Some((at, id)) => (Some(*at), Some(id.clone())),
        None => (None, None),
    };
    let rows = client
        .query(
            &format!(
                "select {VERIFICATION_COLUMNS} from ad_reward_verifications \
                 where project_id = $1 and ($2::text is null or status = $2) \
                 and ($3::text is null or app_user_id = $3) \
                 and ($4::timestamptz is null or created_at < $4 \
                 or (created_at = $4 and id < $5)) \
                 order by created_at desc, id desc limit $6"
            ),
            &[
                &project_id,
                &status,
                &app_user_id,
                &cursor_at,
                &cursor_id,
                &(limit as i64 + 1),
            ],
        )
        .await?;
    Ok(rows.iter().map(verification_row).collect())
}

/// A verification to claim: `claim()`'s insert values.
#[derive(Debug, Clone, PartialEq)]
pub struct VerificationClaim {
    pub id: String,
    pub project_id: String,
    pub app_id: Option<String>,
    pub customer_id: Option<String>,
    pub app_user_id: String,
    pub client_transaction_id: String,
    pub network: String,
    pub network_transaction_id: String,
    pub ad_unit_id: Option<String>,
    pub impression_id: Option<String>,
    pub reward_item: Option<String>,
    pub reward_amount: Option<i32>,
    pub status: String,
    pub failure_reason: Option<String>,
    pub is_sandbox: bool,
    pub occurred_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// `insert(V).values(...).onConflictDoNothing().returning()`: `None` when another request claimed the
/// same network or client transaction a moment earlier.
pub async fn claim_verification(
    client: &Client,
    claim: &VerificationClaim,
) -> Result<Option<VerificationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "insert into ad_reward_verifications (id, project_id, app_id, customer_id, \
                 app_user_id, client_transaction_id, network, network_transaction_id, ad_unit_id, \
                 impression_id, reward_item, reward_amount, status, failure_reason, rewards, \
                 is_sandbox, occurred_at, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, '[]', \
                 $15, $16, $17) on conflict do nothing returning {VERIFICATION_COLUMNS}"
            ),
            &[
                &claim.id,
                &claim.project_id,
                &claim.app_id,
                &claim.customer_id,
                &claim.app_user_id,
                &claim.client_transaction_id,
                &claim.network,
                &claim.network_transaction_id,
                &claim.ad_unit_id,
                &claim.impression_id,
                &claim.reward_item,
                &claim.reward_amount,
                &claim.status,
                &claim.failure_reason,
                &claim.is_sandbox,
                &claim.occurred_at,
                &claim.created_at,
            ],
        )
        .await?;
    Ok(row.as_ref().map(verification_row))
}

/// The verification some network says it recorded (`recordReward`'s first lookup).
pub async fn verification_by_network_tx(
    client: &Client,
    network: &str,
    network_transaction_id: &str,
) -> Result<Option<VerificationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {VERIFICATION_COLUMNS} from ad_reward_verifications \
                 where network = $1 and network_transaction_id = $2 limit 1"
            ),
            &[&network, &network_transaction_id],
        )
        .await?;
    Ok(row.as_ref().map(verification_row))
}

/// The verification the SDK polls with (`pollReward`).
pub async fn verification_by_client_tx(
    client: &Client,
    project_id: &str,
    client_transaction_id: &str,
) -> Result<Option<VerificationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {VERIFICATION_COLUMNS} from ad_reward_verifications \
                 where project_id = $1 and client_transaction_id = $2 limit 1"
            ),
            &[&project_id, &client_transaction_id],
        )
        .await?;
    Ok(row.as_ref().map(verification_row))
}

/// Writes the outcome of a claimed verification (`update(V).set({ status, … })`).
#[allow(clippy::too_many_arguments)]
pub async fn finish_verification(
    client: &Client,
    id: &str,
    status: &str,
    failure_reason: Option<&str>,
    rule_id: Option<&str>,
    rewards: &Value,
    customer_id: Option<&str>,
) -> Result<Option<VerificationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update ad_reward_verifications set status = $2, failure_reason = $3, \
                 rule_id = $4, rewards = $5, customer_id = $6 where id = $1 \
                 returning {VERIFICATION_COLUMNS}"
            ),
            &[
                &id,
                &status,
                &failure_reason,
                &rule_id,
                &rewards,
                &customer_id,
            ],
        )
        .await?;
    Ok(row.as_ref().map(verification_row))
}

/// The ids of the project's AdMob ad units and of every ad unit a reward rule names, the two lists
/// `knownAdUnit` matches a callback's unit against.
pub async fn known_ad_unit_ids(
    client: &Client,
    project_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select ad_unit_id from ad_units where project_id = $1 and network = 'admob' \
             union all select ad_unit_id from ad_reward_rules \
             where project_id = $1 and ad_unit_id is not null",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("ad_unit_id")).collect())
}

// ---- Reward grants ---------------------------------------------------------------------------

/// One `virtual_currencies` row, as a grant reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyRow {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub state: String,
}

pub async fn virtual_currency(
    client: &Client,
    project_id: &str,
    code: &str,
) -> Result<Option<CurrencyRow>, QueryError> {
    let row = client
        .query_opt(
            "select code, name, description, state from virtual_currencies \
             where project_id = $1 and code = $2 limit 1",
            &[&project_id, &code],
        )
        .await?;
    Ok(row.map(|row| CurrencyRow {
        code: row.get("code"),
        name: row.get("name"),
        description: row.get("description"),
        state: row.get("state"),
    }))
}

/// `adjust`: one ledger row keyed by `source_key` (a second grant of the same key is a no-op), then
/// the balance moves by the same amount. Returns the ledger id, or `None` when it already existed.
#[allow(clippy::too_many_arguments)]
pub async fn adjust_currency(
    client: &Client,
    id: &str,
    project_id: &str,
    customer_id: &str,
    code: &str,
    amount: i64,
    source: &str,
    source_key: Option<&str>,
    reference: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let inserted = client
        .query_opt(
            "insert into virtual_currency_transactions (id, project_id, customer_id, code, \
             amount, source, source_key, reference, created_at) \
             values ($1, $2, $3, $4, $5::bigint, $6, $7, $8, $9) \
             on conflict do nothing returning id",
            &[
                &id,
                &project_id,
                &customer_id,
                &code,
                &amount,
                &source,
                &source_key,
                &reference,
                &now,
            ],
        )
        .await?;
    if inserted.is_none() {
        return Ok(None);
    }
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) \
             values ($1, $2, $3::bigint) \
             on conflict (customer_id, code) do update set \
             balance = virtual_currency_balances.balance + $3::bigint",
            &[&customer_id, &code, &amount],
        )
        .await?;
    Ok(Some(id.to_owned()))
}

/// The entitlement lookup key, when the project has that entitlement.
pub async fn entitlement_key(
    client: &Client,
    project_id: &str,
    lookup_key: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select lookup_key from entitlements where project_id = $1 and lookup_key = $2 limit 1",
            &[&project_id, &lookup_key],
        )
        .await?;
    Ok(row.map(|row| row.get("lookup_key")))
}

/// The promotional chain of one verification: its purchase date and expiry, when it exists.
pub async fn promotional_subscription(
    client: &Client,
    project_id: &str,
    store_key: &str,
) -> Result<Option<(DateTime<Utc>, Option<DateTime<Utc>>)>, QueryError> {
    let row = client
        .query_opt(
            "select purchase_date, expires_date from subscriptions \
             where project_id = $1 and store = 'promotional' and store_key = $2 limit 1",
            &[&project_id, &store_key],
        )
        .await?;
    Ok(row.map(|row| (row.get("purchase_date"), row.get("expires_date"))))
}

/// Inserts the promotional subscription a reward's entitlement grant creates (the chain is keyed by
/// the verification, so a retried callback resumes the same one). Returns whether it inserted.
#[allow(clippy::too_many_arguments)]
pub async fn insert_promotional_subscription(
    client: &Client,
    id: &str,
    project_id: &str,
    customer_id: &str,
    store_key: &str,
    product_identifier: &str,
    entitlement_identifier: &str,
    is_sandbox: bool,
    purchase_date: DateTime<Utc>,
    expires_date: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "insert into subscriptions (id, project_id, customer_id, store, store_key, \
             product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
             period_type, ownership_type, store_transaction_id, entitlement_identifier, \
             updated_at) values ($1, $2, $3, 'promotional', $4, $5, $6, $7, $7, $8, \
             'promotional', 'PURCHASED', $4, $9, $10) on conflict do nothing returning id",
            &[
                &id,
                &project_id,
                &customer_id,
                &store_key,
                &product_identifier,
                &is_sandbox,
                &purchase_date,
                &expires_date,
                &entitlement_identifier,
                &now,
            ],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// `update(subscriptions).set({ entitlementIdentifier })` for the grant's chain.
pub async fn set_promotional_entitlement(
    client: &Client,
    project_id: &str,
    store_key: &str,
    entitlement_identifier: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update subscriptions set entitlement_identifier = $3 \
             where project_id = $1 and store = 'promotional' and store_key = $2",
            &[&project_id, &store_key, &entitlement_identifier],
        )
        .await?;
    Ok(())
}

// ---- Apple Search Ads names ------------------------------------------------------------------

/// Writes the campaign and ad group names a project's `customer_attribution` rows carry, by id, and
/// moves their `updated_at`. This is `resyncAppleAdsNames`' effect on the attribution rows the id
/// names.
pub async fn resync_attribution_names(
    client: &Client,
    project_id: &str,
    campaigns: &[(String, String)],
    ad_groups: &[(String, String)],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    for (column, names) in [("campaign", campaigns), ("ad_group", ad_groups)] {
        let ids: Vec<String> = names.iter().map(|(id, _)| id.clone()).collect();
        let values: Vec<String> = names.iter().map(|(_, name)| name.clone()).collect();
        let sql = {
            // Two parallel arrays are two `json_each` rows joined on the array index (`key`).
            format!(
                "update customer_attribution as a set {column} = names.value, updated_at = $4 \
                 from json_each($2) as ids join json_each($3) as names on names.key = ids.key \
                 where a.project_id = $1 and a.{column}_id = ids.value"
            )
        };
        client
            .execute(&sql, &[&project_id, &ids, &values, &now])
            .await?;
    }
    Ok(())
}

// ---- Request parsing -------------------------------------------------------------------------

use crate::db::Executor;
use crate::zod::{Issue, child, expected, index, unknown_keys, utf16_len, zod_type};
use serde_json::Map as JsonMap;

/// `z.string().trim().min(1).max(120)` (a required name).
fn trimmed_string(
    object: &JsonMap<String, Value>,
    key: &str,
    path: &str,
    min: usize,
    max: usize,
    required: bool,
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return if required {
            Err(Issue::new(&at, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(expected(value, "string", &at));
    };
    let text = text.trim().to_owned();
    if utf16_len(&text) < min {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if utf16_len(&text) > max {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text))
}

/// `z.string().trim().max(n).nullable().optional()`: absent is `None`, `null` is `Some(None)`.
fn trimmed_nullable(
    object: &JsonMap<String, Value>,
    key: &str,
    max: usize,
) -> Result<Option<Option<String>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Value::String(text) = value else {
        return Err(expected(value, "string", key));
    };
    let text = text.trim().to_owned();
    if utf16_len(&text) > max {
        return Err(Issue::dirty(
            key,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(Some(text)))
}

/// `z.number().int().min(a).max(b).nullable().optional()`.
fn bounded_int(
    object: &JsonMap<String, Value>,
    key: &str,
    min: f64,
    max: f64,
) -> Result<Option<Option<i32>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Some(number) = value.as_f64() else {
        return Err(expected(value, "number", key));
    };
    if number.fract() != 0.0 {
        return Err(Issue::new(key, "Expected integer, received float"));
    }
    if number < min {
        return Err(Issue::dirty(
            key,
            format!("Number must be greater than or equal to {min}"),
        ));
    }
    if number > max {
        return Err(Issue::dirty(
            key,
            format!("Number must be less than or equal to {max}"),
        ));
    }
    Ok(Some(Some(number as i32)))
}

/// `z.number().positive().max(1_000_000).nullable().optional()`.
fn positive_float(
    object: &JsonMap<String, Value>,
    key: &str,
    max: f64,
) -> Result<Option<Option<f64>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Some(number) = value.as_f64() else {
        return Err(expected(value, "number", key));
    };
    if number <= 0.0 {
        return Err(Issue::dirty(key, "Number must be greater than 0"));
    }
    if number > max {
        return Err(Issue::dirty(
            key,
            format!("Number must be less than or equal to {max}"),
        ));
    }
    Ok(Some(Some(number)))
}

fn optional_bool(object: &JsonMap<String, Value>, key: &str) -> Result<Option<bool>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Bool(value) => Ok(Some(*value)),
        other => Err(expected(other, "boolean", key)),
    }
}

/// `RuleIn` / `RuleIn.partial()`: the members the create and update bodies accept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleBody {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub app_id: Option<Option<String>>,
    pub ad_unit_id: Option<Option<String>>,
    pub reward_item: Option<Option<String>>,
    pub kind: Option<String>,
    pub currency_code: Option<Option<String>>,
    pub amount: Option<Option<i32>>,
    pub multiplier: Option<Option<f64>>,
    pub entitlement_id: Option<Option<String>>,
    pub duration_minutes: Option<Option<i32>>,
}

const RULE_KEYS: [&str; 11] = [
    "name",
    "enabled",
    "app_id",
    "ad_unit_id",
    "reward_item",
    "kind",
    "currency_code",
    "amount",
    "multiplier",
    "entitlement_id",
    "duration_minutes",
];

fn parse_rule(value: &Value, create: bool) -> Result<RuleBody, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let name = trimmed_string(object, "name", "", 1, 120, create)?;
    let enabled = optional_bool(object, "enabled")?;
    let app_id = match object.get("app_id") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => {
            if utf16_len(text) < 1 {
                return Err(Issue::dirty(
                    "app_id",
                    "String must contain at least 1 character(s)",
                ));
            }
            if utf16_len(text) > 100 {
                return Err(Issue::dirty(
                    "app_id",
                    "String must contain at most 100 character(s)",
                ));
            }
            Some(Some(text.clone()))
        }
        Some(other) => return Err(expected(other, "string", "app_id")),
    };
    let ad_unit_id = trimmed_nullable(object, "ad_unit_id", 200)?;
    let reward_item = trimmed_nullable(object, "reward_item", 200)?;
    let kind = match object.get("kind") {
        None => None,
        Some(Value::String(text)) if text == "virtual_currency" || text == "entitlement" => {
            Some(text.clone())
        }
        Some(Value::String(text)) => {
            return Err(Issue::dirty(
                "kind",
                format!(
                    "Invalid enum value. Expected 'virtual_currency' | 'entitlement', received '{text}'"
                ),
            ));
        }
        Some(other) => {
            return Err(Issue::new(
                "kind",
                format!(
                    "Expected 'virtual_currency' | 'entitlement', received {}",
                    zod_type(other)
                ),
            ));
        }
    };
    let currency_code = trimmed_nullable(object, "currency_code", 100)?;
    let amount = bounded_int(object, "amount", 1.0, 1_000_000_000.0)?;
    let multiplier = positive_float(object, "multiplier", 1_000_000.0)?;
    let entitlement_id = trimmed_nullable(object, "entitlement_id", 200)?;
    let duration_minutes = bounded_int(object, "duration_minutes", 1.0, 525_600.0)?;
    if create && kind.is_none() {
        return Err(Issue::new("kind", "Required"));
    }
    if let Some(issue) = unknown_keys(object, &RULE_KEYS, "") {
        return Err(issue);
    }
    if create && name.is_none() {
        return Err(Issue::new("name", "Required"));
    }
    Ok(RuleBody {
        name,
        enabled,
        app_id,
        ad_unit_id,
        reward_item,
        kind,
        currency_code,
        amount,
        multiplier,
        entitlement_id,
        duration_minutes,
    })
}

pub fn parse_rule_create(value: &Value) -> Result<RuleBody, Issue> {
    parse_rule(value, true)
}

pub fn parse_rule_update(value: &Value) -> Result<RuleBody, Issue> {
    parse_rule(value, false)
}

/// `Reorder`: `{ rule_ids: string[] }`, each at least one character, at most 200.
pub fn parse_reorder(value: &Value) -> Result<Vec<String>, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let Some(rule_ids) = object.get("rule_ids") else {
        return Err(Issue::new("rule_ids", "Required"));
    };
    let Value::Array(rule_ids) = rule_ids else {
        return Err(expected(rule_ids, "array", "rule_ids"));
    };
    if rule_ids.len() > 200 {
        return Err(Issue::dirty(
            "rule_ids",
            "Array must contain at most 200 element(s)",
        ));
    }
    let mut out = Vec::with_capacity(rule_ids.len());
    for (position, value) in rule_ids.iter().enumerate() {
        let Value::String(id) = value else {
            return Err(expected(value, "string", &index("rule_ids", position)));
        };
        if id.is_empty() {
            return Err(Issue::dirty(
                &index("rule_ids", position),
                "String must contain at least 1 character(s)",
            ));
        }
        out.push(id.clone());
    }
    if let Some(issue) = unknown_keys(object, &["rule_ids"], "") {
        return Err(issue);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rule_bodies_trim_and_validate_like_zod() {
        let body = json!({
            "name": "  Gems  ",
            "kind": "virtual_currency",
            "currency_code": " gems ",
            "amount": 10,
        });
        let parsed = parse_rule_create(&body).expect("valid");
        assert_eq!(parsed.name.as_deref(), Some("Gems"));
        assert_eq!(
            parsed
                .currency_code
                .as_ref()
                .and_then(|code| code.as_deref()),
            Some("gems")
        );
        let error = parse_rule_create(&json!({ "name": "   " })).expect_err("empty name");
        assert_eq!(error.path, "name");
        assert_eq!(error.message, "String must contain at least 1 character(s)");
        let error =
            parse_rule_create(&json!({ "name": "x", "kind": "virtual_currency", "extra": 1 }))
                .expect_err("unknown key");
        assert_eq!(error.message, "Unrecognized key(s) in object: 'extra'");
        let error = parse_rule_update(&json!({ "amount": 1.5 })).expect_err("float");
        assert_eq!(error.message, "Expected integer, received float");
        let error = parse_rule_update(&json!({ "multiplier": 0 })).expect_err("positive");
        assert_eq!(error.message, "Number must be greater than 0");
        let error = parse_rule_update(&json!({ "kind": "coins" })).expect_err("enum");
        assert_eq!(
            error.message,
            "Invalid enum value. Expected 'virtual_currency' | 'entitlement', received 'coins'"
        );
        assert!(
            parse_rule_update(&json!({}))
                .expect("empty update")
                .name
                .is_none()
        );
    }

    #[test]
    fn reorder_lists_are_checked() {
        let error = parse_reorder(&json!({})).expect_err("required");
        assert_eq!(error.path, "rule_ids");
        let error = parse_reorder(&json!({ "rule_ids": ["a", ""] })).expect_err("empty");
        assert_eq!(error.path, "rule_ids.1");
        assert_eq!(
            parse_reorder(&json!({ "rule_ids": ["a"] })).expect("one id"),
            vec!["a".to_owned()]
        );
    }

    #[test]
    fn day_query_keeps_the_typescript_shape() {
        // A sanity check that the constant lists are the ones the SQL binds.
        assert_eq!(AD_EVENT_TYPES.len(), 5);
        assert!(ANY_AD_EVENT.contains(&"rc_ads_ad_reward_sdk_verified"));
    }
}
