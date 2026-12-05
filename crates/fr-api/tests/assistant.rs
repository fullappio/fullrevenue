#![recursion_limit = "512"]

//! FullRevenue AI's v2 conversations API against a real database: conversation CRUD and ownership,
//! the status/settings routes, the SSE chat runtime with a scripted/deterministic model, approvals,
//! Stop, resume, @ mentions and file uploads.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`], and calls the axum router
//! with `tower::ServiceExt::oneshot`. No network and no provider: the chat tests inject
//! `fr_assistant::AssistantRuntime` with `DemoTransport`/`ScriptedTransport` and a scripted tool
//! executor.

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
use fr_assistant::fake::{demo_model, demo_tools};
use fr_assistant::tools::{ScriptedExecutor, ToolSpec};
use fr_assistant::transport::ScriptedTransport;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

const SEED: &str = include_str!("sqlite/assistant_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const ADMIN: &str = "fr_session=sess_ai_admin";
const DEV: &str = "fr_session=sess_ai_dev";
const VIEWER: &str = "fr_session=sess_ai_viewer";

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let body = match body {
        Some(body) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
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

struct Sse {
    status: StatusCode,
    headers: http::HeaderMap,
    frames: Vec<Value>,
    done: bool,
    text: String,
}

fn parse_sse(body: &str) -> (Vec<Value>, bool) {
    let mut frames = Vec::new();
    let mut done = false;
    for line in body.lines() {
        let Some(payload) = line.strip_prefix("data: ") else {
            continue;
        };
        if payload == "[DONE]" {
            done = true;
            continue;
        }
        frames.push(serde_json::from_str(payload).expect("an SSE frame is JSON"));
    }
    (frames, done)
}

async fn chat(router: &Router, project: &str, conversation: &str, body: Value) -> Sse {
    let request = Request::builder()
        .method(Method::POST)
        .uri(path(
            project,
            &format!("ai/conversations/{conversation}/chat"),
        ))
        .header(header::COOKIE, ADMIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (frames, done) = parse_sse(&text);
    Sse {
        status,
        headers,
        frames,
        done,
        text,
    }
}

fn text_of(frames: &[Value]) -> String {
    frames
        .iter()
        .filter(|frame| frame["type"] == "text-delta")
        .filter_map(|frame| frame["delta"].as_str())
        .collect()
}

fn frame_types(frames: &[Value]) -> Vec<&str> {
    frames
        .iter()
        .filter_map(|frame| frame["type"].as_str())
        .collect()
}

fn user_message(id: &str, text: &str) -> Value {
    json!({
        "trigger": "submit-message",
        "message": { "id": id, "role": "user", "parts": [{ "type": "text", "text": text }] }
    })
}

async fn conversation_id(router: &Router, project: &str) -> String {
    let (status, body) = call(
        router,
        Method::POST,
        &path(project, "ai/conversations"),
        Some(ADMIN),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_owned()
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn assistant_v2_matches_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the assistant");
    drop(client);

    let demo = AssistantRuntime::demo();
    let router = assistant_router(&url, Some(demo));
    let no_model = assistant_router(&url, None);

    // 1. Status: the signed-in person, their role, the demo model, empty usage and the caps.
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "ai_status");
    assert_eq!(body["configured"], true);
    assert_eq!(body["available"], true);
    assert_eq!(body["provider"], "Fake");
    assert_eq!(body["model"], "fake/assistant-model");
    assert_eq!(body["runtime"], "sse");
    assert_eq!(body["access"], "read_write");
    assert_eq!(body["role"], "admin");
    assert_eq!(body["can_read"], true);
    assert_eq!(body["can_write"], true);
    assert_eq!(body["reason"], Value::Null);
    assert_eq!(body["greeting_name"], "Ada");
    assert_eq!(body["usage"]["user"], json!({ "turns": 0, "tokens": 0 }));
    assert_eq!(body["caps"]["userPerMinute"], 20);
    assert_eq!(body["caps"]["serverTokensPerDay"], 200_000_000);
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "get-metrics" && tool["write"] == false),
        "{body}"
    );

    // A viewer reads the assistant but cannot write, and cannot change the setting.
    let (status, viewer) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai"),
        Some(VIEWER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{viewer}");
    assert_eq!(viewer["can_read"], true);
    assert_eq!(viewer["can_write"], false);
    assert_eq!(viewer["reason"], "Your role (Viewer) can read only.");
    let (status, error) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/settings"),
        Some(VIEWER),
        Some(json!({ "access": "disabled" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(error["type"], "authorization_error");
    assert_eq!(
        error["message"],
        "Only project admins can change what FullRevenue AI may do."
    );

    // Settings: an invalid value is a parameter error; an admin sets read_only.
    let (status, error) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/settings"),
        Some(ADMIN),
        Some(json!({ "access": "nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["param"], "access");
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/settings"),
        Some(ADMIN),
        Some(json!({ "access": "read_only" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "ai_settings", "access": "read_only" })
    );
    // Put it back for the chat tests.
    let (status, _) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/settings"),
        Some(ADMIN),
        Some(json!({ "access": "read_write" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Without a model the status is hidden and creating a conversation is a 503.
    let (status, body) = call(
        &no_model,
        Method::GET,
        &path("proj_ai", "ai"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], false);
    assert_eq!(body["available"], false);
    assert_eq!(body["provider"], Value::Null);
    assert_eq!(body["model"], Value::Null);
    assert_eq!(body["reason"], "No model is configured on this server.");
    let (status, error) = call(
        &no_model,
        Method::POST,
        &path("proj_ai", "ai/conversations"),
        Some(ADMIN),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{error}");
    assert_eq!(error["type"], "server_error");

    // A secret API key reads the status as `api_key` but cannot own a conversation.
    let (status, key_status) = call(&router, Method::GET, &path("proj_ai", "ai"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{key_status}");
    let request = Request::builder()
        .method(Method::GET)
        .uri(path("proj_ai", "ai"))
        .header(header::AUTHORIZATION, "Bearer sk_ai_all")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["role"], "api_key");
    assert_eq!(body["can_write"], true);
    assert_eq!(body["greeting_name"], Value::Null);
    assert_eq!(body["usage"], Value::Null);
    let (status, error) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{error}");
    let request = Request::builder()
        .method(Method::GET)
        .uri(path("proj_ai", "ai/conversations"))
        .header(header::AUTHORIZATION, "Bearer sk_ai_all")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        body["message"],
        "FullRevenue AI conversations belong to a signed-in user. Secret API keys cannot use them."
    );

    // 2. Conversation CRUD, search, ownership and rename semantics.
    let (status, created) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/conversations"),
        Some(ADMIN),
        Some(json!({ "title": "Churn in September" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["object"], "ai_conversation");
    assert_eq!(created["title"], "Churn in September");
    assert_eq!(created["runtime"], "postgres");
    assert_eq!(created["created_at"], ts(NOW).timestamp_millis());
    assert_eq!(created["updated_at"], ts(NOW).timestamp_millis());
    let churn = created["id"].as_str().unwrap().to_owned();

    let (status, untitled) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/conversations"),
        Some(ADMIN),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{untitled}");
    assert_eq!(untitled["title"], "New conversation");

    let (status, list) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["object"], "list");
    assert_eq!(list["next_page"], Value::Null);
    assert_eq!(list["url"], "/v2/projects/proj_ai/ai/conversations");
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{list}");
    assert!(items.iter().any(|item| item["id"] == churn.as_str()));
    assert!(items.iter().any(|item| item["id"] == "aic_durable"));

    let (status, found) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations?q=churn"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["id"], churn.as_str());

    // Another member sees their own list (the seeded one) and cannot read or delete ours.
    let (_, dev_list) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations"),
        Some(DEV),
        None,
    )
    .await;
    assert_eq!(
        dev_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["aic_other_member"]
    );
    let (status, error) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(DEV),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["message"], "Conversation not found.");
    let (status, _) = call(
        &router,
        Method::DELETE,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(DEV),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, renamed) = call(
        &router,
        Method::POST,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(ADMIN),
        Some(json!({ "title": "  Churn, Sep 2026  " })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["title"], "Churn, Sep 2026");
    assert_eq!(renamed["updated_at"], created["updated_at"]);
    let (status, error) = call(
        &router,
        Method::POST,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(ADMIN),
        Some(json!({ "title": "   " })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["param"], "title");

    // The Durable Object conversation is readable here but its chat is not this runtime.
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations/aic_durable"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["runtime"], "durable_object");
    assert_eq!(body["messages"], json!([]));
    let durable = chat(&router, "proj_ai", "aic_durable", user_message("u0", "hi")).await;
    assert_eq!(durable.status, StatusCode::BAD_REQUEST, "{}", durable.text);
    assert!(durable.text.contains("Durable Object"), "{}", durable.text);

    let (status, deleted) = call(
        &router,
        Method::DELETE,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(
        deleted,
        json!({ "object": "ai_conversation", "id": churn, "deleted": true })
    );
    let (status, _) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{churn}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Another project's conversation is not found, even for a member of both.
    let (status, error) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/conversations/aic_foreign"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");

    // 3. A read-only question: tool call, result, answer, all saved in the AI SDK shapes.
    let cid = conversation_id(&router, "proj_ai").await;
    let first = chat(
        &router,
        "proj_ai",
        &cid,
        user_message("u1", "How is revenue doing this month?"),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    assert_eq!(
        first.headers.get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream"
    );
    assert_eq!(
        first.headers.get("x-vercel-ai-ui-message-stream").unwrap(),
        "v1"
    );
    assert!(first.done, "{}", first.text);
    let types = frame_types(&first.frames);
    assert_eq!(types.first(), Some(&"start"), "{types:?}");
    assert!(types.contains(&"start-step"), "{types:?}");
    assert!(types.contains(&"tool-input-available"), "{types:?}");
    assert!(types.contains(&"tool-output-available"), "{types:?}");
    assert!(types.contains(&"text-delta"), "{types:?}");
    assert!(types.contains(&"finish-step"), "{types:?}");
    assert_eq!(types.last(), Some(&"finish"), "{types:?}");
    let call_frame = first
        .frames
        .iter()
        .find(|frame| frame["type"] == "tool-input-available")
        .unwrap();
    assert_eq!(call_frame["toolName"], "get-metrics");
    assert_eq!(call_frame["input"], json!({}));
    assert!(text_of(&first.frames).contains("MRR is $1,234"));

    let (status, saved) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["title"], "How is revenue doing this month?");
    assert_eq!(saved["streaming"], false);
    assert_eq!(saved["last_stream"]["status"], "done");
    assert_eq!(saved["last_stream"]["error"], Value::Null);
    let messages = saved["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{saved}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["id"], "u1");
    assert_eq!(
        messages[0]["parts"],
        json!([{ "type": "text", "text": "How is revenue doing this month?" }])
    );
    assert_eq!(messages[1]["role"], "assistant");
    let tool = messages[1]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["type"] == "tool-get-metrics")
        .expect("the tool card is stored");
    assert_eq!(tool["state"], "output-available");
    assert_eq!(tool["input"], json!({}));
    assert_eq!(tool["output"]["mrr"], 1234);
    let saved_text = messages[1]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|part| part["type"] == "text")
        .map(|part| part["text"].as_str().unwrap())
        .collect::<String>();
    assert!(
        saved_text.contains("MRR is $1,234 with 56 active subscriptions and 7 trials. (demo data)"),
        "{saved_text}"
    );

    // The chunks are in the database, in stream order, and the stream is finished.
    let db = connect_ready(&url).await;
    let stream = db
        .query_one(
            "select id, status from ai_streams where conversation_id = $1 order by created_at desc limit 1",
            &[&cid],
        )
        .await
        .expect("a stream row");
    assert_eq!(stream.get::<_, String>("status"), "done");
    let chunks: i64 = db
        .query_one(
            "select count(*) as n from ai_stream_chunks where stream_id = $1",
            &[&stream.get::<_, String>("id")],
        )
        .await
        .unwrap()
        .get("n");
    assert!(chunks >= 7, "{chunks}");

    // A duplicate message id is refused, and so is an empty message.
    let duplicate = chat(&router, "proj_ai", &cid, user_message("u1", "again")).await;
    assert_eq!(
        duplicate.status,
        StatusCode::BAD_REQUEST,
        "{}",
        duplicate.text
    );
    let empty = chat(
        &router,
        "proj_ai",
        &cid,
        json!({ "trigger": "submit-message", "message": { "id": "u2", "role": "user", "parts": [{ "type": "text", "text": "  " }] } }),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.text);
    assert!(empty.text.contains("The message is empty."));

    // 4. A write waits for approval, runs once after Approve, and continues the same message.
    let grant = chat(
        &router,
        "proj_ai",
        &cid,
        user_message("u3", "Please grant pro to user_42"),
    )
    .await;
    assert_eq!(grant.status, StatusCode::OK, "{}", grant.text);
    let ask = grant
        .frames
        .iter()
        .find(|frame| frame["type"] == "tool-approval-request")
        .expect("an approval card");
    assert!(
        ask["toolCallId"]
            .as_str()
            .unwrap()
            .contains("grant_customer_entitlement"),
        "{ask}"
    );
    assert!(
        !grant
            .frames
            .iter()
            .any(|frame| frame["type"] == "tool-output-available")
    );
    let (_, awaiting) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    let answer = awaiting["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "assistant")
        .unwrap()
        .clone();
    let part = answer["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["type"] == "tool-grant-customer-entitlement")
        .unwrap();
    assert_eq!(part["state"], "approval-requested");
    assert_eq!(part["input"]["customer_id"], "user_42");
    assert_eq!(part["input"]["entitlement_id"], "pro");
    let approval_id = part["approval"]["id"].as_str().unwrap().to_owned();

    let mut approved = answer.clone();
    for part in approved["parts"].as_array_mut().unwrap() {
        if part["state"] == "approval-requested" {
            part["state"] = json!("approval-responded");
            part["approval"] = json!({ "id": approval_id, "approved": true });
        }
    }
    let second = chat(
        &router,
        "proj_ai",
        &cid,
        json!({ "trigger": "submit-message", "message": approved }),
    )
    .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text);
    assert!(
        second
            .frames
            .iter()
            .any(|frame| frame["type"] == "tool-output-available"),
        "{}",
        second.text
    );
    assert!(text_of(&second.frames).contains("Done."));
    let (_, continued) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    let messages = continued["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4, "{continued}");
    let continued_answer = &messages[3];
    assert_eq!(continued_answer["role"], "assistant");
    let part = continued_answer["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["type"] == "tool-grant-customer-entitlement")
        .unwrap();
    assert_eq!(part["state"], "output-available");
    assert_eq!(part["output"]["id"], "user_42");

    // Sending the same answer again finds nothing left to approve.
    let replay = chat(
        &router,
        "proj_ai",
        &cid,
        json!({ "trigger": "submit-message", "message": approved }),
    )
    .await;
    assert_eq!(replay.status, StatusCode::BAD_REQUEST, "{}", replay.text);
    assert!(replay.text.contains("Nothing is waiting for approval"));

    // 5. Lock (423), Stop, stale streams and resume.
    let locked = conversation_id(&router, "proj_ai").await;
    let now = ts(NOW);
    db.execute(
        "insert into ai_streams (id, conversation_id, status, created_at, updated_at) values ('ais_lock', $1, 'streaming', $2, $2)",
        &[&locked, &now],
    )
    .await
    .unwrap();
    let busy = chat(&router, "proj_ai", &locked, user_message("u9", "hi")).await;
    assert_eq!(busy.status, StatusCode::LOCKED, "{}", busy.text);
    assert_eq!(busy.frames.first(), None, "a 423 is a JSON error, not SSE");
    let (status, stopped) = call(
        &router,
        Method::POST,
        &path("proj_ai", &format!("ai/conversations/{locked}/stop")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["stopped"], true);
    let status_row: String = db
        .query_one("select status from ai_streams where id = 'ais_lock'", &[])
        .await
        .unwrap()
        .get("status");
    assert_eq!(status_row, "stopped");
    let (_, no_stream) = call(
        &router,
        Method::POST,
        &path("proj_ai", &format!("ai/conversations/{locked}/stop")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(no_stream["stopped"], false);

    // A stream that stopped moving is interrupted and the conversation is usable again.
    let stale = conversation_id(&router, "proj_ai").await;
    db.execute(
        "insert into ai_streams (id, conversation_id, status, created_at, updated_at) values ('ais_stale', $1, 'streaming', $2, $2)",
        &[&stale, &(now - chrono::Duration::seconds(120))],
    )
    .await
    .unwrap();
    let (_, stale_view) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{stale}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(stale_view["streaming"], false);
    assert_eq!(stale_view["last_stream"]["status"], "interrupted");
    assert!(
        stale_view["last_stream"]["error"]
            .as_str()
            .unwrap()
            .contains("stopped before it finished")
    );
    let after_stale = chat(&router, "proj_ai", &stale, user_message("u10", "hello")).await;
    assert_eq!(after_stale.status, StatusCode::OK, "{}", after_stale.text);

    // Resume: 204 without an answer, and the stored chunks (then DONE) for a seeded streaming one.
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{stale}/stream")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let resumable = conversation_id(&router, "proj_ai").await;
    db.execute(
        "insert into ai_streams (id, conversation_id, status, created_at, updated_at) values ('ais_resume', $1, 'streaming', $2, $2)",
        &[&resumable, &now],
    )
    .await
    .unwrap();
    let chunks = [
        json!({ "type": "start", "messageId": "msg_1" }),
        json!({ "type": "start-step" }),
        json!({ "type": "text-start", "id": "text-0" }),
        json!({ "type": "text-delta", "id": "text-0", "delta": "half an " }),
    ];
    for (index, chunk) in chunks.iter().enumerate() {
        db.execute(
            "insert into ai_stream_chunks (stream_id, seq, chunk) values ('ais_resume', $1, $2)",
            &[&(index as i32), chunk],
        )
        .await
        .unwrap();
    }
    let request = Request::builder()
        .method(Method::GET)
        .uri(path(
            "proj_ai",
            &format!("ai/conversations/{resumable}/stream"),
        ))
        .header(header::COOKIE, ADMIN)
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream"
    );
    let text = String::from_utf8_lossy(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .into_owned();
    let (frames, done) = parse_sse(&text);
    assert!(done, "{text}");
    assert_eq!(frames, chunks.to_vec(), "{text}");

    // 6. @ mentions.
    let (status, customers) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/mentions?q=wr"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{customers}");
    assert_eq!(
        customers["items"],
        json!([{ "type": "customer", "id": "wren_ios", "label": "wren_ios", "detail": "Customer" }])
    );
    let (_, charts) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/mentions?q=mrr"),
        Some(ADMIN),
        None,
    )
    .await;
    assert!(
        charts["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "chart" && item["id"] == "mrr" && item["label"] == "MRR"),
        "{charts}"
    );
    let (_, offerings) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/mentions?q=default"),
        Some(ADMIN),
        None,
    )
    .await;
    assert!(
        offerings["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "offering"
                && item["id"] == "off_ai_default"
                && item["detail"] == "Offering · Default · current"),
        "{offerings}"
    );

    // A mention's metadata is stored as sent (the context is loaded per turn, not persisted).
    let mention_cid = conversation_id(&router, "proj_ai").await;
    let mentioned = chat(
        &router,
        "proj_ai",
        &mention_cid,
        json!({
            "trigger": "submit-message",
            "message": {
                "id": "m1", "role": "user",
                "parts": [{ "type": "text", "text": "What changed? @MRR" }],
                "metadata": { "mentions": [{
                    "type": "chart", "id": "mrr", "label": "MRR",
                    "params": { "resolution": "week", "currency": "EUR", "limit_num_segments": "999" }
                }] }
            }
        }),
    )
    .await;
    assert_eq!(mentioned.status, StatusCode::OK, "{}", mentioned.text);
    let (_, mentioned_view) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{mention_cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(
        mentioned_view["messages"][0]["metadata"]["mentions"],
        json!([{
            "type": "chart", "id": "mrr", "label": "MRR",
            "params": { "resolution": "week", "currency": "EUR", "limit_num_segments": "999" }
        }]),
        "{mentioned_view}"
    );
    assert!(
        !mentioned_view["messages"][0]
            .to_string()
            .contains("Context the user attached"),
        "the loaded context is not stored"
    );

    // 7. File uploads: an image is kept, read back and never served as text; a .storekit is parsed.
    let png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3];
    let request = Request::builder()
        .method(Method::POST)
        .uri(path("proj_ai", "ai/files?name=shot.png"))
        .header(header::COOKIE, ADMIN)
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(png.clone()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let file: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(file["object"], "ai_file");
    assert_eq!(file["media_type"], "image/png");
    assert_eq!(file["size"], png.len());
    assert_eq!(
        file["url"],
        format!(
            "/v2/projects/proj_ai/ai/files/{}",
            file["id"].as_str().unwrap()
        )
    );
    let request = Request::builder()
        .method(Method::GET)
        .uri(file["url"].as_str().unwrap())
        .header(header::COOKIE, ADMIN)
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        response.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), png.as_slice());

    // An image cannot be read as text, and another project cannot see the file.
    let (status, error) = call(
        &router,
        Method::GET,
        &format!("{}?format=text", file["url"].as_str().unwrap()),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["param"], "format");
    let (status, error) = call(
        &router,
        Method::GET,
        &path(
            "proj_other",
            &format!("ai/files/{}", file["id"].as_str().unwrap()),
        ),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");

    // Unsupported content types, a body that is not the image it claims, and an empty file.
    for (name, content_type, bytes, expected) in [
        ("x.svg", "image/svg+xml", b"<svg/>".to_vec(), "content-type"),
        ("fake.png", "image/png", vec![1, 2, 3, 4], "body"),
        ("empty.png", "image/png", Vec::new(), "body"),
    ] {
        let request = Request::builder()
            .method(Method::POST)
            .uri(path("proj_ai", &format!("ai/files?name={name}")))
            .header(header::COOKIE, ADMIN)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(bytes))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["param"], expected, "{name}: {body}");
    }

    let storekit = br#"{"products":[{"productID":"com.example.pro.monthly","referenceName":"Pro monthly","type":"RecurringSubscription","price":9.99,"recurringSubscriptionPeriod":"P1M"}]}"#;
    let request = Request::builder()
        .method(Method::POST)
        .uri(path("proj_ai", "ai/files?name=Scanner.storekit"))
        .header(header::COOKIE, ADMIN)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(&storekit[..]))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let sk: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(sk["media_type"], "application/x-storekit+json");
    assert_eq!(
        sk["storekit"]["products"][0]["productId"],
        "com.example.pro.monthly"
    );
    let (status, parsed) = call(
        &router,
        Method::GET,
        &format!("{}?format=storekit", sk["url"].as_str().unwrap()),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{parsed}");
    assert_eq!(parsed["object"], "ai_file_storekit");
    assert_eq!(parsed["storekit"]["products"][0]["duration"], "P1M");
    let request = Request::builder()
        .method(Method::POST)
        .uri(path("proj_ai", "ai/files?name=bad.storekit"))
        .header(header::COOKIE, ADMIN)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from("{}"))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 8. The exact UI message stream of a scripted model.
    let scripted = scripted_runtime();
    let scripted_router = assistant_router(&url, Some(scripted));
    let cid = conversation_id(&scripted_router, "proj_ai").await;
    let stream = chat(
        &scripted_router,
        "proj_ai",
        &cid,
        user_message("s1", "hello"),
    )
    .await;
    assert_eq!(stream.status, StatusCode::OK, "{}", stream.text);
    assert_eq!(
        stream.frames,
        vec![
            json!({ "type": "start", "messageId": stream.frames[0]["messageId"].clone() }),
            json!({ "type": "start-step" }),
            json!({ "type": "text-start", "id": "text-0" }),
            json!({ "type": "text-delta", "id": "text-0", "delta": "Hello " }),
            json!({ "type": "text-delta", "id": "text-0", "delta": "there." }),
            json!({ "type": "text-end", "id": "text-0" }),
            json!({ "type": "finish-step" }),
            json!({ "type": "finish", "finishReason": "stop" }),
        ]
    );
    assert_eq!(text_of(&stream.frames), "Hello there.");
    let (_, saved) = call(
        &scripted_router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(
        saved["messages"][1],
        json!({
            "id": stream.frames[0]["messageId"],
            "role": "assistant",
            "parts": [{ "type": "text", "text": "Hello there." }]
        })
    );

    // The approvals route records a decision without resending the whole message.
    let cid = conversation_id(&router, "proj_ai").await;
    let ask = chat(
        &router,
        "proj_ai",
        &cid,
        user_message("u20", "grant pro to user_7"),
    )
    .await;
    let approval = ask
        .frames
        .iter()
        .find(|frame| frame["type"] == "tool-approval-request")
        .expect("an approval card");
    let approval_id = approval["approvalId"].as_str().unwrap().to_owned();
    let (status, decided) = call(
        &router,
        Method::POST,
        &path("proj_ai", &format!("ai/conversations/{cid}/approve")),
        Some(ADMIN),
        Some(json!({ "approval_id": approval_id, "approved": false, "reason": "not now" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(decided["object"], "ai_approval");
    assert_eq!(decided["status"], "denied");
    let (_, view) = call(
        &router,
        Method::GET,
        &path("proj_ai", &format!("ai/conversations/{cid}")),
        Some(ADMIN),
        None,
    )
    .await;
    let decided_part = view["messages"][1]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["approval"]["id"] == approval_id.as_str())
        .expect("the approval part");
    assert_eq!(decided_part["state"], "approval-responded");
    assert_eq!(decided_part["approval"]["approved"], false);
    assert_eq!(decided_part["approval"]["reason"], "not now");

    // 9. Auth and malformed input.
    for (method, route) in [
        (Method::GET, "ai"),
        (Method::GET, "ai/conversations"),
        (Method::POST, "ai/conversations"),
    ] {
        let (status, _) = call(&router, method, &path("proj_ai", route), None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
    }
    let request = Request::builder()
        .method(Method::POST)
        .uri(path("proj_ai", "ai/conversations"))
        .header(header::COOKIE, ADMIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["type"], "invalid_request");

    // A developer cannot change the AI setting either.
    let (status, _) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/settings"),
        Some(DEV),
        Some(json!({ "access": "read_only" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A file part pointing outside this project's uploads is refused.
    let bad = chat(
        &router,
        "proj_ai",
        &conversation_id(&router, "proj_ai").await,
        json!({
            "trigger": "submit-message",
            "message": { "id": "f1", "role": "user", "parts": [
                { "type": "text", "text": "look" },
                { "type": "file", "url": "https://evil.example/x.png", "mediaType": "image/png" }
            ] }
        }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.text);
    assert!(bad.text.contains("Attach files with POST /ai/files first."));
}

/// The `.storekit` parser, the first-sale card, and AI growth insights: the extras the dashboard's
/// AI page reads.
#[tokio::test]
async fn ai_extras_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the assistant");
    drop(client);
    let client = connect_ready(&url).await;

    let router = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_assistant_runtime(Some(AssistantRuntime::demo()))
            .with_api_url(Some("https://up.vocostar.com".to_owned())),
    );
    let no_model = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_api_url(Some("https://up.vocostar.com".to_owned())),
    );

    // ---- POST /ai/storekit: the raw file, parsed ---------------------------------------------
    let storekit = json!({
        "identifier": "ABC",
        "nonRenewingSubscriptions": [],
        "products": [{
            "displayPrice": "2.99",
            "familyShareable": false,
            "internalID": "1",
            "localizations": [{"description": "Coins", "displayName": "Coins", "locale": "en_US"}],
            "productID": "coins_100",
            "referenceName": "100 Coins",
            "type": "Consumable"
        }],
        "settings": {},
        "subscriptionGroups": [{
            "id": "G1",
            "localizations": [],
            "name": "Pro",
            "subscriptions": [{
                "adHocOffers": [],
                "codeOffers": [],
                "displayPrice": "9.99",
                "familyShareable": false,
                "groupNumber": 1,
                "internalID": "2",
                "introductoryOffer": null,
                "localizations": [{"description": "Pro", "displayName": "Pro", "locale": "en_US"}],
                "productID": "pro_monthly",
                "recurringSubscriptionPeriod": "P1M",
                "referenceName": "Pro Monthly",
                "subscriptionGroupID": "G1",
                "type": "RecurringSubscription"
            }]
        }],
        "version": {"major": 4, "minor": 0}
    });
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path("proj_ai", "ai/storekit"))
                .header(header::COOKIE, ADMIN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(storekit.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["object"], "storekit_config");
    assert_eq!(body["formatVersion"], 4.0);
    let products = body["products"].as_array().expect("products");
    assert_eq!(products.len(), 2);
    assert_eq!(products[0]["productId"], "coins_100");
    assert_eq!(products[0]["type"], "consumable");
    assert_eq!(products[1]["productId"], "pro_monthly");
    assert_eq!(products[1]["type"], "subscription");
    assert_eq!(products[1]["duration"], "P1M");
    assert_eq!(products[1]["group"], "Pro");

    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/storekit"),
        Some(ADMIN),
        Some(json!({ "nope": true })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "This is not a StoreKit configuration file: it has no products, subscriptionGroups or \
         nonRenewingSubscriptions."
    );

    // ---- GET /ai/first_sale: the saved card, its public links and the dismissal -----------------
    client
        .execute(
            "insert into ai_share_cards (id, project_id, kind, data) values ($1, 'proj_ai', \
             'first_sale', $2)",
            &[
                &"fs_abcdefghijklmnopqrstuv",
                &json!({
                    "project_name": "Scanner",
                    "product": "pro_monthly",
                    "store": "app_store",
                    "country": "US",
                    "amount": 9.99,
                    "currency": "USD",
                    "revenue_usd": 9.99,
                    "purchased_at": 1788000000000_i64
                }),
            ],
        )
        .await
        .expect("first-sale card");
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/first_sale"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "first_sale");
    assert_eq!(body["card"]["id"], "fs_abcdefghijklmnopqrstuv");
    assert_eq!(body["card"]["project_name"], "Scanner");
    assert_eq!(
        body["card"]["share_url"],
        "https://up.vocostar.com/share/first-sale/fs_abcdefghijklmnopqrstuv"
    );
    assert_eq!(body["card"]["dismissed"], false);
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/first_sale/dismiss"),
        Some(VIEWER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        "Your role in this project (viewer) does not allow this. Ask a project admin."
    );
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/first_sale/dismiss"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"object": "first_sale", "dismissed": true}));
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/first_sale"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["card"]["dismissed"], true);

    // ---- GET /ai/insights: nothing yet, then a ready week --------------------------------------
    let (status, body) = call(
        &no_model,
        Method::GET,
        &path("proj_ai", "ai/insights"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "ai_insights");
    assert_eq!(body["available"], false);
    assert_eq!(body["reason"], "No model is configured on this server.");
    assert_eq!(body["week"], "2026-08-31");
    assert_eq!(body["status"], "none");
    assert_eq!(body["insights"], json!([]));
    assert_eq!(body["can_refresh"], false);
    assert_eq!(
        body["digest"],
        json!({"available": false, "subscribed": true})
    );

    client
        .execute(
            "insert into ai_insights (project_id, week, status, insights, provider, model, \
                generated_at) values ('proj_ai', '2026-08-31', 'ready', $1, 'Fake', \
                'fake/assistant-model', $2)",
            &[
                &json!([{"title": "Trials convert", "finding": "A finding.", "recommendation": "Do this."}]),
                &ts("2026-09-01T11:30:00Z"),
            ],
        )
        .await
        .expect("insight row");
    let (status, body) = call(
        &router,
        Method::GET,
        &path("proj_ai", "ai/insights"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["available"], true);
    assert_eq!(body["reason"], Value::Null);
    assert_eq!(body["status"], "ready");
    assert_eq!(body["insights_week"], "2026-08-31");
    assert_eq!(body["stale"], false);
    assert_eq!(body["generated_at"], json!(1788262200000_i64));
    assert_eq!(body["provider"], "Fake");
    assert_eq!(body["model"], "fake/assistant-model");
    assert_eq!(body["insights"][0]["title"], "Trials convert");
    assert_eq!(body["can_refresh"], true);
    assert_eq!(
        body["digest"],
        json!({"available": false, "subscribed": true})
    );

    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/insights/refresh"),
        Some(VIEWER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        "Your role in this project (viewer) does not allow this. Ask a project admin."
    );
    // Written less than an hour ago.
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_ai", "ai/insights/refresh"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body["message"],
        "These insights were written less than an hour ago. Refresh again later."
    );
    // Without a model, the status route already says so; a refresh is a 503 setup error.
    let (status, body) = call(
        &no_model,
        Method::POST,
        &path("proj_ai", "ai/insights/refresh"),
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("FullRevenue AI is not set up on this server.")
    );
}

fn assistant_router(url: &str, runtime: Option<AssistantRuntime>) -> Router {
    fr_api::router_with_state(AppState::with_clock(url, ts(NOW)).with_assistant_runtime(runtime))
}

/// A model that answers "Hello there." in two deltas, so the frames can be asserted exactly.
fn scripted_runtime() -> AssistantRuntime {
    let bytes = vec![
        b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n".to_vec(),
        b"data: {\"choices\":[{\"delta\":{\"content\":\"there.\"}}]}\n\n".to_vec(),
        b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n".to_vec(),
    ];
    let transport = Arc::new(ScriptedTransport::new().then_bytes(bytes));
    let executor = Arc::new(ScriptedExecutor::new());
    AssistantRuntime {
        provider: "Fake".to_owned(),
        model: demo_model(),
        transport: transport as Arc<dyn fr_assistant::TransportHandle>,
        executor: Some(executor as Arc<dyn fr_assistant::ExecutorHandle>),
        tools: demo_tools() as Vec<ToolSpec>,
        caps: AssistantCaps::default(),
    }
}
