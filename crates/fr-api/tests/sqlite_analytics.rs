//! The analytics module on SQLite: metrics, charts, attribution, audiences, targeting, experiments
//! and benchmarks, against an in-memory database created from the generated schema.
//!
//! The seed is deliberately small and fixed at `2026-09-10T12:00:00Z`: three customers across two
//! countries and three days of purchases, one trial and one refunded subscription, one media source,
//! one US audience and one targeting rule, one running experiment with one enrollment, and two
//! projects sharing benchmarks. Every assertion is on the rows the ported SQL returns, so a
//! statement that stops being valid SQLite fails here rather than in production.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use fr_charts::catalog::chart_def;
use fr_charts::compute::{ChartOutput, ChartRequest};
use fr_charts::run::{RunOptions, run_chart};
use fr_charts::time::{Resolution, mrr_factor};
use fr_db::charts::{ChartLoadOptions, chart_sources};
use fr_db::{Client, Executor};
use serde_json::json;

const PROJECT: &str = "proj_a";
const OTHER_PROJECT: &str = "proj_b";

const SEED: &str = r#"
insert into projects (id, name, created_at, benchmarks_share, benchmarks_category)
values ('proj_a', 'Alpha', '2026-01-01T00:00:00.000Z', 1, 'utilities'),
       ('proj_b', 'Beta',  '2026-01-01T00:00:00.000Z', 1, 'utilities');

insert into apps (id, project_id, name, type, public_key, credentials)
values ('app_a', 'proj_a', 'Alpha iOS', 'app_store', 'pk_a', '{}'),
       ('app_b', 'proj_b', 'Beta iOS', 'app_store', 'pk_b', '{}');

insert into offerings (id, project_id, lookup_key, display_name, is_current, state)
values ('ofr_a', 'proj_a', 'default', 'Default', 1, 'active'),
       ('ofr_b', 'proj_a', 'us', 'US', 0, 'active');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state)
values ('prod_a', 'proj_a', 'app_a', 'com.alpha.monthly', 'subscription', 'Monthly', 'P1M', 'active'),
       ('prod_b', 'proj_b', 'app_b', 'com.beta.monthly', 'subscription', 'Monthly', 'P1M', 'active');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country, last_seen_platform)
values ('cus_1', 'proj_a', 'user-1', '2026-09-01T09:00:00.000Z', '2026-09-10T09:00:00.000Z', 'US', 'iOS'),
       ('cus_2', 'proj_a', 'user-2', '2026-09-02T09:00:00.000Z', '2026-09-09T09:00:00.000Z', 'US', 'iOS'),
       ('cus_3', 'proj_a', 'user-3', '2026-09-08T09:00:00.000Z', '2026-09-10T09:00:00.000Z', 'DE', 'Android');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
  is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, price_amount,
  price_currency, price_usd, refunded_at)
values ('sub_1', 'proj_a', 'cus_1', 'app_a', 'app_store', 'sk1', 'com.alpha.monthly', 0,
        '2026-08-01T10:00:00.000Z', '2026-08-01T10:00:00.000Z', '2026-10-01T10:00:00.000Z', 'normal',
        9.99, 'USD', 9.99, null),
       ('sub_2', 'proj_a', 'cus_2', 'app_a', 'app_store', 'sk2', 'com.alpha.monthly', 0,
        '2026-09-02T10:00:00.000Z', '2026-09-02T10:00:00.000Z', '2026-09-16T10:00:00.000Z', 'trial',
        4.99, 'USD', 4.99, null),
       ('sub_3', 'proj_a', 'cus_3', 'app_a', 'app_store', 'sk3', 'com.alpha.monthly', 0,
        '2026-09-08T10:00:00.000Z', '2026-09-08T10:00:00.000Z', '2026-10-08T10:00:00.000Z', 'normal',
        19.99, 'USD', 19.99, null),
       ('sub_refunded', 'proj_a', 'cus_1', 'app_a', 'app_store', 'sk4', 'com.alpha.monthly', 0,
        '2026-08-15T10:00:00.000Z', '2026-08-15T10:00:00.000Z', '2026-10-15T10:00:00.000Z', 'normal',
        4.99, 'USD', 4.99, '2026-09-05T10:00:00.000Z');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, kind, is_sandbox, purchased_at, expires_at, revenue_usd)
values ('tx_1', 'proj_a', 'cus_1', 'app_a', 'app_store', 'stx1', 'com.alpha.monthly', 'purchase', 0,
        '2026-09-08T10:00:00.000Z', '2026-10-08T10:00:00.000Z', 9.99),
       ('tx_2', 'proj_a', 'cus_2', 'app_a', 'app_store', 'stx2', 'com.alpha.monthly', 'trial', 0,
        '2026-09-08T10:05:00.000Z', '2026-09-16T10:05:00.000Z', 0),
       ('tx_3', 'proj_a', 'cus_3', 'app_a', 'app_store', 'stx3', 'com.alpha.monthly', 'renewal', 0,
        '2026-09-09T11:00:00.000Z', '2026-10-09T11:00:00.000Z', 19.99),
       ('tx_4', 'proj_a', 'cus_1', 'app_a', 'app_store', 'stx4', 'com.alpha.monthly', 'purchase', 0,
        '2026-09-04T09:00:00.000Z', '2026-10-04T09:00:00.000Z', 4.99),
       ('tx_5', 'proj_a', 'cus_3', 'app_a', 'app_store', 'stx5', 'com.alpha.monthly', 'refund', 0,
        '2026-09-09T12:00:00.000Z', null, -4.99),
       ('tx_sandbox', 'proj_a', 'cus_1', 'app_a', 'app_store', 'stx6', 'com.alpha.monthly', 'purchase', 1,
        '2026-09-09T13:00:00.000Z', null, 99.0);

insert into customer_attribution (customer_id, project_id, media_source, campaign, ad_group)
values ('cus_1', 'proj_a', 'facebook', 'launch', 'us');

insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms)
values ('evt_1', 'proj_a', 'cus_1', 'BILLING_ISSUE', 'production', 'app_a',
        '{"event":{"store":"APP_STORE","product_id":"com.alpha.monthly"}}', 1788264000000);

insert into sdk_events (project_id, id, app_id, customer_id, app_user_id, type, is_sandbox, occurred_at, payload)
values ('proj_a', 'sdk_1', 'app_a', 'cus_1', 'user-1', 'paywall_impression', 0,
        '2026-09-05T10:00:00.000Z', '{"paywall_id":"pw_1"}');

insert into audiences (id, project_id, name, rules)
values ('aud_us', 'proj_a', 'US customers', '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}');

insert into targeting_rules (id, project_id, name, audience_id, offering_id, placements, position, state)
values ('trg_1', 'proj_a', 'US first', 'aud_us', 'ofr_b', '{"gate":"ofr_a"}', 0, 'active'),
       ('trg_2', 'proj_a', 'Everyone', null, 'ofr_a', '{}', 1, 'active');

insert into experiments (id, project_id, name, status, type, primary_metric, variants,
  track_paywall_views, offering_a, offering_b, enrollment, priority, created_at, started_at)
values ('exp_a', 'proj_a', 'US price test', 'running', 'price_point', 'initial_conversion_rate',
        '[{"id":"a","offering_id":"ofr_a"},{"id":"b","offering_id":"ofr_b"}]', 1, 'ofr_a', 'ofr_b',
        'new_and_existing', 1, '2026-09-05T00:00:00.000Z', '2026-09-05T00:00:00.000Z');

insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at, is_sandbox)
values ('exp_a', 'cus_1', 'a', '2026-09-05T00:00:00.000Z', 0);
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

async fn database() -> Client {
    // D1 mode refuses `BEGIN`, so the whole suite proves the analytics module never starts an
    // interactive transaction on the production backend.
    let client = fr_db::open_sqlite_memory()
        .expect("open the in-memory database")
        .with_d1_mode(true);
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("apply the SQLite schema");
    client
        .batch_execute(SEED)
        .await
        .expect("seed the analytics fixture");
    client
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analytics_rollups_run_on_sqlite() {
    let mut client = database().await;
    let now = ts("2026-09-10T12:00:00Z");
    let now_ms = now.timestamp_millis();

    // ---- Overview totals: active trials/subscriptions, MRR, revenue, customers ----
    let products = fr_db::metrics::products(&client, PROJECT)
        .await
        .expect("products");
    let subscriptions = fr_db::metrics::subscriptions(&client, PROJECT, false)
        .await
        .expect("subscriptions");
    assert_eq!(
        subscriptions.len(),
        4,
        "the sandbox filter still returns four rows"
    );

    let mut active_trials = 0;
    let mut active_subscriptions = 0;
    let mut mrr = 0.0;
    for subscription in &subscriptions {
        if subscription.refunded_at.is_some() || subscription.store == "promotional" {
            continue;
        }
        let ends = subscription
            .grace_period_expires_date
            .filter(|grace| Some(*grace) > subscription.expires_date)
            .or(subscription.expires_date);
        if ends.is_some_and(|end| end <= now) {
            continue;
        }
        if subscription.period_type == "trial" {
            active_trials += 1;
            continue;
        }
        active_subscriptions += 1;
        let usd = subscription
            .price_usd
            .or_else(|| {
                (subscription.price_currency.as_deref() == Some("USD"))
                    .then_some(subscription.price_amount)
                    .flatten()
            })
            .unwrap_or(0.0);
        let duration = products
            .iter()
            .find(|product| product.store_identifier == subscription.product_identifier)
            .and_then(|product| product.duration.as_deref());
        mrr += usd * mrr_factor(duration).unwrap_or(1.0);
    }
    assert_eq!(active_trials, 1);
    assert_eq!(active_subscriptions, 2);
    assert_eq!(round2(mrr), 29.98);

    let since = now - chrono::Duration::days(28);
    let revenue = fr_db::metrics::revenue_rows(&client, PROJECT, false, since, now)
        .await
        .expect("revenue rows");
    assert_eq!(round2(revenue.iter().sum()), 29.98);

    let customers = fr_db::metrics::customers_seen(&client, PROJECT)
        .await
        .expect("customers");
    assert_eq!(customers.len(), 3);
    assert_eq!(
        customers
            .iter()
            .filter(|customer| customer.first_seen >= since && customer.first_seen <= now)
            .count(),
        3
    );
    assert_eq!(
        customers
            .iter()
            .filter(|customer| customer.last_seen >= since && customer.last_seen <= now)
            .count(),
        3
    );

    // ---- Metric history: daily revenue buckets rebuilt from the ledger read ----
    let ledger =
        fr_db::metrics::ledger_rows(&client, PROJECT, false, now, ts("2026-09-01T00:00:00Z"))
            .await
            .expect("ledger rows");
    let mut buckets: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for row in &ledger {
        *buckets
            .entry(row.purchased_at.format("%Y-%m-%d").to_string())
            .or_default() += row.revenue_usd;
    }
    let bucket = |day: &str| round2(*buckets.get(day).unwrap_or(&0.0));
    assert_eq!(bucket("2026-09-04"), 4.99);
    assert_eq!(bucket("2026-09-08"), 9.99);
    assert_eq!(bucket("2026-09-09"), 15.0);

    // ---- One chart definition, computed from the ported loader ----
    let definition = chart_def("revenue").expect("the revenue chart exists");
    let start = ts("2026-09-01T00:00:00Z").timestamp_millis();
    let end = ts("2026-09-10T00:00:00Z").timestamp_millis();
    let input = fr_db::charts::load(
        &client,
        &ChartLoadOptions {
            project_id: PROJECT.to_owned(),
            sandbox: false,
            now,
            currency: "USD".to_owned(),
            as_of: None,
            sources: chart_sources("revenue", Some((start, end))),
        },
    )
    .await
    .expect("load the chart input");
    assert_eq!(input.txs.len(), 5, "sandbox transactions are left out");
    assert!(
        input.txs.iter().all(|txn| txn.id != "tx_sandbox"),
        "the sandbox transaction is not loaded"
    );
    let request = ChartRequest {
        resolution: Resolution::Day,
        range_start: start,
        range_end: end,
        expand: false,
        selectors: HashMap::new(),
        week_start: None,
    };
    let run = run_chart(
        definition,
        input.clone(),
        &request,
        &RunOptions {
            filters: Vec::new(),
            segment: None,
            limit: None,
        },
    );
    let ChartOutput::Series(series) = run.output else {
        panic!("the revenue chart is a series chart");
    };
    let total: f64 = series
        .points
        .iter()
        .filter_map(|point| point.values.first().copied().flatten())
        .sum();
    assert_eq!(round2(total), 29.98);
    assert!(
        series.points.iter().any(|point| {
            point
                .values
                .first()
                .copied()
                .flatten()
                .is_some_and(|value| value > 0.0)
        }),
        "at least one day has revenue"
    );

    // ---- Attribution rows and their media source ----
    let sources = fr_db::attribution::media_sources(&client, PROJECT)
        .await
        .expect("media sources");
    assert_eq!(sources, vec!["facebook".to_owned()]);
    let attributed = input
        .customers
        .iter()
        .find(|customer| customer.id == "cus_1")
        .expect("the attributed customer is loaded");
    assert_eq!(
        attributed
            .attribution
            .as_ref()
            .and_then(|attribution| attribution.get("media_source"))
            .and_then(|source| source.as_deref()),
        Some("facebook")
    );

    // ---- Audience membership, scanned from the customer tables ----
    let audiences = fr_db::audiences::list(&client, PROJECT)
        .await
        .expect("audiences");
    assert_eq!(audiences.len(), 1);
    let rules = fr_db::audiences::parse_rules(&audiences[0].rules).expect("stored rules parse");
    let count = fr_db::customers::count_audience(&client, PROJECT, now, &|context| {
        fr_db::audiences::rules_match(context, &rules, now_ms)
    })
    .await
    .expect("count the audience");
    assert_eq!(count.total_customers, 2, "only the two US customers match");

    let used_by = fr_db::audiences::used_by(&client, "aud_us")
        .await
        .expect("used-by references");
    assert_eq!(
        used_by
            .targeting_rules
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<Vec<_>>(),
        vec!["trg_1"]
    );
    assert!(used_by.experiments.is_empty());

    // ---- Targeting: the US rule wins over the default offering ----
    let scanned = fr_db::customers::scan_page(&client, PROJECT, now, None, 10)
        .await
        .expect("scan customers");
    let customer = scanned
        .iter()
        .find(|customer| customer.customer.id == "cus_1")
        .expect("cus_1 is scanned");
    let resolution = fr_db::targeting::resolve_offerings(
        &client,
        PROJECT,
        &customer.context,
        now,
        Some("ofr_a".to_owned()),
    )
    .await
    .expect("resolve the offering");
    assert_eq!(resolution.current_offering_id.as_deref(), Some("ofr_b"));
    assert_eq!(
        resolution.rule.as_ref().map(|rule| rule.id.as_str()),
        Some("trg_1")
    );
    assert_eq!(
        resolution.placements.get("gate"),
        Some(&json!("ofr_a")),
        "the placement overlay is read from the stored JSON"
    );

    // ---- Targeting reorder: one batch, positions rewritten ----
    fr_db::targeting::reorder(&client, PROJECT, &["trg_2".to_owned(), "trg_1".to_owned()])
        .await
        .expect("reorder targeting rules");
    let ordered = fr_db::targeting::list(&client, PROJECT)
        .await
        .expect("list targeting rules");
    assert_eq!(
        ordered
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<Vec<_>>(),
        vec!["trg_2", "trg_1"]
    );

    // ---- Experiment results: enrollments, paywall views and lifecycle events ----
    let experiment = fr_db::experiments::find(&client, PROJECT, "exp_a")
        .await
        .expect("find the experiment")
        .expect("exp_a exists");
    let results = fr_db::experiments::results_data(&client, &experiment, "production", true)
        .await
        .expect("load the experiment results");
    assert_eq!(results.enrolled_total, 1);
    assert_eq!(results.enrollments[0].variant, "a");
    assert_eq!(
        results.enrollments[0].enrolled_at_ms,
        ts("2026-09-05T00:00:00.000Z").timestamp_millis()
    );
    assert_eq!(results.paywall_views.len(), 1);
    assert_eq!(
        results.paywall_views[0].at,
        ts("2026-09-05T10:00:00.000Z").timestamp_millis()
    );
    assert_eq!(results.lifecycle.len(), 1);
    assert_eq!(results.lifecycle[0].store, "app_store");
    assert_eq!(results.lifecycle[0].product_id, "com.alpha.monthly");

    // ---- Saved charts and annotations: returning, coalesce and JSON columns ----
    let chart = fr_db::chart_extras::insert_saved_chart(
        &client,
        &fr_db::chart_extras::NewSavedChart {
            id: "sc_1",
            project_id: PROJECT,
            name: "Daily revenue",
            chart_name: "revenue",
            view: &json!({"resolution": "day"}),
            created_by: Some("user_1"),
            now,
        },
    )
    .await
    .expect("insert a saved chart");
    assert_eq!(chart.chart_name, "revenue");
    assert_eq!(chart.created_at, now);
    assert_eq!(
        fr_db::chart_extras::count_saved_charts(&client, PROJECT)
            .await
            .expect("count saved charts"),
        1
    );
    let renamed = fr_db::chart_extras::update_saved_chart(
        &client,
        "sc_1",
        Some("Revenue, daily"),
        Some(&json!({"resolution": "week"})),
        now,
    )
    .await
    .expect("update the saved chart");
    assert_eq!(renamed.name, "Revenue, daily");
    assert_eq!(renamed.view, json!({"resolution": "week"}));

    let annotation = fr_db::chart_extras::insert_annotation(
        &client,
        &fr_db::chart_extras::NewAnnotation {
            id: "ann_1",
            project_id: PROJECT,
            start_date: "2026-09-08",
            end_date: "2026-09-09",
            title: "Launch",
            description: Some("App Store feature"),
            created_by: None,
            now,
        },
    )
    .await
    .expect("insert an annotation");
    assert_eq!(annotation.title, "Launch");
    let overlapping = fr_db::chart_extras::annotations_between(
        &client,
        PROJECT,
        Some("2026-09-09"),
        Some("2026-09-09"),
    )
    .await
    .expect("overlapping annotations");
    assert_eq!(overlapping.len(), 1);
    assert!(
        fr_db::chart_extras::delete_annotation(&client, "ann_1")
            .await
            .expect("delete the annotation")
    );

    let share = fr_db::chart_extras::insert_chart_share(
        &client,
        &fr_db::chart_extras::NewChartShare {
            id: "shr_1",
            project_id: PROJECT,
            token: "tok_1",
            token_hash: "hash_1",
            chart_name: "revenue",
            view: &json!({"resolution": "day"}),
            snapshot: &json!({"values": [1.0]}),
            image: "png",
            created_by: None,
            now,
        },
    )
    .await
    .expect("insert a chart share");
    assert_eq!(share.token, "tok_1");
    assert_eq!(
        fr_db::chart_extras::count_active_chart_shares(&client, PROJECT)
            .await
            .expect("count shares"),
        1
    );
    assert!(share.revoked_at.is_none());
    assert_eq!(
        fr_db::chart_extras::share_project_name(&client, PROJECT)
            .await
            .expect("project name"),
        Some("Alpha".to_owned())
    );
    fr_db::chart_extras::revoke_chart_share(&client, "shr_1", now)
        .await
        .expect("revoke the share");
    assert!(
        fr_db::chart_extras::active_chart_share(&client, PROJECT, "shr_1")
            .await
            .expect("read the share")
            .is_none()
    );

    // ---- Audience and experiment writes: JSON and boolean members ----
    let updated_audience = fr_db::audiences::update(
        &client,
        "aud_us",
        Some("Every customer"),
        Some(&json!({"groups": []})),
        now,
    )
    .await
    .expect("update the audience")
    .expect("the audience exists");
    assert_eq!(updated_audience.name, "Every customer");
    assert_eq!(updated_audience.rules, json!({"groups": []}));

    let updated_experiment = fr_db::experiments::update(
        &client,
        "exp_a",
        &fr_db::experiments::ExperimentUpdateValues {
            name: Some("US price test v2"),
            track_paywall_views: Some(true),
            updated_at: now,
            ..Default::default()
        },
        "running",
    )
    .await
    .expect("update the experiment")
    .expect("the running experiment is updated");
    assert_eq!(updated_experiment.name, "US price test v2");
    assert!(updated_experiment.track_paywall_views);

    // ---- Experiment reorder: one batch, priorities rewritten ----
    let second = fr_db::experiments::NewExperiment {
        id: "exp_b",
        project_id: PROJECT,
        name: "Second",
        kind: "other",
        primary_metric: "initial_conversion_rate",
        secondary_metrics: &json!([]),
        notes: "",
        enrollment: "new_and_existing",
        track_paywall_views: false,
        audience_id: None,
        audience_rules: None,
        enrollment_percent: 100,
        variants: &json!([{"id":"a","offering_id":"ofr_a"}]),
        offering_a: "ofr_a",
        offering_b: "ofr_a",
        priority: 2,
        created_at: now,
    };
    fr_db::experiments::insert(&client, &second)
        .await
        .expect("insert the second experiment");
    fr_db::experiments::reorder(&client, PROJECT, &["exp_b".to_owned(), "exp_a".to_owned()])
        .await
        .expect("reorder experiments");
    let listed = fr_db::experiments::list(&client, PROJECT)
        .await
        .expect("list experiments");
    assert_eq!(
        listed.iter().map(|it| it.id.as_str()).collect::<Vec<_>>(),
        vec!["exp_b", "exp_a"]
    );
    assert_eq!(
        listed.iter().map(|it| it.priority).collect::<Vec<_>>(),
        vec![1, 2]
    );

    // ---- Benchmarks: guarded replace, aggregate rebuild and the run marker ----
    let slice = fr_charts::benchmarks::BenchmarkSlice {
        platform: fr_charts::ALL.to_owned(),
        country: fr_charts::ALL.to_owned(),
        metrics: std::collections::BTreeMap::from([(
            "churn".to_owned(),
            fr_charts::benchmarks::MetricValue {
                value: Some(4.5),
                sample: 20,
            },
        )]),
    };
    let day = "2026-09-10";
    assert!(
        fr_db::benchmarks::replace_project_values(
            &mut client,
            PROJECT,
            "utilities",
            day,
            now,
            std::slice::from_ref(&slice),
        )
        .await
        .expect("replace project values")
    );
    assert!(
        fr_db::benchmarks::replace_project_values(
            &mut client,
            OTHER_PROJECT,
            "utilities",
            day,
            now,
            &[slice]
        )
        .await
        .expect("replace the other project's values")
    );
    let groups = fr_db::benchmarks::rebuild_aggregates(&mut client, now, Some(2), Some(2))
        .await
        .expect("rebuild aggregates");
    assert!(groups > 0, "the two projects publish at least one metric");
    let aggregates =
        fr_db::benchmarks::aggregates(&client, "utilities", fr_charts::ALL, fr_charts::ALL)
            .await
            .expect("read aggregates");
    let churn = aggregates
        .iter()
        .find(|row| row.metric == "churn")
        .expect("the churn percentile row");
    assert_eq!(
        churn.projects, 0,
        "two projects round down to a multiple of five"
    );
    assert_eq!(churn.p50, 4.5);

    // A project that stops sharing keeps no values: the guarded statements write nothing.
    client
        .execute(
            "update projects set benchmarks_share = 0 where id = $1",
            &[&OTHER_PROJECT],
        )
        .await
        .expect("stop sharing");
    let stopped = fr_db::benchmarks::replace_project_values(
        &mut client,
        OTHER_PROJECT,
        "utilities",
        "2026-09-11",
        now,
        &[],
    )
    .await
    .expect("replace under the share guard");
    assert!(!stopped, "the row is not sharing any more");

    fr_db::benchmarks::mark_project_attempted(&mut client, PROJECT, "utilities", "2026-09-11", now)
        .await
        .expect("mark the project attempted");
    let value = fr_db::benchmarks::project_values(&client, PROJECT, fr_charts::ALL, fr_charts::ALL)
        .await
        .expect("read the whole-project slice")
        .expect("the attempt row exists");
    assert_eq!(value.metrics, json!({}));
    assert_eq!(value.computed_at, now);

    fr_db::benchmarks::start_run(&client, "2026-09-10", now)
        .await
        .expect("start the run");
    fr_db::benchmarks::finish_run(&client, "2026-09-10", now, groups)
        .await
        .expect("finish the run");
    let run = fr_db::benchmarks::last_aggregated_run(&client)
        .await
        .expect("read the run")
        .expect("the run exists");
    assert_eq!(run.day, "2026-09-10");
    assert_eq!(run.aggregated_at, Some(now));
}
