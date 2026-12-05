//! The product editor and the store price cache (`prd/catalog/PRD.md` "Store prices and status",
//! "Product editor"): the CSV of an app's store products downloaded, edited and uploaded, validated
//! against the cached store listings, shown as a diff, committed row by row with each row's outcome,
//! retried when rows failed, and discarded before a commit.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/product-editor.ts` (every route, `priceAccess`, `listingShape`,
//!   `syncShape`, the upload/options bodies and `editError`);
//! - `apps/server/src/services/product-editor.ts` (`readCsv`, `writeCsv`, `buildCsv`,
//!   `currencyDigits`, `microsText`, `parsePrice`, `validateFile`, `newProductProblem`, `editShape`,
//!   `rowShape`, the commit lock and the status rules);
//! - `apps/server/src/services/store-ops.ts` (`StoreOpError` and `v2StoreError`'s statuses);
//! - `apps/server/src/services/store-prices.ts` (`PRICE_STORES`, `decimalMicros`, `basePrice`,
//!   `cachedListings`).
//!
//! The commit writes to the store through the ported clients
//! (`fr_stores::apple::connect`'s create/price-schedule calls and `PlayApi`'s subscription
//! create/patch/activate), one product at a time under the per-app advisory lock, with the
//! TypeScript's budget, grouping, row outcomes, status transitions and retry reset. The store id of
//! a created product is kept on the edit (`created`) so a retry never creates it twice.
//!
//! Known gaps, recorded in the block report:
//! - the CSV download and an upload's validation read the cached `store_listings` rows instead of
//!   refreshing the store first; the refresh route itself (which writes them) and the store clients
//!   live in [`crate::store_products`] and `fr-stores`;
//! - the commit's audit entries (`store_price_changed`, `store_product_created`) are not written:
//!   the audit log middleware is a v2-wide gap recorded in [`crate::v2`];
//! - a deployment with no store transport answers 500 and leaves the rows pending (the TypeScript
//!   always has `fetch`); Play one-time products have no write path in the TypeScript either
//!   (validation refuses them), and Stripe's web-billing products are not created by the editor.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Utc;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

use fr_db::catalog_v2::AppCatalogRow;
use fr_db::product_edits::{
    self as db, CachedListingRow, CommitLockError, NewProductEdit, NewProductEditLine,
    ProductEditLineRow, ProductEditRow,
};
use fr_stores::apple::connect::{
    AppStoreConnectApi, ConnectError, ConnectErrorKind, ConnectTransport, InAppPurchaseAttributes,
    PricePoint, SubscriptionAttributes, asc_today,
};
use fr_stores::google::api::{
    BasePlanType, GoogleApiError, GoogleErrorKind, Money, PlayApi, PlayAuth, PlayBasePlan,
    PlayRegionalConfig, PlayTransport,
};

use crate::AppState;
use crate::v2::{
    self, Principal, V2Error, authorize, database, list_of, read_json, request_now, utf16_len,
};

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/store_prices", get(store_prices))
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_products/export.csv",
            get(store_products_export),
        )
        .route(
            "/v2/projects/{project_id}/product_edits",
            get(edits_list).post(edit_create),
        )
        .route(
            "/v2/projects/{project_id}/product_edits/{edit_id}",
            get(edit_detail).post(edit_options).delete(edit_discard),
        )
        .route(
            "/v2/projects/{project_id}/product_edits/{edit_id}/actions/commit",
            post(edit_commit),
        )
        .route(
            "/v2/projects/{project_id}/product_edits/{edit_id}/actions/retry",
            post(edit_retry),
        )
}

/// `CSV_COLUMNS`.
pub(crate) const CSV_COLUMNS: [&str; 9] = [
    "store_identifier",
    "display_name",
    "type",
    "duration",
    "group",
    "territory",
    "currency",
    "price",
    "action",
];

const REQUIRED: [&str; 4] = ["store_identifier", "territory", "currency", "price"];
/// `MAX_CSV_BYTES`.
pub(crate) const MAX_CSV_BYTES: usize = 1_000_000;
/// `MAX_CSV_ROWS`.
const MAX_CSV_ROWS: usize = 20_000;
/// `MAX_PRICE_MICROS`.
const MAX_PRICE_MICROS: i64 = 100_000_000 * 1_000_000;
/// `PRICE_STORES`.
const PRICE_STORES: [&str; 3] = ["app_store", "mac_app_store", "play_store"];
const APPLE: [&str; 2] = ["app_store", "mac_app_store"];

/// `storeKind`: `apple`, `play`, or nothing.
pub(crate) fn store_kind(app_type: &str) -> Option<&'static str> {
    if APPLE.contains(&app_type) {
        Some("apple")
    } else if app_type == "play_store" {
        Some("play")
    } else {
        None
    }
}

fn store_name(kind: &str) -> &'static str {
    if kind == "apple" {
        "App Store Connect"
    } else {
        "Google Play"
    }
}

// ---- CSV ------------------------------------------------------------------------------------

/// One record of `readCsv`, with the line it starts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CsvRecord {
    pub(crate) line: usize,
    pub(crate) cells: Vec<String>,
}

/// `readCsv`: RFC 4180, quoted fields, doubled quotes, CRLF or LF, a UTF-8 BOM. The delimiter is a
/// comma, or a semicolon or tab when the header has one and no comma. An unterminated quote throws.
pub(crate) fn read_csv(text: &str) -> Result<Vec<CsvRecord>, String> {
    let src = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first_line = src.split('\n').next().unwrap_or("");
    let delim = if first_line.contains(',') {
        ','
    } else if first_line.contains(';') {
        ';'
    } else if first_line.contains('\t') {
        '\t'
    } else {
        ','
    };
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut line = 1usize;
    let mut start = 1usize;
    let mut quoted_from = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if quoted {
            if ch == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    cell.push('"');
                    i += 1;
                } else {
                    quoted = false;
                }
            } else {
                if ch == '\n' {
                    line += 1;
                }
                cell.push(ch);
            }
        } else if ch == '"' && cell.is_empty() {
            quoted = true;
            quoted_from = line;
        } else if ch == delim {
            row.push(std::mem::take(&mut cell));
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut cell));
            out.push(CsvRecord {
                line: start,
                cells: std::mem::take(&mut row),
            });
            line += 1;
            start = line;
        } else {
            cell.push(ch);
        }
        i += 1;
    }
    if quoted {
        return Err(format!(
            "The quote opened on line {quoted_from} is never closed."
        ));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        out.push(CsvRecord {
            line: start,
            cells: row,
        });
    }
    Ok(out)
}

fn guard(value: &str) -> String {
    match value.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{value}"),
        _ => value.to_owned(),
    }
}

fn unguard(value: &str) -> &str {
    let mut chars = value.chars();
    if chars.next() == Some('\'')
        && matches!(chars.next(), Some('=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        &value[1..]
    } else {
        value
    }
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// `writeCsv`.
pub(crate) fn write_csv(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|cell| csv_cell(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

/// The ISO 4217 minor units `Intl.NumberFormat` uses (JPY 0, KWD 3, CLF 4, everything else 2).
pub(crate) fn currency_digits(currency: &str) -> usize {
    match currency.trim().to_ascii_uppercase().as_str() {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

fn fixed_micros(micros: i64, digits: usize) -> String {
    // Exact integer formatting, so no float rounding can drift a cent (JavaScript's `toFixed` on
    // these small values is exact too).
    let whole = micros / 1_000_000;
    let frac = micros % 1_000_000;
    if digits == 0 {
        return whole.to_string();
    }
    let frac = frac / i64::pow(10, (6 - digits) as u32);
    format!("{whole}.{frac:0width$}", width = digits)
}

/// `microsText` (9_990_000 USD → "9.99"; 1_740_000_000 JPY → "1740").
pub(crate) fn micros_text(micros: i64, currency: &str) -> String {
    let digits = currency_digits(currency);
    let divisor = i64::pow(10, (6 - digits) as u32);
    if micros % divisor == 0 {
        return fixed_micros(micros, digits);
    }
    let text = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    text.trim_end_matches('0').to_owned()
}

/// `decimalMicros`: a non-negative decimal as micros, or `None`.
pub(crate) fn decimal_micros(value: &str) -> Option<i64> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    let mut parts = text.splitn(2, '.');
    let whole = parts.next().unwrap_or("");
    let frac = parts.next().unwrap_or("");
    if whole.is_empty()
        || !whole.chars().all(|c| c.is_ascii_digit())
        || !frac.chars().all(|c| c.is_ascii_digit())
        || (text.contains('.') && frac.is_empty())
    {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let frac: String = format!("{frac}000000").chars().take(6).collect();
    Some(whole.checked_mul(1_000_000)? + frac.parse::<i64>().ok()?)
}

/// `parsePrice`: micros of the currency, or the message the editor shows.
pub(crate) fn parse_price(raw: &str, currency: &str) -> Result<i64, String> {
    let trimmed = raw.trim();
    let t = trimmed.strip_prefix('$').unwrap_or(trimmed);
    let numeric = !t.is_empty()
        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
        && t.chars().all(|c| c.is_ascii_digit() || c == '.')
        && t.matches('.').count() <= 1
        && !(t.contains('.') && t.ends_with('.'));
    if !numeric {
        let hint = if t.contains(',') {
            " Use a dot for decimals and no thousands separators."
        } else {
            ""
        };
        return Err(format!(
            "price \"{}\" is not a number such as 9.99.{hint}",
            raw.trim()
        ));
    }
    let digits = currency_digits(currency);
    let decimals = match t.split_once('.') {
        Some((_, frac)) => frac.trim_end_matches('0').chars().count(),
        None => 0,
    };
    if decimals > digits {
        return Err(if digits == 0 {
            format!("{currency} prices have no decimals; \"{t}\" has {decimals}.")
        } else {
            format!("{currency} prices have at most {digits} decimals; \"{t}\" has {decimals}.")
        });
    }
    let Some(micros) = decimal_micros(t) else {
        return Err(format!("price \"{t}\" is not a number such as 9.99."));
    };
    if micros <= 0 {
        return Err("price must be above 0.".to_owned());
    }
    if micros > MAX_PRICE_MICROS {
        return Err(format!(
            "price {t} is above the largest price FullRevenue accepts (100,000,000)."
        ));
    }
    Ok(micros)
}

/// One cached listing, flattened from the database row onto `PricedListing`'s fields.
pub(crate) struct Priced {
    store_identifier: String,
    item_type: String,
    display_name: Option<String>,
    duration: Option<String>,
    store_state: Option<String>,
    group: Option<(String, String)>,
    store_ref: Option<String>,
    base_territory: Option<String>,
    base_currency: Option<String>,
    base_price_micros: Option<i64>,
    prices: Vec<Price>,
    editable: bool,
    note: Option<String>,
    refreshed_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Price {
    territory: String,
    currency: String,
    amount_micros: i64,
}

fn prices_of(value: &Value) -> Vec<Price> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let territory = item.get("territory")?.as_str()?.to_owned();
            let currency = item.get("currency")?.as_str()?.to_owned();
            let amount_micros = item.get("amount_micros")?.as_i64()?;
            Some(Price {
                territory,
                currency,
                amount_micros,
            })
        })
        .collect()
}

pub(crate) fn priced(row: &CachedListingRow) -> Priced {
    Priced {
        store_identifier: row.store_identifier.clone(),
        item_type: row.listing_type.clone(),
        display_name: row.display_name.clone(),
        duration: row.duration.clone(),
        store_state: row.store_state.clone(),
        group: match (&row.group_id, &row.group_name) {
            (Some(id), Some(name)) => Some((id.clone(), name.clone())),
            _ => None,
        },
        store_ref: row.store_ref.clone(),
        base_territory: row.base_territory.clone(),
        base_currency: row.base_currency.clone(),
        base_price_micros: row.base_price_micros,
        prices: prices_of(&row.prices),
        editable: row.editable,
        note: row.note.clone(),
        refreshed_at: row.refreshed_at,
    }
}

/// `buildCsv`: the chosen products (or all editable ones), one row per product and territory, the
/// base territory first.
pub(crate) fn build_csv(
    items: &[Priced],
    identifiers: Option<&BTreeSet<String>>,
) -> (String, usize, usize) {
    let mut rows: Vec<Vec<String>> = vec![CSV_COLUMNS.iter().map(|c| (*c).to_owned()).collect()];
    let mut products = 0usize;
    for item in items {
        if !item.editable || identifiers.is_some_and(|set| !set.contains(&item.store_identifier)) {
            continue;
        }
        products += 1;
        let mut ordered = item.prices.clone();
        ordered.sort_by(|a, b| {
            let a_base = item.base_territory.as_deref() == Some(a.territory.as_str());
            let b_base = item.base_territory.as_deref() == Some(b.territory.as_str());
            if a_base != b_base {
                return if a_base {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            a.territory.cmp(&b.territory)
        });
        let product = vec![
            item.store_identifier.clone(),
            guard(item.display_name.as_deref().unwrap_or("")),
            item.item_type.clone(),
            item.duration.clone().unwrap_or_default(),
            guard(
                item.group
                    .as_ref()
                    .map(|(_, name)| name.as_str())
                    .unwrap_or(""),
            ),
        ];
        if ordered.is_empty() {
            let mut row = product.clone();
            row.extend(["", "", "", ""].map(str::to_owned));
            rows.push(row);
        }
        for price in ordered {
            let mut row = product.clone();
            row.push(price.territory);
            row.push(price.currency.clone());
            row.push(micros_text(price.amount_micros, &price.currency));
            row.push(String::new());
            rows.push(row);
        }
    }
    let count = rows.len() - 1;
    (write_csv(&rows), products, count)
}

// ---- Validation -----------------------------------------------------------------------------

/// One `Problem` (`{ line, message }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) line: Option<usize>,
    pub(crate) message: String,
}

impl Problem {
    fn to_value(&self) -> Value {
        json!({"line": self.line, "message": self.message})
    }
}

/// One change the file asks for (`ChangeInput`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    pub(crate) kind: &'static str,
    pub(crate) line: usize,
    pub(crate) store_identifier: String,
    pub(crate) territory: String,
    pub(crate) currency: String,
    pub(crate) old_micros: Option<i64>,
    pub(crate) new_micros: i64,
    pub(crate) product: Option<Value>,
}

/// `validateFile`'s answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Validation {
    pub(crate) errors: Vec<Problem>,
    pub(crate) warnings: Vec<Problem>,
    pub(crate) changes: Vec<Change>,
    pub(crate) summary: Map<String, Value>,
}

struct NewProduct {
    line: usize,
    product: Map<String, Value>,
}

fn product_field<'a>(product: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    product.get(name).and_then(Value::as_str)
}

/// `newProductProblem`: why a new product cannot be created, or `None`.
fn new_product_problem(kind: &str, id: &str, product: &Map<String, Value>) -> Option<String> {
    let display_name = product_field(product, "display_name").unwrap_or("");
    let group = product_field(product, "group").unwrap_or("");
    if format!("{display_name}{group}").contains('\u{fffd}') {
        return Some(format!(
            "The name of {id} has characters that could not be read (shown as \u{fffd}). Save the file as \"CSV UTF-8\" and upload it again."
        ));
    }
    let item_type = product_field(product, "type").unwrap_or("");
    let duration = product_field(product, "duration");
    if kind == "apple" {
        let valid_id = id.len() <= 100
            && !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
        if !valid_id {
            return Some(format!(
                "{id} is not a valid App Store product ID: use letters, digits, periods and underscores."
            ));
        }
        if ![
            "subscription",
            "consumable",
            "non_consumable",
            "non_renewing_subscription",
        ]
        .contains(&item_type)
        {
            return Some(format!(
                "type \"{item_type}\" of new product {id} is not one of: subscription, consumable, non_consumable, non_renewing_subscription."
            ));
        }
        if item_type == "subscription" {
            if !duration.is_some_and(|d| ["P1W", "P1M", "P2M", "P3M", "P6M", "P1Y"].contains(&d)) {
                return Some(format!(
                    "New subscription {id} needs a duration of P1W, P1M, P2M, P3M, P6M or P1Y{}.",
                    duration.map(|d| format!(", not {d}")).unwrap_or_default()
                ));
            }
            if group.is_empty() {
                return Some(format!(
                    "New subscription {id} needs a group: the subscription group's reference name, created when it does not exist."
                ));
            }
        }
        if display_name.is_empty() {
            return Some(format!(
                "New product {id} needs a display_name (its reference name in App Store Connect)."
            ));
        }
        if display_name.chars().count() > 64 {
            return Some(format!(
                "display_name of {id} has {} characters; App Store Connect allows 64.",
                display_name.chars().count()
            ));
        }
        return None;
    }
    if ["one_time", "consumable", "non_consumable"].contains(&item_type) {
        return Some(format!(
            "{id} is a one-time product. Play Store one-time purchases aren't supported yet; create it in Play Console."
        ));
    }
    let parts: Vec<&str> = id.split(':').collect();
    if parts.len() != 2 || parts[1].is_empty() {
        return Some(format!(
            "{id} must be subscription_id:base_plan_id, such as pro:monthly."
        ));
    }
    let sub = parts[0];
    let plan = parts[1];
    let sub_ok = !sub.is_empty()
        && sub.len() <= 40
        && sub
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && sub
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_');
    if !sub_ok {
        return Some(format!(
            "Subscription ID \"{sub}\" must start with a lowercase letter or digit and use lowercase letters, digits, periods and underscores (40 at most)."
        ));
    }
    let plan_ok = !plan.is_empty()
        && plan.len() <= 63
        && plan
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && plan
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !plan_ok {
        return Some(format!(
            "Base plan ID \"{plan}\" must start with a lowercase letter or digit and use lowercase letters, digits and hyphens (63 at most)."
        ));
    }
    if item_type != "subscription" {
        return Some(format!(
            "type \"{item_type}\" of new product {id} must be subscription."
        ));
    }
    if !duration.is_some_and(|d| ["P1W", "P1M", "P2M", "P3M", "P4M", "P6M", "P1Y"].contains(&d)) {
        return Some(format!(
            "New base plan {id} needs a duration of P1W, P1M, P2M, P3M, P4M, P6M or P1Y{}.",
            duration.map(|d| format!(", not {d}")).unwrap_or_default()
        ));
    }
    if display_name.is_empty() {
        return Some(format!(
            "New subscription {id} needs a display_name (its title in Play Console)."
        ));
    }
    if display_name.chars().count() > 55 {
        return Some(format!(
            "display_name of {id} has {} characters; Google Play allows 55.",
            display_name.chars().count()
        ));
    }
    None
}

fn thousands(value: usize) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index > 0 && (text.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `validateFile`: every problem with its line, the warnings, and the changes to commit.
pub(crate) fn validate_file(
    kind: &str,
    text: &str,
    live: &[Priced],
    territories: &BTreeMap<String, String>,
) -> Validation {
    let mut errors: Vec<Problem> = Vec::new();
    let mut warnings: Vec<Problem> = Vec::new();
    let store = store_name(kind);
    let empty = |errors: Vec<Problem>, warnings: Vec<Problem>| Validation {
        errors,
        warnings,
        changes: Vec::new(),
        summary: Map::new(),
    };
    macro_rules! fail {
        ($line:expr, $message:expr) => {
            if errors.len() < 500 {
                errors.push(Problem {
                    line: $line,
                    message: $message.to_string(),
                });
            }
        };
    }
    let mut records = match read_csv(text) {
        Ok(records) => records,
        Err(error) => {
            fail!(None, format!("This is not a valid CSV file: {error}"));
            return empty(errors, warnings);
        }
    };
    records.retain(|record| record.cells.iter().any(|cell| !cell.trim().is_empty()));
    if records.is_empty() {
        fail!(
            None,
            "The file is empty. Download a CSV first, change its prices, and upload it."
        );
        return empty(errors, warnings);
    }
    let header_line = records[0].line;
    let header: Vec<String> = records[0]
        .cells
        .iter()
        .map(|cell| cell.trim().to_lowercase())
        .collect();
    let mut col: HashMap<String, usize> = HashMap::new();
    for (index, name) in header.iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        if col.contains_key(name) {
            fail!(
                Some(header_line),
                format!("The column {name} appears twice.")
            );
        } else {
            col.insert(name.clone(), index);
        }
    }
    let missing: Vec<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|name| !col.contains_key(*name))
        .collect();
    if !missing.is_empty() {
        let verb = if missing.len() > 1 { "are" } else { "is" };
        fail!(
            Some(header_line),
            format!(
                "The first line must name the columns; {} {verb} missing. Expected: {}.",
                missing.join(", "),
                CSV_COLUMNS.join(", ")
            )
        );
        return empty(errors, warnings);
    }
    for name in col.keys() {
        if !CSV_COLUMNS.contains(&name.as_str()) {
            warnings.push(Problem {
                line: Some(header_line),
                message: format!("The column {name} is not used."),
            });
        }
    }
    let data = &records[1..];
    if data.len() > MAX_CSV_ROWS {
        fail!(
            None,
            format!(
                "The file has {} rows; upload at most {} at a time.",
                thousands(data.len()),
                thousands(MAX_CSV_ROWS)
            )
        );
        return empty(errors, warnings);
    }
    if data.is_empty() {
        fail!(None, "The file has a header but no rows.");
        return empty(errors, warnings);
    }
    let get = |record: &CsvRecord, name: &str| -> String {
        col.get(name)
            .and_then(|index| record.cells.get(*index))
            .map(|cell| cell.trim().to_owned())
            .unwrap_or_default()
    };
    let by_id: HashMap<&str, &Priced> = live
        .iter()
        .map(|listing| (listing.store_identifier.as_str(), listing))
        .collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut new_products: Vec<(String, NewProduct)> = Vec::new();
    let mut new_index: HashMap<String, usize> = HashMap::new();
    let mut ignored_warned: HashSet<String> = HashSet::new();
    let mut unchanged = 0usize;
    let mut blank = 0usize;
    let mut big_changes: Vec<(usize, String)> = Vec::new();
    let territory_code = if kind == "apple" {
        Regex::new("^[A-Z]{3}$").expect("static regex")
    } else {
        Regex::new("^[A-Z]{2}$").expect("static regex")
    };
    for record in data {
        let line = record.line;
        let id = get(record, "store_identifier");
        let action = get(record, "action").to_lowercase();
        if id.is_empty() {
            fail!(Some(line), "store_identifier is empty.");
            continue;
        }
        if id.chars().any(|c| c.is_whitespace()) {
            fail!(
                Some(line),
                format!("store_identifier \"{id}\" has a space in it.")
            );
            continue;
        }
        if !action.is_empty() && action != "update" && action != "create" {
            fail!(
                Some(line),
                format!("action \"{action}\" is not one of: create, update, or empty.")
            );
            continue;
        }
        let territory = get(record, "territory").to_uppercase();
        let currency = get(record, "currency").to_uppercase();
        let raw_price = get(record, "price");
        let existing = by_id.get(id.as_str()).copied();

        if action == "create" {
            if existing.is_some() {
                fail!(
                    Some(line),
                    format!(
                        "{id} already exists in {store}. Leave action empty to change its prices."
                    )
                );
                continue;
            }
            let mut product = Map::new();
            product.insert("type".to_owned(), json!(get(record, "type").to_lowercase()));
            let duration = get(record, "duration").to_uppercase();
            product.insert(
                "duration".to_owned(),
                if duration.is_empty() {
                    Value::Null
                } else {
                    json!(duration)
                },
            );
            product.insert(
                "display_name".to_owned(),
                json!(unguard(&get(record, "display_name"))),
            );
            let group = get(record, "group");
            let group = unguard(&group);
            product.insert(
                "group".to_owned(),
                if group.is_empty() {
                    Value::Null
                } else {
                    json!(group)
                },
            );
            if let Some(index) = new_index.get(&id).copied() {
                let known = &new_products[index].1.product;
                for name in ["type", "duration", "display_name", "group"] {
                    let mine = product.get(name).and_then(Value::as_str).unwrap_or("");
                    let theirs = known.get(name).and_then(Value::as_str).unwrap_or("");
                    if !mine.is_empty() && mine != theirs {
                        fail!(
                            Some(line),
                            format!(
                                "{name} \"{mine}\" of {id} conflicts with \"{theirs}\" on line {}.",
                                new_products[index].1.line
                            )
                        );
                    }
                }
            } else {
                let problem = new_product_problem(kind, &id, &product);
                let index = new_products.len();
                new_products.push((id.clone(), NewProduct { line, product }));
                new_index.insert(id.clone(), index);
                if let Some(problem) = problem {
                    fail!(Some(line), problem);
                    continue;
                }
            }
        } else if existing.is_none() {
            let sub = if kind == "play" {
                id.split(':').next().unwrap_or("")
            } else {
                ""
            };
            let hint = if kind == "play"
                && !id.contains(':')
                && live
                    .iter()
                    .any(|listing| listing.store_identifier.starts_with(&format!("{id}:")))
            {
                let named = live
                    .iter()
                    .find(|listing| listing.store_identifier.starts_with(&format!("{id}:")))
                    .map(|listing| listing.store_identifier.as_str())
                    .unwrap_or("");
                format!(
                    " Google Play subscriptions are named subscription:base_plan, such as {named}."
                )
            } else {
                format!(
                    " Check the identifier, or set action to create to add it as a new product{}.",
                    if !sub.is_empty()
                        && live
                            .iter()
                            .any(|listing| listing.store_identifier.starts_with(&format!("{sub}:")))
                    {
                        " (a new base plan of an existing subscription)"
                    } else {
                        ""
                    }
                )
            };
            fail!(
                Some(line),
                format!("{id} is not in {store} for this app.{hint}")
            );
            continue;
        } else if !existing.is_some_and(|listing| listing.editable) {
            let listing = existing.expect("checked");
            fail!(
                Some(line),
                if kind == "play" && listing.item_type == "one_time" {
                    format!(
                        "{id} is a Google Play one-time product. Play Store one-time purchases aren't supported yet; change their prices in Play Console."
                    )
                } else {
                    format!(
                        "{id} cannot be changed with the product editor.{}",
                        listing
                            .note
                            .as_ref()
                            .map(|note| format!(" {note}"))
                            .unwrap_or_default()
                    )
                }
            );
            continue;
        }

        if territory.is_empty() && currency.is_empty() && raw_price.is_empty() {
            if action == "create" {
                fail!(
                    Some(line),
                    format!("{id} needs a territory, currency and price.")
                );
            } else {
                blank += 1;
            }
            continue;
        }
        if !territory_code.is_match(&territory) {
            fail!(
                Some(line),
                format!(
                    "territory \"{}\" is not {}.",
                    get(record, "territory"),
                    if kind == "apple" {
                        "a three-letter App Store territory code such as USA"
                    } else {
                        "a two-letter Google Play region code such as US"
                    }
                )
            );
            continue;
        }
        let Some(territory_currency) = territories.get(&territory) else {
            fail!(
                Some(line),
                format!(
                    "territory {territory} is not {}.",
                    if kind == "apple" {
                        "an App Store territory"
                    } else {
                        "a region Google Play sells in"
                    }
                )
            );
            continue;
        };
        if &currency != territory_currency {
            fail!(
                Some(line),
                if currency.is_empty() {
                    format!("currency is empty; {territory} uses {territory_currency}.")
                } else {
                    format!("The currency of {territory} is {territory_currency}, not {currency}.")
                }
            );
            continue;
        }
        if raw_price.is_empty() {
            if action == "create" {
                fail!(
                    Some(line),
                    format!("price is empty; a new product needs a price in {territory}.")
                );
            } else {
                blank += 1;
                warnings.push(Problem {
                    line: Some(line),
                    message: format!("{id} in {territory} has no price; nothing changes for it."),
                });
            }
            continue;
        }
        let key = format!("{id}|{territory}");
        if let Some(dup) = seen.get(&key) {
            fail!(
                Some(line),
                format!("{id} in {territory} is on lines {dup} and {line}. Keep one of them.")
            );
            continue;
        }
        seen.insert(key, line);
        let price = match parse_price(&raw_price, &currency) {
            Ok(micros) => micros,
            Err(error) => {
                // A price as downloaded is unchanged even when the editor could not write it.
                if action != "create"
                    && existing.is_some_and(|listing| {
                        listing.prices.iter().any(|p| {
                            p.territory == territory
                                && p.amount_micros
                                    == decimal_micros(
                                        raw_price.trim().strip_prefix('$').unwrap_or(&raw_price),
                                    )
                                    .unwrap_or(i64::MIN)
                        })
                    })
                {
                    unchanged += 1;
                    continue;
                }
                fail!(Some(line), error);
                continue;
            }
        };
        if action == "create" {
            let product = new_products
                .get(*new_index.get(&id).expect("new product"))
                .map(|(_, p)| Value::Object(p.product.clone()))
                .unwrap_or(Value::Null);
            changes.push(Change {
                kind: "new_product",
                line,
                store_identifier: id,
                territory,
                currency,
                old_micros: None,
                new_micros: price,
                product: Some(product),
            });
            continue;
        }
        let existing = existing.expect("checked");
        if !ignored_warned.contains(&id) {
            let display_name = get(record, "display_name");
            let item_type = get(record, "type").to_lowercase();
            let duration = get(record, "duration").to_uppercase();
            let group = get(record, "group");
            let candidates: [(&str, String, &str); 4] = [
                (
                    "display_name",
                    unguard(&display_name).to_owned(),
                    existing.display_name.as_deref().unwrap_or(""),
                ),
                ("type", item_type.clone(), existing.item_type.as_str()),
                (
                    "duration",
                    duration.clone(),
                    existing.duration.as_deref().unwrap_or(""),
                ),
                (
                    "group",
                    unguard(&group).to_owned(),
                    existing
                        .group
                        .as_ref()
                        .map(|(_, name)| name.as_str())
                        .unwrap_or(""),
                ),
            ];
            let differs: Vec<&str> = candidates
                .into_iter()
                .filter(|(name, mine, was)| {
                    !mine.is_empty() && mine != was && !(*name == "group" && kind == "play")
                })
                .map(|(name, _, _)| name)
                .collect();
            if !differs.is_empty() {
                ignored_warned.insert(id.clone());
                warnings.push(Problem {
                    line: Some(line),
                    message: format!(
                        "The product editor changes prices only: the new {} of {id} {} ignored. Change {} in {store}.",
                        differs.join(", "),
                        if differs.len() > 1 { "are" } else { "is" },
                        if differs.len() > 1 { "them" } else { "it" }
                    ),
                });
            }
        }
        let current = existing.prices.iter().find(|p| p.territory == territory);
        if current.is_some_and(|p| p.amount_micros == price) {
            unchanged += 1;
            continue;
        }
        if let Some(current) = current
            && current.currency != currency
        {
            fail!(
                Some(line),
                format!(
                    "{id} is priced in {} in {territory}, not {currency}.",
                    current.currency
                )
            );
            continue;
        }
        changes.push(Change {
            kind: "price_change",
            line,
            store_identifier: id.clone(),
            territory: territory.clone(),
            currency: currency.clone(),
            old_micros: current.map(|p| p.amount_micros),
            new_micros: price,
            product: None,
        });
        if kind == "apple"
            && existing.item_type != "subscription"
            && existing
                .base_territory
                .as_deref()
                .is_some_and(|base| base == territory)
        {
            warnings.push(Problem {
                line: Some(line),
                message: format!(
                    "{territory} is the base territory of {id}: Apple also moves its automatic prices in every territory without a manual price."
                ),
            });
        }
        if let Some(current) = current {
            let ratio = price as f64 / current.amount_micros as f64 - 1.0;
            if ratio.abs() > 0.5 {
                let pct = js_round(ratio * 1000.0) / 10.0;
                big_changes.push((
                    line,
                    format!(
                        "{id} in {territory} changes by {}{pct}% ({} → {}). Check it is not a typo.",
                        if pct > 0.0 { "+" } else { "" },
                        micros_text(current.amount_micros, &currency),
                        micros_text(price, &currency)
                    ),
                ));
            }
        }
    }

    if big_changes.len() <= 10 {
        for (line, message) in &big_changes {
            warnings.push(Problem {
                line: Some(*line),
                message: message.clone(),
            });
        }
    } else {
        let lines: Vec<String> = big_changes
            .iter()
            .take(12)
            .map(|(line, _)| line.to_string())
            .collect();
        warnings.push(Problem {
            line: Some(big_changes[0].0),
            message: format!(
                "{} prices change by more than 50% (lines {}{}). Check they are not typos.",
                big_changes.len(),
                lines.join(", "),
                if big_changes.len() > 12 { " …" } else { "" }
            ),
        });
    }

    let mut priced: HashMap<String, usize> = HashMap::new();
    for change in &changes {
        *priced.entry(change.store_identifier.clone()).or_insert(0) += 1;
    }
    let error_lines: HashSet<Option<usize>> = errors.iter().map(|error| error.line).collect();
    for (id, new_product) in &new_products {
        let count = priced.get(id).copied().unwrap_or(0);
        if count == 0 && !error_lines.contains(&Some(new_product.line)) {
            fail!(
                Some(new_product.line),
                format!(
                    "{id} has no price. A new product needs at least one territory with a price."
                )
            );
        }
        let product_type = product_field(&new_product.product, "type").unwrap_or("");
        if count > 0 && product_type == "subscription" && territories.len() > count {
            warnings.push(Problem {
                line: Some(new_product.line),
                message: format!(
                    "{id} gets a price in {count} of {} territories; {} sells it only where it has one.",
                    territories.len(),
                    if kind == "apple" {
                        "the App Store"
                    } else {
                        "Google Play"
                    }
                ),
            });
        }
    }
    if errors.is_empty() && changes.is_empty() {
        fail!(
            None,
            format!(
                "The file changes nothing: every price matches {store}{}.",
                if blank > 0 {
                    format!(" ({blank} rows have no price)")
                } else {
                    String::new()
                }
            )
        );
    }
    let products: HashSet<&str> = changes
        .iter()
        .map(|change| change.store_identifier.as_str())
        .collect();
    let price_changes = changes
        .iter()
        .filter(|change| change.kind == "price_change")
        .count();
    let new_product_prices = changes
        .iter()
        .filter(|change| change.kind == "new_product")
        .count();
    let mut summary = Map::new();
    summary.insert("price_changes".to_owned(), json!(price_changes));
    summary.insert("new_products".to_owned(), json!(new_products.len()));
    summary.insert("new_product_prices".to_owned(), json!(new_product_prices));
    summary.insert("unchanged".to_owned(), json!(unchanged));
    summary.insert("products".to_owned(), json!(products.len()));
    summary.insert("rows".to_owned(), json!(data.len()));
    let valid = errors.is_empty();
    Validation {
        errors,
        warnings,
        changes: if valid { changes } else { Vec::new() },
        summary,
    }
}

/// `Math.round` (half towards +∞) for a finite value.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

// ---- Store context --------------------------------------------------------------------------

/// `priceAccess`: whether FullRevenue can read this app's prices, and why not.
pub(crate) fn price_access(app: &AppCatalogRow) -> (bool, Option<String>) {
    if !PRICE_STORES.contains(&app.app_type.as_str()) {
        return (
            false,
            Some(
                if app.app_type == "test_store" {
                    "Test Store prices are set on each product in FullRevenue."
                } else if app.app_type == "stripe" {
                    "Stripe prices come with the imported web products."
                } else {
                    "This store has no price API FullRevenue reads."
                }
                .to_owned(),
            ),
        );
    }
    if app.app_type == "play_store" {
        return if has_service_account(app) {
            (true, None)
        } else {
            (
                false,
                Some(
                    "Add the app's Play service account JSON to read and change prices.".to_owned(),
                ),
            )
        };
    }
    if connect_key_set(app) {
        return (true, None);
    }
    let credentials = &app.credentials;
    let has_iap = text(credentials.get("subscription_key_id")).is_some()
        || text(credentials.get("key_id")).is_some();
    (
        false,
        Some(format!(
            "Reading and changing App Store prices needs an App Store Connect API team key with the App Manager role (Users and Access → Integrations → App Store Connect API).{}",
            if has_iap {
                " The app's In-App Purchase key only works with the App Store Server API and cannot list or change prices."
            } else {
                ""
            }
        )),
    )
}

fn text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn store_secret_set(app: &AppCatalogRow, field: &str) -> bool {
    crate::setup::store_secret_set(&app.credentials, &app.secret_hints, field)
}

pub(crate) fn connect_key_set(app: &AppCatalogRow) -> bool {
    store_secret_set(app, "app_store_connect_api_key")
        && text(app.credentials.get("app_store_connect_api_key_id")).is_some()
        && text(app.credentials.get("app_store_connect_api_key_issuer")).is_some()
}

pub(crate) fn has_service_account(app: &AppCatalogRow) -> bool {
    store_secret_set(app, "play_service_account_credentials_json")
        || store_secret_set(app, "service_account")
}

/// `readStorePrices`' credential messages (the CSV export, an upload and a refresh read the store
/// before the product editor's own write checks).
pub(crate) fn require_read_prices(app: &AppCatalogRow, kind: &str) -> Result<(), V2Error> {
    if kind == "apple" && !connect_key_set(app) {
        return Err(store_failure(
            "credentials",
            "Reading prices from App Store Connect needs the app's App Store Connect API key: a team key with the App Manager role (.p8 file, key ID and issuer ID). The In-App Purchase key cannot list or change prices.".to_owned(),
            None,
        ));
    }
    if kind == "play" && !has_service_account(app) {
        return Err(store_failure(
            "credentials",
            "Reading prices from Google Play needs the app's service account JSON, with the \"View app information and download bulk reports (read-only)\" permission in Play Console.".to_owned(),
            None,
        ));
    }
    Ok(())
}

/// `requireCredentials`: the exact message when the store's key is missing.
fn require_credentials(app: &AppCatalogRow, kind: &str, writing: bool) -> Result<(), V2Error> {
    if kind == "apple" && !connect_key_set(app) {
        return Err(store_failure(
            "credentials",
            format!(
                "{} prices in App Store Connect needs the app's App Store Connect API key: a team key with the App Manager role (.p8 file, key ID and issuer ID). The In-App Purchase key cannot list or change prices.",
                if writing { "Changing" } else { "Reading" }
            ),
            None,
        ));
    }
    if kind == "play" && !has_service_account(app) {
        return Err(store_failure(
            "credentials",
            format!(
                "{} prices in Google Play needs the app's service account JSON{}.",
                if writing { "Changing" } else { "Reading" },
                if writing {
                    ", with the \"Manage store presence\" permission in Play Console"
                } else {
                    ""
                }
            ),
            None,
        ));
    }
    Ok(())
}

/// `StoreOpError`'s kinds and `v2StoreError`'s statuses.
pub(crate) fn store_failure(
    kind: &'static str,
    message: impl Into<String>,
    param: Option<&str>,
) -> V2Error {
    let message = message.into();
    let (status, error_type) = match kind {
        "not_found" => (StatusCode::NOT_FOUND, "resource_missing"),
        "conflict" => (StatusCode::CONFLICT, "resource_already_exists"),
        "credentials" | "unsupported" => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
        ),
        _ => (StatusCode::UNPROCESSABLE_ENTITY, "store_error"),
    };
    V2Error {
        status,
        kind: error_type,
        message,
        param: param.map(str::to_owned),
        retryable: !matches!(
            kind,
            "not_found" | "conflict" | "credentials" | "unsupported" | "invalid"
        ),
    }
}

fn not_found_app() -> V2Error {
    v2::not_found("App")
}

fn not_found_edit() -> V2Error {
    v2::not_found("Product edit")
}

// ---- Shapes ---------------------------------------------------------------------------------

pub(crate) fn listing_shape(listing: &Priced, product_id: Option<&str>, app_id: &str) -> Value {
    json!({
        "object": "store_listing",
        "app_id": app_id,
        "store_identifier": listing.store_identifier,
        "product_id": product_id,
        "type": listing.item_type,
        "display_name": listing.display_name,
        "duration": listing.duration,
        "store_state": listing.store_state,
        "status": listing.store_state.as_ref().map(|state| state.to_lowercase()),
        "group": listing.group.as_ref().map(|(id, name)| json!({"id": id, "name": name})),
        "store_id": listing.store_ref,
        "price": match (listing.base_price_micros, listing.base_currency.as_ref()) {
            (Some(amount), Some(currency)) => json!({"amount_micros": amount, "currency": currency, "territory": listing.base_territory}),
            _ => Value::Null,
        },
        "prices": listing.prices.iter().map(|price| json!({"territory": price.territory, "currency": price.currency, "amount_micros": price.amount_micros})).collect::<Vec<_>>(),
        "editable": listing.editable,
        "note": listing.note,
        "refreshed_at": listing.refreshed_at.timestamp_millis(),
    })
}

pub(crate) fn sync_shape(app: &AppCatalogRow, sync: Option<&db::CachedSyncRow>) -> Value {
    let (can_read, reason) = price_access(app);
    json!({
        "object": "store_price_sync",
        "app_id": app.id,
        "store": app.app_type,
        "can_read_prices": can_read,
        "reason": reason,
        "status": sync.map(|sync| sync.status.as_str()).unwrap_or("never"),
        "error": sync.and_then(|sync| sync.error.clone()),
        "item_count": sync.map(|sync| sync.item_count).unwrap_or(0),
        "refreshed_at": sync.map(|sync| sync.refreshed_at.timestamp_millis()),
    })
}

fn row_shape(row: &ProductEditLineRow) -> Value {
    let change_percent = row.old_micros.map(|old| {
        if old == 0 {
            Value::Null
        } else {
            json!(js_round((row.new_micros as f64 / old as f64 - 1.0) * 1000.0) / 10.0)
        }
    });
    json!({
        "object": "product_edit_row",
        "idx": row.idx,
        "kind": row.kind,
        "line": row.line,
        "store_identifier": row.store_identifier,
        "territory": row.territory,
        "currency": row.currency,
        "old_amount_micros": row.old_micros,
        "new_amount_micros": row.new_micros,
        "change_percent": change_percent.unwrap_or(Value::Null),
        "product": row.product,
        "status": row.status,
        "error": row.error,
        "attempts": row.attempts,
        "updated_at": row.updated_at.map(|at| at.timestamp_millis()),
    })
}

fn counts_of(rows: &[ProductEditLineRow]) -> Value {
    let count = |status: &str| rows.iter().filter(|row| row.status == status).count();
    json!({
        "pending": count("pending"),
        "succeeded": count("succeeded"),
        "failed": count("failed"),
    })
}

#[allow(clippy::too_many_arguments)]
fn edit_shape(
    edit: &ProductEditRow,
    rows: Option<&[ProductEditLineRow]>,
    created_by_email: Option<&str>,
    with_email: bool,
) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("product_edit"));
    out.insert("id".to_owned(), json!(edit.id));
    out.insert("app_id".to_owned(), json!(edit.app_id));
    out.insert("store".to_owned(), json!(edit.store));
    out.insert("status".to_owned(), json!(edit.status));
    out.insert("file_name".to_owned(), json!(edit.file_name));
    out.insert(
        "created_at".to_owned(),
        json!(edit.created_at.timestamp_millis()),
    );
    out.insert(
        "updated_at".to_owned(),
        json!(edit.updated_at.timestamp_millis()),
    );
    out.insert(
        "committed_at".to_owned(),
        match edit.committed_at {
            Some(at) => json!(at.timestamp_millis()),
            None => Value::Null,
        },
    );
    out.insert("created_by".to_owned(), json!(edit.created_by));
    out.insert("errors".to_owned(), edit.errors.clone());
    out.insert("warnings".to_owned(), edit.warnings.clone());
    out.insert("summary".to_owned(), edit.summary.clone());
    out.insert("options".to_owned(), edit.options.clone());
    if let Some(rows) = rows {
        out.insert("results".to_owned(), counts_of(rows));
        out.insert(
            "rows".to_owned(),
            Value::Array(rows.iter().map(row_shape).collect()),
        );
    }
    if with_email {
        // The list and detail routes always add the uploader's email (possibly null).
        out.insert("created_by_email".to_owned(), json!(created_by_email));
    }
    Value::Object(out)
}

// ---- Bodies ---------------------------------------------------------------------------------

/// One validated `Upload` body.
struct Upload {
    app_id: String,
    file_name: Option<String>,
    csv: String,
    preserve_current_price: Option<bool>,
}

const UPLOAD_KEYS: [&str; 4] = ["app_id", "file_name", "csv", "preserve_current_price"];

fn parse_upload(body: &Value) -> Result<Upload, V2Error> {
    let Value::Object(object) = body else {
        return Err(zod_type_error(body, "object", ""));
    };
    let app_id = match object.get("app_id") {
        Some(Value::String(value)) if !value.is_empty() => value.clone(),
        Some(Value::String(_)) => {
            return Err(zod_issue(
                "app_id",
                "Too small: expected string to have >=1 characters",
            ));
        }
        Some(other) => return Err(zod_type_error(other, "string", "app_id")),
        None => {
            return Err(zod_issue(
                "app_id",
                "Invalid input: expected string, received undefined",
            ));
        }
    };
    let file_name = match object.get("file_name") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let value = value.trim();
            if utf16_len(value) > 200 {
                return Err(zod_issue(
                    "file_name",
                    "Too big: expected string to have <=200 characters",
                ));
            }
            Some(value.to_owned())
        }
        Some(other) => return Err(zod_type_error(other, "string", "file_name")),
    };
    let csv = match object.get("csv") {
        Some(Value::String(value)) if !value.is_empty() => {
            if value.len() > MAX_CSV_BYTES {
                return Err(V2Error::param(
                    format!(
                        "csv: the file is larger than {} MB.",
                        MAX_CSV_BYTES / 1_000_000
                    ),
                    "csv",
                ));
            }
            value.clone()
        }
        Some(Value::String(_)) => {
            return Err(V2Error::param("csv: the file is empty.", "csv"));
        }
        Some(other) => return Err(zod_type_error(other, "string", "csv")),
        None => {
            return Err(zod_issue(
                "csv",
                "Invalid input: expected string, received undefined",
            ));
        }
    };
    let preserve_current_price = match object.get("preserve_current_price") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => return Err(zod_type_error(other, "boolean", "preserve_current_price")),
    };
    for key in object.keys() {
        if !UPLOAD_KEYS.contains(&key.as_str()) {
            return Err(zod_issue(
                key,
                "Unrecognized key: this field is not part of the upload",
            ));
        }
    }
    Ok(Upload {
        app_id,
        file_name,
        csv,
        preserve_current_price,
    })
}

fn parse_options(body: &Value) -> Result<bool, V2Error> {
    let Value::Object(object) = body else {
        return Err(zod_type_error(body, "object", ""));
    };
    match object.get("preserve_current_price") {
        Some(Value::Bool(value)) => Ok(*value),
        Some(other) => Err(zod_type_error(other, "boolean", "preserve_current_price")),
        None => Err(zod_issue(
            "preserve_current_price",
            "Invalid input: expected boolean, received undefined",
        )),
    }
}

fn zod_type_error(value: &Value, expected: &str, path: &str) -> V2Error {
    let received = crate::v2::zod_type(value);
    v2::zod_issue(
        path,
        format!("Invalid input: expected {expected}, received {received}"),
    )
}

fn zod_issue(path: &str, message: impl Into<String>) -> V2Error {
    let message = message.into();
    V2Error::param(
        format!("{}: {message}", if path.is_empty() { "body" } else { path }),
        if path.is_empty() { "body" } else { path },
    )
}

// ---- Cached listings ------------------------------------------------------------------------

fn priced_listings(rows: &[CachedListingRow]) -> Vec<Priced> {
    rows.iter().map(priced).collect()
}

fn territories_of(live: &[Priced]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for listing in live {
        for price in &listing.prices {
            map.entry(price.territory.clone())
                .or_insert_with(|| price.currency.clone());
        }
    }
    map
}

/// Reads the cached prices of one app. The TypeScript refreshes them from the store first; this port
/// keeps the cached rows (the block report's gap).
async fn read_prices(client: &fr_db::Client, app: &AppCatalogRow) -> Result<Vec<Priced>, V2Error> {
    let kind = store_kind(&app.app_type).ok_or_else(|| {
        store_failure(
            "unsupported",
            format!(
                "The product editor works with App Store and Google Play apps; this is a {} app.",
                app.app_type
            ),
            None,
        )
    })?;
    require_read_prices(app, kind)?;
    let rows = db::cached_listings(client, &app.project_id, Some(&app.id)).await?;
    Ok(priced_listings(&rows))
}

// ---- Routes ---------------------------------------------------------------------------------

async fn store_prices(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match store_prices_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn store_prices_answer(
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
        "project_configuration:products:read",
    )
    .await?;
    let app_id = crate::v2::first(query, "app_id").unwrap_or("");
    let app = if app_id.is_empty() {
        None
    } else {
        Some(
            db::app(&client, project_id, app_id)
                .await?
                .ok_or_else(not_found_app)?,
        )
    };
    let filter = app.as_ref().map(|app| app.id.as_str());
    let rows = db::cached_listings(&client, project_id, filter).await?;
    let syncs = db::cached_syncs(&client, project_id, filter).await?;
    let apps: Vec<AppCatalogRow> = fr_db::catalog_v2::apps(&client, project_id)
        .await?
        .into_iter()
        .filter(|app| PRICE_STORES.contains(&app.app_type.as_str()))
        .filter(|app| app_id.is_empty() || app.id == app_id)
        .collect();
    let app_ids: Vec<String> = rows.iter().map(|row| row.app_id.clone()).collect();
    let mut unique = app_ids.clone();
    unique.sort();
    unique.dedup();
    let catalog: HashMap<String, String> = db::catalog_product_ids(&client, project_id, &unique)
        .await?
        .into_iter()
        .map(|(app_id, store_identifier, id)| (format!("{app_id}|{store_identifier}"), id))
        .collect();
    let by_sync: HashMap<&str, &db::CachedSyncRow> = syncs
        .iter()
        .map(|sync| (sync.app_id.as_str(), sync))
        .collect();
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let listing = priced(row);
            let product_id = catalog
                .get(&format!("{}|{}", row.app_id, row.store_identifier))
                .map(String::as_str);
            listing_shape(&listing, product_id, &row.app_id)
        })
        .collect();
    let body = list_of(uri, query, items, None);
    let mut body = body;
    body["apps"] = Value::Array(
        apps.iter()
            .map(|app| sync_shape(app, by_sync.get(app.id.as_str()).copied()))
            .collect(),
    );
    drop(client);
    Ok(body)
}

async fn store_products_export(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match store_products_export_answer(&state, &project_id, &app_id, &headers, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn store_products_export_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Response, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read",
    )
    .await?;
    let app = db::app(&client, project_id, app_id)
        .await?
        .ok_or_else(not_found_app)?;
    let all = crate::v2::first(query, "all") == Some("true");
    let ids: Vec<String> = query
        .iter()
        .filter(|(key, _)| key == "store_identifiers")
        .flat_map(|(_, value)| value.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();
    if !all && ids.is_empty() {
        return Err(V2Error::param(
            "Choose products: store_identifiers=a,b or all=true.",
            "store_identifiers",
        ));
    }
    let mut unique: Vec<String> = ids.clone();
    unique.sort();
    unique.dedup();
    if unique.len() > 2000 {
        return Err(V2Error::param(
            "At most 2,000 store_identifiers at a time.",
            "store_identifiers",
        ));
    }
    let items = read_prices(&client, &app).await?;
    let set: Option<BTreeSet<String>> = if all {
        None
    } else {
        Some(unique.iter().cloned().collect())
    };
    if let Some(set) = &set {
        let unknown: Vec<&str> = set
            .iter()
            .filter(|id| !items.iter().any(|item| &item.store_identifier == *id))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            return Err(store_failure(
                "invalid",
                format!(
                    "Not in {} for this app: {}{}.",
                    store_name(store_kind(&app.app_type).expect("checked")),
                    unknown
                        .iter()
                        .take(5)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(", "),
                    if unknown.len() > 5 {
                        format!(" and {} more", unknown.len() - 5)
                    } else {
                        String::new()
                    }
                ),
                Some("store_identifiers"),
            ));
        }
        let blocked: Vec<&str> = items
            .iter()
            .filter(|item| set.contains(&item.store_identifier) && !item.editable)
            .map(|item| item.store_identifier.as_str())
            .collect();
        if !blocked.is_empty() {
            return Err(store_failure(
                "invalid",
                format!(
                    "{} cannot be edited here{}.",
                    blocked.join(", "),
                    if store_kind(&app.app_type) == Some("play") {
                        ": Play Store one-time purchases aren't supported yet"
                    } else {
                        ""
                    }
                ),
                Some("store_identifiers"),
            ));
        }
    }
    let (csv, _products, _rows) = build_csv(&items, set.as_ref());
    let slug = {
        let mut slug: String = app
            .name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        while slug.contains("--") {
            slug = slug.replace("--", "-");
        }
        let slug = slug.trim_matches('-').to_owned();
        if slug.is_empty() {
            "app".to_owned()
        } else {
            slug
        }
    };
    let kind = store_kind(&app.app_type);
    let name = format!(
        "{slug}-{}-products-{}.csv",
        if kind == Some("apple") {
            "app-store"
        } else {
            "play-store"
        },
        request_now(state).date_naive()
    );
    let headers = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
        (
            header::HeaderName::from_static("x-product-count"),
            _products.to_string(),
        ),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    drop(client);
    let mut response = csv.into_response();
    for (key, value) in headers {
        if let Ok(value) = axum::http::HeaderValue::from_str(&value) {
            response.headers_mut().insert(key, value);
        }
    }
    Ok(response)
}

async fn edits_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match edits_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edits_list_answer(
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
        "project_configuration:products:read",
    )
    .await?;
    let app_id = crate::v2::first(query, "app_id").unwrap_or("");
    if !app_id.is_empty() {
        db::app(&client, project_id, app_id)
            .await?
            .ok_or_else(not_found_app)?;
    }
    let filter = if app_id.is_empty() {
        None
    } else {
        Some(app_id)
    };
    let edits = db::product_edits(&client, project_id, filter).await?;
    let creator_ids: Vec<String> = edits
        .iter()
        .filter_map(|edit| edit.created_by.clone())
        .filter(|id| id.starts_with("usr_"))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let emails: HashMap<String, String> = db::user_emails(&client, &creator_ids)
        .await?
        .into_iter()
        .collect();
    let ids: Vec<String> = edits.iter().map(|edit| edit.id.clone()).collect();
    let rows = db::product_edit_status_counts(&client, &ids).await?;
    let mut counts: HashMap<String, (i64, i64, i64)> = HashMap::new();
    for (edit_id, status, n) in rows {
        let entry = counts.entry(edit_id).or_insert((0, 0, 0));
        match status.as_str() {
            "pending" => entry.0 += n,
            "succeeded" => entry.1 += n,
            "failed" => entry.2 += n,
            _ => {}
        }
    }
    let items: Vec<Value> = edits
        .iter()
        .map(|edit| {
            let (pending, succeeded, failed) = counts.get(&edit.id).copied().unwrap_or((0, 0, 0));
            let mut shape = edit_shape(
                edit,
                None,
                edit.created_by
                    .as_ref()
                    .and_then(|id| emails.get(id))
                    .map(String::as_str),
                true,
            );
            shape["results"] =
                json!({"pending": pending, "succeeded": succeeded, "failed": failed});
            shape
        })
        .collect();
    let body = list_of(uri, query, items, None);
    drop(client);
    Ok(body)
}

async fn edit_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match edit_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edit_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let content_length: usize = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0);
    if content_length > 2 * MAX_CSV_BYTES + 10_000 {
        return Err(V2Error::param(
            format!(
                "csv: the file is larger than {} MB.",
                MAX_CSV_BYTES / 1_000_000
            ),
            "csv",
        ));
    }
    let client = database(state).await?;
    let principal = crate::v2::authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read_write",
    )
    .await?;
    let upload = parse_upload(&read_json(body)?)?;
    let app = db::app(&client, project_id, &upload.app_id)
        .await?
        .ok_or_else(|| V2Error::param("app_id does not match an app in this project.", "app_id"))?;
    let items = read_prices(&client, &app).await?;
    let territories = territories_of(&items);
    let kind = store_kind(&app.app_type).expect("checked");
    let validation = validate_file(kind, &upload.csv, &items, &territories);
    let now = request_now(state);
    let bytes = crate::apps::random_bytes()?;
    let id = fr_core::ids::new_id("pedit", 14, &bytes);
    let file_name = if upload.file_name.as_deref().unwrap_or("").is_empty() {
        "products.csv".to_owned()
    } else {
        upload.file_name.clone().unwrap_or_default()
    };
    let file_name = file_name.chars().take(200).collect::<String>();
    let errors = Value::Array(validation.errors.iter().map(Problem::to_value).collect());
    let warnings = Value::Array(
        validation
            .warnings
            .iter()
            .take(500)
            .map(Problem::to_value)
            .collect(),
    );
    let options = if kind == "apple" {
        json!({"preserve_current_price": upload.preserve_current_price.unwrap_or(true)})
    } else {
        json!({})
    };
    let status = if validation.errors.is_empty() {
        "ready"
    } else {
        "invalid"
    };
    let lines: Vec<NewProductEditLine<'_>> = validation
        .changes
        .iter()
        .enumerate()
        .map(|(index, change)| NewProductEditLine {
            idx: index as i32,
            kind: change.kind,
            line: Some(change.line as i32),
            store_identifier: &change.store_identifier,
            territory: &change.territory,
            currency: &change.currency,
            old_micros: change.old_micros,
            new_micros: change.new_micros,
            product: change.product.as_ref(),
        })
        .collect();
    let created_by = match &principal {
        Principal::User { user_id, .. } => Some(user_id.as_str()),
        Principal::Key { id, .. } => Some(id.as_str()),
    };
    let created = Value::Object(Map::new());
    db::insert_product_edit(
        &client,
        &NewProductEdit {
            id: &id,
            project_id,
            app_id: &app.id,
            store: &app.app_type,
            status,
            file_name: &file_name,
            csv: &upload.csv,
            errors: &errors,
            warnings: &warnings,
            summary: &Value::Object(validation.summary),
            options: &options,
            created_by,
            now,
        },
        &lines,
    )
    .await?;
    let edit = db::product_edit(&client, project_id, &id)
        .await?
        .ok_or_else(|| V2Error::internal("the product edit vanished after insert"))?;
    let rows = db::product_edit_rows(&client, &id).await?;
    let _ = created;
    drop(client);
    Ok(edit_shape(&edit, Some(&rows), None, false))
}

async fn edit_detail(
    State(state): State<AppState>,
    Path((project_id, edit_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match edit_detail_answer(&state, &project_id, &edit_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edit_detail_answer(
    state: &AppState,
    project_id: &str,
    edit_id: &str,
    headers: &HeaderMap,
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
    let edit = db::product_edit(&client, project_id, edit_id)
        .await?
        .ok_or_else(not_found_edit)?;
    let rows = db::product_edit_rows(&client, &edit.id).await?;
    let email = match &edit.created_by {
        Some(id) if id.starts_with("usr_") => db::user_emails(&client, std::slice::from_ref(id))
            .await?
            .into_iter()
            .next()
            .map(|(_, email)| email),
        _ => None,
    };
    drop(client);
    Ok(edit_shape(&edit, Some(&rows), email.as_deref(), true))
}

async fn edit_options(
    State(state): State<AppState>,
    Path((project_id, edit_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match edit_options_answer(&state, &project_id, &edit_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edit_options_answer(
    state: &AppState,
    project_id: &str,
    edit_id: &str,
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
    let edit = db::product_edit(&client, project_id, edit_id)
        .await?
        .ok_or_else(not_found_edit)?;
    let preserve = parse_options(&read_json(body)?)?;
    if edit.status != "ready" {
        return Err(state_conflict(
            "Options can only change before the edit is committed.",
        ));
    }
    if store_kind(&edit.store) != Some("apple") {
        return Err(V2Error::param(
            "preserve_current_price applies to App Store subscriptions only.",
            "preserve_current_price",
        ));
    }
    let mut options = edit.options.as_object().cloned().unwrap_or_default();
    options.insert("preserve_current_price".to_owned(), json!(preserve));
    let now = request_now(state);
    let row = db::update_product_edit_options(&client, &edit.id, &Value::Object(options), now)
        .await?
        .ok_or_else(|| state_conflict("Options can only change before the edit is committed."))?;
    let rows = db::product_edit_rows(&client, &row.id).await?;
    drop(client);
    Ok(edit_shape(&row, Some(&rows), None, false))
}

fn state_conflict(message: &str) -> V2Error {
    V2Error {
        status: StatusCode::CONFLICT,
        kind: "invalid_request",
        message: message.to_owned(),
        param: None,
        retryable: false,
    }
}

async fn edit_discard(
    State(state): State<AppState>,
    Path((project_id, edit_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match edit_discard_answer(&state, &project_id, &edit_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edit_discard_answer(
    state: &AppState,
    project_id: &str,
    edit_id: &str,
    headers: &HeaderMap,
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
    let edit = db::product_edit(&client, project_id, edit_id)
        .await?
        .ok_or_else(not_found_edit)?;
    let not_committed = || {
        state_conflict(
            "Only an edit that was not committed can be discarded; committed rows stay in the history.",
        )
    };
    if edit.status != "ready" && edit.status != "invalid" {
        return Err(not_committed());
    }
    let now = request_now(state);
    if !db::delete_product_edit(&client, &edit.id, now).await? {
        return Err(not_committed());
    }
    drop(client);
    Ok(json!({
        "object": "product_edit",
        "id": edit.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn edit_commit(
    State(state): State<AppState>,
    Path((project_id, edit_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match commit_answer(state, project_id, edit_id, headers, false).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn edit_retry(
    State(state): State<AppState>,
    Path((project_id, edit_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match commit_answer(state, project_id, edit_id, headers, true).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn commit_answer(
    state: AppState,
    project_id: String,
    edit_id: String,
    headers: HeaderMap,
    retry: bool,
) -> Result<Value, V2Error> {
    let client = database(&state).await?;
    authorize(
        &client,
        &state,
        &headers,
        &project_id,
        "project_configuration:products:read_write",
    )
    .await?;
    let edit = db::product_edit(&client, &project_id, &edit_id)
        .await?
        .ok_or_else(not_found_edit)?;
    if retry {
        let rows = db::product_edit_rows(&client, &edit.id).await?;
        if !rows.iter().any(|row| row.status == "failed") {
            return Err(state_conflict(
                "No row failed, so there is nothing to retry.",
            ));
        }
    }
    let app = db::app(&client, &project_id, &edit.app_id)
        .await?
        .ok_or_else(|| store_failure("not_found", "The edit's app was deleted.", None))?;
    let kind = store_kind(&app.app_type).ok_or_else(|| {
        store_failure(
            "unsupported",
            format!(
                "The product editor works with App Store and Google Play apps; this is a {} app.",
                app.app_type
            ),
            None,
        )
    })?;
    if !db::COMMITTABLE.contains(&edit.status.as_str()) {
        return Err(state_conflict(&match edit.status.as_str() {
            "invalid" => "This file has errors. Fix them and upload it again.".to_owned(),
            "committed" => "This edit is already committed.".to_owned(),
            status => format!("This edit is {status} and cannot be committed."),
        }));
    }
    require_credentials(&app, kind, true)?;
    let now = request_now(&state);
    let lock_until = now + chrono::Duration::milliseconds(120_000);
    match db::lock_product_edit_commit(&client, &edit.id, &edit.app_id, lock_until, now).await? {
        Ok(locked) => {
            // The store key is sealed; a key this server cannot open releases the lock and fails
            // the call (the TypeScript's `openForStore`).
            let opened = match crate::store_secrets::with_store_secrets(&state, app) {
                Ok(opened) => opened,
                Err(error) => {
                    db::release_product_edit_commit(&client, &locked.id, &edit.status, now).await?;
                    return Err(V2Error::internal(error.to_string()));
                }
            };
            if retry {
                // `resetFailedRows`: a retry sends every failed row again.
                db::reset_failed_rows(&client, &locked.id, now).await?;
            }
            let kind = kind.to_owned();
            // The deployment's store client: without one nothing can be written (the TypeScript
            // always has `fetch`). The rows stay pending and the call fails loudly.
            let backend = match kind.as_str() {
                "apple" => {
                    let Some(credentials) =
                        fr_stores::apple::connect::connect_credentials(&opened.credentials)
                    else {
                        db::release_product_edit_commit(&client, &locked.id, &edit.status, now)
                            .await?;
                        return Err(V2Error::internal(
                            "The app's App Store Connect API key could not be read.",
                        ));
                    };
                    match crate::apple_client::connect_client(&state, credentials) {
                        Some(api) => CommitBackend::Apple(api),
                        None => {
                            db::release_product_edit_commit(&client, &locked.id, &edit.status, now)
                                .await?;
                            return Err(V2Error::internal(
                                "No App Store Connect transport is configured for this deployment.",
                            ));
                        }
                    }
                }
                _ => {
                    if state.play_gateway().is_none() || state.play_tokens().is_none() {
                        db::release_product_edit_commit(&client, &locked.id, &edit.status, now)
                            .await?;
                        return Err(V2Error::internal(
                            "No Google Play transport is configured for this deployment.",
                        ));
                    }
                    match crate::google_client::PlayReader::for_catalog_app(&state, &opened).await {
                        Ok(reader) => CommitBackend::Play(reader),
                        Err(error) => CommitBackend::PlayUnavailable(error),
                    }
                }
            };
            run_commit(&state, &client, &opened, &locked, &kind, backend, now).await
        }
        Err(CommitLockError::AppLocked) => Err(V2Error::locked(
            "Another product file of this app is being committed right now. Wait for it to finish.",
        )),
        Err(CommitLockError::EditLocked) => Err(V2Error::locked(
            "This edit is being committed right now. Wait for it to finish.",
        )),
        Err(CommitLockError::NotCommittable) => Err(state_conflict(
            "This edit is being committed right now. Wait for it to finish.",
        )),
    }
}

// ---- Commit: the store writes -------------------------------------------------------------

/// `COMMIT_BUDGET_MS`: after this, no new store write starts and the remaining rows stay pending
/// for the next commit call.
const COMMIT_BUDGET_MS: u64 = 20_000;

/// The store client a commit runs on.
enum CommitBackend {
    Apple(AppStoreConnectApi<crate::apple_client::GatewayTransport>),
    Play(crate::google_client::PlayReader),
    /// The app's Play service account could not be turned into a client (the token source failed):
    /// every row fails with its message, like the TypeScript's `getSubscription` would.
    PlayUnavailable(GoogleApiError),
}

/// One row's result. `None` means the row was not attempted (the budget ran out) and stays pending.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    ok: bool,
    error: Option<String>,
    note: Option<String>,
    /// The store already had this price: audited as "unchanged", not "succeeded" (the audit log
    /// middleware is a v2-wide gap).
    #[allow(dead_code)]
    unchanged: bool,
}

impl Outcome {
    fn succeeded() -> Self {
        Self {
            ok: true,
            error: None,
            note: None,
            unchanged: false,
        }
    }

    fn unchanged(note: &str) -> Self {
        Self {
            ok: true,
            error: None,
            note: Some(note.to_owned()),
            unchanged: true,
        }
    }

    fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            note: None,
            unchanged: false,
        }
    }
}

/// Why one product's rows could not all finish (`commitApple` / `commitPlay`'s throws).
enum CommitStoreError {
    /// The time budget ran out between two store calls: the group's rows stay pending.
    OutOfTime,
    /// The store refused the key: the commit stops; `done` keeps the outcomes of the rows written
    /// before the refusal (`FatalStoreError`).
    Fatal {
        message: String,
        done: Vec<Option<Outcome>>,
    },
    /// The store refused one request: every row of the group fails with this message.
    Failed(String),
}

impl CommitStoreError {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

/// `commitEdit`'s run after the lock: groups the pending rows, writes them product by product,
/// records every outcome and closes the edit.
async fn run_commit(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    edit: &ProductEditRow,
    kind: &str,
    mut backend: CommitBackend,
    now: chrono::DateTime<Utc>,
) -> Result<Value, V2Error> {
    let mut created = created_map(&edit.created);
    let pending: Vec<ProductEditLineRow> = db::product_edit_rows(client, &edit.id)
        .await?
        .into_iter()
        .filter(|row| row.status == "pending")
        .collect();
    // The TypeScript's `Map<string, EditLineRow[]>`: products in the order their first row appears.
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    for (position, row) in pending.iter().enumerate() {
        let key = if kind == "play" {
            row.store_identifier
                .split(':')
                .next()
                .unwrap_or(&row.store_identifier)
                .to_owned()
        } else {
            row.store_identifier.clone()
        };
        match group_of.get(&key) {
            Some(&slot) => groups[slot].1.push(position),
            None => {
                group_of.insert(key.clone(), groups.len());
                groups.push((key, vec![position]));
            }
        }
    }
    let deadline = Instant::now() + std::time::Duration::from_millis(COMMIT_BUDGET_MS);
    let mut price_points: BTreeMap<String, Vec<PricePoint>> = BTreeMap::new();
    let mut fatal: Option<String> = None;
    if let CommitBackend::PlayUnavailable(error) = &backend {
        // No access token: every row fails with the store's message.
        fatal = Some(play_error_message(error));
    }
    for (key, positions) in &groups {
        if Instant::now() > deadline {
            break;
        }
        let rows: Vec<&ProductEditLineRow> = positions.iter().map(|&slot| &pending[slot]).collect();
        if let Some(message) = &fatal {
            let outcomes: Vec<Option<Outcome>> = rows
                .iter()
                .map(|_| Some(Outcome::failed(message)))
                .collect();
            finish_rows(client, edit, &rows, &outcomes, now).await?;
            continue;
        }
        let outcomes = match &mut backend {
            CommitBackend::Apple(api) => {
                commit_apple(
                    state,
                    client,
                    app,
                    edit,
                    &mut created,
                    &mut price_points,
                    deadline,
                    api,
                    &rows,
                )
                .await
            }
            CommitBackend::Play(reader) => {
                commit_play(
                    client,
                    app,
                    edit,
                    now,
                    &mut created,
                    reader.api(),
                    reader.auth(),
                    key,
                    &rows,
                )
                .await
            }
            CommitBackend::PlayUnavailable(_) => unreachable!("handled by `fatal`"),
        };
        match outcomes {
            Ok(outcomes) => {
                finish_rows(client, edit, &rows, &outcomes, now).await?;
            }
            Err(CommitStoreError::OutOfTime) => break,
            Err(CommitStoreError::Fatal { message, done }) => {
                let outcomes: Vec<Option<Outcome>> = rows
                    .iter()
                    .enumerate()
                    .map(|(position, _)| {
                        done.get(position)
                            .cloned()
                            .flatten()
                            .or_else(|| Some(Outcome::failed(message.clone())))
                    })
                    .collect();
                finish_rows(client, edit, &rows, &outcomes, now).await?;
                fatal = Some(message);
            }
            Err(CommitStoreError::Failed(message)) => {
                let outcomes: Vec<Option<Outcome>> = rows
                    .iter()
                    .map(|_| Some(Outcome::failed(message.clone())))
                    .collect();
                finish_rows(client, edit, &rows, &outcomes, now).await?;
            }
        }
    }
    let all = db::product_edit_rows(client, &edit.id).await?;
    let left = all.iter().filter(|row| row.status == "pending").count();
    let ok = all.iter().filter(|row| row.status == "succeeded").count();
    let failed = all.iter().filter(|row| row.status == "failed").count();
    let status = if left > 0 {
        "committing"
    } else if failed > 0 && ok > 0 {
        "partially_committed"
    } else if failed > 0 {
        "failed"
    } else {
        "committed"
    };
    let end = crate::v2::request_now(state);
    let created_value = created_value(&created);
    db::finish_product_edit_commit(
        client,
        &edit.id,
        status,
        &created_value,
        (left == 0).then_some(end),
        end,
    )
    .await?;
    // The cache shows what the store has now (best effort: the commit already happened).
    if left == 0 {
        let _ = crate::store_products::refresh_store_prices(state, client, app).await;
    }
    let edit = db::product_edit(client, &edit.project_id, &edit.id)
        .await?
        .ok_or_else(not_found_edit)?;
    let rows = db::product_edit_rows(client, &edit.id).await?;
    Ok(edit_shape(&edit, Some(&rows), None, false))
}

/// `ctx.created`: the store ids this edit already made, keyed by store identifier.
fn created_map(value: &Value) -> BTreeMap<String, String> {
    match value {
        Value::Object(map) => map
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
            .collect(),
        _ => BTreeMap::new(),
    }
}

fn created_value(created: &BTreeMap<String, String>) -> Value {
    Value::Object(
        created
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect(),
    )
}

/// `finish`: one row's status and error, and the audit entry (the audit log middleware is a
/// v2-wide gap recorded in [`crate::v2`]).
async fn finish_rows(
    client: &fr_db::Client,
    edit: &ProductEditRow,
    rows: &[&ProductEditLineRow],
    outcomes: &[Option<Outcome>],
    now: chrono::DateTime<Utc>,
) -> Result<(), V2Error> {
    for (position, row) in rows.iter().enumerate() {
        let Some(outcome) = outcomes.get(position).and_then(Option::as_ref) else {
            continue;
        };
        let status = if outcome.ok { "succeeded" } else { "failed" };
        let error = if outcome.ok {
            outcome.note.clone()
        } else {
            Some(
                outcome
                    .error
                    .clone()
                    .unwrap_or_else(|| "Failed.".to_owned()),
            )
        };
        let error = error.map(|message| slice_utf16(&message, 2000));
        db::set_product_edit_line_outcome(
            client,
            &edit.id,
            row.idx,
            status,
            error.as_deref(),
            row.attempts + 1,
            now,
        )
        .await?;
    }
    Ok(())
}

/// `productCreated`: keeps the store id on the edit, adds the product to the catalog and audits
/// it (the audit entry is part of the v2-wide audit gap).
#[allow(clippy::too_many_arguments)]
async fn product_created(
    client: &fr_db::Client,
    app: &AppCatalogRow,
    edit_id: &str,
    now: chrono::DateTime<Utc>,
    created: &mut BTreeMap<String, String>,
    store_identifier: &str,
    store_id: &str,
    product: &Value,
) -> Result<(), V2Error> {
    created.insert(store_identifier.to_owned(), store_id.to_owned());
    db::set_product_edit_created(client, edit_id, &created_value(created)).await?;
    let product_type = product
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("subscription");
    let display_name = product.get("display_name").and_then(Value::as_str);
    let duration = if product_type == "subscription" {
        product.get("duration").and_then(Value::as_str)
    } else {
        None
    };
    let random = crate::apps::random_bytes()?;
    let product_id = fr_core::ids::new_id("prod", 14, &random);
    db::insert_catalog_product(
        client,
        &product_id,
        &app.project_id,
        &app.id,
        store_identifier,
        product_type,
        display_name,
        duration,
        now,
    )
    .await?;
    Ok(())
}

/// `jsSlice` for a UTF-16 length cap (`String.prototype.slice(0, max)` counts code units).
fn slice_utf16(value: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for character in value.chars() {
        let width = character.len_utf16();
        if used + width > max {
            break;
        }
        used += width;
        out.push(character);
    }
    out
}

// ---- Commit: App Store Connect -------------------------------------------------------------

/// `ASC_PERIOD`.
fn apple_period(duration: Option<&str>) -> &'static str {
    match duration {
        Some("P1W") => "ONE_WEEK",
        Some("P2M") => "TWO_MONTHS",
        Some("P3M") => "THREE_MONTHS",
        Some("P6M") => "SIX_MONTHS",
        Some("P1Y") => "ONE_YEAR",
        _ => "ONE_MONTH",
    }
}

/// `ASC_IAP`.
fn apple_iap_type(product_type: Option<&str>) -> &'static str {
    match product_type {
        Some("consumable") => "CONSUMABLE",
        Some("non_renewing_subscription") => "NON_RENEWING_SUBSCRIPTION",
        _ => "NON_CONSUMABLE",
    }
}

/// `storeMessage` for App Store Connect.
fn apple_error_message(error: &ConnectError) -> String {
    if error.kind == ConnectErrorKind::Credentials {
        let status = if error.status == 0 {
            "no answer".to_owned()
        } else {
            error.status.to_string()
        };
        return format!(
            "App Store Connect refused the API key ({status}). Changing prices needs a team key \
             with the App Manager role."
        );
    }
    if error.message.starts_with("App Store Connect") {
        error.message.clone()
    } else {
        format!("App Store Connect: {}", error.message)
    }
}

/// A failed App Store Connect call: a refused key is fatal for the whole commit, anything else
/// fails the group.
fn apple_failure(error: ConnectError) -> CommitStoreError {
    let message = apple_error_message(&error);
    if error.kind == ConnectErrorKind::Credentials {
        CommitStoreError::Fatal {
            message,
            done: Vec::new(),
        }
    } else {
        CommitStoreError::failed(message)
    }
}

/// `commitApple`: one product's create, localization (the reference name) and price writes.
#[allow(clippy::too_many_arguments)]
async fn commit_apple<T: ConnectTransport>(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    edit: &ProductEditRow,
    created: &mut BTreeMap<String, String>,
    price_points: &mut BTreeMap<String, Vec<PricePoint>>,
    deadline: Instant,
    api: &AppStoreConnectApi<T>,
    rows: &[&ProductEditLineRow],
) -> Result<Vec<Option<Outcome>>, CommitStoreError> {
    let first = rows[0];
    let id = first.store_identifier.clone();
    let today = asc_today(crate::v2::request_now(state));
    let mut reference = created.get(&id).cloned();
    let is_sub;
    if first.kind == "new_product" {
        let product = first.product.clone().unwrap_or(Value::Null);
        is_sub = product.get("type").and_then(Value::as_str) == Some("subscription");
        if reference.is_none() {
            // Only new products need the App Store Connect app: the other products of the file
            // still commit.
            let bundle_id = app.bundle_id.clone().unwrap_or_default();
            if bundle_id.trim().is_empty() {
                return Err(CommitStoreError::failed(
                    "The app has no bundle ID. Add it in the app's settings.",
                ));
            }
            let asc_app = api
                .app_by_bundle_id(&bundle_id)
                .await
                .map_err(apple_failure)?;
            let Some(asc_app) = asc_app else {
                return Err(CommitStoreError::failed(format!(
                    "App Store Connect has no app with bundle ID {bundle_id} that this API key \
                     can see."
                )));
            };
            let display_name = product
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(&id);
            let name = slice_utf16(display_name, 64);
            let made = if is_sub {
                let group = product
                    .get("group")
                    .and_then(Value::as_str)
                    .unwrap_or("Subscriptions");
                let group_id = api
                    .subscription_group(&asc_app.id, group)
                    .await
                    .map_err(apple_failure)?;
                api.create_subscription(
                    &group_id,
                    &SubscriptionAttributes {
                        name: &name,
                        product_id: &id,
                        subscription_period: apple_period(
                            product.get("duration").and_then(Value::as_str),
                        ),
                    },
                )
                .await
            } else {
                api.create_in_app_purchase(
                    &asc_app.id,
                    &InAppPurchaseAttributes {
                        name: &name,
                        product_id: &id,
                        in_app_purchase_type: apple_iap_type(
                            product.get("type").and_then(Value::as_str),
                        ),
                    },
                )
                .await
            };
            match made {
                Ok(resource) => reference = Some(resource.id),
                // An earlier attempt's create went through at Apple but its answer never arrived:
                // Apple now refuses the product id as taken, so the retry carries on with the
                // product that attempt made.
                Err(error)
                    if error.kind == ConnectErrorKind::Conflict
                        && rows.iter().any(|row| row.attempts > 0) =>
                {
                    match find_apple_product(api, &asc_app.id, &id, is_sub).await? {
                        Some(found) => reference = Some(found),
                        None => return Err(apple_failure(error)),
                    }
                }
                Err(error) => return Err(apple_failure(error)),
            }
            product_created(
                client,
                app,
                &edit.id,
                crate::v2::request_now(state),
                created,
                &id,
                reference.as_deref().unwrap_or_default(),
                &product,
            )
            .await
            .map_err(|error| {
                CommitStoreError::failed(format!(
                    "App Store Connect could not be updated: {}",
                    error.message
                ))
            })?;
        }
    } else {
        let listings = db::cached_listings(client, &app.project_id, Some(&app.id))
            .await
            .map_err(|error| {
                CommitStoreError::failed(format!("App Store Connect could not be updated: {error}"))
            })?;
        let Some(listing) = listings
            .into_iter()
            .find(|listing| listing.store_identifier == id)
        else {
            return Ok(rows
                .iter()
                .map(|_| {
                    Some(Outcome::failed(format!(
                        "{id} is no longer in App Store Connect."
                    )))
                })
                .collect());
        };
        reference = listing.store_ref.clone();
        if reference.is_none() {
            return Ok(rows
                .iter()
                .map(|_| {
                    Some(Outcome::failed(format!(
                        "{id} is no longer in App Store Connect."
                    )))
                })
                .collect());
        }
        is_sub = listing.listing_type == "subscription";
    }
    let Some(reference) = reference else {
        return Ok(rows
            .iter()
            .map(|_| {
                Some(Outcome::failed(format!(
                    "{id} is no longer in App Store Connect."
                )))
            })
            .collect());
    };

    if Instant::now() > deadline {
        return Ok(rows.iter().map(|_| None).collect());
    }
    if is_sub {
        let preserve = edit.options.get("preserve_current_price") != Some(&Value::Bool(false));
        // A row may have gone through in a run that was cut off: read the current prices first and
        // skip rows already at their price. Apple keeps one scheduled change per territory and a
        // new price replaces it, so territories with a change scheduled for later are left alone.
        let schedule = api
            .subscription_price_schedule(&reference, &today)
            .await
            .map_err(apple_failure)?;
        if schedule.truncated {
            return Ok(rows
                .iter()
                .map(|_| {
                    Some(Outcome::failed(format!(
                        "{id} has more prices than FullRevenue reads at once; change its prices in \
                         App Store Connect."
                    )))
                })
                .collect());
        }
        let scheduled: BTreeSet<&str> = schedule.scheduled.iter().map(String::as_str).collect();
        let territories: Vec<String> = rows
            .iter()
            .filter(|row| !scheduled.contains(row.territory.as_str()))
            .map(|row| row.territory.clone())
            .collect();
        points_for(api, price_points, true, &reference, &territories, deadline).await?;
        let mut out: Vec<Option<Outcome>> = Vec::with_capacity(rows.len());
        for row in rows {
            if scheduled.contains(row.territory.as_str()) {
                out.push(Some(Outcome::failed(format!(
                    "{id} has a price change scheduled in App Store Connect in {}. A new price \
                     would replace it: change the price in App Store Connect, or remove the \
                     scheduled change and retry.",
                    row.territory
                ))));
                continue;
            }
            if Instant::now() > deadline {
                out.push(None);
                continue;
            }
            let now = schedule
                .current
                .iter()
                .find(|price| price.territory == row.territory);
            let now_micros = now.and_then(|price| decimal_micros(&price.customer_price));
            if now_micros == Some(row.new_micros) {
                out.push(Some(Outcome::unchanged("Already at this price.")));
                continue;
            }
            if let Some(moved) = moved_since_upload("apple", row, now_micros) {
                out.push(Some(moved));
                continue;
            }
            let Some(points) =
                price_points.get(&price_points_key(true, &reference, &row.territory))
            else {
                out.push(Some(Outcome::failed(format!(
                    "App Store Connect has no price points in {} for this product.",
                    row.territory
                ))));
                continue;
            };
            match match_point(points, row.new_micros, &row.territory, &row.currency) {
                Err(message) => out.push(Some(Outcome::failed(message))),
                Ok(point) => {
                    match api
                        .create_subscription_price(&reference, &row.territory, &point.id, preserve)
                        .await
                    {
                        Ok(_) => out.push(Some(Outcome::succeeded())),
                        // The rows written before the refusal keep their success.
                        Err(error) if error.kind == ConnectErrorKind::Credentials => {
                            return Err(CommitStoreError::Fatal {
                                message: apple_error_message(&error),
                                done: out,
                            });
                        }
                        Err(error) => out.push(Some(Outcome::failed(apple_error_message(&error)))),
                    }
                }
            }
        }
        return Ok(out);
    }

    // In-app purchases: one schedule for the product, keeping the manual prices nobody changed.
    // Writing a schedule replaces the whole one, so a product with a price scheduled for a later
    // date, or a list FullRevenue could not read to the end, is left alone rather than losing those
    // prices.
    let schedule = api
        .in_app_purchase_schedule(&reference, &today)
        .await
        .map_err(apple_failure)?;
    if let Some(schedule) = &schedule
        && !schedule.scheduled.is_empty()
    {
        return Ok(rows
            .iter()
            .map(|_| {
                Some(Outcome::failed(format!(
                    "{id} has a price change scheduled in App Store Connect ({}). Writing its \
                     prices would remove it: change the prices in App Store Connect, or remove the \
                     scheduled change and retry.",
                    schedule.scheduled.join(", ")
                )))
            })
            .collect());
    }
    if schedule.as_ref().is_some_and(|schedule| schedule.truncated) {
        return Ok(rows
            .iter()
            .map(|_| {
                Some(Outcome::failed(format!(
                    "{id} has more manual prices than FullRevenue reads at once; change its prices \
                     in App Store Connect."
                )))
            })
            .collect());
    }
    // Insertion order (the TypeScript's `Map`): the base territory's own manual price first when
    // the schedule already had one, then each row in order.
    let mut manual: Vec<(String, String)> = Vec::new();
    for price in schedule.iter().flat_map(|schedule| schedule.manual.iter()) {
        if let Some(point) = &price.price_point_id {
            set_manual(&mut manual, &price.territory, point);
        }
    }
    let territories: Vec<String> = rows.iter().map(|row| row.territory.clone()).collect();
    points_for(api, price_points, false, &reference, &territories, deadline).await?;
    if Instant::now() > deadline {
        return Ok(rows.iter().map(|_| None).collect());
    }
    let mut now_price: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for price in schedule
        .iter()
        .flat_map(|schedule| schedule.automatic.iter().chain(schedule.manual.iter()))
    {
        now_price.insert(
            price.territory.clone(),
            decimal_micros(&price.customer_price),
        );
    }
    let mut out: Vec<Option<Outcome>> = vec![None; rows.len()];
    let mut applied: Vec<usize> = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        let now_micros = now_price.get(&row.territory).copied().flatten();
        if let Some(moved) = moved_since_upload("apple", row, now_micros) {
            out[position] = Some(moved);
            continue;
        }
        let Some(points) = price_points.get(&price_points_key(false, &reference, &row.territory))
        else {
            out[position] = Some(Outcome::failed(format!(
                "App Store Connect has no price points in {} for this product.",
                row.territory
            )));
            continue;
        };
        match match_point(points, row.new_micros, &row.territory, &row.currency) {
            Err(message) => out[position] = Some(Outcome::failed(message)),
            Ok(point) => {
                set_manual(&mut manual, &row.territory, &point.id);
                applied.push(position);
            }
        }
    }
    if applied.is_empty() {
        return Ok(out);
    }
    let base_territory = schedule
        .as_ref()
        .and_then(|schedule| schedule.base_territory.clone())
        .unwrap_or_else(|| {
            if rows.iter().any(|row| row.territory == "USA") {
                "USA".to_owned()
            } else {
                rows[applied[0]].territory.clone()
            }
        });
    if !manual
        .iter()
        .any(|(territory, _)| *territory == base_territory)
    {
        for position in applied {
            out[position] = Some(Outcome::failed(format!(
                "{id} needs a price in its base territory {base_territory} first."
            )));
        }
        return Ok(out);
    }
    match api
        .set_in_app_purchase_schedule(
            &reference,
            &base_territory,
            &manual
                .iter()
                .map(|(_, point)| point.clone())
                .collect::<Vec<_>>(),
        )
        .await
    {
        Ok(_) => {
            for position in applied {
                out[position] = Some(Outcome::succeeded());
            }
        }
        Err(error) => {
            if error.kind == ConnectErrorKind::Credentials {
                return Err(apple_failure(error));
            }
            let message = apple_error_message(&error);
            for position in applied {
                out[position] = Some(Outcome::failed(message.clone()));
            }
        }
    }
    Ok(out)
}

/// `manual.set(territory, point)`: replaces a territory's point, keeping its place.
fn set_manual(manual: &mut Vec<(String, String)>, territory: &str, point: &str) {
    match manual
        .iter_mut()
        .find(|(existing, _)| existing == territory)
    {
        Some((_, existing)) => *existing = point.to_owned(),
        None => manual.push((territory.to_owned(), point.to_owned())),
    }
}

/// `findAppleProduct`: the product an earlier attempt created, by product id.
async fn find_apple_product<T: ConnectTransport>(
    api: &AppStoreConnectApi<T>,
    app_id: &str,
    product_id: &str,
    is_subscription: bool,
) -> Result<Option<String>, CommitStoreError> {
    if is_subscription {
        let groups = api
            .subscription_groups(app_id)
            .await
            .map_err(apple_failure)?;
        for group in &groups.data {
            let subscriptions = api.subscriptions(&group.id).await.map_err(apple_failure)?;
            if let Some(found) = subscriptions
                .data
                .iter()
                .find(|subscription| subscription.attribute("productId") == Some(product_id))
            {
                return Ok(Some(found.id.clone()));
            }
        }
        return Ok(None);
    }
    let purchases = api.in_app_purchases(app_id).await.map_err(apple_failure)?;
    Ok(purchases
        .data
        .iter()
        .find(|purchase| purchase.attribute("productId") == Some(product_id))
        .map(|purchase| purchase.id.clone()))
}

/// The cache key of `pointsFor`: `s|reference|territory` (a subscription) or `i|…` (an in-app
/// purchase).
fn price_points_key(subscription: bool, reference: &str, territory: &str) -> String {
    format!(
        "{}|{reference}|{territory}",
        if subscription { 's' } else { 'i' }
    )
}

/// `pointsFor`: the price points of these territories, cached for the commit, fetched 20
/// territories a call. `OutOfTime` when the budget runs out between two calls.
async fn points_for<T: ConnectTransport>(
    api: &AppStoreConnectApi<T>,
    price_points: &mut BTreeMap<String, Vec<PricePoint>>,
    subscription: bool,
    reference: &str,
    territories: &[String],
    deadline: Instant,
) -> Result<(), CommitStoreError> {
    let mut seen = BTreeSet::new();
    let missing: Vec<String> = territories
        .iter()
        .filter(|territory| seen.insert((*territory).clone()))
        .filter(|territory| {
            !price_points.contains_key(&price_points_key(
                subscription,
                reference,
                territory.as_str(),
            ))
        })
        .cloned()
        .collect();
    for chunk in missing.chunks(20) {
        if Instant::now() > deadline {
            return Err(CommitStoreError::OutOfTime);
        }
        let got = if subscription {
            api.subscription_price_points(reference, chunk).await
        } else {
            api.in_app_purchase_price_points(reference, chunk).await
        }
        .map_err(apple_failure)?;
        for territory in chunk {
            price_points.insert(
                price_points_key(subscription, reference, territory),
                got.get(territory).cloned().unwrap_or_default(),
            );
        }
    }
    Ok(())
}

/// `matchPoint`: the price point with exactly this price, or a message naming the nearest ones.
fn match_point<'a>(
    points: &'a [PricePoint],
    micros: i64,
    territory: &str,
    currency: &str,
) -> Result<&'a PricePoint, String> {
    if let Some(exact) = points
        .iter()
        .find(|point| decimal_micros(&point.customer_price) == Some(micros))
    {
        return Ok(exact);
    }
    if points.is_empty() {
        return Err(format!(
            "App Store Connect has no price points in {territory} for this product."
        ));
    }
    let distance = |point: &PricePoint| {
        (decimal_micros(&point.customer_price).unwrap_or(0) as f64 - micros as f64).abs()
    };
    let mut nearest: Vec<&PricePoint> = points.iter().collect();
    nearest.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    nearest.truncate(2);
    let mut prices: Vec<&str> = nearest
        .iter()
        .map(|point| point.customer_price.as_str())
        .collect();
    prices.sort_by(|a, b| {
        a.parse::<f64>()
            .unwrap_or(f64::NAN)
            .total_cmp(&b.parse::<f64>().unwrap_or(f64::NAN))
    });
    Err(format!(
        "The App Store has no price of {} {currency} in {territory}. The nearest App Store prices \
         are {}.",
        micros_text(micros, currency),
        prices.join(" and ")
    ))
}

/// `movedSinceUpload`: a price change whose store price moved since the upload is not written.
fn moved_since_upload(
    kind: &str,
    row: &ProductEditLineRow,
    now_micros: Option<i64>,
) -> Option<Outcome> {
    if row.kind != "price_change"
        || now_micros == row.old_micros
        || now_micros == Some(row.new_micros)
    {
        return None;
    }
    let text = |micros: Option<i64>| {
        micros.map_or_else(
            || "no price".to_owned(),
            |micros| format!("{} {}", micros_text(micros, &row.currency), row.currency),
        )
    };
    Some(Outcome::failed(format!(
        "The price in {} changed in {} after this file was uploaded ({} now, {} in the file). \
         Upload a new file to change it.",
        row.territory,
        store_name(kind),
        text(now_micros),
        text(row.old_micros)
    )))
}

// ---- Commit: Google Play -------------------------------------------------------------------

/// `storeMessage` for Google Play: Google's status prefix is dropped from the refusal.
fn play_error_message(error: &GoogleApiError) -> String {
    match error.kind {
        GoogleErrorKind::Credentials => format!(
            "Google Play refused the service account: {} Changing prices needs the \"Manage store \
             presence\" permission.",
            error.message
        ),
        GoogleErrorKind::Transient => {
            format!(
                "Google Play could not be reached ({}). Retry later.",
                error.message
            )
        }
        _ => format!("Google Play: {}", strip_status_prefix(&error.message)),
    }
}

/// `.replace(/^\d{3} /, "")`.
fn strip_status_prefix(message: &str) -> &str {
    let bytes = message.as_bytes();
    if bytes.len() > 4 && bytes[..3].iter().all(u8::is_ascii_digit) && bytes[3] == b' ' {
        &message[4..]
    } else {
        message
    }
}

fn play_failure(error: GoogleApiError) -> CommitStoreError {
    let message = play_error_message(&error);
    if error.kind == GoogleErrorKind::Credentials {
        CommitStoreError::Fatal {
            message,
            done: Vec::new(),
        }
    } else {
        CommitStoreError::failed(message)
    }
}

/// `commitPlay`: one subscription's create (with its base plans), base-plan price changes and
/// activation. Play one-time products have no write path in the TypeScript and are refused when
/// the file is uploaded.
#[allow(clippy::too_many_arguments)]
async fn commit_play<T: PlayTransport>(
    client: &fr_db::Client,
    app: &AppCatalogRow,
    edit: &ProductEditRow,
    now: chrono::DateTime<Utc>,
    created: &mut BTreeMap<String, String>,
    api: &PlayApi<T>,
    auth: PlayAuth<'_>,
    subscription_id: &str,
    rows: &[&ProductEditLineRow],
) -> Result<Vec<Option<Outcome>>, CommitStoreError> {
    let subscription = match api.get_subscription(auth, subscription_id).await {
        Ok(subscription) => Some(subscription),
        Err(error) if error.status == 404 => None,
        Err(error) => return Err(play_failure(error)),
    };
    let plan_of = |row: &ProductEditLineRow| {
        row.store_identifier
            .split(':')
            .nth(1)
            .unwrap_or_default()
            .to_owned()
    };
    let mut new_plans: Vec<(String, Vec<&ProductEditLineRow>)> = Vec::new();
    for row in rows {
        if row.kind != "new_product" {
            continue;
        }
        let plan = plan_of(row);
        match new_plans.iter_mut().find(|(name, _)| *name == plan) {
            Some((_, group)) => group.push(row),
            None => new_plans.push((plan, vec![row])),
        }
    }
    let mut out: Vec<Option<Outcome>> = vec![None; rows.len()];
    if subscription.is_none() {
        // A new subscription: created with its base plans (as drafts), then each plan is activated
        // below.
        if rows.iter().any(|row| row.kind != "new_product") {
            return Ok(rows
                .iter()
                .map(|_| {
                    Some(Outcome::failed(format!(
                        "{subscription_id} is no longer in Google Play."
                    )))
                })
                .collect());
        }
        let first = rows[0];
        let product = first.product.clone().unwrap_or(Value::Null);
        let display_name = product
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(subscription_id);
        let title = slice_utf16(display_name, 55);
        let language_code = api.default_language(auth).await.map_err(play_failure)?;
        let base_plans: Vec<PlayBasePlan> = new_plans
            .iter()
            .map(|(plan, group)| plan_for(plan, group))
            .collect();
        api.create_subscription_with_base_plans(
            auth,
            subscription_id,
            &fr_stores::google::api::PlayListing::new(language_code, title),
            &base_plans,
        )
        .await
        .map_err(play_failure)?;
    } else {
        // Changes to existing base plans, plus base plans this edit adds; skip rows whose price is
        // already there (a retry).
        let Some(subscription) = subscription else {
            unreachable!("the new-subscription branch handled the missing subscription");
        };
        let mut plans: Vec<PlayBasePlan> = subscription.base_plans.clone().unwrap_or_default();
        let mut changed = false;
        let plans_snapshot: Vec<(String, Vec<&ProductEditLineRow>)> = new_plans.clone();
        for (plan, group) in plans_snapshot {
            let Some(existing) = plans
                .iter_mut()
                .find(|candidate| candidate.base_plan_id == plan)
            else {
                plans.push(plan_for(&plan, &group));
                changed = true;
                continue;
            };
            // A base plan this file adds that is already in Play: written by an earlier attempt of
            // this edit (recorded, or a row was sent before), or made elsewhere after the upload.
            // Someone else's plan is left alone: its prices are not overwritten and it is not
            // activated.
            if !created.contains_key(&format!("{subscription_id}:{plan}"))
                && !group.iter().any(|row| row.attempts > 0)
            {
                settle(
                    rows,
                    &mut out,
                    |row| row.kind == "new_product" && plan_of(row) == plan,
                    &Outcome::failed(format!(
                        "Base plan {plan} of {subscription_id} was created in Google Play after \
                         this file was uploaded, so the product editor leaves it alone. Upload a \
                         new file to change its prices."
                    )),
                );
                new_plans.retain(|(name, _)| *name != plan);
                continue;
            }
            for row in group {
                changed = set_region(existing, row) || changed;
            }
        }
        for (position, row) in rows.iter().enumerate() {
            if row.kind != "price_change" {
                continue;
            }
            let plan_name = plan_of(row);
            let Some(plan) = plans
                .iter_mut()
                .find(|candidate| candidate.base_plan_id == plan_name)
            else {
                out[position] = Some(Outcome::failed(format!(
                    "Base plan {plan_name} is no longer in Google Play."
                )));
                continue;
            };
            let config = plan.regional_configs.as_ref().and_then(|configs| {
                configs
                    .iter()
                    .find(|config| config.region_code == row.territory)
            });
            if config.is_some_and(|config| {
                config.price.as_ref().and_then(Money::micros) == Some(row.new_micros)
                    && config
                        .price
                        .as_ref()
                        .and_then(|price| price.currency_code.as_deref())
                        == Some(row.currency.as_str())
            }) {
                out[position] = Some(Outcome::unchanged("Already at this price."));
                continue;
            }
            if let Some(moved) = moved_since_upload(
                "play",
                row,
                config.and_then(|config| config.price.as_ref().and_then(Money::micros)),
            ) {
                out[position] = Some(moved);
                continue;
            }
            changed = set_region(plan, row) || changed;
        }
        if changed {
            let mut patch = subscription.clone();
            patch.base_plans = Some(plans);
            match api.patch_subscription_base_plans(auth, &patch).await {
                Ok(_) => {}
                Err(error) if error.kind == GoogleErrorKind::Credentials => {
                    return Err(CommitStoreError::Fatal {
                        message: play_error_message(&error),
                        done: out,
                    });
                }
                // Rows already at their price keep that outcome; the others share Play's refusal.
                Err(error) => {
                    let message = play_error_message(&error);
                    return Ok(rows
                        .iter()
                        .enumerate()
                        .map(|(position, _)| {
                            out[position]
                                .clone()
                                .or_else(|| Some(Outcome::failed(message.clone())))
                        })
                        .collect());
                }
            }
        }
        settle(
            rows,
            &mut out,
            |row| row.kind == "price_change",
            &Outcome::succeeded(),
        );
    }
    // The new base plans are in Play now: all of them join the catalog (once), then each goes on
    // sale.
    for (plan, group) in &new_plans {
        let store_identifier = format!("{subscription_id}:{plan}");
        if !created.contains_key(&store_identifier) {
            let product = group[0].product.clone().unwrap_or(Value::Null);
            product_created(
                client,
                app,
                &edit.id,
                now,
                created,
                &store_identifier,
                &store_identifier,
                &product,
            )
            .await
            .map_err(|error| {
                CommitStoreError::failed(format!(
                    "Google Play could not be updated: {}",
                    error.message
                ))
            })?;
        }
    }
    for (plan, _) in &new_plans {
        let mut outcome = Outcome::succeeded();
        if let Err(error) = api.activate_base_plan(auth, subscription_id, plan).await {
            let message = play_error_message(&error);
            if error.kind == GoogleErrorKind::Credentials {
                return Err(CommitStoreError::Fatal { message, done: out });
            }
            // Already active (a retry) is fine: Play's own state decides, not the wording of its
            // error.
            let active = api
                .get_subscription(auth, subscription_id)
                .await
                .ok()
                .and_then(|subscription| subscription.base_plans)
                .and_then(|plans| {
                    plans
                        .into_iter()
                        .find(|candidate| candidate.base_plan_id == *plan)
                })
                .and_then(|plan| plan.state)
                == Some("ACTIVE".to_owned());
            if !active {
                outcome = Outcome::failed(format!(
                    "The base plan was created but not activated: {message} Activate it in Play \
                     Console."
                ));
            }
        }
        settle(
            rows,
            &mut out,
            |row| row.kind == "new_product" && plan_of(row) == *plan,
            &outcome,
        );
    }
    Ok(out
        .into_iter()
        .map(|outcome| outcome.or_else(|| Some(Outcome::succeeded())))
        .collect())
}

/// One new base plan of `commitPlay`: its regional prices, as drafts.
fn plan_for(plan: &str, rows: &[&ProductEditLineRow]) -> PlayBasePlan {
    PlayBasePlan {
        base_plan_id: plan.to_owned(),
        auto_renewing_base_plan_type: Some(BasePlanType {
            billing_period_duration: Some(
                rows[0]
                    .product
                    .as_ref()
                    .and_then(|product| product.get("duration"))
                    .and_then(Value::as_str)
                    .unwrap_or("P1M")
                    .to_owned(),
            ),
            ..BasePlanType::default()
        }),
        regional_configs: Some(
            rows.iter()
                .map(|row| PlayRegionalConfig {
                    region_code: row.territory.clone(),
                    new_subscriber_availability: Some(true),
                    price: Some(Money::from_micros(row.new_micros, &row.currency)),
                })
                .collect(),
        ),
        ..PlayBasePlan::default()
    }
}

/// `setRegion`: writes the row's price into the plan; whether anything changed.
fn set_region(plan: &mut PlayBasePlan, row: &ProductEditLineRow) -> bool {
    let configs = plan.regional_configs.get_or_insert_with(Vec::new);
    let price = Money::from_micros(row.new_micros, &row.currency);
    if let Some(config) = configs
        .iter_mut()
        .find(|config| config.region_code == row.territory)
    {
        if config.price.as_ref().and_then(Money::micros) == Some(row.new_micros)
            && config
                .price
                .as_ref()
                .and_then(|price| price.currency_code.as_deref())
                == Some(row.currency.as_str())
        {
            return false;
        }
        config.price = Some(price);
        return true;
    }
    configs.push(PlayRegionalConfig {
        region_code: row.territory.clone(),
        new_subscriber_availability: Some(true),
        price: Some(price),
    });
    true
}

/// `settle`: the rows matching `matches` that have no outcome yet get this one.
fn settle<F: Fn(&ProductEditLineRow) -> bool>(
    rows: &[&ProductEditLineRow],
    out: &mut [Option<Outcome>],
    matches: F,
    outcome: &Outcome,
) {
    for (position, row) in rows.iter().enumerate() {
        if out[position].is_none() && matches(row) {
            out[position] = Some(outcome.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(id: &str, prices: &[(&str, &str, i64)], editable: bool) -> Priced {
        Priced {
            store_identifier: id.to_owned(),
            item_type: "subscription".to_owned(),
            display_name: Some(id.to_owned()),
            duration: Some("P1M".to_owned()),
            store_state: Some("APPROVED".to_owned()),
            group: Some(("g".to_owned(), "Pro".to_owned())),
            store_ref: Some("1".to_owned()),
            base_territory: None,
            base_currency: None,
            base_price_micros: None,
            prices: prices
                .iter()
                .map(|(territory, currency, amount_micros)| Price {
                    territory: (*territory).to_owned(),
                    currency: (*currency).to_owned(),
                    amount_micros: *amount_micros,
                })
                .collect(),
            editable,
            note: None,
            refreshed_at: Utc::now(),
        }
    }

    fn territories() -> BTreeMap<String, String> {
        [
            ("USA", "USD"),
            ("GBR", "GBP"),
            ("JPN", "JPY"),
            ("KWT", "KWD"),
        ]
        .into_iter()
        .map(|(territory, currency)| (territory.to_owned(), currency.to_owned()))
        .collect()
    }

    const HEADER: &str =
        "store_identifier,display_name,type,duration,group,territory,currency,price,action";

    #[test]
    fn reads_quoted_cells_crlf_a_bom_and_semicolons() {
        assert_eq!(
            read_csv("\u{feff}a,b\r\n\"x, \"\"y\"\"\",2\n\n\"multi\nline\",3").unwrap(),
            vec![
                CsvRecord {
                    line: 1,
                    cells: vec!["a".into(), "b".into()]
                },
                CsvRecord {
                    line: 2,
                    cells: vec!["x, \"y\"".into(), "2".into()]
                },
                CsvRecord {
                    line: 3,
                    cells: vec!["".into()]
                },
                CsvRecord {
                    line: 4,
                    cells: vec!["multi\nline".into(), "3".into()]
                },
            ]
        );
        assert_eq!(
            read_csv("a;b\n1;2").unwrap(),
            vec![
                CsvRecord {
                    line: 1,
                    cells: vec!["a".into(), "b".into()]
                },
                CsvRecord {
                    line: 2,
                    cells: vec!["1".into(), "2".into()]
                },
            ]
        );
        assert_eq!(
            read_csv("a,b\n\"open,1").unwrap_err(),
            "The quote opened on line 2 is never closed."
        );
        assert_eq!(micros_text(9_990_000, "USD"), "9.99");
        assert_eq!(micros_text(1_740_000_000, "JPY"), "1740");
        assert_eq!(micros_text(2_990_000, "KWD"), "2.990");
        assert_eq!(
            parse_price("9.999", "USD"),
            Err("USD prices have at most 2 decimals; \"9.999\" has 3.".to_owned())
        );
        assert_eq!(
            parse_price("1740.5", "JPY"),
            Err("JPY prices have no decimals; \"1740.5\" has 1.".to_owned())
        );
        assert_eq!(parse_price("2.995", "KWD"), Ok(2_995_000));
        assert_eq!(
            parse_price("0", "USD"),
            Err("price must be above 0.".to_owned())
        );
        assert_eq!(
            parse_price("10,99", "EUR"),
            Err("price \"10,99\" is not a number such as 9.99. Use a dot for decimals and no thousands separators.".to_owned())
        );
    }

    #[test]
    fn exports_base_territory_first_and_guards_formulas() {
        let mut items = vec![
            listing(
                "pro_monthly",
                &[("GBR", "GBP", 8_990_000), ("USA", "USD", 9_990_000)],
                true,
            ),
            listing("unlock", &[("US", "USD", 4_990_000)], false),
        ];
        items[0].base_territory = Some("USA".to_owned());
        items[0].display_name = Some("=HYPERLINK(1)".to_owned());
        let (csv, products, rows) = build_csv(&items, None);
        assert_eq!((products, rows), (1, 2));
        assert_eq!(
            csv,
            format!(
                "{HEADER}\r\npro_monthly,'=HYPERLINK(1),subscription,P1M,Pro,USA,USD,9.99,\r\npro_monthly,'=HYPERLINK(1),subscription,P1M,Pro,GBR,GBP,8.99,\r\n"
            )
        );
    }

    #[test]
    fn reports_every_problem_with_its_line() {
        let live = vec![
            listing(
                "pro_monthly",
                &[
                    ("USA", "USD", 9_990_000),
                    ("GBR", "GBP", 8_990_000),
                    ("JPN", "JPY", 1_500_000_000),
                ],
                true,
            ),
            listing("lifetime", &[("USA", "USD", 99_990_000)], true),
        ];
        let text = [
            HEADER,
            "pro_monthly,,,,,USA,USD,10.99,",
            "pro_monthly,,,,,USA,USD,11.99,",
            "pro_monthly,,,,,GBR,EUR,8.99,",
            "pro_monthly,,,,,XXX,USD,1,",
            "pro_monthly,,,,,JPN,JPY,1500.5,",
            "pro_yearly,,,,,USA,USD,59.99,",
            "lifetime,,,,,USA,USD,abc,",
            "lifetime,,,,,USA,USD,0,",
            "new.sub,New,subscription,P1M,,USA,USD,4.99,create",
            "pro_monthly,,,,,GBR,GBP,8.99,create",
            "x,,,,,USA,USD,1,delete",
            "new.iap,Coins,consumable,,,USA,USD,0.99,create",
            "new.iap,Other name,,,,GBR,GBP,0.99,create",
            ",,,,,USA,USD,1,",
            "new.weird,Odd,weird_type,,,USA,USD,1,create",
        ]
        .join("\n");
        let validation = validate_file("apple", &text, &live, &territories());
        assert!(validation.changes.is_empty());
        let errors: Vec<(Option<usize>, &str)> = validation
            .errors
            .iter()
            .map(|error| (error.line, error.message.as_str()))
            .collect();
        assert_eq!(
            errors,
            vec![
                (
                    Some(3),
                    "pro_monthly in USA is on lines 2 and 3. Keep one of them."
                ),
                (Some(4), "The currency of GBR is GBP, not EUR."),
                (Some(5), "territory XXX is not an App Store territory."),
                (Some(6), "JPY prices have no decimals; \"1500.5\" has 1."),
                (
                    Some(7),
                    "pro_yearly is not in App Store Connect for this app. Check the identifier, or set action to create to add it as a new product."
                ),
                (Some(8), "price \"abc\" is not a number such as 9.99."),
                (
                    Some(9),
                    "lifetime in USA is on lines 8 and 9. Keep one of them."
                ),
                (
                    Some(10),
                    "New subscription new.sub needs a group: the subscription group's reference name, created when it does not exist."
                ),
                (
                    Some(11),
                    "pro_monthly already exists in App Store Connect. Leave action empty to change its prices."
                ),
                (
                    Some(12),
                    "action \"delete\" is not one of: create, update, or empty."
                ),
                (
                    Some(14),
                    "display_name \"Other name\" of new.iap conflicts with \"Coins\" on line 13."
                ),
                (Some(15), "store_identifier is empty."),
                (
                    Some(16),
                    "type \"weird_type\" of new product new.weird is not one of: subscription, consumable, non_consumable, non_renewing_subscription."
                ),
            ]
        );
    }

    #[test]
    fn builds_the_diff_and_warnings() {
        let live = vec![
            listing(
                "pro_monthly",
                &[
                    ("USA", "USD", 9_990_000),
                    ("GBR", "GBP", 8_990_000),
                    ("JPN", "JPY", 1_500_000_000),
                ],
                true,
            ),
            listing("lifetime", &[("USA", "USD", 99_990_000)], true),
        ];
        let text = [
            HEADER,
            "pro_monthly,Renamed,,,,USA,USD,19.99,",
            "pro_monthly,,,,,GBR,GBP,8.99,",
            "pro_monthly,,,,,JPN,JPY,,",
            "pro_monthly,,,,,KWT,KWD,2.990,",
            "new.sub,New Sub,subscription,P1M,Pro,USA,USD,4.99,create",
        ]
        .join("\n");
        let validation = validate_file("apple", &text, &live, &territories());
        assert!(validation.errors.is_empty());
        let changes: Vec<(&str, &str, &str, Option<i64>, i64)> = validation
            .changes
            .iter()
            .map(|change| {
                (
                    change.kind,
                    change.store_identifier.as_str(),
                    change.territory.as_str(),
                    change.old_micros,
                    change.new_micros,
                )
            })
            .collect();
        assert_eq!(
            changes,
            vec![
                (
                    "price_change",
                    "pro_monthly",
                    "USA",
                    Some(9_990_000),
                    19_990_000
                ),
                ("price_change", "pro_monthly", "KWT", None, 2_990_000),
                ("new_product", "new.sub", "USA", None, 4_990_000),
            ]
        );
        assert_eq!(
            validation.summary,
            json!({"price_changes": 2, "new_products": 1, "new_product_prices": 1, "unchanged": 1, "products": 2, "rows": 5})
                .as_object()
                .cloned()
                .unwrap()
        );
        let warnings: Vec<&str> = validation
            .warnings
            .iter()
            .map(|warning| warning.message.as_str())
            .collect();
        assert_eq!(
            warnings,
            vec![
                "The product editor changes prices only: the new display_name of pro_monthly is ignored. Change it in App Store Connect.",
                "pro_monthly in JPN has no price; nothing changes for it.",
                "pro_monthly in USA changes by +100.1% (9.99 → 19.99). Check it is not a typo.",
                "new.sub gets a price in 1 of 4 territories; the App Store sells it only where it has one.",
            ]
        );
    }

    #[test]
    fn shapes_a_row_and_a_change_percent() {
        let row = ProductEditLineRow {
            edit_id: "pedit_1".to_owned(),
            idx: 0,
            kind: "price_change".to_owned(),
            line: Some(2),
            store_identifier: "pro".to_owned(),
            territory: "USA".to_owned(),
            currency: "USD".to_owned(),
            old_micros: Some(9_990_000),
            new_micros: 19_990_000,
            product: None,
            status: "pending".to_owned(),
            error: None,
            attempts: 0,
            updated_at: None,
        };
        assert_eq!(row_shape(&row)["change_percent"], json!(100.1));
        assert_eq!(counts_of(std::slice::from_ref(&row))["pending"], json!(1));
    }
}
