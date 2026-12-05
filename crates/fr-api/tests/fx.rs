//! Exchange rates (`apps/server/test/fx.test.ts`) against a real database: non-USD prices convert
//! to USD at the rate of the purchase date (or the last day before it with rates), ECB first, the
//! currency API for currencies the ECB does not publish, the bundled tables without network.
//!
//! The TypeScript fetches the sources on demand inside `usdValue`; the Rust purchase path converts
//! from `fx_rates` and the hourly refresh job (`fr_api::fx`) fills it, so each test first runs the
//! refresh with a fake transport that answers like the TypeScript's `mockEcb`, then posts the
//! receipts.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_api::webhook_delivery::{
    ExportBytesFuture, ExportFuture, ExportTransport, HttpBytesRequest, HttpBytesResponse,
    HttpError, HttpRequest,
};
use fr_db::Executor;
use fr_db::fx::{
    BUNDLED_ECB, BUNDLED_USD, Source, USD_SOURCE_FIRST_DAY, parse_ecb_csv, parse_usd_json,
    usd_value,
};
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const SEED: &str = r#"
insert into projects (id, name) values ('proj1', 'Scanner');
insert into apps (id, project_id, name, type, public_key) values ('app_test', 'proj1', 'Test Store', 'test_store', 'test_key123');
insert into products (id, project_id, app_id, store_identifier, type, duration) values
  ('p1', 'proj1', 'app_test', 'pro_monthly', 'subscription', 'P1M'),
  ('p2', 'proj1', 'app_test', 'lifetime', 'non_consumable', null);
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("timestamp")
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    ts("2026-09-01T12:00:00Z")
}

/// Friday 28 August and Monday 31 August 2026; nothing on the weekend, like the ECB.
fn ecb_days() -> Vec<(&'static str, Vec<(&'static str, f64)>)> {
    vec![
        (
            "2026-08-28",
            vec![("USD", 1.1), ("GBP", 0.85), ("JPY", 160.0)],
        ),
        (
            "2026-08-31",
            vec![("USD", 1.2), ("GBP", 0.8), ("JPY", 165.0)],
        ),
    ]
}

/// The ECB data API answer (csvdata, detail=dataonly) for the given days.
fn ecb_csv(days: &[(&str, Vec<(&str, f64)>)]) -> String {
    let mut lines = vec![
        "KEY,FREQ,CURRENCY,CURRENCY_DENOM,EXR_TYPE,EXR_SUFFIX,TIME_PERIOD,OBS_VALUE".to_owned(),
    ];
    for (date, rates) in days {
        for (code, value) in rates {
            lines.push(format!(
                "EXR.D.{code}.EUR.SP00.A,D,{code},EUR,SP00,A,{date},{value}"
            ));
        }
    }
    lines.join("\n")
}

/// `mockEcb`: the ECB CSV and the currency-API files (one per day, weekends included).
struct MockEcb {
    fail: bool,
    jsdelivr_down: bool,
    ecb: Vec<(&'static str, Vec<(&'static str, f64)>)>,
    usd: HashMap<&'static str, Value>,
    calls: Mutex<Vec<String>>,
}

impl MockEcb {
    fn new() -> Self {
        Self {
            fail: false,
            jsdelivr_down: false,
            ecb: ecb_days(),
            usd: HashMap::from([
                (
                    "2026-08-30",
                    json!({ "sar": 3.75, "aed": 3.6725, "eur": 0.9 }),
                ),
                ("2024-03-02", json!({ "sar": 3.7502 })),
            ]),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls").clone()
    }

    fn answer(&self, url: &str) -> (u16, String) {
        if self.fail {
            return (503, "unavailable".to_owned());
        }
        if url.contains("data-api.ecb.europa.eu") {
            return (200, ecb_csv(&self.ecb));
        }
        if self.jsdelivr_down && url.contains("cdn.jsdelivr.net") {
            return (502, "bad gateway".to_owned());
        }
        let date = url
            .split(['@', '/'])
            .flat_map(|part| part.split('.'))
            .find(|part| part.len() == 10 && part.as_bytes()[4] == b'-')
            .unwrap_or_default();
        match self.usd.get(date) {
            Some(usd) => (200, json!({ "date": date, "usd": usd }).to_string()),
            None => (404, "not found".to_owned()),
        }
    }
}

impl ExportTransport for MockEcb {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        Box::pin(async move {
            Err(HttpError {
                message: format!("unexpected text request to {}", request.url),
                ms: 0,
            })
        })
    }

    fn send_bytes<'a>(&'a self, request: HttpBytesRequest) -> ExportBytesFuture<'a> {
        Box::pin(async move {
            assert_eq!(request.method, "GET");
            self.calls.lock().expect("calls").push(request.url.clone());
            let (status, body) = self.answer(&request.url);
            Ok(HttpBytesResponse {
                status,
                body: body.into_bytes(),
                headers: Vec::new(),
                ms: 1,
            })
        })
    }
}

async fn receipt(router: &Router, at: &str, body: Value) -> StatusCode {
    let mut body = body;
    body["app_user_id"] = json!("buyer");
    body["fetch_token"] = json!(format!(
        "test_{}_{}",
        ts(at).timestamp_millis(),
        "6f1c2b3a-4d5e-4f60-8a7b-9c0d1e2f3a4b"
    ));
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/receipts")
                .header("authorization", "Bearer test_key123")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    response.status()
}

fn close(actual: Option<f64>, expected: f64) {
    let actual = actual.expect("a USD value");
    assert!(
        (actual - expected).abs() < 5e-5,
        "{actual} is not close to {expected}"
    );
}

fn bundled(table: &[(&str, f64)], code: &str) -> f64 {
    table
        .iter()
        .find(|(key, _)| *key == code)
        .map(|(_, value)| *value)
        .expect("bundled rate")
}

#[test]
fn parses_the_ecb_csv_into_rates_per_day_with_eur_as_1() {
    let days = parse_ecb_csv(&ecb_csv(&ecb_days()));
    assert_eq!(days.len(), 2);
    assert_eq!(days[0].date, "2026-08-28");
    assert_eq!(
        days[0].rates,
        HashMap::from([
            ("EUR".to_owned(), 1.0),
            ("USD".to_owned(), 1.1),
            ("GBP".to_owned(), 0.85),
            ("JPY".to_owned(), 160.0),
        ])
    );
    assert_eq!(days[1].date, "2026-08-31");
    assert_eq!(days[1].rates["USD"], 1.2);
    assert!(parse_ecb_csv("<html>not csv</html>").is_empty());
}

#[test]
fn parses_currency_api_files() {
    // ISO codes upper-cased, crypto-length keys and bad values dropped.
    let day = parse_usd_json(
        &json!({ "date": "2026-08-30", "usd": { "sar": 3.75, "btc": 0.00001, "usdt": 1, "bad": -1 } }),
    )
    .expect("parsed");
    assert_eq!(day.date, "2026-08-30");
    assert_eq!(
        day.rates,
        HashMap::from([
            ("USD".to_owned(), 1.0),
            ("SAR".to_owned(), 3.75),
            ("BTC".to_owned(), 0.00001),
        ])
    );
    assert_eq!(parse_usd_json(&json!({ "nope": true })), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn converts_subscriptions_one_time_purchases_revenue_and_webhook_prices_at_the_purchase_dates_rate()
 {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let ecb = MockEcb::new();
    let report = fr_api::fx::run_fx_refresh_tick(Some(&url), &ecb, now())
        .await
        .expect("refresh");
    assert_eq!(report.ecb_days, 2);
    let router = fr_api::router_with_state(AppState::with_clock(&url, now()));

    // Monday: EUR 9.99 at 1.2 USD per EUR.
    assert_eq!(
        receipt(
            &router,
            "2026-08-31T10:00:00Z",
            json!({ "product_id": "pro_monthly", "price": 9.99, "currency": "EUR" })
        )
        .await,
        StatusCode::OK
    );
    // Sunday: no ECB rate, so Friday's (GBP 0.85 per EUR, USD 1.1): GBP 17 = EUR 20 = USD 22.
    assert_eq!(
        receipt(
            &router,
            "2026-08-30T10:00:00Z",
            json!({ "product_id": "lifetime", "price": 17, "currency": "GBP" })
        )
        .await,
        StatusCode::OK
    );

    let sub: Option<f64> = client
        .query_one("select price_usd from subscriptions", &[])
        .await
        .expect("subscription")
        .get(0);
    close(sub, 11.988);
    let one: Option<f64> = client
        .query_one("select price_usd from non_subscriptions", &[])
        .await
        .expect("one-time")
        .get(0);
    close(one, 22.0);
    let mut revenue: Vec<f64> = client
        .query("select revenue_usd from transactions", &[])
        .await
        .expect("transactions")
        .iter()
        .map(|row| (row.get::<_, f64>(0) * 1000.0).round() / 1000.0)
        .collect();
    revenue.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    assert_eq!(revenue, [11.988, 22.0]);
    let initial: Value = client
        .query_one(
            "select payload from events where type = 'INITIAL_PURCHASE'",
            &[],
        )
        .await
        .expect("event")
        .get(0);
    close(initial["event"]["price"].as_f64(), 11.988);
    assert_eq!(initial["event"]["price_in_purchased_currency"], json!(9.99));
    assert_eq!(initial["event"]["currency"], json!("EUR"));
    // One ECB call filled both dates; the rates are cached in the database.
    let calls = ecb.calls();
    assert!(calls[0].contains("data-api.ecb.europa.eu"), "{calls:?}");
    assert!(
        calls[0].contains("startPeriod=2026-08-18&endPeriod=2026-09-01"),
        "{calls:?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.contains("data-api.ecb.europa.eu"))
            .count(),
        1
    );
    let dates: Vec<String> = client
        .query(
            "select date from fx_rates where source = 'ecb' order by date",
            &[],
        )
        .await
        .expect("fx_rates")
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(dates, ["2026-08-28", "2026-08-31"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_currency_the_ecb_does_not_publish_converts_with_the_currency_api() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let mut mock = MockEcb::new();
    mock.jsdelivr_down = true;
    let ecb = mock;
    fr_api::fx::refresh(&client, &ecb, Source::Ecb, "2026-08-30", now())
        .await
        .expect("ecb");
    assert_eq!(
        fr_api::fx::refresh(&client, &ecb, Source::Usd, "2026-08-30", now())
            .await
            .expect("usd"),
        1
    );
    let router = fr_api::router_with_state(AppState::with_clock(&url, now()));

    // SAR 37.50 at 3.75 per USD on Sunday 30 August (the currency API has weekends).
    assert_eq!(
        receipt(
            &router,
            "2026-08-30T10:00:00Z",
            json!({ "product_id": "lifetime", "price": 37.5, "currency": "SAR" })
        )
        .await,
        StatusCode::OK
    );
    let one: Option<f64> = client
        .query_one("select price_usd from non_subscriptions", &[])
        .await
        .expect("one-time")
        .get(0);
    close(one, 10.0);
    let revenue: f64 = client
        .query_one("select revenue_usd from transactions", &[])
        .await
        .expect("transaction")
        .get(0);
    close(Some(revenue), 10.0);
    let event: Value = client
        .query_one("select payload from events", &[])
        .await
        .expect("event")
        .get(0);
    close(event["event"]["price"].as_f64(), 10.0);
    assert_eq!(event["event"]["price_in_purchased_currency"], json!(37.5));
    // jsDelivr failed, so the Cloudflare Pages mirror answered; the day is cached under "usd".
    assert!(
        ecb.calls()
            .iter()
            .any(|call| call.starts_with("https://2026-08-30.currency-api.pages.dev/"))
    );
    let cached: Vec<String> = client
        .query("select date from fx_rates where source = 'usd'", &[])
        .await
        .expect("cached")
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(cached, ["2026-08-30"]);
    // EUR still comes from the ECB (Friday's 1.1), not from the currency API's 0.9.
    let sunday = ts("2026-08-30T10:00:00Z");
    close(
        usd_value(&client, 10.0, "EUR", sunday, now())
            .await
            .expect("EUR"),
        11.0,
    );
    // AED from the cached day; a code neither source knows has no USD value.
    let evening = ts("2026-08-30T18:00:00Z");
    close(
        usd_value(&client, 36.725, "AED", evening, now())
            .await
            .expect("AED"),
        10.0,
    );
    assert_eq!(
        usd_value(&client, 5.0, "XYZ", evening, now())
            .await
            .expect("XYZ"),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn purchases_before_the_currency_apis_first_day_use_that_first_day() {
    let database = TestDatabase::start(SEED).await;
    let client = connect_ready(&database.url()).await;
    let ecb = MockEcb::new();
    assert_eq!(USD_SOURCE_FIRST_DAY, "2024-03-02");
    let at = ts("2023-05-01T00:00:00Z");
    let day = fr_db::fx::wanted_day(Source::Usd, at, now());
    assert_eq!(day, "2024-03-02");
    fr_api::fx::refresh(&client, &ecb, Source::Usd, &day, now())
        .await
        .expect("usd");
    assert!(ecb.calls().iter().any(|call| call.contains("@2024-03-02/")));
    close(
        usd_value(&client, 37.502, "SAR", at, now())
            .await
            .expect("SAR"),
        10.0,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn falls_back_to_the_bundled_rates_when_the_ecb_is_unreachable() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let mut mock = MockEcb::new();
    mock.fail = true;
    let ecb = mock;
    let report = fr_api::fx::run_fx_refresh_tick(Some(&url), &ecb, now())
        .await
        .expect("refresh");
    assert_eq!((report.ecb_days, report.usd_days), (0, 0));
    let count: i64 = client
        .query_one("select count(*) from fx_rates", &[])
        .await
        .expect("count")
        .get(0);
    assert_eq!(count, 0);

    let at = ts("2026-08-31T10:00:00Z");
    let eur = 10.0 / bundled(BUNDLED_ECB, "EUR") * bundled(BUNDLED_ECB, "USD");
    close(
        usd_value(&client, 10.0, "EUR", at, now())
            .await
            .expect("EUR"),
        eur,
    );
    let jpy = 1000.0 / bundled(BUNDLED_ECB, "JPY") * bundled(BUNDLED_ECB, "USD");
    close(
        usd_value(&client, 1000.0, "JPY", at, now())
            .await
            .expect("JPY"),
        jpy,
    );
    // Every store currency is bundled: a Saudi riyal price uses the bundled currency-API rates.
    close(
        usd_value(&client, 100.0, "SAR", at, now())
            .await
            .expect("SAR"),
        100.0 / bundled(BUNDLED_USD, "SAR"),
    );
    for code in [
        "AED", "EGP", "NGN", "PKR", "VND", "KZT", "QAR", "TWD", "SAR", "COP", "CLP", "PEN", "TZS",
        "UAH",
    ] {
        assert!(bundled(BUNDLED_USD, code) > 0.0, "{code}");
    }
    assert_eq!(
        usd_value(&client, 4.99, "USD", at, now())
            .await
            .expect("USD"),
        Some(4.99)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hourly_refresh_asks_a_source_only_until_today_is_cached() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let mut mock = MockEcb::new();
    // Tuesday 1 September is published by both sources.
    mock.ecb
        .push(("2026-09-01", vec![("USD", 1.15), ("GBP", 0.84)]));
    mock.usd
        .insert("2026-09-01", json!({ "sar": 3.751, "aed": 3.6725 }));
    let ecb = mock;
    let first = fr_api::fx::run_fx_refresh_tick(Some(&url), &ecb, now())
        .await
        .expect("first run");
    assert_eq!((first.ecb_days, first.usd_days), (3, 1));
    let calls = ecb.calls().len();
    let second = fr_api::fx::run_fx_refresh_tick(Some(&url), &ecb, now())
        .await
        .expect("second run");
    assert_eq!((second.ecb_days, second.usd_days), (0, 0));
    assert_eq!(ecb.calls().len(), calls);
    // A purchase today converts at today's rate.
    let client = connect_ready(&url).await;
    close(
        usd_value(&client, 10.0, "EUR", now(), now())
            .await
            .expect("EUR"),
        11.5,
    );
}
