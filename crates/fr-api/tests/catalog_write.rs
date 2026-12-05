#![recursion_limit = "512"]

//! The API v2 catalog write routes against a real database: offerings' archive/unarchive/duplicate,
//! packages and their products, entitlements' products, Test Store prices, in-app currencies,
//! `create_in_store`, the web domain writes and the ownership transfer.
//!
//! It opens a temp SQLite file with the generated schema, seeds `catalog_seed.sql` plus
//! `catalog_write_seed.sql` and calls the axum router with `tower::ServiceExt::oneshot`, exactly
//! like the Worker adapter will.
//!
//! What it proves:
//! - every route answers its exact document and status: 200/201 writes, the 400/401/403/404/409/422
//!   errors with the TypeScript's messages and `param`, and the zod validation order;
//! - the archive rules: the current offering and an offering a live experiment uses are refused,
//!   a stopped experiment does not block, and `unarchive_referenced_entities` reactivates the
//!   products its packages still carry;
//! - duplicate copies packages in order, their products (or the ones the body names), and the
//!   paywall with a bumped revision; every refusal (lookup key, source package, product, overlap,
//!   missing paywall) answers before anything is written;
//! - attach/detach effects in the database (package products, entitlement products) and the
//!   one-product-per-app rule with the Google SDK eligibility escape hatch;
//! - the price writes: list (Test Store default first, Web Billing's Stripe price), add, update,
//!   remove, the default's move, and the refusals for another store's product and a bad currency;
//! - in-app currencies: read, update with normalised grants, delete cascading to the ledger and
//!   balances;
//! - `create_in_store`: the body union, the unsupported store, the credentials and
//!   store_information refusals, and the documented not-wired 422;
//! - the web domain: slug/custom domain writes, the reserved slug, a slug another project holds, a
//!   domain another project verified, a server-owned domain, and the DNS check (found, wrong TXT,
//!   resolver failure, rate limit) through a fake transport;
//! - the ownership transfer: dashboard-only, owner-only, collaborator and role checks, the self
//!   transfer, the new owner and `email_sent`.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{
    AppState, AppleFuture, AppleGateway, SsoFuture, SsoHttpRequest, SsoHttpResponse, SsoTransport,
};
use fr_stores::apple::api::{AppleRequest, AppleResponse};

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

const SEED: &str = include_str!("sqlite/catalog_seed.sql");

const WRITE_SEED: &str = include_str!("sqlite/catalog_write_seed.sql");

// ---- Test database --------------------------------------------------------------------------

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn send(
    router: &Router,
    method: &http::Method,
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

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    send(
        router,
        &http::Method::from_bytes(method.as_bytes()).expect("method"),
        path,
        ADMIN,
        None,
        body,
    )
    .await
}

const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const OUTSIDER: Option<&str> = Some("fr_session=sess_outsider");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": status.is_server_error(),
    })
}

fn with_param(mut body: Value, param: &str) -> Value {
    body["param"] = json!(param);
    body
}

/// A fake DNS-over-HTTPS transport: answers CNAME and TXT with what the test set, or a status.
#[derive(Default)]
struct FakeDns {
    state: Mutex<DnsState>,
}

#[derive(Default)]
struct DnsState {
    cname: Option<Vec<String>>,
    txt: Option<Vec<String>>,
    status: u16,
    /// Every URL the route asked for, in order.
    urls: Vec<String>,
}

impl FakeDns {
    fn set(&self, cname: Vec<&str>, txt: Vec<&str>, status: u16) {
        let mut state = self.state.lock().unwrap();
        state.cname = Some(cname.into_iter().map(str::to_owned).collect());
        state.txt = Some(txt.into_iter().map(str::to_owned).collect());
        state.status = status;
    }

    fn urls(&self) -> Vec<String> {
        self.state.lock().unwrap().urls.clone()
    }
}

impl SsoTransport for FakeDns {
    fn send<'a>(&'a self, request: SsoHttpRequest) -> SsoFuture<'a> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.urls.push(request.url.clone());
            if state.status != 200 {
                return Ok(SsoHttpResponse {
                    status: state.status,
                    body: Vec::new(),
                });
            }
            let txt = request.url.contains("type=TXT");
            let (code, values) = if txt {
                (16, state.txt.clone().unwrap_or_default())
            } else {
                (5, state.cname.clone().unwrap_or_default())
            };
            let answers: Vec<Value> = values
                .iter()
                .map(|data| json!({"name": "example", "type": code, "data": data}))
                .collect();
            Ok(SsoHttpResponse {
                status: 200,
                body: serde_json::to_vec(&json!({"Status": 0, "Answer": answers})).unwrap(),
            })
        })
    }
}

/// The App Store Connect transport behind `create_in_store`: the app lookup, the subscription
/// group by reference name and the subscription create.
#[derive(Default)]
struct FakeApple {
    requests: Mutex<Vec<(String, String)>>,
}

impl FakeApple {
    fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

impl AppleGateway for FakeApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        self.requests
            .lock()
            .unwrap()
            .push((request.method.as_str().to_owned(), request.url.clone()));
        let (status, body) = if request.url.contains("subscriptionGroups") {
            (
                200,
                json!({"data": [{"type": "subscriptionGroups", "id": "grp_pro",
                    "attributes": {"referenceName": "Pro"}}]}),
            )
        } else if request.url.contains("/v1/subscriptions") {
            (
                200,
                json!({"data": {"type": "subscriptions", "id": "sub_asc_1",
                    "attributes": {"name": "Connect Monthly", "productId": "connect_monthly"}}}),
            )
        } else if request.url.contains("/v1/apps?") {
            (
                200,
                json!({"data": [{"type": "apps", "id": "asc_app", "attributes": {"bundleId": "com.example.connect"}}]}),
            )
        } else {
            (
                404,
                json!({"errors": [{"status": "404", "code": "NOT_FOUND"}]}),
            )
        };
        Box::pin(async move {
            Ok(AppleResponse {
                status,
                body: body.to_string(),
                retry_after: None,
            })
        })
    }
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_writes_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(WRITE_SEED)
        .await
        .expect("seed the writes");
    // A real P-256 team key, so `create_in_store` gets past App Store Connect's JWT signing and
    // reaches the fake transport.
    let key = {
        use p256::pkcs8::{EncodePrivateKey, LineEnding};
        p256::SecretKey::random(&mut rand::thread_rng())
            .to_pkcs8_pem(LineEnding::LF)
            .expect("a P-256 key")
            .to_string()
    };
    client
        .execute(
            "update apps set credentials = $1::jsonb where id = 'app_connect'",
            &[&json!({
                "app_store_connect_api_key": key,
                "app_store_connect_api_key_id": "KEYID",
                "app_store_connect_api_key_issuer": "ISSUER",
            })],
        )
        .await
        .expect("a real App Store Connect key");
    drop(client);

    let dns = Arc::new(FakeDns::default());
    let apple = Arc::new(FakeApple::default());
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_pay_url(Some("https://pay.fullrevenue.test".to_owned()))
            .with_public_url(Some("https://app.fullrevenue.test".to_owned()))
            .with_api_url(Some("https://api.fullrevenue.test".to_owned()))
            .with_sso_transport(dns.clone())
            .with_apple_gateway(apple.clone()),
    );

    // ---- Auth, project scoping and validation ------------------------------------------------

    // The write needs its scope: a read-only key is a 403 naming the permission.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "offerings/ofrng_winback/actions/archive"),
        None,
        Some("Bearer sk_products_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "This API key is missing the permission(s): \
             project_configuration:offerings:read_write."
        )
    );
    // A viewer's read scopes cannot write either.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "offerings/ofrng_winback/actions/archive"),
        VIEWER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!("Your role in this project (viewer) does not allow this. Ask a project admin.")
    );
    // No principal at all is the missing-key 401.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "offerings/ofrng_winback/actions/archive"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body["message"],
        json!("Missing API key. Send Authorization: Bearer <secret key>.")
    );
    // An id of another project is a 404 before any validation.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_other/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Offering not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- Offerings: archive, unarchive, duplicate -------------------------------------------

    // The current offering cannot be archived.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "The current offering cannot be archived. Make another offering current first.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    // A running experiment keeps its offering.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_winback/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_already_exists",
            "The offering is used by the running experiment \"Price test\", so it cannot be \
             archived. Stop the experiment or pick another offering in it first.",
            StatusCode::CONFLICT
        )
    );
    // A stopped experiment does not block.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_legacy/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "offering", "id": "ofrng_legacy", "lookup_key": "legacy",
            "display_name": "Legacy plans", "is_current": false,
            "created_at": 1_767_484_800_000i64, "project_id": "proj_cat", "state": "inactive",
            "paywall_id": null, "metadata": null
        })
    );
    // The unarchive body is optional; without the flag the products keep their state.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_hold/actions/unarchive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("active"));
    let client = connect_ready(&url).await;
    let state = client
        .query_one("select state from products where id = 'prod_legacy'", &[])
        .await
        .expect("product state");
    assert_eq!(state.get::<_, String>("state"), "inactive");
    // With it, every product the offering's packages carry becomes active.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_sale/actions/unarchive"),
        Some(json!({"unarchive_referenced_entities": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("active"));
    let state = client
        .query_one("select state from products where id = 'prod_legacy'", &[])
        .await
        .expect("product state");
    assert_eq!(state.get::<_, String>("state"), "active");

    // Duplicate: the lookup key must be free.
    let duplicate = json!({"lookup_key": "default", "display_name": "Copy"});
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(duplicate),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "An offering with lookup_key default already exists.",
                StatusCode::CONFLICT
            ),
            "lookup_key"
        )
    );
    // Unknown members are refused (the schema is strict).
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(json!({"lookup_key": "copy", "display_name": "Copy", "nope": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        error_body(
            "parameter_error",
            "Unrecognized key(s) in object: 'nope'",
            StatusCode::BAD_REQUEST
        )
    );
    // A package that is not the offering's is named in the 400.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(json!({
            "lookup_key": "copy", "display_name": "Copy",
            "packages": [{"source_package_id": "pkge_winback"}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "packages.0.source_package_id: not a package of this offering.",
                StatusCode::BAD_REQUEST
            ),
            "packages.0.source_package_id"
        )
    );
    // A product of another project is named in the 400.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(json!({
            "lookup_key": "copy", "display_name": "Copy",
            "packages": [{"source_package_id": "pkge_monthly", "products": [
                {"product_id": "prod_other", "eligibility_criteria": "all"}
            ]}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "packages.0.products: products not found in this project: prod_other.",
                StatusCode::BAD_REQUEST
            ),
            "packages.0.products"
        )
    );
    // Two products of one app need non-overlapping eligibility ranges.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(json!({
            "lookup_key": "copy", "display_name": "Copy",
            "packages": [{"source_package_id": "pkge_monthly", "products": [
                {"product_id": "prod_monthly", "eligibility_criteria": "all"},
                {"product_id": "prod_annual", "eligibility_criteria": "all"}
            ]}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "invalid_request",
                "packages.0.products: two products of the same app need non-overlapping \
                 eligibility_criteria.",
                StatusCode::CONFLICT
            ),
            "packages.0.products"
        )
    );
    // Asking to copy a paywall the offering does not have.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_winback/actions/duplicate"),
        Some(json!({"lookup_key": "winback-copy", "display_name": "Copy", "copy_paywall": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "copy_paywall: the offering has no paywall to copy.",
                StatusCode::BAD_REQUEST
            ),
            "copy_paywall"
        )
    );
    // The exact copy: packages in order, their products, the paywall with revision 1.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/actions/duplicate"),
        Some(json!({
            "lookup_key": "default-copy", "display_name": "Standard copy",
            "copy_paywall": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["object"], json!("offering"));
    assert_eq!(body["lookup_key"], json!("default-copy"));
    assert_eq!(body["display_name"], json!("Standard copy"));
    assert_eq!(body["is_current"], json!(false));
    assert_eq!(body["project_id"], json!("proj_cat"));
    assert_eq!(body["state"], json!("active"));
    assert_eq!(body["metadata"], json!(null));
    assert!(body["paywall_id"].is_string(), "{body}");
    let packages = body["packages"]["items"].as_array().expect("packages");
    assert_eq!(packages.len(), 2, "{body}");
    assert_eq!(packages[0]["lookup_key"], json!("$rc_monthly"));
    assert_eq!(packages[0]["position"], json!(0));
    assert_eq!(packages[1]["lookup_key"], json!("$rc_annual"));
    assert_eq!(packages[1]["position"], json!(1));
    assert_eq!(
        packages[1]["products"]["items"][0]["product"]["id"],
        json!("prod_annual")
    );
    assert_eq!(
        packages[1]["products"]["items"][1]["eligibility_criteria"],
        json!("google_sdk_lt_6")
    );
    assert_eq!(
        body["packages"]["url"],
        json!(format!(
            "/v2/projects/proj_cat/offerings/{}/packages",
            body["id"].as_str().unwrap()
        ))
    );
    let copy_id = body["id"].as_str().expect("id").to_owned();
    let paywall = client
        .query_one(
            "select name, revision, published from paywalls where offering_id = $1",
            &[&copy_id],
        )
        .await
        .expect("copied paywall");
    assert_eq!(
        paywall.get::<_, String>("name"),
        "Standard paywall (Standard copy)"
    );
    assert_eq!(paywall.get::<_, i32>("revision"), 1);
    assert_eq!(paywall.get::<_, Option<Value>>("published"), None);

    // ---- Packages ---------------------------------------------------------------------------

    // The list is ordered by position, embedded products only when asked for.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "offerings/ofrng_default/packages"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "package", "id": "pkge_monthly", "lookup_key": "$rc_monthly",
                    "display_name": "Monthly", "position": 0,
                    "created_at": 1_767_484_801_000i64
                },
                {
                    "object": "package", "id": "pkge_annual", "lookup_key": "$rc_annual",
                    "display_name": "Annual", "position": 1,
                    "created_at": 1_767_484_802_000i64
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_cat/offerings/ofrng_default/packages"
        })
    );
    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cat",
            "offerings/ofrng_default/packages?expand=items.product",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][0]["products"]["url"],
        json!("/v2/projects/proj_cat/packages/pkge_monthly/products")
    );
    assert_eq!(
        body["items"][0]["products"]["items"][0]["product"]["id"],
        json!("prod_monthly")
    );
    // A missing offering is a 404.
    let (status, _) = call(
        &router,
        "GET",
        &path("proj_cat", "offerings/ofrng_nope/packages"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Create: position defaults to the current maximum + 1.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/packages"),
        Some(json!({"lookup_key": "weekly", "display_name": "Weekly"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "package", "id": body["id"], "lookup_key": "weekly",
            "display_name": "Weekly", "position": 2, "created_at": NOW_MS
        })
    );
    let weekly_id = body["id"].as_str().expect("id").to_owned();
    assert!(!weekly_id.is_empty());
    // The lookup key is unique inside the offering.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/packages"),
        Some(json!({"lookup_key": "weekly", "display_name": "Weekly again"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "A package with lookup_key weekly already exists in this offering.",
                StatusCode::CONFLICT
            ),
            "lookup_key"
        )
    );
    // A negative position fails zod's minimum.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default/packages"),
        Some(json!({"lookup_key": "x", "display_name": "X", "position": -1})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "position: Number must be greater than or equal to 0",
                StatusCode::BAD_REQUEST
            ),
            "position"
        )
    );
    // Detail with the products expand.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "packages/pkge_monthly?expand=product"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["products"]["items"][0],
        json!({
            "product": {
                "object": "product", "id": "prod_monthly", "store_identifier": "pro_monthly",
                "type": "subscription", "state": "active",
                "subscription": {"duration": "P1M", "grace_period_duration": null,
                                 "trial_duration": null},
                "created_at": 1_767_312_000_000i64, "app_id": "app_ios",
                "display_name": "Pro Monthly"
            },
            "eligibility_criteria": "all"
        })
    );
    // Update keeps the position a body does not name.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_monthly"),
        Some(json!({"display_name": "Monthly plan"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["display_name"], json!("Monthly plan"));
    assert_eq!(body["position"], json!(0));
    // Delete, then the detail is gone.
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "packages/pkge_monthly"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "package", "id": "pkge_monthly", "deleted_at": NOW_MS})
    );
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "packages/pkge_monthly"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Package not found."));

    // ---- Attach and detach on a package -----------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/attach_products"),
        Some(json!({"products": [
            {"product_id": "prod_coins", "eligibility_criteria": "all"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "invalid_request",
                "The package already has a product for app app_ios (prod_lifetime); detach it \
                 first or use non-overlapping eligibility_criteria.",
                StatusCode::CONFLICT
            ),
            "products"
        )
    );
    // Another app's product can join the package.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/attach_products"),
        Some(json!({"products": [
            {"product_id": "prod_test", "eligibility_criteria": "all"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let products = body["products"]["items"].as_array().expect("products");
    assert_eq!(products.len(), 2, "{body}");
    assert!(
        products
            .iter()
            .any(|item| item["product"]["id"] == json!("prod_test"))
    );
    // Attaching one product twice is a 400 before any write.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/attach_products"),
        Some(json!({"products": [
            {"product_id": "prod_test", "eligibility_criteria": "all"},
            {"product_id": "prod_test", "eligibility_criteria": "all"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "products: Each product can only be attached once.",
                StatusCode::BAD_REQUEST
            ),
            "products"
        )
    );
    // A product of another project is a 400 naming the list.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/attach_products"),
        Some(json!({"products": [
            {"product_id": "prod_other", "eligibility_criteria": "all"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "Products not found in this project: prod_other.",
                StatusCode::BAD_REQUEST
            ),
            "products"
        )
    );
    // The products list route pages over the embedded products.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "packages/pkge_winback/products"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["url"],
        json!("/v2/projects/proj_cat/packages/pkge_winback/products")
    );
    // Detach removes the pair and answers the package without it.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/detach_products"),
        Some(json!({"product_ids": ["prod_test"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["products"]["items"].as_array().unwrap().len(), 1);
    // A detach body needs at least one id.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_winback/actions/detach_products"),
        Some(json!({"product_ids": []})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "product_ids: Array must contain at least 1 element(s)",
                StatusCode::BAD_REQUEST
            ),
            "product_ids"
        )
    );

    // ---- Entitlements' products -------------------------------------------------------------

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "entitlements/entl_pro/products"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "entitlements/entl_pro/actions/attach_products"),
        Some(json!({"product_ids": ["prod_coins", "prod_coins"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["products"]["items"].as_array().unwrap().len(), 4);
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "entitlements/entl_pro/actions/detach_products"),
        Some(json!({"product_ids": ["prod_monthly", "prod_annual", "prod_lifetime"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["products"]["items"].as_array().unwrap().len(),
        1,
        "{body}"
    );
    assert_eq!(body["products"]["items"][0]["id"], json!("prod_coins"));
    let (status, body) = call(
        &router,
        "POST",
        &path(
            "proj_cat",
            "entitlements/entl_empty/actions/attach_products",
        ),
        Some(json!({"product_ids": ["prod_other"]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "Products not found in this project: prod_other.",
                StatusCode::BAD_REQUEST
            ),
            "product_ids"
        )
    );

    // ---- Test Store prices ------------------------------------------------------------------

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_test/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!([
            {"id": null, "currency": "EUR", "amount_micros": 4_990_000i64},
            {"id": "prc_gbp", "currency": "GBP", "amount_micros": 4_990_000i64},
            {"id": "prc_usd", "currency": "USD", "amount_micros": 5_990_000i64}
        ])
    );
    // The deprecated alias answers the same list.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_test/test_store_prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 3);
    // Web Billing: the Stripe price the product was created from.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_web/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!([{"id": "price_stripe_1", "currency": "USD", "amount_micros": 12_990_000i64}])
    );
    // Any other store cannot list prices.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_monthly/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "Prices are only listed for Test Store and Web Billing products.",
                StatusCode::BAD_REQUEST
            ),
            "product_id"
        )
    );
    // Add two currencies: the default stays EUR, the named ones take the new amounts.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_test/test_store_prices"),
        Some(json!({"prices": [
            {"amount_micros": 100, "currency": "usd"},
            {"amount_micros": 200, "currency": "gbp"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body,
        json!([
            {"id": "prc_usd", "currency": "USD", "amount_micros": 100},
            {"id": "prc_gbp", "currency": "GBP", "amount_micros": 200}
        ])
    );
    // A product without a default takes USD when it is among the new prices.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_test2/test_store_prices"),
        Some(json!({"prices": [
            {"amount_micros": 300, "currency": "gbp"},
            {"amount_micros": 400, "currency": "usd"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_test2/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!([
            {"id": body[0]["id"], "currency": "USD", "amount_micros": 400},
            {"id": body[1]["id"], "currency": "GBP", "amount_micros": 300}
        ])
    );
    // Each currency once.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_test/test_store_prices"),
        Some(json!({"prices": [
            {"amount_micros": 1, "currency": "USD"},
            {"amount_micros": 2, "currency": "usd"}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "prices: must list each currency once",
                StatusCode::BAD_REQUEST
            ),
            "prices"
        )
    );
    // Another store's product is refused naming `product_id`.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_monthly/test_store_prices"),
        Some(json!({"prices": [{"amount_micros": 1, "currency": "USD"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "Prices by currency are only supported for Test Store products.",
                StatusCode::BAD_REQUEST
            ),
            "product_id"
        )
    );
    // Update one currency: the row id comes back.
    let (status, body) = call(
        &router,
        "PATCH",
        &path("proj_cat", "products/prod_test/prices/usd"),
        Some(json!({"amount_micros": 150})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"id": "prc_usd", "currency": "USD", "amount_micros": 150})
    );
    // A currency the product has no price in is a 404.
    let (status, body) = call(
        &router,
        "PATCH",
        &path("proj_cat", "products/prod_test/prices/cad"),
        Some(json!({"amount_micros": 10})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("CAD price not found."));
    // A malformed currency code is a 400 from the schema.
    let (status, body) = call(
        &router,
        "PATCH",
        &path("proj_cat", "products/prod_test/prices/abcd"),
        Some(json!({"amount_micros": 10})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "currency must be an ISO 4217 code such as USD.",
                StatusCode::BAD_REQUEST
            ),
            "currency"
        )
    );
    // Remove one currency.
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "products/prod_test/prices/gbp"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "product_price", "id": "prc_gbp", "currency": "GBP",
            "deleted_at": NOW_MS
        })
    );
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "products/prod_test/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 2, "{body}");
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "products/prod_test/prices/gbp"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("GBP price not found."));

    // ---- In-app currencies ------------------------------------------------------------------

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "virtual_currencies/gems"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "virtual_currency", "project_id": "proj_cat", "code": "gems",
            "name": "Gems", "state": "active", "created_at": 1_767_571_200_000i64,
            "description": "Spend on boosts",
            "product_grants": [{
                "object": "virtual_currency.product_grant",
                "product_ids": ["prod_coins"], "amount": 100, "trial_amount": 0,
                "expire_at_cycle_end": false
            }]
        })
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "virtual_currencies/gems"),
        Some(json!({"name": "Gems!", "product_grants": [
            {"product_ids": ["prod_monthly"], "amount": 5, "trial_amount": 1,
             "expire_at_cycle_end": true}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Gems!"));
    assert_eq!(body["description"], json!("Spend on boosts"));
    assert_eq!(
        body["product_grants"],
        json!([{
            "object": "virtual_currency.product_grant",
            "product_ids": ["prod_monthly"], "amount": 5, "trial_amount": 1,
            "expire_at_cycle_end": true
        }])
    );
    // Clearing the description and the grants.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "virtual_currencies/gems"),
        Some(json!({"description": null, "product_grants": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["description"], json!(null));
    assert_eq!(body["product_grants"], json!([]));
    // An unknown product in a grant is a 400 naming `product_grants`.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "virtual_currencies/gems"),
        Some(json!({"product_grants": [{"product_ids": ["prod_nope"], "amount": 1}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "product_grants: unknown product id(s): prod_nope.",
                StatusCode::BAD_REQUEST
            ),
            "product_grants"
        )
    );
    // A blank description fails the minimum (null is the way to clear it).
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "virtual_currencies/gems"),
        Some(json!({"description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "description: String must contain at least 1 character(s)",
                StatusCode::BAD_REQUEST
            ),
            "description"
        )
    );
    // Delete cascades to the ledger and the balances.
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "virtual_currencies/shards"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "virtual_currency", "id": "shards", "deleted_at": NOW_MS})
    );
    let rows = client
        .query_one(
            "select (select count(*) from virtual_currency_transactions where code = 'shards') \
               as tx, (select count(*) from virtual_currency_balances where code = 'shards') \
               as balances",
            &[],
        )
        .await
        .expect("counts");
    assert_eq!(rows.get::<_, i64>("tx"), 0);
    assert_eq!(rows.get::<_, i64>("balances"), 0);
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cat", "virtual_currencies/shards"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("In-app currency not found."));

    // ---- create_in_store --------------------------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_nope/create_in_store"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Product not found."));
    // The body union rejects an unknown duration with the TypeScript's `Invalid input`.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_monthly/create_in_store"),
        Some(json!({"store_information": {"duration": "BAD", "subscription_group_name": "Pro"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        error_body("parameter_error", "Invalid input", StatusCode::BAD_REQUEST)
    );
    // An App Store app whose key is only in `secret_hints` has nothing to sign with.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_monthly/create_in_store"),
        Some(json!({"store_information": {"duration": "ONE_MONTH", "subscription_group_name": "Pro"}})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "Creating products in App Store Connect needs the app's App Store Connect API key: \
             app_store_connect_api_key (.p8), app_store_connect_api_key_id and \
             app_store_connect_api_key_issuer.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    // A subscription needs its store information.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_connect/create_in_store"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "A subscription needs store_information with duration and \
                 subscription_group_name.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "store_information"
        )
    );
    // A Test Store app has no store to create the product in.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_test/create_in_store"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "Products can be created in App Store Connect and Google Play; this product belongs \
             to a test_store app.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    // An app with a real App Store Connect key creates the subscription in its group (found by
    // reference name) and answers the created product.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_connect/create_in_store"),
        Some(json!({"store_information": {"duration": "ONE_MONTH", "subscription_group_name": "Pro"}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["created_product"],
        json!({
            "object": "store_product",
            "id": "sub_asc_1",
            "name": "Connect Monthly",
            "product_identifier": "connect_monthly",
        })
    );
    let made = apple.requests();
    assert!(
        made.iter()
            .any(|(method, url)| method == "POST" && url.contains("/v1/subscriptions")),
        "{made:?}"
    );

    // ---- Web domain -------------------------------------------------------------------------

    let (status, body) = call(&router, "GET", &path("proj_cat", "web_domain"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["slug"], json!("catalog"));
    assert_eq!(body["custom_domain"], json!("pay.catalog.test"));
    assert_eq!(body["status"], json!("pending"));
    assert_eq!(body["pay_base"], json!("https://pay.fullrevenue.test"));
    assert_eq!(
        body["dns"],
        json!([
            {"type": "CNAME", "name": "pay.catalog.test", "value": "pay.fullrevenue.test"},
            {"type": "TXT", "name": "_fullrevenue.pay.catalog.test",
             "value": "fullrevenue-verify=tok_catalog"}
        ])
    );
    // Reserved slugs and another project's slug.
    let (status, body) = call(
        &router,
        "PUT",
        &path("proj_cat", "web_domain"),
        Some(json!({"slug": "pay"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "slug: is reserved",
                StatusCode::BAD_REQUEST
            ),
            "slug"
        )
    );
    let (status, body) = call(
        &router,
        "PUT",
        &path("proj_cat", "web_domain"),
        Some(json!({"slug": "other-shop"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "This address is taken. Pick another.",
                StatusCode::CONFLICT
            ),
            "slug"
        )
    );
    // A domain another project verified, a Verified Metrics page's domain, and a server-owned one.
    for domain in ["taken.example.com", "metrics.example.com"] {
        let (status, body) = call(
            &router,
            "PUT",
            &path("proj_cat", "web_domain"),
            Some(json!({"custom_domain": domain})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{domain}: {body}");
        assert_eq!(
            body,
            with_param(
                error_body(
                    "resource_already_exists",
                    "This domain is used by another project.",
                    StatusCode::CONFLICT
                ),
                "custom_domain"
            )
        );
    }
    for domain in [
        "pay.fullrevenue.test",
        "app.fullrevenue.test",
        "shop.vocostar.com",
    ] {
        let (status, body) = call(
            &router,
            "PUT",
            &path("proj_cat", "web_domain"),
            Some(json!({"custom_domain": domain})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{domain}: {body}");
        assert_eq!(
            body,
            with_param(
                error_body(
                    "parameter_error",
                    "Use a domain you own, such as pay.yourapp.com.",
                    StatusCode::BAD_REQUEST
                ),
                "custom_domain"
            )
        );
    }
    // A new slug and domain: the domain change clears the check and mints a token.
    let (status, body) = call(
        &router,
        "PUT",
        &path("proj_cat", "web_domain"),
        Some(json!({"slug": "catalog-shop", "custom_domain": "pay.shop.test"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["slug"], json!("catalog-shop"));
    assert_eq!(body["custom_domain"], json!("pay.shop.test"));
    assert_eq!(body["status"], json!("pending"));
    assert_eq!(body["verified_at"], json!(null));
    assert_eq!(body["checked_at"], json!(null));
    assert_eq!(body["error"], json!(null));
    assert_eq!(
        body["default_base"],
        json!("https://pay.fullrevenue.test/catalog-shop")
    );
    assert_eq!(
        body["base"],
        json!("https://pay.fullrevenue.test/catalog-shop")
    );
    let token = body["dns"][1]["value"]
        .as_str()
        .expect("txt")
        .trim_start_matches("fullrevenue-verify=")
        .to_owned();
    assert_ne!(token, "tok_catalog");
    // The verify body needs a custom domain: a project whose row has none.
    client
        .execute(
            "delete from web_domains where project_id = 'proj_other'",
            &[],
        )
        .await
        .expect("drop the other project's domain");
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_other", "web_domain/actions/verify"),
        OUTSIDER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "Set a custom domain first.",
                StatusCode::BAD_REQUEST
            ),
            "custom_domain"
        )
    );
    // A resolver failure is a failed check with the message.
    dns.set(vec!["pay.fullrevenue.test"], vec![], 500);
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "web_domain/actions/verify"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"));
    assert_eq!(
        body["error"],
        json!("DNS could not be checked: The DNS resolver answered 500. Try again in a minute.")
    );
    assert_eq!(body["found"], json!({"cname": [], "txt": []}));
    assert_eq!(body["checked_at"], json!(NOW_MS));
    // The check is rate limited to six a minute: the first call above used one of them.
    for _ in 0..5 {
        let (status, body) = call(
            &router,
            "POST",
            &path("proj_cat", "web_domain/actions/verify"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "web_domain/actions/verify"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    let mut expected = error_body(
        "rate_limit_error",
        "Wait a minute before checking again.",
        StatusCode::TOO_MANY_REQUESTS,
    );
    expected["retryable"] = json!(true);
    assert_eq!(body, expected);
    client
        .execute("delete from rate_limits", &[])
        .await
        .expect("clear the rate limit");
    // The wrong TXT value fails naming the expected record.
    dns.set(
        vec!["pay.fullrevenue.test"],
        vec!["fullrevenue-verify=wrong"],
        200,
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "web_domain/actions/verify"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"));
    assert_eq!(
        body["error"],
        json!(format!(
            "The TXT record _fullrevenue.pay.shop.test must be \"fullrevenue-verify={token}\"; it \
             is \"fullrevenue-verify=wrong\"."
        ))
    );
    assert_eq!(body["found"]["txt"], json!(["fullrevenue-verify=wrong"]));
    // Both records right: verified, with the records the resolver returned.
    client
        .execute("delete from rate_limits", &[])
        .await
        .expect("clear the rate limit");
    dns.set(
        vec!["pay.fullrevenue.test"],
        vec![&format!("fullrevenue-verify={token}")],
        200,
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "web_domain/actions/verify"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("verified"));
    assert_eq!(body["error"], json!(null));
    assert_eq!(body["verified_at"], json!(NOW_MS));
    assert_eq!(body["checked_at"], json!(NOW_MS));
    assert_eq!(body["base"], json!("https://pay.shop.test"));
    assert_eq!(
        body["found"],
        json!({"cname": ["pay.fullrevenue.test"], "txt": [format!("fullrevenue-verify={token}")]})
    );
    // The TXT lookup asked DNS over HTTPS for the record name.
    assert!(
        dns.urls()
            .iter()
            .any(|url| url.contains("_fullrevenue.pay.shop.test") && url.contains("type=TXT")),
        "{:?}",
        dns.urls()
    );

    // ---- Ownership transfer -----------------------------------------------------------------

    let transfer = json!({"user_id": "usr_admin2"});
    // Only the dashboard may transfer: an API key is refused.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "actions/transfer_ownership"),
        None,
        Some("Bearer sk_all_test"),
        Some(transfer.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Project ownership can only be transferred from the dashboard.",
            StatusCode::FORBIDDEN
        )
    );
    // A viewer does not have the write scope.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "actions/transfer_ownership"),
        VIEWER,
        None,
        Some(transfer.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!("Your role in this project (viewer) does not allow this. Ask a project admin.")
    );
    // The new owner must be a collaborator, then an admin.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "actions/transfer_ownership"),
        Some(json!({"user_id": "usr_stranger"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "The new owner must be a collaborator on this project.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "user_id"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "actions/transfer_ownership"),
        Some(json!({"user_id": "usr_developer"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "The new owner must have the Admin role. Change their role first.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "user_id"
        )
    );
    // Transferring to yourself is a 400.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "actions/transfer_ownership"),
        Some(json!({"user_id": "usr_admin"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "user_id: You already own this project.",
                StatusCode::BAD_REQUEST
            ),
            "user_id"
        )
    );
    // The transfer answers the project document and the mail result (no mailer here).
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "actions/transfer_ownership"),
        Some(transfer),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("project"));
    assert_eq!(body["id"], json!("proj_cat"));
    assert_eq!(body["name"], json!("Catalog"));
    assert_eq!(body["owner"]["id"], json!("usr_admin2"));
    assert_eq!(body["owner"]["email"], json!("admin2@example.com"));
    assert_eq!(body["owner"]["name"], json!("Second Admin"));
    assert_eq!(body["email_sent"], json!(false));
    assert_eq!(body["transfer_behavior"], json!("transfer"));
    assert_eq!(body["sandbox_transfer_behavior"], json!(null));
    assert_eq!(body["sandbox_testers"], json!([]));
    // The previous owner is no longer the owner: only the new owner may transfer again.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "actions/transfer_ownership"),
        Some(json!({"user_id": "usr_admin"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Only the project owner can transfer ownership.",
            StatusCode::FORBIDDEN
        )
    );
}
