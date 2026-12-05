//! Web billing the dashboard's Web, Funnels and Web discounts pages read and write: the web
//! overview, the per-app web config, web products, purchase links and the project's pay address.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/web.ts` (`webRoutes`' overview, `web_config`, `web_products`,
//!   `purchase_links` and `web_domain` GET, `slugIn`, `LinkIn`, `WebProductIn`, `DURATIONS`);
//! - `apps/server/src/services/web/config.ts` (`WebConfigIn`, `ThemeIn`, `webConfigOf`,
//!   `saveWebConfig`, `defaultScheme`, `stripeAppsOf`);
//! - `apps/server/src/services/web/catalog.ts` (`webProductsOf`);
//! - `apps/server/src/services/web/domains.ts` (`RESERVED_SLUGS`, `SLUG`, `DOMAIN`, `slugify`,
//!   `domainOf`, `payBaseOf`, `projectBase`, `cnameTarget`, `txtName`, `txtValue`);
//! - `apps/server/src/services/store-secrets.ts` (`secretText`, `storeSecretSet`,
//!   `storeSecretHintOf`, `storeSecretHint`, `stripeKeyHintOf`, `stripeConnected`, `stripeModeOf`,
//!   `stripeReachable`);
//! - `apps/server/src/routes/v2/shapes.ts` (`productShape`);
//! - `packages/core/src/funnels` (`DEFAULT_THEME`, `THEME_PRESETS`).
//!
//! Wire rules kept exactly: the `web_overview`/`web_provider`/`web_config`/`web_product`/
//! `purchase_link`/`web_domain` documents, the list envelope and `(created, id)` pagination, zod's
//! first issue as `${param}: ${message}`, the 409 for a taken slug, and the TS ordering rules.
//!
//! Known gaps (recorded in the block report):
//! - `POST …/web_products` answers the exact TS 422 when the Stripe app has no key (the offline
//!   case); with a key it reads the given price, or creates the product and price in Stripe with
//!   idempotency keys, then stores the web product.
//! - Store secrets are sealed with AES-GCM (`apps.secrets`); this server reads `secret_hints` and the
//!   legacy plain `credentials` to describe a Stripe app but cannot open a sealed key, so an app whose
//!   only key is sealed is reported as not reachable and a Stripe write refuses instead of guessing.
//! - `PUT …/web_domain` and `POST …/web_domain/actions/verify` need DNS-over-HTTPS and are later
//!   blocks; `GET …/web_domain` is here because the overview embeds the same document.
//! - A body with several unknown keys lists them alphabetically (`serde_json`'s map order) where V8
//!   preserves the order they were sent in; one unknown key is exact.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use fr_db::Executor;
use fr_db::catalog_v2::{AppCatalogRow, OfferingCatalogRow};
use fr_db::web::{self, NewPurchaseLink, PurchaseLinkRow, WebDomainRow};

use crate::AppState;
use crate::catalog::{from_minor, product_shape_json};
use crate::offerings::request_origin;
use crate::v2::{
    self, V2Error, authorize, database, paginate, read_json, request_now, utf16_len, zod_issue,
    zod_type,
};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/web", get(overview))
        .route("/v2/projects/{project_id}/web_domain", get(web_domain_get))
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/web_config",
            get(web_config_get).put(web_config_put),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/web_products",
            get(web_products_list).post(web_products_create),
        )
        .route(
            "/v2/projects/{project_id}/purchase_links",
            get(purchase_links_list).post(purchase_link_create),
        )
        .route(
            "/v2/projects/{project_id}/purchase_links/{link_id}",
            get(purchase_link_get)
                .patch(purchase_link_patch)
                .delete(purchase_link_delete),
        )
}

// ---- Shared vocabulary -----------------------------------------------------------------------

// A `const` cannot hold owned strings; the theme is built by `default_theme()` instead.
pub(crate) fn default_theme() -> Map<String, Value> {
    let mut theme = Map::new();
    theme.insert("background".to_owned(), json!("#FFFFFF"));
    theme.insert("text".to_owned(), json!("#0A0A0A"));
    theme.insert("accent".to_owned(), json!("#0A0A0A"));
    theme.insert("button_text".to_owned(), json!("#FFFFFF"));
    theme.insert("corner_radius".to_owned(), json!(0));
    theme
}

/// `DEFAULT_THEME` as a JSON object.
pub(crate) fn default_theme_value() -> Value {
    Value::Object(default_theme())
}

/// `THEME_PRESETS`.
pub(crate) fn theme_presets() -> Value {
    json!([
        {"name": "Ink", "theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}},
        {"name": "Night", "theme": {"background": "#0A0A0A", "text": "#FAFAFA", "accent": "#F7B500", "button_text": "#0A0A0A", "corner_radius": 0}},
        {"name": "Ocean", "theme": {"background": "#F4F8FB", "text": "#0B2540", "accent": "#2F6F9F", "button_text": "#FFFFFF", "corner_radius": 12}},
        {"name": "Forest", "theme": {"background": "#F6F8F2", "text": "#1E2A12", "accent": "#5F822B", "button_text": "#FFFFFF", "corner_radius": 12}},
        {"name": "Sunset", "theme": {"background": "#FFF8F3", "text": "#2B1608", "accent": "#C2410C", "button_text": "#FFFFFF", "corner_radius": 20}}
    ])
}

/// `RESERVED_SLUGS` (`services/web/domains.ts`).
const RESERVED_SLUGS: [&str; 16] = [
    "api",
    "r",
    "pay",
    "www",
    "admin",
    "assets",
    "static",
    "app",
    "success",
    "cancel",
    "v1",
    "v2",
    "auth",
    "oauth",
    "rcbilling",
    "login",
];

/// `SLUG`: 3 to 40 characters, starts and ends alphanumeric.
static SLUG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9](?:[a-z0-9-]{1,38}[a-z0-9])$").unwrap());

/// `https` (`services/web/config.ts`): `^https:\/\/[^\s"'<>]+$`.
static HTTPS_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^https://[^\s"'<>]+$"#).unwrap());

/// The hex colour of a funnel theme.
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#[0-9a-fA-F]{6}$").unwrap());

/// The app scheme (`myapp`): lower-case letters, digits and `+ . -`.
static APP_SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9+.-]{1,39}$").unwrap());

/// zod's e-mail pattern (v3.25), written as code: the `regex` crate has no look-ahead.
///
/// `/^(?!\.)(?!.*\.\.)([A-Z0-9_'+\-.]*)[A-Z0-9_+-]@([A-Z0-9][A-Z0-9\-]*\.)+[A-Z]{2,}$/i`
pub(crate) fn is_email(value: &str) -> bool {
    if value.starts_with('.') || value.contains("..") {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if domain.contains('@') || local.is_empty() {
        return false;
    }
    let local_ok = local
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '+' | '-' | '.'))
        && local
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'));
    if !local_ok {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let (tld, labels) = labels.split_last().expect("at least one label");
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    labels.iter().all(|label| {
        let mut chars = label.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// `BROWSER_SCHEMES` (`services/web/config.ts`): a deep link must open the app, not the browser.
const BROWSER_SCHEMES: [&str; 14] = [
    "http",
    "https",
    "javascript",
    "data",
    "vbscript",
    "file",
    "blob",
    "about",
    "ftp",
    "ws",
    "wss",
    "mailto",
    "tel",
    "sms",
];

// ---- zod-shaped issues ------------------------------------------------------------------------

fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn index(path: &str, at: usize) -> String {
    if path.is_empty() {
        at.to_string()
    } else {
        format!("{path}.{at}")
    }
}

/// A present member: `None` only when the key is absent.
pub(crate) fn member<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    object.get(key)
}

/// `invalid_type` with zod's wording.
pub(crate) fn type_error(value: &Value, wanted: &str, path: &str) -> V2Error {
    zod_issue(
        path,
        format!("Expected {wanted}, received {}", zod_type(value)),
    )
}

/// A required member: `Required` when absent.
pub(crate) fn required_error(path: &str) -> V2Error {
    zod_issue(path, "Required")
}

/// A string member; `null` is a type error (the schemas that accept null say so themselves).
pub(crate) fn string_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<String>, V2Error> {
    match member(object, key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(other) => Err(type_error(other, "string", &child(path, key))),
    }
}

pub(crate) fn required_string(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<String, V2Error> {
    string_member(object, key, path)?.ok_or_else(|| required_error(&child(path, key)))
}

/// A string member that also accepts `null`: `None` absent, `Some(None)` null.
fn nullable_string_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<Option<String>>, V2Error> {
    match member(object, key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => Ok(Some(Some(text.clone()))),
        Some(other) => Err(type_error(other, "string", &child(path, key))),
    }
}

/// `z.string().trim().min(n).max(m)` after the type check.
pub(crate) fn trim_bounds(
    text: &str,
    min: Option<usize>,
    max: Option<usize>,
    path: &str,
) -> Result<String, V2Error> {
    let trimmed = text.trim().to_owned();
    if let Some(min) = min
        && utf16_len(&trimmed) < min
    {
        return Err(zod_issue(
            path,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if let Some(max) = max
        && utf16_len(&trimmed) > max
    {
        return Err(zod_issue(
            path,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(trimmed)
}

fn enum_error(expected: &[&str], received: &Value, path: &str) -> V2Error {
    match received {
        Value::String(text) => {
            let list = expected
                .iter()
                .map(|value| format!("'{value}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            zod_issue(
                path,
                format!("Invalid enum value. Expected {list}, received '{text}'"),
            )
        }
        other => {
            let list = expected
                .iter()
                .map(|value| format!("'{value}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            type_error(other, &list, path)
        }
    }
}

/// An enum member; `None` when absent.
pub(crate) fn enum_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    values: &[&str],
) -> Result<Option<String>, V2Error> {
    match member(object, key) {
        None => Ok(None),
        Some(Value::String(text)) if values.contains(&text.as_str()) => Ok(Some(text.clone())),
        Some(other) => Err(enum_error(values, other, &child(path, key))),
    }
}

fn integer_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<i64>, V2Error> {
    let at = child(path, key);
    match member(object, key) {
        None => Ok(None),
        Some(Value::Number(number)) => {
            let Some(value) = number.as_f64() else {
                return Err(zod_issue(&at, "Number must be finite"));
            };
            if !value.is_finite() {
                return Err(zod_issue(&at, "Number must be finite"));
            }
            if value.fract() != 0.0 {
                return Err(zod_issue(&at, "Expected integer, received float"));
            }
            Ok(Some(value as i64))
        }
        Some(other) => Err(type_error(other, "number", &at)),
    }
}

/// `z.number().int().min(lo).max(hi)`, in the schema's check order.
pub(crate) fn integer_between(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    lo: Option<i64>,
    hi: Option<i64>,
) -> Result<Option<i64>, V2Error> {
    let Some(value) = integer_member(object, key, path)? else {
        return Ok(None);
    };
    let at = child(path, key);
    if let Some(lo) = lo
        && value < lo
    {
        return Err(zod_issue(
            &at,
            format!("Number must be greater than or equal to {lo}"),
        ));
    }
    if let Some(hi) = hi
        && value > hi
    {
        return Err(zod_issue(
            &at,
            format!("Number must be less than or equal to {hi}"),
        ));
    }
    Ok(Some(value))
}

/// `z.number().positive().max(hi)` for a money amount; `None` when absent.
pub(crate) fn positive_number(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    hi: f64,
) -> Result<Option<f64>, V2Error> {
    let at = child(path, key);
    match member(object, key) {
        None => Ok(None),
        Some(Value::Number(number)) => {
            let value = number.as_f64().unwrap_or(f64::NAN);
            if !value.is_finite() {
                return Err(zod_issue(&at, "Number must be finite"));
            }
            if value <= 0.0 {
                return Err(zod_issue(&at, "Number must be greater than 0"));
            }
            if value > hi {
                return Err(zod_issue(
                    &at,
                    format!("Number must be less than or equal to {}", hi as i64),
                ));
            }
            Ok(Some(value))
        }
        Some(other) => Err(type_error(other, "number", &at)),
    }
}

/// `z.number().int().positive()`, in zod's check order.
pub(crate) fn positive_integer_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<i64>, V2Error> {
    let Some(value) = integer_member(object, key, path)? else {
        return Ok(None);
    };
    if value <= 0 {
        return Err(zod_issue(
            &child(path, key),
            "Number must be greater than 0",
        ));
    }
    Ok(Some(value))
}

fn boolean_member(object: &Map<String, Value>, key: &str) -> Result<Option<bool>, V2Error> {
    match member(object, key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(type_error(other, "boolean", key)),
    }
}

/// The strict-object tail: unknown keys are reported after the shape's own issues, as zod does.
pub(crate) fn check_unknown(
    object: &Map<String, Value>,
    known: &[&str],
    path: &str,
) -> Result<(), V2Error> {
    let extra: Vec<&String> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    let listed = extra
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(zod_issue(
        path,
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

// ---- Slug and page URLs ----------------------------------------------------------------------

/// `slugify`: lower-case, diacritics folded, every other run of characters a dash, 40 characters.
pub(crate) fn slugify(value: &str) -> String {
    let mut folded = String::with_capacity(value.len());
    for character in value.to_lowercase().chars() {
        folded.push(fold_diacritic(character));
    }
    let mut out = String::with_capacity(folded.len());
    let mut last_dash = false;
    for character in folded.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let sliced: String = trimmed.chars().take(40).collect();
    sliced.trim_end_matches('-').to_owned()
}

/// The Latin-1 and Latin Extended-A letters NFKD decomposes; anything else is kept.
fn fold_diacritic(character: char) -> char {
    match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'æ' => 'e',
        'œ' => 'o',
        other => other,
    }
}

/// `domainOf`'s default base: the project's slug, `-app` when too short or reserved.
fn default_slug_base(project_name: &str) -> String {
    let mut base = slugify(project_name);
    if base.is_empty() {
        base = "app".to_owned();
    }
    if utf16_len(&base) < 3 || RESERVED_SLUGS.contains(&base.as_str()) {
        base = format!("{base}-app");
        base = base.strip_prefix('-').unwrap_or(&base).to_owned();
    }
    base
}

pub(crate) fn random_suffix(len: usize) -> Result<String, V2Error> {
    let bytes = crate::apps::random_bytes()?;
    Ok(fr_core::ids::new_id("", len, &bytes))
}

/// `domainOf`: the project's web domain row, created from the project's name the first time.
pub(crate) async fn domain_of(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<WebDomainRow, V2Error> {
    if let Some(row) = web::web_domain(client, project_id).await? {
        return Ok(row);
    }
    let name = web::project_name(client, project_id)
        .await?
        .unwrap_or_default();
    let base = default_slug_base(&name);
    for attempt in 0..8 {
        let slug = if attempt == 0 {
            base.clone()
        } else {
            let head: String = base.chars().take(33).collect();
            format!("{head}-{}", random_suffix(6)?)
        };
        let token = random_suffix(24)?;
        if let Some(row) = web::insert_web_domain(client, project_id, &slug, &token, now).await? {
            return Ok(row);
        }
        if let Some(row) = web::web_domain(client, project_id).await? {
            return Ok(row);
        }
    }
    Err(V2Error::internal(
        "Could not pick a web slug for the project.",
    ))
}

/// `payBaseOf`.
pub(crate) fn pay_base_of(pay_url: Option<&str>, origin: &str) -> String {
    let base = match pay_url.map(str::trim).filter(|value| !value.is_empty()) {
        Some(configured) => configured.to_owned(),
        None => format!("{origin}/pay"),
    };
    base.trim_end_matches('/').to_owned()
}

/// `projectBase`.
pub(crate) fn project_base_of(pay_base: &str, domain: &WebDomainRow) -> String {
    match domain.custom_domain.as_deref() {
        Some(custom) if domain.status == "verified" => format!("https://{custom}"),
        _ => format!("{pay_base}/{}", domain.slug),
    }
}

/// `cnameTarget`.
pub(crate) fn cname_target(configured: Option<&str>, pay_base: &str) -> String {
    match configured.map(str::trim).filter(|value| !value.is_empty()) {
        Some(target) => target
            .trim()
            .to_lowercase()
            .trim_end_matches('.')
            .to_owned(),
        None => hostname_of(pay_base).unwrap_or_else(|| "localhost".to_owned()),
    }
}

/// `new URL(url).hostname`, `None` when JavaScript would throw.
fn hostname_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

pub(crate) fn txt_name(domain: &str) -> String {
    format!("_fullrevenue.{domain}")
}

pub(crate) fn txt_value(token: &str) -> String {
    format!("fullrevenue-verify={token}")
}

/// `domainShape`.
pub(crate) fn domain_shape(state: &AppState, pay_base: &str, domain: &WebDomainRow) -> Value {
    let target = cname_target(state.custom_domain_target(), pay_base);
    let dns: Vec<Value> = match domain.custom_domain.as_deref() {
        Some(custom) => vec![
            json!({"type": "CNAME", "name": custom, "value": target}),
            json!({"type": "TXT", "name": txt_name(custom), "value": txt_value(&domain.verification_token)}),
        ],
        None => Vec::new(),
    };
    json!({
        "object": "web_domain",
        "slug": domain.slug,
        "pay_base": pay_base,
        "default_base": format!("{pay_base}/{}", domain.slug),
        "base": project_base_of(pay_base, domain),
        "custom_domain": domain.custom_domain,
        "status": if domain.custom_domain.is_some() { domain.status.clone() } else { "none".to_owned() },
        "verified_at": ms(domain.verified_at),
        "checked_at": ms(domain.checked_at),
        "error": domain.error,
        "dns": dns,
        "cloud_note": if state.edition() == crate::Edition::Cloud {
            Some("On FullRevenue Cloud the domain also needs a TLS certificate, which FullRevenue adds after verification (see the custom domains guide).")
        } else {
            None
        },
    })
}

fn ms(value: Option<DateTime<Utc>>) -> Value {
    match value {
        Some(value) => json!(value.timestamp_millis()),
        None => Value::Null,
    }
}

/// `pageUrl`.
pub(crate) fn page_url(pay_base: &str, domain: &WebDomainRow, slug: &str) -> String {
    format!("{}/{slug}", project_base_of(pay_base, domain))
}

/// Whether another link or funnel of the project holds this slug (`slugFree`).
pub(crate) async fn slug_free(
    client: &fr_db::Client,
    project_id: &str,
    slug: &str,
    except_link: Option<&str>,
    except_funnel: Option<&str>,
) -> Result<bool, V2Error> {
    let link = web::purchase_link_by_slug(client, project_id, slug).await?;
    let funnel = web::funnel_by_slug(client, project_id, slug).await?;
    let link_free = match link {
        Some(id) => except_link == Some(id.as_str()),
        None => true,
    };
    let funnel_free = match funnel {
        Some(id) => except_funnel == Some(id.as_str()),
        None => true,
    };
    Ok(link_free && funnel_free)
}

/// `uniqueSlug`.
pub(crate) async fn unique_slug(
    client: &fr_db::Client,
    project_id: &str,
    name: &str,
) -> Result<String, V2Error> {
    let slugified = slugify(name);
    let mut base: String = slugified.chars().take(30).collect();
    if base.is_empty() {
        base = "page".to_owned();
    }
    while utf16_len(&base) < 3 {
        base.push('x');
    }
    for attempt in 0..20 {
        let candidate = if attempt == 0 && !RESERVED_SLUGS.contains(&base.as_str()) {
            base.clone()
        } else {
            let head: String = base.chars().take(30).collect();
            format!("{head}-{}", random_suffix(4)?)
        };
        if SLUG.is_match(&candidate)
            && slug_free(client, project_id, &candidate, None, None).await?
        {
            return Ok(candidate);
        }
    }
    Ok(format!("page-{}", random_suffix(8)?))
}

// ---- Stripe apps and their secrets -----------------------------------------------------------

/// `stripeAppsOf`: the project's Stripe apps, oldest first.
pub(crate) async fn stripe_apps(
    client: &fr_db::Client,
    project_id: &str,
) -> Result<Vec<AppCatalogRow>, V2Error> {
    let mut apps: Vec<AppCatalogRow> = web::web_apps(client, project_id)
        .await?
        .into_iter()
        .filter(|app| app.app_type == "stripe")
        .collect();
    apps.sort_by_key(|app| app.created_at);
    Ok(apps)
}

/// `stripeApp`: the app of this project, which must be a Stripe app.
pub(crate) async fn stripe_app(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
) -> Result<AppCatalogRow, V2Error> {
    let app = web::web_apps(client, project_id)
        .await?
        .into_iter()
        .find(|app| app.id == app_id)
        .ok_or_else(|| v2::not_found("App"))?;
    if app.app_type != "stripe" {
        return Err(V2Error::param(
            "Web billing needs a Stripe app. Add one under Apps → Stripe.",
            "app_id",
        ));
    }
    Ok(app)
}

/// `secretText`: a trimmed non-empty string, an object as its JSON, anything else not a secret.
fn secret_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Object(map) => serde_json::to_string(map).ok(),
        _ => None,
    }
}

/// `storeSecretHintOf`: the hint the dashboard shows, sealed hint first, legacy plain value next.
pub(crate) fn secret_hint_of(app: &AppCatalogRow, field: &str) -> Option<String> {
    if let Some(hint) = app.secret_hints.get(field).and_then(Value::as_str) {
        return Some(hint.to_owned());
    }
    let value = app.credentials.get(field).and_then(secret_text)?;
    Some(secret_hint(field, &value))
}

/// `storeSecretHint`.
fn secret_hint(field: &str, value: &str) -> String {
    if field == "stripe_secret_key" {
        let prefix = ["rk_live_", "rk_test_", "sk_live_", "sk_test_"]
            .iter()
            .find(|prefix| value.starts_with(**prefix))
            .copied()
            .unwrap_or("");
        let last4: String = value
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return format!("{prefix}…{last4}");
    }
    if field == "stripe_connect_account_id" {
        let last4: String = value
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return format!("acct_…{last4}");
    }
    "set".to_owned()
}

/// `storeSecretSet`: a sealed hint or a legacy plain value.
pub(crate) fn secret_set(app: &AppCatalogRow, field: &str) -> bool {
    if app.secret_hints.get(field).is_some() {
        return true;
    }
    app.credentials.get(field).and_then(secret_text).is_some()
}

/// `stripeKeyHintOf`.
fn stripe_key_hint(app: &AppCatalogRow) -> Value {
    let Some(hint) = secret_hint_of(app, "stripe_secret_key") else {
        return json!({"configured": false, "mode": null, "kind": null, "last4": null});
    };
    let mode = if hint.contains("_test_") {
        "test"
    } else {
        "live"
    };
    let kind = if hint.starts_with("rk_") {
        "restricted"
    } else if hint.starts_with("sk_") {
        "secret"
    } else {
        "other"
    };
    let last4: String = hint
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    json!({"configured": true, "mode": mode, "kind": kind, "last4": last4})
}

/// `stripeConnected`: "Connect with Stripe" linked an account.
pub(crate) fn stripe_connected(app: &AppCatalogRow) -> bool {
    secret_set(app, "stripe_connect_account_id")
}

/// `stripeModeOf`.
pub(crate) fn stripe_mode_of(app: &AppCatalogRow) -> Value {
    if stripe_connected(app) {
        return match app
            .credentials
            .get("stripe_connect_mode")
            .and_then(Value::as_str)
        {
            Some("test") => json!("test"),
            _ => json!("live"),
        };
    }
    stripe_key_hint(app)["mode"].clone()
}

/// `stripeReachable`: a restricted key or a connection (the default provider choice).
pub(crate) fn stripe_reachable(app: &AppCatalogRow) -> bool {
    secret_set(app, "stripe_secret_key") || stripe_connected(app)
}

/// `defaultStripeApp`: the named app (which must be a Stripe app), else the first reachable one,
/// else the first.
pub(crate) async fn default_stripe_app(
    client: &fr_db::Client,
    project_id: &str,
    requested: Option<&str>,
) -> Result<Option<AppCatalogRow>, V2Error> {
    let apps = stripe_apps(client, project_id).await?;
    if let Some(requested) = requested {
        return apps
            .into_iter()
            .find(|app| app.id == requested)
            .map(Some)
            .ok_or_else(|| {
                V2Error::param("app_id must be a Stripe app of this project.", "app_id")
            });
    }
    Ok(apps
        .iter()
        .find(|app| stripe_reachable(app))
        .cloned()
        .or_else(|| apps.first().cloned()))
}

// ---- Web config ------------------------------------------------------------------------------

/// `defaultScheme`: `fr-` and ten hex characters of the project id's SHA-256.
pub(crate) fn default_scheme(project_id: &str) -> String {
    let digest = Sha256::digest(project_id.as_bytes());
    let hex = digest
        .iter()
        .take(5)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("fr-{hex}")
}

/// The resolved config of one Stripe app (`webConfigOf`).
pub(crate) struct ResolvedConfig {
    pub(crate) config: Map<String, Value>,
    pub(crate) saved: bool,
    pub(crate) updated_at: Option<DateTime<Utc>>,
}

pub(crate) async fn web_config_of(
    client: &fr_db::Client,
    app: &AppCatalogRow,
) -> Result<ResolvedConfig, V2Error> {
    let row = web::web_config(client, &app.id).await?;
    let stored = row.as_ref().and_then(|row| row.config.as_object());
    let mut config = Map::new();
    config.insert(
        "app_name".to_owned(),
        match stored.and_then(|config| config.get("app_name")) {
            Some(Value::String(name)) => json!(name),
            _ => json!(app.name),
        },
    );
    config.insert(
        "logo_url".to_owned(),
        stored
            .and_then(|config| config.get("logo_url"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let mut theme = default_theme();
    if let Some(Value::Object(stored_theme)) = stored.and_then(|config| config.get("theme")) {
        for (key, value) in stored_theme {
            theme.insert(key.clone(), value.clone());
        }
    }
    config.insert("theme".to_owned(), Value::Object(theme));
    for key in [
        "terms_url",
        "privacy_url",
        "support_email",
        "success_redirect_url",
        "success_title",
        "success_body",
        "cancel_url",
        "app_store_url",
        "play_store_url",
    ] {
        config.insert(
            key.to_owned(),
            stored
                .and_then(|config| config.get(key))
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
    config.insert(
        "success_mode".to_owned(),
        match stored.and_then(|config| config.get("success_mode")) {
            Some(Value::String(mode)) => json!(mode),
            _ => json!("show_redemption"),
        },
    );
    config.insert(
        "app_scheme".to_owned(),
        match stored.and_then(|config| config.get("app_scheme")) {
            Some(Value::String(scheme)) => json!(scheme),
            _ => json!(default_scheme(&app.project_id)),
        },
    );
    config.insert(
        "redemption_link_hours".to_owned(),
        match stored.and_then(|config| config.get("redemption_link_hours")) {
            Some(Value::Number(hours)) => json!(hours),
            _ => json!(24),
        },
    );
    Ok(ResolvedConfig {
        config,
        saved: row.is_some(),
        updated_at: row.as_ref().map(|row| row.updated_at),
    })
}

/// One validated `WebConfigIn` body. `Some(Null)` is an explicit `null`.
#[derive(Debug, Default)]
pub(crate) struct WebConfigInput {
    app_name: Option<String>,
    logo_url: Option<Value>,
    theme: Option<Value>,
    terms_url: Option<Value>,
    privacy_url: Option<Value>,
    support_email: Option<Value>,
    success_mode: Option<String>,
    success_redirect_url: Option<Value>,
    success_title: Option<Value>,
    success_body: Option<Value>,
    cancel_url: Option<Value>,
    app_scheme: Option<String>,
    app_store_url: Option<Value>,
    play_store_url: Option<Value>,
    redemption_link_hours: Option<i64>,
}

const WEB_CONFIG_KEYS: [&str; 15] = [
    "app_name",
    "logo_url",
    "theme",
    "terms_url",
    "privacy_url",
    "support_email",
    "success_mode",
    "success_redirect_url",
    "success_title",
    "success_body",
    "cancel_url",
    "app_scheme",
    "app_store_url",
    "play_store_url",
    "redemption_link_hours",
];

/// `body(c, WebConfigIn)`.
pub(crate) fn parse_web_config(body: &Value) -> Result<WebConfigInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let mut input = WebConfigInput::default();

    if let Some(name) = string_member(object, "app_name", "")? {
        let name = trim_bounds(&name, Some(1), Some(80), "app_name")?;
        if name.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}') {
            return Err(zod_issue("app_name", "must be one line of text"));
        }
        input.app_name = Some(name);
    }
    input.logo_url = https_member(object, "logo_url", "")?;
    input.theme = theme_member(object)?;
    input.terms_url = https_member(object, "terms_url", "")?;
    input.privacy_url = https_member(object, "privacy_url", "")?;
    input.support_email = email_member(object)?;
    input.success_mode = enum_member(object, "success_mode", "", &["show_redemption", "redirect"])?;
    input.success_redirect_url = https_member(object, "success_redirect_url", "")?;
    input.success_title = nullable_text(object, "success_title", 1, 120)?;
    input.success_body = nullable_text(object, "success_body", 0, 600)?;
    input.cancel_url = https_member(object, "cancel_url", "")?;
    if let Some(scheme) = string_member(object, "app_scheme", "")? {
        let scheme = scheme.trim().to_owned();
        if !APP_SCHEME.is_match(&scheme) {
            return Err(zod_issue(
                "app_scheme",
                "must be a URL scheme such as myapp (lower case letters, digits, + . -)",
            ));
        }
        if BROWSER_SCHEMES.contains(&scheme.as_str()) {
            return Err(zod_issue(
                "app_scheme",
                "must be your app's own scheme, not a browser scheme such as https or javascript",
            ));
        }
        input.app_scheme = Some(scheme);
    }
    input.app_store_url = https_member(object, "app_store_url", "")?;
    input.play_store_url = https_member(object, "play_store_url", "")?;
    input.redemption_link_hours =
        integer_between(object, "redemption_link_hours", "", Some(1), Some(720))?;

    check_unknown(object, &WEB_CONFIG_KEYS, "")?;
    Ok(input)
}

/// `https.nullable().optional()`: absent, null or an https URL.
fn https_member(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<Value>, V2Error> {
    let Some(value) = nullable_string_member(object, key, path)? else {
        return Ok(None);
    };
    let Some(text) = value else {
        return Ok(Some(Value::Null));
    };
    let at = child(path, key);
    let text = text.trim().to_owned();
    if utf16_len(&text) > 2048 {
        return Err(zod_issue(
            &at,
            "String must contain at most 2048 character(s)",
        ));
    }
    if !HTTPS_URL.is_match(&text) {
        return Err(zod_issue(&at, "must be an https URL"));
    }
    Ok(Some(Value::String(text)))
}

/// `z.string().trim().email().max(254).nullable().optional()`.
fn email_member(object: &Map<String, Value>) -> Result<Option<Value>, V2Error> {
    let Some(value) = nullable_string_member(object, "support_email", "")? else {
        return Ok(None);
    };
    let Some(text) = value else {
        return Ok(Some(Value::Null));
    };
    let text = text.trim().to_owned();
    if !is_email(&text) {
        return Err(zod_issue("support_email", "Invalid email"));
    }
    if utf16_len(&text) > 254 {
        return Err(zod_issue(
            "support_email",
            "String must contain at most 254 character(s)",
        ));
    }
    Ok(Some(Value::String(text)))
}

/// `z.string().trim().min(1).max(120).nullable().optional()` (and the 600-character body form).
fn nullable_text(
    object: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
) -> Result<Option<Value>, V2Error> {
    let Some(value) = nullable_string_member(object, key, "")? else {
        return Ok(None);
    };
    let Some(text) = value else {
        return Ok(Some(Value::Null));
    };
    let min = (min > 0).then_some(min);
    Ok(Some(Value::String(trim_bounds(
        &text,
        min,
        Some(max),
        key,
    )?)))
}

/// `ThemeIn`: the five fields, all required, extra members ignored.
fn theme_member(object: &Map<String, Value>) -> Result<Option<Value>, V2Error> {
    let Some(value) = member(object, "theme") else {
        return Ok(None);
    };
    let Value::Object(theme) = value else {
        return Err(type_error(value, "object", "theme"));
    };
    let mut out = Map::new();
    for key in ["background", "text", "accent", "button_text"] {
        let text = required_string(theme, key, "theme")?;
        let at = child("theme", key);
        if !HEX.is_match(&text) {
            return Err(zod_issue(&at, "must be a colour like #0A0A0A"));
        }
        out.insert(key.to_owned(), Value::String(text));
    }
    let radius = required_integer(theme, "corner_radius", "theme", Some(0), Some(24))?;
    out.insert("corner_radius".to_owned(), json!(radius));
    Ok(Some(Value::Object(out)))
}

fn required_integer(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    lo: Option<i64>,
    hi: Option<i64>,
) -> Result<i64, V2Error> {
    integer_between(object, key, path, lo, hi)?.ok_or_else(|| required_error(&child(path, key)))
}

// ---- Web overview ----------------------------------------------------------------------------

async fn overview(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match overview_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn overview_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let pay_base = pay_base_of(state.pay_url(), &request_origin(headers, uri));
    let apps = stripe_apps(&client, project_id).await?;
    let mut configs = BTreeSet::new();
    for app in &apps {
        if web::web_config(&client, &app.id).await?.is_some() {
            configs.insert(app.id.clone());
        }
    }
    let products = web::web_products(&client, project_id, None).await?;
    let product_ids: Vec<String> = products
        .iter()
        .map(|row| row.web.product_id.clone())
        .collect();
    let offerings = web::offering_ids_with_products(&client, &product_ids).await?;
    let domain = domain_of(&client, project_id, request_now(state)).await?;
    let providers: Vec<Value> = apps
        .iter()
        .map(|app| {
            let connection = if stripe_connected(app) {
                json!("stripe_connect")
            } else if secret_set(app, "stripe_secret_key") {
                json!("restricted_key")
            } else {
                Value::Null
            };
            json!({
                "object": "web_provider",
                "id": app.id,
                "name": app.name,
                "type": "stripe",
                "public_key": app.public_key,
                "key": stripe_key_hint(app),
                "connection": connection,
                "connected_account": if stripe_connected(app) {
                    secret_hint_of(app, "stripe_connect_account_id")
                } else {
                    None
                },
                "mode": stripe_mode_of(app),
                "web_config": configs.contains(&app.id),
                "created_at": app.created_at.timestamp_millis(),
            })
        })
        .collect();
    let body = json!({
        "object": "web_overview",
        "pay_base": pay_base,
        "project_base": project_base_of(&pay_base, &domain),
        "domain": domain_shape(state, &pay_base, &domain),
        "providers": providers,
        "checklist": {
            "connect_stripe": apps.iter().any(|app| stripe_connected(app) || secret_set(app, "stripe_secret_key")),
            "web_config": !configs.is_empty(),
            "web_products": !products.is_empty(),
            "offering": !offerings.is_empty(),
        },
        "web_products": products.len(),
        "offerings_with_web_products": offerings,
    });
    drop(client);
    Ok(body)
}

// ---- Web config routes -----------------------------------------------------------------------

async fn web_config_get(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match web_config_get_answer(&state, &project_id, &app_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn web_config_get_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let app = stripe_app(&client, project_id, app_id).await?;
    let resolved = web_config_of(&client, &app).await?;
    drop(client);
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("web_config"));
    out.insert("app_id".to_owned(), json!(app.id));
    out.insert("saved".to_owned(), json!(resolved.saved));
    out.insert("updated_at".to_owned(), ms(resolved.updated_at));
    for (key, value) in resolved.config {
        out.insert(key, value);
    }
    out.insert("presets".to_owned(), theme_presets());
    Ok(Value::Object(out))
}

async fn web_config_put(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match web_config_put_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// JavaScript truthiness, for the members the TypeScript tests with `!value`.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `saveWebConfig`: the input merged over the resolved config, then the redirect check, then the
/// upsert.
pub(crate) fn merge_web_config(
    current: Map<String, Value>,
    input: &WebConfigInput,
) -> Result<Map<String, Value>, V2Error> {
    let mut next = current;
    let mut set = |key: &str, value: Value| {
        next.insert(key.to_owned(), value);
    };
    if let Some(value) = &input.app_name {
        set("app_name", json!(value));
    }
    if let Some(value) = &input.logo_url {
        set("logo_url", value.clone());
    }
    if let Some(value) = &input.theme {
        set("theme", value.clone());
    }
    if let Some(value) = &input.terms_url {
        set("terms_url", value.clone());
    }
    if let Some(value) = &input.privacy_url {
        set("privacy_url", value.clone());
    }
    if let Some(value) = &input.support_email {
        set("support_email", value.clone());
    }
    if let Some(value) = &input.success_mode {
        set("success_mode", json!(value));
    }
    if let Some(value) = &input.success_redirect_url {
        set("success_redirect_url", value.clone());
    }
    if let Some(value) = &input.success_title {
        set("success_title", value.clone());
    }
    if let Some(value) = &input.success_body {
        set("success_body", value.clone());
    }
    if let Some(value) = &input.cancel_url {
        set("cancel_url", value.clone());
    }
    if let Some(value) = &input.app_scheme {
        set("app_scheme", json!(value));
    }
    if let Some(value) = &input.app_store_url {
        set("app_store_url", value.clone());
    }
    if let Some(value) = &input.play_store_url {
        set("play_store_url", value.clone());
    }
    if let Some(value) = input.redemption_link_hours {
        set("redemption_link_hours", json!(value));
    }
    if next.get("success_mode").and_then(Value::as_str) == Some("redirect")
        && next
            .get("success_redirect_url")
            .is_none_or(|value| !js_truthy(value))
    {
        return Err(V2Error::param(
            "success_redirect_url is required when success_mode is redirect.",
            "success_redirect_url",
        ));
    }
    Ok(next)
}

async fn web_config_put_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = stripe_app(&client, project_id, app_id).await?;
    let input = parse_web_config(&read_json(body)?)?;
    let current = web_config_of(&client, &app).await?;
    let next = merge_web_config(current.config, &input)?;
    let now = request_now(state);
    let value = Value::Object(next.clone());
    web::upsert_web_config(&client, &app.id, project_id, &value, now).await?;
    drop(client);
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("web_config"));
    out.insert("app_id".to_owned(), json!(app.id));
    out.insert("saved".to_owned(), json!(true));
    out.insert("updated_at".to_owned(), json!(now.timestamp_millis()));
    for (key, value) in next {
        out.insert(key, value);
    }
    out.insert("presets".to_owned(), theme_presets());
    Ok(Value::Object(out))
}

// ---- Web products ----------------------------------------------------------------------------

async fn web_products_list(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match web_products_list_answer(&state, &project_id, &app_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn web_products_list_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read",
    )
    .await?;
    let app = stripe_app(&client, project_id, app_id).await?;
    let rows = web::web_products(&client, project_id, Some(&app.id)).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.product.id.clone(),
        |row| row.web.created_at.timestamp_millis(),
        web_product_shape,
    )?;
    drop(client);
    Ok(body)
}

/// `webProductShape`.
fn web_product_shape(row: &web::WebProductJoinRow) -> Value {
    json!({
        "object": "web_product",
        "product": product_shape_json(&row.product),
        "stripe_product_id": row.web.stripe_product_id,
        "stripe_price_id": row.web.stripe_price_id,
        "price": {
            "amount": from_minor(row.web.amount_minor, &row.web.currency),
            "amount_minor": row.web.amount_minor,
            "currency": row.web.currency.to_uppercase(),
        },
        "interval": row.web.interval,
        "interval_count": row.web.interval_count,
        "trial_days": row.web.trial_days,
        "created_at": row.web.created_at.timestamp_millis(),
    })
}

async fn web_products_create(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match web_products_create_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn web_products_create_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read_write",
    )
    .await?;
    let app = stripe_app(&client, project_id, app_id).await?;
    let input = parse_web_product(&read_json(body)?)?;
    let connected = stripe_connected(&app);
    let keyed = crate::stripe_writes::keyed_app(state, app.clone()).map_err(V2Error::from)?;
    let Some(keyed) = keyed else {
        let message = if connected {
            "This app is connected with Stripe Connect, but this server has no Stripe Connect \
             platform key for the connection's mode."
        } else {
            "This Stripe app has no API key yet. Connect with Stripe, or add a restricted key \
             with write access to Products and Prices."
        };
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            message,
        )
        .with_param("app_id"));
    };
    let now = request_now(state);
    let request_id = random_suffix(12)?;
    let price = match &input.stripe_price_id {
        Some(price_id) => keyed
            .reader
            .get_path(&format!(
                "/v1/prices/{}",
                fr_stores::stripe::encode_uri_component(price_id)
            ))
            .await
            .map_err(|failure| stripe_product_error(failure, connected, true))?,
        None => {
            let Some((amount, currency)) = &input.price else {
                return Err(V2Error::param(
                    "price is required (or stripe_price_id to link an existing price).",
                    "price",
                ));
            };
            let duration = if input.product_type == "subscription" {
                let Some(duration) = input.duration.as_deref() else {
                    return Err(V2Error::param(
                        "duration is required for a subscription.",
                        "duration",
                    ));
                };
                Some(duration_interval(duration))
            } else {
                None
            };
            let product = keyed
                .reader
                .post(
                    "/v1/products",
                    &json!({
                        "name": input.display_name,
                        "metadata": {"fullrevenue_project": project_id},
                    }),
                    Some(&format!("rd-product-{request_id}")),
                )
                .await
                .map_err(|failure| stripe_product_error(failure, connected, false))?;
            let product_id = product
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut params = json!({
                "product": product_id,
                "currency": currency.to_lowercase(),
                "unit_amount": crate::discounts::major_to_minor(*amount, currency),
                "metadata": {"fullrevenue_project": project_id},
            });
            if let Some((interval, count)) = duration {
                params["recurring"] = json!({"interval": interval, "interval_count": count});
            }
            keyed
                .reader
                .post(
                    "/v1/prices",
                    &params,
                    Some(&format!("rd-price-{request_id}")),
                )
                .await
                .map_err(|failure| stripe_product_error(failure, connected, false))?
        }
    };
    let price_id = price
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let stripe_product = match price.get("product") {
        Some(Value::String(id)) => id.clone(),
        Some(Value::Object(product)) => product
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    };
    let recurring = price.get("recurring").filter(|value| value.is_object());
    if input.product_type == "subscription" && recurring.is_none() {
        return Err(V2Error::param(
            "That Stripe price is a one-time price; use type consumable or non_consumable.",
            "stripe_price_id",
        ));
    }
    if input.product_type != "subscription" && recurring.is_some() {
        return Err(V2Error::param(
            "That Stripe price is recurring; use type subscription.",
            "stripe_price_id",
        ));
    }
    let Some(amount_minor) = price.get("unit_amount").and_then(Value::as_i64) else {
        return Err(V2Error::param(
            "Only prices with a fixed unit amount can be sold on the web.",
            "stripe_price_id",
        ));
    };
    if fr_db::store_listings::product_of_app(&client, &app.id, &price_id)
        .await?
        .is_some()
    {
        return Err(V2Error {
            status: StatusCode::CONFLICT,
            kind: "resource_already_exists",
            message: "A product for this Stripe price already exists in this app.".to_owned(),
            param: Some("stripe_price_id".to_owned()),
            retryable: false,
        });
    }
    let interval = recurring
        .and_then(|value| value.get("interval"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let interval_count = recurring
        .and_then(|value| value.get("interval_count"))
        .and_then(Value::as_i64);
    let recurring_trial = recurring
        .and_then(|value| value.get("trial_period_days"))
        .and_then(Value::as_i64);
    let duration = interval
        .as_deref()
        .map(|interval| duration_of(interval, interval_count));
    let currency = price
        .get("currency")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase();
    let id = format!("prod{}", random_suffix(14)?);
    fr_db::store_listings::insert_imported_product(
        &client,
        &id,
        project_id,
        &app.id,
        &price_id,
        &input.product_type,
        Some(&input.display_name),
        duration.as_deref(),
        now,
    )
    .await?;
    fr_db::store_listings::insert_web_product(
        &client,
        &id,
        project_id,
        &app.id,
        &stripe_product,
        &price_id,
        amount_minor,
        &currency,
        interval.as_deref(),
        interval_count.and_then(|count| i32::try_from(count).ok()),
        input
            .trial_days
            .or(recurring_trial)
            .and_then(|days| i32::try_from(days).ok()),
        now,
    )
    .await?;
    if let Some(ids) = input.entitlement_ids.as_ref().filter(|ids| !ids.is_empty()) {
        let known: Vec<String> = client
            .query(
                "select id from entitlements where project_id = $1 and id in \
                 (select value from json_each($2))",
                &[&project_id, &serde_json::to_string(ids).unwrap_or_default()],
            )
            .await?
            .iter()
            .map(|row| row.get::<_, String>("id"))
            .collect();
        fr_db::store_listings::attach_entitlement_products(
            &client,
            &known,
            std::slice::from_ref(&id),
        )
        .await?;
    }
    let row = web::web_products(&client, project_id, Some(&app.id))
        .await?
        .into_iter()
        .find(|row| row.product.id == id)
        .ok_or_else(|| V2Error::internal("the new web product was not found"))?;
    drop(client);
    Ok(web_product_shape(&row))
}

/// `DURATIONS`: the Stripe recurring interval of a web product duration.
fn duration_interval(duration: &str) -> (&'static str, i64) {
    match duration {
        "P1W" => ("week", 1),
        "P3M" => ("month", 3),
        "P6M" => ("month", 6),
        "P1Y" => ("year", 1),
        _ => ("month", 1),
    }
}

/// `durationOf`: the ISO 8601 duration of a Stripe recurring interval.
fn duration_of(interval: &str, count: Option<i64>) -> String {
    let count = count.unwrap_or(1);
    match interval {
        "day" => format!("P{count}D"),
        "week" => format!("P{count}W"),
        "month" => format!("P{count}M"),
        _ => format!("P{count}Y"),
    }
}

/// The web product route's answer to a Stripe failure.
fn stripe_product_error(
    failure: crate::stripe_client::StripeFailure,
    connected: bool,
    linking: bool,
) -> V2Error {
    use fr_stores::stripe::StripeErrorKind;
    let store_error = |message: String, param: Option<&str>, retryable: bool| V2Error {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        kind: "store_error",
        message,
        param: param.map(str::to_owned),
        retryable,
    };
    let crate::stripe_client::StripeFailure::Api(error) = failure else {
        let sync = crate::stripe_writes::StripeSyncError::of(failure);
        return store_error(sync.message, Some("app_id"), false);
    };
    match error.kind {
        StripeErrorKind::Credentials if connected => store_error(
            format!(
                "Stripe refused the request on the connected account. Stripe said: {}",
                error.message
            ),
            Some("app_id"),
            false,
        ),
        StripeErrorKind::Credentials => store_error(
            format!(
                "Stripe refused the request. The restricted key needs write access to Products \
                 and Prices. Stripe said: {}",
                error.message
            ),
            Some("app_id"),
            false,
        ),
        StripeErrorKind::Transient => store_error(
            format!("Stripe is unavailable: {}", error.message),
            None,
            true,
        ),
        _ => store_error(
            format!("Stripe: {}", error.message),
            Some(if linking { "stripe_price_id" } else { "price" }),
            false,
        ),
    }
}

/// One validated `WebProductIn` body.
#[derive(Debug)]
pub(crate) struct WebProductInput {
    pub(crate) display_name: String,
    pub(crate) product_type: String,
    pub(crate) price: Option<(f64, String)>,
    pub(crate) duration: Option<String>,
    pub(crate) trial_days: Option<i64>,
    pub(crate) entitlement_ids: Option<Vec<String>>,
    pub(crate) stripe_price_id: Option<String>,
}

const WEB_PRODUCT_KEYS: [&str; 7] = [
    "display_name",
    "type",
    "price",
    "duration",
    "trial_days",
    "entitlement_ids",
    "stripe_price_id",
];

static PRICE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^price_[A-Za-z0-9_]+$").unwrap());
static CURRENCY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z]{3}$").unwrap());

/// `body(c, WebProductIn)`.
pub(crate) fn parse_web_product(body: &Value) -> Result<WebProductInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let display_name = trim_bounds(
        &required_string(object, "display_name", "")?,
        Some(1),
        Some(120),
        "display_name",
    )?;
    let product_type = enum_member(
        object,
        "type",
        "",
        &["subscription", "consumable", "non_consumable"],
    )?
    .unwrap_or_else(|| "subscription".to_owned());
    let mut price = None;
    if let Some(value) = member(object, "price") {
        let Value::Object(price_object) = value else {
            return Err(type_error(value, "object", "price"));
        };
        let amount = positive_number(price_object, "amount", "price", 1_000_000.0)?
            .ok_or_else(|| required_error("price.amount"))?;
        let currency = required_string(price_object, "currency", "price")?;
        if !CURRENCY.is_match(&currency) {
            return Err(zod_issue("price.currency", "Invalid"));
        }
        price = Some((amount, currency));
    }
    let duration = enum_member(object, "duration", "", &["P1W", "P1M", "P3M", "P6M", "P1Y"])?;
    let trial_days = match member(object, "trial_days") {
        None => None,
        Some(Value::Null) => None,
        Some(_) => integer_between(object, "trial_days", "", Some(1), Some(730))?,
    };
    let mut entitlement_ids = None;
    if let Some(value) = member(object, "entitlement_ids") {
        let Value::Array(items) = value else {
            return Err(type_error(value, "array", "entitlement_ids"));
        };
        if items.len() > 20 {
            return Err(zod_issue(
                "entitlement_ids",
                "Array must contain at most 20 element(s)",
            ));
        }
        let mut ids = Vec::with_capacity(items.len());
        for (at, item) in items.iter().enumerate() {
            let Value::String(text) = item else {
                return Err(type_error(item, "string", &index("entitlement_ids", at)));
            };
            if text.is_empty() {
                return Err(zod_issue(
                    &index("entitlement_ids", at),
                    "String must contain at least 1 character(s)",
                ));
            }
            ids.push(text.clone());
        }
        entitlement_ids = Some(ids);
    }
    let mut stripe_price_id = None;
    if let Some(value) = string_member(object, "stripe_price_id", "")? {
        if !PRICE_ID.is_match(&value) {
            return Err(zod_issue("stripe_price_id", "Invalid"));
        }
        stripe_price_id = Some(value);
    }
    check_unknown(object, &WEB_PRODUCT_KEYS, "")?;
    Ok(WebProductInput {
        display_name,
        product_type,
        price,
        duration,
        trial_days,
        entitlement_ids,
        stripe_price_id,
    })
}

// ---- Purchase links --------------------------------------------------------------------------

/// One validated `LinkIn` body; `None` is an absent member (PATCH), `Some(None)` an explicit null.
#[derive(Debug, Default)]
pub(crate) struct LinkInput {
    name: Option<String>,
    offering_id: Option<String>,
    slug: Option<String>,
    app_id: Option<Option<String>>,
    discount_id: Option<Option<String>>,
    expires_at: Option<Option<i64>>,
    enabled: Option<bool>,
}

const LINK_KEYS: [&str; 7] = [
    "name",
    "offering_id",
    "slug",
    "app_id",
    "discount_id",
    "expires_at",
    "enabled",
];

/// `slugIn` on one value: trimmed, lower-cased, the slug pattern, not reserved.
pub(crate) fn parse_slug_value(text: &str, key: &str) -> Result<String, V2Error> {
    let slug = text.trim().to_lowercase();
    if !SLUG.is_match(&slug) {
        return Err(zod_issue(
            key,
            "must be 3-40 lower-case letters, digits or -, starting and ending with a letter or digit",
        ));
    }
    if RESERVED_SLUGS.contains(&slug.as_str()) {
        return Err(zod_issue(key, "is reserved"));
    }
    Ok(slug)
}

/// `slugIn` as an optional member.
fn parse_slug(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<String>, V2Error> {
    let Some(text) = string_member(object, key, path)? else {
        return Ok(None);
    };
    Ok(Some(parse_slug_value(&text, &child(path, key))?))
}

/// `body(c, LinkIn)` for create and `LinkIn.partial()` for PATCH.
pub(crate) fn parse_link(body: &Value, partial: bool) -> Result<LinkInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let mut input = LinkInput::default();
    if partial {
        input.name = match member(object, "name") {
            Some(_) => Some(trim_bounds(
                &required_string(object, "name", "")?,
                Some(1),
                Some(120),
                "name",
            )?),
            None => None,
        };
        input.offering_id = string_member(object, "offering_id", "")?;
        if let Some(id) = &input.offering_id
            && id.is_empty()
        {
            return Err(zod_issue(
                "offering_id",
                "String must contain at least 1 character(s)",
            ));
        }
    } else {
        input.name = Some(trim_bounds(
            &required_string(object, "name", "")?,
            Some(1),
            Some(120),
            "name",
        )?);
        let offering = required_string(object, "offering_id", "")?;
        if offering.is_empty() {
            return Err(zod_issue(
                "offering_id",
                "String must contain at least 1 character(s)",
            ));
        }
        input.offering_id = Some(offering);
    }
    input.slug = parse_slug(object, "slug", "")?;
    input.app_id = nullable_nonempty_string(object, "app_id")?;
    input.discount_id = nullable_nonempty_string(object, "discount_id")?;
    input.expires_at = match member(object, "expires_at") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(
            positive_integer_member(object, "expires_at", "")?.expect("present"),
        )),
    };
    if member(object, "enabled").is_some() {
        input.enabled =
            Some(boolean_member(object, "enabled")?.ok_or_else(|| required_error("enabled"))?);
    }
    check_unknown(object, &LINK_KEYS, "")?;
    Ok(input)
}

/// `z.string().min(1).nullable().optional()`: `None` absent, `Some(None)` null.
pub(crate) fn nullable_nonempty_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = nullable_string_member(object, key, "")? else {
        return Ok(None);
    };
    match value {
        None => Ok(Some(None)),
        Some(text) if text.is_empty() => Err(zod_issue(
            key,
            "String must contain at least 1 character(s)",
        )),
        Some(text) => Ok(Some(Some(text))),
    }
}

/// `checkRefs`.
pub(crate) async fn check_link_refs(
    client: &fr_db::Client,
    project_id: &str,
    offering_id: Option<&str>,
    discount_id: Option<&str>,
) -> Result<(), V2Error> {
    if let Some(offering_id) = offering_id
        && fr_db::catalog_v2::offering(client, project_id, offering_id)
            .await?
            .is_none()
    {
        return Err(V2Error::param(
            "offering_id does not match an offering of this project.",
            "offering_id",
        ));
    }
    if let Some(discount_id) = discount_id
        && web::discount(client, project_id, discount_id)
            .await?
            .is_none()
    {
        return Err(V2Error::param(
            "discount_id does not match a discount of this project.",
            "discount_id",
        ));
    }
    Ok(())
}

/// `linkShapes`: the offerings and checkout counts read once, then every link.
struct LinkContext {
    offerings: Vec<OfferingCatalogRow>,
    stats: Vec<web::CheckoutStat>,
    pay_base: String,
    domain: WebDomainRow,
    now: DateTime<Utc>,
}

impl LinkContext {
    fn shape(&self, link: &PurchaseLinkRow) -> Value {
        let offering = self
            .offerings
            .iter()
            .find(|offering| offering.id == link.offering_id);
        let counts = self.stats.iter().filter(|stat| stat.source_id == link.id);
        let checkouts: i64 = counts.clone().map(|stat| stat.n).sum();
        let purchases: i64 = counts
            .filter(|stat| stat.status == "completed")
            .map(|stat| stat.n)
            .sum();
        let status = if link.disabled_at.is_some() {
            "disabled"
        } else if link.expires_at.is_some_and(|expires| expires <= self.now) {
            "expired"
        } else {
            "active"
        };
        json!({
            "object": "purchase_link",
            "id": link.id,
            "name": link.name,
            "slug": link.slug,
            "app_id": link.app_id,
            "offering_id": link.offering_id,
            "offering_lookup_key": offering.map(|offering| offering.lookup_key.clone()),
            "offering_display_name": offering.map(|offering| offering.display_name.clone()),
            "discount_id": link.discount_id,
            "expires_at": ms(link.expires_at),
            "disabled_at": ms(link.disabled_at),
            "status": status,
            "url": page_url(&self.pay_base, &self.domain, &link.slug),
            "checkouts": checkouts,
            "purchases": purchases,
            "created_at": link.created_at.timestamp_millis(),
        })
    }
}

async fn link_context(
    client: &fr_db::Client,
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    links: &[PurchaseLinkRow],
) -> Result<LinkContext, V2Error> {
    let pay_base = pay_base_of(state.pay_url(), &request_origin(headers, uri));
    let now = request_now(state);
    let domain = domain_of(client, project_id, now).await?;
    let offerings = fr_db::catalog_v2::offerings(client, project_id).await?;
    let ids: Vec<String> = links.iter().map(|link| link.id.clone()).collect();
    let stats = web::checkout_stats(client, "purchase_link", &ids).await?;
    Ok(LinkContext {
        offerings,
        stats,
        pay_base,
        domain,
        now,
    })
}

async fn purchase_links_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match purchase_links_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn purchase_links_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let rows = web::purchase_links(&client, project_id).await?;
    let context = link_context(&client, state, project_id, headers, uri, &rows).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| context.shape(row),
    )?;
    drop(client);
    Ok(body)
}

async fn purchase_link_get(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match purchase_link_get_answer(&state, &project_id, &link_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn purchase_link_get_answer(
    state: &AppState,
    project_id: &str,
    link_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let link = web::purchase_link(&client, project_id, link_id)
        .await?
        .ok_or_else(|| v2::not_found("Purchase link"))?;
    let context = link_context(
        &client,
        state,
        project_id,
        headers,
        uri,
        std::slice::from_ref(&link),
    )
    .await?;
    drop(client);
    Ok(context.shape(&link))
}

async fn purchase_link_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match purchase_link_create_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn purchase_link_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let input = parse_link(&read_json(body)?, false)?;
    let offering_id = input.offering_id.clone().expect("required");
    check_link_refs(
        &client,
        project_id,
        Some(&offering_id),
        input
            .discount_id
            .as_ref()
            .and_then(|value| value.as_deref()),
    )
    .await?;
    let app = default_stripe_app(
        &client,
        project_id,
        input.app_id.as_ref().and_then(|value| value.as_deref()),
    )
    .await?;
    let Some(app) = app else {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "unprocessable_entity_error",
            message: "Purchase links need a Stripe app. Connect Stripe on the Web page first."
                .to_owned(),
            param: None,
            retryable: false,
        });
    };
    let name = input.name.clone().expect("required");
    let slug = match input.slug.clone() {
        Some(slug) => slug,
        None => unique_slug(&client, project_id, &name).await?,
    };
    if !slug_free(&client, project_id, &slug, None, None).await? {
        return Err(conflict_slug());
    }
    let now = request_now(state);
    let id = format!("plink_{}", random_suffix(12)?);
    let link = web::insert_purchase_link(
        &client,
        &NewPurchaseLink {
            id: &id,
            project_id,
            app_id: &app.id,
            offering_id: &offering_id,
            name: &name,
            slug: &slug,
            discount_id: input
                .discount_id
                .as_ref()
                .and_then(|value| value.as_deref()),
            expires_at: input.expires_at.flatten().and_then(from_millis),
            disabled_at: (input.enabled == Some(false)).then_some(now),
            created_at: now,
        },
    )
    .await?;
    let context = link_context(
        &client,
        state,
        project_id,
        headers,
        uri,
        std::slice::from_ref(&link),
    )
    .await?;
    drop(client);
    Ok(context.shape(&link))
}

pub(crate) fn conflict_slug() -> V2Error {
    V2Error {
        status: StatusCode::CONFLICT,
        kind: "resource_already_exists",
        message: "Another purchase link or funnel already uses this slug.".to_owned(),
        param: Some("slug".to_owned()),
        retryable: false,
    }
}

fn from_millis(value: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(value)
}

async fn purchase_link_patch(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match purchase_link_patch_answer(&state, &project_id, &link_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn purchase_link_patch_answer(
    state: &AppState,
    project_id: &str,
    link_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let link = web::purchase_link(&client, project_id, link_id)
        .await?
        .ok_or_else(|| v2::not_found("Purchase link"))?;
    let input = parse_link(&read_json(body)?, true)?;
    check_link_refs(
        &client,
        project_id,
        input.offering_id.as_deref(),
        input
            .discount_id
            .as_ref()
            .and_then(|value| value.as_deref()),
    )
    .await?;
    if let Some(slug) = &input.slug
        && slug != &link.slug
        && !slug_free(&client, project_id, slug, Some(&link.id), None).await?
    {
        return Err(conflict_slug());
    }
    let app = match &input.app_id {
        Some(app_id) => default_stripe_app(&client, project_id, app_id.as_deref()).await?,
        None => None,
    };
    let now = request_now(state);
    let merged = NewPurchaseLink {
        id: &link.id,
        project_id,
        app_id: app
            .as_ref()
            .map(|app| app.id.as_str())
            .unwrap_or(&link.app_id),
        offering_id: input.offering_id.as_deref().unwrap_or(&link.offering_id),
        name: input.name.as_deref().unwrap_or(&link.name),
        slug: input.slug.as_deref().unwrap_or(&link.slug),
        discount_id: match &input.discount_id {
            Some(value) => value.as_deref(),
            None => link.discount_id.as_deref(),
        },
        expires_at: match input.expires_at {
            Some(value) => value.and_then(from_millis),
            None => link.expires_at,
        },
        disabled_at: match input.enabled {
            Some(true) => None,
            Some(false) => link.disabled_at.or(Some(now)),
            None => link.disabled_at,
        },
        created_at: link.created_at,
    };
    let row = web::update_purchase_link(&client, &link.id, &merged).await?;
    let context = link_context(
        &client,
        state,
        project_id,
        headers,
        uri,
        std::slice::from_ref(&row),
    )
    .await?;
    drop(client);
    Ok(context.shape(&row))
}

async fn purchase_link_delete(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match purchase_link_delete_answer(&state, &project_id, &link_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn purchase_link_delete_answer(
    state: &AppState,
    project_id: &str,
    link_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let link = web::purchase_link(&client, project_id, link_id)
        .await?
        .ok_or_else(|| v2::not_found("Purchase link"))?;
    web::delete_purchase_link(&client, &link.id).await?;
    let now = request_now(state);
    drop(client);
    Ok(json!({
        "object": "purchase_link",
        "id": link.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

// ---- Web domain read -------------------------------------------------------------------------

async fn web_domain_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match web_domain_get_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn web_domain_get_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let domain = domain_of(&client, project_id, request_now(state)).await?;
    let pay_base = pay_base_of(state.pay_url(), &request_origin(headers, uri));
    drop(client);
    Ok(domain_shape(state, &pay_base, &domain))
}

// ---- Web config routes -----------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn issue(error: V2Error) -> (String, Option<String>) {
        (error.message, error.param)
    }

    fn config_issue(value: Value) -> (String, Option<String>) {
        issue(parse_web_config(&value).expect_err("invalid body"))
    }

    #[test]
    fn web_config_body_matches_zod() {
        assert_eq!(
            config_issue(json!([])),
            ("Expected object, received array".to_owned(), None)
        );
        assert_eq!(
            config_issue(json!({"app_name": "  "})),
            (
                "app_name: String must contain at least 1 character(s)".to_owned(),
                Some("app_name".to_owned())
            )
        );
        assert_eq!(
            config_issue(json!({"app_name": 5})).0,
            "app_name: Expected string, received number"
        );
        assert_eq!(
            config_issue(json!({"app_name": "a\u{1}b"})).0,
            "app_name: must be one line of text"
        );
        assert_eq!(
            config_issue(json!({"logo_url": "http://x.com"})).0,
            "logo_url: must be an https URL"
        );
        assert_eq!(
            config_issue(json!({"logo_url": 5})).0,
            "logo_url: Expected string, received number"
        );
        assert!(parse_web_config(&json!({"logo_url": null})).is_ok());
        let long = format!("https://x.com/{}", "a".repeat(2050));
        assert_eq!(
            config_issue(json!({ "logo_url": long })).0,
            "logo_url: String must contain at most 2048 character(s)"
        );
        assert_eq!(
            config_issue(json!({"theme": "x"})).0,
            "theme: Expected object, received string"
        );
        assert_eq!(
            config_issue(json!({"theme": []})).0,
            "theme: Expected object, received array"
        );
        let theme = json!({"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF"});
        let mut radius = theme.clone();
        radius["corner_radius"] = json!(25);
        assert_eq!(
            config_issue(json!({ "theme": radius })).0,
            "theme.corner_radius: Number must be less than or equal to 24"
        );
        let mut radius = theme.clone();
        radius["corner_radius"] = json!(1.5);
        assert_eq!(
            config_issue(json!({ "theme": radius })).0,
            "theme.corner_radius: Expected integer, received float"
        );
        let mut colour = theme.clone();
        colour["background"] = json!("white");
        colour["corner_radius"] = json!(1);
        assert_eq!(
            config_issue(json!({ "theme": colour })).0,
            "theme.background: must be a colour like #0A0A0A"
        );
        assert_eq!(
            config_issue(json!({"support_email": "nope"})).0,
            "support_email: Invalid email"
        );
        assert_eq!(
            config_issue(json!({"success_mode": "nope"})).0,
            "success_mode: Invalid enum value. Expected 'show_redemption' | 'redirect', received 'nope'"
        );
        assert_eq!(
            config_issue(json!({"success_redirect_url": "ftp://x"})).0,
            "success_redirect_url: must be an https URL"
        );
        assert_eq!(
            config_issue(json!({"success_title": "   "})).0,
            "success_title: String must contain at least 1 character(s)"
        );
        assert_eq!(
            config_issue(json!({"success_body": "x".repeat(601)})).0,
            "success_body: String must contain at most 600 character(s)"
        );
        assert_eq!(
            config_issue(json!({"app_scheme": "https"})).0,
            "app_scheme: must be your app's own scheme, not a browser scheme such as https or javascript"
        );
        assert_eq!(
            config_issue(json!({"app_scheme": "myapp!"})).0,
            "app_scheme: must be a URL scheme such as myapp (lower case letters, digits, + . -)"
        );
        assert!(parse_web_config(&json!({"app_scheme": "myapp"})).is_ok());
        assert_eq!(
            config_issue(json!({"redemption_link_hours": 0})).0,
            "redemption_link_hours: Number must be greater than or equal to 1"
        );
        assert_eq!(
            config_issue(json!({"redemption_link_hours": 721})).0,
            "redemption_link_hours: Number must be less than or equal to 720"
        );
        assert_eq!(
            config_issue(json!({"redemption_link_hours": 1.5})).0,
            "redemption_link_hours: Expected integer, received float"
        );
        assert_eq!(
            config_issue(json!({"nope": 1})),
            ("Unrecognized key(s) in object: 'nope'".to_owned(), None)
        );
        assert_eq!(
            config_issue(json!({"logo_url": "https://x.com/a", "nope": 1})).0,
            "Unrecognized key(s) in object: 'nope'"
        );
        assert_eq!(
            config_issue(json!({"logo_url": 5, "nope": 1})).0,
            "logo_url: Expected string, received number"
        );
    }

    #[test]
    fn web_config_merge_requires_a_redirect_url() {
        let input = parse_web_config(&json!({"success_mode": "redirect"})).unwrap();
        let merged = merge_web_config(default_config(), &input).expect_err("no redirect url");
        assert_eq!(
            merged.message,
            "success_redirect_url is required when success_mode is redirect."
        );
        assert_eq!(merged.param.as_deref(), Some("success_redirect_url"));
        let input = parse_web_config(&json!({
            "success_mode": "redirect", "success_redirect_url": "https://x.com/done"
        }))
        .unwrap();
        let merged = merge_web_config(default_config(), &input).unwrap();
        assert_eq!(merged["success_mode"], json!("redirect"));
        assert_eq!(merged["success_redirect_url"], json!("https://x.com/done"));
        // An empty string is falsy in JavaScript, so it does not satisfy the check.
        let mut config = default_config();
        config.insert("success_mode".to_owned(), json!("redirect"));
        config.insert("success_redirect_url".to_owned(), json!(""));
        let merged = merge_web_config(config, &WebConfigInput::default()).expect_err("empty url");
        assert_eq!(merged.param.as_deref(), Some("success_redirect_url"));
    }

    fn default_config() -> Map<String, Value> {
        let app = AppCatalogRow {
            id: "app_stripe".to_owned(),
            project_id: "proj_web".to_owned(),
            name: "Web".to_owned(),
            app_type: "stripe".to_owned(),
            bundle_id: None,
            public_key: "strp_1".to_owned(),
            credentials: json!({}),
            secrets: None,
            secret_hints: json!({}),
            created_at: DateTime::from_timestamp_millis(0).unwrap(),
        };
        let mut config = Map::new();
        config.insert("app_name".to_owned(), json!(app.name));
        config.insert("theme".to_owned(), Value::Object(default_theme()));
        config.insert("success_mode".to_owned(), json!("show_redemption"));
        config.insert(
            "app_scheme".to_owned(),
            json!(default_scheme(&app.project_id)),
        );
        config.insert("redemption_link_hours".to_owned(), json!(24));
        config
    }

    fn link_issue(value: Value, partial: bool) -> (String, Option<String>) {
        issue(parse_link(&value, partial).expect_err("invalid body"))
    }

    #[test]
    fn link_body_and_partial_patch_match_zod() {
        assert_eq!(
            link_issue(json!([]), false).0,
            "Expected object, received array"
        );
        assert_eq!(link_issue(json!({}), false).0, "name: Required");
        assert_eq!(
            link_issue(json!({"name": "x"}), false).0,
            "offering_id: Required"
        );
        assert_eq!(
            link_issue(json!({"name": "x", "offering_id": ""}), false).0,
            "offering_id: String must contain at least 1 character(s)"
        );
        assert_eq!(
            link_issue(
                json!({"name": "x", "offering_id": "o", "slug": "ab"}),
                false
            )
            .0,
            "slug: must be 3-40 lower-case letters, digits or -, starting and ending with a letter or digit"
        );
        assert_eq!(
            link_issue(
                json!({"name": "x", "offering_id": "o", "slug": "pay"}),
                false
            )
            .0,
            "slug: is reserved"
        );
        let parsed = parse_link(
            &json!({"name": "x", "offering_id": "o", "slug": " ABC "}),
            false,
        )
        .unwrap();
        assert_eq!(parsed.slug.as_deref(), Some("abc"));
        assert!(
            parse_link(
                &json!({"name": "x", "offering_id": "o", "app_id": null}),
                false
            )
            .is_ok()
        );
        assert_eq!(
            link_issue(
                json!({"name": "x", "offering_id": "o", "app_id": ""}),
                false
            )
            .0,
            "app_id: String must contain at least 1 character(s)"
        );
        assert_eq!(
            link_issue(
                json!({"name": "x", "offering_id": "o", "expires_at": 0}),
                false
            )
            .0,
            "expires_at: Number must be greater than 0"
        );
        assert!(
            parse_link(
                &json!({"name": "x", "offering_id": "o", "expires_at": null}),
                false
            )
            .is_ok()
        );
        assert_eq!(
            link_issue(
                json!({"name": "x", "offering_id": "o", "enabled": "yes"}),
                false
            )
            .0,
            "enabled: Expected boolean, received string"
        );
        assert_eq!(
            link_issue(json!({"name": "x", "offering_id": "o", "nope": 1}), false).0,
            "Unrecognized key(s) in object: 'nope'"
        );
        assert!(parse_link(&json!({}), true).is_ok());
        assert_eq!(
            link_issue(json!({"name": null}), true).0,
            "name: Expected string, received null"
        );
        assert_eq!(
            link_issue(json!({"offering_id": null}), true).0,
            "offering_id: Expected string, received null"
        );
        assert_eq!(
            link_issue(json!({"slug": "ab"}), true).0,
            "slug: must be 3-40 lower-case letters, digits or -, starting and ending with a letter or digit"
        );
        assert_eq!(
            link_issue(json!({"enabled": null}), true).0,
            "enabled: Expected boolean, received null"
        );
    }

    #[test]
    fn web_product_body_matches_zod() {
        let product_issue =
            |value: Value| issue(parse_web_product(&value).expect_err("invalid body"));
        assert_eq!(product_issue(json!({})).0, "display_name: Required");
        assert!(parse_web_product(&json!({"display_name": "x"})).is_ok());
        assert_eq!(
            product_issue(json!({"display_name": "x", "type": "nope"})).0,
            "type: Invalid enum value. Expected 'subscription' | 'consumable' | 'non_consumable', received 'nope'"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "price": {}})).0,
            "price.amount: Required"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "price": {"amount": 0, "currency": "usd"}}))
                .0,
            "price.amount: Number must be greater than 0"
        );
        assert!(
            parse_web_product(
                &json!({"display_name": "x", "price": {"amount": 5, "currency": "usd"}})
            )
            .is_ok()
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "price": {"amount": 5, "currency": "US"}})).0,
            "price.currency: Invalid"
        );
        assert_eq!(
            product_issue(
                json!({"display_name": "x", "price": {"amount": 5_000_000, "currency": "USD"}})
            )
            .0,
            "price.amount: Number must be less than or equal to 1000000"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "duration": "P2M"})).0,
            "duration: Invalid enum value. Expected 'P1W' | 'P1M' | 'P3M' | 'P6M' | 'P1Y', received 'P2M'"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "trial_days": 0})).0,
            "trial_days: Number must be greater than or equal to 1"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "trial_days": 731})).0,
            "trial_days: Number must be less than or equal to 730"
        );
        assert!(parse_web_product(&json!({"display_name": "x", "trial_days": null})).is_ok());
        assert!(parse_web_product(&json!({"display_name": "x", "entitlement_ids": []})).is_ok());
        assert_eq!(
            product_issue(json!({"display_name": "x", "entitlement_ids": [""]})).0,
            "entitlement_ids.0: String must contain at least 1 character(s)"
        );
        let many: Vec<Value> = (0..21).map(|_| json!("e")).collect();
        assert_eq!(
            product_issue(json!({"display_name": "x", "entitlement_ids": many})).0,
            "entitlement_ids: Array must contain at most 20 element(s)"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "stripe_price_id": "price-"})).0,
            "stripe_price_id: Invalid"
        );
        assert_eq!(
            product_issue(json!({"display_name": "x", "nope": 1})).0,
            "Unrecognized key(s) in object: 'nope'"
        );
    }

    #[test]
    fn slugs_and_base_urls_follow_the_typescript() {
        assert_eq!(slugify("My App!"), "my-app");
        assert_eq!(slugify("Café Menu"), "cafe-menu");
        assert_eq!(slugify("--"), "");
        assert_eq!(default_slug_base("Pay"), "pay-app");
        assert_eq!(default_slug_base("API"), "api-app");
        assert_eq!(default_slug_base("ab"), "ab-app");
        assert_eq!(default_slug_base("Growth"), "growth");
        assert_eq!(
            pay_base_of(None, "http://localhost:5299"),
            "http://localhost:5299/pay"
        );
        assert_eq!(
            pay_base_of(Some("https://pay.example.com///"), ""),
            "https://pay.example.com"
        );
        assert_eq!(default_scheme("proj_web"), default_scheme("proj_web"));
        assert!(default_scheme("proj_web").starts_with("fr-"));
        assert_eq!(default_scheme("proj_web").len(), 13);
        assert_eq!(
            cname_target(None, "https://pay.example.com/x"),
            "pay.example.com"
        );
        assert_eq!(
            cname_target(Some(" CNAME.Example.COM. "), "https://pay.example.com"),
            "cname.example.com"
        );
        assert_eq!(cname_target(None, "not a url"), "localhost");
        assert_eq!(txt_name("pay.app.com"), "_fullrevenue.pay.app.com");
        assert_eq!(txt_value("tok"), "fullrevenue-verify=tok");
    }

    #[test]
    fn provider_hints_read_sealed_and_legacy_secrets() {
        let app = |credentials: Value, hints: Value| AppCatalogRow {
            id: "app_stripe".to_owned(),
            project_id: "proj_web".to_owned(),
            name: "Web".to_owned(),
            app_type: "stripe".to_owned(),
            bundle_id: None,
            public_key: "strp_1".to_owned(),
            credentials,
            secrets: None,
            secret_hints: hints,
            created_at: DateTime::from_timestamp_millis(0).unwrap(),
        };
        let plain = app(
            json!({"stripe_secret_key": "rk_test_abcdefgh1234"}),
            json!({}),
        );
        assert_eq!(
            stripe_key_hint(&plain),
            json!({"configured": true, "mode": "test", "kind": "restricted", "last4": "1234"})
        );
        assert_eq!(stripe_mode_of(&plain), json!("test"));
        assert_eq!(
            secret_hint_of(&plain, "stripe_secret_key").as_deref(),
            Some("rk_test_…1234")
        );
        let sealed = app(
            json!({}),
            json!({"stripe_secret_key": "sk_live_…wxyz", "stripe_connect_account_id": "acct_…4321"}),
        );
        assert_eq!(
            stripe_key_hint(&sealed),
            json!({"configured": true, "mode": "live", "kind": "secret", "last4": "wxyz"})
        );
        assert!(stripe_connected(&sealed));
        assert_eq!(stripe_mode_of(&sealed), json!("live"));
        let connected = app(
            json!({"stripe_connect_mode": "test"}),
            json!({"stripe_connect_account_id": "acct_…4321"}),
        );
        assert_eq!(stripe_mode_of(&connected), json!("test"));
        let none = app(json!({}), json!({}));
        assert_eq!(
            stripe_key_hint(&none),
            json!({"configured": false, "mode": null, "kind": null, "last4": null})
        );
        assert_eq!(stripe_mode_of(&none), Value::Null);
        assert!(!stripe_reachable(&none));
    }
}
