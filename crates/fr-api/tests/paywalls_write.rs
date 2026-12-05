//! The paywall writes the dashboard's Paywalls page and editor call, against a real database:
//! `POST …/paywalls` (empty, draft and template bodies), `PATCH`/`POST …/paywalls/{id}` (revision
//! guard, 1 MB check, offering attach), `DELETE`, `actions/attach_offering`, `actions/detach_offering`,
//! `actions/publish`, `actions/unpublish`, `actions/duplicate`, `versions` (save, list, read,
//! restore), the template form and `POST …/paywalls/generate`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`]
//! (`paywalls_write_seed.sql`) and calls the axum router with `tower::ServiceExt::oneshot`, exactly
//! like the Worker adapter will.
//!
//! What it proves, against golden JSON:
//! - create: the empty body (name from the offering, `newContent()` defaults), the draft body
//!   (members merged over the defaults, row and content scale), the 409 for a taken offering, and
//!   every zod issue (including the create route's `.catch(() => ({}))` quirk and the `in`-on-null
//!   500);
//! - update: the draft starts from the previous draft (or the published version), the revision
//!   bumps on every write, a stale revision is a 409 naming `revision`, the 1 MB check runs first,
//!   and every member (localizations, locale, name, scale, offering, exit_offers, state_declarations,
//!   play_store_product_change_mode) is stored and read back;
//! - publish/unpublish: the SDK validation (422 naming the first problem), the offering and draft
//!   requirements, `published_at`, the draft kept on unpublish, and the exact components reads;
//! - delete, duplicate (name default, published source, new offering, lookup-key conflict), the
//!   snapshots (save, list, read, restore) and the template form;
//! - AI generation: the exact 503 without a model, the body/offering/package validation and the four
//!   rate limits with a model configured (the model call itself is the TypeScript's generic 502);
//! - auth on every route: 401 without a session, 403 for a role or key without the scope, 404 for
//!   another project or an unknown paywall/offering/version.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

/// The fixture.
const SEED: &str = include_str!("sqlite/paywalls_write_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// The `ms()` a golden document carries for an ISO timestamp.
fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const MEMBER: Option<&str> = Some("fr_session=sess_member");
const OUTSIDER: Option<&str> = Some("fr_session=sess_outsider");
const RW_KEY: Option<&str> = Some("Bearer sk_offerings_rw_test");
const READ_KEY: Option<&str> = Some("Bearer sk_offering_test");

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, HOST);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let payload = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(body).expect("body serializes"))
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(payload).unwrap())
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

async fn call(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    send(router, Method::GET, path, cookie, None, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::POST, path, cookie, None, Some(&body)).await
}

async fn patch(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::PATCH, path, cookie, None, Some(&body)).await
}

fn error(kind: &str, message: &str, _status: StatusCode, retryable: bool) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
            kind.replace('_', "-")
        ),
        "retryable": retryable,
    })
}

fn param_error(message: &str, param: &str) -> Value {
    let mut body = error("parameter_error", message, StatusCode::BAD_REQUEST, false);
    body["param"] = json!(param);
    body
}

fn conflict(message: &str, param: &str) -> Value {
    let mut body = error(
        "resource_already_exists",
        message,
        StatusCode::CONFLICT,
        false,
    );
    body["param"] = json!(param);
    body
}

/// A 400 `parameter_error` on the root object: no `param` member (`path.join(".")` empty).
fn root_param_error(message: &str) -> Value {
    error("parameter_error", message, StatusCode::BAD_REQUEST, false)
}

fn unprocessable(message: &str, param: Option<&str>) -> Value {
    let mut body = error(
        "unprocessable_entity_error",
        message,
        StatusCode::UNPROCESSABLE_ENTITY,
        false,
    );
    if let Some(param) = param {
        body["param"] = json!(param);
    }
    body
}

fn paywall_base(
    id: &str,
    name: Option<&str>,
    offering_id: Option<&str>,
    created_at: &str,
    published_at: Option<&str>,
    scale: bool,
    revision: i64,
) -> Value {
    json!({
        "object": "paywall",
        "id": id,
        "name": name,
        "offering_id": offering_id,
        "created_at": ms(created_at),
        "published_at": match published_at {
            Some(at) => ms(at),
            None => Value::Null,
        },
        "automatically_scale_font_size": scale,
        "revision": revision,
    })
}

/// `emptyComponentsConfig()`: what `newContent()` starts from.
fn empty_components_config() -> Value {
    json!({
        "base": {
            "background": {"type": "color", "value": {"light": {"type": "hex", "value": "#ffffffff"}}},
            "stack": {
                "id": "root", "type": "stack", "components": [],
                "dimension": {"type": "vertical", "alignment": "center", "distribution": "center"},
                "size": {"width": {"type": "fill"}, "height": {"type": "fill"}},
                "spacing": 16, "margin": {}, "padding": {},
            },
        },
    })
}

/// `newContent(over)`: the document a created paywall's draft holds.
fn new_content(over: Value) -> Value {
    let mut content = json!({
        "components_config": empty_components_config(),
        "components_localizations": {"en_US": {}},
        "default_locale": "en_US",
        "automatically_scale_font_size": true,
        "exit_offers": null,
        "state_declarations": null,
        "play_store_product_change_mode": null,
        "revision": 1,
    });
    for (key, value) in over.as_object().expect("overrides are an object") {
        content[key] = value.clone();
    }
    content
}

/// `versionShape(content)` as `expand=components` renders it.
fn version_shape(content: &Value) -> Value {
    json!({
        "revision": content["revision"],
        "components_config": content["components_config"],
        "default_locale": content["default_locale"],
        "components_localizations": content["components_localizations"],
        "automatically_scale_font_size": content["automatically_scale_font_size"],
        "state_declarations": content.get("state_declarations").cloned().unwrap_or(Value::Null),
    })
}

fn id_of(body: &Value) -> String {
    body["id"].as_str().expect("an id").to_owned()
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paywall_writes_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the paywall write fixture");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. Create the empty shape: the offering's display name, `newContent()` defaults, revision 1.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"offering_id": "ofr_free"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_id = id_of(&created);
    assert!(
        created_id.starts_with("pw") && created_id.len() == 16,
        "{created_id}"
    );
    assert_eq!(
        created,
        paywall_base(
            &created_id,
            Some("Free plan"),
            Some("ofr_free"),
            NOW,
            None,
            true,
            1
        ),
        "the 201 is the base shape"
    );
    // The stored draft is the empty stack document.
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{created_id}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["components"]["published"], Value::Null);
    assert_eq!(
        read["components"]["draft"],
        version_shape(&new_content(json!({})))
    );
    // A second paywall on the same offering is a 409 `resource_already_exists`.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"offering_id": "ofr_free"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        conflict("That offering already has a paywall.", "offering_id")
    );

    // 2. Create the draft shape: members merge over the defaults; the row scale follows the body.
    let draft_components = json!({"stack": {"type": "stack", "children": [], "extra": 1}});
    let localizations = json!({"en_US": {"title": "Go Pro"}, "fr_FR": {"title": "Passe Pro"}});
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({
            "offering_id": "ofr_free_b",
            "name": "Draft paywall",
            "components_config": draft_components,
            "components_localizations": localizations,
            "default_locale": "fr_FR",
            "automatically_scale_font_size": false,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let draft_id = id_of(&created);
    assert_eq!(
        created,
        paywall_base(
            &draft_id,
            Some("Draft paywall"),
            Some("ofr_free_b"),
            NOW,
            None,
            false,
            1
        )
    );
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{draft_id}?expand=components&expand=offering"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["components"]["draft"],
        version_shape(&new_content(json!({
            "components_config": draft_components,
            "components_localizations": localizations,
            "default_locale": "fr_FR",
            "automatically_scale_font_size": false,
        })))
    );
    assert_eq!(read["offering"]["id"], json!("ofr_free_b"));
    assert_eq!(read["offering"]["paywall_id"], json!(draft_id));

    // A draft without an offering is allowed (`offering_id` absent or null).
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({
            "offering_id": null,
            "name": null,
            "components_config": {},
            "components_localizations": {"en_US": {}},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["offering_id"], Value::Null);
    assert_eq!(created["name"], Value::Null);

    // 3. Create validation, exactly the zod issues and the route's own quirks.
    for (body, expected) in [
        (
            json!({}),
            param_error("offering_id: Required", "offering_id"),
        ),
        (
            json!({"offering_id": null}),
            param_error("offering_id: Expected string, received null", "offering_id"),
        ),
        (
            json!({"offering_id": "a".repeat(201)}),
            param_error(
                "offering_id: String must contain at most 200 character(s)",
                "offering_id",
            ),
        ),
        (
            json!({"offering_id": "ofr_free", "extra": true}),
            param_error(": Unrecognized key(s) in object: 'extra'", "offering_id"),
        ),
        (
            json!({"components_config": {}}),
            param_error(
                "components_localizations: Required",
                "components_localizations",
            ),
        ),
        (
            json!({"components_config": [], "components_localizations": {}}),
            param_error(
                "components_config: Expected object, received array",
                "components_config",
            ),
        ),
        (
            json!({"components_config": {}, "components_localizations": {"en_US": "x"}}),
            param_error(
                "components_localizations.en_US: Expected object, received string",
                "components_localizations.en_US",
            ),
        ),
        (
            json!({"components_config": {}, "components_localizations": {}, "name": ""}),
            param_error("name: String must contain at least 1 character(s)", "name"),
        ),
        (
            json!({"components_config": {}, "components_localizations": {}, "extra": 1}),
            root_param_error(": Unrecognized key(s) in object: 'extra'"),
        ),
    ] {
        let (status, answer) = post(
            &router,
            "/v2/projects/proj_pw/paywalls",
            ADMIN,
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer, expected, "{body}");
    }
    // `template_id` is a body of its own: a paywall built from the gallery
    // (`packages/core/src/paywalls/gallery.ts`), not a draft body.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"template_id": "hero"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "Unknown template_id. Templates: trial_timeline, annual_two_plan, feature_hero, \
             comparison, minimal, onboarding_pages, countdown_offer, tiers_tabs, social_proof, \
             web_checkout.",
            "template_id"
        )
    );
    for (body, expected) in [
        (
            json!({"template_id": ""}),
            param_error(
                "template_id: String must contain at least 1 character(s)",
                "template_id",
            ),
        ),
        (
            json!({"template_id": 1}),
            param_error(
                "template_id: Expected string, received number",
                "template_id",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": []}),
            param_error(
                "template_options: Expected object, received array",
                "template_options",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": {"accent_color": "red"}}),
            param_error(
                "template_options.accent_color: must be a hex colour such as #112233",
                "template_options.accent_color",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": {"terms_url": "ftp://example.test/x"}}),
            param_error(
                "template_options.terms_url: must be an http or https URL",
                "template_options.terms_url",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": {"image_width": 0}}),
            param_error(
                "template_options.image_width: Number must be greater than 0",
                "template_options.image_width",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": {"locale": "e"}}),
            param_error(
                "template_options.locale: String must contain at least 2 character(s)",
                "template_options.locale",
            ),
        ),
        (
            json!({"template_id": "minimal", "template_options": {"extra": 1}}),
            param_error(
                "template_options: Unrecognized key(s) in object: 'extra'",
                "template_options",
            ),
        ),
        (
            json!({"template_id": "minimal", "extra": 1}),
            root_param_error(": Unrecognized key(s) in object: 'extra'"),
        ),
        // `automatically_scale_font_size` is not a member of the template body: the created
        // paywall always scales, like the TypeScript.
        (
            json!({"template_id": "minimal", "automatically_scale_font_size": false}),
            root_param_error(": Unrecognized key(s) in object: 'automatically_scale_font_size'"),
        ),
    ] {
        let (status, answer) = post(
            &router,
            "/v2/projects/proj_pw/paywalls",
            ADMIN,
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer, expected, "{body}");
    }
    // Without an offering: the default `$rc_annual`/`$rc_monthly` packages, no attachment, and the
    // template's name unless one is given.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"template_id": "minimal"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created,
        paywall_base(&id_of(&created), Some("Minimal"), None, NOW, None, true, 1)
    );
    let keyless_id = id_of(&created);
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{keyless_id}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let keyless = fr_paywalls::gallery::build(
        "minimal",
        &fr_paywalls::gallery::TemplateInput {
            icon_base_url: Some("https://api.example.test/assets/icons".to_owned()),
            now: ts(NOW).timestamp_millis(),
            ..fr_paywalls::gallery::TemplateInput::default()
        },
    )
    .expect("the minimal template builds");
    assert_eq!(
        read["components"]["draft"]["components_config"],
        keyless["components_config"]
    );
    assert_eq!(
        read["components"]["draft"]["components_localizations"],
        keyless["components_localizations"]
    );
    assert_eq!(
        read["components"]["draft"]["default_locale"],
        json!("en_US")
    );
    // With an offering and every template option: its packages (lookup key and display name), the
    // brand colours, the hero image, terms/privacy, the locale, the request time and the icon base.
    let template_body = json!({
        "template_id": "feature_hero",
        "offering_id": "ofr_gallery",
        "name": null,
        "template_options": {
            "app_name": "  FocusFlow  ",
            "accent_color": "#ff8a00",
            "background_color": "#101828",
            "text_color": "#f9fafb",
            "terms_url": "https://github.com/fullappio/fullrevenue",
            "privacy_url": "https://github.com/fullappio/fullrevenue",
            "image_url": "https://api.example.test/media/hero.png",
            "image_width": 1500,
            "image_height": 1000,
            "locale": "pt_BR",
        },
    });
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        template_body,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created,
        paywall_base(
            &id_of(&created),
            Some("Feature hero"),
            Some("ofr_gallery"),
            NOW,
            None,
            true,
            1
        )
    );
    let gallery_id = id_of(&created);
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{gallery_id}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let expected = fr_paywalls::gallery::build(
        "feature_hero",
        &fr_paywalls::gallery::TemplateInput {
            app_name: Some("  FocusFlow  ".to_owned()),
            packages: Some(vec![
                fr_paywalls::gallery::TemplatePackage {
                    id: "$rc_annual".to_owned(),
                    label: Some("Annual plan".to_owned()),
                },
                fr_paywalls::gallery::TemplatePackage {
                    id: "$rc_monthly".to_owned(),
                    label: Some("Monthly plan".to_owned()),
                },
            ]),
            colors: fr_paywalls::gallery::TemplateColors {
                accent: Some("#ff8a00".to_owned()),
                background: Some("#101828".to_owned()),
                text: Some("#f9fafb".to_owned()),
            },
            image_url: Some("https://api.example.test/media/hero.png".to_owned()),
            image_width: Some(1500.0),
            image_height: Some(1000.0),
            icon_base_url: Some("https://api.example.test/assets/icons".to_owned()),
            terms_url: Some("https://github.com/fullappio/fullrevenue".to_owned()),
            privacy_url: Some("https://github.com/fullappio/fullrevenue".to_owned()),
            locale: Some("pt_BR".to_owned()),
            now: ts(NOW).timestamp_millis(),
        },
    )
    .expect("the feature hero template builds");
    assert_eq!(
        read["components"]["draft"]["components_config"],
        expected["components_config"]
    );
    assert_eq!(
        read["components"]["draft"]["components_localizations"],
        expected["components_localizations"]
    );
    assert_eq!(
        read["components"]["draft"]["default_locale"],
        json!("pt_BR")
    );
    // The offering now has a paywall: a second one is the same 409 as the draft body's.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"template_id": "minimal", "offering_id": "ofr_gallery"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        conflict("That offering already has a paywall.", "offering_id")
    );
    // Unknown and cross-project offerings are 404s before the document is built.
    for offering in ["ofr_nope", "ofr_other"] {
        let (status, body) = post(
            &router,
            "/v2/projects/proj_pw/paywalls",
            ADMIN,
            json!({"template_id": "minimal", "offering_id": offering}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{offering}: {body}");
        assert_eq!(
            body,
            error(
                "resource_missing",
                "Offering not found.",
                StatusCode::NOT_FOUND,
                false
            )
        );
    }
    // The countdown template ends two days after the request time.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"template_id": "countdown_offer"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let countdown_id = id_of(&created);
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{countdown_id}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["components"]["draft"]["components_config"]["base"]["stack"]["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["type"] == "countdown")
            .expect("a countdown")["style"]["date"],
        json!("2026-09-03T12:00:00Z")
    );
    // Malformed JSON is `{}` here (`c.req.json().catch(() => ({}))`), not a 400 invalid_request.
    let payload = Body::from("{not json");
    let request = Request::builder()
        .method(Method::POST)
        .uri("/v2/projects/proj_pw/paywalls")
        .header(http::header::HOST, HOST)
        .header(http::header::COOKIE, "fr_session=sess_admin")
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(payload)
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body, param_error("offering_id: Required", "offering_id"));
    // A JSON `null` body throws at the `in` test: the generic 500.
    let (status, body) = send(
        &router,
        Method::POST,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        None,
        Some(&Value::Null),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(
        body,
        error(
            "server_error",
            "There was an internal server error.",
            StatusCode::INTERNAL_SERVER_ERROR,
            true
        )
    );
    // An array body is `Expected object, received array` with the create route's fallback param.
    let (status, body) = post(&router, "/v2/projects/proj_pw/paywalls", ADMIN, json!([])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(": Expected object, received array", "offering_id")
    );
    // Unknown offering, and another project's offering, are 404s.
    for offering in ["ofr_nope", "ofr_other"] {
        let (status, body) = post(
            &router,
            "/v2/projects/proj_pw/paywalls",
            ADMIN,
            json!({"offering_id": offering}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{offering}: {body}");
        assert_eq!(
            body,
            error(
                "resource_missing",
                "Offering not found.",
                StatusCode::NOT_FOUND,
                false
            )
        );
    }
    // The 1 MB rule applies to the draft create body before the insert.
    let huge = "x".repeat(1_000_001);
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls",
        ADMIN,
        json!({"components_config": {"huge": huge}, "components_localizations": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "components_config and components_localizations together are larger than 1 MB.",
            "components_config"
        )
    );

    // 4. Update: the draft starts from the previous draft, the revision bumps, the answer is base.
    let path = "/v2/projects/proj_pw/paywalls/pw_draft";
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 1, "components_localizations": {"en_US": {"title": "Go Pro"}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        paywall_base(
            "pw_draft",
            None,
            None,
            "2026-01-11T00:00:00Z",
            None,
            true,
            2
        )
    );
    let (status, read) = call(&router, &format!("{path}?expand=components"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let draft = version_shape(&json!({
        "revision": 2,
        "components_config": {},
        "components_localizations": {"en_US": {"title": "Go Pro"}},
        "default_locale": "en_US",
        "automatically_scale_font_size": true,
    }));
    assert_eq!(
        read["components"]["draft"], draft,
        "the draft keeps the old components_config and bumps the revision"
    );
    // The same update again is a 409 naming `revision`.
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 1, "components_localizations": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        conflict(
            "The paywall is at revision 2, not 1. Fetch it again and retry.",
            "revision"
        )
    );
    // Every member is written and read back; a snapshot exposes exit_offers and the Play setting.
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({
            "revision": 2,
            "name": "Renamed",
            "default_locale": "fr_FR",
            "components_config": {"stack": {"type": "stack", "children": ["a"]}},
            "components_localizations": {"fr_FR": {"title": "Bonjour"}},
            "automatically_scale_font_size": false,
            "exit_offers": {"enabled": true},
            "state_declarations": {"selected": "annual"},
            "play_store_product_change_mode": {"mode": "immediate"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revision"], json!(3));
    assert_eq!(body["name"], json!("Renamed"));
    assert_eq!(body["automatically_scale_font_size"], json!(false));
    let (status, snapshot) = post(
        &router,
        &format!("{path}/versions"),
        ADMIN,
        json!({"name": "All members"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{snapshot}");
    assert_eq!(
        snapshot["components_config"],
        json!({"stack": {"type": "stack", "children": ["a"]}})
    );
    assert_eq!(
        snapshot["components_localizations"],
        json!({"fr_FR": {"title": "Bonjour"}})
    );
    assert_eq!(snapshot["default_locale"], json!("fr_FR"));
    assert_eq!(snapshot["automatically_scale_font_size"], json!(false));
    assert_eq!(snapshot["exit_offers"], json!({"enabled": true}));
    assert_eq!(
        snapshot["state_declarations"],
        json!({"selected": "annual"})
    );
    assert_eq!(
        snapshot["play_store_product_change_mode"],
        json!({"mode": "immediate"})
    );
    assert_eq!(snapshot["revision"], json!(3));
    // Body failures, in the schema's order.
    for (body, expected) in [
        (json!({}), param_error("revision: Required", "revision")),
        (
            json!({"revision": "3"}),
            param_error("revision: Expected number, received string", "revision"),
        ),
        (
            json!({"revision": 3.5}),
            param_error("revision: Expected integer, received float", "revision"),
        ),
        (
            json!({"revision": 3, "components_config": []}),
            param_error(
                "components_config: Expected object, received array",
                "components_config",
            ),
        ),
        (
            json!({"revision": 3, "components_localizations": {"en_US": 1}}),
            param_error(
                "components_localizations.en_US: Expected object, received number",
                "components_localizations.en_US",
            ),
        ),
        (
            json!({"revision": 3, "exit_offers": "x"}),
            param_error(
                "exit_offers: Expected object, received string",
                "exit_offers",
            ),
        ),
        (
            json!({"revision": 3, "bogus": 1}),
            root_param_error("Unrecognized key(s) in object: 'bogus'"),
        ),
    ] {
        let (status, answer) = patch(&router, path, ADMIN, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer, expected, "{body}");
    }
    // The size check precedes the revision guard: a huge body with a stale revision is a 400.
    let huge = "x".repeat(1_000_001);
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 1, "components_config": {"huge": huge}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "components_config and components_localizations together are larger than 1 MB.",
            "components_config"
        )
    );
    // Malformed JSON on an update is `invalid_request` (it goes through `readJson`).
    let request = Request::builder()
        .method(Method::PATCH)
        .uri(path)
        .header(http::header::HOST, HOST)
        .header(http::header::COOKIE, "fr_session=sess_admin")
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body,
        error(
            "invalid_request",
            "The request body is not valid JSON.",
            StatusCode::BAD_REQUEST,
            false
        )
    );
    // Offering changes: attach, taken 409, detach.
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 3, "offering_id": "ofr_taken"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offering_id"], json!("ofr_taken"));
    let (status, body) = patch(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_changes",
        ADMIN,
        json!({"revision": 3, "offering_id": "ofr_taken"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        conflict("That offering already has a paywall.", "offering_id")
    );
    // Attaching the offering the paywall already holds is not a conflict.
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 4, "offering_id": "ofr_taken"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 5, "offering_id": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offering_id"], Value::Null);
    // Another project's offering is a 404; another project's paywall is a 404.
    let (status, body) = patch(
        &router,
        path,
        ADMIN,
        json!({"revision": 6, "offering_id": "ofr_other"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Offering not found."));
    let (status, body) = patch(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_other",
        ADMIN,
        json!({"revision": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Paywall not found."));
    // The POST alias takes the same body.
    let (status, body) = send(
        &router,
        Method::POST,
        "/v2/projects/proj_pw/paywalls/pw_empty",
        ADMIN,
        None,
        Some(&json!({"revision": 1, "name": "By POST"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("By POST"));

    // 5. Publish: the draft must validate against the offering's packages.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_invalid/actions/publish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "The paywall would not render in the SDK: components_config.base: components_config.base is required.",
            Some("components_config.base")
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft/actions/publish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "Attach the paywall to an offering before publishing it.",
            Some("offering_id")
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_published/actions/publish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable("There are no unpublished changes to publish.", None)
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/actions/publish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        paywall_base(
            "pw_valid",
            Some("Valid draft"),
            Some("ofr_valid"),
            "2026-01-14T00:00:00Z",
            Some(NOW),
            true,
            4
        )
    );
    // Published: the draft is gone, the published revision is the draft's, row revision unchanged.
    let (status, read) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid?expand=components",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["components"]["draft"], Value::Null);
    assert_eq!(read["components"]["published"]["revision"], json!(4));
    assert_eq!(
        read["components"]["published"]["components_config"],
        empty_components_config()
    );
    assert_eq!(
        read["components"]["published"],
        version_shape(&json!({
            "revision": 4,
            "components_config": empty_components_config(),
            "components_localizations": {"en_US": {}},
            "default_locale": "en_US",
            "automatically_scale_font_size": true,
        }))
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/actions/publish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable("There are no unpublished changes to publish.", None)
    );

    // 6. Unpublish: the published content becomes the draft when there is no newer draft.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/actions/unpublish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published_at"], Value::Null);
    let (status, read) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid?expand=components",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["components"]["published"], Value::Null);
    assert_eq!(read["components"]["draft"]["revision"], json!(4));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/actions/unpublish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body, unprocessable("The paywall is not published.", None));
    // With a newer draft, unpublish keeps it.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_changes/actions/unpublish",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, read) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_changes?expand=components",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["components"]["draft"]["revision"], json!(3));
    assert_eq!(
        read["components"]["draft"]["state_declarations"],
        json!({"selected": "annual"})
    );

    // 7. Attach and detach an offering.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/actions/attach_offering",
        ADMIN,
        json!({"offering_id": "ofr_nopkgs"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offering_id"], json!("ofr_nopkgs"));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/actions/attach_offering",
        ADMIN,
        json!({"offering_id": "ofr_taken"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/actions/detach_offering",
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offering_id"], Value::Null);
    // Attaching an offering the paywall already holds is not a conflict; a malformed body is a 400.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/actions/attach_offering",
        ADMIN,
        json!({"offering_id": "ofr_taken"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/actions/attach_offering",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body, param_error("offering_id: Required", "offering_id"));

    // 8. Duplicate: the draft by default, a published source, a new offering.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft/actions/duplicate",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let dup_id = id_of(&body);
    assert_eq!(body["name"], json!("Renamed Copy"));
    assert_eq!(body["offering_id"], Value::Null);
    assert_eq!(body["revision"], json!(1));
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{dup_id}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["components"]["draft"]["revision"], json!(1));
    assert_eq!(read["components"]["published"], Value::Null);
    // A published source on a paywall that was never published is a 409.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft/actions/duplicate",
        ADMIN,
        json!({"source_version": "published"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        conflict(
            "The paywall is not published, so there is no published version to duplicate.",
            "source_version"
        )
    );
    // A duplicate can create its offering; the same lookup key twice is a 409.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft/actions/duplicate",
        ADMIN,
        json!({
            "name": "Summer copy",
            "source_version": "draft",
            "offering": {"lookup_key": "summer", "display_name": "Summer sale"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], json!("Summer copy"));
    let summer_id = id_of(&body);
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{summer_id}?expand=offering"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["offering"]["lookup_key"], json!("summer"));
    assert_eq!(read["offering"]["display_name"], json!("Summer sale"));
    assert_eq!(read["offering"]["is_current"], json!(false));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft/actions/duplicate",
        ADMIN,
        json!({"offering": {"lookup_key": "summer", "display_name": "Again"}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        conflict(
            "An offering with lookup key summer already exists.",
            "offering.lookup_key"
        )
    );
    // A published source copies the published document.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_published/actions/duplicate",
        ADMIN,
        json!({"source_version": "published"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], json!("Published only Copy"));
    let published_copy = id_of(&body);
    let (status, read) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/{published_copy}?expand=components"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["components"]["draft"]["components_config"],
        empty_components_config()
    );
    assert_eq!(read["components"]["published"], Value::Null);

    // 9. Snapshots: save, list, read, restore.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/versions",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body, param_error("name: Required", "name"));
    let (status, saved) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/versions",
        ADMIN,
        json!({"name": "Before the summer test"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let version_id = id_of(&saved);
    assert!(
        version_id.starts_with("pwv") && version_id.len() == 17,
        "{version_id}"
    );
    assert_eq!(saved["object"], json!("paywall_version"));
    assert_eq!(saved["revision"], json!(4));
    assert_eq!(saved["created_at"], ms(NOW));
    let (status, list) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/versions",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list,
        json!({
            "object": "list",
            "items": [{
                "object": "paywall_version",
                "id": version_id,
                "name": "Before the summer test",
                "revision": 4,
                "created_at": ms(NOW),
            }],
            "next_page": null,
            "url": "/v2/projects/proj_pw/paywalls/pw_valid/versions",
        })
    );
    let (status, one) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/pw_valid/versions/{version_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["components_config"], empty_components_config());
    assert_eq!(one["components_localizations"], json!({"en_US": {}}));
    let (status, body) = post(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/pw_valid/versions/{version_id}/actions/restore"),
        ADMIN,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revision"], json!(5));
    assert_eq!(body["components"]["draft"]["revision"], json!(5));
    assert_eq!(
        body["components"]["draft"]["components_config"],
        empty_components_config()
    );
    // A paywall with no content has nothing to snapshot; unknown versions are 404s.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_nothing/versions",
        ADMIN,
        json!({"name": "Nothing"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable("The paywall has no content to snapshot.", None)
    );
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_valid/versions/pwv_nope",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Paywall version not found."));

    // 10. The template form.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/template",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "paywall_template", "paywall_id": "pw_empty", "template": null})
    );
    let template = json!({"template_id": "hero", "app_name": "Scanner", "accent": "#112233"});
    let (status, body) = send(
        &router,
        Method::PUT,
        "/v2/projects/proj_pw/paywalls/pw_empty/template",
        ADMIN,
        None,
        Some(&json!({"template": template})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "paywall_template", "paywall_id": "pw_empty", "template": template})
    );
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_empty/template",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["template"], template);
    let (status, body) = send(
        &router,
        Method::PUT,
        "/v2/projects/proj_pw/paywalls/pw_empty/template",
        ADMIN,
        None,
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body, param_error("template: Required", "template"));
    let huge = "x".repeat(50_001);
    let (status, body) = send(
        &router,
        Method::PUT,
        "/v2/projects/proj_pw/paywalls/pw_empty/template",
        ADMIN,
        None,
        Some(&json!({"template": {"huge": huge}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error("template is larger than 50 KB.", "template")
    );

    // 11. Delete: the answer, then 404; a deleted paywall takes its snapshots with it.
    let (status, body) = send(
        &router,
        Method::DELETE,
        "/v2/projects/proj_pw/paywalls/pw_empty",
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "paywall", "id": "pw_empty", "deleted_at": ms(NOW)})
    );
    let (status, body) = call(&router, "/v2/projects/proj_pw/paywalls/pw_empty", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = send(
        &router,
        Method::DELETE,
        "/v2/projects/proj_pw/paywalls/pw_empty",
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Paywall not found."));
    let (status, body) = send(
        &router,
        Method::DELETE,
        "/v2/projects/proj_pw/paywalls/pw_valid",
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &router,
        &format!("/v2/projects/proj_pw/paywalls/pw_valid/versions/{version_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Paywall not found."));

    // 12. AI generation without a model: the exact 503 before the body is read.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "x"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(
        body,
        error(
            "server_error",
            "No language model is configured. On a self-hosted server set AI_GATEWAY_API_KEY, OPENAI_API_KEY or ANTHROPIC_API_KEY.",
            StatusCode::SERVICE_UNAVAILABLE,
            false
        )
    );
    // With a model: body validation, the offering and its packages, then the four limits.
    let configured = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_paywall_ai(Some(fr_api::PaywallAi {
            provider: "Vercel AI Gateway",
            model: "openai/gpt-6-luna".to_owned(),
        })),
    );
    for (body, expected) in [
        (
            json!({"prompt": "  ab  "}),
            param_error(
                "prompt: String must contain at least 3 character(s)",
                "prompt",
            ),
        ),
        (
            json!({"prompt": "make it", "brand_colors": ["#112233", "#11223", "#112233", "#112233"]}),
            param_error(
                "brand_colors: Array must contain at most 3 element(s)",
                "brand_colors",
            ),
        ),
        (
            json!({"prompt": "make it", "locale": "english"}),
            param_error(
                "locale: must be a locale id such as en_US or pt_BR",
                "locale",
            ),
        ),
        (
            json!({"prompt": "make it", "x": 1}),
            root_param_error("Unrecognized key(s) in object: 'x'"),
        ),
    ] {
        let (status, answer) = post(
            &configured,
            "/v2/projects/proj_pw/paywalls/generate",
            ADMIN,
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer, expected, "{body}");
    }
    let (status, body) = post(
        &configured,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "make it", "offering_id": "ofr_nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Offering not found."));
    let (status, body) = post(
        &configured,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "make it", "offering_id": "ofr_nopkgs"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "This offering has no packages. Add packages to it, or generate without an offering.",
            "offering_id"
        )
    );
    let (status, body) = post(
        &configured,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "make it", "offering_id": "ofr_default"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(
        body,
        error(
            "server_error",
            "The language model did not finish the paywall. Try again.",
            StatusCode::BAD_GATEWAY,
            true
        )
    );
    // The project's 5-second window counts the previous call.
    let (status, body) = post(
        &configured,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "make it again"}),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(
        body,
        error(
            "rate_limit_error",
            "One paywall generation every 5 seconds. Try again in a moment.",
            StatusCode::TOO_MANY_REQUESTS,
            true
        )
    );
    // A model that answers like a well-behaved designer: the pipeline runs against the offering's
    // packages and the paywall comes back with its steps.
    let designer = fr_api::router_with_state(
        AppState::with_clock(&url, ts("2026-09-01T12:00:30Z")).with_paywall_model(
            std::sync::Arc::new(fr_api::paywall_ai::FakeModel::designer()),
        ),
    );
    let (status, body) = post(
        &designer,
        "/v2/projects/proj_pw/paywalls/generate",
        ADMIN,
        json!({"prompt": "A calm sleep app", "app_name": "Drift", "offering_id": "ofr_default"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("paywall_generation"));
    assert_eq!(body["provider"], json!("Fake"));
    assert_eq!(body["default_locale"], json!("en_US"));
    assert!(
        body["components_config"]["base"]["stack"].is_object(),
        "{body}"
    );
    let steps: Vec<&str> = body["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        steps,
        ["brief", "packages", "draft", "check", "fix", "translate"]
    );

    // 13. Auth: 401 without a session, 403 for a role or key without the write scope, 404 for
    //     another project, on every write path.
    let writes = [
        (Method::POST, "/v2/projects/proj_pw/paywalls".to_owned()),
        (
            Method::PATCH,
            "/v2/projects/proj_pw/paywalls/pw_draft".to_owned(),
        ),
        (
            Method::DELETE,
            "/v2/projects/proj_pw/paywalls/pw_draft".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/actions/publish".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/actions/unpublish".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/actions/attach_offering".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/actions/detach_offering".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/actions/duplicate".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/versions".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/pw_draft/versions/pwv_x/actions/restore".to_owned(),
        ),
        (
            Method::PUT,
            "/v2/projects/proj_pw/paywalls/pw_draft/template".to_owned(),
        ),
        (
            Method::POST,
            "/v2/projects/proj_pw/paywalls/generate".to_owned(),
        ),
    ];
    for (method, path) in &writes {
        let (status, body) =
            send(&router, method.clone(), path, None, None, Some(&json!({}))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(
            body["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>."),
            "{path}"
        );
        let (status, body) = send(
            &router,
            method.clone(),
            path,
            Some("fr_session=sess_expired"),
            None,
            Some(&json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            body["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>.")
        );
        let (status, body) = send(
            &router,
            method.clone(),
            path,
            VIEWER,
            None,
            Some(&json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert_eq!(
            body["message"],
            json!("Your role in this project (viewer) does not allow this. Ask a project admin."),
            "{path}"
        );
        let (status, _) = send(
            &router,
            method.clone(),
            path,
            MEMBER,
            None,
            Some(&json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        let (status, body) = send(
            &router,
            method.clone(),
            path,
            OUTSIDER,
            None,
            Some(&json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(body["message"], json!("Project not found."), "{path}");
        let (status, body) = send(
            &router,
            method.clone(),
            path,
            None,
            READ_KEY,
            Some(&json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert_eq!(
            body["message"],
            json!(
                "This API key is missing the permission(s): project_configuration:offerings:read_write."
            ),
            "{path}"
        );
    }
    // The reads the editor also makes with the same paths keep their read scope.
    for (method, path) in [
        (
            Method::GET,
            "/v2/projects/proj_pw/paywalls/pw_draft/versions",
        ),
        (
            Method::GET,
            "/v2/projects/proj_pw/paywalls/pw_draft/template",
        ),
    ] {
        let (status, _) = send(&router, method, path, VIEWER, None, None).await;
        assert_eq!(status, StatusCode::OK, "{path}");
    }
    // A read_write key writes; another project's key is a 404 before any lookup.
    let (status, body) = send(
        &router,
        Method::POST,
        "/v2/projects/proj_pw/paywalls",
        None,
        RW_KEY,
        Some(&json!({"offering_id": "ofr_nopkgs"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &router,
        Method::POST,
        "/v2/projects/proj_pw/paywalls",
        None,
        Some("Bearer sk_other_test"),
        Some(&json!({"offering_id": "ofr_free"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
}
