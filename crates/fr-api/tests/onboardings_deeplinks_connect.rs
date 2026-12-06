//! End-to-end integration tests for:
//! 1. Dynamic multi-instance & multi-project connection (`/.well-known/fullrevenue.json`, `/v2/connect/*`)
//! 2. Adapty-style Onboardings (templates, CRUD, strict publish validation, SDK delivery, events, attribute sync, funnel analytics)
//! 3. Grovs-style Deep Links & First-Party Attribution (config, AASA/assetlinks, public redirect + OG bots + Play Install Referrer, direct + deferred resolution, GDPR consent gate, revenue-connected analytics).

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::AppState;
use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

const NOW: &str = "2026-12-05T12:00:00Z";
const SEED: &str = "";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap()
        .with_timezone(&Utc)
}

async fn setup_fixture() -> (TestDb, Router, String, String, String, String) {
    let db = TestDb::start(SEED).await;
    let client = connect_ready(&db.url()).await;
    let now = ts(NOW);

    // Seed 1 user with 2 projects (testing multi-project dynamic discovery!) + session + secret key + apps.
    let user_id = "usr_connect_1";
    let session_id = "sess_connect_1";
    let proj_a = "proj_alpha";
    let proj_b = "proj_beta";
    let secret_a = "sk_test_alpha_secret_1234567890";
    let secret_a_hash = fr_db::models::sha256_hex(secret_a);
    let ios_pub_key = "appl_alpha1234567890abcdef1234567890ab";

    client
        .execute(
            "insert into users (id, email, password_hash, name, created_at) values ($1, $2, $3, $4, $5)",
            &[&user_id, &"owner@fullapp.io", &"hash", &"Owner", &now],
        )
        .await
        .unwrap();
    let expires = now + chrono::Duration::days(7);
    client
        .execute(
            "insert into sessions (id, user_id, expires_at, created_at) values ($1, $2, $3, $4)",
            &[&session_id, &user_id, &expires, &now],
        )
        .await
        .unwrap();

    for (pid, pname) in [(proj_a, "Alpha App"), (proj_b, "Beta App")] {
        client
            .execute(
                "insert into projects (id, name, created_at) values ($1, $2, $3)",
                &[&pid, &pname, &now],
            )
            .await
            .unwrap();
        client
            .execute(
                "insert into memberships (user_id, project_id, role) values ($1, $2, 'admin')",
                &[&user_id, &pid],
            )
            .await
            .unwrap();
    }

    let perms = json!(["*"]);
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"key_alpha",
                &proj_a,
                &"FullApp Connect",
                &secret_a_hash,
                &"sk_test_alph",
                &perms,
                &now,
            ],
        )
        .await
        .unwrap();

    let empty = json!({});
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) \
             values ($1, $2, $3, 'app_store', $4, $5, $6, $6, $7)",
            &[
                &"app_alpha_ios",
                &proj_a,
                &"Alpha iOS",
                &"io.fullapp.alpha",
                &ios_pub_key,
                &empty,
                &now,
            ],
        )
        .await
        .unwrap();
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) \
             values ($1, $2, $3, 'play_store', $4, $5, $6, $6, $7)",
            &[
                &"app_alpha_and",
                &proj_a,
                &"Alpha Android",
                &"io.fullapp.alpha",
                &"goog_alpha1234567890abcdef1234567890ab",
                &empty,
                &now,
            ],
        )
        .await
        .unwrap();

    let state = AppState::with_clock(db.url(), now)
        .with_api_url(Some("https://up.cf-account-b.example".to_owned()));
    let router = fr_api::router_with_state(state);
    (
        db,
        router,
        session_id.to_owned(),
        secret_a.to_owned(),
        ios_pub_key.to_owned(),
        proj_a.to_owned(),
    )
}

async fn send_req(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let payload = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => Body::empty(),
    };
    let res = router
        .clone()
        .oneshot(builder.body(payload).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let hdrs = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, hdrs, bytes)
}

fn json_body(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("valid JSON response")
}

#[tokio::test]
async fn dynamic_multi_instance_discovery_connect_and_bootstrap() {
    let (_db, router, session, secret_a, _ios_key, proj_a) = setup_fixture().await;

    // 1. Public discovery works with zero auth and advertises instance URL + capabilities.
    let (st, hdrs, bytes) = send_req(
        &router,
        Method::GET,
        "/.well-known/fullrevenue.json",
        &[],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs["access-control-allow-origin"], "*");
    let disc = json_body(&bytes);
    assert_eq!(disc["object"], "fullrevenue_instance");
    assert_eq!(disc["sdk_proxy_url"], "https://up.cf-account-b.example");
    assert_eq!(disc["features"]["onboardings"], true);
    assert_eq!(disc["features"]["deep_links"], true);
    assert_eq!(disc["features"]["paywalls"], true);

    // 2. Session cookie lists ALL projects on this Cloudflare installation (proj_alpha + proj_beta).
    let cookie = format!("fr_session={session}");
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/v2/connect/projects",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let body = json_body(&bytes);
    assert_eq!(body["projects"].as_array().unwrap().len(), 2);

    // 3. Project-scoped secret key lists only its own project.
    let auth = format!("Bearer {secret_a}");
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/v2/connect/projects",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let body = json_body(&bytes);
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    assert_eq!(body["projects"][0]["id"], proj_a);

    // 4. Idempotent bootstrap provisions entitlement, offering, test_store app & deep-link settings.
    let fp = (0..32).map(|_| "AA").collect::<Vec<_>>().join(":");
    let bootstrap_req = json!({
        "apps": [
            { "type": "app_store", "name": "Alpha iOS", "bundle_id": "io.fullapp.alpha" },
            { "type": "test_store", "name": "Alpha Test Store" }
        ],
        "entitlement": { "lookup_key": "pro", "display_name": "Pro Access" },
        "offering": { "lookup_key": "default", "display_name": "Default Offering", "is_current": true },
        "deep_links": {
            "apple_team_id": "TEAM123456",
            "default_scheme": "alphaapp",
            "android_sha256_fingerprints": [fp]
        }
    });
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/connect/projects/{proj_a}/bootstrap"),
        &[("authorization", &auth)],
        Some(bootstrap_req.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let manifest = json_body(&bytes);
    assert_eq!(manifest["object"], "connect_manifest");
    assert_eq!(manifest["apps"].as_array().unwrap().len(), 3);
    assert_eq!(manifest["entitlements"][0]["lookup_key"], "pro");
    assert_eq!(manifest["offerings"][0]["lookup_key"], "default");
    assert_eq!(manifest["deep_links"]["apple_team_id"], "TEAM123456");
    assert_eq!(manifest["deep_links"]["default_scheme"], "alphaapp");

    // Calling bootstrap a second time is idempotent (still 3 apps, 1 entitlement, 1 offering).
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/connect/projects/{proj_a}/bootstrap"),
        &[("authorization", &auth)],
        Some(bootstrap_req),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let manifest2 = json_body(&bytes);
    assert_eq!(manifest2["apps"].as_array().unwrap().len(), 3);
    assert_eq!(manifest2["entitlements"].as_array().unwrap().len(), 1);
    assert_eq!(manifest2["offerings"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn onboardings_full_lifecycle_sdk_delivery_attributes_and_analytics() {
    let (db, router, _session, secret_a, ios_key, proj_a) = setup_fixture().await;
    let auth = format!("Bearer {secret_a}");
    let sdk_auth = format!("Bearer {ios_key}");

    // 1. Templates catalog.
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        &format!("/v2/projects/{proj_a}/onboarding_templates"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tpls = json_body(&bytes);
    assert!(tpls["items"].as_array().unwrap().len() >= 5);

    // 2. Create onboarding from `fitness_quiz` template on placement `app_launch`.
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/onboardings"),
        &[("authorization", &auth)],
        Some(json!({
            "name": "Main Launch Quiz",
            "identifier": "launch_quiz",
            "placement": "app_launch",
            "template_id": "fitness_quiz"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let created = json_body(&bytes);
    let onb_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["status"], "draft");

    // 3. Invalid draft fails publish with 422.
    let (st, _, _) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/onboardings/{onb_id}"),
        &[("authorization", &auth)],
        Some(json!({ "draft": { "version": 1, "default_locale": "en_US", "localizations": {}, "screens": [] } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/onboardings/{onb_id}/actions/publish"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_body(&bytes)["validation"]["valid"], false);

    // 4. Restore valid template draft & publish.
    let valid_doc = fr_onboardings::build_template("fitness_quiz", Some("ofrng_default")).unwrap();
    let (st, _, _) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/onboardings/{onb_id}"),
        &[("authorization", &auth)],
        Some(json!({ "draft": valid_doc })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/onboardings/{onb_id}/actions/publish"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_body(&bytes)["status"], "published");

    // 5. SDK fetches published onboarding for French locale -> resolved_strings localized!
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/v1/subscribers/user_flutter_1/onboardings?placement=app_launch&locale=fr_FR",
        &[("authorization", &sdk_auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sdk_res = json_body(&bytes);
    assert_eq!(sdk_res["onboarding"]["id"], onb_id);
    assert_eq!(
        sdk_res["onboarding"]["document"]["resolved_locale"],
        "fr_FR"
    );
    assert_eq!(
        sdk_res["onboarding"]["document"]["resolved_strings"]["cta_start"],
        "Commencer"
    );

    // 6. SDK submits events + quiz answers -> attributes synced & paywall variables returned.
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v1/subscribers/user_flutter_1/onboardings/{onb_id}/events"),
        &[("authorization", &sdk_auth)],
        Some(json!({
            "events": [
                { "id": "ev_1", "session_id": "s_1", "type": "started" },
                { "id": "ev_2", "session_id": "s_1", "type": "screen_viewed", "screen_id": "welcome" },
                { "id": "ev_3", "session_id": "s_1", "type": "screen_viewed", "screen_id": "goal" },
                { "id": "ev_4", "session_id": "s_1", "type": "answer_submitted", "screen_id": "goal", "payload": { "answer_key": "fitness_goal", "value": "build_muscle" } },
                { "id": "ev_5", "session_id": "s_1", "type": "completed" },
                { "id": "ev_6", "session_id": "s_1", "type": "paywall_opened" },
                { "id": "ev_7", "session_id": "s_1", "type": "converted" }
            ],
            "answers": {
                "fitness_goal": "build_muscle",
                "experience_level": "intermediate"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ev_body = json_body(&bytes);
    assert_eq!(ev_body["recorded"], 7);
    assert_eq!(ev_body["synced_attributes"]["fitness_goal"], "build_muscle");
    assert_eq!(
        ev_body["paywall_custom_variables"]["experience_level"],
        "intermediate"
    );

    // Verify customer_attributes actually persisted in SQLite.
    let client = connect_ready(&db.url()).await;
    let row = client
        .query_one(
            "select value from customer_attributes where key = 'fitness_goal' limit 1",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("value"), "build_muscle");

    // 7. Funnel analytics reports exact metrics & answer distribution.
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        &format!("/v2/projects/{proj_a}/onboardings/{onb_id}/analytics?days=30"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let an = json_body(&bytes);
    assert_eq!(an["report"]["started"], 1);
    assert_eq!(an["report"]["completed"], 1);
    assert_eq!(an["report"]["converted"], 1);
    assert_eq!(an["report"]["answers"][0]["answer_key"], "fitness_goal");
}

#[tokio::test]
async fn deep_links_os_files_redirect_deferred_attribution_and_revenue() {
    let (db, router, _session, secret_a, ios_key, proj_a) = setup_fixture().await;
    let auth = format!("Bearer {secret_a}");
    let sdk_auth = format!("Bearer {ios_key}");
    let fp = (0..32).map(|_| "BC").collect::<Vec<_>>().join(":");

    // 1. Configure deep-link domain & OS verification settings.
    let (st, _, bytes) = send_req(
        &router,
        Method::PUT,
        &format!("/v2/projects/{proj_a}/deep_links/config"),
        &[("authorization", &auth)],
        Some(json!({
            "domain": "go.alpha.example",
            "apple_team_id": "TEAM987654",
            "android_sha256_fingerprints": [fp],
            "default_scheme": "alphaapp",
            "probabilistic_matching": true,
            "attribution_window_minutes": 45
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cfg = json_body(&bytes);
    assert_eq!(
        cfg["aasa_preview"]["applinks"]["details"][0]["appIDs"][0],
        "TEAM987654.io.fullapp.alpha"
    );

    // 2. OS verification files served for the configured Host.
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/.well-known/apple-app-site-association",
        &[("host", "go.alpha.example")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        json_body(&bytes)["applinks"]["details"][0]["appIDs"][0],
        "TEAM987654.io.fullapp.alpha"
    );

    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/.well-known/assetlinks.json",
        &[("host", "go.alpha.example")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        json_body(&bytes)[0]["target"]["package_name"],
        "io.fullapp.alpha"
    );

    // 3. Create a campaign deep link.
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/projects/{proj_a}/deep_links"),
        &[("authorization", &auth)],
        Some(json!({
            "slug": "summer-promo",
            "name": "Summer Promo",
            "route_path": "/offers/summer",
            "payload": { "discount": 30, "paywall_offering": "summer_sale" },
            "utm_source": "instagram",
            "utm_medium": "influencer",
            "utm_campaign": "summer_2026",
            "og_title": "Get 30% Off Alpha Pro",
            "og_description": "Unlock every feature for summer.",
            "android_fallback_url": "https://play.google.com/store/apps/details?id=io.fullapp.alpha",
            "ios_fallback_url": "https://apps.apple.com/app/id123456789",
            "referrer_app_user_id": "creator_alice"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let link = json_body(&bytes);
    let link_id = link["id"].as_str().unwrap().to_owned();

    // 4. WhatsApp crawler receives OpenGraph HTML and does NOT log a click.
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        &format!("/l/{proj_a}/summer-promo"),
        &[("user-agent", "WhatsApp/2.24.1 A")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let og_html = String::from_utf8_lossy(&bytes);
    assert!(og_html.contains("Get 30% Off Alpha Pro"));

    // 5. Android user clicks link -> 302 to Play Store with deterministic `fr_click_id` in referrer!
    let (st, hdrs, _) = send_req(
        &router,
        Method::GET,
        &format!("/l/{proj_a}/summer-promo"),
        &[
            ("user-agent", "Mozilla/5.0 (Linux; Android 15; Pixel 9)"),
            ("cf-connecting-ip", "203.0.113.50"),
            ("cf-ipcountry", "FR"),
            ("accept-language", "fr-FR"),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FOUND);
    let location = hdrs[header::LOCATION].to_str().unwrap().to_owned();
    let click_id = hdrs["x-fullrevenue-click-id"].to_str().unwrap().to_owned();
    assert!(location.starts_with("https://play.google.com/store/apps/details"));
    assert!(location.contains("referrer="));
    assert!(location.contains(&click_id));

    // Extract raw referrer string just like Android's InstallReferrerClient gives the app.
    let parsed_loc = url::Url::parse(&location).unwrap();
    let play_referrer = parsed_loc
        .query_pairs()
        .find(|(k, _)| k == "referrer")
        .map(|(_, v)| v.into_owned())
        .unwrap();

    // 6. First launch on Android resolves deferred deep link deterministically via Play Referrer!
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        "/v1/links/resolve",
        &[("authorization", &sdk_auth)],
        Some(json!({
            "app_user_id": "user_android_1",
            "play_install_referrer": play_referrer,
            "is_first_launch": true,
            "consent_enabled": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let resolved = json_body(&bytes);
    assert_eq!(resolved["matched"], true);
    assert_eq!(resolved["match_type"], "play_referrer");
    assert_eq!(resolved["is_deferred"], true);
    assert_eq!(resolved["deep_link"]["route_path"], "/offers/summer");
    assert_eq!(resolved["deep_link"]["payload"]["discount"], 30);
    assert_eq!(resolved["synced_attributes"]["$mediaSource"], "instagram");
    assert_eq!(resolved["synced_attributes"]["$campaign"], "summer_2026");
    assert_eq!(
        resolved["synced_attributes"]["$referrerUserId"],
        "creator_alice"
    );

    // 7. iOS user clicks link -> probabilistic match is blocked when consent_enabled=false, allowed when true!
    let (st, _, _) = send_req(
        &router,
        Method::GET,
        &format!("/l/{proj_a}/summer-promo"),
        &[
            (
                "user-agent",
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
            ),
            ("cf-connecting-ip", "198.51.100.42"),
            ("accept-language", "en-US"),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FOUND);

    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        "/v1/links/resolve",
        &[("authorization", &sdk_auth)],
        Some(json!({
            "app_user_id": "user_ios_gdpr",
            "is_first_launch": true,
            "consent_enabled": false,
            "device": { "ip": "198.51.100.42", "platform": "ios", "language": "en-US" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_body(&bytes)["matched"], false);

    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        "/v1/links/resolve",
        &[("authorization", &sdk_auth)],
        Some(json!({
            "app_user_id": "user_ios_ok",
            "is_first_launch": true,
            "consent_enabled": true,
            "device": { "ip": "198.51.100.42", "platform": "ios", "language": "en-US" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_body(&bytes)["matched"], true);
    assert_eq!(json_body(&bytes)["match_type"], "probabilistic");

    // 8. Seed a verified production transaction for `user_android_1` -> link analytics reflects revenue!
    let client = connect_ready(&db.url()).await;
    let cust_row = client
        .query_one(
            "select id from customers where project_id = $1 and original_app_user_id = 'user_android_1'",
            &[&proj_a],
        )
        .await
        .unwrap();
    let cust_id: String = cust_row.get("id");
    let now = ts(NOW);
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, store, store_transaction_id, \
               product_identifier, kind, is_sandbox, purchased_at, revenue_usd, created_at) \
             values ('tx_1', $1, $2, 'play_store', 'gpa.1', 'pro_annual', 'initial_purchase', 0, $3, 49.99, $3)",
            &[&proj_a, &cust_id, &now],
        )
        .await
        .unwrap();

    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        &format!("/v2/projects/{proj_a}/deep_links/{link_id}/analytics"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let analytics = json_body(&bytes);
    assert_eq!(analytics["clicks"], 2);
    assert_eq!(analytics["installs"], 2);
    assert_eq!(analytics["revenue_usd_cents"], 4999);

    // 9. SDK dynamic link creation (user-to-user referral).
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        "/v1/links/create",
        &[("authorization", &sdk_auth)],
        Some(json!({
            "slug": "invite-bob",
            "route_path": "/invite",
            "referrer_app_user_id": "user_android_1",
            "payload": { "bonus_days": 14 }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(json_body(&bytes)["slug"], "invite-bob");
}

#[tokio::test]
async fn connect_auto_paywall_and_auto_onboarding_provision_and_publish() {
    let (_db, router, _session, secret_a, sdk_key, proj_a) = setup_fixture().await;
    let auth = format!("Bearer {secret_a}");
    let sdk_auth = format!("Bearer {sdk_key}");

    // 1. One-click auto-paywall on a fresh project auto-creates entitlement, offering, packages,
    //    products, builds from template, validates, attaches and publishes in one round-trip.
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/connect/projects/{proj_a}/auto-paywall"),
        &[("authorization", &auth)],
        Some(json!({
            "name": "FullApp Auto Pro Paywall",
            "template_id": "trial_timeline",
            "app_name": "Alpha Fitness",
            "accent_color": "#F7B500",
            "template_state": {
                "sections": ["hero", "trial_timeline", "packages", "cta"],
                "auto_theme": true
            },
            "publish": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pw_res = json_body(&bytes);
    assert_eq!(pw_res["object"], "auto_paywall_result");
    assert_eq!(pw_res["published"], true);
    assert_eq!(pw_res["packages_created"], 2);
    assert_eq!(pw_res["paywall"]["status"], "published");
    assert_eq!(pw_res["paywall"]["name"], "FullApp Auto Pro Paywall");
    assert_eq!(pw_res["paywall"]["template"]["auto_theme"], true);
    assert!(pw_res["paywall"]["components"]["published"].is_object());
    assert_eq!(pw_res["manifest"]["paywalls"].as_array().unwrap().len(), 1);
    assert_eq!(
        pw_res["manifest"]["paywall_templates"]
            .as_array()
            .unwrap()
            .len(),
        10
    );
    assert_eq!(
        pw_res["manifest"]["onboarding_templates"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(pw_res["manifest"]["offerings"][0]["has_paywall"], true);
    assert_eq!(
        pw_res["manifest"]["offerings"][0]["packages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Re-running auto-paywall updates in place idempotently (bumping revision, 0 new packages).
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/connect/projects/{proj_a}/auto-paywall"),
        &[("authorization", &auth)],
        Some(json!({
            "name": "FullApp Annual First",
            "template_id": "annual_two_plan",
            "publish": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pw_res2 = json_body(&bytes);
    assert_eq!(pw_res2["packages_created"], 0);
    assert_eq!(pw_res2["paywall"]["revision"], 2);
    assert_eq!(pw_res2["paywall"]["name"], "FullApp Annual First");

    // 2. One-click auto-onboarding creates + publishes immediately, and SDK fetches it live!
    let (st, _, bytes) = send_req(
        &router,
        Method::POST,
        &format!("/v2/connect/projects/{proj_a}/auto-onboarding"),
        &[("authorization", &auth)],
        Some(json!({
            "name": "FullApp Launch Onboarding",
            "template_id": "productivity_goals",
            "placement": "app_launch",
            "primary_color": "#3B82F6",
            "background_color": "#0F172A",
            "surface_color": "#1E293B",
            "text_color": "#F8FAFC",
            "corner_radius": 20,
            "publish": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let onb_res = json_body(&bytes);
    assert_eq!(onb_res["object"], "auto_onboarding_result");
    assert_eq!(onb_res["published"], true);
    assert_eq!(onb_res["onboarding"]["status"], "published");
    assert_eq!(onb_res["onboarding"]["placement"], "app_launch");
    assert_eq!(
        onb_res["onboarding"]["document"]["theme"]["primary"],
        "#3B82F6"
    );
    assert_eq!(
        onb_res["onboarding"]["document"]["theme"]["surface"],
        "#1E293B"
    );
    assert_eq!(
        onb_res["onboarding"]["document"]["theme"]["corner_radius"],
        20
    );
    let onb_id = onb_res["onboarding"]["id"].as_str().unwrap().to_owned();

    // Mobile SDK immediately receives the published onboarding on `app_launch`!
    let (st, _, bytes) = send_req(
        &router,
        Method::GET,
        "/v1/subscribers/mobile_auto_user/onboardings?placement=app_launch",
        &[("authorization", &sdk_auth)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sdk_onb = json_body(&bytes);
    assert_eq!(sdk_onb["onboarding"]["id"], onb_id);
}
