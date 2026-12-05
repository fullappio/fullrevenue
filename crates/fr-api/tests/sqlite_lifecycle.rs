//! Block E's SQL on SQLite: lifecycle, ads, billing, web checkout, paywalls and funnels.
//!
//! Every test opens a fresh in-memory database, applies the generated SQLite schema
//! (`packages/db/migrations-sqlite`) and runs a seed translated for SQLite (`tests/sqlite/*.sql`,
//! booleans 0/1, arrays and JSONB as JSON text, RFC 3339 timestamps with milliseconds). It then
//! calls the `fr-db` functions the routes use and asserts on rows, which is what proves the ported
//! statements run on SQLite/D1: no `make_interval`, `to_char`, `jsonb_set`, `lateral`, `unnest`,
//! `for update` or interactive transaction is left on these paths.
//!
//! Run it with:
//!
//! ```text
//! cargo test -p fr-api --test sqlite_lifecycle
//! ```

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::json;

use fr_db::db::Executor;
use fr_db::paywalls::{self, NewPaywall, PaywallWrite};
use fr_db::web::{self, NewFunnel};
use fr_db::{Client, ads, billing, lifecycle, open_sqlite_memory, web_checkout};

/// The fixed clock the suites use (`2026-09-01T12:00:00Z`, with milliseconds once stored).
const NOW: &str = "2026-09-01T12:00:00.000Z";

const LIFECYCLE_SEED: &str = include_str!("sqlite/lifecycle_seed.sql");
const WEB_CHECKOUT_SEED: &str = include_str!("sqlite/web_checkout_seed.sql");

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(NOW)
        .expect("a valid timestamp")
        .with_timezone(&Utc)
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a valid timestamp")
        .with_timezone(&Utc)
}

/// An in-memory database with the core schema and `seed` applied.
async fn database(seed: &str) -> Client {
    let client = open_sqlite_memory().expect("open an in-memory SQLite database");
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("apply the SQLite schema");
    if !seed.trim().is_empty() {
        client
            .batch_execute(seed)
            .await
            .expect("seed the SQLite database");
    }
    client
}

/// The customer-center configuration with `overrides` stored on the project.
#[tokio::test]
async fn customer_center_settings_merge_over_the_defaults() {
    let client = database(LIFECYCLE_SEED).await;

    // The default body names the project's admin as support.
    let config = lifecycle::customer_center_config_of(&client, "proj_life")
        .await
        .expect("customer center config");
    assert_eq!(config["support"]["email"], "owner@life.test");
    assert_eq!(config["screens"]["MANAGEMENT"]["type"], "MANAGEMENT");

    // Stored overrides merge into the default body, level by level: the accent replaces the
    // light-mode colour, the dark mode and every other screen stay.
    client
        .execute(
            "update projects set customer_center = $2 where id = $1",
            &[
                &"proj_life",
                &json!({
                    "appearance": { "light": { "accent": "#123456" } },
                    "support": { "email": "help@life.test" }
                }),
            ],
        )
        .await
        .expect("store overrides");
    let merged = lifecycle::customer_center_config_of(&client, "proj_life")
        .await
        .expect("merged config");
    assert_eq!(
        merged["appearance"]["light"]["accent"], "#123456",
        "the stored override is kept"
    );
    assert_eq!(
        merged["appearance"]["dark"],
        lifecycle::default_customer_center("help@life.test")["appearance"]["dark"],
        "the sibling branch survives the merge"
    );
    assert_eq!(merged["support"]["email"], "help@life.test");
    assert_eq!(merged["screens"]["NO_ACTIVE"]["type"], "NO_ACTIVE");
    assert_eq!(
        lifecycle::stored_customer_center(&client, "proj_life")
            .await
            .expect("stored"),
        Some(json!({
            "appearance": { "light": { "accent": "#123456" } },
            "support": { "email": "help@life.test" }
        }))
    );
}

/// Support tickets: the page, the status filter and the close/reopen write.
#[tokio::test]
async fn support_tickets_list_and_change_status() {
    let client = database(LIFECYCLE_SEED).await;

    let open = lifecycle::list_tickets(&client, "proj_life", Some("open"), None, 10)
        .await
        .expect("open tickets");
    assert_eq!(
        open.iter()
            .map(|ticket| ticket.id.as_str())
            .collect::<Vec<_>>(),
        ["tkt_life_2", "tkt_life_1"],
        "newest first, closed ones filtered out"
    );
    assert_eq!(open[0].customer_email, "ana@example.com");
    assert_eq!(open[0].status, "open");
    assert_eq!(open[0].created_at, at("2026-08-31T09:00:00.000Z"));
    assert!(open[0].closed_at.is_none());

    // The keyset cursor pages past the newest row.
    let page = lifecycle::list_tickets(
        &client,
        "proj_life",
        None,
        Some((&at("2026-08-31T09:00:00.000Z"), "tkt_life_2")),
        10,
    )
    .await
    .expect("second page");
    assert_eq!(
        page.iter()
            .map(|ticket| ticket.id.as_str())
            .collect::<Vec<_>>(),
        ["tkt_life_1", "tkt_life_3"]
    );

    let closed = lifecycle::set_ticket_status(&client, "tkt_life_1", "closed", now())
        .await
        .expect("close");
    assert_eq!(closed.status, "closed");
    assert_eq!(closed.closed_at, Some(now()));
    assert_eq!(
        lifecycle::find_ticket(&client, "proj_life", "tkt_life_1")
            .await
            .expect("find")
            .expect("the ticket")
            .status,
        "closed"
    );
    assert_eq!(
        lifecycle::list_tickets(&client, "proj_life", Some("open"), None, 10)
            .await
            .expect("open after close")
            .len(),
        1
    );
    assert!(
        lifecycle::find_ticket(&client, "proj_other", "tkt_life_1")
            .await
            .expect("other project")
            .is_none(),
        "tickets are project-scoped"
    );
}

/// Retention offers: read, insert, patch and delete, with the product mapping as JSON text.
#[tokio::test]
async fn retention_offers_round_trip() {
    let client = database(LIFECYCLE_SEED).await;

    let offers = lifecycle::retention_offers(&client, "proj_life")
        .await
        .expect("offers");
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].id, "rto_life_cancel");
    assert_eq!(offers[0].trigger, "cancel");
    assert_eq!(
        offers[0].product_mapping.get("life_pro_monthly"),
        Some(&"offer_50".to_owned())
    );
    assert!(offers[0].active);

    let mut mapping = BTreeMap::new();
    mapping.insert("life_pro_monthly".to_owned(), "offer_25".to_owned());
    let inserted = lifecycle::insert_offer(
        &client,
        &lifecycle::NewOffer {
            id: "rto_life_refund",
            project_id: "proj_life",
            trigger: "refund",
            name: "Keep 25%",
            title: "Stay with 25% off",
            subtitle: "",
            store: "app_store",
            product_mapping: &mapping,
            active: true,
            created_at: now(),
        },
    )
    .await
    .expect("insert an offer");
    assert_eq!(inserted.product_mapping.len(), 1);
    assert_eq!(
        lifecycle::retention_offers(&client, "proj_life")
            .await
            .expect("two offers")
            .len(),
        2
    );

    // A patch only touches the members it names (the `coalesce($n::text, column)` rewrite).
    let patched = lifecycle::update_offer(
        &client,
        "rto_life_refund",
        &lifecycle::OfferPatch {
            trigger: None,
            name: Some("Keep 30%".to_owned()),
            title: None,
            subtitle: None,
            store: None,
            product_mapping: None,
            active: Some(false),
        },
        now(),
    )
    .await
    .expect("patch");
    assert_eq!(patched.name, "Keep 30%");
    assert_eq!(patched.title, "Stay with 25% off");
    assert!(!patched.active);
    assert_eq!(patched.updated_at, Some(now()));

    lifecycle::delete_offer(&client, "rto_life_refund")
        .await
        .expect("delete");
    assert_eq!(
        lifecycle::retention_offers(&client, "proj_life")
            .await
            .expect("offers after delete")
            .len(),
        1
    );
}

/// Refund Control: the settings + policies save (one `batch`) and the request numbers.
#[tokio::test]
async fn refund_control_saves_in_one_batch_and_counts_requests() {
    let mut client = database(LIFECYCLE_SEED).await;

    let settings = json!({ "allow_refunds": true, "window_days": 14 });
    let policies = vec![
        lifecycle::SavePolicy {
            id: Some("rfp_life".to_owned()),
            new_id: None,
            name: "iOS within 14 days".to_owned(),
            template: "first_purchase_date".to_owned(),
            rules: json!({ "groups": [] }),
            preference: "prefer_refund".to_owned(),
        },
        lifecycle::SavePolicy {
            id: None,
            new_id: Some("rfp_life_new".to_owned()),
            name: "Everything else".to_owned(),
            template: "custom".to_owned(),
            rules: json!({ "groups": [] }),
            preference: "do_not_respond".to_owned(),
        },
    ];
    lifecycle::save_refund_control(
        &mut client,
        "proj_life",
        settings.as_object(),
        Some(&policies),
        now(),
    )
    .await
    .expect("save refund control");

    // The settings were merged into a null column, and both policies are in position order.
    let stored = lifecycle::project_refund_settings(&client, "proj_life")
        .await
        .expect("stored settings")
        .expect("settings");
    assert_eq!(stored["allow_refunds"], true);
    assert_eq!(stored["window_days"], 14);
    let saved = lifecycle::refund_policies(&client, "proj_life")
        .await
        .expect("policies");
    assert_eq!(
        saved
            .iter()
            .map(|policy| policy.id.as_str())
            .collect::<Vec<_>>(),
        ["rfp_life", "rfp_life_new"]
    );
    assert_eq!(saved[0].name, "iOS within 14 days");
    assert_eq!(saved[1].position, 1);

    // A second save without the new policy drops it (the delete half of the batch).
    lifecycle::save_refund_control(&mut client, "proj_life", None, Some(&policies[..1]), now())
        .await
        .expect("save again");
    assert_eq!(
        lifecycle::refund_policies(&client, "proj_life")
            .await
            .expect("policies after re-save")
            .len(),
        1
    );

    let stats = lifecycle::refund_stats(&client, "proj_life", 30, false, now())
        .await
        .expect("refund stats");
    assert_eq!(stats["requests"]["approved"], 1);
    assert_eq!(stats["requests"]["declined"], 1);
    assert_eq!(stats["requests"]["pending"], 1);
    assert_eq!(stats["requests"]["total"], 3);
    assert_eq!(stats["amount_in_usd"]["approved"], 4.99);
    assert_eq!(stats["consumption"]["sent"], 1);

    let page = lifecycle::refund_requests_page(&client, "proj_life", None, 10)
        .await
        .expect("refund requests");
    assert_eq!(
        page.iter()
            .map(|request| request.id.as_str())
            .collect::<Vec<_>>(),
        ["rfq_life_sb", "rfq_life_3", "rfq_life_2", "rfq_life_1"],
        "newest first; the page does not filter the environment"
    );
    assert_eq!(page[3].outcome, "approved");
    assert_eq!(page[3].policy_name.as_deref(), Some("iOS within 7 days"));
    assert!(page[0].is_sandbox);
}

/// Payment Recovery: the schedule save (interval arithmetic), the due cases, the guarded claim and
/// the window close (`make_interval` + JSON settings on SQLite).
#[tokio::test]
async fn recovery_cases_schedule_claim_and_close() {
    let client = database(LIFECYCLE_SEED).await;

    let (settings, name) = lifecycle::recovery_project(&client, "proj_life")
        .await
        .expect("recovery project");
    assert!(settings.is_none());
    assert_eq!(name, "Lifecycle");

    // `detected_at + make_interval(days => 3)` on SQLite is `strftime(..., '+3 days')`.
    lifecycle::save_recovery_settings(
        &client,
        "proj_life",
        &json!({ "enabled": true, "window_days": 5, "include_sandbox": false }),
        &[3, 7],
    )
    .await
    .expect("save the schedule");
    let cases = lifecycle::list_cases(&client, "proj_life", Some("open"), false, 10, None)
        .await
        .expect("cases");
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].id, "rcv_life_open");
    assert_eq!(
        cases[0].next_step_at,
        Some(at("2026-08-28T00:00:00.000Z")),
        "step 0 of the schedule: detected_at + 3 days"
    );
    assert_eq!(cases[0].original_app_user_id, "ben");

    let due = lifecycle::due_cases(&client, "proj_life", now(), 10)
        .await
        .expect("due cases");
    assert_eq!(due.len(), 1, "the open case is enabled and due");
    assert_eq!(due[0].steps_sent, 0);
    assert_eq!(due[0].email, None);

    // The claim is guarded on `steps_sent`: the same step only wins once.
    let first = lifecycle::claim_case_step(&client, "rcv_life_open", 0, Some(now()), now())
        .await
        .expect("claim step 0");
    assert!(first, "the first claim advances the case");
    let second = lifecycle::claim_case_step(&client, "rcv_life_open", 0, Some(now()), now())
        .await
        .expect("claim step 0 again");
    assert!(!second, "steps_sent is already 1");
    assert_eq!(
        lifecycle::list_cases(&client, "proj_life", Some("open"), false, 10, None)
            .await
            .expect("case after claim")[0]
            .steps_sent,
        1
    );

    lifecycle::record_recovery_message(
        &client,
        "rcm_life_2",
        "rcv_life_open",
        "proj_life",
        1,
        "ben@example.com",
        now(),
        None,
    )
    .await
    .expect("record the message");
    lifecycle::finish_case_send(
        &client,
        &lifecycle::CaseSent {
            case_id: "rcv_life_open",
            email: "ben@example.com",
            ok: true,
            first_sent_at: Some(now()),
            now: now(),
        },
    )
    .await
    .expect("finish the send");
    let sent = lifecycle::list_cases(&client, "proj_life", Some("open"), false, 10, None)
        .await
        .expect("case after the send")[0]
        .clone();
    assert_eq!(sent.email.as_deref(), Some("ben@example.com"));
    assert_eq!(sent.last_sent_at, Some(now()));

    let stats = lifecycle::recovery_stats(&client, "proj_life", 30, false, now())
        .await
        .expect("recovery stats");
    assert_eq!(stats["at_risk"]["count"], 1);
    assert_eq!(stats["at_risk"]["revenue_in_usd"], 4.99);
    assert_eq!(stats["recovered"]["count"], 1);
    assert_eq!(stats["recovered"]["revenue_in_usd"], 4.99);
    assert_eq!(
        stats["opened"], 1,
        "the recovered case opened before the window"
    );

    // window_days = 5 and detected_at = 2026-08-25, so the case is past its window at NOW.
    let closed = lifecycle::close_expired_cases(&client, "proj_life", now())
        .await
        .expect("close expired");
    assert_eq!(closed, 1);
    let gone = lifecycle::list_cases(&client, "proj_life", Some("lost"), false, 10, None)
        .await
        .expect("lost cases");
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].id, "rcv_life_open");
    assert_eq!(gone[0].lost_reason.as_deref(), Some("window_passed"));
    assert_eq!(gone[0].resolved_at, Some(now()));
    assert_eq!(
        lifecycle::close_expired_cases(&client, "proj_life", now())
            .await
            .expect("nothing left to close"),
        0
    );
}

/// Win-back: sends, the campaign statistics (the lateral join as correlated subqueries) and the
/// reactivation window (`sent_at + 30 days`).
#[tokio::test]
async fn winback_sends_and_campaign_stats() {
    let client = database(LIFECYCLE_SEED).await;

    let campaigns = lifecycle::winback_campaigns(&client, "proj_life")
        .await
        .expect("campaigns");
    assert_eq!(campaigns.len(), 1);
    assert_eq!(campaigns[0].id, "wbc_life");
    assert_eq!(campaigns[0].audience["churned_min_days"], 3);

    // The seeded send has not been followed by a purchase: no reactivation, no revenue.
    let stats = lifecycle::campaign_stats(&client, &["wbc_life".to_owned()])
        .await
        .expect("campaign stats");
    let stats = stats.get("wbc_life").expect("the campaign");
    assert_eq!(stats.sent, 1);
    assert_eq!(stats.failed, 0);
    assert_eq!(stats.reactivated, 0);
    assert_eq!(stats.reactivated_revenue_cents, 0);

    // A purchase within 30 days of the send attributes the revenue to the campaign.
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
             store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, revenue_usd) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &"txn_wbs_1",
                &"proj_life",
                &"cus_life_cara",
                &"app_life_ios",
                &"app_store",
                &"txn_wbs_1",
                &"life_pro_monthly",
                &"renewal",
                &false,
                &at("2026-08-11T00:00:00.000Z"),
                &4.99f64,
            ],
        )
        .await
        .expect("a purchase after the send");
    let stats = lifecycle::campaign_stats(&client, &["wbc_life".to_owned()])
        .await
        .expect("campaign stats after the purchase");
    let stats = stats.get("wbc_life").expect("the campaign");
    assert_eq!(stats.sent, 1);
    assert_eq!(stats.reactivated, 1);
    assert_eq!(stats.reactivated_revenue_cents, 499);

    // One send per id: the second insert changes nothing.
    let send = lifecycle::NewSend {
        id: "wbs_life_new",
        campaign_id: "wbc_life",
        project_id: "proj_life",
        customer_id: "cus_life_ana",
        email: "ana@example.com",
        token: "newsendtoken12345",
        offer_url: "https://apps.apple.com/account/subscriptions",
        sent_at: now(),
    };
    assert!(
        lifecycle::insert_send(&client, &send)
            .await
            .expect("first send")
    );
    assert!(
        !lifecycle::insert_send(&client, &send)
            .await
            .expect("second send")
    );
    let recent = lifecycle::recent_sends(&client, "wbc_life")
        .await
        .expect("recent sends");
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].id, "wbs_life_new", "newest first");
}

/// Ads: the guarded reward claim, the AdMob ad-unit batch, the `to_char`/`->>` overview queries and
/// the two parallel arrays of the Apple Search Ads name resync.
#[tokio::test]
async fn ads_reward_claim_units_and_reports() {
    const SEED: &str = "
insert into projects (id, name) values ('proj_ads', 'Ads');
insert into apps (id, project_id, name, type, public_key) values
  ('app_ads', 'proj_ads', 'Ads', 'app_store', 'appl_ads');
insert into customers (id, project_id, original_app_user_id, first_seen) values
  ('cus_ads', 'proj_ads', 'player1', '2026-08-15T00:00:00.000Z');
insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_ads', '$appleAdsCampaignId', 'cmp_1', 1755000000000);
insert into customer_attribution (customer_id, project_id, media_source, campaign_id, campaign,
  ad_group_id, ad_group) values
  ('cus_ads', 'proj_ads', 'Apple Search Ads', 'cmp_1', 'Old campaign', 'grp_1', 'Old group');
insert into sdk_events (project_id, id, app_id, customer_id, app_user_id, type, occurred_at,
  payload) values
  ('proj_ads', 'ev_ads_1', 'app_ads', 'cus_ads', 'player1', 'rc_ads_ad_revenue',
   '2026-08-15T10:00:00.000Z',
   '{\"currency\":\"USD\",\"network_name\":\"admob\",\"ad_format\":\"rewarded\",\"placement\":\"level\",\"ad_unit_id\":\"unit_a\",\"mediator_name\":\"admob\",\"revenue_micros\":\"1500000\"}');
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, kind, is_sandbox, purchased_at, revenue_usd) values
  ('txn_ads_1', 'proj_ads', 'cus_ads', 'app_ads', 'app_store', 'st_ads_1', 'ads_pro',
   'purchase', 0, '2026-08-15T11:00:00.000Z', 2.5);
";
    let client = database(SEED).await;

    // The reward ledger claims one row per network transaction, guarded by `on conflict do nothing`.
    let claim = |id: &str| ads::VerificationClaim {
        id: id.to_owned(),
        project_id: "proj_ads".to_owned(),
        app_id: Some("app_ads".to_owned()),
        customer_id: Some("cus_ads".to_owned()),
        app_user_id: "player1".to_owned(),
        client_transaction_id: "client_tx_1".to_owned(),
        network: "admob".to_owned(),
        network_transaction_id: "network_tx_1".to_owned(),
        ad_unit_id: Some("unit_a".to_owned()),
        impression_id: None,
        reward_item: Some("coins".to_owned()),
        reward_amount: Some(50),
        status: "granting".to_owned(),
        failure_reason: None,
        is_sandbox: false,
        occurred_at: at("2026-08-15T10:00:00.000Z"),
        created_at: now(),
    };
    let first = ads::claim_verification(&client, &claim("adrw_1"))
        .await
        .expect("first claim")
        .expect("the first claim wins");
    assert_eq!(first.id, "adrw_1");
    assert_eq!(first.status, "granting");
    assert_eq!(first.reward_amount, Some(50));
    assert!(first.rewards.is_array());
    assert!(
        ads::claim_verification(&client, &claim("adrw_2"))
            .await
            .expect("second claim")
            .is_none(),
        "the network transaction is already claimed"
    );
    assert_eq!(
        ads::verification_by_network_tx(&client, "admob", "network_tx_1")
            .await
            .expect("by network")
            .expect("the row")
            .id,
        "adrw_1"
    );
    assert_eq!(
        ads::verification_by_client_tx(&client, "proj_ads", "client_tx_1")
            .await
            .expect("by client")
            .expect("the row")
            .id,
        "adrw_1"
    );
    assert_eq!(
        ads::verification_page(&client, "proj_ads", Some("granting"), None, None, 10)
            .await
            .expect("page")
            .len(),
        1
    );

    // The ad units are replaced in one batch: two upserts, then the delete of what the account no
    // longer lists (`not (ad_unit_id = any($2))`).
    let unit = |id: &str, name: &str| ads::AdUnitWrite {
        ad_unit_id: id.to_owned(),
        display_name: name.to_owned(),
        format: Some("rewarded".to_owned()),
        account_id: Some("pub_1".to_owned()),
        network_app_id: Some("app_1".to_owned()),
    };
    ads::replace_admob_ad_units(
        &mut client.clone(),
        "proj_ads",
        &[unit("unit_a", "First"), unit("unit_b", "Second")],
        now(),
    )
    .await
    .expect("replace ad units");
    assert_eq!(
        ads::admob_ad_units(&client, "proj_ads")
            .await
            .expect("ad units")
            .len(),
        2
    );
    ads::replace_admob_ad_units(
        &mut client.clone(),
        "proj_ads",
        &[unit("unit_b", "Renamed")],
        now(),
    )
    .await
    .expect("replace ad units again");
    let units = ads::admob_ad_units(&client, "proj_ads")
        .await
        .expect("ad units after the delete");
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].ad_unit_id, "unit_b");
    assert_eq!(units[0].display_name, "Renamed");

    // The overview: `strftime` day bucket and `json_extract` payload fields.
    let groups = ads::event_groups(
        &client,
        "proj_ads",
        false,
        None,
        at("2026-08-01T00:00:00.000Z"),
        at("2026-09-01T00:00:00.000Z"),
    )
    .await
    .expect("event groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].day, "2026-08-15");
    assert_eq!(groups[0].kind, "rc_ads_ad_revenue");
    assert_eq!(groups[0].currency.as_deref(), Some("USD"));
    assert_eq!(groups[0].network.as_deref(), Some("admob"));
    assert_eq!(groups[0].format.as_deref(), Some("rewarded"));
    assert_eq!(groups[0].ad_unit_id.as_deref(), Some("unit_a"));
    assert_eq!(groups[0].mediator.as_deref(), Some("admob"));
    assert_eq!(groups[0].count, 1);
    assert_eq!(groups[0].micros, 1_500_000.0);

    let revenue = ads::subscription_revenue_by_day(
        &client,
        "proj_ads",
        false,
        None,
        at("2026-08-01T00:00:00.000Z"),
        at("2026-09-01T00:00:00.000Z"),
    )
    .await
    .expect("revenue by day");
    assert_eq!(revenue, vec![("2026-08-15".to_owned(), 2.5)]);

    let report = ads::apple_ads_report(
        &client,
        "proj_ads",
        at("2026-08-01T00:00:00.000Z"),
        at("2026-09-01T00:00:00.000Z"),
    )
    .await
    .expect("apple ads report");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].campaign_id, "cmp_1");
    assert_eq!(report[0].customers, 1);
    assert_eq!(report[0].paying_customers, 1);
    assert_eq!(report[0].revenue, 2.5);

    // The two parallel arrays (`ids`, `names`) pair by array index.
    ads::resync_attribution_names(
        &client,
        "proj_ads",
        &[("cmp_1".to_owned(), "New campaign".to_owned())],
        &[("grp_1".to_owned(), "New group".to_owned())],
        now(),
    )
    .await
    .expect("resync names");
    let row = client
        .query_one(
            "select campaign, ad_group, updated_at from customer_attribution \
             where customer_id = $1",
            &[&"cus_ads"],
        )
        .await
        .expect("attribution row");
    assert_eq!(row.get::<_, String>("campaign"), "New campaign");
    assert_eq!(row.get::<_, String>("ad_group"), "New group");
    assert_eq!(row.get::<_, DateTime<Utc>>("updated_at"), now());
}

/// Billing: the monthly meter (idempotent upsert), the gate claim, `markLive` (the lateral join) and
/// `holdAndRelease` (the paused-owner subquery).
#[tokio::test]
async fn billing_meter_gate_and_holds() {
    const SEED: &str = "
insert into users (id, email) values
  ('usr_bill', 'bill@example.com'),
  ('usr_live', 'live@example.com'),
  ('usr_held', 'held@example.com');
insert into projects (id, name, owner_user_id) values
  ('proj_bill', 'Bill', 'usr_bill'),
  ('proj_live', 'Live', 'usr_live'),
  ('proj_held', 'Held', 'usr_held');
insert into customers (id, project_id, original_app_user_id) values
  ('cus_bill', 'proj_bill', 'biller'),
  ('cus_live', 'proj_live', 'liver');
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, kind, is_sandbox, purchased_at, revenue_usd, created_at) values
  ('txn_bill_1', 'proj_bill', 'cus_bill', null, 'app_store', 'st_bill_1', 'pro_monthly',
   'purchase', 0, '2026-08-10T00:00:00.000Z', 12.34, '2026-08-10T00:00:00.000Z'),
  ('txn_live_1', 'proj_live', 'cus_live', null, 'app_store', 'st_live_1', 'pro_monthly',
   'purchase', 0, '2026-08-10T00:00:00.000Z', 5, '2026-08-10T00:00:00.000Z');
insert into billing_accounts (user_id, plan, live_at, grace_ends_at, created_at, updated_at) values
  ('usr_held', 'none', '2026-07-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z',
   '2026-07-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z');
insert into webhooks (id, project_id, name, url, signing_secret) values
  ('wh_held', 'proj_held', 'Hook', 'https://example.com/hook', 'whsec');
insert into events (id, project_id, type, environment, payload, event_timestamp_ms, created_at)
  values ('ev_held', 'proj_held', 'INITIAL_PURCHASE', 'production', '{}', 1755000000000,
          '2026-08-20T00:00:00.000Z'),
         ('ev_expired', 'proj_held', 'INITIAL_PURCHASE', 'production', '{}', 1751328000000,
          '2026-07-01T00:00:00.000Z');
insert into webhook_deliveries (id, webhook_id, event_id, status, created_at, next_attempt_at)
  values
  ('whd_held', 'wh_held', 'ev_held', 'pending', '2026-08-20T00:00:00.000Z',
   '2026-08-20T00:00:00.000Z'),
  ('whd_expired', 'wh_held', 'ev_expired', 'held', '2026-07-01T00:00:00.000Z',
   '2026-07-01T00:00:00.000Z');
";
    let client = database(SEED).await;

    // The meter upserts one row per project and month, so running it twice changes nothing.
    let written = billing::meter_month(
        &client,
        "2026-08",
        at("2026-08-01T00:00:00.000Z"),
        at("2026-09-01T00:00:00.000Z"),
        now(),
    )
    .await
    .expect("meter the month");
    assert_eq!(written, 2, "one row per project with a production purchase");
    let usage = |project: &'static str| {
        let client = client.clone();
        async move {
            billing::account_usage(&client, "usr_bill", "2026-08")
                .await
                .expect("usage")
                .into_iter()
                .find(|row| row.project_id == project)
                .expect("the project's usage")
        }
    };
    let first = usage("proj_bill").await;
    assert_eq!(first.tracked_revenue_usd, 12.34);
    assert_eq!(first.transactions, 1);
    let again = billing::meter_month(
        &client,
        "2026-08",
        at("2026-08-01T00:00:00.000Z"),
        at("2026-09-01T00:00:00.000Z"),
        now(),
    )
    .await
    .expect("meter again");
    assert_eq!(again, 2);
    let second = usage("proj_bill").await;
    assert_eq!(second.tracked_revenue_usd, 12.34);
    assert_eq!(second.transactions, 1);
    let rows: i64 = client
        .query_one("select count(*) as n from billing_usage", &[])
        .await
        .expect("count")
        .get("n");
    assert_eq!(rows, 2, "the upsert key is (project_id, month)");

    // The gate claim is one row: the first call wins, every later one loses.
    assert!(
        billing::claim(&client, "system", "gate:2026-09-01T12", now())
            .await
            .expect("first claim")
    );
    assert!(
        !billing::claim(&client, "system", "gate:2026-09-01T12", now())
            .await
            .expect("second claim")
    );
    assert!(
        billing::notice_sent(&client, "system", "gate:2026-09-01T12")
            .await
            .expect("notice sent")
    );

    // The meter report is the same upsert shape, keyed by (user_id, month).
    billing::save_meter_report(&client, "usr_bill", "2026-08", 100, "sub_1", now())
        .await
        .expect("first report");
    billing::save_meter_report(&client, "usr_bill", "2026-08", 250, "sub_1", now())
        .await
        .expect("second report");
    let report = client
        .query_one(
            "select cents from billing_meter_reports where user_id = $1 and month = $2",
            &[&"usr_bill", &"2026-08"],
        )
        .await
        .expect("one report");
    assert_eq!(report.get::<_, i32>("cents"), 250);

    // `markLive`: the owner's first sale is before the gate shipped, so the existing grace applies.
    let marked = billing::mark_live(&client, now(), at("2026-06-01T00:00:00.000Z"), 7, 30)
        .await
        .expect("mark live");
    assert_eq!(
        marked,
        vec!["usr_bill".to_owned(), "usr_live".to_owned()],
        "both owners have a live sale and no billing account"
    );
    let live = client
        .query_one(
            "select live_at, grace_ends_at from billing_accounts where user_id = $1",
            &[&"usr_live"],
        )
        .await
        .expect("the live account");
    assert_eq!(live.get::<_, DateTime<Utc>>("live_at"), now());
    assert_eq!(
        live.get::<_, DateTime<Utc>>("grace_ends_at"),
        at("2026-09-08T12:00:00.000Z"),
        "a first sale before the gate keeps the 30-day grace"
    );
    assert!(
        billing::mark_live(&client, now(), at("2026-06-01T00:00:00.000Z"), 7, 30)
            .await
            .expect("mark live again")
            .is_empty(),
        "an account that is live is not marked twice"
    );

    // Hold: the project owner has no plan and is past their grace.
    let held = billing::hold_and_release(&client, now(), 30, false)
        .await
        .expect("hold");
    assert_eq!(held.held, 1);
    assert_eq!(held.released, 0);
    assert_eq!(held.expired, 0);
    let delivery = |id: &'static str| {
        let client = client.clone();
        async move {
            client
                .query_one(
                    "select status, last_error, next_attempt_at from webhook_deliveries \
                     where id = $1",
                    &[&id],
                )
                .await
                .expect("delivery")
        }
    };
    assert_eq!(
        delivery("whd_held").await.get::<_, String>("status"),
        "held"
    );
    assert!(
        delivery("whd_held")
            .await
            .get::<_, Option<String>>("last_error")
            .is_some_and(|error| error.starts_with("Held:"))
    );

    // Release: a plan ends the pause; the held delivery goes back to pending, and a held delivery
    // older than the hold window is failed.
    client
        .execute(
            "update billing_accounts set plan = 'pro' where user_id = $1",
            &[&"usr_held"],
        )
        .await
        .expect("upgrade");
    let released = billing::hold_and_release(&client, now(), 30, true)
        .await
        .expect("release");
    assert_eq!(released.expired, 1, "whd_expired is older than 30 days");
    assert_eq!(released.released, 1);
    assert_eq!(released.held, 0);
    let pending = delivery("whd_held").await;
    assert_eq!(pending.get::<_, String>("status"), "pending");
    assert_eq!(pending.get::<_, Option<String>>("last_error"), None);
    assert_eq!(
        pending.get::<_, DateTime<Utc>>("next_attempt_at"),
        at("2026-08-20T00:00:00.000Z"),
        "the retry reuses the delivery's created_at"
    );
    assert_eq!(
        delivery("whd_expired").await.get::<_, String>("status"),
        "failed"
    );
}

/// Web checkout: a plain session insert and the capped discount, which checks and inserts in one
/// statement (no `for update`, no transaction).
#[tokio::test]
async fn web_checkout_sessions_and_the_capped_discount() {
    let client = database(WEB_CHECKOUT_SEED).await;

    let checkout = web_checkout::NewWebCheckout {
        id: "wco_plain",
        project_id: "proj_checkout",
        app_id: "app_web",
        source_type: "purchase_link",
        source_id: Some("plink_spring"),
        offering_id: "ofr_web",
        package_id: "pkg_monthly",
        product_id: "prod_monthly",
        app_user_id: "buyer_1",
        anonymous: false,
        email: Some("buyer@example.com"),
        discount_id: None,
        discount_code: None,
        funnel_session_id: None,
        attributes: &json!({ "utm_source": "test" }),
        created_at: now(),
    };
    let plain = web_checkout::insert_web_checkout(&client, &checkout)
        .await
        .expect("insert a checkout");
    assert_eq!(plain.id, "wco_plain");
    assert_eq!(plain.status, "created");
    assert_eq!(plain.attributes["utm_source"], "test");
    assert_eq!(plain.app_user_id, "buyer_1");
    assert_eq!(plain.discount_id, None);

    // `disc_cap` allows one redemption.
    let capped = |id: &'static str| {
        let mut checkout = checkout.clone();
        checkout.id = id;
        checkout.discount_id = Some("disc_cap");
        checkout.discount_code = Some("LAST");
        async move { checkout }
    };
    let first = web_checkout::insert_web_checkout_capped(
        &mut client.clone(),
        &capped("wco_cap_1").await,
        "disc_cap",
        1,
        at("2026-08-01T00:00:00.000Z"),
    )
    .await
    .expect("first capped checkout");
    assert_eq!(first.expect("the first use is allowed").id, "wco_cap_1");
    let second = web_checkout::insert_web_checkout_capped(
        &mut client.clone(),
        &capped("wco_cap_2").await,
        "disc_cap",
        1,
        at("2026-08-01T00:00:00.000Z"),
    )
    .await
    .expect("second capped checkout");
    assert!(
        second.is_none(),
        "the held checkout already takes the last use"
    );
    assert_eq!(
        web_checkout::pending_uses(&client, "disc_cap", at("2026-08-01T00:00:00.000Z"))
            .await
            .expect("pending uses"),
        1
    );

    // A discount with room inserts normally, and the counted use comes from `times_redeemed`.
    let mut roomy = checkout.clone();
    roomy.id = "wco_half_1";
    roomy.discount_id = Some("disc_half");
    roomy.discount_code = Some("SAVE50");
    let allowed = web_checkout::insert_web_checkout_capped(
        &mut client.clone(),
        &roomy,
        "disc_half",
        5,
        at("2026-08-01T00:00:00.000Z"),
    )
    .await
    .expect("half-off checkout");
    assert!(allowed.is_some());
    client
        .execute(
            "update discounts set times_redeemed = 5 where id = $1",
            &[&"disc_half"],
        )
        .await
        .expect("use up the discount");
    let mut exhausted = checkout.clone();
    exhausted.id = "wco_half_2";
    exhausted.discount_id = Some("disc_half");
    exhausted.discount_code = Some("SAVE50");
    assert!(
        web_checkout::insert_web_checkout_capped(
            &mut client.clone(),
            &exhausted,
            "disc_half",
            5,
            at("2026-08-01T00:00:00.000Z"),
        )
        .await
        .expect("exhausted discount")
        .is_none(),
        "times_redeemed reached max_redemptions"
    );

    // A replaced token is still known: Postgres tests `previous_token_hashes @> $2::jsonb`, SQLite
    // walks the JSON array. And the redemption claim is guarded on `redeemed_at is null`.
    client
        .execute(
            "insert into web_checkouts (id, project_id, app_id, source_type, app_user_id, status, \
             redemption_token_hash, previous_token_hashes, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &"wco_rotated",
                &"proj_checkout",
                &"app_web",
                &"purchase_link",
                &"buyer_2",
                &"created",
                &"new_hash",
                &json!(["old_hash"]),
                &now(),
            ],
        )
        .await
        .expect("a rotated token");
    assert_eq!(
        web_checkout::web_checkout_by_token_hash(&client, "proj_checkout", "new_hash")
            .await
            .expect("by current hash")
            .expect("the row")
            .id,
        "wco_rotated"
    );
    assert_eq!(
        web_checkout::web_checkout_by_previous_token_hash(&client, "proj_checkout", "old_hash")
            .await
            .expect("by replaced hash")
            .expect("the row")
            .id,
        "wco_rotated"
    );
    assert_eq!(
        web_checkout::web_checkout_by_any_token_hash(&client, "old_hash")
            .await
            .expect("by any replaced hash")
            .expect("the row")
            .id,
        "wco_rotated"
    );
    assert!(
        web_checkout::web_checkout_by_previous_token_hash(&client, "proj_checkout", "other_hash")
            .await
            .expect("an unknown hash")
            .is_none()
    );

    let claimed = web_checkout::claim_redemption(&client, "wco_rotated", "buyer_2", now())
        .await
        .expect("claim");
    assert!(claimed.is_some());
    assert!(
        web_checkout::claim_redemption(&client, "wco_rotated", "buyer_3", now())
            .await
            .expect("claim again")
            .is_none(),
        "exactly one redeem wins"
    );
}

/// Paywalls and funnels: the writes, the snapshot list, the offering packages and the funnel
/// analytics day bucket (`to_char` → `strftime`), plus the discount codes insert (two arrays).
#[tokio::test]
async fn paywall_and_funnel_writes() {
    let client = database(WEB_CHECKOUT_SEED).await;

    let draft = json!({ "components": [{ "type": "text", "id": "t1" }] });
    let inserted = paywalls::insert(
        &client,
        &NewPaywall {
            id: "pw_test",
            project_id: "proj_checkout",
            name: Some("Test paywall"),
            offering_id: Some("ofr_web"),
            automatically_scale_font_size: true,
            revision: 1,
            draft: Some(&draft),
            published: None,
            published_at: None,
            created_at: now(),
        },
    )
    .await
    .expect("insert a paywall");
    assert_eq!(inserted.id, "pw_test");
    assert_eq!(inserted.revision, 1);
    assert_eq!(inserted.draft, Some(draft.clone()));
    assert!(inserted.published.is_none());

    let published = json!({ "components": [{ "type": "text", "id": "t1", "text": "Hi" }] });
    let saved = paywalls::save(
        &client,
        "pw_test",
        &PaywallWrite {
            name: Some("Test paywall"),
            offering_id: Some("ofr_web"),
            automatically_scale_font_size: false,
            revision: 2,
            draft: Some(&draft),
            published: Some(&published),
            template: None,
            published_at: Some(now()),
        },
    )
    .await
    .expect("save the paywall")
    .expect("the row");
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.published, Some(published.clone()));
    assert_eq!(saved.published_at, Some(now()));
    assert!(!saved.automatically_scale_font_size);

    paywalls::insert_version(
        &client,
        "pwv_test",
        "pw_test",
        "Before the copy change",
        1,
        &draft,
        now(),
    )
    .await
    .expect("insert a version");
    let versions = paywalls::list_versions(&client, "pw_test")
        .await
        .expect("versions");
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].name, "Before the copy change");
    assert_eq!(versions[0].content, draft);
    assert_eq!(
        paywalls::offering(&client, "proj_checkout", "ofr_web")
            .await
            .expect("offering")
            .expect("the offering")
            .display_name,
        "Go Pro on the web"
    );
    assert_eq!(
        paywalls::package_count(&client, "ofr_web")
            .await
            .expect("package count"),
        3
    );
    assert_eq!(
        paywalls::package_keys(&client, "ofr_web")
            .await
            .expect("package keys"),
        vec!["$rc_monthly", "$rc_annual", "$rc_lifetime"]
    );

    // Funnels: insert, update, publish (draft becomes published) and unpublish.
    let funnel_draft = json!({ "steps": [{ "id": "s1", "type": "question" }] });
    let funnel = web::insert_funnel(
        &client,
        &NewFunnel {
            id: "fnl_test",
            project_id: "proj_checkout",
            app_id: Some("app_web"),
            name: "Test funnel",
            slug: "test-funnel",
            draft: &funnel_draft,
            created_at: now(),
        },
    )
    .await
    .expect("insert a funnel");
    assert_eq!(funnel.id, "fnl_test");
    assert_eq!(funnel.draft, funnel_draft);
    assert!(funnel.published.is_none());

    let edited = json!({ "steps": [{ "id": "s1", "type": "question", "title": "Hi" }] });
    let updated = web::update_funnel(
        &client,
        "fnl_test",
        Some("app_web"),
        "Renamed funnel",
        "renamed-funnel",
        &edited,
        now(),
    )
    .await
    .expect("update the funnel");
    assert_eq!(updated.name, "Renamed funnel");
    assert_eq!(updated.slug, "renamed-funnel");
    assert_eq!(updated.draft, edited);

    let published_funnel = web::publish_funnel(&client, "fnl_test", "app_web", now())
        .await
        .expect("publish");
    assert_eq!(published_funnel.published, Some(edited.clone()));
    assert_eq!(published_funnel.published_at, Some(now()));
    let unpublished = web::unpublish_funnel(&client, "fnl_test", now())
        .await
        .expect("unpublish");
    assert!(unpublished.published.is_none());
    assert_eq!(unpublished.draft, edited, "the draft survives unpublishing");

    // Analytics: the day bucket is the UTC date of the ISO timestamp.
    for (id, kind, session) in [
        ("fev_1", "funnel_viewed", "sess_1"),
        ("fev_2", "funnel_viewed", "sess_2"),
        ("fev_3", "purchase", "sess_2"),
    ] {
        client
            .execute(
                "insert into funnel_events (id, project_id, funnel_id, session_id, type, step_id, \
                 properties, revenue_usd, created_at) values ($1, $2, $3, $4, $5, $6, '{}', $7, $8)",
                &[
                    &id,
                    &"proj_checkout",
                    &"fnl_test",
                    &session,
                    &kind,
                    &"s1",
                    &(if kind == "purchase" { 9.99f64 } else { 0.0 }),
                    &at("2026-08-31T23:30:00.000Z"),
                ],
            )
            .await
            .expect("insert a funnel event");
    }
    let daily = web::funnel_daily(&client, "fnl_test", at("2026-08-01T00:00:00.000Z"))
        .await
        .expect("funnel daily");
    assert_eq!(daily.len(), 2);
    assert!(
        daily.iter().all(|row| row.day == "2026-08-31"),
        "both days are the UTC date: {daily:?}"
    );
    let purchase = daily
        .iter()
        .find(|row| row.event_type == "purchase")
        .expect("the purchase row");
    assert_eq!(purchase.sessions, 1);
    let groups = web::funnel_event_groups(&client, "fnl_test", at("2026-08-01T00:00:00.000Z"))
        .await
        .expect("funnel groups");
    let purchase = groups
        .iter()
        .find(|row| row.event_type == "purchase")
        .expect("the purchase group");
    assert_eq!(purchase.sessions, 1);
    assert_eq!(purchase.total, 1);
    assert_eq!(purchase.revenue, 9.99);

    // Discount codes: two parallel arrays paired by index, returned in the order given.
    let codes = vec![
        ("ALPHA".to_owned(), "ALPHA".to_owned()),
        ("BETA".to_owned(), "beta".to_owned()),
        ("GAMMA".to_owned(), "GAMMA".to_owned()),
    ];
    let inserted = web::insert_discount_codes(&client, "proj_checkout", "disc_half", &codes, now())
        .await
        .expect("insert codes");
    assert_eq!(
        inserted
            .iter()
            .map(|code| (code.code_key.as_str(), code.code.as_str()))
            .collect::<Vec<_>>(),
        vec![("ALPHA", "ALPHA"), ("BETA", "beta"), ("GAMMA", "GAMMA")]
    );
    assert_eq!(inserted[0].times_redeemed, 0);
    assert_eq!(
        web::discount_codes_for(&client, "disc_half")
            .await
            .expect("codes")
            .len(),
        4,
        "three new codes plus the seeded SPRING"
    );
    web::delete_discount_codes(&client, "proj_checkout", &["ALPHA".to_owned()])
        .await
        .expect("delete one code");
    assert_eq!(
        web::discount_codes_for(&client, "disc_half")
            .await
            .expect("codes after delete")
            .len(),
        3
    );
}
