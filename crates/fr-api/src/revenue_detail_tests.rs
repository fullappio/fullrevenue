//! The purchase pipeline's revenue details (OPEN #23 and #25) against the test database, calling
//! `applyPurchases` directly like `apps/server/test/store-tax.test.ts` does:
//! - the ledger stores the tax a store reported inside the price (`rowTax`), a refund carries the
//!   sale's tax, and a period first recorded at a placeholder price of 0 is re-priced;
//! - events carry the project's commission context (`commissionRateFor`: Small Business Program
//!   dates, Google Play's $1M tier), the customer's `experiments` and, on REFUND_REVERSED,
//!   `renewal_number`;
//! - a receipt that merges an anonymous owner records SUBSCRIBER_ALIAS;
//! - a re-posted unsigned StoreKit 1 receipt (no plan, no offer) keeps the stored plan and offer;
//! - an imported chain keyed by another of its transaction ids is adopted
//!   (`chainTransactionIds`).

use chrono::{DateTime, Duration, Utc};
use fr_core::types::{OfferType, OwnershipType, PeriodType, Price, Store};
use fr_db::Executor;
use fr_stores::apple::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use fr_test_support::{TestDb, connect_ready};
use serde_json::{Value, json};

use super::{ApplyContext, apply_purchases};

const PROJECT: &str = "proj_rev";

const SEED: &str = r#"
insert into projects (id, name) values ('proj_rev', 'Revenue');
insert into apps (id, project_id, name, type, public_key, credentials) values
  ('app_ios', 'proj_rev', 'iOS', 'app_store', 'appl_rev', '{"small_business_program": {"periods": [{"entry_date": "2026-01-01"}]}}'),
  ('app_mac', 'proj_rev', 'Mac', 'mac_app_store', 'mac_rev', '{}'),
  ('app_play', 'proj_rev', 'Play', 'play_store', 'goog_rev', '{}'),
  ('app_web', 'proj_rev', 'Web', 'stripe', 'strp_rev', '{}');
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("timestamp")
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    ts("2026-09-01T00:00:00Z")
}

fn context(app_id: &str, user: &str, at: DateTime<Utc>, from_device: bool) -> ApplyContext {
    ApplyContext {
        project_id: PROJECT.to_owned(),
        app_id: Some(app_id.to_owned()),
        app_user_id: user.to_owned(),
        now: at,
        presented_offering_id: None,
        customer_created: false,
        from_device,
    }
}

fn price(amount: f64, currency: &str, tax: Option<f64>) -> Option<Price> {
    Some(Price {
        amount,
        currency: currency.to_owned(),
        tax,
    })
}

fn one_time(store: Store, id: &str, at: DateTime<Utc>, price: Option<Price>) -> VerifiedOneTime {
    VerifiedOneTime {
        store,
        product_identifier: "lifetime".to_owned(),
        store_transaction_id: id.to_owned(),
        is_sandbox: false,
        is_consumable: false,
        purchase_date: at,
        refunded_at: None,
        price,
        country_code: Some("DE".to_owned()),
        app_account_token: None,
        revocation_reason: None,
    }
}

fn subscription(
    store: Store,
    key: &str,
    transaction: &str,
    at: DateTime<Utc>,
) -> VerifiedSubscription {
    VerifiedSubscription {
        store,
        store_key: key.to_owned(),
        product_identifier: "pro_monthly".to_owned(),
        product_plan_identifier: None,
        is_sandbox: false,
        purchase_date: at,
        original_purchase_date: at,
        expires_date: Some(at + Duration::days(30)),
        period_type: PeriodType::Normal,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at: None,
        billing_issues_detected_at: None,
        grace_period_expires_date: None,
        refunded_at: None,
        store_transaction_id: transaction.to_owned(),
        original_transaction_id: key.to_owned(),
        price: price(9.99, "USD", Some(0.0)),
        country_code: Some("US".to_owned()),
        auto_renew_product_id: None,
        price_increase_status: Reported::Unstated,
        cancel_reason: Reported::Unstated,
        offer_type: None,
        offer_id: None,
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: None,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    }
}

async fn customer(client: &fr_db::Client, user: &str) -> fr_db::models::CustomerRow {
    fr_db::models::get_or_create_customer(client, PROJECT, user, now())
        .await
        .expect("customer")
        .0
}

async fn event(client: &fr_db::Client, event_type: &str) -> Value {
    let row = client
        .query_one(
            "select payload from events where type = $1 order by created_at desc limit 1",
            &[&event_type],
        )
        .await
        .expect("event");
    row.get::<_, Value>("payload")["event"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ledger_keeps_the_reported_tax_and_a_refund_carries_the_sales_tax() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let owner = customer(&client, "taxed").await;
    let purchases = [
        VerifiedPurchase::NonSubscription(one_time(
            Store::Stripe,
            "pi_taxed",
            now(),
            price(11.9, "USD", Some(1.9)),
        )),
        VerifiedPurchase::NonSubscription(one_time(
            Store::Stripe,
            "pi_plain",
            now(),
            price(11.9, "USD", None),
        )),
    ];
    let owner = apply_purchases(
        &mut client,
        owner,
        &purchases,
        &context("app_web", "taxed", now(), false),
    )
    .await
    .expect("apply");
    let later = now() + Duration::days(2);
    // The refund notification states no tax.
    let mut refunded = one_time(Store::Stripe, "pi_taxed", now(), price(11.9, "USD", None));
    refunded.refunded_at = Some(later);
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::NonSubscription(refunded)],
        &context("app_web", "taxed", later, false),
    )
    .await
    .expect("refund");
    let rows = client
        .query(
            "select store_transaction_id, kind, tax_amount, tax_source from transactions \
             order by store_transaction_id, kind",
            &[],
        )
        .await
        .expect("ledger");
    let rows: Vec<(String, String, Option<f64>, Option<String>)> = rows
        .iter()
        .map(|row| {
            (
                row.get("store_transaction_id"),
                row.get("kind"),
                row.get("tax_amount"),
                row.get("tax_source"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("pi_plain".to_owned(), "one_time".to_owned(), None, None),
            (
                "pi_taxed".to_owned(),
                "one_time".to_owned(),
                Some(1.9),
                Some("store".to_owned())
            ),
            (
                "pi_taxed".to_owned(),
                "refund".to_owned(),
                Some(1.9),
                Some("store".to_owned())
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_period_first_recorded_at_price_zero_is_repriced_when_paid() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let owner = customer(&client, "stripe").await;
    let mut open = subscription(Store::Stripe, "sub_1", "in_1", now());
    open.price = price(0.0, "USD", None);
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(open.clone())],
        &context("app_web", "stripe", now(), false),
    )
    .await
    .expect("open invoice");
    let mut paid = open;
    paid.price = price(9.99, "USD", Some(0.5));
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(paid)],
        &context("app_web", "stripe", now() + Duration::minutes(5), false),
    )
    .await
    .expect("paid invoice");
    let row = client
        .query_one(
            "select revenue_usd, price_amount, price_currency, tax_amount, tax_source, \
             (select count(*) from transactions) as n from transactions where kind = 'purchase'",
            &[],
        )
        .await
        .expect("ledger row");
    assert_eq!(row.get::<_, i64>("n"), 1);
    assert_eq!(row.get::<_, f64>("revenue_usd"), 9.99);
    assert_eq!(row.get::<_, Option<f64>>("price_amount"), Some(9.99));
    assert_eq!(
        row.get::<_, Option<String>>("price_currency").as_deref(),
        Some("USD")
    );
    assert_eq!(row.get::<_, Option<f64>>("tax_amount"), Some(0.5));
    assert_eq!(
        row.get::<_, Option<String>>("tax_source").as_deref(),
        Some("store")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_use_the_small_business_program_and_the_play_tier() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;

    // `app_ios` is in the Small Business Program since 2026-01-01; `app_mac` is not.
    let owner = customer(&client, "apple").await;
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(subscription(
            Store::AppStore,
            "1000",
            "1000",
            now(),
        ))],
        &context("app_ios", "apple", now(), true),
    )
    .await
    .expect("iOS purchase");
    assert_eq!(
        event(&client, "INITIAL_PURCHASE").await["commission_percentage"],
        json!(0.15)
    );
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(subscription(
            Store::MacAppStore,
            "2000",
            "2000",
            now() + Duration::seconds(1),
        ))],
        &context("app_mac", "apple", now() + Duration::seconds(1), true),
    )
    .await
    .expect("Mac purchase");
    assert_eq!(
        event(&client, "INITIAL_PURCHASE").await["commission_percentage"],
        json!(0.3)
    );

    // Google Play one-time purchases pay 15% until the app sold $1M this year, then 30%.
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
             store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, revenue_usd) \
             select 'txn_big', 'proj_rev', id, 'app_play', 'play_store', 'GPA.big', 'bundle', \
             'one_time', false, $1, 1000000 from customers where project_id = 'proj_rev' limit 1",
            &[&ts("2026-02-01T00:00:00Z")],
        )
        .await
        .expect("a big sale");
    let player = customer(&client, "player").await;
    let mut gems = one_time(
        Store::PlayStore,
        "GPA.gems",
        now(),
        price(4.99, "USD", Some(0.0)),
    );
    gems.country_code = Some("BR".to_owned());
    apply_purchases(
        &mut client,
        player,
        &[VerifiedPurchase::NonSubscription(gems)],
        &context("app_play", "player", now(), true),
    )
    .await
    .expect("Play purchase");
    assert_eq!(
        event(&client, "NON_RENEWING_PURCHASE").await["commission_percentage"],
        json!(0.3)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_list_experiments_and_a_reversal_counts_the_renewals() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let owner = customer(&client, "tester").await;
    client
        .execute(
            "insert into experiments (id, project_id, name, status) values \
             ('exp_1', 'proj_rev', 'Price test', 'running')",
            &[],
        )
        .await
        .expect("experiment");
    client
        .execute(
            "insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at, \
             is_sandbox) values ('exp_1', $1, 'b', $2, false)",
            &[&owner.id, &ts("2026-08-01T00:00:00Z")],
        )
        .await
        .expect("enrollment");

    let first = subscription(Store::AppStore, "3000", "3000", now());
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(first.clone())],
        &context("app_mac", "tester", now(), true),
    )
    .await
    .expect("purchase");
    let initial = event(&client, "INITIAL_PURCHASE").await;
    assert_eq!(
        initial["experiments"],
        json!([{
            "experiment_id": "exp_1",
            "experiment_variant": "b",
            "enrolled_at_ms": ts("2026-08-01T00:00:00Z").timestamp_millis(),
        }])
    );
    assert!(initial.get("renewal_number").is_none());

    let renewed_at = now() + Duration::days(30);
    let mut renewal = first.clone();
    renewal.purchase_date = renewed_at;
    renewal.expires_date = Some(renewed_at + Duration::days(30));
    renewal.store_transaction_id = "3001".to_owned();
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(renewal.clone())],
        &context("app_mac", "tester", renewed_at, true),
    )
    .await
    .expect("renewal");
    let refunded_at = renewed_at + Duration::days(1);
    let mut refunded = renewal.clone();
    refunded.refunded_at = Some(refunded_at);
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(refunded)],
        &context("app_mac", "tester", refunded_at, true),
    )
    .await
    .expect("refund");
    let reversed_at = refunded_at + Duration::days(1);
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(renewal)],
        &context("app_mac", "tester", reversed_at, true),
    )
    .await
    .expect("reversal");
    let reversal = event(&client, "REFUND_REVERSED").await;
    assert_eq!(reversal["renewal_number"], json!(1));
    assert_eq!(reversal["experiments"][0]["experiment_id"], "exp_1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_receipt_that_merges_an_anonymous_owner_records_subscriber_alias() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let anonymous_id = "$RCAnonymousID:0123456789abcdef0123456789abcdef";
    let anonymous = customer(&client, anonymous_id).await;
    let chain = subscription(Store::AppStore, "4000", "4000", now());
    apply_purchases(
        &mut client,
        anonymous,
        &[VerifiedPurchase::Subscription(chain.clone())],
        &context("app_mac", anonymous_id, now(), true),
    )
    .await
    .expect("anonymous purchase");
    let known = customer(&client, "known_user").await;
    let later = now() + Duration::minutes(1);
    let owner = apply_purchases(
        &mut client,
        known.clone(),
        &[VerifiedPurchase::Subscription(chain)],
        &context("app_mac", "known_user", later, true),
    )
    .await
    .expect("restore");
    assert_eq!(owner.id, known.id);
    let alias = event(&client, "SUBSCRIBER_ALIAS").await;
    // The payload's fields (serde_json keeps keys sorted, so the TypeScript's order is not
    // compared here).
    let mut keys: Vec<&str> = alias
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "aliases",
            "app_id",
            "app_user_id",
            "event_timestamp_ms",
            "id",
            "original_app_user_id",
            "subscriber_attributes",
            "type",
        ]
    );
    assert_eq!(alias["app_user_id"], "known_user");
    assert_eq!(alias["app_id"], "app_mac");
    assert_eq!(alias["original_app_user_id"], "known_user");
    let mut aliases: Vec<String> =
        serde_json::from_value(alias["aliases"].clone()).expect("aliases");
    aliases.sort();
    assert_eq!(aliases, [anonymous_id, "known_user"]);
    let environment: String = client
        .query_one(
            "select environment from events where type = 'SUBSCRIBER_ALIAS'",
            &[],
        )
        .await
        .expect("row")
        .get("environment");
    assert_eq!(environment, "production");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reposted_unsigned_receipt_keeps_the_stored_plan_and_offer() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let owner = customer(&client, "sk1").await;
    let mut signed = subscription(Store::AppStore, "5000", "5000", now());
    signed.product_plan_identifier = Some("MONTHLY".to_owned());
    signed.offer_type = Some(OfferType::Promotional);
    signed.offer_id = Some("spring".to_owned());
    let owner = apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(signed.clone())],
        &context("app_mac", "sk1", now(), true),
    )
    .await
    .expect("signed");
    let mut unsigned = signed;
    unsigned.product_plan_identifier = None;
    unsigned.offer_type = None;
    unsigned.offer_id = None;
    unsigned.plan_and_offer_unstated = true;
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(unsigned)],
        &context("app_mac", "sk1", now() + Duration::minutes(1), true),
    )
    .await
    .expect("unsigned");
    let row = client
        .query_one(
            "select product_plan_identifier, offer_type, offer_id from subscriptions \
             where store_key = '5000'",
            &[],
        )
        .await
        .expect("row");
    assert_eq!(
        row.get::<_, Option<String>>("product_plan_identifier")
            .as_deref(),
        Some("MONTHLY")
    );
    assert_eq!(
        row.get::<_, Option<String>>("offer_type").as_deref(),
        Some("promotional")
    );
    assert_eq!(
        row.get::<_, Option<String>>("offer_id").as_deref(),
        Some("spring")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chain_imported_under_another_transaction_id_is_adopted() {
    let database = TestDb::start(SEED).await;
    let mut client = connect_ready(&database.url()).await;
    let owner = customer(&client, "imported").await;
    // The import knew the chain only by an older transaction id of it.
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
             period_type, ownership_type, store_transaction_id, updated_at) values \
             ('sub_imp', 'proj_rev', $1, 'app_mac', 'mac_app_store', '6001', 'pro_monthly', false, \
             $2, $2, $3, 'normal', 'PURCHASED', '6001', $2)",
            &[&owner.id, &(now() - Duration::days(30)), &now()],
        )
        .await
        .expect("imported chain");
    let mut device = subscription(Store::MacAppStore, "6000", "6002", now());
    device.chain_transaction_ids = vec!["6000".to_owned(), "6001".to_owned(), "6002".to_owned()];
    apply_purchases(
        &mut client,
        owner,
        &[VerifiedPurchase::Subscription(device)],
        &context("app_mac", "imported", now(), true),
    )
    .await
    .expect("device post");
    let rows = client
        .query(
            "select id, store_key from subscriptions where project_id = 'proj_rev'",
            &[],
        )
        .await
        .expect("chains");
    assert_eq!(rows.len(), 1, "the imported row is re-keyed, not doubled");
    assert_eq!(rows[0].get::<_, String>("id"), "sub_imp");
    assert_eq!(rows[0].get::<_, String>("store_key"), "6000");
    let types: Vec<String> = client
        .query("select type from events", &[])
        .await
        .expect("events")
        .iter()
        .map(|row| row.get("type"))
        .collect();
    assert!(!types.contains(&"INITIAL_PURCHASE".to_owned()), "{types:?}");
}
