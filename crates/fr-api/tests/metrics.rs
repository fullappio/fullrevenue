//! The Overview metrics routes against a real database:
//! `GET /v2/projects/{project_id}/metrics/overview` and `.../metrics/history`.
//!
//! It opens a temp SQLite file with the generated schema, seeds three projects with a fixed clock
//! (`2026-09-01T12:00:00Z`) and calls the axum router with `tower::ServiceExt::oneshot` exactly
//! like the Worker adapter will.
//!
//! What it proves, against golden JSON:
//! - the six cards: active trials, active subscriptions, MRR (chart-engine table, catalog duration
//!   then period fallback, `price_usd` then USD `price_amount`), 28-day revenue (refunds negative),
//!   new and active customers;
//! - the sandbox switch: subscriptions and revenue follow it, the customer cards do not;
//! - the history: one point per UTC day, deltas against the previous window, today's point is the
//!   live card, trials/subscriptions/MRR rebuilt from transactions (refunds cut a period short, a
//!   reversal gives it back), `active_users` has no series, 7/28/90/365 days;
//! - the parameter rules (`currency`, `environment`, `metric`, `days`, `Number()` parsing);
//! - the auth: `fr_session` cookie → session row → membership, an expired session, a non-member
//!   (404), a role outside viewer/developer/admin (403), a secret key with the scope, one without,
//!   another project's key (404), a public app key (403) and an unknown key (401).

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Seeding --------------------------------------------------------------------------------

struct Sub<'a> {
    id: &'a str,
    project: &'a str,
    customer: &'a str,
    app: &'a str,
    store: &'a str,
    key: &'a str,
    product: &'a str,
    plan: Option<&'a str>,
    sandbox: bool,
    purchased: &'a str,
    expires: Option<&'a str>,
    period: &'a str,
    price_usd: Option<f64>,
    amount: Option<f64>,
    currency: Option<&'a str>,
    refunded: Option<&'a str>,
    grace: Option<&'a str>,
}

async fn insert_sub(client: &Client, sub: Sub<'_>) {
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, product_plan_identifier, is_sandbox, purchase_date, \
             original_purchase_date, expires_date, period_type, ownership_type, price_amount, \
             price_currency, price_usd, refunded_at, grace_period_expires_date) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'PURCHASED', $14, \
             $15, $16, $17, $18)",
            &[
                &sub.id,
                &sub.project,
                &sub.customer,
                &sub.app,
                &sub.store,
                &sub.key,
                &sub.product,
                &sub.plan,
                &sub.sandbox,
                &ts(sub.purchased),
                &ts(sub.purchased),
                &sub.expires.map(ts),
                &sub.period,
                &sub.amount,
                &sub.currency,
                &sub.price_usd,
                &sub.refunded.map(ts),
                &sub.grace.map(ts),
            ],
        )
        .await
        .unwrap_or_else(|error| panic!("insert subscription {}: {error}", sub.id));
}

struct Txn<'a> {
    id: &'a str,
    project: &'a str,
    customer: &'a str,
    app: &'a str,
    store: &'a str,
    stx: &'a str,
    product: &'a str,
    kind: &'a str,
    sandbox: bool,
    purchased: &'a str,
    expires: Option<&'a str>,
    usd: f64,
}

async fn insert_txn(client: &Client, txn: Txn<'_>) {
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
             store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, expires_at, \
             revenue_usd) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            &[
                &txn.id,
                &txn.project,
                &txn.customer,
                &txn.app,
                &txn.store,
                &txn.stx,
                &txn.product,
                &txn.kind,
                &txn.sandbox,
                &ts(txn.purchased),
                &txn.expires.map(ts),
                &txn.usd,
            ],
        )
        .await
        .unwrap_or_else(|error| panic!("insert transaction {}: {error}", txn.id));
}

async fn insert_customer(
    client: &Client,
    id: &str,
    project: &str,
    first_seen: &str,
    last_seen: &str,
) {
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ($1, $2, $3, $4, $5)",
            &[&id, &project, &id, &ts(first_seen), &ts(last_seen)],
        )
        .await
        .unwrap_or_else(|error| panic!("insert customer {id}: {error}"));
}

async fn insert_product(
    client: &Client,
    id: &str,
    project: &str,
    app: &str,
    store_identifier: &str,
    duration: Option<&str>,
) {
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, duration) \
             values ($1, $2, $3, $4, 'subscription', $5)",
            &[&id, &project, &app, &store_identifier, &duration],
        )
        .await
        .unwrap_or_else(|error| panic!("insert product {id}: {error}"));
}

async fn seed_auth(client: &Client) {
    for (id, name) in [
        ("proj_over", "Overview"),
        ("proj_hist", "History"),
        ("proj_other", "Other"),
    ] {
        client
            .execute(
                "insert into projects (id, name) values ($1, $2)",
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
        ("usr_admin", "proj_over", "admin"),
        ("usr_admin", "proj_hist", "admin"),
        ("usr_viewer", "proj_over", "viewer"),
        ("usr_member", "proj_over", "member"),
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
            "proj_over",
            "sk_read_",
            json!(["charts_metrics:overview:read"]),
        ),
        ("key_none", "proj_over", "sk_none_", json!([])),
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

async fn seed_overview(client: &Client) {
    for (id, app_type, public_key) in [
        ("app_ios", "app_store", "appl_over_test"),
        ("app_play", "play_store", "goog_over_test"),
        ("app_test", "test_store", "test_over_test"),
    ] {
        client
            .execute(
                "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, $4, \
                 $5)",
                &[&id, &"proj_over", &id, &app_type, &public_key],
            )
            .await
            .expect("insert app");
    }
    insert_product(
        client,
        "prod_monthly_ios",
        "proj_over",
        "app_ios",
        "pro_monthly",
        Some("P1M"),
    )
    .await;
    insert_product(
        client,
        "prod_annual_ios",
        "proj_over",
        "app_ios",
        "pro_annual",
        Some("P1Y"),
    )
    .await;
    insert_product(
        client,
        "prod_weekly_ios",
        "proj_over",
        "app_ios",
        "pro_weekly",
        Some("P1W"),
    )
    .await;
    // The same store identifier on the Test Store app: the app-specific lookup must not pick it.
    insert_product(
        client,
        "prod_monthly_test",
        "proj_over",
        "app_test",
        "pro_monthly",
        Some("P1M"),
    )
    .await;

    insert_customer(
        client,
        "cus_a",
        "proj_over",
        "2026-05-24T12:00:00Z",
        "2026-08-31T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "cus_b",
        "proj_over",
        "2026-08-22T12:00:00Z",
        "2026-08-30T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "cus_c",
        "proj_over",
        "2026-08-29T12:00:00Z",
        "2026-09-01T11:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "cus_e",
        "proj_over",
        "2026-07-03T12:00:00Z",
        "2026-07-23T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "cus_sandbox",
        "proj_over",
        "2026-08-27T12:00:00Z",
        "2026-08-27T12:00:00Z",
    )
    .await;

    let normal = |id: &'static str,
                  customer: &'static str,
                  app: &'static str,
                  store: &'static str,
                  key: &'static str,
                  product: &'static str| Sub {
        id,
        project: "proj_over",
        customer,
        app,
        store,
        key,
        product,
        plan: None,
        sandbox: false,
        purchased: "2026-08-27T12:00:00Z",
        expires: Some("2026-09-26T12:00:00Z"),
        period: "normal",
        price_usd: Some(9.99),
        amount: Some(9.99),
        currency: Some("USD"),
        refunded: None,
        grace: None,
    };
    insert_sub(
        client,
        Sub {
            id: "sub_a_monthly",
            key: "a1",
            ..normal(
                "sub_a_monthly",
                "cus_a",
                "app_ios",
                "app_store",
                "a1",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_b_annual",
            key: "b1",
            product: "pro_annual",
            price_usd: Some(59.99),
            amount: Some(59.99),
            expires: Some("2027-06-28T12:00:00Z"),
            ..normal(
                "sub_b_annual",
                "cus_b",
                "app_ios",
                "app_store",
                "b1",
                "pro_annual",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_c_weekly",
            key: "c1",
            product: "pro_weekly",
            price_usd: Some(2.99),
            amount: Some(2.99),
            expires: Some("2026-09-03T12:00:00Z"),
            ..normal(
                "sub_c_weekly",
                "cus_c",
                "app_ios",
                "app_store",
                "c1",
                "pro_weekly",
            )
        },
    )
    .await;
    // No catalog product `pro` nor `pro:monthly`: the length of the current period gives the factor.
    insert_sub(
        client,
        Sub {
            id: "sub_c_play",
            key: "c2",
            app: "app_play",
            store: "play_store",
            plan: Some("monthly"),
            product: "pro",
            price_usd: Some(4.99),
            amount: Some(4.99),
            ..normal("sub_c_play", "cus_c", "app_play", "play_store", "c2", "pro")
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_a_trial",
            key: "a2",
            period: "trial",
            price_usd: Some(0.0),
            amount: Some(0.0),
            ..normal(
                "sub_a_trial",
                "cus_a",
                "app_ios",
                "app_store",
                "a2",
                "pro_monthly",
            )
        },
    )
    .await;
    // Expired, refunded and promotional rows never count.
    insert_sub(
        client,
        Sub {
            id: "sub_e_expired",
            key: "e1",
            purchased: "2026-07-23T12:00:00Z",
            expires: Some("2026-08-31T12:00:00Z"),
            ..normal(
                "sub_e_expired",
                "cus_e",
                "app_ios",
                "app_store",
                "e1",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_e_refunded",
            key: "e2",
            refunded: Some("2026-08-27T12:00:00Z"),
            ..normal(
                "sub_e_refunded",
                "cus_e",
                "app_ios",
                "app_store",
                "e2",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_e_promo",
            key: "e3",
            store: "promotional",
            product: "rc_promo_pro_monthly",
            ..normal(
                "sub_e_promo",
                "cus_e",
                "app_ios",
                "promotional",
                "e3",
                "rc_promo_pro_monthly",
            )
        },
    )
    .await;
    // Billing issue: expired, but the grace period keeps it active.
    insert_sub(
        client,
        Sub {
            id: "sub_e_grace",
            key: "e4",
            purchased: "2026-08-01T12:00:00Z",
            expires: Some("2026-08-31T12:00:00Z"),
            grace: Some("2026-09-04T12:00:00Z"),
            price_usd: Some(4.44),
            amount: Some(4.44),
            ..normal(
                "sub_e_grace",
                "cus_e",
                "app_ios",
                "app_store",
                "e4",
                "pro_monthly",
            )
        },
    )
    .await;
    // `price_usd` absent: a USD `price_amount` counts, another currency does not.
    insert_sub(
        client,
        Sub {
            id: "sub_e_usd_amount",
            key: "e5",
            price_usd: None,
            amount: Some(7.5),
            ..normal(
                "sub_e_usd_amount",
                "cus_e",
                "app_ios",
                "app_store",
                "e5",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_e_eur",
            key: "e6",
            price_usd: None,
            amount: Some(7.5),
            currency: Some("EUR"),
            ..normal(
                "sub_e_eur",
                "cus_e",
                "app_ios",
                "app_store",
                "e6",
                "pro_monthly",
            )
        },
    )
    .await;
    // No expiry: access never ends, but there is no period to normalise.
    insert_sub(
        client,
        Sub {
            id: "sub_e_no_expiry",
            key: "e7",
            expires: None,
            price_usd: Some(2.0),
            amount: Some(2.0),
            ..normal(
                "sub_e_no_expiry",
                "cus_e",
                "app_ios",
                "app_store",
                "e7",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_sandbox_trial",
            key: "s1",
            sandbox: true,
            period: "trial",
            purchased: "2026-08-30T12:00:00Z",
            expires: Some("2026-09-04T12:00:00Z"),
            price_usd: Some(0.0),
            amount: Some(0.0),
            ..normal(
                "sub_sandbox_trial",
                "cus_sandbox",
                "app_ios",
                "app_store",
                "s1",
                "pro_monthly",
            )
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            id: "sub_sandbox_monthly",
            key: "s2",
            sandbox: true,
            purchased: "2026-08-31T12:00:00Z",
            expires: Some("2026-09-30T12:00:00Z"),
            price_usd: Some(3.0),
            amount: Some(3.0),
            ..normal(
                "sub_sandbox_monthly",
                "cus_sandbox",
                "app_ios",
                "app_store",
                "s2",
                "pro_monthly",
            )
        },
    )
    .await;

    let txn = |id: &'static str,
               customer: &'static str,
               stx: &'static str,
               kind: &'static str,
               purchased: &'static str,
               usd: f64| Txn {
        id,
        project: "proj_over",
        customer,
        app: "app_ios",
        store: "app_store",
        stx,
        product: "pro_monthly",
        kind,
        sandbox: false,
        purchased,
        expires: None,
        usd,
    };
    insert_txn(
        client,
        txn(
            "txn_a",
            "cus_a",
            "a1",
            "purchase",
            "2026-08-20T12:00:00Z",
            9.99,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_b",
            "cus_b",
            "b1",
            "purchase",
            "2026-08-12T12:00:00Z",
            59.99,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_e_refund",
            "cus_e",
            "e1",
            "refund",
            "2026-08-31T12:00:00Z",
            -9.99,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_e_old",
            "cus_e",
            "e2",
            "purchase",
            "2026-07-23T12:00:00Z",
            100.0,
        ),
    )
    .await;
    insert_txn(
        client,
        Txn {
            id: "txn_e_sandbox",
            sandbox: true,
            purchased: "2026-08-30T12:00:00Z",
            ..txn(
                "txn_e_sandbox",
                "cus_e",
                "e3",
                "purchase",
                "2026-08-30T12:00:00Z",
                5.0,
            )
        },
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_c_recent",
            "cus_c",
            "c1",
            "purchase",
            "2026-09-01T11:00:00Z",
            4.99,
        ),
    )
    .await;
}

async fn seed_history(client: &Client) {
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) \
             values ('app_hist', 'proj_hist', 'History iOS', 'app_store', 'appl_hist_test')",
            &[],
        )
        .await
        .expect("insert history app");
    insert_product(
        client,
        "prod_h_monthly",
        "proj_hist",
        "app_hist",
        "pro_monthly",
        Some("P1M"),
    )
    .await;
    insert_product(
        client,
        "prod_h_weekly",
        "proj_hist",
        "app_hist",
        "pro_weekly",
        Some("P1W"),
    )
    .await;
    insert_product(
        client,
        "prod_h_annual",
        "proj_hist",
        "app_hist",
        "pro_annual",
        Some("P1Y"),
    )
    .await;

    insert_customer(
        client,
        "hist_h1",
        "proj_hist",
        "2026-08-31T12:00:00Z",
        "2026-09-01T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "hist_h2",
        "proj_hist",
        "2026-08-29T12:00:00Z",
        "2026-08-30T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "hist_h3",
        "proj_hist",
        "2026-08-22T12:00:00Z",
        "2026-08-22T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "hist_h4",
        "proj_hist",
        "2026-07-23T12:00:00Z",
        "2026-07-23T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "hist_h5",
        "proj_hist",
        "2026-08-28T12:00:00Z",
        "2026-09-01T12:00:00Z",
    )
    .await;
    insert_customer(
        client,
        "hist_h6",
        "proj_hist",
        "2026-08-12T12:00:00Z",
        "2026-08-12T12:00:00Z",
    )
    .await;

    let sub = |id: &'static str,
               customer: &'static str,
               key: &'static str,
               product: &'static str,
               price: f64,
               sandbox: bool| Sub {
        id,
        project: "proj_hist",
        customer,
        app: "app_hist",
        store: "app_store",
        key,
        product,
        plan: None,
        sandbox,
        purchased: "2026-08-26T12:00:00Z",
        expires: Some("2026-09-26T12:00:00Z"),
        period: "normal",
        price_usd: Some(price),
        amount: Some(price),
        currency: Some("USD"),
        refunded: None,
        grace: None,
    };
    // The live state at now: h1 weekly, h3 monthly (its refund was reversed), h4 monthly, h5 trial.
    insert_sub(
        client,
        Sub {
            expires: Some("2026-09-02T12:00:00Z"),
            ..sub("sub_h1", "hist_h1", "l1", "pro_weekly", 2.99, false)
        },
    )
    .await;
    insert_sub(
        client,
        sub("sub_h3", "hist_h3", "l3", "pro_monthly", 12.0, false),
    )
    .await;
    insert_sub(
        client,
        Sub {
            purchased: "2026-08-30T12:00:00Z",
            expires: Some("2026-09-29T12:00:00Z"),
            price_usd: Some(9.99),
            amount: Some(9.99),
            ..sub("sub_h4", "hist_h4", "l4", "pro_monthly", 9.99, false)
        },
    )
    .await;
    insert_sub(
        client,
        Sub {
            period: "trial",
            expires: Some("2026-09-02T12:00:00Z"),
            price_usd: Some(0.0),
            amount: Some(0.0),
            ..sub("sub_h5", "hist_h5", "l5", "pro_monthly", 0.0, false)
        },
    )
    .await;
    insert_sub(
        client,
        sub("sub_h1_sandbox", "hist_h1", "ls1", "pro_monthly", 5.0, true),
    )
    .await;

    let txn = |id: &'static str,
               customer: &'static str,
               stx: &'static str,
               product: &'static str,
               kind: &'static str,
               purchased: &'static str,
               expires: Option<&'static str>,
               usd: f64,
               sandbox: bool| Txn {
        id,
        project: "proj_hist",
        customer,
        app: "app_hist",
        store: if sandbox { "test_store" } else { "app_store" },
        stx,
        product,
        kind,
        sandbox,
        purchased,
        expires,
        usd,
    };
    // Outside the snapshot window, but its period reaches into it: kept by `expires_at >= from`.
    insert_txn(
        client,
        txn(
            "txn_l1",
            "hist_h1",
            "a1",
            "pro_monthly",
            "purchase",
            "2026-07-23T12:00:00Z",
            Some("2026-08-22T12:00:00Z"),
            9.99,
            false,
        ),
    )
    .await;
    // Outside entirely: never read.
    insert_txn(
        client,
        txn(
            "txn_l2",
            "hist_h4",
            "b1",
            "pro_annual",
            "purchase",
            "2026-07-13T12:00:00Z",
            Some("2026-08-12T12:00:00Z"),
            59.99,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l3",
            "hist_h1",
            "c1",
            "pro_weekly",
            "purchase",
            "2026-08-26T12:00:00Z",
            Some("2026-09-02T12:00:00Z"),
            2.99,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l4",
            "hist_h2",
            "d1",
            "pro_monthly",
            "purchase",
            "2026-08-26T12:00:00Z",
            Some("2026-08-31T12:00:00Z"),
            12.0,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l4_refund",
            "hist_h2",
            "d1",
            "pro_monthly",
            "refund",
            "2026-08-29T12:00:00Z",
            None,
            -12.0,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l5",
            "hist_h3",
            "f1",
            "pro_monthly",
            "purchase",
            "2026-08-26T12:00:00Z",
            Some("2026-09-26T12:00:00Z"),
            12.0,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l5_refund",
            "hist_h3",
            "f1",
            "pro_monthly",
            "refund",
            "2026-08-28T12:00:00Z",
            None,
            -12.0,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l5_reversal",
            "hist_h3",
            "f1",
            "pro_monthly",
            "refund_reversal",
            "2026-08-30T12:00:00Z",
            None,
            12.0,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l6",
            "hist_h4",
            "g1",
            "pro_monthly",
            "renewal",
            "2026-08-30T12:00:00Z",
            Some("2026-09-29T12:00:00Z"),
            9.99,
            false,
        ),
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l7",
            "hist_h5",
            "h1",
            "pro_monthly",
            "trial",
            "2026-08-26T12:00:00Z",
            Some("2026-09-02T12:00:00Z"),
            0.0,
            false,
        ),
    )
    .await;
    // A promotional grant is never a paid period.
    insert_txn(
        client,
        Txn {
            store: "promotional",
            ..txn(
                "txn_l8",
                "hist_h3",
                "i1",
                "rc_promo_pro_monthly",
                "purchase",
                "2026-08-26T12:00:00Z",
                Some("2026-09-19T12:00:00Z"),
                0.0,
                false,
            )
        },
    )
    .await;
    insert_txn(
        client,
        txn(
            "txn_l9",
            "hist_h1",
            "j1",
            "pro_monthly",
            "purchase",
            "2026-08-30T12:00:00Z",
            Some("2026-09-26T12:00:00Z"),
            5.0,
            true,
        ),
    )
    .await;
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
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

fn overview_path(project: &str, query: &str) -> String {
    format!("/v2/projects/{project}/metrics/overview?{query}")
}

fn history_path(project: &str, query: &str) -> String {
    format!("/v2/projects/{project}/metrics/history?{query}")
}

fn metric_values(body: &Value) -> Value {
    json!(
        body["metrics"]
            .as_array()
            .expect("metrics")
            .iter()
            .map(|metric| (
                metric["id"].as_str().unwrap().to_owned(),
                metric["value"].clone()
            ))
            .collect::<serde_json::Map<_, _>>()
    )
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overview_and_history_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed_auth(&client).await;
    seed_overview(&client).await;
    seed_history(&client).await;
    drop(client);

    let now = ts(NOW);
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));

    // 1. The overview, production: golden document, including the card metadata and the clock.
    let (status, body) = call(&router, &overview_path("proj_over", ""), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "overview_metrics",
            "currency": "USD",
            "metrics": [
                {"object": "overview_metric", "id": "active_trials", "name": "Active Trials", "description": "In total", "unit": "#", "period": "P0D", "value": 1, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"},
                {"object": "overview_metric", "id": "active_subscriptions", "name": "Active Subscriptions", "description": "In total", "unit": "#", "period": "P0D", "value": 8, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"},
                {"object": "overview_metric", "id": "mrr", "name": "MRR", "description": "Monthly Recurring Revenue", "unit": "$", "period": "P28D", "value": 45.88, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"},
                {"object": "overview_metric", "id": "revenue", "name": "Revenue", "description": "Last 28 days", "unit": "$", "period": "P28D", "value": 64.98, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"},
                {"object": "overview_metric", "id": "new_customers", "name": "New Customers", "description": "Last 28 days", "unit": "#", "period": "P28D", "value": 3, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"},
                {"object": "overview_metric", "id": "active_users", "name": "Active Customers", "description": "Last 28 days", "unit": "#", "period": "P28D", "value": 4, "last_updated_at": NOW_MS, "last_updated_at_iso8601": "2026-09-01T12:00:00.000Z"}
            ]
        })
    );

    // 2. The sandbox switch: subscriptions and revenue follow it, the customer cards do not.
    let (status, sandbox) = call(
        &router,
        &overview_path("proj_over", "environment=sandbox"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sandbox}");
    assert_eq!(
        metric_values(&sandbox),
        json!({
            "active_trials": 1, "active_subscriptions": 1, "mrr": 3, "revenue": 5,
            "new_customers": 3, "active_users": 4
        })
    );

    // 3. History: revenue, one point per UTC day, deltas against the previous window.
    let (status, revenue7) = call(
        &router,
        &history_path("proj_hist", "metric=revenue&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{revenue7}");
    assert_eq!(
        revenue7,
        json!({
            "object": "metric_history", "id": "revenue", "currency": "USD", "days": 7,
            "environment": "production", "resolution": "day", "value": 24.98,
            "previous_value": 0,
            "values": [
                {"date": "2026-08-26", "value": 26.99},
                {"date": "2026-08-27", "value": 0},
                {"date": "2026-08-28", "value": -12},
                {"date": "2026-08-29", "value": -12},
                {"date": "2026-08-30", "value": 21.99},
                {"date": "2026-08-31", "value": 0},
                {"date": "2026-09-01", "value": 0}
            ],
            "last_updated_at": NOW_MS
        })
    );

    // 4. History: subscriptions rebuilt from the ledger. The refund of hist_h2's period ends it on
    //    Aug 29; hist_h3's refund is reversed, so its period never lapses; today's point is the live
    //    value from the subscriptions table (h1 weekly, h3 monthly, h4 renewal).
    let (status, subs7) = call(
        &router,
        &history_path("proj_hist", "metric=active_subscriptions&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{subs7}");
    assert_eq!(
        subs7,
        json!({
            "object": "metric_history", "id": "active_subscriptions", "currency": "USD",
            "days": 7, "environment": "production", "resolution": "day", "value": 3,
            "previous_value": 0,
            "values": [
                {"date": "2026-08-26", "value": 3},
                {"date": "2026-08-27", "value": 3},
                {"date": "2026-08-28", "value": 3},
                {"date": "2026-08-29", "value": 2},
                {"date": "2026-08-30", "value": 3},
                {"date": "2026-08-31", "value": 3},
                {"date": "2026-09-01", "value": 3}
            ],
            "last_updated_at": NOW_MS
        })
    );

    let (status, trials7) = call(
        &router,
        &history_path("proj_hist", "metric=active_trials&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{trials7}");
    assert_eq!(
        trials7,
        json!({
            "object": "metric_history", "id": "active_trials", "currency": "USD", "days": 7,
            "environment": "production", "resolution": "day", "value": 1, "previous_value": 0,
            "values": [
                {"date": "2026-08-26", "value": 1},
                {"date": "2026-08-27", "value": 1},
                {"date": "2026-08-28", "value": 1},
                {"date": "2026-08-29", "value": 1},
                {"date": "2026-08-30", "value": 1},
                {"date": "2026-08-31", "value": 1},
                {"date": "2026-09-01", "value": 1}
            ],
            "last_updated_at": NOW_MS
        })
    );

    let (status, mrr7) = call(
        &router,
        &history_path("proj_hist", "metric=mrr&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mrr7}");
    assert_eq!(
        mrr7,
        json!({
            "object": "metric_history", "id": "mrr", "currency": "USD", "days": 7,
            "environment": "production", "resolution": "day", "value": 33.95,
            "previous_value": 0,
            "values": [
                {"date": "2026-08-26", "value": 35.96},
                {"date": "2026-08-27", "value": 35.96},
                {"date": "2026-08-28", "value": 35.96},
                {"date": "2026-08-29", "value": 23.96},
                {"date": "2026-08-30", "value": 33.95},
                {"date": "2026-08-31", "value": 33.95},
                {"date": "2026-09-01", "value": 33.95}
            ],
            "last_updated_at": NOW_MS
        })
    );

    // 5. Customers in history: new customers per day with the previous window; active customers has
    //    no daily history and no previous value.
    let (status, new7) = call(
        &router,
        &history_path("proj_hist", "metric=new_customers&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{new7}");
    assert_eq!(
        new7,
        json!({
            "object": "metric_history", "id": "new_customers", "currency": "USD", "days": 7,
            "environment": "production", "resolution": "day", "value": 3,
            "previous_value": 1,
            "values": [
                {"date": "2026-08-26", "value": 0},
                {"date": "2026-08-27", "value": 0},
                {"date": "2026-08-28", "value": 1},
                {"date": "2026-08-29", "value": 1},
                {"date": "2026-08-30", "value": 0},
                {"date": "2026-08-31", "value": 1},
                {"date": "2026-09-01", "value": 0}
            ],
            "last_updated_at": NOW_MS
        })
    );
    let (status, active7) = call(
        &router,
        &history_path("proj_hist", "metric=active_users&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{active7}");
    assert_eq!(
        active7,
        json!({
            "object": "metric_history", "id": "active_users", "currency": "USD", "days": 7,
            "environment": "production", "resolution": "day", "value": 3,
            "previous_value": null, "values": null, "last_updated_at": NOW_MS
        })
    );

    // 6. The periods the dashboard offers: 28, 90 and 365 days (12M).
    for (days, first_date, revenue, previous, new_customers, active_users) in [
        (28, "2026-08-05", 24.98, 69.98, 5, 5),
        (90, "2026-06-04", 94.96, 0.0, 6, 6),
        (365, "2025-09-02", 94.96, 0.0, 6, 6),
    ] {
        let (status, revenue_body) = call(
            &router,
            &history_path("proj_hist", &format!("metric=revenue&days={days}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{revenue_body}");
        assert_eq!(revenue_body["days"], json!(days));
        assert_eq!(revenue_body["value"], json!(revenue), "revenue {days}");
        assert_eq!(
            revenue_body["previous_value"].as_f64(),
            Some(previous),
            "previous revenue {days}"
        );
        let points = revenue_body["values"].as_array().unwrap();
        assert_eq!(points.len(), days as usize);
        assert_eq!(points[0]["date"], json!(first_date), "{days}");
        assert_eq!(points[days as usize - 1]["date"], json!("2026-09-01"));

        let (status, new_body) = call(
            &router,
            &history_path("proj_hist", &format!("metric=new_customers&days={days}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(new_body["value"], json!(new_customers), "{days}");
        assert_eq!(new_body["values"].as_array().unwrap().len(), days as usize);

        let (status, active_body) = call(
            &router,
            &history_path("proj_hist", &format!("metric=active_users&days={days}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(active_body["value"], json!(active_users), "{days}");
        assert_eq!(active_body["values"], json!(null));
    }
    // 12M keeps the live value for the snapshot cards, with no history 365 days back.
    let (status, mrr365) = call(
        &router,
        &history_path("proj_hist", "metric=mrr&days=365"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mrr365["value"], json!(33.95));
    assert_eq!(mrr365["previous_value"], json!(0));
    let points = mrr365["values"].as_array().unwrap();
    assert_eq!(points.len(), 365);
    assert_eq!(points[0]["date"], json!("2025-09-02"));
    assert_eq!(points[0]["value"], json!(0));

    // 7. The sandbox switch on history: the sandbox ledger only.
    let (status, sandbox_revenue) = call(
        &router,
        &history_path("proj_hist", "metric=revenue&days=7&environment=sandbox"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sandbox_revenue}");
    assert_eq!(sandbox_revenue["environment"], json!("sandbox"));
    assert_eq!(sandbox_revenue["value"], json!(5));
    assert_eq!(
        sandbox_revenue["values"][4],
        json!({"date": "2026-08-30", "value": 5})
    );
    let (status, sandbox_subs) = call(
        &router,
        &history_path(
            "proj_hist",
            "metric=active_subscriptions&days=7&environment=sandbox",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sandbox_subs}");
    assert_eq!(sandbox_subs["value"], json!(1));
    assert_eq!(sandbox_subs["values"][4]["value"], json!(1));
    assert_eq!(sandbox_subs["values"][0]["value"], json!(0));

    // 8. Session auth: viewer and admin read; a role outside the three is refused; a non-member is
    //    a 404 (ids cannot be probed); an expired or unknown session is the missing-key 401.
    for cookie in ["fr_session=sess_admin", "fr_session=sess_viewer"] {
        let (status, _) = call(&router, &overview_path("proj_over", ""), Some(cookie), None).await;
        assert_eq!(status, StatusCode::OK, "{cookie}");
    }
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        Some("fr_session=sess_member"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "error",
            "type": "authorization_error",
            "message": "Your role in this project (member) does not allow this. Ask a project admin.",
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#authorization-error",
            "retryable": false
        })
    );
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
    for cookie in ["", "fr_session=sess_expired", "fr_session=unknown"] {
        let (status, body) = call(
            &router,
            &overview_path("proj_over", ""),
            if cookie.is_empty() {
                None
            } else {
                Some(cookie)
            },
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{cookie}");
        assert_eq!(
            body["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>.")
        );
    }
    // Auth runs before parameter validation: a bad cookie with a bad currency is still a 401.
    let (status, _) = call(
        &router,
        &overview_path("proj_over", "currency=EUR"),
        Some("fr_session=unknown"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 9. Secret keys: the scope is required, another project's key is a 404, a public app key is a
    //    403 and an unknown bearer a 401.
    for key in ["sk_read_test", "sk_read_test "] {
        let (status, _) = call(
            &router,
            &overview_path("proj_over", ""),
            None,
            Some(&format!("Bearer {key}")),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{key}");
    }
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        None,
        Some("Bearer sk_none_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!("This API key is missing the permission(s): charts_metrics:overview:read.")
    );
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        None,
        Some("Bearer sk_oth_test"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        None,
        Some("Bearer appl_over_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK \
             endpoints."
        )
    );
    let (status, body) = call(
        &router,
        &overview_path("proj_over", ""),
        None,
        Some("Bearer sk_unknown"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["message"], json!("Invalid API key."));

    // 10. Parameters, in the TypeScript's order and with its messages.
    let (status, body) = call(
        &router,
        &overview_path("proj_over", "currency=EUR"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "object": "error", "type": "parameter_error",
            "message": "Only USD is supported for now.", "param": "currency",
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#parameter-error",
            "retryable": false
        })
    );
    for environment in ["staging", ""] {
        let (status, body) = call(
            &router,
            &overview_path("proj_over", &format!("environment={environment}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{environment:?}");
        assert_eq!(
            body["message"],
            json!("environment must be production or sandbox.")
        );
        assert_eq!(body["param"], json!("environment"));
    }
    for query in ["metric=churn", "days=7", ""] {
        let (status, body) = call(&router, &history_path("proj_hist", query), ADMIN, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["param"], json!("metric"));
        assert_eq!(
            body["message"],
            json!(
                "metric must be one of active_trials, active_subscriptions, mrr, revenue, \
                 new_customers, active_users."
            )
        );
    }
    for days in ["0", "400", "7.5", "abc", ""] {
        let (status, body) = call(
            &router,
            &history_path("proj_hist", &format!("metric=mrr&days={days}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "days={days:?}");
        assert_eq!(body["param"], json!("days"), "days={days:?}");
        assert_eq!(
            body["message"],
            json!("days must be a whole number from 1 to 366.")
        );
    }
    // `Number()`: an exponent and a hex literal are whole numbers.
    for (days, expected) in [("1e1", 10), ("0x10", 16), ("366", 366), ("1", 1)] {
        let (status, body) = call(
            &router,
            &history_path("proj_hist", &format!("metric=mrr&days={days}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "days={days}");
        assert_eq!(body["days"], json!(expected), "days={days}");
        assert_eq!(body["values"].as_array().unwrap().len(), expected as usize);
    }
    let (status, body) = call(
        &router,
        &history_path("proj_hist", "metric=mrr&environment=staging"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("environment"));
    assert_eq!(
        body["message"],
        json!("environment must be sandbox or production.")
    );
    // History reads `environment=""` as production (`|| undefined`), unlike the overview.
    let (status, body) = call(
        &router,
        &history_path("proj_hist", "metric=mrr&environment="),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["environment"], json!("production"));
    // No `days` is 28.
    let (_, body) = call(
        &router,
        &history_path("proj_hist", "metric=mrr"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(body["days"], json!(28));
    // A user who is not a member of the project gets the same 404 on the history route.
    let (status, _) = call(
        &router,
        &history_path("proj_other", "metric=mrr&days=7"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
