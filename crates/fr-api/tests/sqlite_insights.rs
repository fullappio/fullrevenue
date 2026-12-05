//! AI growth insights on SQLite: the weekly digest `POST …/ai/insights/refresh` writes, the
//! `GET …/ai/insights` shape the dashboard reads, the 1-hour rate limit, the week's staleness and
//! the failure paths, against an in-memory-style SQLite fixture and a scripted model.
//!
//! The numbers pack is computed from the same tables the charts read (three customers, two active
//! paid subscriptions and a trial, four transactions including a refund, one campaign), so the
//! prompt assertions pin the computed MRR, revenue and new-customer figures, not just their ids.
//! No network and no provider: `ScriptedTransport` answers each model call.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_assistant::AssistantRuntime;
use fr_assistant::caps::AssistantCaps;
use fr_assistant::fake::{DEMO_MODEL, demo_model, demo_tools};
use fr_assistant::tools::ScriptedExecutor;
use fr_assistant::transport::ScriptedTransport;
use fr_assistant::{ExecutorHandle, TransportHandle};

use fr_db::Executor;
use fr_test_support::TestDb;

/// The fixed request time: `2026-09-10T12:00:00.000Z`, a Thursday in the week of 2026-09-07.
const NOW: &str = "2026-09-10T12:00:00Z";
/// One hour later: the 1-hour guard has passed.
const LATER: &str = "2026-09-10T13:30:00Z";
/// The next ISO week (Monday 2026-09-14): a ready digest of the previous week is stale.
const NEXT_WEEK: &str = "2026-09-15T12:00:00Z";

const PROJECT: &str = "proj_ins";

const ADMIN: &str = "fr_session=sess_ins_admin";
const VIEWER: &str = "fr_session=sess_ins_viewer";

const SEED: &str = r#"
insert into projects (id, name, ai_access, benchmarks_share)
values ('proj_ins', 'Scanner', 'read_write', 0);

insert into users (id, email, name) values
  ('usr_ins_admin', 'ada@example.com', 'Ada Lovelace'),
  ('usr_ins_viewer', 'vic@example.com', 'Vic Viewer');

insert into memberships (user_id, project_id, role) values
  ('usr_ins_admin', 'proj_ins', 'admin'),
  ('usr_ins_viewer', 'proj_ins', 'viewer');

insert into sessions (id, user_id, expires_at) values
  ('sess_ins_admin', 'usr_ins_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_ins_viewer', 'usr_ins_viewer', '2027-09-30T00:00:00.000Z');

insert into apps (id, project_id, name, type, public_key, credentials)
values ('app_ins', 'proj_ins', 'Scanner iOS', 'app_store', 'pk_ins', '{}');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state)
values ('prod_ins', 'proj_ins', 'app_ins', 'com.scanner.monthly', 'subscription', 'Monthly', 'P1M', 'active');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country, last_seen_platform)
values ('cus_ins_1', 'proj_ins', 'user-1', '2026-09-01T09:00:00.000Z', '2026-09-10T09:00:00.000Z', 'US', 'iOS'),
       ('cus_ins_2', 'proj_ins', 'user-2', '2026-09-02T09:00:00.000Z', '2026-09-09T09:00:00.000Z', 'US', 'iOS'),
       ('cus_ins_3', 'proj_ins', 'user-3', '2026-09-08T09:00:00.000Z', '2026-09-10T09:00:00.000Z', 'DE', 'Android');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
  is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, price_amount,
  price_currency, price_usd, refunded_at)
values ('sub_ins_1', 'proj_ins', 'cus_ins_1', 'app_ins', 'app_store', 'sk1', 'com.scanner.monthly', 0,
        '2026-08-01T10:00:00.000Z', '2026-08-01T10:00:00.000Z', '2026-10-01T10:00:00.000Z', 'normal',
        9.99, 'USD', 9.99, null),
       ('sub_ins_2', 'proj_ins', 'cus_ins_2', 'app_ins', 'app_store', 'sk2', 'com.scanner.monthly', 0,
        '2026-09-02T10:00:00.000Z', '2026-09-02T10:00:00.000Z', '2026-09-16T10:00:00.000Z', 'trial',
        4.99, 'USD', 4.99, null),
       ('sub_ins_3', 'proj_ins', 'cus_ins_3', 'app_ins', 'app_store', 'sk3', 'com.scanner.monthly', 0,
        '2026-09-08T10:00:00.000Z', '2026-09-08T10:00:00.000Z', '2026-10-08T10:00:00.000Z', 'normal',
        19.99, 'USD', 19.99, null);

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, kind, is_sandbox, purchased_at, expires_at, revenue_usd)
values ('tx_ins_0', 'proj_ins', 'cus_ins_1', 'app_ins', 'app_store', 'stx0', 'com.scanner.monthly', 'purchase', 0,
        '2026-08-01T10:00:00.000Z', '2026-10-01T10:00:00.000Z', 9.99),
       ('tx_ins_1', 'proj_ins', 'cus_ins_1', 'app_ins', 'app_store', 'stx1', 'com.scanner.monthly', 'purchase', 0,
        '2026-09-08T10:00:00.000Z', '2026-10-08T10:00:00.000Z', 9.99),
       ('tx_ins_2', 'proj_ins', 'cus_ins_2', 'app_ins', 'app_store', 'stx2', 'com.scanner.monthly', 'trial', 0,
        '2026-09-02T10:05:00.000Z', '2026-09-16T10:05:00.000Z', 0),
       ('tx_ins_3', 'proj_ins', 'cus_ins_3', 'app_ins', 'app_store', 'stx3', 'com.scanner.monthly', 'purchase', 0,
        '2026-09-09T11:00:00.000Z', '2026-10-09T11:00:00.000Z', 19.99),
       ('tx_ins_4', 'proj_ins', 'cus_ins_1', 'app_ins', 'app_store', 'stx4', 'com.scanner.monthly', 'one_time', 0,
        '2026-09-04T09:00:00.000Z', null, 4.99),
       ('tx_ins_5', 'proj_ins', 'cus_ins_1', 'app_ins', 'app_store', 'stx5', 'com.scanner.monthly', 'refund', 0,
        '2026-09-09T12:00:00.000Z', null, -4.99);

insert into customer_attribution (customer_id, project_id, media_source, campaign)
values ('cus_ins_1', 'proj_ins', 'facebook', 'launch');
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method.clone()).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {path} answered {status} with invalid JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, body)
}

// ---- The scripted model ----------------------------------------------------------------------

/// One SSE answer: the JSON text in a single delta, then a finish with usage.
fn answer(text: &str) -> Vec<Vec<u8>> {
    let delta = json!({"choices": [{"delta": {"content": text}}]});
    let finish = json!({
        "choices": [{"delta": {}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 900, "completion_tokens": 120}
    });
    vec![
        format!("data: {delta}\n\n").into_bytes(),
        format!("data: {finish}\n\n").into_bytes(),
    ]
}

/// Three recommendations that cite the pack.
fn digest_answer(first_title: &str) -> String {
    json!({
        "insights": [
            {
                "title": first_title,
                "finding": "MRR is 29.98 dollars today, up from 9.99 dollars 28 days ago.",
                "recommendation": "Test an annual plan for the two paying subscribers.",
                "metric_ids": ["mrr", "churn"]
            },
            {
                "title": "Revenue held at 29.98 dollars",
                "finding": "Revenue is 29.98 dollars over the last 28 days with no earlier revenue.",
                "recommendation": "Move ad budget to the launch campaign before spending elsewhere.",
                "metric_ids": ["revenue"]
            },
            {
                "title": "Three new customers arrived",
                "finding": "New customers are 3 in the last 28 days, all from two countries.",
                "recommendation": "Ask the DE Android trial customer what convinced them.",
                "metric_ids": ["new_customers"]
            }
        ]
    })
    .to_string()
}

fn runtime_with(answers: Vec<Vec<Vec<u8>>>) -> (AssistantRuntime, Arc<ScriptedTransport>) {
    let mut transport = ScriptedTransport::new();
    for chunks in answers {
        transport = transport.then_bytes(chunks);
    }
    let transport = Arc::new(transport);
    let runtime = AssistantRuntime {
        provider: "Fake".to_owned(),
        model: demo_model(),
        transport: Arc::clone(&transport) as Arc<dyn TransportHandle>,
        executor: Some(Arc::new(ScriptedExecutor::new()) as Arc<dyn ExecutorHandle>),
        tools: demo_tools(),
        caps: AssistantCaps::default(),
    };
    (runtime, transport)
}

fn router_at(url: &str, now: &str, runtime: AssistantRuntime) -> Router {
    fr_api::router_with_state(
        AppState::with_clock(url, ts(now))
            .with_insights_digest(true)
            .with_assistant_runtime(Some(runtime)),
    )
}

fn router_without_model(url: &str, now: &str) -> Router {
    fr_api::router_with_state(AppState::with_clock(url, ts(now)))
}

// ---- GET before any generation ---------------------------------------------------------------

#[tokio::test]
async fn insight_status_before_any_generation_is_the_empty_shape() {
    let fixture = TestDb::start(SEED).await;
    let (runtime, _) = runtime_with(vec![]);
    let router = router_at(&fixture.url(), NOW, runtime);

    let (status, body) = call(
        &router,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "ai_insights");
    assert_eq!(body["available"], true);
    assert_eq!(body["reason"], Value::Null);
    assert_eq!(body["week"], "2026-09-07");
    assert_eq!(body["status"], "none");
    assert_eq!(body["error"], Value::Null);
    assert_eq!(body["insights_week"], Value::Null);
    assert_eq!(body["stale"], false);
    assert_eq!(body["generated_at"], Value::Null);
    assert_eq!(body["provider"], Value::Null);
    assert_eq!(body["model"], Value::Null);
    assert_eq!(body["insights"], json!([]));
    assert_eq!(body["can_refresh"], true);
    // The digest switch is on for this deployment and a model is set.
    assert_eq!(
        body["digest"],
        json!({"available": true, "subscribed": true})
    );
}

// ---- The happy path, the prompt, the stored row, the 1-hour guard, staleness ------------------

#[tokio::test]
async fn refresh_writes_the_digest_from_the_computed_pack() {
    let fixture = TestDb::start(SEED).await;
    let first = "MRR nearly tripled";
    let (runtime, transport) = runtime_with(vec![answer(&digest_answer(first))]);
    let router = router_at(&fixture.url(), NOW, runtime);

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The status shape a dashboard reads after its own Refresh.
    assert_eq!(body["object"], "ai_insights");
    assert_eq!(body["available"], true);
    assert_eq!(body["week"], "2026-09-07");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["error"], Value::Null);
    assert_eq!(body["insights_week"], "2026-09-07");
    assert_eq!(body["stale"], false);
    assert_eq!(body["generated_at"], json!(ts(NOW).timestamp_millis()));
    assert_eq!(body["provider"], "Fake");
    assert_eq!(body["model"], DEMO_MODEL);
    assert_eq!(body["can_refresh"], true);
    assert_eq!(
        body["digest"],
        json!({"available": true, "subscribed": true})
    );

    // The stored digest shape: title/finding/recommendation/metric_ids/numbers/link/ask.
    let insights = body["insights"].as_array().expect("insights");
    assert_eq!(insights.len(), 3);
    let mrr = &insights[0];
    assert_eq!(
        mrr,
        &json!({
            "id": "ins_1",
            "title": first,
            "finding": "MRR is 29.98 dollars today, up from 9.99 dollars 28 days ago.",
            "recommendation": "Test an annual plan for the two paying subscribers.",
            "metric_ids": ["mrr", "churn"],
            "numbers": [
                {
                    "id": "mrr",
                    "label": "MRR",
                    "unit": "$",
                    "value": 29.98,
                    "previous": 9.99,
                    "change_pct": 200.1,
                    "window": "today vs 28 days ago"
                },
                {
                    "id": "churn",
                    "label": "Churn (28 days)",
                    "unit": "%",
                    "value": 0.0,
                    "previous": Value::Null,
                    "change_pct": Value::Null,
                    "window": "subscriptions churned in the window ÷ active at its start, last 28 days vs the 28 days before",
                    "lower_is_better": true
                }
            ],
            "link": "/projects/proj_ins/charts/mrr",
            "ask": "Tell me more about this growth insight and how to act on it: \"MRR nearly tripled\". MRR is 29.98 dollars today, up from 9.99 dollars 28 days ago."
        }),
        "{mrr}"
    );
    assert_eq!(insights[1]["metric_ids"], json!(["revenue"]));
    assert_eq!(insights[1]["numbers"][0]["value"], json!(29.98));
    assert_eq!(insights[2]["numbers"][0]["value"], json!(2.0));

    // ---- The prompt: the system task and the computed pack the model read --------------------
    let requests = transport.requests();
    assert_eq!(
        requests.len(),
        1,
        "one model call: the answer came without a tool call"
    );
    let request = &requests[0].1;
    // `buildToolSet(ctx, client, { writes: false })`: read tools only.
    assert!(!request.tools.is_empty(), "insights offer the read tools");
    assert!(
        request.tools.iter().all(|tool| !tool.write),
        "insights never offer a write tool"
    );
    assert!(
        request
            .instructions
            .contains("You are writing this week's growth insights for the project \"Scanner\"."),
        "{}",
        request.instructions
    );
    assert!(
        request.instructions.contains("Pick the 3 to 5 most useful"),
        "{}",
        request.instructions
    );
    assert!(
        request
            .instructions
            .contains("Answer with JSON only, no other text"),
        "{}",
        request.instructions
    );
    let message = &request.messages[0].text;
    assert!(
        message.starts_with(
            "Weekly growth insights for the week of 2026-09-07. Data pack:\n```json\n"
        ),
        "{message}"
    );
    for expected in [
        "\"id\":\"mrr\"",
        "\"value\":29.98",
        "\"previous\":9.99",
        "\"id\":\"revenue\"",
        "\"id\":\"new_customers\"",
        "\"id\":\"new_customers\"",
        "\"value\":2.0",
        "\"id\":\"campaign_1\"",
        "\"id\":\"unattributed\"",
    ] {
        assert!(
            message.contains(expected),
            "missing {expected} in {message}"
        );
    }
    assert!(
        !message.contains("benchmark_"),
        "the project does not share benchmarks: {message}"
    );

    // ---- The stored row ----------------------------------------------------------------------
    let client = fixture.client();
    let row = client
        .query_one(
            "select status, insights, data, provider, model, generated_by, generated_at, error \
             from ai_insights where project_id = 'proj_ins' and week = '2026-09-07'",
            &[],
        )
        .await
        .expect("the digest row");
    assert_eq!(row.get::<_, String>("status"), "ready");
    assert_eq!(row.get::<_, Value>("insights"), body["insights"]);
    let data: Value = row.get("data");
    assert_eq!(data["project"], "Scanner");
    assert_eq!(data["currency"], "USD");
    assert_eq!(data["computed_at"], json!(ts(NOW).timestamp_millis()));
    assert_eq!(data["has_revenue"], true);
    assert_eq!(data["items"][0]["id"], "mrr");
    assert_eq!(data["items"][0]["value"], json!(29.98));
    assert_eq!(row.get::<_, String>("provider"), "Fake");
    assert_eq!(row.get::<_, String>("model"), DEMO_MODEL);
    assert_eq!(row.get::<_, String>("generated_by"), "usr_ins_admin");
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("generated_at"),
        Some(ts(NOW))
    );
    assert_eq!(row.get::<_, Option<String>>("error"), None);

    // A second Refresh inside the hour is the rate limit, and makes no model call.
    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["type"], "rate_limit_error");
    assert_eq!(
        body["message"],
        "These insights were written less than an hour ago. Refresh again later."
    );
    assert_eq!(transport.requests().len(), 1);

    // After an hour the same week is regenerated.
    let (runtime, transport) = runtime_with(vec![answer(&digest_answer("MRR tripled again"))]);
    let later = router_at(&fixture.url(), LATER, runtime);
    let (status, body) = call(
        &later,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["insights"][0]["title"], "MRR tripled again");
    assert_eq!(body["generated_at"], json!(ts(LATER).timestamp_millis()));
    assert_eq!(transport.requests().len(), 1, "one fresh model call");

    // The next ISO week: the ready digest is stale, and GET says so.
    let (runtime, _) = runtime_with(vec![]);
    let next = router_at(&fixture.url(), NEXT_WEEK, runtime);
    let (status, body) = call(
        &next,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["week"], "2026-09-14");
    assert_eq!(body["status"], "none");
    assert_eq!(body["insights_week"], "2026-09-07");
    assert_eq!(body["stale"], true);
    assert_eq!(body["insights"][0]["title"], "MRR tripled again");
}

// ---- The demo model (FULLREVENUE_ASSISTANT_FAKE=1) --------------------------------------------

#[tokio::test]
async fn the_demo_model_writes_a_digest_from_the_pack() {
    let fixture = TestDb::start(SEED).await;
    let router = router_at(&fixture.url(), NOW, AssistantRuntime::demo());

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["provider"], "Fake");
    let insights = body["insights"].as_array().expect("insights");
    assert!(
        (3..=5).contains(&insights.len()),
        "the server needs 3 to 5: {insights:?}"
    );
    assert_eq!(insights[0]["title"], "Revenue: $30");
    assert_eq!(insights[1]["title"], "Campaign \"launch\": $20");
    assert_eq!(insights[2]["title"], "New customers: 2");
    assert_eq!(insights[3]["title"], "MRR: $30");
    assert_eq!(body["insights_week"], "2026-09-07");
}

// ---- Refusals --------------------------------------------------------------------------------

#[tokio::test]
async fn a_viewer_cannot_refresh() {
    let fixture = TestDb::start(SEED).await;
    let (runtime, transport) = runtime_with(vec![answer(&digest_answer("Never written"))]);
    let router = router_at(&fixture.url(), NOW, runtime);

    // A viewer still reads the status shape.
    let (status, body) = call(
        &router,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(VIEWER),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["can_refresh"], false);

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(VIEWER),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["type"], "authorization_error");
    assert_eq!(
        body["message"],
        "Your role in this project (viewer) does not allow this. Ask a project admin."
    );
    assert!(transport.requests().is_empty());
}

#[tokio::test]
async fn without_a_model_refresh_is_a_setup_error() {
    let fixture = TestDb::start(SEED).await;
    let router = router_without_model(&fixture.url(), NOW);

    let (status, body) = call(
        &router,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["available"], false);
    assert_eq!(body["reason"], "No model is configured on this server.");
    assert_eq!(body["can_refresh"], false);

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("FullRevenue AI is not set up on this server."),
        "{body}"
    );
}

#[tokio::test]
async fn a_model_error_is_a_502_and_stores_no_digest() {
    let fixture = TestDb::start(SEED).await;
    let transport = Arc::new(ScriptedTransport::new().then_status(500, "provider exploded"));
    let runtime = AssistantRuntime {
        provider: "Fake".to_owned(),
        model: demo_model(),
        transport: Arc::clone(&transport) as Arc<dyn TransportHandle>,
        executor: Some(Arc::new(ScriptedExecutor::new()) as Arc<dyn ExecutorHandle>),
        tools: demo_tools(),
        caps: AssistantCaps::default(),
    };
    let router = router_at(&fixture.url(), NOW, runtime);

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["type"], "server_error");
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("The insights could not be written:"),
        "{body}"
    );

    // No ready digest: the week's row records the error for the dashboard instead.
    let (status, body) = call(
        &router,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "error");
    assert_eq!(body["insights_week"], Value::Null);
    assert_eq!(body["insights"], json!([]));
    assert!(
        body["error"]
            .as_str()
            .expect("error")
            .contains("The model provider is unavailable right now"),
        "{body}"
    );

    let client = fixture.client();
    let row = client
        .query_one(
            "select status, insights, provider, generated_at from ai_insights \
             where project_id = 'proj_ins' and week = '2026-09-07'",
            &[],
        )
        .await
        .expect("the error row");
    assert_eq!(row.get::<_, String>("status"), "error");
    assert_eq!(row.get::<_, Value>("insights"), json!([]));
    assert_eq!(row.get::<_, Option<String>>("provider"), None);
    assert_eq!(row.get::<_, Option<DateTime<Utc>>>("generated_at"), None);
}

#[tokio::test]
async fn an_answer_that_does_not_cite_the_pack_is_refused_after_one_repair() {
    let fixture = TestDb::start(SEED).await;
    let bad = json!({
        "insights": [{
            "title": "Invented",
            "finding": "A number that is nowhere in the pack.",
            "recommendation": "Do something vague.",
            "metric_ids": ["not_a_pack_id"]
        }]
    })
    .to_string();
    let (runtime, transport) = runtime_with(vec![answer(&bad), answer(&bad)]);
    let router = router_at(&fixture.url(), NOW, runtime);

    let (status, body) = call(
        &router,
        Method::POST,
        &path(PROJECT, "ai/insights/refresh"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .contains("Only 0 recommendations cite items of the data pack"),
        "{body}"
    );
    // The first try and one repair, then stop.
    assert_eq!(transport.requests().len(), 2);
    let repair = &transport.requests()[1].1.messages;
    assert_eq!(repair.len(), 3);
    assert_eq!(repair[1].role, fr_assistant::ChatRole::Assistant);
    assert!(
        repair[2]
            .text
            .starts_with("That answer could not be used: Only 0 recommendations"),
        "{}",
        repair[2].text
    );

    let (status, body) = call(
        &router,
        Method::GET,
        &path(PROJECT, "ai/insights"),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "error");
    assert_eq!(body["insights"], json!([]));
}
