//! The SDK surface on SQLite: the statements of `fr_db::sdk_surface`, `fr_db::rest_v1` and the
//! funnel-event insert in `crate::pay`, run on the same dialect D1 uses.
//!
//! Every test opens an in-memory database, applies the generated schema
//! (`packages/db/migrations-sqlite/0000_init.sql`) and seeds one project with an App Store app, a
//! customer, an entitlement with its product, an offering with two packages, in-app currencies and a
//! subscription. The assertions then run the ported functions, not hand-written SQL, so the SQL the
//! SDK routes execute is the SQL the test proves:
//!
//! - customer info: the rows `build_customer_info` is made from (aliases, attributes, subscriptions,
//!   non-subscriptions, the entitlement map) and the document itself at two request times, which is
//!   the receipt path's entitlement computation;
//! - offerings and the `rcbilling` product list;
//! - the attribute upsert (newest timestamp wins, `attribution_once`);
//! - the currency balances and the spend: one batch, all currencies or none, once per
//!   `Idempotency-Key`, never below zero;
//! - the SDK event batch (`= any($n)` membership and one insert per distinct event id);
//! - the REST v1 actions: promotional grant and revoke, the product/transaction lookups and the
//!   offering override.
//!
//! The seed uses SQL literals (no parameters) so it reads as a fixture; every other statement is
//! the ported one with `$n` placeholders and typed parameters.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use fr_core::customer_info::{CustomerInfoOptions, build_customer_info};
use fr_core::types::{AttributeValue, CustomerState};
use fr_db::Executor;
use fr_db::sdk_surface::SpendError;

const PROJECT: &str = "proj_sdk_sqlite";
const APP: &str = "app_sdk_sqlite";
const CUSTOMER: &str = "cus_sdk_sqlite";
const USER: &str = "sdk-user-1";

const NOW: &str = "2026-09-01T12:00:00.000Z";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// One project: an app, a customer with an alias, an entitlement unlocked by a product, an offering
/// with two packages, a subscription, a one-time purchase and two in-app currencies.
const SEED: &str = r#"
insert into projects (id, name) values ('proj_sdk_sqlite', 'SDK SQLite');
insert into apps (id, project_id, name, type, bundle_id, public_key, created_at)
  values ('app_sdk_sqlite', 'proj_sdk_sqlite', 'Scanner', 'app_store', 'com.example.scanner',
          'appl_sdk_sqlite', '2026-01-01T00:00:00.000Z');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country)
  values ('cus_sdk_sqlite', 'proj_sdk_sqlite', 'sdk-user-1', '2026-08-01T00:00:00.000Z',
          '2026-08-30T00:00:00.000Z', 'FR');
insert into customer_aliases (project_id, app_user_id, customer_id, created_at)
  values ('proj_sdk_sqlite', 'sdk-user-1', 'cus_sdk_sqlite', '2026-08-01T00:00:00.000Z');
insert into customer_attributes (customer_id, key, value, updated_at_ms)
  values ('cus_sdk_sqlite', '$email', 'sdk@example.com', 1000),
         ('cus_sdk_sqlite', '$campaign', 'spring', 1000),
         ('cus_sdk_sqlite', '$keyword', null, 1000);

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration,
                      created_at, test_store_price_micros, test_store_price_currency)
  values ('prod_monthly', 'proj_sdk_sqlite', 'app_sdk_sqlite', 'com.sdk.monthly', 'subscription',
          'Monthly', 'P1M', '2026-01-02T00:00:00.000Z', 4990000, 'USD'),
         ('prod_coins', 'proj_sdk_sqlite', 'app_sdk_sqlite', 'com.sdk.coins', 'consumable',
          'Coins', null, '2026-01-03T00:00:00.000Z', 999000, 'USD');
insert into product_prices (id, product_id, project_id, currency, amount_micros)
  values ('price_monthly_eur', 'prod_monthly', 'proj_sdk_sqlite', 'EUR', 4590000);
insert into entitlements (id, project_id, lookup_key, display_name, state, created_at)
  values ('ent_pro', 'proj_sdk_sqlite', 'pro', 'Pro', 'active', '2026-01-01T00:00:00.000Z');
insert into entitlement_products (entitlement_id, product_id)
  values ('ent_pro', 'prod_monthly');
insert into offerings (id, project_id, lookup_key, display_name, is_current, state, created_at)
  values ('off_default', 'proj_sdk_sqlite', 'default', 'Default', 1, 'active',
          '2026-01-01T00:00:00.000Z');
insert into packages (id, offering_id, lookup_key, display_name, position, created_at)
  values ('pkg_yearly', 'off_default', '$rc_annual', 'Yearly', 2, '2026-01-02T00:00:00.000Z'),
         ('pkg_monthly', 'off_default', '$rc_monthly', 'Monthly', 1, '2026-01-02T00:00:00.000Z');
insert into package_products (package_id, product_id, eligibility_criteria)
  values ('pkg_monthly', 'prod_monthly', 'all'),
         ('pkg_yearly', 'prod_monthly', 'all');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
                           product_identifier, is_sandbox, purchase_date, original_purchase_date,
                           expires_date, period_type, ownership_type, store_transaction_id,
                           original_transaction_id, entitlement_identifier, updated_at)
  values ('sub_sdk_sqlite', 'proj_sdk_sqlite', 'cus_sdk_sqlite', 'app_sdk_sqlite', 'app_store',
          'chain-sdk-1', 'com.sdk.monthly', 0, '2026-08-15T00:00:00.000Z',
          '2026-08-15T00:00:00.000Z', '2026-09-15T00:00:00.000Z', 'normal', 'PURCHASED',
          'txn-sdk-1', 'chain-sdk-1', 'pro', '2026-08-15T00:00:00.000Z');
insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier,
                               store_transaction_id, is_consumable, purchase_date)
  values ('ns_sdk_sqlite', 'proj_sdk_sqlite', 'cus_sdk_sqlite', 'app_sdk_sqlite', 'app_store',
          'com.sdk.coins', 'txn-sdk-coins', 1, '2026-08-20T00:00:00.000Z');
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
                           product_identifier, is_sandbox, purchase_date, original_purchase_date,
                           expires_date, period_type, ownership_type, store_transaction_id,
                           updated_at)
  values ('sub_lifetime', 'proj_sdk_sqlite', 'cus_sdk_sqlite', 'app_sdk_sqlite', 'app_store',
          'chain-life', 'com.sdk.lifetime', 0, '2026-08-10T00:00:00.000Z',
          '2026-08-10T00:00:00.000Z', null, 'normal', 'PURCHASED', 'txn-sdk-life',
          '2026-08-10T00:00:00.000Z'),
         ('sub_lifetime_dated', 'proj_sdk_sqlite', 'cus_sdk_sqlite', 'app_sdk_sqlite', 'app_store',
          'chain-life-dated', 'com.sdk.lifetime', 0, '2026-08-20T00:00:00.000Z',
          '2026-08-20T00:00:00.000Z', '2027-01-01T00:00:00.000Z', 'normal', 'PURCHASED',
          'txn-sdk-life-dated', '2026-08-20T00:00:00.000Z');
insert into subscriber_tokens (hash, project_id, app_id, app_user_id, expires_at)
  values ('token-hash-sdk', 'proj_sdk_sqlite', 'app_sdk_sqlite', 'sdk-user-1',
          '2027-01-01T00:00:00.000Z');
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
                          product_identifier, kind, purchased_at, revenue_usd)
  values ('tx_sdk_sqlite', 'proj_sdk_sqlite', 'cus_sdk_sqlite', 'app_sdk_sqlite', 'app_store',
          'txn-sdk-renewal', 'com.sdk.monthly', 'renewal', '2026-08-15T00:00:00.000Z', 4.99);

insert into virtual_currencies (project_id, code, name, description, state, created_at)
  values ('proj_sdk_sqlite', 'GEMS', 'Gems', 'Shiny', 'active', '2026-01-01T00:00:00.000Z'),
         ('proj_sdk_sqlite', 'COINS', 'Coins', null, 'active', '2026-01-02T00:00:00.000Z'),
         ('proj_sdk_sqlite', 'OLD', 'Retired', null, 'archived', '2026-01-03T00:00:00.000Z');
insert into virtual_currency_balances (customer_id, code, balance)
  values ('cus_sdk_sqlite', 'GEMS', 50),
         ('cus_sdk_sqlite', 'COINS', 5),
         ('cus_sdk_sqlite', 'OLD', 2);

insert into verified_pages (project_id, slug, display_name, chart_type, metrics, show_icon,
                            status, updated_at)
  values ('proj_sdk_sqlite', 'my-app', 'My App', 'number_sparkline', '{"value":42}', 1,
          'published', '2026-08-01T00:00:00.000Z');
insert into media_assets (id, project_id, kind, object_name, original_name, content_type, size,
                          width, height, data_base64)
  values ('asset_icon', 'proj_sdk_sqlite', 'image', 'icon.png', 'icon.png', 'image/png', 4, 64,
          64, 'AAAA'),
         ('asset_file', 'proj_sdk_sqlite', 'file', 'terms.pdf', 'terms.pdf', 'application/pdf',
          4, null, null, 'AAAA');
insert into chart_shares (id, project_id, token, token_hash, chart_name, snapshot, image)
  values ('share_sdk', 'proj_sdk_sqlite', 'tok', 'hash-sdk', 'revenue', '{"points":[]}', null);
insert into ai_share_cards (id, project_id, kind, data)
  values ('card_sdk', 'proj_sdk_sqlite', 'first_sale', '{"product":"Monthly"}');
"#;

async fn seeded() -> fr_db::Client {
    let client = fr_db::open_sqlite_memory().expect("open an in-memory database");
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("apply the SQLite schema");
    client
        .batch_execute(SEED)
        .await
        .expect("seed the SQLite fixture");
    client
}

// ---- Customer info -----------------------------------------------------------------------------

/// The rows `build_customer_info` is made from, and the document at the request time and after the
/// subscription expired: the entitlement computation the receipt path relies on.
#[tokio::test]
async fn customer_info_document_from_sqlite_rows() {
    let client = seeded().await;
    let now = ts(NOW);

    let customer = fr_db::models::find_customer(&client, PROJECT, USER)
        .await
        .expect("find the customer")
        .expect("the alias resolves");
    assert_eq!(customer.id, CUSTOMER);
    assert_eq!(customer.original_app_user_id, USER);
    assert_eq!(customer.first_seen, ts("2026-08-01T00:00:00.000Z"));
    assert_eq!(
        fr_db::models::aliases_of(&client, CUSTOMER)
            .await
            .expect("aliases"),
        vec![USER.to_owned()]
    );

    let attributes = fr_db::models::attributes_for(&client, CUSTOMER)
        .await
        .expect("attributes");
    let keys: Vec<&str> = attributes.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(keys, vec!["$campaign", "$email", "$keyword"]);

    let subscriptions = fr_db::models::subscriptions_for(&client, CUSTOMER)
        .await
        .expect("subscriptions");
    assert_eq!(subscriptions.len(), 3);
    let non_subscriptions = fr_db::models::non_subscriptions_for(&client, CUSTOMER)
        .await
        .expect("non-subscriptions");
    assert_eq!(non_subscriptions.len(), 1);
    let map = fr_db::models::entitlement_map(&client, PROJECT)
        .await
        .expect("entitlement map");
    assert_eq!(map.get("pro"), Some(&vec!["com.sdk.monthly".to_owned()]));

    let state = CustomerState {
        original_app_user_id: customer.original_app_user_id.clone(),
        first_seen: customer.first_seen,
        last_seen: customer.last_seen,
        original_application_version: None,
        original_purchase_date: None,
        management_url: None,
        subscriptions: subscriptions
            .iter()
            .map(fr_db::models::subscription_to_domain)
            .collect::<Result<_, _>>()
            .expect("a representable subscription"),
        non_subscriptions: non_subscriptions
            .iter()
            .map(fr_db::models::non_subscription_to_domain)
            .collect::<Result<_, _>>()
            .expect("a representable purchase"),
        attributes: attributes
            .into_iter()
            .map(|row| {
                (
                    row.key,
                    AttributeValue {
                        value: row.value,
                        updated_at_ms: row.updated_at_ms,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>(),
        access: None,
    };

    let info = build_customer_info(&state, &map, now, CustomerInfoOptions::default());
    assert_eq!(info.subscriber.original_app_user_id, USER);
    let entitlement = info
        .subscriber
        .entitlements
        .get("pro")
        .expect("the subscription unlocks pro");
    assert_eq!(entitlement.product_identifier, "com.sdk.monthly");
    assert!(
        info.subscriber
            .subscriptions
            .contains_key("com.sdk.monthly")
    );
    assert_eq!(
        info.subscriber.non_subscriptions["com.sdk.coins"][0].store_transaction_id,
        "txn-sdk-coins"
    );
    assert!(
        info.subscriber.subscriber_attributes.is_none(),
        "the receipt body carries no attributes"
    );
    let with_attributes = build_customer_info(
        &state,
        &map,
        now,
        CustomerInfoOptions {
            include_attributes: true,
        },
    );
    let attributes = with_attributes
        .subscriber
        .subscriber_attributes
        .expect("the secret-key body carries attributes");
    assert_eq!(
        attributes["$email"].value.as_deref(),
        Some("sdk@example.com")
    );

    // The same computation is what the receipt path asks: the entitlement is active at the request
    // time and inactive once the chain's `expires_date` passed.
    let active = fr_core::compute_entitlements(&state, &map);
    assert_eq!(active.len(), 1);
    assert!(fr_core::is_active(&active[0], now));
    assert!(!fr_core::is_active(
        &active[0],
        ts("2026-10-01T00:00:00.000Z")
    ));
    assert_eq!(
        info.subscriber.entitlements["pro"].expires_date,
        Some(ts("2026-09-15T00:00:00.000Z").into())
    );

    // The lifecycle event a receipt derives from the stored chain: a first purchase.
    let domain = fr_db::models::subscription_to_domain(&subscriptions[0]).expect("a subscription");
    let derived = fr_core::diff_subscription(None, &domain, now);
    assert_eq!(derived[0].event_type, fr_core::EventType::InitialPurchase);
}

// ---- Offerings and the rcbilling catalogue -----------------------------------------------------

#[tokio::test]
async fn offerings_and_billing_products() {
    let client = seeded().await;

    let offerings = fr_db::catalog::active_offerings(&client, PROJECT)
        .await
        .expect("offerings");
    assert_eq!(offerings.len(), 1);
    assert_eq!(offerings[0].lookup_key, "default");
    assert!(offerings[0].is_current);

    let ids = vec![offerings[0].id.clone()];
    let packages = fr_db::catalog::packages_for(&client, &ids)
        .await
        .expect("packages");
    let order: Vec<&str> = packages.iter().map(|row| row.lookup_key.as_str()).collect();
    assert_eq!(order, vec!["$rc_monthly", "$rc_annual"]);

    let packages: Vec<String> = packages.iter().map(|row| row.id.clone()).collect();
    let products = fr_db::catalog::package_products_for(&client, &packages, Some(APP))
        .await
        .expect("package products");
    assert_eq!(products.len(), 2);
    assert!(
        products
            .iter()
            .all(|row| row.store_identifier == "com.sdk.monthly")
    );
    assert!(
        fr_db::catalog::package_products_for(&client, &packages, None)
            .await
            .expect("no app matches nothing")
            .is_empty()
    );

    assert_eq!(
        fr_db::sdk_surface::app_name(&client, APP)
            .await
            .expect("app name")
            .as_deref(),
        Some("Scanner")
    );
    let billing = fr_db::sdk_surface::billing_products(&client, APP)
        .await
        .expect("billing products");
    let identifiers: Vec<&str> = billing
        .iter()
        .map(|row| row.store_identifier.as_str())
        .collect();
    assert_eq!(identifiers, vec!["com.sdk.monthly", "com.sdk.coins"]);
    assert_eq!(billing[0].display_name.as_deref(), Some("Monthly"));
    assert_eq!(billing[0].test_store_price_micros, Some(4_990_000));
    assert_eq!(billing[1].product_type, "consumable");
    assert_eq!(
        fr_db::sdk_surface::customer_country(&client, PROJECT, USER)
            .await
            .expect("country")
            .as_deref(),
        Some("FR")
    );
}

// ---- Attributes --------------------------------------------------------------------------------

#[tokio::test]
async fn attribute_upsert_newest_wins_and_attribution_is_write_once() {
    let client = seeded().await;
    let attributes = |client: &fr_db::Client| {
        let client = client.clone();
        async move {
            fr_db::models::attributes_for(&client, CUSTOMER)
                .await
                .expect("attributes")
                .into_iter()
                .map(|row| (row.key, row.value))
                .collect::<BTreeMap<_, _>>()
        }
    };

    // A newer write wins, an older one is ignored (the upsert's `where updated_at_ms <= excluded`).
    fr_db::sdk_surface::set_attributes(
        &client,
        CUSTOMER,
        &[
            (
                "$email".to_owned(),
                Some("new@example.com".to_owned()),
                2000,
            ),
            ("$name".to_owned(), Some("Ada".to_owned()), 4000),
            ("$campaign".to_owned(), Some("summer".to_owned()), 500),
        ],
        true,
    )
    .await
    .expect("write attributes");
    let stored = attributes(&client).await;
    assert_eq!(stored["$email"].as_deref(), Some("new@example.com"));
    assert_eq!(stored["$name"].as_deref(), Some("Ada"));
    assert_eq!(
        stored["$campaign"].as_deref(),
        Some("spring"),
        "an attribution key set once does not change"
    );

    // `attribution_once = false` is the dashboard's write: it may change the attribution value.
    fr_db::sdk_surface::set_attributes(
        &client,
        CUSTOMER,
        &[("$campaign".to_owned(), Some("autumn".to_owned()), 6000)],
        false,
    )
    .await
    .expect("dashboard write");
    assert_eq!(
        attributes(&client).await["$campaign"].as_deref(),
        Some("autumn")
    );

    // A stored value that is SQL `NULL` may be claimed even with `attribution_once` (the upsert's
    // `value is null` branch), which is how an attribute the SDK never set gets its first value.
    fr_db::sdk_surface::set_attributes(
        &client,
        CUSTOMER,
        &[("$keyword".to_owned(), Some("summer-sale".to_owned()), 7000)],
        true,
    )
    .await
    .expect("claim an empty attribution");
    assert_eq!(
        attributes(&client).await["$keyword"].as_deref(),
        Some("summer-sale")
    );
}

// ---- In-app currencies -------------------------------------------------------------------------

async fn ledger_amounts(client: &fr_db::Client, source_key: &str) -> Vec<(String, i64)> {
    client
        .query(
            "select code, amount from virtual_currency_transactions \
             where customer_id = $1 and source_key = $2 order by code",
            &[&CUSTOMER, &source_key],
        )
        .await
        .expect("ledger")
        .iter()
        .map(|row| (row.get("code"), row.get("amount")))
        .collect()
}

#[tokio::test]
async fn currency_balances_and_the_atomic_spend() {
    let client = seeded().await;

    let balances = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    let codes: Vec<&str> = balances.iter().map(|row| row.code.as_str()).collect();
    assert_eq!(codes, vec!["GEMS", "COINS", "OLD"], "oldest currency first");
    assert_eq!(
        balances[2].balance, 2,
        "an archived currency the customer holds"
    );

    let non_empty = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, false)
        .await
        .expect("balances without empty currencies");
    assert_eq!(non_empty.len(), 3);

    // A spend writes the ledger row and decrements the balance.
    let mut client = client;
    fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("GEMS".to_owned(), 30)],
        Some("idem-1"),
        Some("order-1"),
        ts(NOW),
    )
    .await
    .expect("spend 30 gems");
    assert_eq!(
        ledger_amounts(&client, "idem-1").await,
        vec![("GEMS".to_owned(), -30)]
    );
    let balance = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    assert_eq!(balance[0].balance, 20);

    // The same Idempotency-Key spends nothing again.
    fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("GEMS".to_owned(), 30)],
        Some("idem-1"),
        Some("order-1"),
        ts(NOW),
    )
    .await
    .expect("a retry is a no-op");
    assert_eq!(ledger_amounts(&client, "idem-1").await.len(), 1);
    let balance = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    assert_eq!(balance[0].balance, 20);

    // An unaffordable spend is refused and changes nothing.
    let refused = fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("GEMS".to_owned(), 30)],
        Some("idem-2"),
        None,
        ts(NOW),
    )
    .await;
    assert!(matches!(
        refused,
        Err(SpendError::Insufficient { ref code, balance: 20 }) if code == "GEMS"
    ));
    assert!(ledger_amounts(&client, "idem-2").await.is_empty());
    let balance = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    assert_eq!(
        balance[0].balance, 20,
        "an insufficient spend writes nothing"
    );

    // All currencies or none: COINS cannot cover its half, so GEMS keeps its 20.
    let refused = fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("GEMS".to_owned(), 10), ("COINS".to_owned(), 10)],
        Some("idem-3"),
        None,
        ts(NOW),
    )
    .await;
    assert!(matches!(
        refused,
        Err(SpendError::Insufficient { ref code, balance: 5 }) if code == "COINS"
    ));
    assert!(ledger_amounts(&client, "idem-3").await.is_empty());
    let balance = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    assert_eq!(balance[0].balance, 20);
    assert_eq!(balance[1].balance, 5);

    // A covered multi-currency spend takes both.
    fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("GEMS".to_owned(), 10), ("COINS".to_owned(), 5)],
        Some("idem-4"),
        None,
        ts(NOW),
    )
    .await
    .expect("spend both");
    let balance = fr_db::sdk_surface::currency_balances(&client, PROJECT, CUSTOMER, true)
        .await
        .expect("balances");
    assert_eq!(balance[0].balance, 10);
    assert_eq!(balance[1].balance, 0);

    // A code the project has no currency for is refused before any write.
    let refused = fr_db::sdk_surface::spend_currencies(
        &mut client,
        PROJECT,
        CUSTOMER,
        &[("NOPE".to_owned(), 1)],
        None,
        None,
        ts(NOW),
    )
    .await;
    assert!(matches!(refused, Err(SpendError::NoCurrency(ref code)) if code == "NOPE"));
}

// ---- SDK events --------------------------------------------------------------------------------

#[tokio::test]
async fn sdk_event_batch_membership_and_dedup() {
    let client = seeded().await;
    let now = ts(NOW);
    let app_user_ids = vec![USER.to_owned(), "unknown-user".to_owned()];
    let customer_ids = fr_db::rest_v1::customer_ids_for(&client, PROJECT, &app_user_ids)
        .await
        .expect("alias lookup");
    assert_eq!(
        customer_ids.get(USER).map(String::as_str),
        Some(CUSTOMER),
        "`= any($2)` matches the known alias only"
    );
    assert!(!customer_ids.contains_key("unknown-user"));

    let rows = vec![
        fr_db::rest_v1::SdkEventRow {
            id: "evt-1".to_owned(),
            app_user_id: Some(USER.to_owned()),
            event_type: "paywall_impression".to_owned(),
            is_sandbox: false,
            occurred_at: now,
            payload: serde_json::json!({"id": "pw-1", "session_id": "s-1"}),
        },
        fr_db::rest_v1::SdkEventRow {
            id: "evt-2".to_owned(),
            app_user_id: Some("unknown-user".to_owned()),
            event_type: "ad_impression".to_owned(),
            is_sandbox: true,
            occurred_at: now,
            payload: serde_json::json!({"network": "admob"}),
        },
    ];
    let inserted =
        fr_db::rest_v1::insert_sdk_events(&client, PROJECT, Some(APP), &rows, &customer_ids, now)
            .await
            .expect("insert the batch");
    assert_eq!(inserted, 2);

    // The same batch again writes nothing (one row per `(project, id)`).
    let again =
        fr_db::rest_v1::insert_sdk_events(&client, PROJECT, Some(APP), &rows, &customer_ids, now)
            .await
            .expect("insert the batch again");
    assert_eq!(again, 0);

    let stored = client
        .query(
            "select id, customer_id, is_sandbox, type, payload from sdk_events \
             where project_id = $1 order by id",
            &[&PROJECT],
        )
        .await
        .expect("read the events");
    assert_eq!(stored.len(), 2);
    assert_eq!(
        stored[0].get::<_, Option<String>>("customer_id").as_deref(),
        Some(CUSTOMER)
    );
    assert!(!stored[0].get::<_, bool>("is_sandbox"));
    assert!(stored[1].get::<_, bool>("is_sandbox"));
    assert_eq!(
        stored[1].get::<_, serde_json::Value>("payload")["network"],
        "admob"
    );
}

// ---- REST v1 store actions and the promotional chain -------------------------------------------

#[tokio::test]
async fn rest_v1_lookups_and_promotional_chain() {
    let client = seeded().await;
    let now = ts(NOW);

    // By product, `sub` and `sub:basePlan`.
    let row = fr_db::rest_v1::subscription_by_product(&client, CUSTOMER, "com.sdk.monthly")
        .await
        .expect("lookup")
        .expect("the chain matches the product");
    assert_eq!(row.id, "sub_sdk_sqlite");
    assert!(
        fr_db::rest_v1::subscription_by_product(&client, CUSTOMER, "com.sdk.other")
            .await
            .expect("lookup")
            .is_none()
    );

    // A lifetime chain sorts before a dated one of the same product, exactly like Postgres's
    // `order by expires_date desc` (nulls first); SQLite's default desc puts nulls last, which the
    // ported `(expires_date is null) desc` prefix states explicitly.
    let row = fr_db::rest_v1::subscription_by_product(&client, CUSTOMER, "com.sdk.lifetime")
        .await
        .expect("lookup")
        .expect("the lifetime chain matches the product");
    assert_eq!(row.id, "sub_lifetime");
    assert_eq!(row.expires_date, None);

    // By transaction: the chain's store transaction id, and the ledger's earlier renewal (the
    // product fallback).
    let row = fr_db::rest_v1::subscription_by_transaction(&client, CUSTOMER, "txn-sdk-1")
        .await
        .expect("lookup")
        .expect("the chain's own transaction id");
    assert_eq!(row.id, "sub_sdk_sqlite");
    let row = fr_db::rest_v1::subscription_by_transaction(&client, CUSTOMER, "txn-sdk-renewal")
        .await
        .expect("lookup")
        .expect("the ledger names the chain's product");
    assert_eq!(row.id, "sub_sdk_sqlite");

    // A one-time purchase by its store transaction id, else a subscription period.
    match fr_db::rest_v1::transaction_target(&client, CUSTOMER, "txn-sdk-coins")
        .await
        .expect("target")
    {
        Some(fr_db::rest_v1::TransactionTarget::Purchase(purchase)) => {
            assert_eq!(purchase.id, "ns_sdk_sqlite");
        }
        _ => panic!("a one-time purchase is the target"),
    }
    assert!(matches!(
        fr_db::rest_v1::transaction_target(&client, CUSTOMER, "txn-sdk-1")
            .await
            .expect("target"),
        Some(fr_db::rest_v1::TransactionTarget::Subscription(_))
    ));

    // The promotional grant, its idempotency and the revoke.
    let inserted = fr_db::rest_v1::insert_promotional(
        &client,
        "sub_promo_sdk",
        PROJECT,
        CUSTOMER,
        "promo-chain-1",
        "promo-txn-1",
        "com.sdk.monthly",
        "pro",
        ts("2026-08-25T00:00:00.000Z"),
        Some(ts("2026-09-25T00:00:00.000Z")),
        now,
    )
    .await
    .expect("grant the promotion");
    assert!(inserted);
    let again = fr_db::rest_v1::insert_promotional(
        &client,
        "sub_promo_sdk_2",
        PROJECT,
        CUSTOMER,
        "promo-chain-1",
        "promo-txn-1",
        "com.sdk.monthly",
        "pro",
        ts("2026-08-25T00:00:00.000Z"),
        Some(ts("2026-09-25T00:00:00.000Z")),
        now,
    )
    .await
    .expect("a second grant of the same chain");
    assert!(!again, "the chain is written once");

    let chains = fr_db::rest_v1::promotional_chains(&client, CUSTOMER, "pro")
        .await
        .expect("promotional chains");
    assert_eq!(chains.len(), 1);
    assert_eq!(chains[0].store_key, "promo-chain-1");
    assert_eq!(chains[0].purchase_date, ts("2026-08-25T00:00:00.000Z"));

    fr_db::rest_v1::expire_promotional(&client, PROJECT, "promo-chain-1", now)
        .await
        .expect("revoke the promotion");
    let chains = fr_db::rest_v1::promotional_chains(&client, CUSTOMER, "pro")
        .await
        .expect("promotional chains");
    assert_eq!(chains[0].expires_date, Some(now));

    // The offering override, set and cleared.
    fr_db::rest_v1::set_offering_override(&client, CUSTOMER, Some("off_default"))
        .await
        .expect("set the override");
    let override_id = fr_db::catalog::offering_override(&client, CUSTOMER)
        .await
        .expect("override")
        .expect("the customer has an override");
    assert_eq!(override_id, "off_default");
    fr_db::rest_v1::set_offering_override(&client, CUSTOMER, None)
        .await
        .expect("clear the override");
    assert!(
        fr_db::catalog::offering_override(&client, CUSTOMER)
            .await
            .expect("override")
            .is_none()
    );

    // The app a store action speaks for: the given app, else the project's app of that type.
    assert!(
        fr_db::rest_v1::action_app(&client, PROJECT, None, "app_store")
            .await
            .expect("app of the store type")
            .is_some()
    );
    assert!(
        fr_db::rest_v1::action_app(&client, PROJECT, None, "play_store")
            .await
            .expect("no app of that type")
            .is_none()
    );
}

// ---- The remaining SDK lookups -----------------------------------------------------------------

#[tokio::test]
async fn public_lookups_and_support_ticket() {
    let client = seeded().await;
    let now = ts(NOW);

    let page = fr_db::sdk_surface::verified_page(&client, "my-app")
        .await
        .expect("verified page")
        .expect("the slug is published");
    assert_eq!(page.display_name, "My App");
    assert_eq!(page.metrics["value"], 42);
    assert!(page.show_icon);
    assert_eq!(page.updated_at, ts("2026-08-01T00:00:00.000Z"));

    let asset = fr_db::sdk_surface::media_asset_by_object(&client, PROJECT, "icon.png")
        .await
        .expect("asset")
        .expect("the object exists");
    assert_eq!(asset.width, Some(64));
    assert!(
        fr_db::sdk_surface::image_asset(&client, PROJECT, "asset_icon")
            .await
            .expect("image asset")
            .is_some()
    );
    assert!(
        fr_db::sdk_surface::image_asset(&client, PROJECT, "asset_file")
            .await
            .expect("not an image")
            .is_none()
    );

    fr_db::sdk_surface::save_config_blob(&client, "blob-ref", "{\"a\":1}")
        .await
        .expect("save blob");
    fr_db::sdk_surface::save_config_blob(&client, "blob-ref", "{\"a\":2}")
        .await
        .expect("the second save is a no-op");
    assert_eq!(
        fr_db::sdk_surface::config_blob(&client, "blob-ref")
            .await
            .expect("blob")
            .as_deref(),
        Some("{\"a\":1}")
    );

    let share = fr_db::sdk_surface::chart_share_by_hash(&client, "hash-sdk")
        .await
        .expect("chart share")
        .expect("the hash exists");
    assert!(share.image.is_none());
    assert!(share.revoked_at.is_none());
    fr_db::sdk_surface::save_chart_share_image(&client, &share.id, "png")
        .await
        .expect("save the image");
    let share = fr_db::sdk_surface::chart_share_by_hash(&client, "hash-sdk")
        .await
        .expect("chart share")
        .expect("the hash exists");
    assert_eq!(share.image.as_deref(), Some("png"));

    let card = fr_db::sdk_surface::first_sale_card(&client, "card_sdk")
        .await
        .expect("share card")
        .expect("the card exists");
    assert_eq!(card.0, "card_sdk");
    assert_eq!(card.1["product"], "Monthly");

    fr_db::sdk_surface::insert_support_ticket(
        &client,
        "tkt_sdk",
        PROJECT,
        Some(APP),
        Some(CUSTOMER),
        USER,
        "sdk@example.com",
        "Cannot restore",
        Some("support@example.com"),
        now,
    )
    .await
    .expect("insert the ticket");
    let ticket = client
        .query_one(
            "select app_user_id, customer_email, emailed_to, status from support_tickets \
             where id = $1",
            &[&"tkt_sdk"],
        )
        .await
        .expect("read the ticket");
    assert_eq!(ticket.get::<_, String>("app_user_id"), USER);
    assert_eq!(
        ticket.get::<_, Option<String>>("emailed_to").as_deref(),
        Some("support@example.com")
    );
    assert_eq!(ticket.get::<_, String>("status"), "open");
}

// ---- Subscriber delete -------------------------------------------------------------------------

/// `DELETE /v1/subscribers/{id}`: the app user's subscriber tokens and the customer row, in one
/// batch; the aliases, attributes and purchases cascade.
#[tokio::test]
async fn delete_customer_removes_tokens_and_cascades() {
    let client = seeded().await;
    assert_eq!(
        client
            .query(
                "select hash from subscriber_tokens where project_id = $1",
                &[&PROJECT]
            )
            .await
            .expect("tokens")
            .len(),
        1
    );

    fr_db::rest_v1::delete_customer(&client, PROJECT, CUSTOMER)
        .await
        .expect("delete the subscriber");

    for table in [
        "customers",
        "customer_aliases",
        "customer_attributes",
        "subscriptions",
        "non_subscriptions",
        "virtual_currency_balances",
        "subscriber_tokens",
    ] {
        let sql = format!("select count(*) as n from {table} where project_id = $1");
        let count: i64 = if table == "customer_attributes" || table == "virtual_currency_balances" {
            client
                .query_one(
                    &format!("select count(*) as n from {table} where customer_id = $1"),
                    &[&CUSTOMER],
                )
                .await
                .expect("count")
                .get("n")
        } else {
            client
                .query_one(&sql, &[&PROJECT])
                .await
                .expect("count")
                .get("n")
        };
        assert_eq!(count, 0, "{table} cascaded");
    }

    assert!(
        fr_db::models::find_customer(&client, PROJECT, USER)
            .await
            .expect("find")
            .is_none()
    );
}
