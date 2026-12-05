//! Hosted web pages (port of `apps/server/src/routes/pay.ts`).
//!
//! Purchase links and funnels at `/pay/<project>/<slug>`, their success pages, redemption links at
//! `/pay/r/<token>`, and the calls the pages make (`/pay/api/…`). No sign-in: these are public
//! pages. The rendering lives in [`crate::web_pages`] and the checkout/redemption services in
//! [`crate::web_checkout`].
//!
//! Gaps: verified custom domains and a `FULLREVENUE_PAY_URL` on its own host (pages at that host's
//! root, its `/api/…` calls) are not rewritten here yet, so the routes always answer under `/pay`.
//! The funnel events endpoint records through `crate::funnel_events`, which also queues the
//! FUNNEL_* event to the webhooks and integrations that want funnel analytics.

use std::collections::BTreeMap;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::web_checkout::{self, WebFailure};

// The public asset CDN, Verified Metrics pages and share cards (declared here, not in `lib.rs`:
// `pay::routes()` is already merged, so the block adds no merge line there).
#[path = "public_pages.rs"]
pub(crate) mod public_pages;
use crate::web_pages::{
    PageLook, PagePackage, PageSuccess, RenderContext, RenderInput, RenderUrls, look_of,
    price_labels, purchase_link_funnel, render_funnel_page, render_message_page,
};

// The other public pages live next to this module and are compiled from here so `lib.rs` keeps
// one merge line for every unauthenticated page (the same trick as `public_pages` below):
//   - `lifecycle_public`: the links in win-back and payment-recovery emails, Apple's Retention
//     Messaging call;
//   - `support_apps_public`: Intercom's Canvas Kit call;
//   - `pay_public`: the same hosted pages at a pay host's own root (`/api/…`, `/r/…`,
//     `/<project>/<slug>`), for a deployment that answers the pay host without a rewrite layer.
#[path = "lifecycle_public.rs"]
pub(crate) mod lifecycle_public;
#[path = "pay_public.rs"]
mod pay_public;
#[path = "support_apps_public.rs"]
mod support_apps_public;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/pay/api/checkout", post(checkout))
        .route("/pay/api/discount", post(discount))
        .route("/pay/api/events", post(events))
        .route("/pay/r/{token}", get(redemption_page))
        .route("/pay/{project}/_/success", get(sdk_success))
        .route("/pay/{project}/_/cancel", get(sdk_cancel))
        .route("/pay/{project}/{slug}/success", get(success))
        .route("/pay/{project}/{slug}", get(page))
        .merge(public_pages::routes())
        .merge(lifecycle_public::routes())
        .merge(support_apps_public::routes())
        .merge(pay_public::routes())
}

// ---- HTML ------------------------------------------------------------------------------------

fn nonce() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        bytes = *b"0123456789abcdef";
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn html_response(body: String, nonce: &str, status: StatusCode) -> Response {
    let csp = format!(
        "default-src 'none'; img-src https: data:; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    );
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned()),
            (header::CONTENT_SECURITY_POLICY, csp),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::REFERRER_POLICY, "no-referrer".to_owned()),
            (
                header::HeaderName::from_static("x-content-type-options"),
                "nosniff".to_owned(),
            ),
        ],
        Body::from(body),
    )
        .into_response()
}

struct ResolvedPage {
    kind: PageKind,
    project_id: String,
    project_slug: String,
    slug: String,
    app: fr_db::catalog_v2::AppCatalogRow,
}

enum PageKind {
    Link(fr_db::web::PurchaseLinkRow),
    Funnel(fr_db::web::FunnelRow),
}

fn message_response(
    status: StatusCode,
    title: &str,
    text: &str,
    look: Option<&PageLook>,
    theme: Option<&Value>,
) -> Response {
    let nonce = nonce();
    html_response(
        render_message_page(title, text, look, theme, Some(&nonce), None),
        &nonce,
        status,
    )
}

async fn app_for(
    client: &fr_db::Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Option<fr_db::catalog_v2::AppCatalogRow>, WebFailure> {
    if let Some(app_id) = app_id
        && let Some(app) = fr_db::catalog_v2::app(client, project_id, app_id).await?
    {
        return Ok(Some(app));
    }
    let apps = crate::web::stripe_apps(client, project_id)
        .await
        .map_err(|error| WebFailure::Internal(error.message))?;
    Ok(apps
        .iter()
        .find(|app| crate::web::stripe_reachable(app))
        .cloned()
        .or_else(|| apps.first().cloned()))
}

async fn page_of(
    client: &fr_db::Client,
    project_slug: &str,
    slug: &str,
) -> Result<Option<ResolvedPage>, WebFailure> {
    let Some(domain) = fr_db::web::web_domain_by_slug(client, project_slug).await? else {
        return Ok(None);
    };
    if let Some(link) = fr_db::web::purchase_link_of_slug(client, &domain.project_id, slug).await? {
        let Some(app) = app_for(client, &domain.project_id, Some(&link.app_id)).await? else {
            return Ok(None);
        };
        return Ok(Some(ResolvedPage {
            kind: PageKind::Link(link),
            project_id: domain.project_id,
            project_slug: project_slug.to_owned(),
            slug: slug.to_owned(),
            app,
        }));
    }
    let Some(funnel) = fr_db::web::funnel_of_slug(client, &domain.project_id, slug).await? else {
        return Ok(None);
    };
    if funnel.published.is_none() {
        return Ok(None);
    }
    let Some(app) = app_for(client, &domain.project_id, funnel.app_id.as_deref()).await? else {
        return Ok(None);
    };
    Ok(Some(ResolvedPage {
        kind: PageKind::Funnel(funnel),
        project_id: domain.project_id,
        project_slug: project_slug.to_owned(),
        slug: slug.to_owned(),
        app,
    }))
}

fn link_closed(page: &ResolvedPage, now: DateTime<Utc>) -> bool {
    match &page.kind {
        PageKind::Link(link) => {
            link.disabled_at.is_some() || link.expires_at.is_some_and(|expires| expires <= now)
        }
        PageKind::Funnel(_) => false,
    }
}

/// `docOf`: a link's two steps, or a funnel's published copy, with the web config's look.
async fn doc_of(
    client: &fr_db::Client,
    page: &ResolvedPage,
    config: &Map<String, Value>,
) -> Result<Value, WebFailure> {
    match &page.kind {
        PageKind::Funnel(funnel) => Ok(funnel
            .published
            .clone()
            .unwrap_or_else(|| json!({"theme": crate::web::default_theme_value(), "steps": []}))),
        PageKind::Link(link) => {
            let offering =
                fr_db::catalog_v2::offering(client, &page.project_id, &link.offering_id).await?;
            let title = offering
                .as_ref()
                .map(|offering| offering.display_name.clone())
                .unwrap_or_else(|| "Choose your plan".to_owned());
            let key = offering
                .as_ref()
                .map(|offering| offering.lookup_key.clone())
                .unwrap_or_default();
            let mut doc = purchase_link_funnel(&title, &key, true);
            let mut theme = crate::web::default_theme();
            if let Some(Value::Object(stored)) = config.get("theme") {
                for (key, value) in stored {
                    theme.insert(key.clone(), value.clone());
                }
            }
            doc["theme"] = Value::Object(theme);
            if let Some(steps) = doc.get_mut("steps").and_then(Value::as_array_mut) {
                if let Some(paywall) = steps.first_mut().and_then(Value::as_object_mut)
                    && let Some(discount) = &link.discount_id
                {
                    paywall.insert("discount_id".to_owned(), json!(discount));
                }
                if let Some(success) = steps.get_mut(1).and_then(Value::as_object_mut) {
                    if let Some(title) = config.get("success_title").and_then(Value::as_str) {
                        success.insert("title".to_owned(), json!(title));
                    }
                    if let Some(body) = config.get("success_body").and_then(Value::as_str) {
                        success.insert("body".to_owned(), json!(body));
                    }
                }
            }
            Ok(doc)
        }
    }
}

fn per_month(
    amount_minor: i64,
    interval: Option<&str>,
    interval_count: Option<i32>,
) -> Option<f64> {
    let interval = interval?;
    let n = f64::from(interval_count.unwrap_or(1));
    let months = match interval {
        "year" => 12.0 * n,
        "month" => n,
        "week" => 7.0 * n / 30.4,
        _ => n / 30.4,
    };
    Some(amount_minor as f64 / months)
}

/// `packagesOf`: the page packages of every offering a paywall step names.
async fn packages_of(
    client: &fr_db::Client,
    page: &ResolvedPage,
    doc: &Value,
) -> Result<BTreeMap<String, Vec<PagePackage>>, WebFailure> {
    let mut out: BTreeMap<String, Vec<PagePackage>> = BTreeMap::new();
    let steps = doc
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for step in steps {
        let Some(step) = step.as_object() else {
            continue;
        };
        if step.get("type").and_then(Value::as_str) != Some("paywall") {
            continue;
        }
        let key = step
            .get("offering")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if out.contains_key(&key) {
            continue;
        }
        let offering =
            fr_db::web_checkout::offering_by_key(client, &page.project_id, Some(&key)).await?;
        let mut packages = Vec::new();
        if let Some(offering) = &offering {
            let rows = fr_db::web_checkout::web_packages(
                client,
                &page.project_id,
                &page.app.id,
                &offering.id,
            )
            .await?;
            for row in &rows {
                let name = Some(row.package.display_name.clone())
                    .filter(|name| !name.is_empty())
                    .or_else(|| row.product.display_name.clone())
                    .unwrap_or_else(|| row.package.lookup_key.clone());
                let (price, period, detail) = price_labels(
                    row.web.amount_minor,
                    &row.web.currency,
                    row.web.interval.as_deref(),
                    row.web.interval_count,
                    row.web.trial_days,
                );
                packages.push(PagePackage {
                    id: row.package.lookup_key.clone(),
                    name,
                    price,
                    period,
                    detail,
                    badge: None,
                });
            }
            // "Save N%" on the cheapest per-month package when there is a pricier one in the same
            // currency.
            let monthly: Vec<(usize, f64)> = rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    per_month(
                        row.web.amount_minor,
                        row.web.interval.as_deref(),
                        row.web.interval_count,
                    )
                    .map(|months| (index, months))
                })
                .collect();
            if monthly.len() > 1 {
                let (best_index, best) = monthly
                    .iter()
                    .copied()
                    .reduce(|a, b| if b.1 < a.1 { b } else { a })
                    .expect("non-empty");
                let (worst_index, worst) = monthly
                    .iter()
                    .copied()
                    .filter(|(index, _)| rows[*index].web.currency == rows[best_index].web.currency)
                    .reduce(|a, b| if b.1 > a.1 { b } else { a })
                    .expect("non-empty");
                let save = ((1.0 - best / worst) * 100.0).round() as i64;
                if save >= 5 {
                    packages[best_index].badge = Some(format!("Save {save}%"));
                }
                let _ = worst_index;
            }
        }
        out.insert(key, packages);
    }
    Ok(out)
}

fn utm_query(uri: &Uri) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(query) = uri.query() {
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if key.starts_with("utm_")
                && key.len() <= 24
                && key
                    .chars()
                    .skip(4)
                    .all(|c| c.is_ascii_lowercase() || c == '_')
            {
                out.insert(key.into_owned(), value.chars().take(200).collect());
            }
        }
    }
    out
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    if getrandom::getrandom(&mut buffer).is_err() {
        return "0".repeat(bytes * 2);
    }
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---- Pages -----------------------------------------------------------------------------------

pub(crate) async fn page(
    State(state): State<AppState>,
    Path((project, slug)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return message_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong",
            "This server is not ready.",
            None,
            None,
        );
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("pay page: connect failed: {error}");
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This server is not ready.",
                None,
                None,
            );
        }
    };
    let Some(page) = page_of(&client, &project, &slug).await.ok().flatten() else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Page not found",
            "This page does not exist or is no longer published.",
            None,
            None,
        );
    };
    let config = match crate::web::web_config_of(&client, &page.app).await {
        Ok(config) => config,
        Err(error) => {
            eprintln!("pay page config: {error:?}");
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This page could not load.",
                None,
                None,
            );
        }
    };
    let look = look_of(&config.config);
    if link_closed(&page, now) {
        return message_response(
            StatusCode::GONE,
            "This link has expired",
            "Ask for a new link, or open the app to buy there.",
            Some(&look),
            config.config.get("theme"),
        );
    }
    let doc = match doc_of(&client, &page, &config.config).await {
        Ok(doc) => doc,
        Err(error) => {
            eprintln!("pay page document: {error:?}");
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This page could not load.",
                Some(&look),
                config.config.get("theme"),
            );
        }
    };
    let packages = packages_of(&client, &page, &doc).await.unwrap_or_default();
    let query = utm_query(&uri);
    let title = match &page.kind {
        PageKind::Funnel(_) => config
            .config
            .get("app_name")
            .and_then(Value::as_str)
            .unwrap_or(&page.app.name)
            .to_owned(),
        PageKind::Link(_) => {
            let first = doc
                .get("steps")
                .and_then(Value::as_array)
                .and_then(|steps| steps.first())
                .and_then(|step| step.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("Choose your plan");
            format!(
                "{}: {first}",
                config
                    .config
                    .get("app_name")
                    .and_then(Value::as_str)
                    .unwrap_or(&page.app.name)
            )
        }
    };
    let context = RenderContext {
        project: Some(page.project_slug.clone()),
        slug: Some(page.slug.clone()),
        funnel_id: match &page.kind {
            PageKind::Funnel(funnel) => Some(funnel.id.clone()),
            PageKind::Link(_) => None,
        },
        link_id: match &page.kind {
            PageKind::Link(link) => Some(link.id.clone()),
            PageKind::Funnel(_) => None,
        },
        session_id: Some(random_hex(16)),
        app_user_id: query_value(&uri, "app_user_id").map(|id| id.chars().take(100).collect()),
        visitor_id: Some(format!("$RCAnonymousID:{}", random_hex(16))),
        email: query_value(&uri, "email").map(|email| email.chars().take(254).collect()),
        code: query_value(&uri, "code").map(|code| code.chars().take(64).collect()),
        canceled: query_value(&uri, "canceled").as_deref() == Some("1"),
        query,
    };
    let input = RenderInput {
        funnel: doc,
        look,
        packages,
        live: true,
        start_step_id: None,
        urls: Some(RenderUrls {
            checkout: Some("/pay/api/checkout".to_owned()),
            events: Some("/pay/api/events".to_owned()),
            discount: Some("/pay/api/discount".to_owned()),
        }),
        context: Some(context),
        success: None,
        notice: None,
        nonce: Some(nonce()),
        title: Some(title),
    };
    let nonce = input.nonce.clone().unwrap_or_default();
    html_response(render_funnel_page(&input), &nonce, StatusCode::OK)
}

fn query_value(uri: &Uri, key: &str) -> Option<String> {
    let query = uri.query()?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

pub(crate) async fn redemption_page(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    let Some(database_url) = state.database_url() else {
        return message_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong",
            "This server is not ready.",
            None,
            None,
        );
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This server is not ready.",
                None,
                None,
            );
        }
    };
    let rest = token.strip_prefix("frrt_").unwrap_or("");
    let valid = (20..=100).contains(&rest.len())
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    let row = if valid {
        fr_db::web_checkout::web_checkout_by_any_token_hash(
            &client,
            &fr_db::models::sha256_hex(&token),
        )
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let Some(row) = row else {
        return message_response(
            StatusCode::NOT_FOUND,
            "This link is not valid",
            "Check that you opened the whole link from your email. If it still does not work, contact the app's support.",
            None,
            None,
        );
    };
    let Some(app) = app_for(&client, &row.project_id, Some(&row.app_id))
        .await
        .ok()
        .flatten()
    else {
        return message_response(
            StatusCode::NOT_FOUND,
            "This link is not valid",
            "Check that you opened the whole link from your email. If it still does not work, contact the app's support.",
            None,
            None,
        );
    };
    let config = match crate::web::web_config_of(&client, &app).await {
        Ok(config) => config,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This page could not load.",
                None,
                None,
            );
        }
    };
    let look = look_of(&config.config);
    let app_name = config
        .config
        .get("app_name")
        .and_then(Value::as_str)
        .unwrap_or(&app.name);
    if row.redeemed_at.is_some() {
        return message_response(
            StatusCode::OK,
            "Already unlocked",
            &format!(
                "This purchase is already linked to an account in {app_name}. Open the app and sign in with that account."
            ),
            Some(&look),
            config.config.get("theme"),
        );
    }
    let scheme = config
        .config
        .get("app_scheme")
        .and_then(Value::as_str)
        .unwrap_or("app");
    let deep_link = web_checkout::deep_link_for(scheme, &token);
    let funnel = json!({
        "theme": config.config.get("theme").cloned().unwrap_or_else(crate::web::default_theme_value),
        "steps": [{"id": "open", "type": "success", "title": format!("Open {app_name}"), "body": "Tap the button on the phone where the app is installed. Your purchase unlocks as soon as the app opens.", "show_redemption": true}]
    });
    let input = RenderInput {
        funnel,
        look,
        packages: BTreeMap::new(),
        live: true,
        start_step_id: None,
        urls: None,
        context: None,
        success: Some(PageSuccess {
            status: "paid".to_owned(),
            redeem_url: Some(deep_link.clone()),
            deep_link: Some(deep_link),
            app_store_url: config
                .config
                .get("app_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            play_store_url: config
                .config
                .get("play_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        notice: None,
        nonce: Some(nonce()),
        title: Some(format!("Open {app_name}")),
    };
    let nonce = input.nonce.clone().unwrap_or_default();
    html_response(render_funnel_page(&input), &nonce, StatusCode::OK)
}

// ---- Checkout and completion -----------------------------------------------------------------

fn pay_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"message": message}))).into_response()
}

fn failure_response(failure: WebFailure) -> Response {
    match failure {
        WebFailure::Checkout(error) => pay_error(
            StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_REQUEST),
            &error.message,
        ),
        WebFailure::Internal(message) => {
            eprintln!("pay: {message}");
            pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.")
        }
    }
}

pub(crate) async fn checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.");
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error."),
    };
    let ip = crate::rejected::client_ip(&headers);
    match fr_db::rate_limit::hit(&client, &format!("pay-checkout:{ip}"), 30, 60_000, now).await {
        Ok(true) => {}
        Ok(false) => {
            return pay_error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts. Wait a minute and try again.",
            );
        }
        Err(error) => {
            eprintln!("pay checkout rate limit: {error}");
            return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.");
        }
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let (Some(project), Some(slug)) = (
        body.get("project").and_then(Value::as_str),
        body.get("slug").and_then(Value::as_str),
    ) else {
        return pay_error(StatusCode::NOT_FOUND, "This page no longer exists.");
    };
    let Some(page) = page_of(&client, project, slug).await.ok().flatten() else {
        return pay_error(StatusCode::NOT_FOUND, "This page no longer exists.");
    };
    if link_closed(&page, now) {
        return pay_error(StatusCode::GONE, "This link has expired.");
    }
    let config = match crate::web::web_config_of(&client, &page.app).await {
        Ok(config) => config,
        Err(_) => return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error."),
    };
    let doc = match doc_of(&client, &page, &config.config).await {
        Ok(doc) => doc,
        Err(failure) => return failure_response(failure),
    };
    let paywall = doc
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| {
            steps
                .iter()
                .find(|step| step.get("type").and_then(Value::as_str) == Some("paywall"))
        })
        .and_then(Value::as_object);
    let offering_key = match &page.kind {
        PageKind::Link(link) => Some(link.offering_id.as_str()),
        PageKind::Funnel(_) => paywall
            .and_then(|paywall| paywall.get("offering"))
            .and_then(Value::as_str),
    };
    let offering =
        match fr_db::web_checkout::offering_by_key(&client, &page.project_id, offering_key).await {
            Ok(offering) => offering,
            Err(failure) => return failure_response(failure.into()),
        };
    let Some(package) = body.get("package").and_then(Value::as_str) else {
        return pay_error(StatusCode::BAD_REQUEST, "Pick a plan.");
    };
    let Some(offering) = offering else {
        return pay_error(StatusCode::BAD_REQUEST, "Pick a plan.");
    };
    let mut attributes = Map::new();
    if matches!(&page.kind, PageKind::Funnel(_))
        && let Some(answers) = body.get("answers").and_then(Value::as_object)
    {
        for step in doc
            .get("steps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if step.get("type").and_then(Value::as_str) != Some("question") {
                continue;
            }
            let Some(attribute) = step.get("attribute").and_then(Value::as_str) else {
                continue;
            };
            let Some(step_id) = step.get("id").and_then(Value::as_str) else {
                continue;
            };
            let multiple = step
                .get("multiple")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let labels: Vec<&str> = step
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|option| option.get("label").and_then(Value::as_str))
                .collect();
            let answer = answers.get(step_id);
            let picked: Vec<&str> = match answer {
                Some(Value::Array(items)) => {
                    let slice = if multiple {
                        items.as_slice()
                    } else {
                        &items[..items.len().min(1)]
                    };
                    slice
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|value| labels.contains(value))
                        .collect()
                }
                Some(Value::String(value)) if labels.contains(&value.as_str()) => {
                    vec![value.as_str()]
                }
                _ => Vec::new(),
            };
            let mut unique: Vec<&str> = Vec::new();
            for value in picked {
                if !unique.contains(&value) {
                    unique.push(value);
                }
            }
            let joined = unique.join(", ");
            if !joined.is_empty() {
                attributes.insert(
                    attribute.to_owned(),
                    json!(joined.chars().take(500).collect::<String>()),
                );
            }
        }
    }
    let origin = crate::offerings::request_origin(&headers, &uri);
    let base = crate::web::pay_base_of(state.pay_url(), &origin);
    let page_url = format!("{base}/{}/{}", page.project_slug, page.slug);
    let (source_type, source_id, discount_id) = match &page.kind {
        PageKind::Link(link) => (
            "purchase_link".to_owned(),
            Some(link.id.clone()),
            link.discount_id.clone(),
        ),
        PageKind::Funnel(funnel) => (
            "funnel".to_owned(),
            Some(funnel.id.clone()),
            paywall
                .and_then(|paywall| paywall.get("discount_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
    };
    let input = web_checkout::StartInput {
        app: page.app.clone(),
        offering,
        package_key: package.to_owned(),
        source_type,
        source_id,
        discount_id,
        app_user_id: body
            .get("app_user_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        visitor_id: body
            .get("visitor_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        email: body.get("email").and_then(Value::as_str).map(str::to_owned),
        code: body
            .get("code")
            .and_then(Value::as_str)
            .map(|code| code.chars().take(64).collect()),
        funnel_session_id: if matches!(&page.kind, PageKind::Funnel(_)) {
            body.get("session")
                .and_then(Value::as_str)
                .map(|session| session.chars().take(80).collect())
        } else {
            None
        },
        attributes,
        page_url,
        success_url: None,
        cancel_url: None,
    };
    match web_checkout::start_checkout(&state, &mut client, input).await {
        Ok(started) => (
            StatusCode::OK,
            Json(json!({
                "url": started.url,
                "checkout_id": started.checkout.id,
            })),
        )
            .into_response(),
        Err(failure) => failure_response(failure),
    }
}

pub(crate) async fn discount(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.");
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error."),
    };
    let ip = crate::rejected::client_ip(&headers);
    match fr_db::rate_limit::hit(&client, &format!("pay-discount:{ip}"), 30, 60_000, now).await {
        Ok(true) => {}
        Ok(false) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"valid": false, "message": "Too many attempts. Wait a minute and try again."})),
            )
                .into_response();
        }
        Err(_) => return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error."),
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let (Some(project), Some(slug)) = (
        body.get("project").and_then(Value::as_str),
        body.get("slug").and_then(Value::as_str),
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"valid": false, "message": "Enter a code."})),
        )
            .into_response();
    };
    let Some(code) = body
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|code| !code.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"valid": false, "message": "Enter a code."})),
        )
            .into_response();
    };
    let Some(page) = page_of(&client, project, slug).await.ok().flatten() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"valid": false, "message": "Enter a code."})),
        )
            .into_response();
    };
    let config = match crate::web::web_config_of(&client, &page.app).await {
        Ok(config) => config,
        Err(_) => return pay_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error."),
    };
    let doc = match doc_of(&client, &page, &config.config).await {
        Ok(doc) => doc,
        Err(failure) => return failure_response(failure),
    };
    let paywall = doc
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| {
            steps
                .iter()
                .find(|step| step.get("type").and_then(Value::as_str) == Some("paywall"))
        })
        .and_then(Value::as_object);
    let offering_key = match &page.kind {
        PageKind::Link(link) => Some(link.offering_id.as_str()),
        PageKind::Funnel(_) => paywall
            .and_then(|paywall| paywall.get("offering"))
            .and_then(Value::as_str),
    };
    let offering =
        match fr_db::web_checkout::offering_by_key(&client, &page.project_id, offering_key).await {
            Ok(offering) => offering,
            Err(failure) => return failure_response(failure.into()),
        };
    let mut packages = Vec::new();
    if let Some(offering) = &offering {
        packages = match fr_db::web_checkout::web_packages(
            &client,
            &page.project_id,
            &page.app.id,
            &offering.id,
        )
        .await
        {
            Ok(packages) => packages,
            Err(failure) => return failure_response(failure.into()),
        };
    }
    let requested = body.get("package").and_then(Value::as_str);
    let package = requested
        .and_then(|requested| {
            packages
                .iter()
                .find(|package| package.package.lookup_key == requested)
        })
        .or_else(|| packages.first());
    let Some(package) = package else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"valid": false, "message": "Pick a plan first."})),
        )
            .into_response();
    };
    let app_user_id = body.get("app_user_id").and_then(Value::as_str);
    match web_checkout::discount_for_checkout(
        &state,
        &client,
        &page.project_id,
        &page.app.id,
        Some(&code.chars().take(64).collect::<String>()),
        None,
        &package.product,
        &package.web.currency,
        app_user_id,
        now,
    )
    .await
    {
        Ok(Some(applied)) => (
            StatusCode::OK,
            Json(json!({"valid": true, "message": format!("{} applied at checkout.", applied.label)})),
        )
            .into_response(),
        Ok(None) => (
            StatusCode::OK,
            Json(json!({"valid": false, "message": "This code is not valid."})),
        )
            .into_response(),
        Err(WebFailure::Checkout(error)) => (
            StatusCode::OK,
            Json(json!({"valid": false, "message": error.message})),
        )
            .into_response(),
        Err(failure) => failure_response(failure),
    }
}

pub(crate) async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => return StatusCode::NO_CONTENT.into_response(),
    };
    let ip = crate::rejected::client_ip(&headers);
    if !matches!(
        fr_db::rate_limit::hit(&client, &format!("pay-events:{ip}"), 300, 60_000, now).await,
        Ok(true)
    ) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let Some(event_type) = body.get("type").and_then(Value::as_str) else {
        return StatusCode::NO_CONTENT.into_response();
    };
    if !["funnel_viewed", "step_viewed", "step_completed"].contains(&event_type) {
        return StatusCode::NO_CONTENT.into_response();
    }
    let (Some(funnel_id), Some(session_id)) = (
        body.get("funnel_id").and_then(Value::as_str),
        body.get("session_id").and_then(Value::as_str),
    ) else {
        return StatusCode::NO_CONTENT.into_response();
    };
    if session_id.len() < 8
        || session_id.len() > 80
        || !session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return StatusCode::NO_CONTENT.into_response();
    }
    let Ok(Some(funnel)) = fr_db::web::funnel_of_id(&client, funnel_id).await else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let Some(doc) = funnel.published.clone() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let steps: Vec<Value> = doc
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let step_at = body.get("step_id").and_then(Value::as_str).and_then(|id| {
        steps
            .iter()
            .position(|step| step.get("id").and_then(Value::as_str) == Some(id))
    });
    if event_type != "funnel_viewed" && step_at.is_none() {
        return StatusCode::NO_CONTENT.into_response();
    }
    let step = step_at.map(|at| &steps[at]);
    let step_type = step
        .and_then(|step| step.get("type"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let answer = match body.get("answer") {
        Some(Value::String(text)) => json!(text.chars().take(200).collect::<String>()),
        Some(Value::Array(items)) => json!(
            items
                .iter()
                .filter_map(Value::as_str)
                .take(8)
                .map(|text| text.chars().take(200).collect::<String>())
                .collect::<Vec<_>>()
        ),
        _ => Value::Null,
    };
    // An email step reports only whether an address was given.
    let answer = if step_type.as_deref() == Some("email") {
        if answer == json!("skipped") {
            json!("skipped")
        } else if answer.is_null() || answer == json!("") || answer == json!([]) {
            Value::Null
        } else {
            json!("provided")
        }
    } else {
        answer
    };
    let app = app_for(&client, &funnel.project_id, funnel.app_id.as_deref())
        .await
        .ok()
        .flatten();
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let mut event = crate::funnel_events::FunnelEvent::new(
        &funnel.project_id,
        &funnel,
        session_id,
        event_type,
        now,
    );
    event.step_id = step
        .and_then(|step| step.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    event.step_index = step_at.and_then(|at| i64::try_from(at).ok());
    event.step_type = step_type;
    event.app_user_id = body
        .get("app_user_id")
        .and_then(Value::as_str)
        .map(|id| id.chars().take(100).collect());
    event.answer = answer;
    event.query = body
        .get("query")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    event.sandbox = app
        .as_ref()
        .is_some_and(|app| crate::web::stripe_mode_of(app) == json!("test"));
    event.client = Some(crate::funnel_events::FunnelClient {
        ip: Some(ip.clone()),
        user_agent: header("user-agent"),
        page_url: body
            .get("page_url")
            .and_then(Value::as_str)
            .map(str::to_owned),
    });
    event.opt_out = header("sec-gpc").as_deref() == Some("1");
    if let Err(error) = crate::funnel_events::record(&client, &event).await {
        eprintln!("funnel event: {error}");
    }
    StatusCode::NO_CONTENT.into_response()
}

// ---- Success pages ---------------------------------------------------------------------------

pub(crate) async fn sdk_success(
    State(state): State<AppState>,
    Path(project): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    let now = state.now();
    let (Some(co), Some(session_id)) = (query.get("co"), query.get("session_id")) else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Page not found",
            "This page does not exist.",
            None,
            None,
        );
    };
    let Some(database_url) = state.database_url() else {
        return message_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong",
            "This server is not ready.",
            None,
            None,
        );
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This server is not ready.",
                None,
                None,
            );
        }
    };
    let Ok(Some(domain)) = fr_db::web::web_domain_by_slug(&client, &project).await else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Page not found",
            "This page does not exist.",
            None,
            None,
        );
    };
    let Ok(Some(row)) = fr_db::stripe::web_checkout_by_id(&client, co).await else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout.",
            None,
            None,
        );
    };
    if row.project_id != domain.project_id {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout.",
            None,
            None,
        );
    }
    let Some(app) = app_for(&client, &domain.project_id, Some(&row.app_id))
        .await
        .ok()
        .flatten()
    else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout.",
            None,
            None,
        );
    };
    let look = crate::web::web_config_of(&client, &app)
        .await
        .ok()
        .map(|config| look_of(&config.config));
    let mail_base = web_checkout::mail_pay_base(
        &state,
        Some(&crate::offerings::request_origin(&headers, &uri)),
    );
    match crate::stripe_notifications::complete_checkout_row(
        &state,
        &mut client,
        &app,
        &row,
        session_id,
        now,
        mail_base.as_deref(),
    )
    .await
    {
        Ok(Some(completion)) if completion.row.id == *co => match completion.outcome {
            crate::stripe_notifications::HostedOutcome::Processing => message_response(
                StatusCode::ACCEPTED,
                "Payment processing",
                "Your payment is processing. You can return to the app; your purchase unlocks as soon as it is confirmed.",
                look.as_ref(),
                None,
            ),
            _ => message_response(
                StatusCode::OK,
                "Purchase complete",
                "Return to the app to start using your purchase.",
                look.as_ref(),
                None,
            ),
        },
        _ => message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout.",
            look.as_ref(),
            None,
        ),
    }
}

pub(crate) async fn sdk_cancel(State(_state): State<AppState>) -> Response {
    message_response(
        StatusCode::OK,
        "Checkout cancelled",
        "Nothing was charged. Return to the app.",
        None,
        None,
    )
}

pub(crate) async fn success(
    State(state): State<AppState>,
    Path((project, slug)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    let now = state.now();
    let (Some(co), Some(session_id)) = (query.get("co"), query.get("session_id")) else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Page not found",
            "This page does not exist.",
            None,
            None,
        );
    };
    let Some(database_url) = state.database_url() else {
        return message_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong",
            "This server is not ready.",
            None,
            None,
        );
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This server is not ready.",
                None,
                None,
            );
        }
    };
    let Some(page) = page_of(&client, &project, &slug).await.ok().flatten() else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Page not found",
            "This page does not exist.",
            None,
            None,
        );
    };
    let config = match crate::web::web_config_of(&client, &page.app).await {
        Ok(config) => config,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This page could not load.",
                None,
                None,
            );
        }
    };
    let look = look_of(&config.config);
    let origin = crate::offerings::request_origin(&headers, &uri);
    let mail_base = web_checkout::mail_pay_base(&state, Some(&origin));
    let Ok(Some(row)) = fr_db::stripe::web_checkout_by_id(&client, co).await else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout. If you paid, check your email for the receipt and contact support.",
            Some(&look),
            config.config.get("theme"),
        );
    };
    if row.project_id != page.project_id {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout. If you paid, check your email for the receipt and contact support.",
            Some(&look),
            config.config.get("theme"),
        );
    }
    let completion = crate::stripe_notifications::complete_checkout_row(
        &state,
        &mut client,
        &page.app,
        &row,
        session_id,
        now,
        mail_base.as_deref(),
    )
    .await;
    let Some(completion) = completion.ok().flatten() else {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout. If you paid, check your email for the receipt and contact support.",
            Some(&look),
            config.config.get("theme"),
        );
    };
    if completion.row.id != co.clone() {
        return message_response(
            StatusCode::NOT_FOUND,
            "Checkout not found",
            "We could not find this checkout. If you paid, check your email for the receipt and contact support.",
            Some(&look),
            config.config.get("theme"),
        );
    }
    match completion.outcome {
        crate::stripe_notifications::HostedOutcome::Expired => {
            return message_response(
                StatusCode::GONE,
                "This checkout expired",
                "Nothing was charged. Go back and start again.",
                Some(&look),
                config.config.get("theme"),
            );
        }
        crate::stripe_notifications::HostedOutcome::Completed => {}
        crate::stripe_notifications::HostedOutcome::Processing => {
            let doc = match doc_of(&client, &page, &config.config).await {
                Ok(doc) => doc,
                Err(_) => {
                    return message_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Something went wrong",
                        "This page could not load.",
                        Some(&look),
                        config.config.get("theme"),
                    );
                }
            };
            let start = doc
                .get("steps")
                .and_then(Value::as_array)
                .and_then(|steps| steps.last())
                .and_then(|step| step.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let input = RenderInput {
                funnel: doc,
                look,
                packages: BTreeMap::new(),
                live: true,
                start_step_id: start,
                urls: None,
                context: None,
                success: Some(PageSuccess {
                    status: "processing".to_owned(),
                    ..PageSuccess::default()
                }),
                notice: None,
                nonce: Some(nonce()),
                title: None,
            };
            let nonce = input.nonce.clone().unwrap_or_default();
            return html_response(render_funnel_page(&input), &nonce, StatusCode::OK);
        }
    }
    let base = crate::web::pay_base_of(state.pay_url(), &origin);
    let redeem = completion
        .token
        .as_deref()
        .map(|token| web_checkout::redeem_url_for(&base, token));
    if config.config.get("success_mode").and_then(Value::as_str) == Some("redirect")
        && let Some(url) = config
            .config
            .get("success_redirect_url")
            .and_then(Value::as_str)
        && let Ok(mut redirect) = url::Url::parse(url)
    {
        if let Some(redeem) = &redeem {
            redirect
                .query_pairs_mut()
                .append_pair("redemption_url", redeem);
        }
        return (
            StatusCode::SEE_OTHER,
            [(header::LOCATION, redirect.to_string())],
        )
            .into_response();
    }
    let doc = match doc_of(&client, &page, &config.config).await {
        Ok(doc) => doc,
        Err(_) => {
            return message_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong",
                "This page could not load.",
                Some(&look),
                config.config.get("theme"),
            );
        }
    };
    let start = doc
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.last())
        .and_then(|step| step.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let success = if completion.row.anonymous {
        PageSuccess {
            status: "paid".to_owned(),
            redeem_url: redeem,
            deep_link: completion.token.as_deref().map(|token| {
                web_checkout::deep_link_for(
                    config
                        .config
                        .get("app_scheme")
                        .and_then(Value::as_str)
                        .unwrap_or("app"),
                    token,
                )
            }),
            app_store_url: config
                .config
                .get("app_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            play_store_url: config
                .config
                .get("play_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    } else {
        PageSuccess {
            status: "identified".to_owned(),
            app_store_url: config
                .config
                .get("app_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            play_store_url: config
                .config
                .get("play_store_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ..PageSuccess::default()
        }
    };
    let input = RenderInput {
        funnel: doc,
        look,
        packages: BTreeMap::new(),
        live: true,
        start_step_id: start,
        urls: None,
        context: None,
        success: Some(success),
        notice: None,
        nonce: Some(nonce()),
        title: None,
    };
    let nonce = input.nonce.clone().unwrap_or_default();
    html_response(render_funnel_page(&input), &nonce, StatusCode::OK)
}
