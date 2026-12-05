//! Web discounts: RevenueCat's v2 `discount` operations and the `web_discounts` extension the
//! dashboard's Web discounts page reads.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/discounts.ts` (`Amount`, `Base`, `Create`, `Update`, `Codes`,
//!   `checkShape`, `amountsOf`, the ten routes and `web_discounts`);
//! - `apps/server/src/services/web/discounts.ts` (`discountShape`, `codeShape`, `codeKeyOf`,
//!   `monthsOf`, `discountLabel`);
//! - `packages/core/src/funnels/render.ts` (`formatMoney`, `majorToMinor`, `minorToMajor`).
//!
//! Stripe calls (`syncCoupons`, `syncCodes`, `setCodesActive`, `deleteCoupons`,
//! [`crate::stripe_writes`]) run for every Stripe app of the project that has a key, in the
//! TypeScript's order: the row is written, then Stripe is synced; a create whose sync fails is
//! rolled back. A Stripe failure is 422 `store_error` ("Stripe: …", retryable when Stripe was
//! unavailable). With no keyed app no network call is made and the row keeps `stripe: {}`.

use std::sync::LazyLock;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use regex::Regex;
use serde_json::{Map, Value, json};

use fr_db::web::{DiscountCodeRow, DiscountRow, DiscountWrite};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, paginate, read_json, request_now, utf16_len, zod_issue,
};
use crate::web::{
    member, positive_integer_member, required_error, string_member, trim_bounds, type_error,
};

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/discounts",
            get(discounts_list).post(discount_create),
        )
        .route(
            "/v2/projects/{project_id}/discounts/{discount_id}",
            get(discount_get)
                .patch(discount_patch)
                .delete(discount_delete),
        )
        .route(
            "/v2/projects/{project_id}/discounts/{discount_id}/actions/enable",
            post(discount_enable),
        )
        .route(
            "/v2/projects/{project_id}/discounts/{discount_id}/actions/disable",
            post(discount_disable),
        )
        .route(
            "/v2/projects/{project_id}/discounts/{discount_id}/discount_codes",
            get(codes_list).post(codes_create),
        )
        .route(
            "/v2/projects/{project_id}/discounts/{discount_id}/discount_codes/{discount_code}",
            axum::routing::delete(code_delete),
        )
        .route(
            "/v2/projects/{project_id}/web_discounts",
            get(web_discounts),
        )
}

// ---- Shapes ----------------------------------------------------------------------------------

fn ms(value: Option<chrono::DateTime<chrono::Utc>>) -> Value {
    match value {
        Some(value) => json!(value.timestamp_millis()),
        None => Value::Null,
    }
}

/// `discountShape`: RevenueCat's closed `Discount`, percentage or fixed amount.
pub(crate) fn discount_shape(discount: &DiscountRow) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("discount"));
    out.insert("id".to_owned(), json!(discount.id));
    out.insert("identifier".to_owned(), json!(discount.identifier));
    out.insert(
        "customer_facing_name".to_owned(),
        json!(discount.customer_facing_name),
    );
    out.insert("duration_mode".to_owned(), json!(discount.duration_mode));
    out.insert("eligibility".to_owned(), json!(discount.eligibility));
    out.insert("time_window".to_owned(), json!(discount.time_window));
    out.insert("disabled_at".to_owned(), ms(discount.disabled_at));
    if discount.discount_type == "percentage" {
        out.insert("type".to_owned(), json!("percentage"));
        out.insert(
            "percentage".to_owned(),
            json!(discount.percentage.unwrap_or(0)),
        );
    } else {
        out.insert("type".to_owned(), json!("fixed_amount"));
        out.insert(
            "fixed_amount".to_owned(),
            discount.fixed_amounts.clone().unwrap_or_else(|| json!({})),
        );
    }
    out.insert(
        "created_at".to_owned(),
        json!(discount.created_at.timestamp_millis()),
    );
    out.insert(
        "updated_at".to_owned(),
        json!(discount.updated_at.timestamp_millis()),
    );
    Value::Object(out)
}

/// `codeShape`.
pub(crate) fn code_shape(code: &DiscountCodeRow) -> Value {
    json!({
        "object": "discount_code",
        "code": code.code,
        "created_at": code.created_at.timestamp_millis(),
    })
}

/// `postgresKeyOrder`: jsonb stores object keys shortest first, then bytewise; JavaScript keeps
/// that order when it parses the column, so an entries list follows it.
fn jsonb_entries(object: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut entries: Vec<(&String, &Value)> = object.iter().collect();
    entries.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    entries
}

/// `Object.entries(d.stripe ?? {})`.
fn stripe_entries(value: &Value) -> Vec<Value> {
    match value {
        Value::Object(map) => jsonb_entries(map)
            .into_iter()
            .filter_map(|(app_id, entry)| {
                entry
                    .get("coupon")
                    .and_then(Value::as_str)
                    .map(|coupon| json!({"app_id": app_id, "coupon_id": coupon}))
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ---- Validation ------------------------------------------------------------------------------

/// `monthsOf`: whole months in `P3M`/`P1Y`/`P1Y6M`, 1 to 36.
pub(crate) fn months_of(window: Option<&str>) -> Option<i64> {
    static WINDOW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^P(?:(\d+)Y)?(?:(\d+)M)?$").unwrap());
    let window = window?;
    let captures = WINDOW.captures(window)?;
    let years = captures.get(1).map(|m| m.as_str());
    let months = captures.get(2).map(|m| m.as_str());
    if years.is_none() && months.is_none() {
        return None;
    }
    let n = years
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0)
        * 12
        + months
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
    (1..=36).contains(&n).then_some(n)
}

/// `codeKeyOf`.
pub(crate) fn code_key_of(code: &str) -> String {
    code.trim().to_uppercase()
}

/// One validated discount body (create and update share it; `identifier` is create-only).
#[derive(Debug, Default)]
pub(crate) struct DiscountInput {
    identifier: Option<String>,
    customer_facing_name: Option<String>,
    discount_type: Option<String>,
    percentage: Option<i64>,
    fixed_amounts: Option<Value>,
    duration_mode: Option<String>,
    eligibility: Option<String>,
    time_window: Option<String>,
    product_identifiers: Option<Vec<String>>,
    max_redemptions: Option<Option<i64>>,
    expires_at: Option<Option<i64>>,
}

static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]+$").unwrap());
static CURRENCY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z]{3}$").unwrap());

const TYPES: [&str; 2] = ["percentage", "fixed_amount"];
const DURATION_MODES: [&str; 3] = ["one_time", "time_window", "forever"];
const ELIGIBILITIES: [&str; 4] = [
    "everyone",
    "never_purchased",
    "never_subscribed",
    "never_subscribed_to_the_same_product",
];

/// `Create` (or `Update` when `identifier` is not allowed).
pub(crate) fn parse_discount(body: &Value, create: bool) -> Result<DiscountInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let mut input = DiscountInput::default();
    if create {
        let identifier = trim_bounds(
            &crate::web::required_string(object, "identifier", "")?,
            Some(1),
            Some(255),
            "identifier",
        )?;
        if !IDENTIFIER.is_match(&identifier) {
            return Err(zod_issue("identifier", "may use letters, digits, _ . -"));
        }
        input.identifier = Some(identifier);
        input.customer_facing_name = Some(trim_bounds(
            &crate::web::required_string(object, "customer_facing_name", "")?,
            Some(1),
            Some(255),
            "customer_facing_name",
        )?);
        input.discount_type = crate::web::enum_member(object, "type", "", &TYPES)?;
    } else {
        if member(object, "customer_facing_name").is_some() {
            input.customer_facing_name = Some(trim_bounds(
                &crate::web::required_string(object, "customer_facing_name", "")?,
                Some(1),
                Some(255),
                "customer_facing_name",
            )?);
        }
        input.discount_type = crate::web::enum_member(object, "type", "", &TYPES)?;
    }
    input.percentage = crate::web::integer_between(object, "percentage", "", Some(1), Some(100))?;
    input.fixed_amounts = fixed_amounts_member(object)?;
    input.duration_mode = crate::web::enum_member(object, "duration_mode", "", &DURATION_MODES)?;
    input.eligibility = crate::web::enum_member(object, "eligibility", "", &ELIGIBILITIES)?;
    if let Some(window) = string_member(object, "time_window", "")? {
        if utf16_len(&window) > 20 {
            return Err(zod_issue(
                "time_window",
                "String must contain at most 20 character(s)",
            ));
        }
        input.time_window = Some(window);
    }
    if let Some(value) = member(object, "product_identifiers") {
        let Value::Array(items) = value else {
            return Err(type_error(value, "array", "product_identifiers"));
        };
        if items.len() > 100 {
            return Err(zod_issue(
                "product_identifiers",
                "Array must contain at most 100 element(s)",
            ));
        }
        let mut ids = Vec::with_capacity(items.len());
        for (at, item) in items.iter().enumerate() {
            let Value::String(text) = item else {
                return Err(type_error(
                    item,
                    "string",
                    &format!("product_identifiers.{at}"),
                ));
            };
            if text.is_empty() {
                return Err(zod_issue(
                    &format!("product_identifiers.{at}"),
                    "String must contain at least 1 character(s)",
                ));
            }
            if utf16_len(text) > 255 {
                return Err(zod_issue(
                    &format!("product_identifiers.{at}"),
                    "String must contain at most 255 character(s)",
                ));
            }
            ids.push(text.clone());
        }
        input.product_identifiers = Some(ids);
    }
    input.max_redemptions = match member(object, "max_redemptions") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(
            crate::web::integer_between(object, "max_redemptions", "", Some(1), Some(10_000_000))?
                .expect("present"),
        )),
    };
    input.expires_at = match member(object, "expires_at") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(
            positive_integer_member(object, "expires_at", "")?.expect("present"),
        )),
    };
    // `Create`, `Update` and `Codes` are not strict: unknown members are stripped silently.
    Ok(input)
}

/// `z.record(Amount).optional()`: `{ USD: { currency, amount } }`.
fn fixed_amounts_member(object: &Map<String, Value>) -> Result<Option<Value>, V2Error> {
    let Some(value) = member(object, "fixed_amounts") else {
        return Ok(None);
    };
    let Value::Object(map) = value else {
        return Err(type_error(value, "object", "fixed_amounts"));
    };
    let mut out = Map::new();
    for (key, entry) in map {
        let at = format!("fixed_amounts.{key}");
        let Value::Object(amount) = entry else {
            return Err(type_error(entry, "object", &at));
        };
        let currency = crate::web::required_string(amount, "currency", &at)?;
        if !CURRENCY.is_match(&currency) {
            return Err(zod_issue(&format!("{at}.currency"), "Invalid"));
        }
        let value = crate::web::positive_number(amount, "amount", &at, 1_000_000.0)?
            .ok_or_else(|| required_error(&format!("{at}.amount")))?;
        out.insert(
            currency.to_uppercase(),
            json!({"currency": currency, "amount": value}),
        );
    }
    Ok(Some(Value::Object(out)))
}

/// `amountsOf`: keyed by the upper-cased currency, the key must be the currency code.
pub(crate) fn amounts_of(fixed: Option<&Value>) -> Result<Option<Map<String, Value>>, V2Error> {
    let Some(fixed) = fixed else {
        return Ok(None);
    };
    let Value::Object(map) = fixed else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (key, entry) in map {
        let currency = entry
            .get("currency")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if key.to_uppercase() != currency.to_uppercase() {
            return Err(zod_issue(
                &format!("fixed_amounts.{key}"),
                "the key must be the currency code.",
            ));
        }
        let amount = entry.get("amount").cloned().unwrap_or(Value::Null);
        out.insert(currency.to_uppercase(), amount);
    }
    Ok(Some(out))
}

/// `checkShape` on the merged result.
pub(crate) fn check_shape(
    discount_type: &str,
    percentage: Option<i64>,
    fixed_amounts: Option<&Map<String, Value>>,
    duration_mode: &str,
    time_window: Option<&str>,
) -> Result<(), V2Error> {
    if discount_type == "percentage" && percentage.is_none_or(|value| value == 0) {
        return Err(V2Error::param(
            "percentage is required for a percentage discount (1-100).",
            "percentage",
        ));
    }
    if discount_type == "fixed_amount" && fixed_amounts.is_none_or(Map::is_empty) {
        return Err(V2Error::param(
            "fixed_amounts is required for a fixed amount discount.",
            "fixed_amounts",
        ));
    }
    if duration_mode == "time_window" && months_of(time_window).is_none() {
        return Err(V2Error::param(
            "time_window must be whole months or years between 1 and 36 months (P3M, P1Y) for a \
             time_window discount.",
            "time_window",
        ));
    }
    Ok(())
}

/// The `Codes` body.
pub(crate) fn parse_codes(body: &Value) -> Result<Vec<String>, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let Some(value) = member(object, "codes") else {
        return Err(required_error("codes"));
    };
    let Value::Array(items) = value else {
        return Err(type_error(value, "array", "codes"));
    };
    if items.is_empty() {
        return Err(zod_issue(
            "codes",
            "Array must contain at least 1 element(s)",
        ));
    }
    if items.len() > 10_000 {
        return Err(zod_issue(
            "codes",
            "Array must contain at most 10000 element(s)",
        ));
    }
    let mut codes = Vec::with_capacity(items.len());
    for (at, item) in items.iter().enumerate() {
        let Value::String(text) = item else {
            return Err(type_error(item, "string", &format!("codes.{at}")));
        };
        let code = trim_bounds(text, Some(1), Some(255), &format!("codes.{at}"))?;
        if !CODE.is_match(&code) {
            return Err(zod_issue(
                &format!("codes.{at}"),
                "may use letters, digits, _ and -",
            ));
        }
        codes.push(code);
    }
    Ok(codes)
}

/// `codes` on its own is not strict, so unknown keys are stripped without an issue.
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());

// ---- Money labels ----------------------------------------------------------------------------

const ZERO_DECIMAL: [&str; 16] = [
    "bif", "clp", "djf", "gnf", "jpy", "kmf", "krw", "mga", "pyg", "rwf", "ugx", "vnd", "vuv",
    "xaf", "xof", "xpf",
];
const THREE_DECIMAL: [&str; 5] = ["bhd", "jod", "kwd", "omr", "tnd"];

/// `minorToMajor` (`funnels/render.ts`).
pub(crate) fn minor_to_major(minor: i64, currency: &str) -> f64 {
    if ZERO_DECIMAL.contains(&currency.to_lowercase().as_str()) {
        minor as f64
    } else {
        minor as f64 / 100.0
    }
}

/// `majorToMinor` (`funnels/render.ts`): zero-decimal currencies round, everything else ×100.
pub(crate) fn major_to_minor(major: f64, currency: &str) -> i64 {
    if ZERO_DECIMAL.contains(&currency.to_lowercase().as_str()) {
        major.round() as i64
    } else {
        (major * 100.0).round() as i64
    }
}

/// The symbol `Intl.NumberFormat("en-US", {style:"currency"})` puts in front, for the currencies a
/// web discount realistically uses; anything else falls back to its code and a no-break space.
fn currency_prefix(currency: &str) -> Option<&'static str> {
    match currency {
        "USD" => Some("$"),
        "EUR" => Some("€"),
        "GBP" => Some("£"),
        "JPY" => Some("¥"),
        "CAD" => Some("CA$"),
        "AUD" => Some("A$"),
        "BRL" => Some("R$"),
        "INR" => Some("₹"),
        "MXN" => Some("MX$"),
        "HKD" => Some("HK$"),
        "NZD" => Some("NZ$"),
        "ILS" => Some("₪"),
        "KRW" => Some("₩"),
        "VND" => Some("₫"),
        _ => None,
    }
}

/// `formatMoney`: `Intl.NumberFormat("en-US", { style: "currency" })`, or its catch branch
/// `<amount> <CODE>` for a code Intl refuses.
pub(crate) fn format_money(minor: i64, currency: &str) -> String {
    let upper = currency.to_uppercase();
    let valid = upper.len() == 3 && upper.chars().all(|c| c.is_ascii_alphabetic());
    if !valid {
        return format!("{} {}", minor_to_major(minor, currency), upper);
    }
    let lower = currency.to_lowercase();
    let decimals = if ZERO_DECIMAL.contains(&lower.as_str()) {
        0
    } else if THREE_DECIMAL.contains(&lower.as_str()) {
        3
    } else {
        2
    };
    let minor_scale: i64 = if decimals == 0 {
        1
    } else {
        10i64.pow(decimals as u32)
    };
    let absolute = minor.abs();
    let whole = absolute / minor_scale;
    let fraction = absolute % minor_scale;
    let grouped = group_thousands(whole);
    let body = if decimals == 0 {
        grouped
    } else {
        format!(
            "{grouped}.{fraction:0decimals$}",
            decimals = decimals as usize
        )
    };
    let signed = if minor < 0 { format!("-{body}") } else { body };
    match currency_prefix(&upper) {
        Some(prefix) => format!("{prefix}{signed}"),
        None => format!("{upper}\u{a0}{signed}"),
    }
}

fn group_thousands(value: i64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(character);
    }
    out
}

/// `discountLabel`.
pub(crate) fn discount_label(discount: &DiscountRow) -> String {
    let what = if discount.discount_type == "percentage" {
        format!("{}% off", discount.percentage.unwrap_or(0))
    } else {
        let amounts = discount
            .fixed_amounts
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let currency = jsonb_entries(&amounts)
            .first()
            .map(|(key, _)| (*key).clone())
            .unwrap_or_else(|| "USD".to_owned());
        let amount = amounts
            .get(&currency)
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        format!(
            "{} off",
            format_money(major_to_minor(amount, &currency), &currency)
        )
    };
    if discount.duration_mode == "forever" {
        return format!("{what}, every payment");
    }
    if discount.duration_mode == "time_window" {
        let n = months_of(discount.time_window.as_deref()).unwrap_or(0);
        return format!("{what} for {n} month{}", if n == 1 { "" } else { "s" });
    }
    format!("{what} your first payment")
}

// ---- Routes ----------------------------------------------------------------------------------

async fn find_discount(
    client: &fr_db::Client,
    project_id: &str,
    discount_id: &str,
) -> Result<DiscountRow, V2Error> {
    fr_db::web::discount(client, project_id, discount_id)
        .await?
        .ok_or_else(|| V2Error {
            status: StatusCode::NOT_FOUND,
            kind: "resource_missing",
            message: "Discount not found.".to_owned(),
            param: Some("discount_id".to_owned()),
            retryable: false,
        })
}

async fn discounts_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match discounts_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discounts_list_answer(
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
        "project_configuration:discounts:read",
    )
    .await?;
    let rows = fr_db::web::discounts(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        discount_shape,
    )?;
    drop(client);
    Ok(body)
}

async fn discount_get(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match discount_get_answer(&state, &project_id, &discount_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discount_get_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    drop(client);
    Ok(discount_shape(&discount))
}

async fn discount_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match discount_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discount_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let input = parse_discount(&read_json(body)?, true)?;
    let identifier = input.identifier.clone().expect("required");
    let customer_facing_name = input.customer_facing_name.clone().expect("required");
    let discount_type = input.discount_type.clone().expect("required");
    let duration_mode = input.duration_mode.clone().expect("required");
    let eligibility = input.eligibility.clone().expect("required");
    let fixed = amounts_of(input.fixed_amounts.as_ref())?;
    check_shape(
        &discount_type,
        input.percentage,
        fixed.as_ref(),
        &duration_mode,
        input.time_window.as_deref(),
    )?;
    if fr_db::web::discounts(&client, project_id)
        .await?
        .iter()
        .any(|row| row.identifier == identifier)
    {
        return Err(V2Error {
            status: StatusCode::CONFLICT,
            kind: "resource_already_exists",
            message: "A discount with this identifier already exists.".to_owned(),
            param: Some("identifier".to_owned()),
            retryable: false,
        });
    }
    let now = request_now(state);
    let id = format!("disc{}", crate::web::random_suffix(14)?);
    let fixed_value = fixed.map(Value::Object);
    let product_identifiers = input
        .product_identifiers
        .as_ref()
        .filter(|ids| !ids.is_empty())
        .map(|ids| Value::Array(ids.iter().map(|id| json!(id)).collect()));
    let time_window: Option<String> = if duration_mode == "time_window" {
        input.time_window.clone()
    } else {
        None
    };
    let write = DiscountWrite {
        identifier: &identifier,
        customer_facing_name: &customer_facing_name,
        discount_type: &discount_type,
        percentage: if discount_type == "percentage" {
            input.percentage.map(|value| value as i32)
        } else {
            None
        },
        fixed_amounts: if discount_type == "fixed_amount" {
            fixed_value.as_ref()
        } else {
            None
        },
        duration_mode: &duration_mode,
        time_window: time_window.as_deref(),
        eligibility: &eligibility,
        product_identifiers: product_identifiers.as_ref(),
        max_redemptions: input.max_redemptions.flatten().map(|value| value as i32),
        expires_at: input
            .expires_at
            .flatten()
            .and_then(chrono::DateTime::from_timestamp_millis),
        disabled_at: None,
        stripe: &json!({}),
        updated_at: now,
    };
    let row = fr_db::web::insert_discount(&client, &id, project_id, &write, now).await?;
    // `syncCoupons`; a failed sync takes the discount back.
    let saved = match crate::stripe_writes::sync_coupons(state, &client, &row, false).await {
        Ok(saved) => saved,
        Err(failure) => {
            fr_db::web::delete_discount(&client, &row.id).await?;
            return Err(failure.into());
        }
    };
    drop(client);
    Ok(discount_shape(&saved))
}

async fn discount_patch(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match discount_patch_answer(&state, &project_id, &discount_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discount_patch_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let parsed = read_json(body)?;
    let input = parse_discount(&parsed, false)?;
    let fixed = amounts_of(input.fixed_amounts.as_ref())?;
    let discount_type = input
        .discount_type
        .clone()
        .unwrap_or_else(|| discount.discount_type.clone());
    let percentage = if discount_type == "percentage" {
        input
            .percentage
            .map(|value| value as i32)
            .or(discount.percentage)
    } else {
        None
    };
    let fixed_amounts: Option<Map<String, Value>> = if discount_type == "fixed_amount" {
        fixed.or_else(|| {
            discount
                .fixed_amounts
                .as_ref()
                .and_then(Value::as_object)
                .cloned()
        })
    } else {
        None
    };
    let duration_mode = input
        .duration_mode
        .clone()
        .unwrap_or_else(|| discount.duration_mode.clone());
    let time_window = if duration_mode == "time_window" {
        input
            .time_window
            .clone()
            .or_else(|| discount.time_window.clone())
    } else {
        None
    };
    check_shape(
        &discount_type,
        percentage.map(i64::from),
        fixed_amounts.as_ref(),
        &duration_mode,
        time_window.as_deref(),
    )?;
    let money = [
        "type",
        "percentage",
        "fixed_amounts",
        "duration_mode",
        "time_window",
        "product_identifiers",
        "max_redemptions",
        "expires_at",
    ]
    .iter()
    .any(|key| parsed.get(key).is_some());
    let customer_facing_name = input
        .customer_facing_name
        .clone()
        .unwrap_or_else(|| discount.customer_facing_name.clone());
    let eligibility = input
        .eligibility
        .clone()
        .unwrap_or_else(|| discount.eligibility.clone());
    let product_identifiers: Option<Value> = match &input.product_identifiers {
        Some(ids) if ids.is_empty() => None,
        Some(ids) => Some(Value::Array(ids.iter().map(|id| json!(id)).collect())),
        None => discount.product_identifiers.clone(),
    };
    let fixed_value = fixed_amounts.map(Value::Object);
    let write = DiscountWrite {
        identifier: &discount.identifier,
        customer_facing_name: &customer_facing_name,
        discount_type: &discount_type,
        percentage,
        fixed_amounts: fixed_value.as_ref(),
        duration_mode: &duration_mode,
        time_window: time_window.as_deref(),
        eligibility: &eligibility,
        product_identifiers: product_identifiers.as_ref(),
        max_redemptions: match input.max_redemptions {
            Some(value) => value.map(|value| value as i32),
            None => discount.max_redemptions,
        },
        expires_at: match input.expires_at {
            Some(value) => value.and_then(chrono::DateTime::from_timestamp_millis),
            None => discount.expires_at,
        },
        disabled_at: discount.disabled_at,
        stripe: &discount.stripe,
        updated_at: request_now(state),
    };
    let mut row = fr_db::web::update_discount(&client, &discount.id, &write).await?;
    // Stripe coupons cannot change their amount or duration: a new coupon (and new promotion
    // codes) replace the old ones.
    if money {
        let mut codes = fr_db::web::discount_codes_for(&client, &discount.id).await?;
        crate::stripe_writes::set_codes_active(state, &client, &row, &codes, false).await?;
        row = crate::stripe_writes::sync_coupons(state, &client, &row, true).await?;
        crate::stripe_writes::sync_codes(state, &client, &row, &mut codes, true).await?;
    }
    drop(client);
    Ok(discount_shape(&row))
}

async fn discount_delete(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match discount_delete_answer(&state, &project_id, &discount_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discount_delete_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let codes = fr_db::web::discount_codes_for(&client, &discount.id).await?;
    crate::stripe_writes::set_codes_active(state, &client, &discount, &codes, false).await?;
    crate::stripe_writes::delete_coupons(state, &client, &discount).await?;
    fr_db::web::delete_discount(&client, &discount.id).await?;
    let now = request_now(state);
    drop(client);
    Ok(json!({
        "object": "discount",
        "id": discount.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn discount_toggle(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    headers: &HeaderMap,
    enable: bool,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let now = request_now(state);
    let write = DiscountWrite {
        identifier: &discount.identifier,
        customer_facing_name: &discount.customer_facing_name,
        discount_type: &discount.discount_type,
        percentage: discount.percentage,
        fixed_amounts: discount.fixed_amounts.as_ref(),
        duration_mode: &discount.duration_mode,
        time_window: discount.time_window.as_deref(),
        eligibility: &discount.eligibility,
        product_identifiers: discount.product_identifiers.as_ref(),
        max_redemptions: discount.max_redemptions,
        expires_at: discount.expires_at,
        disabled_at: if enable {
            None
        } else {
            discount.disabled_at.or(Some(now))
        },
        stripe: &discount.stripe,
        updated_at: now,
    };
    let row = fr_db::web::update_discount(&client, &discount.id, &write).await?;
    let codes = fr_db::web::discount_codes_for(&client, &discount.id).await?;
    crate::stripe_writes::set_codes_active(state, &client, &row, &codes, enable).await?;
    drop(client);
    Ok(discount_shape(&row))
}

async fn discount_enable(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match discount_toggle(&state, &project_id, &discount_id, &headers, true).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn discount_disable(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match discount_toggle(&state, &project_id, &discount_id, &headers, false).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn codes_list(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match codes_list_answer(&state, &project_id, &discount_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn codes_list_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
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
        "project_configuration:discounts:read",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let rows = fr_db::web::discount_codes_for(&client, &discount.id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.code.clone(),
        |row| row.created_at.timestamp_millis(),
        code_shape,
    )?;
    drop(client);
    Ok(body)
}

async fn codes_create(
    State(state): State<AppState>,
    Path((project_id, discount_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match codes_create_answer(&state, &project_id, &discount_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn codes_create_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let codes = parse_codes(&read_json(body)?)?;
    let keys: Vec<String> = codes.iter().map(|code| code_key_of(code)).collect();
    let unique: std::collections::BTreeSet<&String> = keys.iter().collect();
    if unique.len() != keys.len() {
        return Err(V2Error::param(
            "codes has the same code twice (codes are not case sensitive).",
            "codes",
        ));
    }
    let existing = fr_db::web::discount_codes(&client, project_id).await?;
    if let Some(taken) = existing.iter().find(|row| keys.contains(&row.code_key)) {
        return Err(V2Error {
            status: StatusCode::CONFLICT,
            kind: "resource_already_exists",
            message: format!("The code {} is already used in this project.", taken.code),
            param: Some("codes".to_owned()),
            retryable: false,
        });
    }
    let now = request_now(state);
    let pairs: Vec<(String, String)> = keys
        .iter()
        .zip(codes.iter())
        .map(|(key, code)| (key.clone(), code.clone()))
        .collect();
    let rows =
        fr_db::web::insert_discount_codes(&client, project_id, &discount.id, &pairs, now).await?;
    // The discount's coupons first when it has none yet, then the promotion codes; a failed sync
    // takes the codes back.
    let mut synced_rows = rows.clone();
    let synced = async {
        let synced = if discount
            .stripe
            .as_object()
            .is_some_and(|map| !map.is_empty())
        {
            discount.clone()
        } else {
            crate::stripe_writes::sync_coupons(state, &client, &discount, false).await?
        };
        crate::stripe_writes::sync_codes(state, &client, &synced, &mut synced_rows, false).await
    }
    .await;
    if let Err(failure) = synced {
        fr_db::web::delete_discount_codes(&client, project_id, &keys).await?;
        return Err(failure.into());
    }
    drop(client);
    Ok(Value::Array(rows.iter().map(code_shape).collect()))
}

async fn code_delete(
    State(state): State<AppState>,
    Path((project_id, discount_id, discount_code)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match code_delete_answer(&state, &project_id, &discount_id, &discount_code, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn code_delete_answer(
    state: &AppState,
    project_id: &str,
    discount_id: &str,
    discount_code: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:discounts:read_write",
    )
    .await?;
    let discount = find_discount(&client, project_id, discount_id).await?;
    let key = code_key_of(discount_code);
    let code = fr_db::web::discount_code(&client, project_id, &key)
        .await?
        .filter(|row| row.discount_id == discount.id)
        .ok_or_else(|| v2::not_found("Discount code"))?;
    crate::stripe_writes::set_codes_active(
        state,
        &client,
        &discount,
        std::slice::from_ref(&code),
        false,
    )
    .await?;
    fr_db::web::delete_discount_code(&client, project_id, &key).await?;
    let now = request_now(state);
    drop(client);
    Ok(json!({
        "object": "discount_code",
        "id": code.code,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn web_discounts(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match web_discounts_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn web_discounts_answer(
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
        "project_configuration:discounts:read",
    )
    .await?;
    let rows = fr_db::web::discounts(&client, project_id).await?;
    let codes = fr_db::web::discount_codes(&client, project_id).await?;
    let now = request_now(state);
    let shapes: std::collections::HashMap<String, Value> = rows
        .iter()
        .map(|discount| {
            let mut shape = match discount_shape(discount) {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            shape.insert("object".to_owned(), json!("web_discount"));
            shape.insert("label".to_owned(), json!(discount_label(discount)));
            shape.insert(
                "product_identifiers".to_owned(),
                discount
                    .product_identifiers
                    .clone()
                    .unwrap_or_else(|| json!([])),
            );
            shape.insert(
                "max_redemptions".to_owned(),
                json!(discount.max_redemptions),
            );
            shape.insert("expires_at".to_owned(), ms(discount.expires_at));
            shape.insert("times_redeemed".to_owned(), json!(discount.times_redeemed));
            let status = if discount.disabled_at.is_some() {
                "disabled"
            } else if discount.expires_at.is_some_and(|expires| expires <= now) {
                "expired"
            } else if discount
                .max_redemptions
                .is_some_and(|max| discount.times_redeemed >= max)
            {
                "used_up"
            } else {
                "active"
            };
            shape.insert("status".to_owned(), json!(status));
            shape.insert(
                "stripe".to_owned(),
                Value::Array(stripe_entries(&discount.stripe)),
            );
            let codes: Vec<Value> = codes
                .iter()
                .filter(|code| code.discount_id == discount.id)
                .map(|code| {
                    json!({
                        "code": code.code,
                        "times_redeemed": code.times_redeemed,
                        "created_at": code.created_at.timestamp_millis(),
                        "stripe_promotion_codes": code.stripe,
                    })
                })
                .collect();
            shape.insert("codes".to_owned(), Value::Array(codes));
            (discount.id.clone(), Value::Object(shape))
        })
        .collect();
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| shapes.get(&row.id).cloned().unwrap_or(Value::Null),
    )?;
    drop(client);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(error: V2Error) -> (String, Option<String>) {
        (error.message, error.param)
    }

    fn discount_row(discount_type: &str, duration_mode: &str) -> DiscountRow {
        DiscountRow {
            id: "disc_test".to_owned(),
            project_id: "proj_web".to_owned(),
            identifier: "SAVE".to_owned(),
            customer_facing_name: "Save".to_owned(),
            discount_type: discount_type.to_owned(),
            percentage: Some(20),
            fixed_amounts: None,
            duration_mode: duration_mode.to_owned(),
            time_window: None,
            eligibility: "everyone".to_owned(),
            product_identifiers: None,
            max_redemptions: None,
            expires_at: None,
            disabled_at: None,
            times_redeemed: 0,
            stripe: json!({}),
            created_at: chrono::DateTime::from_timestamp_millis(0).unwrap(),
            updated_at: chrono::DateTime::from_timestamp_millis(0).unwrap(),
        }
    }

    #[test]
    fn discount_body_matches_zod() {
        let body_issue = |value: Value| issue(parse_discount(&value, true).expect_err("invalid"));
        assert_eq!(body_issue(json!([])).0, "Expected object, received array");
        assert_eq!(body_issue(json!({})).0, "identifier: Required");
        assert_eq!(
            body_issue(json!({"identifier": "bad id"})).0,
            "identifier: may use letters, digits, _ . -"
        );
        let base = json!({
            "identifier": "SAVE20", "customer_facing_name": "20% off", "type": "percentage",
            "percentage": 20, "duration_mode": "one_time", "eligibility": "everyone"
        });
        assert!(parse_discount(&base, true).is_ok());
        let mut bad = base.clone();
        bad["duration_mode"] = json!("once");
        assert_eq!(
            body_issue(bad).0,
            "duration_mode: Invalid enum value. Expected 'one_time' | 'time_window' | 'forever', received 'once'"
        );
        let mut bad = base.clone();
        bad["percentage"] = json!(0);
        assert_eq!(
            body_issue(bad).0,
            "percentage: Number must be greater than or equal to 1"
        );
        let mut bad = base.clone();
        bad["percentage"] = json!(101);
        assert_eq!(
            body_issue(bad).0,
            "percentage: Number must be less than or equal to 100"
        );
        let mut bad = base.clone();
        bad["percentage"] = json!(1.5);
        assert_eq!(
            body_issue(bad).0,
            "percentage: Expected integer, received float"
        );
        let mut bad = base.clone();
        bad["percentage"] = Value::Null;
        assert_eq!(
            body_issue(bad).0,
            "percentage: Expected number, received null"
        );
        let mut fixed = base.clone();
        fixed["type"] = json!("fixed_amount");
        fixed["fixed_amounts"] = Value::Null;
        assert_eq!(
            body_issue(fixed).0,
            "fixed_amounts: Expected object, received null"
        );
        let mut fixed = base.clone();
        fixed["type"] = json!("fixed_amount");
        fixed["fixed_amounts"] = json!({"EUR": {"currency": "eur"}});
        assert_eq!(body_issue(fixed).0, "fixed_amounts.EUR.amount: Required");
        let mut window = base.clone();
        window["duration_mode"] = json!("time_window");
        window["time_window"] = json!("x".repeat(21));
        assert_eq!(
            body_issue(window).0,
            "time_window: String must contain at most 20 character(s)"
        );
        let mut ids = base.clone();
        ids["product_identifiers"] = json!([""]);
        assert_eq!(
            body_issue(ids).0,
            "product_identifiers.0: String must contain at least 1 character(s)"
        );
        let update_issue =
            |value: Value| issue(parse_discount(&value, false).expect_err("invalid"));
        assert!(parse_discount(&json!({}), false).is_ok());
        assert_eq!(
            update_issue(json!({"customer_facing_name": null})).0,
            "customer_facing_name: Expected string, received null"
        );
        // Create-only members are unknown on PATCH only if they are not in `Update`… they are
        // stripped, not rejected, because the update schema is not strict.
        assert!(parse_discount(&json!({"identifier": "x"}), false).is_ok());
    }

    #[test]
    fn amounts_and_checks_match_the_typescript() {
        let amounts = amounts_of(Some(&json!({"eur": {"currency": "EUR", "amount": 5}}))).unwrap();
        assert_eq!(amounts.unwrap()["EUR"], json!(5));
        let error = amounts_of(Some(&json!({"USD": {"currency": "EUR", "amount": 5}})))
            .expect_err("mismatched key");
        assert_eq!(
            error.message,
            "fixed_amounts.USD: the key must be the currency code."
        );
        assert_eq!(error.param.as_deref(), Some("fixed_amounts.USD"));
        assert_eq!(
            issue(
                check_shape("percentage", None, None, "one_time", None).expect_err("no percentage")
            )
            .0,
            "percentage is required for a percentage discount (1-100)."
        );
        assert_eq!(
            issue(
                check_shape("fixed_amount", None, Some(&Map::new()), "one_time", None)
                    .expect_err("no amount")
            )
            .0,
            "fixed_amounts is required for a fixed amount discount."
        );
        assert_eq!(
            issue(
                check_shape("percentage", Some(10), None, "time_window", Some("P0M"))
                    .expect_err("bad window")
            )
            .0,
            "time_window must be whole months or years between 1 and 36 months (P3M, P1Y) for a time_window discount."
        );
        assert!(check_shape("percentage", Some(10), None, "time_window", Some("P3M")).is_ok());
    }

    #[test]
    fn months_of_matches_the_typescript() {
        for (window, expected) in [
            ("P1M", Some(1)),
            ("P3M", Some(3)),
            ("P1Y", Some(12)),
            ("P1Y6M", Some(18)),
            ("P0M", None),
            ("P", None),
            ("P37M", None),
            ("P36M", Some(36)),
            ("p3m", None),
            ("P2W", None),
        ] {
            assert_eq!(months_of(Some(window)), expected, "{window}");
        }
        assert_eq!(months_of(None), None);
    }

    #[test]
    fn labels_match_intl() {
        let label =
            |discount_type: &str, duration: &str, fixed: Option<Value>, window: Option<&str>| {
                let mut row = discount_row(discount_type, duration);
                row.fixed_amounts = fixed;
                row.time_window = window.map(str::to_owned);
                discount_label(&row)
            };
        assert_eq!(
            label("percentage", "one_time", None, None),
            "20% off your first payment"
        );
        assert_eq!(
            label("percentage", "forever", None, None),
            "20% off, every payment"
        );
        assert_eq!(
            label("percentage", "time_window", None, Some("P3M")),
            "20% off for 3 months"
        );
        assert_eq!(
            label(
                "fixed_amount",
                "time_window",
                Some(json!({"USD": 5})),
                Some("P1Y")
            ),
            "$5.00 off for 12 months"
        );
        assert_eq!(
            label("fixed_amount", "one_time", Some(json!({"EUR": 9.99})), None),
            "€9.99 off your first payment"
        );
        assert_eq!(
            label(
                "fixed_amount",
                "time_window",
                Some(json!({"JPY": 500})),
                Some("P1M")
            ),
            "¥500 off for 1 month"
        );
        assert_eq!(
            label(
                "fixed_amount",
                "one_time",
                Some(json!({"GBP": 12.5, "USD": 15})),
                None
            ),
            "£12.50 off your first payment"
        );
        assert_eq!(format_money(123456, "USD"), "$1,234.56");
        assert_eq!(format_money(500, "CHF"), "CHF\u{a0}5.00");
        assert_eq!(format_money(500, "XYZ"), "XYZ\u{a0}5.00");
        assert_eq!(format_money(500, "ZZZZ"), "5 ZZZZ");
        assert_eq!(major_to_minor(9.99, "USD"), 999);
        assert_eq!(major_to_minor(500.0, "JPY"), 500);
        assert_eq!(minor_to_major(999, "usd"), 9.99);
    }

    #[test]
    fn codes_body_matches_zod() {
        let issue_of = |value: Value| issue(parse_codes(&value).expect_err("invalid"));
        assert_eq!(issue_of(json!({})).0, "codes: Required");
        assert_eq!(
            issue_of(json!({"codes": []})).0,
            "codes: Array must contain at least 1 element(s)"
        );
        assert_eq!(
            issue_of(json!({"codes": [" "]})).0,
            "codes.0: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue_of(json!({"codes": ["bad code"]})).0,
            "codes.0: may use letters, digits, _ and -"
        );
        assert_eq!(
            issue_of(json!({"codes": [5]})).0,
            "codes.0: Expected string, received number"
        );
        assert!(parse_codes(&json!({"codes": ["ok"], "nope": 1})).is_ok());
        assert_eq!(code_key_of(" save10 "), "SAVE10");
    }

    #[test]
    fn web_discount_shape_matches_the_extension() {
        let row = discount_row("percentage", "one_time");
        let shape = discount_shape(&row);
        assert_eq!(shape["object"], json!("discount"));
        assert_eq!(shape["percentage"], json!(20));
        assert_eq!(shape["disabled_at"], Value::Null);
        let fixed = discount_row("fixed_amount", "forever");
        let shape = discount_shape(&fixed);
        assert_eq!(shape["fixed_amount"], json!({}));
        assert_eq!(shape["type"], json!("fixed_amount"));
    }
}
