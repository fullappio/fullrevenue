//! Public lifecycle pages: the links in win-back and payment-recovery emails, the Customer
//! Center's recovery link and Apple's real-time retention message call.
//!
//! Sources, ported literally: `apps/server/src/routes/lifecycle-public.ts`, with its services
//! `services/{winback,payment-recovery,retention,promo-offers}.ts`.
//!
//! Wire rules kept exactly:
//! - no API key and no sign-in: the URL token is the only credential;
//! - a `GET` never spends a one-time link or unsubscribes anyone (mail scanners follow links and
//!   clients prefetch them), it shows the button; the `POST` acts;
//! - a bad token is a 404 page, a used or expired one is a 200 page saying so;
//! - Apple's call answers `{}` (its default message) when signing the promotional offer fails.
//!
//! Gaps against the TypeScript, kept on purpose:
//! - the portal-link email is sent from the app in its layout (`crate::lifecycle::app_email`);
//! - the win-back email is not sent from this module at all (campaigns send it), so only the links
//!   it points at live here.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::oauth::esc_html;
use crate::v2::database;
use fr_db::Executor;
use fr_db::Row;

/// The routes this module owns (merged from `pay::routes()`, which already owns the other public
/// pages, so `lib.rs` keeps one merge line for every unauthenticated page).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/retention/apple/{app_id}", post(retention_apple))
        .route("/v1/winback/c/{token}", get(winback_click))
        .route("/v1/winback/o/{token}", get(winback_open))
        .route(
            "/v1/winback/u/{token}",
            get(winback_unsubscribe_show).post(winback_unsubscribe),
        )
        .route("/v1/recovery/l/{token}", get(recovery_link))
        .route("/v1/recovery/done/{token}", get(recovery_done))
        .route(
            "/v1/recovery/c/{token}",
            get(recovery_center).post(recovery_center_post),
        )
        .route(
            "/v1/recovery/p/{token}",
            get(portal_link_show).post(portal_link_use),
        )
        .route(
            "/v1/recovery/u/{token}",
            get(recovery_unsubscribe_show).post(recovery_unsubscribe),
        )
}

// ---- HTML ------------------------------------------------------------------------------------

/// `page(title, body, form)`: the one layout every link page uses.
fn page(title: &str, body: &str, form: Option<&str>) -> String {
    let title = esc_html(title);
    let body = esc_html(body);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<meta name=\"robots\" content=\"noindex\"><title>{title}</title>\
<style>body{{margin:0;background:#fff;color:#0A0A0A;font:15px/24px -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif}}main{{max-width:480px;margin:15vh auto;padding:0 16px}}\
h1{{font-size:22px;line-height:30px;font-weight:600;letter-spacing:-.02em;margin:0 0 12px}}p{{color:#525252;margin:0 0 20px}}button{{height:36px;padding:0 16px;border:0;background:#0A0A0A;color:#fff;font:600 12px/1 inherit;letter-spacing:.05em;text-transform:uppercase;cursor:pointer}}\
@media (prefers-color-scheme:dark){{body{{background:#0A0A0A;color:#FAFAFA}}p{{color:#A3A3A3}}button{{background:#FAFAFA;color:#0A0A0A}}}}</style></head>\
<body><main><h1>{title}</h1><p>{body}</p>{form}</main></body></html>",
        form = form.unwrap_or(""),
    )
}

fn html(status: StatusCode, body: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=UTF-8")],
        body,
    )
        .into_response()
}

/// `c.html(page(...), 200)`.
fn page_ok(title: &str, body: &str, form: Option<&str>) -> Response {
    html(StatusCode::OK, page(title, body, form))
}

/// `c.html(page(...), 404)`.
fn page_not_found(title: &str, body: &str) -> Response {
    html(StatusCode::NOT_FOUND, page(title, body, None))
}

fn redirect(status: StatusCode, url: &str) -> Response {
    (status, [(header::LOCATION, url.to_owned())]).into_response()
}

/// The link pages the payment-recovery emails point at.
const PAID_TITLE: &str = "Your payment went through";
const PAID_BODY: &str = "Your subscription is active again. There is nothing else to do.";
const NO_EMAIL_TITLE: &str = "Update your payment method";
const NO_EMAIL_BODY: &str = "We have no email address for your subscription, so we cannot send you a secure link. Update your payment method in the account where you subscribed on the web, or contact the app's support team.";
const CLOSED_TITLE: &str = "This link has expired";
const CLOSED_BODY: &str =
    "Open the app to manage your subscription, or contact the app's support team.";
const TEST_TITLE: &str = "This was a test email";
const TEST_BODY: &str = "Unsubscribe links in test emails change nothing. In a real email, this link unsubscribes the address.";
const INVALID_TITLE: &str = "Link not found";
const INVALID_BODY: &str = "This link is not valid.";

/// The token in a test email's links: it matches no send, and its page says nothing changed.
const TEST_EMAIL_TOKEN: &str = "test-email-preview-token";

/// How long an emailed portal link works (`PORTAL_LINK_TTL_MS`).
const PORTAL_LINK_TTL_MINUTES: i64 = 30;
/// Emailed portal links per customer and per IP address in an hour.
const PORTAL_LINKS_PER_CUSTOMER: i64 = 3;
const PORTAL_LINKS_PER_IP: i64 = 10;

/// Apple's 1×1 transparent GIF, the win-back open pixel
/// (`R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7`, 42 bytes).
const GIF: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x01, 0x44, 0x00, 0x3b,
];

// ---- Shared helpers --------------------------------------------------------------------------

/// `requestOrigin` (`publicOrigin`): the origin the request reached us on.
fn public_origin(state: &AppState, uri: &Uri, headers: &HeaderMap) -> String {
    if let Some(api_url) = state.api_url() {
        return api_url.trim_end_matches('/').to_owned();
    }
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let scheme = header("x-forwarded-proto")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .unwrap_or("http");
    let host = header("x-forwarded-host")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .or_else(|| header("host"))
        .map(str::to_owned)
        .or_else(|| {
            uri.authority()
                .map(|authority| authority.as_str().to_owned())
        })
        .unwrap_or_else(|| "localhost".to_owned());
    format!("{scheme}://{host}")
}

/// `/^[A-Za-z0-9_-]{16,64}$/` and its 80-character variant.
fn token_shape(token: &str, max: usize) -> bool {
    let length = token.chars().count();
    (16..=max).contains(&length)
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn random_token() -> Option<String> {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `isEmailAddress` (`mail/index.ts`).
fn is_email_address(value: &str) -> bool {
    if value.len() > 254 {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 {
        return false;
    }
    if !local
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~-.".contains(c))
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    labels.iter().all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    })
}

// ---- Payment recovery: cases ----------------------------------------------------------------

/// One `recovery_cases` row, as the public links read it.
#[derive(Debug, Clone)]
struct RecoveryCase {
    id: String,
    project_id: String,
    customer_id: String,
    app_id: Option<String>,
    store: String,
    store_key: String,
    product_id: String,
    status: String,
    email: Option<String>,
    token: String,
    clicked_at: Option<DateTime<Utc>>,
    unsubscribed_at: Option<DateTime<Utc>>,
}

const CASE_COLUMNS: &str = "id, project_id, customer_id, app_id, store, store_key, product_id, \
                            status, email, token, clicked_at, unsubscribed_at";

fn recovery_case(row: &Row) -> RecoveryCase {
    RecoveryCase {
        id: row.get("id"),
        project_id: row.get("project_id"),
        customer_id: row.get("customer_id"),
        app_id: row.get("app_id"),
        store: row.get("store"),
        store_key: row.get("store_key"),
        product_id: row.get("product_id"),
        status: row.get("status"),
        email: row.get("email"),
        token: row.get("token"),
        clicked_at: row.get("clicked_at"),
        unsubscribed_at: row.get("unsubscribed_at"),
    }
}

async fn case_by_token(client: &fr_db::Client, token: &str) -> Option<RecoveryCase> {
    if !token_shape(token, 64) {
        return None;
    }
    client
        .query_opt(
            &format!("select {CASE_COLUMNS} from recovery_cases where token = $1 limit 1"),
            &[&token],
        )
        .await
        .ok()
        .flatten()
        .as_ref()
        .map(recovery_case)
}

async fn case_by_center_token(client: &fr_db::Client, token: &str) -> Option<RecoveryCase> {
    if !token_shape(token, 80) {
        return None;
    }
    client
        .query_opt(
            &format!("select {CASE_COLUMNS} from recovery_cases where center_token = $1 limit 1"),
            &[&token],
        )
        .await
        .ok()
        .flatten()
        .as_ref()
        .map(recovery_case)
}

async fn case_by_id(client: &fr_db::Client, id: &str) -> Option<RecoveryCase> {
    client
        .query_opt(
            &format!("select {CASE_COLUMNS} from recovery_cases where id = $1 limit 1"),
            &[&id],
        )
        .await
        .ok()
        .flatten()
        .as_ref()
        .map(recovery_case)
}

async fn mark_case_clicked(client: &fr_db::Client, case: &RecoveryCase, now: DateTime<Utc>) {
    if case.clicked_at.is_some() {
        return;
    }
    let _ = client
        .execute(
            "update recovery_cases set clicked_at = $2, updated_at = $2 where id = $1",
            &[&case.id, &now],
        )
        .await;
}

/// `emailFor`: the case's address, the customer's `$email`, or the Stripe customer's.
async fn email_for(
    state: &AppState,
    client: &fr_db::Client,
    case: &RecoveryCase,
) -> Option<String> {
    if let Some(email) = case
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| is_email_address(e))
    {
        return Some(email.to_owned());
    }
    let attribute: Option<String> = client
        .query_opt(
            "select value from customer_attributes where customer_id = $1 and key = '$email' limit 1",
            &[&case.customer_id],
        )
        .await
        .ok()
        .flatten()
        .and_then(|row| row.get::<_, Option<String>>("value"))
        .map(|value| value.trim().to_owned())
        .filter(|value| is_email_address(value));
    if attribute.is_some() {
        return attribute;
    }
    if case.store != "stripe" {
        return None;
    }
    let app_id = case.app_id.as_deref()?;
    stripe_customer_email(state, client, &case.project_id, app_id, &case.store_key).await
}

/// The Stripe customer's address of a Stripe subscription (`emailFor`'s last resort), through the
/// Stripe gateway seam. A failed read is logged and answers `None`, like the TypeScript's warning.
pub(crate) async fn stripe_customer_email(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
    store_key: &str,
) -> Option<String> {
    let app = fr_db::catalog_v2::app(client, project_id, app_id)
        .await
        .ok()
        .flatten()?;
    let app = crate::store_secrets::with_store_secrets(state, app).ok()?;
    let Some(subscription) = stripe_call(state, stripe_subscription_request(&app, store_key)).await
    else {
        eprintln!("payment recovery: reading the Stripe customer of {store_key} failed");
        return None;
    };
    let customer = subscription.get("customer").and_then(stripe_id)?;
    let Some(body) = stripe_call(
        state,
        stripe_request_for(&app, "GET", &format!("/v1/customers/{customer}"), None),
    )
    .await
    else {
        eprintln!("payment recovery: reading the Stripe customer of {store_key} failed");
        return None;
    };
    body.get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_owned)
        .filter(|value| is_email_address(value))
}

// ---- Payment recovery: destinations ---------------------------------------------------------

/// `Destination`: a redirect or a page.
enum Destination {
    Redirect(String),
    Page(&'static str, String),
}

fn stripe_id(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Object(map) => map.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

/// `client.subscription` for one case's store key: the latest invoice, expanded.
fn stripe_subscription_request(
    app: &fr_db::catalog_v2::AppCatalogRow,
    id: &str,
) -> Option<fr_stores::stripe::StripeRequest> {
    let key = fr_stores::stripe::stripe_key_of(&app.credentials)?;
    let account = app
        .credentials
        .get("stripe_account_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|account| account.starts_with("acct_"));
    let auth = fr_stores::stripe::StripeAuth::with_account(&key, account);
    Some(fr_stores::stripe::subscription_request(auth, id))
}

fn stripe_request_for(
    app: &fr_db::catalog_v2::AppCatalogRow,
    method: &str,
    path: &str,
    params: Option<&Value>,
) -> Option<fr_stores::stripe::StripeRequest> {
    let key = fr_stores::stripe::stripe_key_of(&app.credentials)?;
    let account = app
        .credentials
        .get("stripe_account_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|account| account.starts_with("acct_"));
    let auth = fr_stores::stripe::StripeAuth::with_account(&key, account);
    Some(match (method, params) {
        ("POST", Some(params)) => fr_stores::stripe::post_request(auth, path, params, None),
        _ => fr_stores::stripe::get_request(auth, path, &[]),
    })
}

/// One Stripe call through the deployment's gateway; `None` when the app has no usable key or the
/// call fails, exactly like the TypeScript's catch blocks.
async fn stripe_call(
    state: &AppState,
    request: Option<fr_stores::stripe::StripeRequest>,
) -> Option<Value> {
    let request = request?;
    let gateway = state.stripe_gateway()?;
    let response = gateway.send(request).await.ok()?;
    if !(200..300).contains(&response.status) {
        return None;
    }
    response.json_value()
}

/// `destinationFor` (prd/payment-recovery/PRD.md, "The link in the email").
async fn destination_for(
    state: &AppState,
    client: &fr_db::Client,
    case: &RecoveryCase,
    return_url: &str,
) -> Destination {
    match case.store.as_str() {
        "app_store" | "mac_app_store" => {
            Destination::Redirect("https://apps.apple.com/account/billing".to_owned())
        }
        "amazon" => Destination::Redirect(
            "https://www.amazon.com/yourmembershipsandsubscriptions".to_owned(),
        ),
        "play_store" => {
            let bundle: Option<String> = match case.app_id.as_deref() {
                Some(app_id) => client
                    .query_opt(
                        "select bundle_id from apps where id = $1 limit 1",
                        &[&app_id],
                    )
                    .await
                    .ok()
                    .flatten()
                    .and_then(|row| row.get::<_, Option<String>>("bundle_id")),
                None => None,
            };
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("sku", case.product_id.split(':').next().unwrap_or(""));
            if let Some(bundle) = bundle.as_deref().filter(|value| !value.is_empty()) {
                query.append_pair("package", bundle);
            }
            Destination::Redirect(format!(
                "https://play.google.com/store/account/subscriptions?{}",
                query.finish()
            ))
        }
        "test_store" => Destination::Page(
            "This is a test purchase",
            "The subscription was bought in the Test Store, so there is no payment method to \
             update. In production this link opens the store's payment page."
                .to_owned(),
        ),
        "stripe" => {
            let contact = |body: &'static str| {
                Destination::Page("Update your payment method", body.to_owned())
            };
            let contact_body = "We could not open the payment page. Reply to the email you got, \
                                and the app's support team will help you.";
            let Some(app_id) = case.app_id.as_deref() else {
                return contact(contact_body);
            };
            let Ok(Some(app)) = fr_db::catalog_v2::app(client, &case.project_id, app_id).await
            else {
                return contact(contact_body);
            };
            let Ok(app) = crate::store_secrets::with_store_secrets(state, app) else {
                return contact(contact_body);
            };
            let Some(subscription) =
                stripe_call(state, stripe_subscription_request(&app, &case.store_key)).await
            else {
                return Destination::Page(
                    "Try again in a minute",
                    "The payment page could not be opened right now. Try the link again in a \
                     minute."
                        .to_owned(),
                );
            };
            let Some(customer) = subscription.get("customer").and_then(stripe_id) else {
                return contact(contact_body);
            };
            let portal = stripe_call(
                state,
                stripe_request_for(
                    &app,
                    "POST",
                    "/v1/billing_portal/sessions",
                    Some(&json!({
                        "customer": customer,
                        "return_url": return_url,
                        "flow_data": { "type": "payment_method_update" },
                    })),
                ),
            )
            .await;
            if let Some(url) = portal
                .as_ref()
                .and_then(|body| body.get("url"))
                .and_then(Value::as_str)
                .filter(|url| !url.is_empty())
            {
                return Destination::Redirect(url.to_owned());
            }
            let invoice = subscription
                .get("latest_invoice")
                .cloned()
                .unwrap_or(Value::Null);
            if invoice.get("status").and_then(Value::as_str) == Some("open")
                && let Some(url) = invoice
                    .get("hosted_invoice_url")
                    .and_then(Value::as_str)
                    .filter(|url| !url.is_empty())
            {
                return Destination::Redirect(url.to_owned());
            }
            contact(contact_body)
        }
        _ => Destination::Page(
            "Update your payment method",
            "Open the store you subscribed in and update your payment method there.".to_owned(),
        ),
    }
}

fn destination_response(destination: Destination) -> Response {
    match destination {
        Destination::Redirect(url) => redirect(StatusCode::SEE_OTHER, &url),
        Destination::Page(title, body) => page_ok(title, &body, None),
    }
}

// ---- Payment recovery: one-time portal links -------------------------------------------------

enum PortalLinkStatus {
    Invalid,
    Used,
    Expired,
    Ok,
}

impl PortalLinkStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Used => "used",
            Self::Expired => "expired",
            Self::Ok => "ok",
        }
    }
}

struct PortalLink {
    status: PortalLinkStatus,
    case: Option<RecoveryCase>,
}

/// `portalLink`: looks up an emailed portal link; `consume` spends it (once: of two requests, one
/// gets it).
async fn portal_link(
    client: &fr_db::Client,
    token: &str,
    now: DateTime<Utc>,
    consume: bool,
) -> PortalLink {
    if !token_shape(token, 64) {
        return PortalLink {
            status: PortalLinkStatus::Invalid,
            case: None,
        };
    }
    let hash = sha256_hex(token);
    let Some(row) = client
        .query_opt(
            "select id, case_id, expires_at, used_at from recovery_portal_links \
             where token_hash = $1 limit 1",
            &[&hash],
        )
        .await
        .ok()
        .flatten()
    else {
        return PortalLink {
            status: PortalLinkStatus::Invalid,
            case: None,
        };
    };
    let case_id: String = row.get("case_id");
    let case = case_by_id(client, &case_id).await;
    if row.get::<_, Option<DateTime<Utc>>>("used_at").is_some() {
        return PortalLink {
            status: PortalLinkStatus::Used,
            case,
        };
    }
    if row.get::<_, DateTime<Utc>>("expires_at") <= now {
        return PortalLink {
            status: PortalLinkStatus::Expired,
            case,
        };
    }
    if consume {
        let id: String = row.get("id");
        let spent = client
            .execute(
                "update recovery_portal_links set used_at = $2 where id = $1 and used_at is null",
                &[&id, &now],
            )
            .await
            .unwrap_or(0);
        if spent == 0 {
            return PortalLink {
                status: PortalLinkStatus::Used,
                case,
            };
        }
    }
    PortalLink {
        status: PortalLinkStatus::Ok,
        case,
    }
}

/// `sendPortalLink`: emails a one-time portal link for an open Stripe case.
async fn send_portal_link(
    state: &AppState,
    client: &fr_db::Client,
    case: &RecoveryCase,
    base: &str,
    ip: &str,
) -> &'static str {
    let Some(email) = email_for(state, client, case).await else {
        return "no_email";
    };
    let now = state.now();
    let limited = |key: String| async move {
        !fr_db::rate_limit::hit(client, &key, PORTAL_LINKS_PER_IP, 3_600_000, now)
            .await
            .unwrap_or(true)
    };
    if limited(format!("recovery-portal:ip:{ip}")).await {
        return "limited";
    }
    if !fr_db::rate_limit::hit(
        client,
        &format!("recovery-portal:cus:{}", case.customer_id),
        PORTAL_LINKS_PER_CUSTOMER,
        3_600_000,
        now,
    )
    .await
    .unwrap_or(false)
    {
        return "limited";
    }
    let Some(token) = random_token() else {
        return "failed";
    };
    let id = match crate::apps::random_bytes() {
        Ok(bytes) => fr_core::ids::new_id("rpl_", 16, &bytes),
        Err(_) => return "failed",
    };
    let inserted = client
        .execute(
            "insert into recovery_portal_links (id, case_id, project_id, token_hash, email, \
             expires_at, created_at) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &id,
                &case.id,
                &case.project_id,
                &sha256_hex(&token),
                &email,
                &(now + Duration::minutes(PORTAL_LINK_TTL_MINUTES)),
                &now,
            ],
        )
        .await;
    if inserted.is_err() {
        return "failed";
    }
    let project_name = fr_db::lifecycle::project_name(client, &case.project_id)
        .await
        .unwrap_or_else(|_| "Your app".to_owned());
    let (settings, _) = fr_db::lifecycle::recovery_project(client, &case.project_id)
        .await
        .unwrap_or((None, project_name.clone()));
    let recovery = fr_db::lifecycle::recovery_settings_of(settings.as_ref());
    let app_name = recovery.sender_name.clone().unwrap_or(project_name);
    let support = fr_db::lifecycle::support_settings_for(client, &case.project_id)
        .await
        .ok();
    let reply_to = support
        .as_ref()
        .map(|support| support.email.clone())
        .filter(|email| is_email_address(email) && !email.ends_with("@example.com"));
    let link = format!("{base}/v1/recovery/p/{token}");
    let unsubscribe = format!("{base}/v1/recovery/u/{}", case.token);
    // `portalLinkEmail`: from the app, in the app's layout.
    let mut mail = crate::lifecycle::app_email(&crate::lifecycle::AppEmail {
        app_name: &app_name,
        subject: &format!("Your link to update your payment for {app_name}"),
        heading: "Update your payment method",
        body: &format!(
            "You asked to update your payment method for {app_name}. Use the button below within \
             {PORTAL_LINK_TTL_MINUTES} minutes. It works once.\n\nIf you did not ask for this, you \
             can ignore this email. Nothing changes."
        ),
        button_label: "Update payment",
        link_url: &link,
        unsubscribe_url: &unsubscribe,
        reason: &format!("You received this because you asked for it in {app_name}."),
    });
    mail.to = email;
    mail.reply_to = reply_to;
    mail.from_name = Some(app_name.trim().to_owned()).filter(|name| !name.is_empty());
    match state.mailer() {
        Some(mailer) => match mailer.send(mail).await {
            Ok(true) => "sent",
            _ => "failed",
        },
        None => "failed",
    }
}

/// `unsubscribeCase`: suppresses the address for the project and stops every open case of it.
async fn unsubscribe_case(client: &fr_db::Client, case: &RecoveryCase, now: DateTime<Utc>) {
    let email = case.email.as_deref().map(str::to_lowercase);
    if let Some(email) = email.as_deref() {
        let _ = client
            .execute(
                "insert into email_suppressions (project_id, email, created_at) \
                 values ($1, $2, $3) on conflict do nothing",
                &[&case.project_id, &email, &now],
            )
            .await;
    }
    let unsubscribed_at = case.unsubscribed_at.unwrap_or(now);
    let _ = client
        .execute(
            "update recovery_cases set unsubscribed_at = $2, next_step_at = null, \
             skip_reason = 'unsubscribed', updated_at = $3 where id = $1",
            &[&case.id, &unsubscribed_at, &now],
        )
        .await;
    if let Some(email) = email.as_deref() {
        let _ = client
            .execute(
                "update recovery_cases set next_step_at = null, skip_reason = 'unsubscribed', \
                 updated_at = $3 where project_id = $1 and status = 'open' \
                 and lower(email) = $2",
                &[&case.project_id, &email, &now],
            )
            .await;
    }
}

/// `linkPage(status, open)`.
fn link_page(status: &str, open: bool) -> Response {
    match status {
        "invalid" => page_not_found(INVALID_TITLE, INVALID_BODY),
        "used" => page_ok(
            "This link was already used",
            "Each link works once. Open the app and ask for a new one.",
            None,
        ),
        _ if status == "expired" || !open => page_ok(
            CLOSED_TITLE,
            "Links work for 30 minutes. Open the app and ask for a new one.",
            None,
        ),
        _ => page_ok(
            "Update your payment method",
            "Continue to the secure payment page to update your card.",
            Some(
                "<form method=\"post\"><button type=\"submit\">Update payment method</button></form>",
            ),
        ),
    }
}

// ---- Payment recovery handlers ---------------------------------------------------------------

async fn recovery_center(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(case) = case_by_center_token(&client, &token).await else {
        return page_not_found("Link not found", "This link is not valid.");
    };
    if case.status == "recovered" {
        return page_ok(PAID_TITLE, PAID_BODY, None);
    }
    if case.store != "stripe" {
        mark_case_clicked(&client, &case, state.now()).await;
        let back = format!(
            "{}/v1/recovery/done/{}",
            public_origin(&state, &uri, &headers),
            case.token
        );
        let destination = destination_for(&state, &client, &case, &back).await;
        return destination_response(destination);
    }
    if case.status != "open" {
        return page_ok(CLOSED_TITLE, CLOSED_BODY, None);
    }
    if email_for(&state, &client, &case).await.is_none() {
        return page_ok(NO_EMAIL_TITLE, NO_EMAIL_BODY, None);
    }
    page_ok(
        "We'll email you a secure link",
        &format!(
            "To keep your payment details safe, we send a link to the email address we have for \
             your subscription. It opens the payment page once and works for \
             {PORTAL_LINK_TTL_MINUTES} minutes."
        ),
        Some("<form method=\"post\"><button type=\"submit\">Email me the link</button></form>"),
    )
}

async fn recovery_center_post(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(case) = case_by_center_token(&client, &token).await else {
        return page_not_found("Link not found", "This link is not valid.");
    };
    if case.status == "recovered" {
        return page_ok(PAID_TITLE, PAID_BODY, None);
    }
    if case.store != "stripe" || case.status != "open" {
        return page_ok(CLOSED_TITLE, CLOSED_BODY, None);
    }
    let base = public_origin(&state, &uri, &headers);
    match send_portal_link(&state, &client, &case, &base, &client_ip(&headers)).await {
        "no_email" => page_ok(NO_EMAIL_TITLE, NO_EMAIL_BODY, None),
        "limited" => html(
            StatusCode::TOO_MANY_REQUESTS,
            page(
                "Too many requests",
                "We already sent you several links. Check your email, or try again in an hour.",
                None,
            ),
        ),
        "failed" => html(
            StatusCode::SERVICE_UNAVAILABLE,
            page(
                "Try again in a minute",
                "We could not send the email right now. Try again in a minute.",
                None,
            ),
        ),
        _ => page_ok(
            "Check your email",
            &format!(
                "We sent a secure link to the email address we have for your subscription. It \
                 works once, for {PORTAL_LINK_TTL_MINUTES} minutes."
            ),
            None,
        ),
    }
}

async fn recovery_link(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(case) = case_by_token(&client, &token).await else {
        return page_not_found(INVALID_TITLE, INVALID_BODY);
    };
    if case.status == "recovered" {
        return page_ok(PAID_TITLE, PAID_BODY, None);
    }
    if case.status != "open" && case.store == "stripe" {
        return page_ok(
            CLOSED_TITLE,
            "Open the app to manage your subscription, or reply to the email you got and the \
             app's support team will help you.",
            None,
        );
    }
    mark_case_clicked(&client, &case, state.now()).await;
    let back = format!(
        "{}/v1/recovery/done/{}",
        public_origin(&state, &uri, &headers),
        case.token
    );
    let destination = destination_for(&state, &client, &case, &back).await;
    destination_response(destination)
}

async fn recovery_done(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    if case_by_token(&client, &token).await.is_none() {
        return page_not_found(INVALID_TITLE, INVALID_BODY);
    }
    page_ok(
        "Thank you",
        "Your payment details are saved. The store retries the payment shortly, and your \
         subscription continues once it goes through. You can close this page.",
        None,
    )
}

async fn portal_link_show(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let link = portal_link(&client, &token, state.now(), false).await;
    if link
        .case
        .as_ref()
        .is_some_and(|case| case.status == "recovered")
    {
        return page_ok(PAID_TITLE, PAID_BODY, None);
    }
    let open = link.case.as_ref().is_some_and(|case| case.status == "open");
    link_page(link.status.as_str(), open)
}

async fn portal_link_use(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let peek = portal_link(&client, &token, state.now(), false).await;
    if peek
        .case
        .as_ref()
        .is_some_and(|case| case.status == "recovered")
    {
        return page_ok(PAID_TITLE, PAID_BODY, None);
    }
    let open = peek.case.as_ref().is_some_and(|case| case.status == "open");
    if peek.status.as_str() != "ok" || !open {
        return link_page(peek.status.as_str(), open);
    }
    let link = portal_link(&client, &token, state.now(), true).await;
    let Some(case) = link.case.as_ref().filter(|_| link.status.as_str() == "ok") else {
        return link_page(link.status.as_str(), true);
    };
    mark_case_clicked(&client, case, state.now()).await;
    let return_url = format!(
        "{}/v1/recovery/done/{}",
        public_origin(&state, &uri, &headers),
        case.token
    );
    let destination = destination_for(&state, &client, case, &return_url).await;
    destination_response(destination)
}

async fn recovery_unsubscribe_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    if token == TEST_EMAIL_TOKEN {
        return page_ok(TEST_TITLE, TEST_BODY, None);
    }
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(case) = case_by_token(&client, &token).await else {
        return page_not_found(INVALID_TITLE, "This unsubscribe link is not valid.");
    };
    if case.unsubscribed_at.is_some() {
        return page_ok(
            "You are unsubscribed",
            "You will get no more of these emails.",
            None,
        );
    }
    let body = match case.email.as_deref() {
        Some(email) => format!("Stop emails about failed payments to {email}."),
        None => "Stop emails about failed payments.".to_owned(),
    };
    page_ok(
        "Unsubscribe?",
        &body,
        Some("<form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>"),
    )
}

async fn recovery_unsubscribe(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    if token == TEST_EMAIL_TOKEN {
        return page_ok(TEST_TITLE, TEST_BODY, None);
    }
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(case) = case_by_token(&client, &token).await else {
        return page_not_found(INVALID_TITLE, "This unsubscribe link is not valid.");
    };
    unsubscribe_case(&client, &case, state.now()).await;
    let who = case
        .email
        .clone()
        .unwrap_or_else(|| "This address".to_owned());
    page_ok(
        "You are unsubscribed",
        &format!("{who} will get no more of these emails."),
        None,
    )
}

// ---- Win-back links --------------------------------------------------------------------------

struct WinbackSend {
    id: String,
    project_id: String,
    email: String,
    offer_url: String,
    opened_at: Option<DateTime<Utc>>,
    clicked_at: Option<DateTime<Utc>>,
    unsubscribed_at: Option<DateTime<Utc>>,
}

async fn send_by_token(client: &fr_db::Client, token: &str) -> Option<WinbackSend> {
    if !token_shape(token, 64) {
        return None;
    }
    client
        .query_opt(
            "select id, project_id, email, offer_url, opened_at, clicked_at, unsubscribed_at \
             from winback_sends where token = $1 limit 1",
            &[&token],
        )
        .await
        .ok()
        .flatten()
        .map(|row| WinbackSend {
            id: row.get("id"),
            project_id: row.get("project_id"),
            email: row.get("email"),
            offer_url: row.get("offer_url"),
            opened_at: row.get("opened_at"),
            clicked_at: row.get("clicked_at"),
            unsubscribed_at: row.get("unsubscribed_at"),
        })
}

async fn winback_click(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(send) = send_by_token(&client, &token).await else {
        return page_not_found(
            "This link has expired",
            "The offer this email linked to is no longer available.",
        );
    };
    let now = state.now();
    if send.clicked_at.is_none() {
        let _ = client
            .execute(
                "update winback_sends set clicked_at = $2, opened_at = coalesce(opened_at, $2) \
                 where id = $1",
                &[&send.id, &now],
            )
            .await;
    }
    redirect(StatusCode::FOUND, &send.offer_url)
}

async fn winback_open(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    if let Some(send) = send_by_token(&client, &token).await
        && send.opened_at.is_none()
    {
        let _ = client
            .execute(
                "update winback_sends set opened_at = $2 where id = $1",
                &[&send.id, &state.now()],
            )
            .await;
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/gif"),
            (header::CACHE_CONTROL, "no-store, max-age=0"),
        ],
        GIF.to_vec(),
    )
        .into_response()
}

async fn winback_unsubscribe_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    if token == TEST_EMAIL_TOKEN {
        return page_ok(TEST_TITLE, TEST_BODY, None);
    }
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(send) = send_by_token(&client, &token).await else {
        return page_not_found(INVALID_TITLE, "This unsubscribe link is not valid.");
    };
    if send.unsubscribed_at.is_some() {
        return page_ok(
            "You are unsubscribed",
            &format!("{} will get no more of these emails.", send.email),
            None,
        );
    }
    page_ok(
        "Unsubscribe?",
        &format!("Stop offers like this one to {}.", send.email),
        Some("<form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>"),
    )
}

async fn winback_unsubscribe(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    if token == TEST_EMAIL_TOKEN {
        return page_ok(TEST_TITLE, TEST_BODY, None);
    }
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(send) = send_by_token(&client, &token).await else {
        return page_not_found(INVALID_TITLE, "This unsubscribe link is not valid.");
    };
    let now = state.now();
    let _ = client
        .execute(
            "insert into email_suppressions (project_id, email, created_at) values ($1, $2, $3) \
             on conflict do nothing",
            &[&send.project_id, &send.email.to_lowercase(), &now],
        )
        .await;
    let _ = client
        .execute(
            "update winback_sends set unsubscribed_at = coalesce(unsubscribed_at, $2) where id = $1",
            &[&send.id, &now],
        )
        .await;
    page_ok(
        "You are unsubscribed",
        &format!("{} will get no more of these emails.", send.email),
        None,
    )
}

// ---- Apple Retention Messaging ---------------------------------------------------------------

/// `MAX_REQUEST_AGE_MS` and `MAX_CLOCK_SKEW_MS`.
const MAX_REQUEST_AGE_MS: i64 = 5 * 60_000;
const MAX_CLOCK_SKEW_MS: i64 = 60_000;

/// The app row the retention call needs: its type, credentials and messaging configuration.
struct RetentionApp {
    app: fr_db::catalog_v2::AppCatalogRow,
    retention_messaging: Option<Value>,
}

async fn retention_app(client: &fr_db::Client, app_id: &str) -> Option<RetentionApp> {
    let row = client
        .query_opt(
            "select id, project_id, name, type, bundle_id, public_key, credentials, secrets, \
             secret_hints, retention_messaging, created_at from apps where id = $1 limit 1",
            &[&app_id],
        )
        .await
        .ok()
        .flatten()?;
    let app_type: String = row.get("type");
    if app_type != "app_store" && app_type != "mac_app_store" {
        return None;
    }
    Some(RetentionApp {
        app: fr_db::catalog_v2::AppCatalogRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            name: row.get("name"),
            app_type,
            bundle_id: row.get("bundle_id"),
            public_key: row.get("public_key"),
            credentials: row.get("credentials"),
            secrets: row.get("secrets"),
            secret_hints: row.get("secret_hints"),
            created_at: row.get("created_at"),
        },
        retention_messaging: row.get("retention_messaging"),
    })
}

/// The separator Apple's promotional-offer signature payload joins with.
const OFFER_SEPARATOR: char = '\u{2063}';

struct OfferSignature {
    key_id: String,
    nonce: String,
    signature: String,
    timestamp: i64,
}

/// `signOffer`: ECDSA P-256 with SHA-256 over the U+2063-joined payload, DER-encoded and base64.
fn sign_offer(
    credentials: &fr_stores::apple::AppleCredentials,
    product_id: &str,
    offer_id: &str,
    app_account_token: &str,
    now: DateTime<Utc>,
) -> Result<OfferSignature, String> {
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    use p256::pkcs8::DecodePrivateKey;
    let secret = p256::SecretKey::from_pkcs8_pem(&credentials.private_key)
        .map_err(|error| error.to_string())?;
    let key = SigningKey::from(secret);
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|error| error.to_string())?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let nonce = format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );
    let timestamp = now.timestamp_millis();
    let payload = [
        credentials.bundle_id.as_str(),
        credentials.key_id.as_str(),
        product_id,
        offer_id,
        app_account_token,
        nonce.as_str(),
        &timestamp.to_string(),
    ]
    .join(&OFFER_SEPARATOR.to_string());
    let signature: Signature = key.sign(payload.as_bytes());
    Ok(OfferSignature {
        key_id: credentials.key_id.clone(),
        nonce,
        signature: base64::engine::general_purpose::STANDARD.encode(signature.to_der().as_bytes()),
        timestamp,
    })
}

/// `realtimeAnswer`: the RealtimeResponseBody for one request, or `{}` so Apple shows the default.
async fn realtime_answer(
    config: &fr_db::lifecycle::MessagingConfig,
    request: &Map<String, Value>,
    app: &fr_db::catalog_v2::AppCatalogRow,
    now: DateTime<Utc>,
) -> Value {
    if !config.enabled {
        return json!({});
    }
    let product_id = request.get("productId").and_then(Value::as_str);
    let rule = config
        .rules
        .iter()
        .find(|rule| rule.product_id.is_none() || rule.product_id.as_deref() == product_id);
    let Some(rule) = rule else {
        return json!({});
    };
    let Some(message) = config.messages.iter().find(|m| m.id == rule.message_id) else {
        return json!({});
    };
    match message.kind.as_str() {
        "text" => json!({ "message": { "messageIdentifier": message.id } }),
        "switch_plan" => json!({
            "alternateProduct": {
                "messageIdentifier": message.id,
                "productId": message.alternate_product_id,
            }
        }),
        "promotional_offer" => {
            let Ok(credentials) =
                fr_stores::apple::apple_credentials(&app.credentials, app.bundle_id.as_deref())
            else {
                return json!({});
            };
            let (Some(credentials), Some(offer_id)) =
                (credentials, message.promotional_offer_id.as_deref())
            else {
                return json!({});
            };
            let Some(product_id) = product_id else {
                return json!({});
            };
            let Ok(signature) = sign_offer(&credentials, product_id, offer_id, "", now) else {
                return json!({});
            };
            json!({
                "promotionalOffer": {
                    "messageIdentifier": message.id,
                    "promotionalOfferSignatureV1": {
                        "encodedSignature": signature.signature,
                        "productId": product_id,
                        "nonce": signature.nonce,
                        "timestamp": signature.timestamp,
                        "keyId": signature.key_id,
                        "offerIdentifier": offer_id,
                    },
                }
            })
        }
        _ => json!({}),
    }
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn retention_apple(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some(retention) = retention_app(&client, &app_id).await else {
        return json_error(StatusCode::NOT_FOUND, "Unknown App Store app.");
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(signed_payload) = body.get("signedPayload").and_then(Value::as_str) else {
        return json_error(StatusCode::BAD_REQUEST, "signedPayload is missing.");
    };
    let now = state.now();
    // Only the App Store calls this endpoint: Xcode's local StoreKit certificates are not accepted.
    let options = fr_stores::apple::AppleJwsOptions::new(now);
    let request: Value = match fr_stores::apple::verify_apple_jws::<Value>(signed_payload, &options)
    {
        Ok(payload) => payload,
        Err(error) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                &format!("The signed payload is not valid: {error}."),
            );
        }
    };
    let Some(request) = request.as_object() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "The signed payload is not a retention message request.",
        );
    };
    let environment = request.get("environment").and_then(Value::as_str);
    if environment != Some("Production") && environment != Some("Sandbox") {
        return json_error(
            StatusCode::BAD_REQUEST,
            "The signed payload is not a retention message request.",
        );
    }
    let signed_date = match request.get("signedDate") {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Some(Value::String(value)) => value.parse::<i64>().ok(),
        _ => None,
    };
    let age = signed_date.map(|signed| now.timestamp_millis() - signed);
    if age.is_none_or(|age| !(-MAX_CLOCK_SKEW_MS..=MAX_REQUEST_AGE_MS).contains(&age)) {
        return json_error(StatusCode::BAD_REQUEST, "The signed payload is too old.");
    }
    let expected = retention
        .app
        .credentials
        .get("app_apple_id")
        .filter(|value| !value.is_null())
        .map(|value| match value {
            Value::String(value) => value.clone(),
            other => other.to_string(),
        });
    let requested = request
        .get("appAppleId")
        .filter(|value| !value.is_null())
        .map(|value| match value {
            Value::String(value) => value.clone(),
            Value::Number(number) => number.to_string(),
            other => other.to_string(),
        });
    if let Some(expected) = expected.as_deref()
        && let Some(requested) = requested.as_deref()
        && requested != expected
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            &format!("The request is for Apple app id {requested}, not {expected}."),
        );
    }
    if environment == Some("Production") && (expected.is_none() || requested.is_none()) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Set the app's Apple ID in FullRevenue before answering production requests.",
        );
    }
    let config = fr_db::lifecycle::messaging_of(retention.retention_messaging.as_ref());
    let answer = match crate::store_secrets::with_store_secrets(&state, retention.app) {
        Ok(app) => realtime_answer(&config, request, &app, now).await,
        Err(_) => json!({}),
    };
    let answered = !answer
        .as_object()
        .map(|object| object.is_empty())
        .unwrap_or(true);
    // The counter is the only write, after the answer.
    //
    // Postgres edits the document with `jsonb_set` + `jsonb_build_object`; SQLite writes the same
    // shape with `json_set` + `json_object` (a `JSON` path, `$.stats`), since `jsonb_set` is one of
    // the constructs with no SQLite equivalent.
    let sql = "update apps set retention_messaging = json_set(coalesce(retention_messaging, '{}'), \
         '$.stats', json_object('requests', \
         coalesce(cast(json_extract(retention_messaging, '$.stats.requests') as integer), 0) + 1, \
         'answered', \
         coalesce(cast(json_extract(retention_messaging, '$.stats.answered') as integer), 0) + $2, \
         'last_request_at', $3, 'last_environment', $4)) where id = $1";
    let _ = client
        .execute(
            sql,
            &[
                &app_id,
                &(if answered { 1 } else { 0 }),
                &now.timestamp_millis(),
                &environment.unwrap_or(""),
            ],
        )
        .await;
    (StatusCode::OK, Json(answer)).into_response()
}

fn internal_error() -> Response {
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.")
}

/// `clientIp`: `x-forwarded-for`'s first entry, else `x-real-ip`, else unknown.
fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("unknown")
        .to_owned()
}

#[cfg(test)]
#[path = "lifecycle_public_tests.rs"]
mod tests;
