//! Database queries for Grovs-style deep links, link domains, clicks, and first-party attribution.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

#[derive(Debug, Clone, PartialEq)]
pub struct LinkDomainRow {
    pub id: String,
    pub project_id: String,
    pub domain: Option<String>,
    pub subdomain_slug: Option<String>,
    pub apple_team_id: Option<String>,
    pub android_sha256_fingerprints: Value,
    pub default_scheme: Option<String>,
    pub fallback_url: Option<String>,
    pub probabilistic_matching: bool,
    pub attribution_window_minutes: i32,
    pub verified: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeepLinkRow {
    pub id: String,
    pub project_id: String,
    pub slug: String,
    pub name: String,
    pub route_path: String,
    pub payload: Value,
    pub utm_source: Option<String>,
    pub utm_medium: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_term: Option<String>,
    pub utm_content: Option<String>,
    pub og_title: Option<String>,
    pub og_description: Option<String>,
    pub og_image_url: Option<String>,
    pub ios_fallback_url: Option<String>,
    pub android_fallback_url: Option<String>,
    pub web_fallback_url: Option<String>,
    pub created_by_user_id: Option<String>,
    pub referrer_app_user_id: Option<String>,
    pub max_clicks: Option<i32>,
    pub expires_at: Option<DateTime<Utc>>,
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkClickRow {
    pub id: String,
    pub project_id: String,
    pub deep_link_id: String,
    pub slug: String,
    pub ip_hash: Option<String>,
    pub fingerprint_hash: Option<String>,
    pub platform: Option<String>,
    pub os_version: Option<String>,
    pub country: Option<String>,
    pub user_agent_kind: String,
    pub referrer: Option<String>,
    pub query: Value,
    pub clicked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkAttributionRow {
    pub id: String,
    pub project_id: String,
    pub customer_id: String,
    pub app_user_id: String,
    pub deep_link_id: String,
    pub click_id: Option<String>,
    pub match_type: String,
    pub is_first_touch: bool,
    pub is_install: bool,
    pub attributed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct LinkStatsRow {
    pub deep_link_id: String,
    pub clicks: i64,
    pub installs: i64,
    pub attributions: i64,
    pub revenue_usd_cents: i64,
}

const DOMAIN_COLS: &str = "id, project_id, domain, subdomain_slug, apple_team_id, \
    android_sha256_fingerprints, default_scheme, fallback_url, probabilistic_matching, \
    attribution_window_minutes, verified, created_at, updated_at";

const LINK_COLS: &str = "id, project_id, slug, name, route_path, payload, utm_source, utm_medium, \
    utm_campaign, utm_term, utm_content, og_title, og_description, og_image_url, ios_fallback_url, \
    android_fallback_url, web_fallback_url, created_by_user_id, referrer_app_user_id, max_clicks, \
    expires_at, disabled, created_at, updated_at";

fn domain_from_row(row: &Row) -> LinkDomainRow {
    LinkDomainRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        domain: row.get("domain"),
        subdomain_slug: row.get("subdomain_slug"),
        apple_team_id: row.get("apple_team_id"),
        android_sha256_fingerprints: row.get("android_sha256_fingerprints"),
        default_scheme: row.get("default_scheme"),
        fallback_url: row.get("fallback_url"),
        probabilistic_matching: row.get("probabilistic_matching"),
        attribution_window_minutes: row.get("attribution_window_minutes"),
        verified: row.get("verified"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

fn link_from_row(row: &Row) -> DeepLinkRow {
    DeepLinkRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        slug: row.get("slug"),
        name: row.get("name"),
        route_path: row.get("route_path"),
        payload: row.get("payload"),
        utm_source: row.get("utm_source"),
        utm_medium: row.get("utm_medium"),
        utm_campaign: row.get("utm_campaign"),
        utm_term: row.get("utm_term"),
        utm_content: row.get("utm_content"),
        og_title: row.get("og_title"),
        og_description: row.get("og_description"),
        og_image_url: row.get("og_image_url"),
        ios_fallback_url: row.get("ios_fallback_url"),
        android_fallback_url: row.get("android_fallback_url"),
        web_fallback_url: row.get("web_fallback_url"),
        created_by_user_id: row.get("created_by_user_id"),
        referrer_app_user_id: row.get("referrer_app_user_id"),
        max_clicks: row.get("max_clicks"),
        expires_at: row.get("expires_at"),
        disabled: row.get("disabled"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

pub async fn get_domain(
    client: &Client,
    project_id: &str,
) -> Result<Option<LinkDomainRow>, QueryError> {
    let sql = format!("select {DOMAIN_COLS} from link_domains where project_id = $1 limit 1");
    let row = client.query_opt(&sql, &[&project_id]).await?;
    Ok(row.as_ref().map(domain_from_row))
}

pub async fn find_domain_by_host(
    client: &Client,
    host: &str,
) -> Result<Option<LinkDomainRow>, QueryError> {
    let sql = format!("select {DOMAIN_COLS} from link_domains where domain = $1 limit 1");
    let row = client.query_opt(&sql, &[&host]).await?;
    Ok(row.as_ref().map(domain_from_row))
}

pub async fn list_all_domains(client: &Client) -> Result<Vec<LinkDomainRow>, QueryError> {
    let sql = format!("select {DOMAIN_COLS} from link_domains order by created_at asc");
    let rows = client.query(&sql, &[]).await?;
    Ok(rows.iter().map(domain_from_row).collect())
}

pub struct UpsertLinkDomain<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub domain: Option<&'a str>,
    pub subdomain_slug: Option<&'a str>,
    pub apple_team_id: Option<&'a str>,
    pub android_sha256_fingerprints: &'a Value,
    pub default_scheme: Option<&'a str>,
    pub fallback_url: Option<&'a str>,
    pub probabilistic_matching: bool,
    pub attribution_window_minutes: i32,
    pub verified: bool,
    pub now: DateTime<Utc>,
}

pub async fn upsert_domain(
    client: &Client,
    cfg: &UpsertLinkDomain<'_>,
) -> Result<LinkDomainRow, QueryError> {
    let sql = format!(
        "insert into link_domains (id, project_id, domain, subdomain_slug, apple_team_id, \
           android_sha256_fingerprints, default_scheme, fallback_url, probabilistic_matching, \
           attribution_window_minutes, verified, created_at, updated_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12) \
         on conflict (project_id) do update set \
           domain = excluded.domain, \
           subdomain_slug = excluded.subdomain_slug, \
           apple_team_id = excluded.apple_team_id, \
           android_sha256_fingerprints = excluded.android_sha256_fingerprints, \
           default_scheme = excluded.default_scheme, \
           fallback_url = excluded.fallback_url, \
           probabilistic_matching = excluded.probabilistic_matching, \
           attribution_window_minutes = excluded.attribution_window_minutes, \
           verified = excluded.verified, \
           updated_at = excluded.updated_at \
         returning {DOMAIN_COLS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &cfg.id,
                &cfg.project_id,
                &cfg.domain,
                &cfg.subdomain_slug,
                &cfg.apple_team_id,
                &cfg.android_sha256_fingerprints,
                &cfg.default_scheme,
                &cfg.fallback_url,
                &cfg.probabilistic_matching,
                &cfg.attribution_window_minutes,
                &cfg.verified,
                &cfg.now,
            ],
        )
        .await?;
    Ok(domain_from_row(&row))
}

pub async fn list_links(client: &Client, project_id: &str) -> Result<Vec<DeepLinkRow>, QueryError> {
    let sql = format!(
        "select {LINK_COLS} from deep_links where project_id = $1 order by created_at desc, id"
    );
    let rows = client.query(&sql, &[&project_id]).await?;
    Ok(rows.iter().map(link_from_row).collect())
}

pub async fn find_link(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<DeepLinkRow>, QueryError> {
    let sql =
        format!("select {LINK_COLS} from deep_links where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &id]).await?;
    Ok(row.as_ref().map(link_from_row))
}

pub async fn find_link_by_slug(
    client: &Client,
    project_id: &str,
    slug: &str,
) -> Result<Option<DeepLinkRow>, QueryError> {
    let sql =
        format!("select {LINK_COLS} from deep_links where project_id = $1 and slug = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &slug]).await?;
    Ok(row.as_ref().map(link_from_row))
}

pub async fn insert_link(client: &Client, link: &DeepLinkRow) -> Result<DeepLinkRow, QueryError> {
    let sql = format!(
        "insert into deep_links (id, project_id, slug, name, route_path, payload, utm_source, \
           utm_medium, utm_campaign, utm_term, utm_content, og_title, og_description, og_image_url, \
           ios_fallback_url, android_fallback_url, web_fallback_url, created_by_user_id, \
           referrer_app_user_id, max_clicks, expires_at, disabled, created_at, updated_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, \
           $19, $20, $21, $22, $23, $24) returning {LINK_COLS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &link.id,
                &link.project_id,
                &link.slug,
                &link.name,
                &link.route_path,
                &link.payload,
                &link.utm_source,
                &link.utm_medium,
                &link.utm_campaign,
                &link.utm_term,
                &link.utm_content,
                &link.og_title,
                &link.og_description,
                &link.og_image_url,
                &link.ios_fallback_url,
                &link.android_fallback_url,
                &link.web_fallback_url,
                &link.created_by_user_id,
                &link.referrer_app_user_id,
                &link.max_clicks,
                &link.expires_at,
                &link.disabled,
                &link.created_at,
                &link.updated_at,
            ],
        )
        .await?;
    Ok(link_from_row(&row))
}

pub async fn update_link(client: &Client, link: &DeepLinkRow) -> Result<DeepLinkRow, QueryError> {
    let sql = format!(
        "update deep_links set slug = $3, name = $4, route_path = $5, payload = $6, \
           utm_source = $7, utm_medium = $8, utm_campaign = $9, utm_term = $10, \
           utm_content = $11, og_title = $12, og_description = $13, og_image_url = $14, \
           ios_fallback_url = $15, android_fallback_url = $16, web_fallback_url = $17, \
           referrer_app_user_id = $18, max_clicks = $19, expires_at = $20, disabled = $21, \
           updated_at = $22 \
         where project_id = $1 and id = $2 returning {LINK_COLS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &link.project_id,
                &link.id,
                &link.slug,
                &link.name,
                &link.route_path,
                &link.payload,
                &link.utm_source,
                &link.utm_medium,
                &link.utm_campaign,
                &link.utm_term,
                &link.utm_content,
                &link.og_title,
                &link.og_description,
                &link.og_image_url,
                &link.ios_fallback_url,
                &link.android_fallback_url,
                &link.web_fallback_url,
                &link.referrer_app_user_id,
                &link.max_clicks,
                &link.expires_at,
                &link.disabled,
                &link.updated_at,
            ],
        )
        .await?;
    Ok(link_from_row(&row))
}

pub async fn delete_link(client: &Client, project_id: &str, id: &str) -> Result<bool, QueryError> {
    let n = client
        .execute(
            "delete from deep_links where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(n > 0)
}

pub async fn count_clicks_for_link(client: &Client, deep_link_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from link_clicks where deep_link_id = $1",
            &[&deep_link_id],
        )
        .await?;
    Ok(row.get("n"))
}

pub struct NewLinkClick<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub deep_link_id: &'a str,
    pub slug: &'a str,
    pub ip_hash: Option<&'a str>,
    pub fingerprint_hash: Option<&'a str>,
    pub platform: Option<&'a str>,
    pub os_version: Option<&'a str>,
    pub country: Option<&'a str>,
    pub user_agent_kind: &'a str,
    pub referrer: Option<&'a str>,
    pub query: &'a Value,
    pub clicked_at: DateTime<Utc>,
}

pub async fn insert_click(client: &Client, click: &NewLinkClick<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into link_clicks (id, project_id, deep_link_id, slug, ip_hash, \
               fingerprint_hash, platform, os_version, country, user_agent_kind, referrer, \
               query, clicked_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
            &[
                &click.id,
                &click.project_id,
                &click.deep_link_id,
                &click.slug,
                &click.ip_hash,
                &click.fingerprint_hash,
                &click.platform,
                &click.os_version,
                &click.country,
                &click.user_agent_kind,
                &click.referrer,
                &click.query,
                &click.clicked_at,
            ],
        )
        .await?;
    Ok(())
}

pub async fn find_click_by_id(
    client: &Client,
    project_id: &str,
    click_id: &str,
) -> Result<Option<LinkClickRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, deep_link_id, slug, ip_hash, fingerprint_hash, platform, \
               os_version, country, user_agent_kind, referrer, query, clicked_at \
             from link_clicks where project_id = $1 and id = $2 limit 1",
            &[&project_id, &click_id],
        )
        .await?;
    Ok(row.as_ref().map(click_from_row))
}

pub async fn find_recent_clicks_by_fingerprint(
    client: &Client,
    project_id: &str,
    fingerprint_hash: &str,
    since: DateTime<Utc>,
) -> Result<Vec<LinkClickRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, deep_link_id, slug, ip_hash, fingerprint_hash, platform, \
               os_version, country, user_agent_kind, referrer, query, clicked_at \
             from link_clicks \
             where project_id = $1 and fingerprint_hash = $2 and clicked_at >= $3 \
             order by clicked_at desc limit 20",
            &[&project_id, &fingerprint_hash, &since],
        )
        .await?;
    Ok(rows.iter().map(click_from_row).collect())
}

fn click_from_row(row: &Row) -> LinkClickRow {
    LinkClickRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        deep_link_id: row.get("deep_link_id"),
        slug: row.get("slug"),
        ip_hash: row.get("ip_hash"),
        fingerprint_hash: row.get("fingerprint_hash"),
        platform: row.get("platform"),
        os_version: row.get("os_version"),
        country: row.get("country"),
        user_agent_kind: row.get("user_agent_kind"),
        referrer: row.get("referrer"),
        query: row.get("query"),
        clicked_at: row.get("clicked_at"),
    }
}

pub async fn customer_has_first_touch(
    client: &Client,
    customer_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from link_attributions where customer_id = $1 and is_first_touch = 1",
            &[&customer_id],
        )
        .await?;
    Ok(row.get::<_, i64>("n") > 0)
}

pub struct NewLinkAttribution<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub customer_id: &'a str,
    pub app_user_id: &'a str,
    pub deep_link_id: &'a str,
    pub click_id: Option<&'a str>,
    pub match_type: &'a str,
    pub is_first_touch: bool,
    pub is_install: bool,
    pub attributed_at: DateTime<Utc>,
}

pub async fn insert_attribution(
    client: &Client,
    attr: &NewLinkAttribution<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into link_attributions (id, project_id, customer_id, app_user_id, \
               deep_link_id, click_id, match_type, is_first_touch, is_install, attributed_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &[
                &attr.id,
                &attr.project_id,
                &attr.customer_id,
                &attr.app_user_id,
                &attr.deep_link_id,
                &attr.click_id,
                &attr.match_type,
                &attr.is_first_touch,
                &attr.is_install,
                &attr.attributed_at,
            ],
        )
        .await?;
    Ok(())
}

/// Upserts reserved attribution attributes into `customer_attribution` so FullRevenue's existing
/// Attribution & ROAS charts automatically include deep-link campaigns.
#[allow(clippy::too_many_arguments)]
pub async fn sync_customer_attribution(
    client: &Client,
    customer_id: &str,
    project_id: &str,
    media_source: Option<&str>,
    campaign: Option<&str>,
    ad_group: Option<&str>,
    keyword: Option<&str>,
    creative: Option<&str>,
    conversion_type: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into customer_attribution (customer_id, project_id, media_source, campaign, \
               ad_group, keyword, creative, claim_type, conversion_type, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, 'fullrevenue_deep_link', $8, $9) \
             on conflict (customer_id) do update set \
               media_source = coalesce(excluded.media_source, customer_attribution.media_source), \
               campaign = coalesce(excluded.campaign, customer_attribution.campaign), \
               ad_group = coalesce(excluded.ad_group, customer_attribution.ad_group), \
               keyword = coalesce(excluded.keyword, customer_attribution.keyword), \
               creative = coalesce(excluded.creative, customer_attribution.creative), \
               claim_type = excluded.claim_type, \
               conversion_type = excluded.conversion_type, \
               updated_at = excluded.updated_at",
            &[
                &customer_id,
                &project_id,
                &media_source,
                &campaign,
                &ad_group,
                &keyword,
                &creative,
                &conversion_type,
                &now,
            ],
        )
        .await?;
    Ok(())
}

pub async fn upsert_customer_attribute(
    client: &Client,
    customer_id: &str,
    key: &str,
    value: &str,
    updated_at_ms: i64,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4) \
             on conflict (customer_id, key) do update set \
               value = excluded.value, updated_at_ms = excluded.updated_at_ms",
            &[&customer_id, &key, &value, &updated_at_ms],
        )
        .await?;
    Ok(())
}

/// Aggregated click, install, attribution, and verified revenue stats per link for a project.
pub async fn project_link_stats(
    client: &Client,
    project_id: &str,
) -> Result<Vec<LinkStatsRow>, QueryError> {
    let rows = client
        .query(
            "select l.id as deep_link_id, \
               (select count(*) from link_clicks c where c.deep_link_id = l.id) as clicks, \
               (select count(*) from link_attributions a where a.deep_link_id = l.id and a.is_install = 1) as installs, \
               (select count(*) from link_attributions a where a.deep_link_id = l.id) as attributions, \
               coalesce((select sum(cast(round(t.revenue_usd * 100) as integer)) \
                         from transactions t \
                         where t.project_id = l.project_id \
                           and t.is_sandbox = 0 \
                           and t.customer_id in (select distinct customer_id from link_attributions a where a.deep_link_id = l.id)), 0) as revenue_usd_cents \
             from deep_links l \
             where l.project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| LinkStatsRow {
            deep_link_id: r.get("deep_link_id"),
            clicks: r.get("clicks"),
            installs: r.get("installs"),
            attributions: r.get("attributions"),
            revenue_usd_cents: r.get("revenue_usd_cents"),
        })
        .collect())
}

pub async fn list_clicks_for_link(
    client: &Client,
    project_id: &str,
    deep_link_id: &str,
    limit: i64,
) -> Result<Vec<LinkClickRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, deep_link_id, slug, ip_hash, fingerprint_hash, platform, \
               os_version, country, user_agent_kind, referrer, query, clicked_at \
             from link_clicks where project_id = $1 and deep_link_id = $2 \
             order by clicked_at desc limit $3",
            &[&project_id, &deep_link_id, &limit],
        )
        .await?;
    Ok(rows.iter().map(click_from_row).collect())
}

pub async fn list_attributions_for_link(
    client: &Client,
    project_id: &str,
    deep_link_id: &str,
    limit: i64,
) -> Result<Vec<LinkAttributionRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, customer_id, app_user_id, deep_link_id, click_id, \
               match_type, is_first_touch, is_install, attributed_at \
             from link_attributions where project_id = $1 and deep_link_id = $2 \
             order by attributed_at desc limit $3",
            &[&project_id, &deep_link_id, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| LinkAttributionRow {
            id: r.get("id"),
            project_id: r.get("project_id"),
            customer_id: r.get("customer_id"),
            app_user_id: r.get("app_user_id"),
            deep_link_id: r.get("deep_link_id"),
            click_id: r.get("click_id"),
            match_type: r.get("match_type"),
            is_first_touch: r.get("is_first_touch"),
            is_install: r.get("is_install"),
            attributed_at: r.get("attributed_at"),
        })
        .collect())
}
