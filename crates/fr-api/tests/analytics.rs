//! The Ads, Attribution and Benchmarks routes against a real database:
//! `GET /v2/projects/{project_id}/ads/overview`, `…/ads/admob`, the reward rules and ledger,
//! `…/ads/apple_search_ads/report`, `GET …/attribution/report` and the Benchmarks read/write pair.
//!
//! It opens a temp SQLite file with the generated schema, seeds three projects with a fixed clock
//! (`2026-09-01T12:00:00Z`) and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - the Ads Overview: six cards' inputs (revenue, impressions, eCPM, clicks, ad share), the daily
//!   series, the five breakdowns, ad unit names, the previous period, the app filter, sandbox,
//!   unconverted currencies and `has_ad_events`;
//! - the AdMob read (connection state, secret hints, ad units, callback URLs) and disconnect;
//! - reward rules: list order, create defaults and position, the 200-rule cap, the merged update
//!   that clears the other kind's fields, reorder validation/writes, delete and every zod message;
//! - the rewards ledger: `pending` for `granting`, failure messages, keyset pagination;
//! - the Apple Search Ads report: names, paying customers, revenue per customer, sort;
//! - the attribution report: cohorts, D0/D7/D30/to-date, refunds, trials, paying customers, the
//!   media-source filter (and "No attribution"), the source picker and its date-range errors;
//! - Benchmarks: settings, own values, peer percentiles, k-anonymity on read, the opportunity,
//!   the options and window, plus the admin-only write and the self-hosted answer;
//! - auth: sessions by role, secret keys with and without the scope, another project's key, the
//!   missing-key 401 and the non-member 404.

use std::collections::HashMap;

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_charts::benchmarks::BenchmarkOptions;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Seeding --------------------------------------------------------------------------------

async fn seed_auth(client: &Client) {
    for (id, name) in [
        ("proj_ads", "Ads"),
        ("proj_ads_write", "Ads writes"),
        ("proj_attr", "Attribution"),
        ("proj_bench", "Benchmarks"),
        ("proj_bench_write", "Benchmarks writes"),
        ("proj_bench_data", "Benchmarks data"),
        ("proj_other", "Other"),
    ] {
        client
            .execute(
                "insert into projects (id, name, benchmarks_share, benchmarks_category, \
                 benchmarks_shared_at) values ($1, $2, false, null, null)",
                &[&id, &name],
            )
            .await
            .expect("insert project");
    }
    for (id, email) in [
        ("usr_admin", "admin@example.com"),
        ("usr_viewer", "viewer@example.com"),
        ("usr_outsider", "outsider@example.com"),
        ("usr_member", "member@example.com"),
    ] {
        client
            .execute(
                "insert into users (id, email) values ($1, $2)",
                &[&id, &email],
            )
            .await
            .expect("insert user");
    }
    for (user, project, role) in [
        ("usr_admin", "proj_ads", "admin"),
        ("usr_admin", "proj_ads_write", "admin"),
        ("usr_admin", "proj_attr", "admin"),
        ("usr_admin", "proj_bench", "admin"),
        ("usr_admin", "proj_bench_write", "admin"),
        ("usr_admin", "proj_bench_data", "admin"),
        ("usr_viewer", "proj_ads", "viewer"),
        ("usr_member", "proj_ads", "member"),
        ("usr_outsider", "proj_other", "admin"),
    ] {
        client
            .execute(
                "insert into memberships (user_id, project_id, role) values ($1, $2, $3)",
                &[&user, &project, &role],
            )
            .await
            .expect("insert membership");
    }
    for (session, user, expires) in [
        ("sess_admin", "usr_admin", "2026-09-30T00:00:00Z"),
        ("sess_viewer", "usr_viewer", "2026-09-30T00:00:00Z"),
        ("sess_member", "usr_member", "2026-09-30T00:00:00Z"),
        ("sess_outsider", "usr_outsider", "2026-09-30T00:00:00Z"),
        ("sess_expired", "usr_admin", "2026-09-01T11:59:59Z"),
    ] {
        client
            .execute(
                "insert into sessions (id, user_id, expires_at) values ($1, $2, $3)",
                &[&session, &user, &ts(expires)],
            )
            .await
            .expect("insert session");
    }
    for (id, project, prefix, permissions) in [
        (
            "key_read",
            "proj_ads",
            "sk_read_",
            json!(["charts_metrics:overview:read", "charts_metrics:charts:read"]),
        ),
        (
            "key_ads_rw",
            "proj_ads_write",
            "sk_arw_",
            json!(["project_configuration:integrations:*"]),
        ),
        ("key_none", "proj_ads", "sk_none_", json!([])),
        ("key_other", "proj_other", "sk_oth_", json!(["*"])),
    ] {
        client
            .execute(
                "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &id,
                    &project,
                    &id,
                    &fr_db::models::sha256_hex(&format!("{prefix}test")),
                    &prefix,
                    &permissions,
                ],
            )
            .await
            .expect("insert api key");
    }
}

async fn seed_app(client: &Client, id: &str, project: &str, public_key: &str) {
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, \
             'app_store', $4)",
            &[&id, &project, &id, &public_key],
        )
        .await
        .expect("insert app");
}

struct AdEvent<'a> {
    id: &'a str,
    project: &'a str,
    app: &'a str,
    customer: Option<&'a str>,
    app_user: Option<&'a str>,
    kind: &'a str,
    sandbox: bool,
    at: &'a str,
    payload: Value,
}

async fn insert_ad_event(client: &Client, event: AdEvent<'_>) {
    client
        .execute(
            "insert into sdk_events (id, project_id, app_id, customer_id, app_user_id, type, \
             is_sandbox, occurred_at, payload) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &event.id,
                &event.project,
                &event.app,
                &event.customer,
                &event.app_user,
                &event.kind,
                &event.sandbox,
                &ts(event.at),
                &event.payload,
            ],
        )
        .await
        .unwrap_or_else(|error| panic!("insert ad event {}: {error}", event.id));
}

fn ad_payload(
    micros: Option<i64>,
    currency: &str,
    network: &str,
    format: &str,
    placement: Option<&str>,
    unit: Option<&str>,
    mediator: Option<&str>,
) -> Value {
    let mut payload = serde_json::Map::new();
    if let Some(micros) = micros {
        payload.insert("revenue_micros".to_owned(), json!(micros));
    }
    payload.insert("currency".to_owned(), json!(currency));
    payload.insert("network_name".to_owned(), json!(network));
    payload.insert("ad_format".to_owned(), json!(format));
    if let Some(placement) = placement {
        payload.insert("placement".to_owned(), json!(placement));
    }
    if let Some(unit) = unit {
        payload.insert("ad_unit_id".to_owned(), json!(unit));
    }
    if let Some(mediator) = mediator {
        payload.insert("mediator_name".to_owned(), json!(mediator));
    }
    Value::Object(payload)
}

async fn seed_ads(client: &Client) {
    seed_app(client, "app_ads", "proj_ads", "appl_ads_test").await;
    seed_app(client, "app_other", "proj_ads", "appl_other_test").await;
    // Customers (the overview's distinct ad customers and the Apple report).
    for (id, first, last) in [
        ("cus_a", "2026-06-01T00:00:00Z", "2026-09-01T00:00:00Z"),
        ("cus_c", "2026-06-01T00:00:00Z", "2026-09-01T00:00:00Z"),
        ("cus_o", "2026-06-01T00:00:00Z", "2026-09-01T00:00:00Z"),
        ("cus_s", "2026-06-01T00:00:00Z", "2026-09-01T00:00:00Z"),
        ("apple_1", "2026-08-10T00:00:00Z", "2026-08-11T00:00:00Z"),
        ("apple_2", "2026-08-15T00:00:00Z", "2026-08-16T00:00:00Z"),
        ("apple_3", "2026-08-20T00:00:00Z", "2026-08-21T00:00:00Z"),
    ] {
        client
            .execute(
                "insert into customers (id, project_id, original_app_user_id, first_seen, \
                 last_seen) values ($1, 'proj_ads', $1, $2, $3)",
                &[&id, &ts(first), &ts(last)],
            )
            .await
            .expect("insert customer");
    }

    for (unit, display, format) in [
        ("ca-app-pub-1/111", "Rewarded core", Some("rewarded")),
        ("ca-app-pub-1/222", "Banner top", Some("banner")),
    ] {
        client
            .execute(
                "insert into ad_units (project_id, network, ad_unit_id, account_id, \
                 network_app_id, display_name, format, updated_at) \
                 values ('proj_ads', 'admob', $1, 'pub-1', 'app-1', $2, $3, \
                 '2026-08-31T00:00:00Z')",
                &[&unit, &display, &format],
            )
            .await
            .expect("insert ad unit");
    }
    let rewarded = ad_payload(
        None,
        "USD",
        "admob",
        "rewarded",
        Some("level_end"),
        Some("ca-app-pub-1/111"),
        Some("admob"),
    );
    // A–E: the same dimensions on one day, so the aggregation sees one cell per type.
    for id in ["ev_rev1", "ev_rev2"] {
        insert_ad_event(
            client,
            AdEvent {
                id,
                project: "proj_ads",
                app: "app_ads",
                customer: Some("cus_a"),
                app_user: Some("user_a"),
                kind: "rc_ads_ad_revenue",
                sandbox: false,
                at: "2026-08-31T10:00:00Z",
                payload: ad_payload(
                    Some(1_250_000),
                    "USD",
                    "admob",
                    "rewarded",
                    Some("level_end"),
                    Some("ca-app-pub-1/111"),
                    Some("admob"),
                ),
            },
        )
        .await;
    }
    for (id, kind, rows) in [
        ("ev_disp", "rc_ads_ad_displayed", 3),
        ("ev_open", "rc_ads_ad_opened", 1),
        ("ev_load", "rc_ads_ad_loaded", 4),
        ("ev_fail", "rc_ads_ad_failed_to_load", 2),
    ] {
        for index in 0..rows {
            insert_ad_event(
                client,
                AdEvent {
                    id: &format!("{id}_{index}"),
                    project: "proj_ads",
                    app: "app_ads",
                    customer: Some("cus_a"),
                    app_user: Some("user_a"),
                    kind,
                    sandbox: false,
                    at: "2026-08-31T10:00:00Z",
                    payload: rewarded.clone(),
                },
            )
            .await;
        }
    }
    // F/G: another network the next day, no customer row (the app user id counts).
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_rev_applovin",
            project: "proj_ads",
            app: "app_ads",
            customer: None,
            app_user: Some("user_b"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-09-01T09:00:00Z",
            payload: ad_payload(
                Some(1_000_000),
                "USD",
                "applovin",
                "banner",
                None,
                None,
                Some("max"),
            ),
        },
    )
    .await;
    for index in 0..2 {
        insert_ad_event(
            client,
            AdEvent {
                id: &format!("ev_disp_applovin_{index}"),
                project: "proj_ads",
                app: "app_ads",
                customer: None,
                app_user: Some("user_b"),
                kind: "rc_ads_ad_displayed",
                sandbox: false,
                at: "2026-09-01T09:00:00Z",
                payload: ad_payload(None, "USD", "applovin", "banner", None, None, Some("max")),
            },
        )
        .await;
    }
    // H/I: EUR (converted by the bundled ECB rate) and an unknown currency (unconverted).
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_rev_eur",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_c"),
            app_user: Some("user_c"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-08-30T08:00:00Z",
            payload: ad_payload(
                Some(1_000_000),
                "EUR",
                "unity",
                "interstitial",
                None,
                None,
                None,
            ),
        },
    )
    .await;
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_rev_zzz",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_c"),
            app_user: Some("user_c"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-08-30T09:00:00Z",
            payload: ad_payload(Some(500_000), "ZZZ", "zzz_net", "banner", None, None, None),
        },
    )
    .await;
    // N: a revenue event without a valid amount still counts as an impression.
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_rev_bad",
            project: "proj_ads",
            app: "app_ads",
            customer: None,
            app_user: Some("user_b"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-08-29T08:00:00Z",
            payload: json!({
                "revenue_micros": "abc", "currency": "USD", "network_name": "admob",
                "ad_format": "rewarded", "placement": "level_end",
                "ad_unit_id": "ca-app-pub-1/111", "mediator_name": "admob",
            }),
        },
    )
    .await;
    // J: sandbox, K: another app, L: previous period, M: a rewarded-ad event only.
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_sandbox",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_s"),
            app_user: Some("user_s"),
            kind: "rc_ads_ad_revenue",
            sandbox: true,
            at: "2026-09-01T09:00:00Z",
            payload: ad_payload(
                Some(5_000_000),
                "USD",
                "admob",
                "rewarded",
                None,
                Some("ca-app-pub-1/111"),
                Some("admob"),
            ),
        },
    )
    .await;
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_other_app",
            project: "proj_ads",
            app: "app_other",
            customer: Some("cus_o"),
            app_user: Some("user_o"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-09-01T09:00:00Z",
            payload: ad_payload(Some(7_000_000), "USD", "admob", "banner", None, None, None),
        },
    )
    .await;
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_previous",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_a"),
            app_user: Some("user_a"),
            kind: "rc_ads_ad_revenue",
            sandbox: false,
            at: "2026-08-20T08:00:00Z",
            payload: ad_payload(
                Some(3_000_000),
                "USD",
                "admob",
                "rewarded",
                Some("level_end"),
                Some("ca-app-pub-1/111"),
                Some("admob"),
            ),
        },
    )
    .await;
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_previous_disp",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_a"),
            app_user: Some("user_a"),
            kind: "rc_ads_ad_displayed",
            sandbox: false,
            at: "2026-08-20T08:00:00Z",
            payload: rewarded,
        },
    )
    .await;
    insert_ad_event(
        client,
        AdEvent {
            id: "ev_reward",
            project: "proj_ads",
            app: "app_ads",
            customer: Some("cus_a"),
            app_user: Some("user_a"),
            kind: "rc_ads_ad_reward_sdk_verified",
            sandbox: false,
            at: "2026-07-01T08:00:00Z",
            payload: json!({}),
        },
    )
    .await;

    // Subscription revenue, one environment at a time.
    for (id, at, usd, sandbox, app) in [
        ("txn_prev", "2026-08-20T12:00:00Z", 3.0, false, "app_ads"),
        ("txn_cur1", "2026-08-26T12:00:00Z", 2.0, false, "app_ads"),
        ("txn_cur2", "2026-09-01T10:00:00Z", 4.99, false, "app_ads"),
        ("txn_old", "2026-08-10T12:00:00Z", 1.0, false, "app_ads"),
        ("txn_sandbox", "2026-09-01T10:00:00Z", 5.0, true, "app_ads"),
        ("txn_other", "2026-09-01T10:00:00Z", 8.0, false, "app_other"),
    ] {
        client
            .execute(
                "insert into transactions (id, project_id, customer_id, app_id, store, \
                 store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, \
                 revenue_usd) values ($1, 'proj_ads', 'cus_a', $2, 'app_store', $1, 'pro', \
                 'purchase', $3, $4, $5)",
                &[&id, &app, &sandbox, &ts(at), &usd],
            )
            .await
            .expect("insert transaction");
    }

    // The AdMob connection and the Apple Search Ads connection.
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, settings, secrets, \
             secret_hints, created_at) values ('intg_admob', 'proj_ads', 'admob', 'Google AdMob', \
             true, $1, '{}', $2, '2026-08-01T00:00:00Z')",
            &[
                &json!({
                    "client_id": "123.apps.googleusercontent.com",
                    "connected_at": 1_788_000_000_000i64,
                    "accounts": [{"id": "pub-1", "currency": "USD"}],
                    "last_sync_at": 1_788_000_000_000i64,
                    "last_sync_error": "Google answered HTTP 500.",
                }),
                &json!({"refresh_token": "abcd1234", "client_secret": "wxyz"}),
            ],
        )
        .await
        .expect("insert admob integration");
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, settings, secrets, \
             secret_hints, created_at) values ('intg_asa', 'proj_ads', 'apple_search_ads', \
             'Apple Search Ads', true, $1, '{}', '{}', '2026-08-01T00:00:00Z')",
            &[&json!({
                "names": {"campaigns": {"111": "Prospecting", "222": "Retargeting"}},
                "last_sync_at": 1_788_000_000_000i64,
            })],
        )
        .await
        .expect("insert apple integration");

    // Apple campaign attribution and production revenue.
    for (customer, campaign) in [("apple_1", "111"), ("apple_2", "222"), ("apple_3", "111")] {
        client
            .execute(
                "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
                 values ($1, '$appleAdsCampaignId', $2, 0)",
                &[&customer, &campaign],
            )
            .await
            .expect("insert apple attribute");
    }
    for (id, customer, usd, at) in [
        ("txn_apple_1", "apple_1", 9.99, "2026-08-10T12:00:00Z"),
        ("txn_apple_1b", "apple_1", 4.99, "2026-08-11T12:00:00Z"),
        ("txn_apple_2", "apple_2", 0.0, "2026-08-15T12:00:00Z"),
        ("txn_apple_3", "apple_3", 0.0, "2026-08-20T12:00:00Z"),
    ] {
        client
            .execute(
                "insert into transactions (id, project_id, customer_id, app_id, store, \
                 store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, \
                 revenue_usd) values ($1, 'proj_ads', $2, 'app_ads', 'app_store', $1, 'pro', \
                 'purchase', false, $3, $4)",
                &[&id, &customer, &ts(at), &usd],
            )
            .await
            .expect("insert apple transaction");
    }

    seed_rules(client).await;
    seed_verifications(client).await;

    // An empty project for the writes and the benchmark compute path.
    seed_app(client, "app_write", "proj_ads_write", "appl_write_test").await;
    client
        .execute(
            "insert into virtual_currencies (project_id, code, name, state) values \
             ('proj_ads_write', 'gems', 'Gems', 'active')",
            &[],
        )
        .await
        .expect("insert currency");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) values \
             ('ent_pro', 'proj_ads_write', 'pro', 'Pro')",
            &[],
        )
        .await
        .expect("insert entitlement");
    client
        .execute(
            "insert into ad_reward_rules (id, project_id, name, enabled, position, app_id, \
             ad_unit_id, reward_item, kind, currency_code, amount, multiplier, entitlement_id, \
             duration_minutes, created_at, updated_at) values \
             ('rule_write_1', 'proj_ads_write', 'Gems', true, 0, null, null, null, \
             'virtual_currency', 'gems', 10, null, null, null, '2026-08-01T00:00:00Z', null), \
             ('rule_write_2', 'proj_ads_write', 'Pro access', true, 1, null, null, null, \
             'entitlement', null, null, null, 'pro', 1440, '2026-08-02T00:00:00Z', null)",
            &[],
        )
        .await
        .expect("insert write rules");
}

async fn seed_rules(client: &Client) {
    for (
        id,
        project,
        name,
        enabled,
        position,
        unit,
        item,
        kind,
        currency,
        amount,
        multiplier,
        entitlement,
        duration,
        created,
    ) in [
        (
            "rule_gems",
            "proj_ads",
            "Gems",
            true,
            0,
            Some("ca-app-pub-1/111"),
            Some("coins"),
            "virtual_currency",
            Some("gems"),
            Some(10),
            None,
            None,
            None,
            "2026-08-01T00:00:00Z",
        ),
        (
            "rule_pro",
            "proj_ads",
            "Pro day",
            true,
            1,
            None,
            None,
            "entitlement",
            None,
            None,
            None,
            Some("pro"),
            Some(1440),
            "2026-08-02T00:00:00Z",
        ),
        (
            "rule_off",
            "proj_ads",
            "Double gems",
            false,
            2,
            None,
            None,
            "virtual_currency",
            Some("gems"),
            None,
            Some(2.0),
            None,
            None,
            "2026-08-03T00:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into ad_reward_rules (id, project_id, name, enabled, position, app_id, \
                 ad_unit_id, reward_item, kind, currency_code, amount, multiplier, \
                 entitlement_id, duration_minutes, created_at, updated_at) \
                 values ($1, $2, $3, $4, $5, null, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                 '2026-08-04T00:00:00Z')",
                &[
                    &id,
                    &project,
                    &name,
                    &enabled,
                    &position,
                    &unit,
                    &item,
                    &kind,
                    &currency,
                    &amount,
                    &multiplier,
                    &entitlement,
                    &duration,
                    &ts(created),
                ],
            )
            .await
            .expect("insert rule");
    }
    client
        .execute(
            "insert into virtual_currencies (project_id, code, name, state) values \
             ('proj_ads', 'gems', 'Gems', 'active')",
            &[],
        )
        .await
        .expect("insert currency");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) values \
             ('ent_ads_pro', 'proj_ads', 'pro', 'Pro')",
            &[],
        )
        .await
        .expect("insert entitlement");
}

async fn seed_verifications(client: &Client) {
    for (id, created, status, failure, reward_item, amount, rewards) in [
        (
            "adrw_1",
            "2026-08-31T10:00:00Z",
            "verified",
            None,
            Some("coins"),
            Some(10),
            json!([{"type":"virtual_currency","code":"gems","amount":10}]),
        ),
        (
            "adrw_2",
            "2026-08-31T09:00:00Z",
            "failed",
            Some("unknown_ad_unit"),
            None,
            None,
            json!([]),
        ),
        (
            "adrw_3",
            "2026-08-31T08:00:00Z",
            "granting",
            None,
            Some("coins"),
            Some(5),
            json!([]),
        ),
    ] {
        client
            .execute(
                "insert into ad_reward_verifications (id, project_id, app_id, customer_id, \
                 app_user_id, client_transaction_id, network, network_transaction_id, ad_unit_id, \
                 impression_id, reward_item, reward_amount, status, failure_reason, rule_id, \
                 rewards, is_sandbox, occurred_at, created_at) values ($1, 'proj_ads', 'app_ads', \
                 null, 'user_a', $1, 'admob', $1, 'ca-app-pub-1/111', null, $2, $3, $4, $5, \
                 'rule_gems', $6, false, $7, $7)",
                &[
                    &id,
                    &reward_item,
                    &amount,
                    &status,
                    &failure,
                    &rewards,
                    &ts(created),
                ],
            )
            .await
            .expect("insert verification");
    }
}

async fn seed_attribution(client: &Client) {
    for (id, first, last) in [
        ("attr_1", "2026-08-15T00:00:00Z", "2026-08-16T00:00:00Z"),
        ("attr_2", "2026-08-20T00:00:00Z", "2026-08-26T00:00:00Z"),
        ("attr_3", "2026-08-22T00:00:00Z", "2026-08-23T00:00:00Z"),
        ("attr_old", "2026-07-01T00:00:00Z", "2026-07-02T00:00:00Z"),
    ] {
        client
            .execute(
                "insert into customers (id, project_id, original_app_user_id, first_seen, \
                 last_seen) values ($1, 'proj_attr', $1, $2, $3)",
                &[&id, &ts(first), &ts(last)],
            )
            .await
            .expect("insert attribution customer");
    }
    for (customer, media, campaign, ad_group, keyword, ad, creative) in [
        (
            "attr_1",
            Some("Meta"),
            Some("Summer"),
            Some("US"),
            Some("sale"),
            None::<&str>,
            None::<&str>,
        ),
        (
            "attr_2",
            Some("Meta"),
            Some("Summer"),
            Some("US"),
            Some("sale"),
            None::<&str>,
            None::<&str>,
        ),
        (
            "attr_old",
            Some("Google"),
            Some("Brand"),
            Some("EU"),
            None,
            None,
            None,
        ),
    ] {
        client
            .execute(
                "insert into customer_attribution (customer_id, project_id, media_source, \
                 campaign, ad_group, keyword, ad, creative) \
                 values ($1, 'proj_attr', $2, $3, $4, $5, $6, $7)",
                &[
                    &customer, &media, &campaign, &ad_group, &keyword, &ad, &creative,
                ],
            )
            .await
            .expect("insert attribution");
    }
    for (id, customer, kind, at, usd, stx) in [
        (
            "at_trial",
            "attr_1",
            "trial",
            "2026-08-15T08:00:00Z",
            0.0,
            "a1",
        ),
        (
            "at_purchase",
            "attr_1",
            "purchase",
            "2026-08-15T08:00:00Z",
            10.0,
            "a1",
        ),
        (
            "at_purchase2",
            "attr_2",
            "purchase",
            "2026-08-25T08:00:00Z",
            20.0,
            "a2",
        ),
        (
            "at_refund",
            "attr_2",
            "refund",
            "2026-08-26T08:00:00Z",
            -5.0,
            "a2r",
        ),
        (
            "at_purchase3",
            "attr_3",
            "purchase",
            "2026-08-22T08:00:00Z",
            5.0,
            "a3",
        ),
    ] {
        client
            .execute(
                "insert into transactions (id, project_id, customer_id, app_id, store, \
                 store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, \
                 revenue_usd) values ($1, 'proj_attr', $2, 'app_attr', 'app_store', $3, 'pro', \
                 $4, false, $5, $6)",
                &[&id, &customer, &stx, &kind, &ts(at), &usd],
            )
            .await
            .expect("insert attribution transaction");
    }
}

async fn seed_benchmarks(client: &Client) {
    client
        .execute(
            "update projects set benchmarks_share = true, benchmarks_category = 'gaming', \
             benchmarks_shared_at = '2026-08-01T00:00:00Z' where id = 'proj_bench'",
            &[],
        )
        .await
        .expect("share benchmarks");
    for (platform, country, metrics) in [
        (
            "all",
            "all",
            json!({
                "churn": {"value": 5.0, "sample": 100},
                "arpu": {"value": 2.0, "sample": 100},
                "price_monthly": {"value": 9.99, "sample": 30},
                "initial_conversion": {"value": null, "sample": 50},
            }),
        ),
        ("ios", "all", json!({"churn": {"value": 6.0, "sample": 60}})),
        ("all", "US", json!({"churn": {"value": 4.0, "sample": 40}})),
    ] {
        client
            .execute(
                "insert into benchmark_project_values (project_id, platform, country, category, \
                 metrics, computed_on, computed_at) values ('proj_bench', $1, $2, 'gaming', $3, \
                 '2026-08-31', '2026-08-31T02:00:00Z')",
                &[&platform, &country, &metrics],
            )
            .await
            .expect("insert benchmark values");
    }
    for (category, platform, country, metric, projects, p10, p25, p50, p75, p90) in [
        (
            "gaming",
            "all",
            "all",
            "churn",
            10,
            Some(2.0),
            3.0,
            4.0,
            6.0,
            Some(8.0),
        ),
        (
            "gaming",
            "all",
            "all",
            "arpu",
            15,
            Some(1.0),
            1.5,
            2.0,
            3.0,
            Some(4.0),
        ),
        (
            "gaming",
            "all",
            "all",
            "refund_rate",
            5,
            None,
            1.0,
            2.0,
            3.0,
            None,
        ),
        (
            "all",
            "all",
            "all",
            "churn",
            20,
            Some(1.0),
            2.0,
            3.0,
            5.0,
            Some(7.0),
        ),
        (
            "gaming",
            "ios",
            "all",
            "churn",
            10,
            Some(3.0),
            4.0,
            5.0,
            7.0,
            Some(9.0),
        ),
        (
            "gaming",
            "all",
            "US",
            "churn",
            10,
            Some(2.5),
            3.5,
            4.5,
            6.5,
            Some(8.5),
        ),
        (
            "travel",
            "all",
            "all",
            "churn",
            10,
            Some(1.0),
            2.0,
            3.0,
            4.0,
            Some(5.0),
        ),
    ] {
        client
            .execute(
                "insert into benchmark_aggregates (category, platform, country, metric, projects, \
                 p10, p25, p50, p75, p90, computed_on) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, '2026-08-31')",
                &[
                    &category, &platform, &country, &metric, &projects, &p10, &p25, &p50, &p75,
                    &p90,
                ],
            )
            .await
            .expect("insert aggregate");
    }
    client
        .execute(
            "insert into benchmark_runs (day, started_at, aggregated_at, projects, groups) \
             values ('2026-08-31', '2026-08-31T02:00:00Z', '2026-08-31T02:05:00Z', 1, 7)",
            &[],
        )
        .await
        .expect("insert run");

    // A project with real data for the compute path (small minimum samples in the test state).
    for (id, first, platform) in [
        ("bd_1", "2026-01-01T00:00:00Z", "iOS"),
        ("bd_2", "2026-01-05T00:00:00Z", "Android"),
    ] {
        client
            .execute(
                "insert into customers (id, project_id, original_app_user_id, first_seen, \
                 last_seen, last_seen_platform) values ($1, 'proj_bench_data', $1, $2, $2, $3)",
                &[&id, &ts(first), &platform],
            )
            .await
            .expect("insert benchmark customer");
    }
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) \
             values ('app_bd', 'proj_bench_data', 'Bench data', 'app_store', 'appl_bd_test')",
            &[],
        )
        .await
        .expect("insert benchmark app");
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, duration) \
             values ('bd_prod', 'proj_bench_data', 'app_bd', 'pro', 'subscription', 'P1M')",
            &[],
        )
        .await
        .expect("insert benchmark product");
    for (id, customer, at, usd) in [
        ("bd_tx1", "bd_1", "2026-01-02T00:00:00Z", 10.0),
        ("bd_tx2", "bd_2", "2026-08-01T00:00:00Z", 10.0),
    ] {
        client
            .execute(
                "insert into transactions (id, project_id, customer_id, app_id, store, \
                 store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, \
                 revenue_usd) values ($1, 'proj_bench_data', $2, 'app_bd', 'app_store', $1, 'pro', \
                 'purchase', false, $3, $4)",
                &[&id, &customer, &ts(at), &usd],
            )
            .await
            .expect("insert benchmark transaction");
    }
    for (customer, day) in [
        ("bd_1", "2026-01-15"),
        ("bd_1", "2026-02-15"),
        ("bd_2", "2026-08-15"),
        ("bd_2", "2026-08-16"),
    ] {
        client
            .execute(
                "insert into customer_activity (project_id, customer_id, day) \
                 values ('proj_bench_data', $1, $2)",
                &[&customer, &day],
            )
            .await
            .expect("insert benchmark activity");
    }
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&body).unwrap())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

const ADMIN: Option<&str> = Some("fr_session=sess_admin");

async fn get(router: &Router, path: &str) -> (StatusCode, Value) {
    call(router, "GET", path, ADMIN, None, None).await
}

async fn post(router: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(router, "POST", path, ADMIN, None, Some(body)).await
}

async fn delete(router: &Router, path: &str) -> (StatusCode, Value) {
    call(router, "DELETE", path, ADMIN, None, None).await
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ads_attribution_and_benchmarks_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed_auth(&client).await;
    seed_ads(&client).await;
    seed_attribution(&client).await;
    seed_benchmarks(&client).await;
    drop(client);

    let mut minimum = HashMap::new();
    for id in [
        "initial_conversion",
        "trial_conversion",
        "conversion_to_paying",
        "churn",
        "refund_rate",
        "ltv_per_customer",
        "ltv_per_paying_customer",
        "arpu",
        "price_monthly",
        "price_annual",
    ] {
        minimum.insert(id.to_owned(), 0);
    }
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_api_url(Some("https://api.example.test".to_owned()))
            .with_benchmarks(true)
            .with_benchmark_options(Some(BenchmarkOptions {
                k: None,
                k_deciles: None,
                min_sample: minimum,
            })),
    );

    // 1. Ads Overview, 7 days: the full document.
    let (status, overview) = get(&router, "/v2/projects/proj_ads/ads/overview?range=7d").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(
        overview,
        json!({
            "object": "ads_overview",
            "currency": "USD",
            "range": "7d",
            "environment": "production",
            "app_id": null,
            "start_date": "2026-08-26",
            "end_date": "2026-09-01",
            "has_ad_events": true,
            "totals": {
                "ad_revenue": 11.64,
                "impressions": 9,
                "ecpm": 1292.83,
                "clicks": 1,
                "ctr": 0.1111,
                "loaded": 4,
                "failed_to_load": 2,
                "fill_rate": 0.6667,
                "revenue_events": 7,
                "ad_customers": 4,
                "subscription_revenue": 14.99,
                "total_revenue": 26.63,
                "ad_share": 0.4371
            },
            "previous": {
                "ad_revenue": 3,
                "impressions": 1,
                "ecpm": 3000,
                "clicks": 0,
                "ctr": 0,
                "loaded": 0,
                "failed_to_load": 0,
                "fill_rate": null,
                "revenue_events": 1,
                "subscription_revenue": 3
            },
            "series": [
                {"date": "2026-08-26", "ad_revenue": 0, "impressions": 0, "ecpm": null, "clicks": 0, "subscription_revenue": 2},
                {"date": "2026-08-27", "ad_revenue": 0, "impressions": 0, "ecpm": null, "clicks": 0, "subscription_revenue": 0},
                {"date": "2026-08-28", "ad_revenue": 0, "impressions": 0, "ecpm": null, "clicks": 0, "subscription_revenue": 0},
                {"date": "2026-08-29", "ad_revenue": 0, "impressions": 1, "ecpm": 0, "clicks": 0, "subscription_revenue": 0},
                {"date": "2026-08-30", "ad_revenue": 1.14, "impressions": 2, "ecpm": 567.75, "clicks": 0, "subscription_revenue": 0},
                {"date": "2026-08-31", "ad_revenue": 2.5, "impressions": 3, "ecpm": 833.33, "clicks": 1, "subscription_revenue": 0},
                {"date": "2026-09-01", "ad_revenue": 8, "impressions": 3, "ecpm": 2666.67, "clicks": 0, "subscription_revenue": 12.99}
            ],
            "by_network": [
                {"key": "admob", "ad_revenue": 9.5, "impressions": 5, "ecpm": 1900, "clicks": 1, "share": 0.8162},
                {"key": "unity", "ad_revenue": 1.14, "impressions": 1, "ecpm": 1135.5, "clicks": 0, "share": 0.0979},
                {"key": "applovin", "ad_revenue": 1, "impressions": 2, "ecpm": 500, "clicks": 0, "share": 0.0859},
                {"key": "zzz_net", "ad_revenue": 0, "impressions": 1, "ecpm": 0, "clicks": 0, "share": 0}
            ],
            "by_format": [
                {"key": "banner", "ad_revenue": 8, "impressions": 4, "ecpm": 2000, "clicks": 0, "share": 0.6873},
                {"key": "rewarded", "ad_revenue": 2.5, "impressions": 4, "ecpm": 625, "clicks": 1, "share": 0.2148},
                {"key": "interstitial", "ad_revenue": 1.14, "impressions": 1, "ecpm": 1135.5, "clicks": 0, "share": 0.0979}
            ],
            "by_placement": [
                {"key": "", "ad_revenue": 9.14, "impressions": 5, "ecpm": 1827.1, "clicks": 0, "share": 0.7852},
                {"key": "level_end", "ad_revenue": 2.5, "impressions": 4, "ecpm": 625, "clicks": 1, "share": 0.2148}
            ],
            "by_ad_unit": [
                {"key": "", "ad_revenue": 9.14, "impressions": 5, "ecpm": 1827.1, "clicks": 0, "share": 0.7852, "name": null, "unit_format": null},
                {"key": "ca-app-pub-1/111", "ad_revenue": 2.5, "impressions": 4, "ecpm": 625, "clicks": 1, "share": 0.2148, "name": "Rewarded core", "unit_format": "rewarded"}
            ],
            "by_mediator": [
                {"key": "", "ad_revenue": 8.14, "impressions": 3, "ecpm": 2711.83, "clicks": 0, "share": 0.6993},
                {"key": "admob", "ad_revenue": 2.5, "impressions": 4, "ecpm": 625, "clicks": 1, "share": 0.2148},
                {"key": "max", "ad_revenue": 1, "impressions": 2, "ecpm": 500, "clicks": 0, "share": 0.0859}
            ],
            "unconverted": [{"currency": "ZZZ", "amount": 0.5}],
            "ad_units_loaded": 2
        })
    );

    // 2. The app filter and the sandbox switch.
    let (status, app_filtered) = get(
        &router,
        "/v2/projects/proj_ads/ads/overview?range=7d&app_id=app_ads",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{app_filtered}");
    assert_eq!(app_filtered["totals"]["ad_revenue"], json!(4.64));
    let (status, all_apps) = get(&router, "/v2/projects/proj_ads/ads/overview?range=7d").await;
    assert_eq!(status, StatusCode::OK, "{all_apps}");
    assert_eq!(all_apps["totals"]["ad_revenue"], json!(11.64));
    assert_eq!(all_apps["app_id"], Value::Null);
    let (status, sandbox) = get(
        &router,
        "/v2/projects/proj_ads/ads/overview?range=7d&environment=sandbox",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sandbox}");
    assert_eq!(sandbox["totals"]["ad_revenue"], json!(5));
    assert_eq!(sandbox["totals"]["subscription_revenue"], json!(5));
    assert_eq!(sandbox["totals"]["ad_share"], json!(0.5));

    // 3. AdMob: the connection, hints, ad units and callback URLs.
    let (status, admob) = get(&router, "/v2/projects/proj_ads/ads/admob").await;
    assert_eq!(status, StatusCode::OK, "{admob}");
    assert_eq!(
        admob,
        json!({
            "object": "admob_connection",
            "connected": true,
            "oauth_client": "project",
            "client_id": "123.apps.googleusercontent.com",
            "client_secret": {"configured": true, "hint": "wxyz"},
            "connected_at": 1_788_000_000_000i64,
            "accounts": [{"id": "pub-1", "currency": "USD"}],
            "last_sync_at": 1_788_000_000_000i64,
            "last_sync_error": "Google answered HTTP 500.",
            "ad_units": [
                {"ad_unit_id": "ca-app-pub-1/222", "name": "Banner top", "format": "banner", "account_id": "pub-1", "app_id": "app-1", "updated_at": 1_788_134_400_000i64},
                {"ad_unit_id": "ca-app-pub-1/111", "name": "Rewarded core", "format": "rewarded", "account_id": "pub-1", "app_id": "app-1", "updated_at": 1_788_134_400_000i64}
            ],
            "redirect_uri": "https://api.example.test/v1/ads/admob/oauth/callback",
            "ssv_callback_url": "https://api.example.test/v1/ads/admob/ssv"
        })
    );
    // The request origin is what `publicOrigin` reads without a forwarded host.
    assert_eq!(
        admob["redirect_uri"],
        json!("https://api.example.test/v1/ads/admob/oauth/callback")
    );

    // 4. Reward rules: the ordered list.
    let (status, rules) = get(&router, "/v2/projects/proj_ads/ads/reward_rules").await;
    assert_eq!(status, StatusCode::OK, "{rules}");
    assert_eq!(
        rules,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "ad_reward_rule", "id": "rule_gems", "name": "Gems", "enabled": true,
                    "position": 0, "app_id": null, "ad_unit_id": "ca-app-pub-1/111",
                    "reward_item": "coins", "kind": "virtual_currency", "currency_code": "gems",
                    "amount": 10, "multiplier": null, "entitlement_id": null,
                    "duration_minutes": null, "created_at": 1_785_542_400_000i64,
                    "updated_at": 1_785_801_600_000i64
                },
                {
                    "object": "ad_reward_rule", "id": "rule_pro", "name": "Pro day", "enabled": true,
                    "position": 1, "app_id": null, "ad_unit_id": null, "reward_item": null,
                    "kind": "entitlement", "currency_code": null, "amount": null,
                    "multiplier": null, "entitlement_id": "pro", "duration_minutes": 1440,
                    "created_at": 1_785_628_800_000i64, "updated_at": 1_785_801_600_000i64
                },
                {
                    "object": "ad_reward_rule", "id": "rule_off", "name": "Double gems",
                    "enabled": false, "position": 2, "app_id": null, "ad_unit_id": null,
                    "reward_item": null, "kind": "virtual_currency", "currency_code": "gems",
                    "amount": null, "multiplier": 2, "entitlement_id": null,
                    "duration_minutes": null, "created_at": 1_785_715_200_000i64,
                    "updated_at": 1_785_801_600_000i64
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_ads/ads/reward_rules"
        })
    );

    // 5. Reward rules: create defaults, then update, reorder and delete on the write project.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules",
        json!({"name": " Coins ", "kind": "virtual_currency", "currency_code": "gems", "amount": 25}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["name"], json!("Coins"));
    assert_eq!(created["position"], json!(2));
    assert_eq!(created["enabled"], json!(true));
    assert_eq!(created["kind"], json!("virtual_currency"));
    assert_eq!(created["currency_code"], json!("gems"));
    assert_eq!(created["amount"], json!(25));
    let created_id = created["id"].as_str().unwrap().to_owned();
    assert!(created_id.starts_with("adrr_"));
    let (status, updated) = post(
        &router,
        &format!("/v2/projects/proj_ads_write/ads/reward_rules/{created_id}"),
        json!({"kind": "entitlement", "entitlement_id": "pro", "duration_minutes": 60}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    // Switching kind clears the currency fields.
    assert_eq!(updated["kind"], json!("entitlement"));
    assert_eq!(updated["currency_code"], Value::Null);
    assert_eq!(updated["amount"], Value::Null);
    assert_eq!(updated["multiplier"], Value::Null);
    assert_eq!(updated["entitlement_id"], json!("pro"));
    assert_eq!(updated["duration_minutes"], json!(60));
    let (status, reordered) = post(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules/actions/reorder",
        json!({"rule_ids": [created_id, "rule_write_2", "rule_write_1"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reordered}");
    let names: Vec<&str> = reordered["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["Coins", "Pro access", "Gems"]);
    let (status, deleted) = delete(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules/rule_write_2",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["id"], json!("rule_write_2"));
    assert_eq!(deleted["deleted_at"], json!(NOW_MS));

    // 6. Reward rules: every rejection message.
    for (body, param, message) in [
        (json!({}), "name", "name: Required"),
        (
            json!({"name": "  "}),
            "name",
            "name: String must contain at least 1 character(s)",
        ),
        (json!({"name": "x"}), "kind", "kind: Required"),
        (
            json!({"name": "x", "kind": "coins"}),
            "kind",
            "kind: Invalid enum value. Expected 'virtual_currency' | 'entitlement', received 'coins'",
        ),
        (
            json!({"name": "x", "kind": "virtual_currency", "extra": 1}),
            "",
            "Unrecognized key(s) in object: 'extra'",
        ),
        (
            json!({"name": "x", "kind": "virtual_currency", "currency_code": "gems", "amount": 1.5}),
            "amount",
            "amount: Expected integer, received float",
        ),
        (
            json!({"name": "x", "kind": "virtual_currency", "currency_code": "gems", "amount": 0}),
            "amount",
            "amount: Number must be greater than or equal to 1",
        ),
    ] {
        let (status, error) = post(
            &router,
            "/v2/projects/proj_ads_write/ads/reward_rules",
            body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        if param.is_empty() {
            assert!(error.get("param").is_none(), "{error}");
        } else {
            assert_eq!(error["param"], json!(param), "{error}");
        }
        assert_eq!(error["message"], json!(message), "{error}");
    }
    // References.
    let (status, error) = post(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules",
        json!({"name": "x", "kind": "virtual_currency", "currency_code": "nope", "amount": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error["message"],
        json!("currency_code: no in-app currency nope in this project.")
    );
    let (status, error) = post(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules",
        json!({"name": "x", "kind": "virtual_currency", "currency_code": "gems"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error["message"],
        json!("amount: set a fixed amount, or a multiplier of the network's reward amount.")
    );
    let (status, error) = post(
        &router,
        "/v2/projects/proj_ads_write/ads/reward_rules",
        json!({"name": "x", "kind": "entitlement", "entitlement_id": "pro"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error["message"],
        json!("duration_minutes: how long the entitlement lasts, in minutes.")
    );
    // Reorder must list every rule once.
    for ids in [
        json!([]),
        json!(["rule_write_1"]),
        json!(["rule_write_1", "rule_write_1", "rule_gems"]),
    ] {
        let (status, error) = post(
            &router,
            "/v2/projects/proj_ads_write/ads/reward_rules/actions/reorder",
            json!({"rule_ids": ids}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert_eq!(error["param"], json!("rule_ids"));
        assert_eq!(
            error["message"],
            json!("rule_ids: list every rule of the project exactly once.")
        );
    }
    // A rule of another project is the shared 404 before the body is read.
    let (status, error) = post(
        &router,
        "/v2/projects/proj_ads/ads/reward_rules/rule_missing",
        json!({"name": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error["message"], json!("Reward rule not found."));

    // 7. The ledger: shapes, `granting` as `pending`, pagination.
    let (status, ledger) = get(
        &router,
        "/v2/projects/proj_ads/ads/reward_verifications?limit=2",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ledger}");
    assert_eq!(
        ledger,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "ad_reward_verification", "id": "adrw_1", "app_id": "app_ads",
                    "app_user_id": "user_a", "client_transaction_id": "adrw_1", "network": "admob",
                    "network_transaction_id": "adrw_1", "ad_unit_id": "ca-app-pub-1/111",
                    "impression_id": null, "reward_item": "coins", "reward_amount": 10,
                    "status": "verified", "failure_reason": null, "failure_message": null,
                    "rule_id": "rule_gems",
                    "rewards": [{"type": "virtual_currency", "code": "gems", "amount": 10}],
                    "is_sandbox": false, "occurred_at": 1_788_170_400_000i64,
                    "created_at": 1_788_170_400_000i64
                },
                {
                    "object": "ad_reward_verification", "id": "adrw_2", "app_id": "app_ads",
                    "app_user_id": "user_a", "client_transaction_id": "adrw_2", "network": "admob",
                    "network_transaction_id": "adrw_2", "ad_unit_id": "ca-app-pub-1/111",
                    "impression_id": null, "reward_item": null, "reward_amount": null,
                    "status": "failed", "failure_reason": "unknown_ad_unit",
                    "failure_message": "The callback's ad unit is not one of this project's. \
                     Connect AdMob, or name the ad unit on a reward rule.",
                    "rule_id": "rule_gems", "rewards": [], "is_sandbox": false,
                    "occurred_at": 1_788_166_800_000i64, "created_at": 1_788_166_800_000i64
                }
            ],
            "next_page": "/v2/projects/proj_ads/ads/reward_verifications?limit=2&starting_after=adrw_2",
            "url": "/v2/projects/proj_ads/ads/reward_verifications"
        })
    );
    let (status, page2) = get(
        &router,
        "/v2/projects/proj_ads/ads/reward_verifications?limit=2&starting_after=adrw_2",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
    assert_eq!(page2["items"][0]["id"], json!("adrw_3"));
    assert_eq!(page2["items"][0]["status"], json!("pending"));
    assert_eq!(page2["next_page"], Value::Null);
    let (status, pending) = get(
        &router,
        "/v2/projects/proj_ads/ads/reward_verifications?status=pending",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pending}");
    assert_eq!(pending["items"].as_array().unwrap().len(), 1);
    let (status, error) = get(
        &router,
        "/v2/projects/proj_ads/ads/reward_verifications?starting_after=nope",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error["message"],
        json!("starting_after does not match an object in this list.")
    );
    let (status, error) = get(
        &router,
        "/v2/projects/proj_ads/ads/reward_verifications?status=ok",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["param"], json!("status"));

    // 8. Apple Search Ads: names, revenue, paying customers, sort.
    let (status, apple) = get(
        &router,
        "/v2/projects/proj_ads/ads/apple_search_ads/report?range=28d",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{apple}");
    assert_eq!(
        apple,
        json!({
            "object": "apple_search_ads_report",
            "range": "28d",
            "start_date": "2026-08-05",
            "currency": "USD",
            "campaigns": [
                {"campaign_id": "111", "name": "Prospecting", "customers": 2, "paying_customers": 1, "revenue": 14.98, "revenue_per_customer": 7.49},
                {"campaign_id": "222", "name": "Retargeting", "customers": 1, "paying_customers": 0, "revenue": 0, "revenue_per_customer": 0}
            ],
            "names_loaded": 2,
            "last_sync_at": 1_788_000_000_000i64,
            "last_sync_error": null
        })
    );

    // 9. Attribution: the campaign report.
    let (status, report) = get(
        &router,
        "/v2/projects/proj_attr/attribution/report?group_by=campaign&start_date=2026-08-15&end_date=2026-08-31",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(
        report,
        json!({
            "object": "attribution_report",
            "group_by": "campaign",
            "media_source": null,
            "environment": "production",
            "currency": "USD",
            "start_date": "2026-08-15",
            "end_date": "2026-08-31",
            "computed_at": NOW_MS,
            "dimensions": ["media_source", "campaign", "ad_group", "keyword"],
            "media_sources": ["Google", "Meta"],
            "rows": [
                {
                    "object": "attribution_report_row", "key": "Summer", "customers": 2,
                    "trial_starts": 1, "paying_customers": 2, "conversion_to_paying": 100,
                    "revenue_day_0": 10, "revenue_day_7": 25, "revenue_day_30": 25,
                    "revenue_to_date": 25, "revenue_per_customer": 12.5,
                    "revenue_per_paying_customer": 12.5, "day_7_incomplete": false,
                    "day_30_incomplete": true, "label": "Summer"
                },
                {
                    "object": "attribution_report_row", "key": "", "customers": 1,
                    "trial_starts": 0, "paying_customers": 1, "conversion_to_paying": 100,
                    "revenue_day_0": 5, "revenue_day_7": 5, "revenue_day_30": 5,
                    "revenue_to_date": 5, "revenue_per_customer": 5,
                    "revenue_per_paying_customer": 5, "day_7_incomplete": false,
                    "day_30_incomplete": true, "label": "No attribution"
                }
            ],
            "total": {
                "object": "attribution_report_row", "key": "total", "customers": 3,
                "trial_starts": 1, "paying_customers": 3, "conversion_to_paying": 100,
                "revenue_day_0": 15, "revenue_day_7": 30, "revenue_day_30": 30,
                "revenue_to_date": 30, "revenue_per_customer": 10,
                "revenue_per_paying_customer": 10, "day_7_incomplete": false,
                "day_30_incomplete": true, "label": "Total"
            }
        })
    );
    // Grouped by media source, filtered to Meta.
    let (status, by_source) = get(
        &router,
        "/v2/projects/proj_attr/attribution/report?group_by=media_source&start_date=2026-08-15&end_date=2026-08-31&media_source=Meta",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{by_source}");
    assert_eq!(by_source["rows"].as_array().unwrap().len(), 1);
    assert_eq!(by_source["rows"][0]["key"], json!("Meta"));
    assert_eq!(by_source["rows"][0]["customers"], json!(2));
    assert_eq!(by_source["total"]["customers"], json!(2));
    // "No attribution" is the empty media source.
    let (status, no_attr) = get(
        &router,
        "/v2/projects/proj_attr/attribution/report?group_by=media_source&start_date=2026-08-15&end_date=2026-08-31&media_source=No+attribution",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{no_attr}");
    assert_eq!(no_attr["rows"].as_array().unwrap().len(), 1);
    assert_eq!(no_attr["rows"][0]["key"], json!(""));

    // 10. Attribution: parameter rules.
    for (query, param, message) in [
        (
            "group_by=ad",
            "group_by",
            "group_by must be one of media_source, campaign, ad_group, keyword.",
        ),
        (
            "start_date=2026-9-01",
            "start_date",
            "start_date must be a date such as 2026-01-31.",
        ),
        (
            "end_date=2026-08-01&start_date=2026-08-31",
            "end_date",
            "end_date must not be before start_date.",
        ),
        (
            "start_date=2020-01-01&end_date=2026-08-31",
            "start_date",
            "The range can be at most 3 years.",
        ),
        (
            "environment=staging",
            "environment",
            "environment must be production or sandbox.",
        ),
    ] {
        let (status, error) = get(
            &router,
            &format!("/v2/projects/proj_attr/attribution/report?{query}"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {error}");
        assert_eq!(error["param"], json!(param), "{query}");
        assert_eq!(error["message"], json!(message), "{query}");
    }

    // 11. Benchmarks: the full read.
    let (status, benchmarks) = get(&router, "/v2/projects/proj_bench/benchmarks").await;
    assert_eq!(status, StatusCode::OK, "{benchmarks}");
    assert_eq!(benchmarks["object"], json!("benchmarks"));
    assert_eq!(benchmarks["available"], json!(true));
    assert_eq!(
        benchmarks["settings"],
        json!({"share": true, "category": "gaming", "shared_at": 1_785_542_400_000i64})
    );
    assert_eq!(benchmarks["last_computed_at"], json!(1_788_141_900_000i64));
    assert_eq!(benchmarks["next_run_at"], json!(1_788_314_400_000i64));
    assert_eq!(benchmarks["k_anonymity"], json!(10));
    assert_eq!(
        benchmarks["window"],
        json!({"start_date": "2025-09-01", "end_date": "2026-08-31"})
    );
    assert_eq!(benchmarks["categories"].as_array().unwrap().len(), 12);
    assert_eq!(benchmarks["metrics_catalog"].as_array().unwrap().len(), 10);
    assert_eq!(
        benchmarks["peer_group"],
        json!({"category": "gaming", "platform": "all", "country": "all", "projects": 15})
    );
    assert_eq!(benchmarks["own_computed_at"], json!(1_788_141_600_000i64));
    assert_eq!(benchmarks["opportunity"], json!("churn"));
    assert_eq!(
        benchmarks["options"],
        json!({"countries": ["US"], "platforms": ["all", "ios", "android"]})
    );
    let metrics = benchmarks["metrics"].as_array().unwrap();
    assert_eq!(metrics.len(), 10);
    let churn = metrics.iter().find(|row| row["metric"] == "churn").unwrap();
    assert_eq!(churn["value"], json!(5));
    assert_eq!(churn["sample"], json!(100));
    assert_eq!(churn["percentile"], json!(63));
    assert_eq!(churn["standing"], json!("below_median"));
    assert_eq!(
        churn["peers"],
        json!({"projects": 10, "p10": 2, "p25": 3, "p50": 4, "p75": 6, "p90": 8})
    );
    assert_eq!(churn["definition"]["display_name"], json!("Monthly churn"));
    let arpu = metrics.iter().find(|row| row["metric"] == "arpu").unwrap();
    assert_eq!(arpu["percentile"], json!(50));
    assert_eq!(arpu["standing"], json!("above_median"));
    let refund = metrics
        .iter()
        .find(|row| row["metric"] == "refund_rate")
        .unwrap();
    assert_eq!(
        refund["peers"],
        Value::Null,
        "a group under k is never shown"
    );
    let price = metrics
        .iter()
        .find(|row| row["metric"] == "price_monthly")
        .unwrap();
    assert_eq!(price["value"], json!(9.99));
    assert_eq!(price["sample"], json!(30));
    assert_eq!(price["percentile"], Value::Null);

    // Platform/ios picks the iOS own slice and the iOS peer group.
    let (status, ios) = get(&router, "/v2/projects/proj_bench/benchmarks?platform=ios").await;
    assert_eq!(status, StatusCode::OK, "{ios}");
    assert_eq!(ios["peer_group"]["platform"], json!("ios"));
    assert_eq!(ios["peer_group"]["projects"], json!(10));
    let ios_churn = ios["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["metric"] == "churn")
        .unwrap();
    assert_eq!(ios_churn["value"], json!(6));
    assert_eq!(ios_churn["peers"]["p50"], json!(5));
    // Category "all" resolves the published all-categories group.
    let (status, all_categories) =
        get(&router, "/v2/projects/proj_bench/benchmarks?category=all").await;
    assert_eq!(status, StatusCode::OK, "{all_categories}");
    assert_eq!(all_categories["peer_group"]["category"], json!("all"));
    // An unknown category falls back to the project's.
    let (status, fallback) = get(&router, "/v2/projects/proj_bench/benchmarks?category=nope").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fallback["peer_group"]["category"], json!("gaming"));

    // 12. Benchmarks settings read and the admin-only write.
    let (status, settings) = get(&router, "/v2/projects/proj_bench/benchmarks/settings").await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(
        settings,
        json!({
            "object": "benchmark_settings", "available": true, "share": true,
            "category": "gaming", "shared_at": 1_785_542_400_000i64
        })
    );
    let (status, error) = post(
        &router,
        "/v2/projects/proj_bench/benchmarks/settings",
        json!({"share": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{error}");
    assert_eq!(error["share"], json!(false));
    assert_eq!(error["shared_at"], Value::Null);
    // Fewer than k projects share now: the aggregate rebuild removed the groups.
    let (status, after_opt_out) = get(&router, "/v2/projects/proj_bench/benchmarks").await;
    assert_eq!(status, StatusCode::OK, "{after_opt_out}");
    assert_eq!(after_opt_out["peer_group"], Value::Null);
    assert_eq!(after_opt_out["metrics"], json!([]));
    assert_eq!(after_opt_out["options"], Value::Null);

    // Turning sharing on for an empty project computes its own (all-null) values.
    let (status, shared) = post(
        &router,
        "/v2/projects/proj_bench_write/benchmarks/settings",
        json!({"share": true, "category": "gaming"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{shared}");
    assert_eq!(shared["share"], json!(true));
    assert_eq!(shared["category"], json!("gaming"));
    assert_eq!(shared["shared_at"], json!(NOW_MS));
    let (status, empty) = get(&router, "/v2/projects/proj_bench_write/benchmarks").await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["peer_group"]["projects"], Value::Null);
    assert_eq!(empty["own_computed_at"], json!(NOW_MS));
    assert_eq!(empty["metrics"].as_array().unwrap().len(), 10);
    assert!(
        empty["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["value"].is_null())
    );
    // A project with real data: the synchronous compute stores the chart values.
    let (status, shared_data) = post(
        &router,
        "/v2/projects/proj_bench_data/benchmarks/settings",
        json!({"share": true, "category": "gaming"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{shared_data}");
    let (status, computed) = get(&router, "/v2/projects/proj_bench_data/benchmarks").await;
    assert_eq!(status, StatusCode::OK, "{computed}");
    let metric = |id: &str| {
        computed["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["metric"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(computed["own_computed_at"], json!(NOW_MS));
    assert_eq!(metric("initial_conversion")["value"], json!(50));
    assert_eq!(metric("initial_conversion")["sample"], json!(2));
    assert_eq!(metric("conversion_to_paying")["value"], json!(50));
    assert_eq!(metric("ltv_per_customer")["value"], json!(5));
    assert_eq!(metric("ltv_per_paying_customer")["value"], json!(10));
    assert_eq!(metric("price_monthly")["value"], json!(10));
    assert_eq!(metric("price_monthly")["sample"], json!(2));
    assert_eq!(metric("price_annual")["value"], Value::Null);
    assert_eq!(metric("arpu")["value"], json!(5));
    assert_eq!(metric("trial_conversion")["value"], Value::Null);
    // A non-admin cannot change sharing.
    let (status, error) = call(
        &router,
        "POST",
        "/v2/projects/proj_ads/benchmarks/settings",
        Some("fr_session=sess_viewer"),
        None,
        Some(json!({"share": true, "category": "gaming"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(
        error["message"],
        json!("Only project admins can change benchmark sharing.")
    );
    // A category is required to share.
    let (status, error) = post(
        &router,
        "/v2/projects/proj_ads/benchmarks/settings",
        json!({"share": true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["param"], json!("category"));
    assert_eq!(
        error["message"],
        json!("category: pick the app's category to share benchmarks.")
    );
    // A self-hosted server answers `available: false` and refuses the write.
    let self_hosted = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let (status, off) = call(
        &self_hosted,
        "GET",
        "/v2/projects/proj_bench/benchmarks",
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert_eq!(
        off,
        json!({
            "object": "benchmarks", "available": false,
            "reason": "Benchmarks are a FullRevenue Cloud feature. A self-hosted server shares nothing."
        })
    );
    let (status, error) = call(
        &self_hosted,
        "POST",
        "/v2/projects/proj_bench/benchmarks/settings",
        ADMIN,
        None,
        Some(json!({"share": true, "category": "gaming"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(
        error["message"],
        json!("Benchmarks are a FullRevenue Cloud feature.")
    );

    // 13. Ads parameter errors.
    for (query, param, message) in [
        (
            "range=1d",
            "range",
            "range must be one of 7d, 28d, 90d, 12m.",
        ),
        (
            "environment=staging",
            "environment",
            "environment must be production or sandbox.",
        ),
    ] {
        let (status, error) = get(
            &router,
            &format!("/v2/projects/proj_ads/ads/overview?{query}"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {error}");
        assert_eq!(error["param"], json!(param));
        assert_eq!(error["message"], json!(message));
    }

    // 14. Disconnect AdMob: tokens and ad units go, the view stays.
    let (status, detached) = delete(&router, "/v2/projects/proj_ads/ads/admob").await;
    assert_eq!(status, StatusCode::OK, "{detached}");
    assert_eq!(detached["connected"], json!(false));
    assert_eq!(detached["ad_units"], json!([]));
    assert_eq!(
        detached["client_secret"],
        json!({"configured": false, "hint": null})
    );
    assert_eq!(detached["accounts"], json!([]));

    // 15. Auth: roles, keys, outsiders and the missing key.
    for cookie in ["fr_session=sess_admin", "fr_session=sess_viewer"] {
        let (status, _) = call(
            &router,
            "GET",
            "/v2/projects/proj_ads/ads/overview",
            Some(cookie),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{cookie}");
    }
    let (status, error) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        Some("fr_session=sess_member"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(
        error["message"],
        json!("Your role in this project (member) does not allow this. Ask a project admin.")
    );
    let (status, error) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        Some("fr_session=sess_outsider"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["message"], json!("Project not found."));
    for cookie in [
        None,
        Some("fr_session=sess_expired"),
        Some("fr_session=unknown"),
    ] {
        let (status, error) = call(
            &router,
            "GET",
            "/v2/projects/proj_ads/ads/overview",
            cookie,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(
            error["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>.")
        );
    }
    let (status, _) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        None,
        Some("Bearer sk_read_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, error) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        None,
        Some("Bearer sk_none_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(
        error["message"],
        json!("This API key is missing the permission(s): charts_metrics:overview:read.")
    );
    let (status, error) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        None,
        Some("Bearer sk_oth_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["message"], json!("Project not found."));
    // A key with the integration scope writes rules but cannot read the overview.
    let (status, _) = call(
        &router,
        "POST",
        "/v2/projects/proj_ads_write/ads/reward_rules",
        None,
        Some("Bearer sk_arw_test"),
        Some(json!({"name": "By key", "kind": "virtual_currency", "currency_code": "gems", "amount": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, error) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads_write/ads/overview",
        None,
        Some("Bearer sk_arw_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(
        error["message"],
        json!("This API key is missing the permission(s): charts_metrics:overview:read.")
    );
    // The attribution route needs the charts scope, which the read key has.
    let (status, _) = call(
        &router,
        "GET",
        "/v2/projects/proj_attr/attribution/report?start_date=2026-08-15&end_date=2026-08-31",
        None,
        Some("Bearer sk_read_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another project's key");
    let (status, _) = call(
        &router,
        "GET",
        "/v2/projects/proj_ads/ads/overview",
        None,
        Some("Bearer appl_ads_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
