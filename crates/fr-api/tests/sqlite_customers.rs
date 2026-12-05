//! The customer block's SQL on SQLite/D1: every statement of `fr_db::customers`,
//! `fr_db::customer_actions`, `fr_db::purchases` and `fr_db::transactions` runs against an in-memory
//! SQLite database created from the generated schema (`migrations_sqlite::apply`), seeded with one
//! project, five customers, their aliases, attributes, subscriptions, purchases, transactions and
//! events.
//!
//! What it proves, statement by statement:
//! - the customer scan and detail rows (including the keyset page, the `(first_seen, id)` row-value
//!   comparison and RevenueCat's exact search over aliases, the `$email` attribute, store keys and
//!   purchase ids);
//! - aliases and the attribute upsert (newest `updated_at_ms` wins, an older write is ignored);
//! - the active entitlements of the audience context (`compute_entitlements` over the ported
//!   `customer_attributes` / `subscriptions` / `entitlement_products` reads);
//! - the subscription and purchase lookups (`= any($n)`, `on conflict … do nothing returning`),
//!   the transaction chains and the feed's cursor;
//! - the in-app currency ledger (`adjust_virtual_currency`'s `source_key` replay, the cached
//!   balances and `include_empty`);
//! - the Customers list: built-in filters, search, the sort keys (including the `displayId` CASE and
//!   the `max(case …)` summary cards), the export and the summary;
//! - the cascade from `customers` to its aliases, attributes, purchases and transactions.

use chrono::{DateTime, TimeZone, Utc};
use fr_db::Client;
use fr_db::Executor;
use fr_db::customer_actions::{
    adjust_virtual_currency, apps_with_secrets, balances_for_codes, bump_virtual_currency_balance,
    customer_aliases, move_purchase_transactions, move_purchases, move_subscription_transactions,
    move_subscriptions, project_events, purchase_owner, subscription_owner,
    transactions_for_customer_full, virtual_currencies, win_back_offers,
};
use fr_db::customers::{
    BuiltInList, ContextHeaders, EventFilter as CustomerEventFilter, ListQuery, ScanContext,
    SeenColumn, apps_for_commission, count_audience, count_recent_customers, customer_attribution,
    customer_by_id, customer_events, customers_by_ids, experiment_enrollment, export_rows,
    find_customer, list_customers, list_page, list_summary, non_subscriptions_for_customer,
    play_transactions, products_by_store_identifiers, project_access, project_purchases,
    project_subscriptions, recent_customers, sample_audience, scan_one, scan_page, sdk_context,
    subscriptions_for_customer, sync_customer_attribution, transactions_for_customer,
    upsert_customer_attribute, virtual_currency_balances,
};
use fr_db::purchases::{
    AttributeValues, EventValues, NonSubscriptionValues, SubscriptionValues, TransactionValues,
    backdate_first_seen, clear_expired_event_at, customer_is_blocked, event_created_at,
    has_active_subscription, insert_event, insert_non_subscription, insert_subscription,
    insert_transaction, new_event_id, new_id, non_subscription_by_store_transaction,
    set_expired_event_at, set_subscription_auto_resume_date, set_subscription_cancel_survey_reason,
    set_subscription_expires_date, subscription_by_store_key, transfer_rules,
    update_customer_original_purchase_date, update_non_subscription, update_subscription,
    upsert_attributes,
};
use fr_db::transactions;

const PROJECT: &str = "proj_cust";
const OTHER: &str = "proj_other";

/// The request clock every assertion uses: `2026-09-01T12:00:00Z`.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap()
}

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// The schema plus one project of customers covering every list branch.
const SEED: &str = r#"
insert into projects (id, name, sandbox_testing_access, sandbox_testers, transfer_behavior)
values ('proj_cust', 'Customers', 'allowlist', '["tester_1"]', 'transfer'),
       ('proj_other', 'Other', 'anybody', '[]', 'transfer');

insert into apps (id, project_id, name, type, public_key, credentials)
values ('app_1', 'proj_cust', 'App', 'app_store', 'pk_1', '{}');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state)
values ('prod_monthly', 'proj_cust', 'app_1', 'com.app.monthly', 'subscription', 'Monthly', 'P1M',
        'active'),
       ('prod_coins', 'proj_cust', 'app_1', 'com.app.coins', 'non_consumable', 'Coins', null,
        'active');

insert into entitlements (id, project_id, lookup_key, display_name, state)
values ('ent_pro', 'proj_cust', 'pro', 'Pro', 'active');
insert into entitlement_products (entitlement_id, product_id)
values ('ent_pro', 'prod_monthly');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen,
                       last_seen_app_version, last_seen_platform, last_seen_country,
                       last_seen_sdk_version, last_seen_platform_version)
values ('cust_1', 'proj_cust', 'user_1', '2026-08-01T10:00:00.000Z', '2026-08-20T10:00:00.000Z',
        '3.1.0', 'Android', 'fr', '5.0.0', '14'),
       ('cust_2', 'proj_cust', '$RCAnonymousID:0000000000000001', '2026-08-02T10:00:00.000Z',
        '2026-08-21T10:00:00.000Z', null, 'ios', 'US', null, null),
       ('cust_3', 'proj_cust', 'user_3', '2026-07-01T10:00:00.000Z', '2026-07-02T10:00:00.000Z',
        null, 'android', null, null, null),
       ('cust_4', 'proj_cust', 'user_4', '2026-08-03T10:00:00.000Z', '2026-08-22T10:00:00.000Z',
        null, 'android', 'DE', null, null),
       ('cust_5', 'proj_cust', 'user_5', '2026-08-04T10:00:00.000Z', '2026-08-23T10:00:00.000Z',
        null, 'ios', null, null, null);

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_cust', 'user_1', 'cust_1', '2026-08-01T10:00:00.000Z'),
  ('proj_cust', '$RCAnonymousID:abc', 'cust_1', '2026-08-01T10:01:00.000Z'),
  ('proj_cust', '$RCAnonymousID:0000000000000001', 'cust_2', '2026-08-02T10:00:00.000Z'),
  ('proj_cust', 'zed_alias', 'cust_2', '2026-08-02T10:01:00.000Z'),
  ('proj_cust', 'abc_alias', 'cust_2', '2026-08-02T10:02:00.000Z'),
  ('proj_cust', 'user_3', 'cust_3', '2026-07-01T10:00:00.000Z'),
  ('proj_cust', 'user_4', 'cust_4', '2026-08-03T10:00:00.000Z'),
  ('proj_cust', 'user_5', 'cust_5', '2026-08-04T10:00:00.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cust_1', '$email', 'one@example.com', 1000),
  ('cust_1', '$mediaSource', 'Facebook', 1000),
  ('cust_1', 'tier', 'gold', 1000),
  ('cust_1', 'empty', null, 1000),
  ('cust_2', '$email', 'Two@Example.com', 1000),
  ('cust_5', 'tier', 'silver', 1000);

insert into blocked_customers (project_id, app_user_id) values ('proj_cust', 'user_3');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
                           product_identifier, is_sandbox, purchase_date, original_purchase_date,
                           expires_date, period_type, store_transaction_id, original_transaction_id,
                           price_amount, price_currency, price_usd, eligible_win_back_offer_ids,
                           win_back_offers_at)
values ('sub_1', 'proj_cust', 'cust_1', 'app_1', 'app_store', 'sk_1', 'com.app.monthly', 0,
        '2026-08-01T10:00:00.000Z', '2026-08-01T10:00:00.000Z', '2026-09-10T10:00:00.000Z',
        'normal', 'stx_1', 'otx_1', 5.0, 'USD', 5.0, '["offer_a"]', '2026-08-21T00:00:00.000Z'),
       ('sub_sandbox', 'proj_cust', 'cust_4', 'app_1', 'play_store', 'sk_4', 'com.app.monthly', 1,
        '2026-08-03T10:00:00.000Z', '2026-08-03T10:00:00.000Z', '2026-09-03T10:00:00.000Z',
        'normal', 'stx_4', null, 1.0, 'EUR', 1.1, null, null),
       ('sub_expired', 'proj_cust', 'cust_3', 'app_1', 'app_store', 'sk_3', 'com.app.monthly', 0,
        '2026-07-01T10:00:00.000Z', '2026-07-01T10:00:00.000Z', '2026-07-31T10:00:00.000Z',
        'normal', 'stx_3', null, 5.0, 'USD', 5.0, null, null),
       ('sub_trial', 'proj_cust', 'cust_5', 'app_1', 'play_store', 'sk_5', 'com.app.monthly', 0,
        '2026-08-04T10:00:00.000Z', '2026-08-04T10:00:00.000Z', '2026-09-05T10:00:00.000Z',
        'trial', 'stx_5', null, 0.0, 'EUR', 0.0, null, null);

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier,
                               store_transaction_id, is_sandbox, purchase_date, price_amount,
                               price_currency, price_usd)
values ('ns_1', 'proj_cust', 'cust_2', 'app_1', 'app_store', 'com.app.coins', 'ntx_1', 0,
        '2026-08-02T10:00:00.000Z', 2.5, 'USD', 2.5),
       ('ns_sandbox', 'proj_cust', 'cust_4', 'app_1', 'play_store', 'com.app.coins', 'ntx_4', 1,
        '2026-08-03T10:00:00.000Z', 1.0, 'EUR', 1.1);

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
                          product_identifier, kind, is_sandbox, purchased_at, revenue_usd,
                          price_amount, price_currency, country_code, created_at)
values ('tx_1', 'proj_cust', 'cust_1', 'app_1', 'app_store', 'stx_1', 'com.app.monthly', 'renewal',
        0, '2026-08-01T10:00:00.000Z', 5.0, 5.0, 'USD', 'fr', '2026-08-01T10:00:00.000Z'),
       ('tx_2', 'proj_cust', 'cust_1', 'app_1', 'app_store', 'stx_1b', 'com.app.monthly', 'renewal',
        0, '2026-08-20T10:00:00.000Z', 6.0, 6.0, 'USD', 'fr', '2026-08-20T10:00:00.000Z'),
       ('tx_3', 'proj_cust', 'cust_3', 'app_1', 'app_store', 'stx_3', 'com.app.monthly',
        'initial_purchase', 0, '2026-07-01T10:00:00.000Z', 3.0, 3.0, 'USD', 'us',
        '2026-07-01T10:00:00.000Z'),
       ('tx_4', 'proj_cust', 'cust_2', 'app_1', 'app_store', 'ntx_1', 'com.app.coins',
        'non_renewing_purchase', 0, '2026-08-02T10:00:00.000Z', 2.5, 2.5, 'USD', 'us',
        '2026-08-02T10:00:00.000Z'),
       ('tx_sandbox', 'proj_cust', 'cust_4', 'app_1', 'play_store', 'stx_4', 'com.app.monthly',
        'initial_purchase', 1, '2026-08-03T10:00:00.000Z', 1.1, 1.0, 'EUR', 'de',
        '2026-08-03T10:00:00.000Z');

insert into events (id, project_id, customer_id, type, environment, app_id, payload,
                    event_timestamp_ms, created_at)
values ('ev_1', 'proj_cust', 'cust_1', 'INITIAL_PURCHASE', 'PRODUCTION', 'app_1',
        '{"event":{"store":"app_store"}}', 1785578400000, '2026-08-01T10:00:00.000Z'),
       ('ev_2', 'proj_cust', 'cust_1', 'RENEWAL', 'PRODUCTION', 'app_1',
        '{"event":{"store":"app_store"}}', 1786356000000, '2026-08-10T10:00:00.000Z'),
       ('ev_3', 'proj_cust', 'cust_1', 'PAYWALL_IMPRESSION', 'PRODUCTION', 'app_1',
        '{"event":{"store":"app_store"}}', 1786788000000, '2026-08-15T10:00:00.000Z'),
       ('ev_4', 'proj_cust', 'cust_1', 'RENEWAL', 'SANDBOX', 'app_1',
        '{"event":{"store":"app_store"}}', 1787047200000, '2026-08-18T10:00:00.000Z');

insert into virtual_currencies (project_id, code, name, state) values
  ('proj_cust', 'gold', 'Gold', 'active'),
  ('proj_cust', 'gem', 'Gems', 'active'),
  ('proj_cust', 'legacy', 'Legacy', 'archived');

insert into virtual_currency_balances (customer_id, code, balance) values
  ('cust_1', 'gold', 10),
  ('cust_1', 'legacy', 3);

insert into experiments (id, project_id, name, status) values
  ('exp_1', 'proj_cust', 'Paywall A/B', 'running');
insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at) values
  ('exp_1', 'cust_1', 'b', '2026-08-05T10:00:00.000Z');

insert into integrations (id, project_id, kind, name, settings) values
  ('int_asa', 'proj_cust', 'apple_search_ads', 'Apple Search Ads',
   '{"names":{"campaigns":{"camp1":"Named Campaign"},"ad_groups":{"grp1":"Named Ad Group"}}}');
"#;

/// The seeded in-memory database.
async fn database() -> Client {
    let client = fr_db::open_sqlite_memory().expect("in-memory sqlite");
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("the SQLite schema applies");
    client.batch_execute(SEED).await.expect("the seed applies");
    client
}

async fn count(client: &Client, sql: &str, params: &[&str]) -> i64 {
    let params: Vec<&dyn fr_db::Param> = params
        .iter()
        .map(|value| value as &dyn fr_db::Param)
        .collect();
    let row = client
        .query_one(sql, &params)
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"));
    row.get::<_, i64>("n")
}

fn list_query(list: BuiltInList) -> ListQuery {
    ListQuery {
        list,
        search: None,
        sort: None,
        direction: "asc".to_owned(),
    }
}

// ---- Reads ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_rows_aliases_attributes_and_entitlements() {
    let client = database().await;

    // `find_customer` goes through the alias table only.
    let customer = find_customer(&client, PROJECT, "user_1")
        .await
        .expect("query")
        .expect("user_1 has a customer");
    assert_eq!(customer.id, "cust_1");
    assert_eq!(customer.original_app_user_id, "user_1");
    assert_eq!(customer.last_seen_platform.as_deref(), Some("Android"));
    assert_eq!(customer.last_seen_country.as_deref(), Some("fr"));
    assert_eq!(customer.last_seen_sdk_version.as_deref(), Some("5.0.0"));
    assert!(
        find_customer(&client, OTHER, "user_1")
            .await
            .expect("query")
            .is_none()
    );
    assert!(
        customer_by_id(&client, OTHER, "cust_1")
            .await
            .expect("query")
            .is_none()
    );

    // The scan page keeps the order it is given and skips ids that are not this project's.
    let scanned = customers_by_ids(
        &client,
        &[
            "cust_3".to_owned(),
            "cust_1".to_owned(),
            "missing".to_owned(),
        ],
    )
    .await
    .expect("query");
    let ids: Vec<&str> = scanned.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["cust_3", "cust_1"]);

    // Aliases, in app-user-id order, with their creation times.
    let aliases = customer_aliases(&client, "cust_2").await.expect("query");
    let names: Vec<&str> = aliases.iter().map(|row| row.app_user_id.as_str()).collect();
    assert_eq!(
        names,
        ["$RCAnonymousID:0000000000000001", "abc_alias", "zed_alias"]
    );
    assert_eq!(aliases[1].created_at, ts("2026-08-02T10:02:00Z"));

    // The scan row carries aliases, attributes (`None` for a stored null), subscriptions and the
    // active entitlements the ported reads compute.
    let scan = scan_one(&client, PROJECT, &customer, now())
        .await
        .expect("scan");
    assert_eq!(scan.context.status(), "active");
    assert_eq!(
        scan.context.active_entitlements().to_vec(),
        ["pro".to_owned()]
    );
    assert_eq!(scan.context.total_spent(), 11.0);
    assert_eq!(
        scan.aliases,
        ["$RCAnonymousID:abc".to_owned(), "user_1".to_owned()]
    );
    assert_eq!(scan.attributes.get("tier"), Some(&Some("gold".to_owned())));
    assert_eq!(scan.attributes.get("empty"), Some(&None));
    assert_eq!(scan.subscriptions.len(), 1);
    assert_eq!(scan.display_app_user_id(), "user_1");

    let page = scan_page(&client, PROJECT, now(), None, 10)
        .await
        .expect("scan");
    let statuses: Vec<&str> = page.iter().map(|row| row.context.status()).collect();
    assert_eq!(
        statuses,
        ["active", "expired", "expired", "active", "trialing"]
    );

    // `contexts_for` is the bulk form of `scan_one`, in the order given.
    let contexts = fr_db::customers::contexts_for(&client, PROJECT, &scanned, now())
        .await
        .expect("contexts");
    assert_eq!(contexts[0].status(), "expired");
    assert_eq!(
        contexts[1].active_entitlements().to_vec(),
        ["pro".to_owned()]
    );

    // The SDK context lets the request headers win where they are present.
    let sdk = sdk_context(
        &client,
        PROJECT,
        Some(&customer),
        &ContextHeaders {
            platform: Some("ios".to_owned()),
            ..ContextHeaders::default()
        },
        now(),
    )
    .await
    .expect("sdk context");
    assert_eq!(sdk.status(), "active");
    assert_eq!(sdk.total_spent(), 11.0);
    assert_eq!(sdk.active_entitlements().to_vec(), ["pro".to_owned()]);
    let header_only = sdk_context(&client, PROJECT, None, &ContextHeaders::default(), now())
        .await
        .expect("header-only context");
    assert_eq!(header_only.status(), "never");
    assert!(header_only.active_entitlements().is_empty());

    // Access rules: allowlisted sandbox testers and the block list.
    let access = project_access(&client, PROJECT).await.expect("access");
    assert_eq!(access.mode, "allowlist");
    assert!(access.testers.contains("tester_1"));
    assert!(access.blocked.contains("user_3"));
    assert_eq!(access.access_for(&["tester_1".to_owned()]), (false, true));
    assert_eq!(access.access_for(&["user_3".to_owned()]), (true, false));

    // The attribute upsert: a newer `updated_at_ms` wins, an older one is ignored.
    upsert_customer_attribute(&client, "cust_1", "tier", Some("platinum"), 2000)
        .await
        .expect("upsert");
    upsert_customer_attribute(&client, "cust_1", "tier", Some("bronze"), 1500)
        .await
        .expect("stale upsert");
    upsert_customer_attribute(&client, "cust_1", "shirt", None, 2000)
        .await
        .expect("null upsert");
    let rows = client
        .query(
            "select key, value from customer_attributes where customer_id = $1 order by key",
            &[&"cust_1"],
        )
        .await
        .expect("attributes");
    let values: Vec<(String, Option<String>)> = rows
        .iter()
        .map(|row| (row.get("key"), row.get("value")))
        .collect();
    assert!(values.contains(&("tier".to_owned(), Some("platinum".to_owned()))));
    assert!(values.contains(&("shirt".to_owned(), None)));

    upsert_attributes(
        &client,
        "cust_5",
        &[
            AttributeValues {
                key: "tier".to_owned(),
                value: Some("gold".to_owned()),
                updated_at_ms: 3000,
            },
            AttributeValues {
                key: "plan".to_owned(),
                value: Some("annual".to_owned()),
                updated_at_ms: 3000,
            },
        ],
    )
    .await
    .expect("upsert attributes");
    let scan = scan_one(
        &client,
        PROJECT,
        &customer_by_id(&client, PROJECT, "cust_5")
            .await
            .expect("query")
            .expect("cust_5"),
        now(),
    )
    .await
    .expect("scan");
    assert_eq!(scan.attributes.get("tier"), Some(&Some("gold".to_owned())));
    assert_eq!(
        scan.attributes.get("plan"),
        Some(&Some("annual".to_owned()))
    );

    // Blocked customers are still scanned, with `blocked` set and no entitlements.
    let blocked = scan_one(
        &client,
        PROJECT,
        &customer_by_id(&client, PROJECT, "cust_3")
            .await
            .expect("query")
            .expect("cust_3"),
        now(),
    )
    .await
    .expect("scan");
    assert_eq!(blocked.context.status(), "expired");
    assert!(
        !customer_is_blocked(&client, PROJECT, "cust_1")
            .await
            .expect("query")
    );
    assert!(
        customer_is_blocked(&client, PROJECT, "cust_3")
            .await
            .expect("query")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscription_purchase_transaction_and_event_reads() {
    let client = database().await;

    // `= any($n)` membership and the environment filter.
    assert_eq!(
        subscriptions_for_customer(&client, PROJECT, "cust_1", None)
            .await
            .expect("query")
            .len(),
        1
    );
    assert_eq!(
        subscriptions_for_customer(&client, PROJECT, "cust_1", Some(false))
            .await
            .expect("query")
            .len(),
        1
    );
    assert_eq!(
        subscriptions_for_customer(&client, PROJECT, "cust_4", Some(false))
            .await
            .expect("query")
            .len(),
        0
    );
    assert_eq!(
        non_subscriptions_for_customer(&client, PROJECT, "cust_2", None)
            .await
            .expect("query")
            .len(),
        1
    );
    assert_eq!(
        non_subscriptions_for_customer(&client, PROJECT, "cust_2", Some(true))
            .await
            .expect("query")
            .len(),
        0
    );

    // The store-identifier lookups (`or(...)` over three columns, and the store-transaction one).
    let by_key = project_subscriptions(&client, PROJECT, "sk_1")
        .await
        .expect("query");
    assert_eq!(by_key.len(), 1);
    assert_eq!(by_key[0].0.id, "sub_1");
    assert_eq!(by_key[0].1.id, "cust_1");
    assert_eq!(
        project_subscriptions(&client, PROJECT, "otx_1")
            .await
            .expect("query")
            .len(),
        1
    );
    let by_purchase = project_purchases(&client, PROJECT, "ntx_1")
        .await
        .expect("query");
    assert_eq!(by_purchase.len(), 1);
    assert_eq!(by_purchase[0].1.id, "cust_2");

    assert_eq!(
        subscription_by_store_key(&client, PROJECT, "app_store", "sk_1")
            .await
            .expect("query")
            .expect("sub_1")
            .customer_id,
        "cust_1"
    );
    assert_eq!(
        non_subscription_by_store_transaction(&client, PROJECT, "app_store", "ntx_1")
            .await
            .expect("query")
            .expect("ns_1")
            .customer_id,
        "cust_2"
    );
    assert_eq!(
        subscription_owner(&client, PROJECT, "sub_expired")
            .await
            .expect("query")
            .as_deref(),
        Some("cust_3")
    );

    // The transaction chains, oldest first (`customers`) and newest first (`customer_actions`).
    let chain = transactions_for_customer(&client, "cust_1")
        .await
        .expect("query");
    let chain_ids: Vec<&str> = chain.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(chain_ids, ["tx_1", "tx_2"]);
    assert_eq!(chain[0].revenue_usd, 5.0);
    assert_eq!(chain[1].revenue_usd, 6.0);
    let full = transactions_for_customer_full(&client, PROJECT, "cust_1")
        .await
        .expect("query");
    let full_ids: Vec<&str> = full.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(full_ids, ["tx_2", "tx_1"]);

    // The feed pages on `(purchased_at, id)`, newest first, filtered by environment.
    let feed = transactions::list(&client, PROJECT, Some(false), None, None, 3)
        .await
        .expect("feed");
    let feed_ids: Vec<&str> = feed.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(feed_ids, ["tx_2", "tx_4", "tx_1"]);
    assert_eq!(feed[0].app_user_id, "user_1");
    let cursor = transactions::cursor(&client, PROJECT, "tx_2")
        .await
        .expect("cursor")
        .expect("tx_2");
    assert_eq!(cursor.1, "tx_2");
    let after = transactions::list(
        &client,
        PROJECT,
        Some(false),
        None,
        Some((cursor.0, cursor.1)),
        2,
    )
    .await
    .expect("feed");
    let after_ids: Vec<&str> = after.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(after_ids, ["tx_4", "tx_1"]);
    assert!(
        transactions::cursor(&client, PROJECT, "missing")
            .await
            .expect("cursor")
            .is_none()
    );

    // The customer's events: type filters, environment, and the cursor lookup under the customer.
    let mut query = CustomerEventFilter {
        environment: None,
        include_types: &[],
        exclude_types: &[],
    };
    let events = customer_events(&client, PROJECT, "cust_1", &query, 10, None)
        .await
        .expect("query")
        .expect("cursor");
    let event_ids: Vec<&str> = events.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(event_ids, ["ev_4", "ev_3", "ev_2", "ev_1"]);
    assert_eq!(events[0].payload["event"]["store"], "app_store");

    let exclude = ["PAYWALL_IMPRESSION".to_owned()];
    query.exclude_types = &exclude;
    let excluded = customer_events(&client, PROJECT, "cust_1", &query, 10, None)
        .await
        .expect("query")
        .expect("cursor");
    let excluded_ids: Vec<&str> = excluded.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(excluded_ids, ["ev_4", "ev_2", "ev_1"]);

    let include = ["RENEWAL".to_owned()];
    let included = customer_events(
        &client,
        PROJECT,
        "cust_1",
        &CustomerEventFilter {
            environment: None,
            include_types: &include,
            exclude_types: &[],
        },
        10,
        None,
    )
    .await
    .expect("query")
    .expect("cursor");
    let included_ids: Vec<&str> = included.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(included_ids, ["ev_4", "ev_2"]);

    let sandbox = customer_events(
        &client,
        PROJECT,
        "cust_1",
        &CustomerEventFilter {
            environment: Some("SANDBOX"),
            include_types: &[],
            exclude_types: &[],
        },
        10,
        None,
    )
    .await
    .expect("query")
    .expect("cursor");
    assert_eq!(sandbox.len(), 1);
    assert_eq!(sandbox[0].id, "ev_4");

    let next = customer_events(&client, PROJECT, "cust_1", &query, 10, Some("ev_3"))
        .await
        .expect("query")
        .expect("cursor");
    let next_ids: Vec<&str> = next.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(next_ids, ["ev_2", "ev_1"]);
    assert!(
        customer_events(&client, PROJECT, "cust_1", &query, 10, Some("ev_4"))
            .await
            .expect("query")
            .is_some()
    );
    assert!(
        customer_events(&client, PROJECT, "cust_3", &query, 10, Some("ev_1"))
            .await
            .expect("query")
            .is_none()
    );

    let project_log = project_events(&client, PROJECT, None, &[], &[], None, 10, None)
        .await
        .expect("query")
        .expect("cursor");
    assert_eq!(project_log.len(), 4);
    let sandbox_log = project_events(&client, PROJECT, Some("SANDBOX"), &[], &[], None, 10, None)
        .await
        .expect("query")
        .expect("cursor");
    assert_eq!(sandbox_log.len(), 1);
    assert_eq!(
        project_events(&client, PROJECT, None, &[], &[], Some("cust_1"), 2, None)
            .await
            .expect("query")
            .expect("cursor")
            .len(),
        2
    );

    // The win-back offers read the JSON-text array back into a `Vec<String>`.
    let offers = win_back_offers(&client, "cust_1").await.expect("query");
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].offer_ids, ["offer_a"]);
    assert_eq!(offers[0].updated_at, Some(ts("2026-08-21T00:00:00Z")));

    // Currency definitions and cached balances.
    let codes: Vec<String> = virtual_currencies(&client, PROJECT)
        .await
        .expect("query")
        .into_iter()
        .map(|row| row.code)
        .collect();
    assert_eq!(codes, ["gem", "gold", "legacy"]);
    let balances = virtual_currency_balances(&client, PROJECT, "cust_1", false)
        .await
        .expect("query");
    let got: Vec<(&str, i32)> = balances
        .iter()
        .map(|row| (row.code.as_str(), row.balance))
        .collect();
    assert_eq!(got, [("gold", 10), ("legacy", 3)]);
    let empty = virtual_currency_balances(&client, PROJECT, "cust_1", true)
        .await
        .expect("query");
    let empty_codes: Vec<&str> = empty.iter().map(|row| row.code.as_str()).collect();
    assert_eq!(empty_codes, ["gem", "gold", "legacy"]);

    // The catalog lookup behind the customer summary.
    let products = products_by_store_identifiers(
        &client,
        PROJECT,
        &["com.app.monthly".to_owned(), "missing".to_owned()],
    )
    .await
    .expect("query");
    assert_eq!(products.len(), 1);
    assert_eq!(products[0].display_name.as_deref(), Some("Monthly"));

    // Recent-customer windows and their count.
    let recent = recent_customers(
        &client,
        PROJECT,
        SeenColumn::Last,
        ts("2026-08-21T00:00:00Z"),
        10,
    )
    .await
    .expect("query");
    let recent_ids: Vec<&str> = recent.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(recent_ids, ["cust_5", "cust_4", "cust_2"]);
    assert_eq!(
        count_recent_customers(
            &client,
            PROJECT,
            SeenColumn::Last,
            ts("2026-08-21T00:00:00Z")
        )
        .await
        .expect("query"),
        3
    );

    // The experiment the customer is enrolled in, the commission inputs and the restore-by-order
    // lookups.
    let enrollment = experiment_enrollment(&client, "cust_1")
        .await
        .expect("query")
        .expect("exp_1");
    assert_eq!(enrollment.name, "Paywall A/B");
    assert_eq!(enrollment.variant, "b");
    assert!(
        experiment_enrollment(&client, "cust_3")
            .await
            .expect("query")
            .is_none()
    );
    let apps = apps_for_commission(&client, PROJECT).await.expect("query");
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].app_type, "app_store");
    assert_eq!(apps[0].credentials, serde_json::json!({}));
    let play = play_transactions(&client, PROJECT).await.expect("query");
    assert_eq!(play.len(), 1);
    assert_eq!(play[0].revenue_usd, 1.1);
    assert!(play[0].is_sandbox);
    let secrets = apps_with_secrets(&client, PROJECT).await.expect("query");
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].app_type, "app_store");
    assert_eq!(
        purchase_owner(&client, PROJECT, "ns_1")
            .await
            .expect("query")
            .as_deref(),
        Some("cust_2")
    );

    // Transfer rules and the active-subscription guard.
    let rules = transfer_rules(&client, PROJECT)
        .await
        .expect("query")
        .expect("project");
    assert_eq!(rules.transfer_behavior, "transfer");
    assert_eq!(rules.sandbox_transfer_behavior, None);
    assert!(
        has_active_subscription(&client, "cust_1", now())
            .await
            .expect("query")
    );
    assert!(
        !has_active_subscription(&client, "cust_3", now())
            .await
            .expect("query")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_list_pages_summaries_and_search() {
    let client = database().await;

    // The default page is newest first on `(first_seen, id)`.
    let all = list_page(
        &client,
        PROJECT,
        &list_query(BuiltInList::All),
        now(),
        10,
        None,
        None,
    )
    .await
    .expect("list");
    assert!(!all.bad_cursor);
    let ids: Vec<&str> = all
        .rows
        .iter()
        .map(|row| row.customer_uuid.as_str())
        .collect();
    assert_eq!(ids, ["cust_5", "cust_4", "cust_2", "cust_1", "cust_3"]);
    let displays: Vec<&str> = all.rows.iter().map(|row| row.id.as_str()).collect();
    // An anonymous original id displays the smallest non-anonymous alias.
    assert_eq!(
        displays,
        ["user_5", "user_4", "abc_alias", "user_1", "user_3"]
    );
    assert_eq!(all.rows[3].email.as_deref(), Some("one@example.com"));
    assert_eq!(all.rows[3].subscription_status, "active");
    assert_eq!(all.rows[3].auto_renewal_status.as_deref(), Some("on"));
    assert_eq!(all.rows[3].spent_in_usd, 11.0);
    assert_eq!(
        all.rows[3]
            .latest_purchase
            .as_ref()
            .map(|row| row.product_id.as_str()),
        Some("com.app.monthly")
    );
    assert_eq!(all.rows[0].subscription_status, "trialing");
    assert_eq!(all.rows[2].subscription_status, "none");
    assert_eq!(
        all.rows[2]
            .latest_purchase
            .as_ref()
            .map(|row| row.product_id.as_str()),
        Some("com.app.coins")
    );
    assert_eq!(all.rows[3].country.as_deref(), Some("FR"));
    assert_eq!(all.summary.customers, 5);
    assert_eq!(all.summary.trialing_subscribers, 1);
    assert_eq!(all.summary.paid_subscribers, 1);
    assert_eq!(all.summary.total_revenue_in_usd, 16.5);
    assert_eq!(all.next, None);

    // A 400 cursor: `starting_after` is not a customer of this list.
    let bad = list_page(
        &client,
        PROJECT,
        &list_query(BuiltInList::All),
        now(),
        10,
        Some("missing"),
        None,
    )
    .await
    .expect("list");
    assert!(bad.bad_cursor);

    // A cursor page: two rows and the next cursor.
    let page = list_page(
        &client,
        PROJECT,
        &list_query(BuiltInList::All),
        now(),
        2,
        Some("cust_4"),
        None,
    )
    .await
    .expect("list");
    let page_ids: Vec<&str> = page
        .rows
        .iter()
        .map(|row| row.customer_uuid.as_str())
        .collect();
    assert_eq!(page_ids, ["cust_2", "cust_1"]);
    assert_eq!(page.next.as_deref(), Some("cust_1"));
    assert_eq!(page.summary.customers, 5);

    // Built-in lists.
    let active = list_page(
        &client,
        PROJECT,
        &list_query(BuiltInList::Active),
        now(),
        10,
        None,
        None,
    )
    .await
    .expect("list");
    assert_eq!(
        active
            .rows
            .iter()
            .map(|row| row.customer_uuid.as_str())
            .collect::<Vec<_>>(),
        ["cust_5", "cust_1"]
    );
    assert_eq!(active.summary.customers, 2);
    assert_eq!(active.summary.trialing_subscribers, 1);
    assert_eq!(active.summary.paid_subscribers, 1);
    assert_eq!(active.summary.total_revenue_in_usd, 11.0);
    for (list, expected) in [
        (BuiltInList::Expired, vec!["cust_3"]),
        (BuiltInList::Sandbox, vec!["cust_4"]),
        (BuiltInList::NonSubscription, vec!["cust_2"]),
    ] {
        let page = list_page(&client, PROJECT, &list_query(list), now(), 10, None, None)
            .await
            .expect("list");
        assert_eq!(
            page.rows
                .iter()
                .map(|row| row.customer_uuid.as_str())
                .collect::<Vec<_>>(),
            expected,
            "{list:?}"
        );
    }

    // The list search reads aliases and the `$email` attribute, case-insensitively.
    for (term, expected) in [
        ("user_3", "cust_3"),
        ("two@example.COM", "cust_2"),
        ("one@", "cust_1"),
    ] {
        let found = list_page(
            &client,
            PROJECT,
            &ListQuery {
                list: BuiltInList::All,
                search: Some(term.to_owned()),
                sort: None,
                direction: "asc".to_owned(),
            },
            now(),
            10,
            None,
            None,
        )
        .await
        .expect("search");
        assert_eq!(
            found
                .rows
                .iter()
                .map(|row| row.customer_uuid.as_str())
                .collect::<Vec<_>>(),
            [expected],
            "{term}"
        );
    }
    // A `%` in the term is a literal, not a wildcard.
    let percent = list_page(
        &client,
        PROJECT,
        &ListQuery {
            list: BuiltInList::All,
            search: Some("%".to_owned()),
            sort: None,
            direction: "asc".to_owned(),
        },
        now(),
        10,
        None,
        None,
    )
    .await
    .expect("search");
    assert!(percent.rows.is_empty());

    // The summary cards under a search, and the Active list's production-only revenue.
    let summary = list_summary(
        &client,
        PROJECT,
        &ListQuery {
            list: BuiltInList::All,
            search: Some("one@example.com".to_owned()),
            sort: None,
            direction: "asc".to_owned(),
        },
        now(),
    )
    .await
    .expect("summary");
    assert_eq!(summary.customers, 1);
    assert_eq!(summary.paid_subscribers, 1);
    assert_eq!(summary.total_revenue_in_usd, 11.0);

    // The sort keys: `spent_in_usd` ascending, `subscription_status` and the `id` casing/CASE key.
    for (sort, expected) in [
        (
            "spent_in_usd",
            vec!["user_5", "user_4", "abc_alias", "user_3", "user_1"],
        ),
        (
            "subscription_status",
            vec!["user_4", "user_1", "user_5", "user_3", "abc_alias"],
        ),
        (
            "id",
            vec!["abc_alias", "user_1", "user_3", "user_4", "user_5"],
        ),
        (
            "auto_renewal_status",
            vec!["user_5", "user_4", "user_1", "abc_alias", "user_3"],
        ),
    ] {
        let sorted = list_page(
            &client,
            PROJECT,
            &ListQuery {
                list: BuiltInList::All,
                search: None,
                sort: Some(sort.to_owned()),
                direction: "asc".to_owned(),
            },
            now(),
            10,
            None,
            None,
        )
        .await
        .expect("sort");
        assert_eq!(
            sorted
                .rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            expected,
            "{sort}"
        );
    }

    // A cursor page under a sort key compares `k` first, then `(last_seen, id)` with the null-safe
    // `is not distinct from` tie break.
    let sorted_page = list_page(
        &client,
        PROJECT,
        &ListQuery {
            list: BuiltInList::All,
            search: None,
            sort: Some("spent_in_usd".to_owned()),
            direction: "desc".to_owned(),
        },
        now(),
        10,
        Some("cust_3"),
        None,
    )
    .await
    .expect("sorted page");
    assert_eq!(
        sorted_page
            .rows
            .iter()
            .map(|row| row.customer_uuid.as_str())
            .collect::<Vec<_>>(),
        ["cust_2", "cust_5", "cust_4"]
    );

    // The audience branch of `list_page` (a `matches` closure) scans pages and counts in Rust; its
    // summary only counts production subscriptions.
    let matches: &(dyn Fn(&ScanContext) -> bool + Sync) =
        &|context: &ScanContext| context.status() == "active";
    let filtered = list_page(
        &client,
        PROJECT,
        &list_query(BuiltInList::All),
        now(),
        10,
        None,
        Some(matches),
    )
    .await
    .expect("audience page");
    assert_eq!(
        filtered
            .rows
            .iter()
            .map(|row| row.customer_uuid.as_str())
            .collect::<Vec<_>>(),
        ["cust_4", "cust_1"]
    );
    assert_eq!(filtered.summary.customers, 2);
    assert_eq!(filtered.summary.paid_subscribers, 1);
    assert_eq!(filtered.summary.trialing_subscribers, 0);
    assert_eq!(filtered.summary.total_revenue_in_usd, 11.0);
    assert_eq!(filtered.next, None);

    // The export walks the same list in order.
    let exported = export_rows(&client, PROJECT, &list_query(BuiltInList::All), now(), None)
        .await
        .expect("export");
    assert_eq!(exported.len(), 5);
    assert_eq!(exported[0].customer_uuid, "cust_5");
    assert_eq!(exported[4].customer_uuid, "cust_3");

    // The route-level customer page (`list_customers`) searches purchases too, then pages on
    // `(first_seen, id)`.
    for (term, expected) in [
        ("sk_1", "cust_1"),
        ("otx_1", "cust_1"),
        ("ntx_1", "cust_2"),
        ("two@example.com", "cust_2"),
    ] {
        let searched = list_customers(&client, PROJECT, Some(term), None, 10)
            .await
            .expect("search");
        assert_eq!(
            searched
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [expected],
            "{term}"
        );
    }
    assert!(
        list_customers(&client, PROJECT, Some("no_such_term"), None, 10)
            .await
            .expect("search")
            .is_empty()
    );
    let first = list_customers(&client, PROJECT, None, None, 3)
        .await
        .expect("page");
    assert_eq!(first.len(), 3);
    let second = list_customers(&client, PROJECT, None, first.last(), 3)
        .await
        .expect("page");
    let second_ids: Vec<&str> = second.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(second_ids, ["cust_1", "cust_3"]);

    // The audience counters read the same context.
    let audience = count_audience(&client, PROJECT, now(), &|context| {
        context.status() == "active"
    })
    .await
    .expect("audience");
    assert_eq!(audience.total_customers, 2);
    assert_eq!(audience.active_subscriptions, 2);
    assert_eq!(audience.active_trials, 0);
    assert_eq!(audience.total_revenue, 11.0);
    let sample = sample_audience(&client, PROJECT, now(), &|_| true, 2)
        .await
        .expect("sample");
    let sampled: Vec<&str> = sample.iter().map(|row| row.app_user_id.as_str()).collect();
    assert_eq!(sampled, ["user_5", "user_4"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn currency_ledger_writes_attribution_and_cascade() {
    let client = database().await;

    // The ledger: one row per `source_key`, the cached balance moves once.
    let first = adjust_virtual_currency(
        &client,
        PROJECT,
        "cust_1",
        "gold",
        5,
        "admin",
        Some("key_1"),
        None,
        now(),
    )
    .await
    .expect("adjust")
    .expect("first write");
    assert!(first.starts_with("vct_"));
    assert_eq!(first.len(), "vct_".len() + 16);
    assert!(
        adjust_virtual_currency(
            &client,
            PROJECT,
            "cust_1",
            "gold",
            5,
            "admin",
            Some("key_1"),
            None,
            now(),
        )
        .await
        .expect("replay")
        .is_none()
    );
    assert!(
        adjust_virtual_currency(
            &client,
            PROJECT,
            "cust_1",
            "gold",
            -20,
            "admin",
            None,
            Some("refund"),
            now(),
        )
        .await
        .expect("adjust")
        .is_some()
    );
    bump_virtual_currency_balance(&client, "cust_1", "gem", 4)
        .await
        .expect("bump");
    let balances = balances_for_codes(
        &client,
        "cust_1",
        &["gold".to_owned(), "gem".to_owned(), "missing".to_owned()],
    )
    .await
    .expect("balances");
    let mut balances = balances;
    balances.sort();
    assert_eq!(balances, [("gem".to_owned(), 4), ("gold".to_owned(), -5)]);
    assert_eq!(
        count(
            &client,
            "select count(*) as n from virtual_currency_transactions where customer_id = $1",
            &["cust_1"]
        )
        .await,
        2
    );

    // The generated ids keep the TypeScript shapes.
    let event_id = new_event_id(&client).await.expect("event id");
    assert_eq!(event_id.len(), 36);
    assert!(event_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    assert_eq!(event_id.to_uppercase(), event_id);
    let custom = new_id(&client, "cus_", 16).await.expect("id");
    assert_eq!(custom.len(), 20);
    assert!(custom[4..].chars().all(|c| c.is_ascii_hexdigit()));

    // Purchases and transactions insert once per unique key and report the conflict.
    let subscription = SubscriptionValues {
        id: "sub_new".to_owned(),
        project_id: PROJECT.to_owned(),
        customer_id: "cust_2".to_owned(),
        app_id: Some("app_1".to_owned()),
        store: "app_store".to_owned(),
        store_key: "sk_new".to_owned(),
        product_identifier: "com.app.monthly".to_owned(),
        product_plan_identifier: None,
        is_sandbox: false,
        purchase_date: ts("2026-08-25T10:00:00Z"),
        original_purchase_date: ts("2026-08-25T10:00:00Z"),
        expires_date: Some(ts("2026-09-25T10:00:00Z")),
        period_type: "normal".to_owned(),
        ownership_type: "PURCHASED".to_owned(),
        unsubscribe_detected_at: None,
        billing_issues_detected_at: None,
        grace_period_expires_date: None,
        refunded_at: None,
        auto_resume_date: None,
        store_transaction_id: Some("stx_new".to_owned()),
        original_transaction_id: Some("otx_new".to_owned()),
        price_amount: Some(5.0),
        price_currency: Some("USD".to_owned()),
        price_usd: Some(5.0),
        country_code: Some("us".to_owned()),
        auto_renew_product_id: None,
        updated_at: now(),
        cancel_reason: None,
        price_increase_status: None,
        cancel_survey_reason: None,
        presented_offering_id: None,
        expired_event_at: None,
        offer_type: None,
        offer_id: None,
    };
    assert!(
        insert_subscription(&client, &subscription)
            .await
            .expect("insert")
    );
    assert!(
        !insert_subscription(&client, &subscription)
            .await
            .expect("conflict")
    );
    assert_eq!(
        subscription_by_store_key(&client, PROJECT, "app_store", "sk_new")
            .await
            .expect("query")
            .expect("sub_new")
            .customer_id,
        "cust_2"
    );

    // `update_subscription` writes every mutable column of a chain (`$1`…`$31`).
    let mut updated_subscription = subscription.clone();
    updated_subscription.price_usd = Some(7.5);
    updated_subscription.expires_date = Some(ts("2026-10-01T10:00:00Z"));
    update_subscription(&client, "sub_new", &updated_subscription)
        .await
        .expect("update subscription");
    let stored = subscription_by_store_key(&client, PROJECT, "app_store", "sk_new")
        .await
        .expect("query")
        .expect("sub_new");
    assert_eq!(stored.price_usd, Some(7.5));
    assert_eq!(stored.expires_date, Some(ts("2026-10-01T10:00:00Z")));

    // The expiry bookkeeping helpers, one column each.
    set_expired_event_at(&client, PROJECT, "app_store", "sk_new", now())
        .await
        .expect("expired event");
    assert_eq!(
        subscription_by_store_key(&client, PROJECT, "app_store", "sk_new")
            .await
            .expect("query")
            .expect("sub_new")
            .expired_event_at,
        Some(now())
    );
    clear_expired_event_at(&client, PROJECT, "app_store", "sk_new")
        .await
        .expect("clear expired event");
    set_subscription_expires_date(
        &client,
        PROJECT,
        "app_store",
        "sk_new",
        ts("2026-11-01T10:00:00Z"),
    )
    .await
    .expect("expires date");
    set_subscription_auto_resume_date(
        &client,
        PROJECT,
        "app_store",
        "sk_new",
        Some(ts("2026-10-05T10:00:00Z")),
    )
    .await
    .expect("auto resume");
    set_subscription_cancel_survey_reason(&client, PROJECT, "app_store", "sk_new", Some("price"))
        .await
        .expect("cancel survey");
    let stored = subscription_by_store_key(&client, PROJECT, "app_store", "sk_new")
        .await
        .expect("query")
        .expect("sub_new");
    assert_eq!(stored.expired_event_at, None);
    assert_eq!(stored.expires_date, Some(ts("2026-11-01T10:00:00Z")));
    assert_eq!(stored.auto_resume_date, Some(ts("2026-10-05T10:00:00Z")));
    assert_eq!(stored.cancel_survey_reason.as_deref(), Some("price"));

    let purchase = NonSubscriptionValues {
        id: "ns_new".to_owned(),
        project_id: PROJECT.to_owned(),
        customer_id: "cust_2".to_owned(),
        app_id: Some("app_1".to_owned()),
        store: "app_store".to_owned(),
        product_identifier: "com.app.coins".to_owned(),
        store_transaction_id: "ntx_new".to_owned(),
        is_sandbox: false,
        is_consumable: true,
        purchase_date: ts("2026-08-26T10:00:00Z"),
        refunded_at: None,
        price_amount: Some(1.0),
        price_currency: Some("USD".to_owned()),
        price_usd: Some(1.0),
        country_code: None,
        presented_offering_id: None,
    };
    assert!(
        insert_non_subscription(&client, &purchase)
            .await
            .expect("insert")
    );
    assert!(
        !insert_non_subscription(&client, &purchase)
            .await
            .expect("conflict")
    );

    let transaction = TransactionValues {
        id: "tx_new".to_owned(),
        project_id: PROJECT.to_owned(),
        customer_id: "cust_2".to_owned(),
        app_id: Some("app_1".to_owned()),
        store: "app_store".to_owned(),
        store_transaction_id: "stx_new".to_owned(),
        product_identifier: "com.app.monthly".to_owned(),
        kind: "renewal".to_owned(),
        is_sandbox: false,
        purchased_at: ts("2026-08-27T10:00:00Z"),
        expires_at: None,
        revenue_usd: 5.0,
        price_amount: Some(5.0),
        price_currency: Some("USD".to_owned()),
        country_code: None,
        tax_amount: None,
        tax_source: None,
        offer_type: None,
        offer_id: None,
        created_at: now(),
    };
    assert!(
        insert_transaction(&client, &transaction)
            .await
            .expect("insert")
    );
    assert!(
        !insert_transaction(&client, &transaction)
            .await
            .expect("conflict")
    );

    insert_event(
        &client,
        &EventValues {
            id: "ev_new".to_owned(),
            project_id: PROJECT.to_owned(),
            customer_id: "cust_2".to_owned(),
            event_type: "RENEWAL".to_owned(),
            environment: "PRODUCTION".to_owned(),
            app_id: Some("app_1".to_owned()),
            payload: serde_json::json!({"event": {"store": "app_store"}}),
            event_timestamp_ms: 1785578400000,
            created_at: ts("2026-08-01T10:00:00Z"),
        },
    )
    .await
    .expect("insert event");
    // A second event at the same instant is created 1 ms later.
    assert_eq!(
        event_created_at(&client, "cust_2", ts("2026-08-01T10:00:00Z"))
            .await
            .expect("created at"),
        ts("2026-08-01T10:00:00.001Z")
    );
    assert_eq!(
        event_created_at(&client, "cust_3", ts("2026-08-01T10:00:00Z"))
            .await
            .expect("created at"),
        ts("2026-08-01T10:00:00Z")
    );

    // Transfers move the current rows and their transaction ledger.
    move_subscriptions(&client, &["sub_new".to_owned()], "cust_3")
        .await
        .expect("move subscriptions");
    assert_eq!(
        subscription_owner(&client, PROJECT, "sub_new")
            .await
            .expect("query")
            .as_deref(),
        Some("cust_3")
    );
    move_subscription_transactions(&client, "cust_2", "cust_3", "app_store", "com.app.monthly")
        .await
        .expect("move transactions");
    let moved = transactions_for_customer_full(&client, PROJECT, "cust_3")
        .await
        .expect("query");
    assert!(moved.iter().any(|row| row.id == "tx_new"));
    move_purchases(&client, &["ns_new".to_owned()], "cust_3")
        .await
        .expect("move purchases");
    move_purchase_transactions(&client, "cust_2", "cust_3", "app_store", "ntx_1")
        .await
        .expect("move purchase transactions");
    assert!(
        transactions_for_customer_full(&client, PROJECT, "cust_3")
            .await
            .expect("query")
            .iter()
            .any(|row| row.id == "tx_4")
    );

    // `update_non_subscription` and the customer date writes (original purchase date, first seen).
    let mut updated_purchase = purchase.clone();
    updated_purchase.price_usd = Some(2.0);
    update_non_subscription(&client, "ns_new", &updated_purchase)
        .await
        .expect("update purchase");
    assert_eq!(
        non_subscription_by_store_transaction(&client, PROJECT, "app_store", "ntx_new")
            .await
            .expect("query")
            .expect("ns_new")
            .price_usd,
        Some(2.0)
    );
    update_customer_original_purchase_date(&client, "cust_1", ts("2026-07-01T00:00:00Z"))
        .await
        .expect("original purchase date");
    backdate_first_seen(&client, "cust_1", ts("2026-07-15T10:00:00Z"))
        .await
        .expect("backdate");
    let customer_row = client
        .query_one(
            "select first_seen, original_purchase_date from customers where id = $1",
            &[&"cust_1"],
        )
        .await
        .expect("customer row");
    assert_eq!(
        customer_row.get::<_, DateTime<Utc>>("first_seen"),
        ts("2026-07-15T10:00:00Z")
    );
    assert_eq!(
        customer_row.get::<_, Option<DateTime<Utc>>>("original_purchase_date"),
        Some(ts("2026-07-01T00:00:00Z"))
    );

    // Attribution is rebuilt from the reserved attributes and deleted when nothing is left.
    assert!(
        customer_attribution(&client, "cust_1")
            .await
            .expect("query")
            .is_none()
    );
    sync_customer_attribution(&client, PROJECT, "cust_1", now())
        .await
        .expect("sync");
    let attribution = customer_attribution(&client, "cust_1")
        .await
        .expect("query")
        .expect("attribution");
    assert_eq!(attribution.media_source.as_deref(), Some("Facebook"));
    assert_eq!(attribution.partner_ids, serde_json::json!({}));

    // An Apple campaign id resolves its name from the project's Search Ads connection.
    upsert_customer_attribute(
        &client,
        "cust_1",
        "$appleAdsCampaignId",
        Some("camp1"),
        6000,
    )
    .await
    .expect("campaign id");
    sync_customer_attribution(&client, PROJECT, "cust_1", now())
        .await
        .expect("sync");
    let attribution = customer_attribution(&client, "cust_1")
        .await
        .expect("query")
        .expect("attribution");
    assert_eq!(attribution.campaign.as_deref(), Some("Named Campaign"));
    assert_eq!(attribution.campaign_id.as_deref(), Some("camp1"));
    assert_eq!(attribution.media_source.as_deref(), Some("Facebook"));

    // With no media source left, the Apple Search Ads id is the source.
    upsert_customer_attribute(&client, "cust_1", "$mediaSource", None, 8000)
        .await
        .expect("clear");
    sync_customer_attribution(&client, PROJECT, "cust_1", now())
        .await
        .expect("sync");
    let attribution = customer_attribution(&client, "cust_1")
        .await
        .expect("query")
        .expect("attribution");
    assert_eq!(
        attribution.media_source.as_deref(),
        Some("Apple Search Ads")
    );

    // Nothing left: the row is deleted.
    upsert_customer_attribute(&client, "cust_1", "$appleAdsCampaignId", None, 7000)
        .await
        .expect("clear");
    sync_customer_attribution(&client, PROJECT, "cust_1", now())
        .await
        .expect("sync");
    assert!(
        customer_attribution(&client, "cust_1")
            .await
            .expect("query")
            .is_none()
    );

    // Deleting a customer cascades to its children.
    for (table, expected) in [
        ("customer_aliases", 1),
        ("non_subscriptions", 1),
        ("transactions", 1),
    ] {
        assert_eq!(
            count(
                &client,
                &format!("select count(*) as n from {table} where customer_id = $1"),
                &["cust_4"]
            )
            .await,
            expected,
            "before: {table}"
        );
    }
    client
        .execute("delete from customers where id = $1", &[&"cust_4"])
        .await
        .expect("delete");
    for table in [
        "customer_aliases",
        "customer_attributes",
        "non_subscriptions",
        "transactions",
        "subscriptions",
        "events",
    ] {
        assert_eq!(
            count(
                &client,
                &format!("select count(*) as n from {table} where customer_id = $1"),
                &["cust_4"]
            )
            .await,
            0,
            "after: {table}"
        );
    }
}
