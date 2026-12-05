//! The migration import endpoints `fullrevenue-cli import` calls: bulk customers, an app's public key
//! and the status that says what still needs a Google Play purchase token.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/import.ts` (`STORES`, `Transaction`, `Subscription`, `Purchase`,
//!   `Attribute`, `Customer`, `ImportBody`, `KeyBody`, `KEY_PREFIXES`, the three routes);
//! - `apps/server/src/routes/v2/import-page.ts` (`WorkingSet`, `toVerified`, `importSubscription`,
//!   `importTransactions`, `importPurchase`, the `Report` shape);
//! - `apps/server/src/services/imported-chains.ts` (`NEEDS_TOKEN`).
//!
//! Wire rules kept exactly:
//! - customers import up to 100 per call, each with subscriptions and one-time purchases; running
//!   the same import twice leaves the database unchanged (customers by alias, subscriptions by
//!   store key, purchases and transactions by store transaction id);
//! - first-seen and last-seen dates are kept, Google chains without a purchase token are keyed
//!   `needs_token_refresh:<original>` and counted by `GET …/import/status`;
//! - the public key keeps the SDK key shipped in existing binaries: the store's prefix is checked,
//!   only letters, digits and underscores pass, and a key another app already uses is a 409;
//! - an import writes state only: no lifecycle events, no webhooks, unless `emit_events: true`,
//!   where every subscription and purchase goes through the purchase pipeline
//!   ([`crate::receipts::apply_purchases`]) and the transactions it records are marked
//!   `source = 'import'`.
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - the optional Apple/Google store lookups behind `resolve_store_ids` are not made: an Apple chain
//!   is keyed by its `original_transaction_id` (or its first known transaction), a Google chain
//!   without a token by the `needs_token_refresh:` placeholder — exactly what the TypeScript does
//!   when `resolve_store_ids: false`;
//! - merging a customer that already exists under another app user id, attribution and the Apple
//!   Search Ads names are not ported: an existing alias finds its customer, a new alias adds one;
//! - promotional subscriptions record the first entitlement lookup key.

// Dead code until `lib.rs` merges this block's routes (the merge lines are in the block
// report); this attribute goes away with that merge.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{self, V2Error, authorize, database, read_json, request_now, utf16_len, zod_type};
use fr_db::Executor;

/// `zod_issue` with a computed parameter path (`customers.0.subscriptions.2.store`).
fn issue(param: impl AsRef<str>, message: impl Into<String>) -> V2Error {
    crate::v2::zod_issue(param.as_ref(), message)
}

/// The routes this module owns (merged by `crate::router_with_state` after the block merge).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/import/customers",
            post(import_customers),
        )
        .route(
            "/v2/projects/{project_id}/import/apps/{app_id}/public_key",
            post(import_public_key),
        )
        .route(
            "/v2/projects/{project_id}/import/status",
            get(import_status),
        )
}

/// `NEEDS_TOKEN` (`services/imported-chains.ts`): a Google chain whose purchase token is unknown.
pub(crate) const NEEDS_TOKEN: &str = "needs_token_refresh:";

/// `STORES` (`routes/v2/import.ts`), in the enum's order (zod lists them in it).
const STORES: [&str; 12] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "stripe",
    "rc_billing",
    "promotional",
    "external",
    "paddle",
    "test_store",
    "roku",
    "galaxy",
];

/// `KEY_PREFIXES`: the SDK key prefix each store's public key carries.
fn key_prefixes(app_type: &str) -> &'static [&'static str] {
    match app_type {
        "app_store" => &["appl_"],
        "mac_app_store" => &["mac_", "appl_"],
        "play_store" => &["goog_"],
        "amazon" => &["amzn_"],
        "stripe" => &["strp_"],
        "rc_billing" => &["rcb_"],
        "roku" => &["roku_"],
        "paddle" => &["pdl_"],
        "test_store" => &["test_"],
        "galaxy" => &["galx_"],
        _ => &[],
    }
}

// ---- Validation -------------------------------------------------------------------------------

fn enum_value<'a>(
    value: Option<&'a Value>,
    allowed: &[&str],
    param: &str,
) -> Result<&'a str, V2Error> {
    let Some(value) = value else {
        return Err(issue(param, "Required"));
    };
    let Some(text) = value.as_str() else {
        return Err(issue(
            param,
            format!(
                "Expected {} , received {}",
                allowed.join(" | "),
                zod_type(value)
            ),
        ));
    };
    if !allowed.contains(&text) {
        return Err(issue(
            param,
            format!(
                "Invalid enum value. Expected {} , received '{}'",
                allowed
                    .iter()
                    .map(|value| format!("'{value}'"))
                    .collect::<Vec<_>>()
                    .join(" | "),
                text
            ),
        ));
    }
    Ok(text)
}

fn string_value<'a>(
    value: Option<&'a Value>,
    param: &str,
    min: usize,
    max: usize,
) -> Result<&'a str, V2Error> {
    let Some(value) = value else {
        return Err(issue(param, "Required"));
    };
    let Some(text) = value.as_str() else {
        return Err(issue(
            param,
            format!("Expected string, received {}", zod_type(value)),
        ));
    };
    let length = utf16_len(text);
    if length < min {
        return Err(issue(
            param,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if length > max {
        return Err(issue(
            param,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(text)
}

fn trimmed_string(
    value: Option<&Value>,
    param: &str,
    min: usize,
    max: usize,
) -> Result<String, V2Error> {
    let text = string_value(value, param, min, max)?;
    Ok(text.trim().to_owned())
}

fn number_value(value: Option<&Value>, param: &str, integer: bool) -> Result<f64, V2Error> {
    let Some(value) = value else {
        return Err(issue(param, "Required"));
    };
    let Some(number) = value.as_f64() else {
        return Err(issue(
            param,
            format!("Expected number, received {}", zod_type(value)),
        ));
    };
    if integer && number.fract() != 0.0 {
        return Err(issue(param, "Expected integer, received float"));
    }
    if number < 0.0 {
        return Err(issue(param, "Number must be greater than or equal to 0"));
    }
    Ok(number)
}

fn ms_date(value: &Value, param: &str) -> Result<DateTime<Utc>, V2Error> {
    let ms = number_value(Some(value), param, true)?;
    DateTime::from_timestamp_millis(ms as i64).ok_or_else(|| issue(param, "Invalid time value"))
}

fn opt_ms(
    object: &Map<String, Value>,
    name: &str,
    param: &str,
) -> Result<Option<DateTime<Utc>>, V2Error> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => ms_date(value, param).map(Some),
    }
}

fn opt_string(
    object: &Map<String, Value>,
    name: &str,
    param: &str,
    max: usize,
) -> Result<Option<String>, V2Error> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => string_value(Some(value), param, 0, max).map(|text| Some(text.to_owned())),
    }
}

fn array_of<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    param: &str,
    min: usize,
    max: usize,
) -> Result<&'a [Value], V2Error> {
    let Some(value) = object.get(name) else {
        return Err(issue(param, "Required"));
    };
    let Some(list) = value.as_array() else {
        return Err(issue(
            param,
            format!("Expected array, received {}", zod_type(value)),
        ));
    };
    if list.len() < min {
        return Err(issue(
            param,
            format!("Array must contain at least {min} element(s)"),
        ));
    }
    if list.len() > max {
        return Err(issue(
            param,
            format!("Array must contain at most {max} element(s)"),
        ));
    }
    Ok(list)
}

fn opt_array<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    max: usize,
) -> Result<&'a [Value], V2Error> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(list)) if list.len() <= max => Ok(list),
        Some(Value::Array(_)) => Err(issue(
            name,
            format!("Array must contain at most {max} element(s)"),
        )),
        Some(other) => Err(issue(
            name,
            format!("Expected array, received {}", zod_type(other)),
        )),
    }
}

fn price_of(value: Option<&Value>, param: &str) -> Result<Option<(f64, String)>, V2Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => {
            let amount = number_value(map.get("amount"), &format!("{param}.amount"), false)
                .map_err(|_| issue(format!("{param}.amount"), "Required"))?;
            let currency = trimmed_string(map.get("currency"), &format!("{param}.currency"), 3, 3)?;
            Ok(Some((amount, currency)))
        }
        Some(other) => Err(issue(
            param,
            format!("Expected object, received {}", zod_type(other)),
        )),
    }
}

// ---- Structures after validation --------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct ImportTransaction {
    id: String,
    purchased_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    revenue_usd: Option<f64>,
    price: Option<(f64, String)>,
    offer_type: Option<Option<String>>,
}

#[derive(Debug, Default, Clone)]
struct ImportSubscription {
    source_id: Option<String>,
    app_id: Option<String>,
    store: String,
    product_identifier: String,
    environment: String,
    ownership: String,
    starts_at: DateTime<Utc>,
    current_period_starts_at: DateTime<Utc>,
    current_period_ends_at: Option<DateTime<Utc>>,
    status: String,
    auto_renewal_status: Option<String>,
    store_subscription_identifier: String,
    original_transaction_id: Option<String>,
    purchase_token: Option<String>,
    period_type: Option<String>,
    country: Option<String>,
    price: Option<(f64, String)>,
    total_revenue_usd: Option<f64>,
    unsubscribe_detected_at: Option<DateTime<Utc>>,
    billing_issues_detected_at: Option<DateTime<Utc>>,
    grace_period_expires_at: Option<DateTime<Utc>>,
    refunded_at: Option<DateTime<Utc>>,
    auto_resume_at: Option<DateTime<Utc>>,
    entitlement_lookup_keys: Vec<String>,
    auto_renew_product_identifier: Option<String>,
    transactions: Vec<ImportTransaction>,
}

#[derive(Debug, Default, Clone)]
struct ImportPurchase {
    app_id: Option<String>,
    store: String,
    product_identifier: String,
    environment: String,
    purchased_at: DateTime<Utc>,
    store_purchase_identifier: String,
    status: String,
    refunded_at: Option<DateTime<Utc>>,
    consumable: bool,
    price: Option<(f64, String)>,
    revenue_usd: Option<f64>,
    country: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct ImportAttribute {
    name: String,
    value: Option<String>,
    updated_at: Option<i64>,
}

#[derive(Debug, Default, Clone)]
struct ImportCustomer {
    id: String,
    aliases: Vec<String>,
    first_seen_at: Option<DateTime<Utc>>,
    last_seen_at: Option<DateTime<Utc>>,
    last_seen_app_version: Option<String>,
    last_seen_country: Option<String>,
    last_seen_platform: Option<String>,
    attributes: Vec<ImportAttribute>,
    subscriptions: Vec<ImportSubscription>,
    purchases: Vec<ImportPurchase>,
}

fn parse_transaction(value: &Value, param: &str) -> Result<ImportTransaction, V2Error> {
    let Some(map) = value.as_object() else {
        return Err(issue(
            param,
            format!("Expected object, received {}", zod_type(value)),
        ));
    };
    let offer_type = match map.get("offer_type") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(
            enum_value(
                Some(value),
                &[
                    "free_trial",
                    "introductory",
                    "promotional",
                    "offer_code",
                    "win_back",
                ],
                &format!("{param}.offer_type"),
            )?
            .to_owned(),
        )),
    };
    Ok(ImportTransaction {
        id: string_value(map.get("id"), &format!("{param}.id"), 1, 255)?.to_owned(),
        purchased_at: ms_date(
            map.get("purchased_at")
                .ok_or_else(|| issue(format!("{param}.purchased_at"), "Required"))?,
            &format!("{param}.purchased_at"),
        )?,
        expires_at: opt_ms(map, "expires_at", &format!("{param}.expires_at"))?,
        revenue_usd: match map.get("revenue_usd") {
            None | Some(Value::Null) => None,
            Some(value) => Some(number_value(
                Some(value),
                &format!("{param}.revenue_usd"),
                false,
            )?),
        },
        price: price_of(map.get("price"), &format!("{param}.price"))?,
        offer_type,
    })
}

fn parse_subscription(value: &Value, param: &str) -> Result<ImportSubscription, V2Error> {
    let Some(map) = value.as_object() else {
        return Err(issue(
            param,
            format!("Expected object, received {}", zod_type(value)),
        ));
    };
    let store = enum_value(map.get("store"), &STORES, &format!("{param}.store"))?.to_owned();
    let environment = match map.get("environment") {
        None => "production".to_owned(),
        Some(value) => enum_value(
            Some(value),
            &["production", "sandbox"],
            &format!("{param}.environment"),
        )?
        .to_owned(),
    };
    let ownership = match map.get("ownership") {
        None => "purchased".to_owned(),
        Some(value) => enum_value(
            Some(value),
            &["purchased", "family_shared"],
            &format!("{param}.ownership"),
        )?
        .to_owned(),
    };
    let status = enum_value(
        map.get("status"),
        &[
            "trialing",
            "active",
            "expired",
            "in_grace_period",
            "in_billing_retry",
            "paused",
            "unknown",
            "incomplete",
        ],
        &format!("{param}.status"),
    )?
    .to_owned();
    let auto_renewal_status = match map.get("auto_renewal_status") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            enum_value(
                Some(value),
                &[
                    "will_renew",
                    "will_not_renew",
                    "will_change_product",
                    "will_pause",
                    "requires_price_increase_consent",
                    "has_already_renewed",
                ],
                &format!("{param}.auto_renewal_status"),
            )?
            .to_owned(),
        ),
    };
    let period_type = match map.get("period_type") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            enum_value(
                Some(value),
                &["normal", "trial", "intro", "promotional", "prepaid"],
                &format!("{param}.period_type"),
            )?
            .to_owned(),
        ),
    };
    let entitlement_lookup_keys = opt_array(map, "entitlement_lookup_keys", 50)?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            string_value(
                Some(item),
                &format!("{param}.entitlement_lookup_keys.{index}"),
                1,
                200,
            )
            .map(str::to_owned)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut transactions = Vec::new();
    for (index, item) in opt_array(map, "transactions", 2000)?.iter().enumerate() {
        transactions.push(parse_transaction(
            item,
            &format!("{param}.transactions.{index}"),
        )?);
    }
    Ok(ImportSubscription {
        source_id: opt_string(map, "source_id", &format!("{param}.source_id"), 255)?,
        app_id: opt_string(map, "app_id", &format!("{param}.app_id"), 255)?,
        store,
        product_identifier: string_value(
            map.get("product_identifier"),
            &format!("{param}.product_identifier"),
            1,
            511,
        )?
        .to_owned(),
        environment,
        ownership,
        starts_at: ms_date(
            map.get("starts_at")
                .ok_or_else(|| issue(format!("{param}.starts_at"), "Required"))?,
            &format!("{param}.starts_at"),
        )?,
        current_period_starts_at: ms_date(
            map.get("current_period_starts_at")
                .ok_or_else(|| issue(format!("{param}.current_period_starts_at"), "Required"))?,
            &format!("{param}.current_period_starts_at"),
        )?,
        current_period_ends_at: opt_ms(
            map,
            "current_period_ends_at",
            &format!("{param}.current_period_ends_at"),
        )?,
        status,
        auto_renewal_status,
        store_subscription_identifier: string_value(
            map.get("store_subscription_identifier"),
            &format!("{param}.store_subscription_identifier"),
            1,
            255,
        )?
        .to_owned(),
        original_transaction_id: opt_string(
            map,
            "original_transaction_id",
            &format!("{param}.original_transaction_id"),
            255,
        )?,
        purchase_token: opt_string(
            map,
            "purchase_token",
            &format!("{param}.purchase_token"),
            4096,
        )?,
        period_type,
        country: opt_string(map, "country", &format!("{param}.country"), 3)?,
        price: price_of(map.get("price"), &format!("{param}.price"))?,
        total_revenue_usd: match map.get("total_revenue_usd") {
            None | Some(Value::Null) => None,
            Some(value) => Some(number_value(
                Some(value),
                &format!("{param}.total_revenue_usd"),
                false,
            )?),
        },
        unsubscribe_detected_at: opt_ms(
            map,
            "unsubscribe_detected_at",
            &format!("{param}.unsubscribe_detected_at"),
        )?,
        billing_issues_detected_at: opt_ms(
            map,
            "billing_issues_detected_at",
            &format!("{param}.billing_issues_detected_at"),
        )?,
        grace_period_expires_at: opt_ms(
            map,
            "grace_period_expires_at",
            &format!("{param}.grace_period_expires_at"),
        )?,
        refunded_at: opt_ms(map, "refunded_at", &format!("{param}.refunded_at"))?,
        auto_resume_at: opt_ms(map, "auto_resume_at", &format!("{param}.auto_resume_at"))?,
        entitlement_lookup_keys,
        auto_renew_product_identifier: opt_string(
            map,
            "auto_renew_product_identifier",
            &format!("{param}.auto_renew_product_identifier"),
            511,
        )?,
        transactions,
    })
}

fn parse_purchase(value: &Value, param: &str) -> Result<ImportPurchase, V2Error> {
    let Some(map) = value.as_object() else {
        return Err(issue(
            param,
            format!("Expected object, received {}", zod_type(value)),
        ));
    };
    let environment = match map.get("environment") {
        None => "production".to_owned(),
        Some(value) => enum_value(
            Some(value),
            &["production", "sandbox"],
            &format!("{param}.environment"),
        )?
        .to_owned(),
    };
    let status = match map.get("status") {
        None => "owned".to_owned(),
        Some(value) => enum_value(
            Some(value),
            &["owned", "refunded"],
            &format!("{param}.status"),
        )?
        .to_owned(),
    };
    Ok(ImportPurchase {
        app_id: opt_string(map, "app_id", &format!("{param}.app_id"), 255)?,
        store: enum_value(map.get("store"), &STORES, &format!("{param}.store"))?.to_owned(),
        product_identifier: string_value(
            map.get("product_identifier"),
            &format!("{param}.product_identifier"),
            1,
            511,
        )?
        .to_owned(),
        environment,
        purchased_at: ms_date(
            map.get("purchased_at")
                .ok_or_else(|| issue(format!("{param}.purchased_at"), "Required"))?,
            &format!("{param}.purchased_at"),
        )?,
        store_purchase_identifier: string_value(
            map.get("store_purchase_identifier"),
            &format!("{param}.store_purchase_identifier"),
            1,
            255,
        )?
        .to_owned(),
        status,
        refunded_at: opt_ms(map, "refunded_at", &format!("{param}.refunded_at"))?,
        consumable: match map.get("consumable") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(other) => {
                return Err(issue(
                    format!("{param}.consumable"),
                    format!("Expected boolean, received {}", zod_type(other)),
                ));
            }
        },
        price: price_of(map.get("price"), &format!("{param}.price"))?,
        revenue_usd: match map.get("revenue_usd") {
            None | Some(Value::Null) => None,
            Some(value) => Some(number_value(
                Some(value),
                &format!("{param}.revenue_usd"),
                false,
            )?),
        },
        country: opt_string(map, "country", &format!("{param}.country"), 3)?,
    })
}

fn parse_customer(value: &Value, param: &str) -> Result<ImportCustomer, V2Error> {
    let Some(map) = value.as_object() else {
        return Err(issue(
            param,
            format!("Expected object, received {}", zod_type(value)),
        ));
    };
    let id = string_value(map.get("id"), &format!("{param}.id"), 1, 1500)?.to_owned();
    let mut aliases = Vec::new();
    for (index, item) in opt_array(map, "aliases", 200)?.iter().enumerate() {
        aliases.push(
            string_value(Some(item), &format!("{param}.aliases.{index}"), 1, 1500)?.to_owned(),
        );
    }
    let mut attributes = Vec::new();
    for (index, item) in opt_array(map, "attributes", 500)?.iter().enumerate() {
        let attribute_param = format!("{param}.attributes.{index}");
        let Some(attribute) = item.as_object() else {
            return Err(issue(
                attribute_param,
                format!("Expected object, received {}", zod_type(item)),
            ));
        };
        let value = match attribute.get("value") {
            None => return Err(issue(format!("{attribute_param}.value"), "Required")),
            Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(other) => {
                return Err(issue(
                    format!("{attribute_param}.value"),
                    format!("Expected string, received {}", zod_type(other)),
                ));
            }
        };
        attributes.push(ImportAttribute {
            name: string_value(
                attribute.get("name"),
                &format!("{attribute_param}.name"),
                1,
                500,
            )?
            .to_owned(),
            value,
            updated_at: match attribute.get("updated_at") {
                None | Some(Value::Null) => None,
                Some(value) => Some(number_value(
                    Some(value),
                    &format!("{attribute_param}.updated_at"),
                    true,
                )? as i64),
            },
        });
    }
    let mut subscriptions = Vec::new();
    for (index, item) in opt_array(map, "subscriptions", 1000)?.iter().enumerate() {
        subscriptions.push(parse_subscription(
            item,
            &format!("{param}.subscriptions.{index}"),
        )?);
    }
    let mut purchases = Vec::new();
    for (index, item) in opt_array(map, "purchases", 5000)?.iter().enumerate() {
        purchases.push(parse_purchase(item, &format!("{param}.purchases.{index}"))?);
    }
    Ok(ImportCustomer {
        id,
        aliases,
        first_seen_at: opt_ms(map, "first_seen_at", &format!("{param}.first_seen_at"))?,
        last_seen_at: opt_ms(map, "last_seen_at", &format!("{param}.last_seen_at"))?,
        last_seen_app_version: opt_string(
            map,
            "last_seen_app_version",
            &format!("{param}.last_seen_app_version"),
            255,
        )?,
        last_seen_country: opt_string(
            map,
            "last_seen_country",
            &format!("{param}.last_seen_country"),
            8,
        )?,
        last_seen_platform: opt_string(
            map,
            "last_seen_platform",
            &format!("{param}.last_seen_platform"),
            255,
        )?,
        attributes,
        subscriptions,
        purchases,
    })
}

// ---- The status report -------------------------------------------------------------------------

/// One customer's report (`Report` in `import-page.ts`).
struct CustomerReport {
    id: String,
    status: &'static str,
    subscriptions: i64,
    purchases: i64,
    needs_token_refresh: i64,
    notes: Vec<String>,
}

// ---- Handlers ---------------------------------------------------------------------------------

async fn import_customers(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match import_customers_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn import_customers_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read_write",
    )
    .await?;
    let parsed = read_json(body)?;
    let Some(map) = parsed.as_object() else {
        return Err(issue("", "Expected object, received null"));
    };
    let customers = array_of(map, "customers", "customers", 1, 100)?
        .iter()
        .enumerate()
        .map(|(index, item)| parse_customer(item, &format!("customers.{index}")))
        .collect::<Result<Vec<_>, _>>()?;
    let emit_events = match map.get("emit_events") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(other) => {
            return Err(issue(
                "emit_events",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    if let Some(value) = map.get("resolve_store_ids")
        && !value.is_boolean()
        && !value.is_null()
    {
        return Err(issue(
            "resolve_store_ids",
            format!("Expected boolean, received {}", zod_type(value)),
        ));
    }

    let apps = fr_db::catalog_v2::apps(&client, project_id).await?;
    let app_ids: BTreeSet<&str> = apps.iter().map(|app| app.id.as_str()).collect();
    for customer in &customers {
        for subscription in &customer.subscriptions {
            if let Some(app_id) = &subscription.app_id
                && !app_ids.contains(app_id.as_str())
            {
                return Err(V2Error::param(
                    format!(
                        "app_id {app_id} is not an app in this project (customer {}).",
                        customer.id
                    ),
                    "app_id",
                ));
            }
        }
        for purchase in &customer.purchases {
            if let Some(app_id) = &purchase.app_id
                && !app_ids.contains(app_id.as_str())
            {
                return Err(V2Error::param(
                    format!(
                        "app_id {app_id} is not an app in this project (customer {}).",
                        customer.id
                    ),
                    "app_id",
                ));
            }
        }
    }
    let products = fr_db::catalog_v2::products(&client, project_id, None).await?;
    let now = request_now(state);
    // Native SQLite wraps the whole import in one transaction. D1 rejects interactive
    // transactions: the import runs statement by statement there, and every write is an upsert, so a
    // re-run after a failure finishes the job without duplicating rows.
    #[cfg(target_arch = "wasm32")]
    let reports = if emit_events {
        let mut client = client;
        let reports = emit_customers(&mut client, project_id, &customers, &products, now).await?;
        finish_import(&client, project_id, &customers, now).await?;
        return Ok(import_answer(emit_events, &reports));
    } else {
        let mut reports = Vec::new();
        for customer in &customers {
            reports.push(import_one_customer(&client, project_id, customer, &products, now).await?);
        }
        reports
    };
    #[cfg(not(target_arch = "wasm32"))]
    let reports = if emit_events {
        let mut client = client;
        let reports = emit_customers(&mut client, project_id, &customers, &products, now).await?;
        finish_import(&client, project_id, &customers, now).await?;
        return Ok(import_answer(emit_events, &reports));
    } else {
        let transaction = client.transaction().await?;
        let mut reports = Vec::new();
        for customer in &customers {
            reports.push(
                import_one_customer(&transaction, project_id, customer, &products, now).await?,
            );
        }
        transaction.commit().await?;
        reports
    };
    finish_import(&client, project_id, &customers, now).await?;
    Ok(import_answer(emit_events, &reports))
}

/// Marks the project as migrating (`rc_import_at`), once.
async fn finish_import(
    client: &fr_db::Client,
    project_id: &str,
    customers: &[ImportCustomer],
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    if !customers.is_empty() {
        client
            .execute(
                "update projects set rc_import_at = $2 where id = $1 and rc_import_at is null",
                &[&project_id, &now],
            )
            .await?;
    }
    Ok(())
}

fn import_answer(emit_events: bool, reports: &[CustomerReport]) -> Value {
    json!({
        "object": "import_result",
        "emit_events": emit_events,
        "customers": reports
            .iter()
            .map(|report| json!({
                "id": report.id,
                "status": report.status,
                "subscriptions": report.subscriptions,
                "purchases": report.purchases,
                "needs_token_refresh": report.needs_token_refresh,
                "notes": report.notes,
            }))
            .collect::<Vec<_>>(),
    })
}

/// `emit_events: true`: the customer, aliases and attributes are written like a plain import, then
/// every subscription and purchase goes through the purchase pipeline (`applyPurchases`, not from a
/// device), so lifecycle events, webhooks and integrations follow. The transactions the pipeline
/// records at this import's time are marked `source = 'import'`.
async fn emit_customers(
    client: &mut fr_db::Client,
    project_id: &str,
    customers: &[ImportCustomer],
    products: &[fr_db::catalog_v2::ProductCatalogRow],
    now: DateTime<Utc>,
) -> Result<Vec<CustomerReport>, V2Error> {
    let mut reports = Vec::new();
    for customer in customers {
        let bare = ImportCustomer {
            subscriptions: Vec::new(),
            purchases: Vec::new(),
            ..customer.clone()
        };
        let mut report = import_one_customer(&*client, project_id, &bare, products, now).await?;
        let (mut owner, _) =
            fr_db::models::get_or_create_customer(client, project_id, &customer.id, now).await?;
        let mut subscriptions = customer.subscriptions.clone();
        subscriptions.sort_by_key(|subscription| subscription.current_period_starts_at);
        for subscription in &subscriptions {
            let (key, _) = chain_key(subscription);
            if subscription.store == "play_store" && key.starts_with(NEEDS_TOKEN) {
                report.needs_token_refresh += 1;
            }
            let (verified, entitlement, notes) = verified_subscription(subscription)?;
            report.notes.extend(notes);
            let context = crate::receipts::ApplyContext {
                project_id: project_id.to_owned(),
                app_id: subscription.app_id.clone(),
                app_user_id: customer.id.clone(),
                now,
                presented_offering_id: None,
                customer_created: false,
                from_device: false,
            };
            owner = crate::receipts::apply_purchases(
                client,
                owner,
                &[fr_stores::apple::map::VerifiedPurchase::Subscription(
                    verified.clone(),
                )],
                &context,
            )
            .await
            .map_err(V2Error::internal)?;
            client
                .execute(
                    "update subscriptions set app_id = $4, entitlement_identifier = $5, \
                        original_purchase_date = $6 \
                     where project_id = $1 and store = $2 and store_key = $3",
                    &[
                        &project_id,
                        &subscription.store,
                        &verified.store_key,
                        &subscription.app_id,
                        &entitlement,
                        &verified.original_purchase_date,
                    ],
                )
                .await?;
        }
        for purchase in &customer.purchases {
            let verified = verified_purchase(purchase, products)?;
            let context = crate::receipts::ApplyContext {
                project_id: project_id.to_owned(),
                app_id: purchase.app_id.clone(),
                app_user_id: customer.id.clone(),
                now,
                presented_offering_id: None,
                customer_created: false,
                from_device: false,
            };
            owner = crate::receipts::apply_purchases(
                client,
                owner,
                &[fr_stores::apple::map::VerifiedPurchase::NonSubscription(
                    verified,
                )],
                &context,
            )
            .await
            .map_err(V2Error::internal)?;
        }
        report.subscriptions = subscriptions.len() as i64;
        report.purchases = customer.purchases.len() as i64;
        reports.push(report);
    }
    // With events on, purchases go through the normal purchase path, stamped with this import's
    // time: mark them as imported.
    client
        .execute(
            "update transactions set source = 'import' \
             where project_id = $1 and created_at = $2 and source is null",
            &[&project_id, &now],
        )
        .await?;
    Ok(reports)
}

fn store_of(store: &str) -> Result<fr_core::types::Store, V2Error> {
    store
        .parse()
        .map_err(|_| V2Error::param(format!("{store} is not a store."), "store"))
}

fn price_of_pair(price: Option<&(f64, String)>) -> Option<fr_core::types::Price> {
    price.map(|(amount, currency)| fr_core::types::Price {
        amount: *amount,
        currency: currency.clone(),
        tax: None,
    })
}

/// `toVerified`: an imported subscription as the purchase pipeline's input, with the promotional
/// entitlement it grants and the import notes.
fn verified_subscription(
    subscription: &ImportSubscription,
) -> Result<
    (
        fr_stores::apple::map::VerifiedSubscription,
        Option<String>,
        Vec<String>,
    ),
    V2Error,
> {
    use fr_stores::apple::map::Reported;
    let (key, original) = chain_key(subscription);
    let (product, plan) = product_and_plan(subscription);
    let (expires, grace, notes) = grace_of(subscription);
    let (unsubscribe, billing_issues, auto_resume) = detection_dates(subscription, expires);
    let period_type = period_type_of(subscription)
        .parse()
        .unwrap_or(fr_core::types::PeriodType::Normal);
    let entitlement = if subscription.store == "promotional" {
        subscription.entitlement_lookup_keys.first().cloned()
    } else {
        None
    };
    let verified = fr_stores::apple::map::VerifiedSubscription {
        store: store_of(&subscription.store)?,
        store_key: key.clone(),
        product_identifier: product,
        product_plan_identifier: plan,
        is_sandbox: subscription.environment == "sandbox",
        purchase_date: subscription.current_period_starts_at,
        original_purchase_date: subscription.starts_at,
        expires_date: expires,
        period_type,
        ownership_type: if subscription.ownership == "family_shared" {
            fr_core::types::OwnershipType::FamilyShared
        } else {
            fr_core::types::OwnershipType::Purchased
        },
        unsubscribe_detected_at: unsubscribe,
        billing_issues_detected_at: billing_issues,
        grace_period_expires_date: grace,
        refunded_at: subscription.refunded_at,
        store_transaction_id: subscription.store_subscription_identifier.clone(),
        original_transaction_id: original.unwrap_or(key),
        price: price_of_pair(subscription.price.as_ref()),
        country_code: subscription.country.as_deref().map(str::to_uppercase),
        auto_renew_product_id: subscription.auto_renew_product_identifier.clone(),
        price_increase_status: Reported::Unstated,
        cancel_reason: Reported::Unstated,
        offer_type: None,
        offer_id: None,
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: auto_resume,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    };
    Ok((verified, entitlement, notes))
}

/// An imported one-time purchase as the purchase pipeline's input.
fn verified_purchase(
    purchase: &ImportPurchase,
    products: &[fr_db::catalog_v2::ProductCatalogRow],
) -> Result<fr_stores::apple::map::VerifiedOneTime, V2Error> {
    let product = products.iter().find(|product| {
        product.store_identifier == purchase.product_identifier
            && purchase
                .app_id
                .as_ref()
                .is_none_or(|app_id| &product.app_id == app_id)
    });
    Ok(fr_stores::apple::map::VerifiedOneTime {
        store: store_of(&purchase.store)?,
        product_identifier: purchase.product_identifier.clone(),
        store_transaction_id: purchase.store_purchase_identifier.clone(),
        is_sandbox: purchase.environment == "sandbox",
        is_consumable: purchase.consumable
            || product.is_some_and(|product| product.product_type == "consumable"),
        purchase_date: purchase.purchased_at,
        refunded_at: (purchase.status == "refunded")
            .then(|| purchase.refunded_at.unwrap_or(purchase.purchased_at)),
        price: price_of_pair(purchase.price.as_ref()),
        country_code: purchase.country.as_deref().map(str::to_uppercase),
        app_account_token: None,
        revocation_reason: None,
    })
}

/// When auto-renew was seen off, when the billing issue was seen, and when a pause resumes.
type DetectionDates = (
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
);

/// When auto-renew was seen off, when the billing issue was seen, and when a pause resumes.
fn detection_dates(
    subscription: &ImportSubscription,
    expires: Option<DateTime<Utc>>,
) -> DetectionDates {
    let renewal_off = matches!(
        subscription.auto_renewal_status.as_deref(),
        Some("will_not_renew") | Some("requires_price_increase_consent")
    );
    let billing = matches!(
        subscription.status.as_str(),
        "in_grace_period" | "in_billing_retry"
    );
    let unsubscribe = subscription.unsubscribe_detected_at.or_else(|| {
        if subscription.store != "promotional"
            && (renewal_off || billing || subscription.status == "expired")
        {
            Some(subscription.current_period_starts_at)
        } else {
            None
        }
    });
    let billing_issues = subscription
        .billing_issues_detected_at
        .or_else(|| billing.then(|| expires.unwrap_or(subscription.current_period_starts_at)));
    let auto_resume = if subscription.status == "paused" {
        subscription
            .auto_resume_at
            .or(subscription.current_period_ends_at)
            .or(Some(subscription.current_period_starts_at))
    } else {
        subscription.auto_resume_at
    };
    (unsubscribe, billing_issues, auto_resume)
}

// ---- One customer -----------------------------------------------------------------------------

/// `newId("cus_", 16)` / `newId("txn_", 16)` / `newId("", 10)`: base36 of random bytes.
fn new_id(prefix: &str, len: usize) -> String {
    match crate::apps::random_bytes() {
        Ok(bytes) => fr_core::ids::new_id(prefix, len, &bytes),
        Err(_) => fr_core::ids::new_id(prefix, len, &[7; 32]),
    }
}

/// The chain key of an imported subscription, without the store lookups (`services/imported-chains.ts`
/// with `resolve_store_ids: false`).
fn chain_key(subscription: &ImportSubscription) -> (String, Option<String>) {
    // `(key, original)`
    match subscription.store.as_str() {
        "app_store" | "mac_app_store" => {
            let original = subscription.original_transaction_id.clone().or_else(|| {
                subscription
                    .transactions
                    .iter()
                    .min_by_key(|transaction| transaction.purchased_at)
                    .map(|transaction| transaction.id.clone())
            });
            let key = original
                .clone()
                .unwrap_or_else(|| subscription.store_subscription_identifier.clone());
            let confirmed = subscription.original_transaction_id.is_some();
            (key, if confirmed { original } else { None })
        }
        "play_store" => {
            let original = subscription
                .original_transaction_id
                .clone()
                .or_else(|| {
                    subscription
                        .store_subscription_identifier
                        .split_once("..")
                        .map(|(base, _)| base.to_owned())
                })
                .unwrap_or_else(|| subscription.store_subscription_identifier.clone());
            match &subscription.purchase_token {
                Some(token) if !token.is_empty() => (token.clone(), Some(original)),
                _ => (format!("{NEEDS_TOKEN}{original}"), Some(original)),
            }
        }
        "promotional" => {
            let key = format!(
                "rc_import:{}",
                subscription
                    .source_id
                    .clone()
                    .unwrap_or_else(|| subscription.store_subscription_identifier.clone())
            );
            (key.clone(), Some(key))
        }
        _ => (
            subscription.store_subscription_identifier.clone(),
            Some(
                subscription
                    .original_transaction_id
                    .clone()
                    .unwrap_or_else(|| subscription.store_subscription_identifier.clone()),
            ),
        ),
    }
}

/// The product and billing plan from a store product id (`toVerified`): Google and App Store
/// `product:plan` split, an up-front App Store plan stored as the bare product.
fn product_and_plan(subscription: &ImportSubscription) -> (String, Option<String>) {
    let apple = subscription.store == "app_store" || subscription.store == "mac_app_store";
    if (subscription.store == "play_store" || apple)
        && let Some((product, plan)) = subscription.product_identifier.split_once(':')
    {
        let plan = if apple && plan == "upFront" {
            None
        } else {
            Some(plan.to_owned())
        };
        return (product.to_owned(), plan);
    }
    (subscription.product_identifier.clone(), None)
}

fn period_type_of(subscription: &ImportSubscription) -> String {
    subscription
        .period_type
        .clone()
        .unwrap_or_else(|| match subscription.status.as_str() {
            "trialing" => "trial".to_owned(),
            _ if subscription.store == "promotional" => "promotional".to_owned(),
            _ => "normal".to_owned(),
        })
}

fn grace_of(
    subscription: &ImportSubscription,
) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>, Vec<String>) {
    // `(expires, grace, notes)`
    let mut notes = Vec::new();
    let period_start = subscription.current_period_starts_at;
    let mut expires = subscription.current_period_ends_at;
    let promo = subscription.store == "promotional";
    if expires.is_none() && !promo {
        expires = Some(period_start);
    }
    let mut grace = None;
    if subscription.status == "in_grace_period" {
        let latest_transaction_end = subscription
            .transactions
            .iter()
            .filter_map(|transaction| transaction.expires_at)
            .max();
        grace = subscription
            .grace_period_expires_at
            .or(latest_transaction_end);
        if let (Some(expires_at), Some(latest)) = (expires, latest_transaction_end)
            && latest < expires_at
            && grace.is_none_or(|grace| grace <= expires_at)
        {
            grace = Some(expires_at);
            expires = Some(latest);
        } else if grace.is_none_or(|grace| expires.is_some_and(|expires| grace <= expires)) {
            grace = Some(expires.unwrap_or(period_start) + chrono::Duration::days(7));
            notes.push(format!(
                "{}: grace period end unknown; assumed 7 days after the period end.",
                subscription.store_subscription_identifier
            ));
        }
    }
    (expires, grace, notes)
}

fn json_price(price: Option<&(f64, String)>) -> (Option<f64>, Option<String>) {
    match price {
        Some((amount, currency)) => (Some(*amount), Some(currency.clone())),
        None => (None, None),
    }
}

async fn import_one_customer(
    transaction: &dyn fr_db::Executor,
    project_id: &str,
    customer: &ImportCustomer,
    products: &[fr_db::catalog_v2::ProductCatalogRow],
    now: DateTime<Utc>,
) -> Result<CustomerReport, V2Error> {
    // 1. The customer an alias already points at (the app user id itself counts as an alias).
    let mut ids: Vec<String> = vec![customer.id.clone()];
    ids.extend(customer.aliases.iter().cloned());
    let mut customer_id: Option<String> = None;
    for id in &ids {
        let row = transaction
            .query_opt(
                "select customer_id from customer_aliases where project_id = $1 and app_user_id = $2 \
                 limit 1",
                &[&project_id, &id],
            )
            .await?;
        if let Some(row) = row {
            customer_id = Some(row.get(0));
            break;
        }
    }
    let first_seen = customer.first_seen_at.unwrap_or(now);
    let last_seen = customer.last_seen_at.unwrap_or(now);
    let mut notes = Vec::new();
    let status;
    let customer_id = match customer_id {
        Some(id) => {
            status = "updated";
            transaction
                .execute(
                    "update customers set last_seen = greatest(last_seen, $2), \
                        last_seen_app_version = coalesce($3, last_seen_app_version), \
                        last_seen_platform = coalesce($4, last_seen_platform), \
                        last_seen_country = coalesce($5, last_seen_country) \
                     where id = $1",
                    &[
                        &id,
                        &last_seen,
                        &customer.last_seen_app_version,
                        &customer.last_seen_platform,
                        &customer.last_seen_country,
                    ],
                )
                .await?;
            id
        }
        None => {
            status = "created";
            let id = new_id("cus_", 16);
            transaction
                .execute(
                    "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, \
                        last_seen_app_version, last_seen_platform, last_seen_country) \
                     values ($1, $2, $3, $4, $5, $6, $7, $8)",
                    &[
                        &id,
                        &project_id,
                        &customer.id,
                        &first_seen,
                        &last_seen,
                        &customer.last_seen_app_version,
                        &customer.last_seen_platform,
                        &customer.last_seen_country,
                    ],
                )
                .await?;
            id
        }
    };
    // 2. Aliases.
    for app_user_id in &ids {
        transaction
            .execute(
                "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) \
                 values ($1, $2, $3, $4) on conflict do nothing",
                &[&project_id, app_user_id, &customer_id, &now],
            )
            .await?;
    }
    // 3. Attributes: a newer value already stored wins.
    for attribute in &customer.attributes {
        let updated_at_ms = attribute.updated_at.unwrap_or(0);
        transaction
            .execute(
                "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
                 values ($1, $2, $3, $4) \
                 on conflict (customer_id, key) do update set value = excluded.value, \
                    updated_at_ms = excluded.updated_at_ms \
                 where excluded.updated_at_ms >= customer_attributes.updated_at_ms",
                &[
                    &customer_id,
                    &attribute.name,
                    &attribute.value,
                    &updated_at_ms,
                ],
            )
            .await?;
    }
    // 4. Subscriptions, oldest period first so the latest state of one store chain wins.
    let mut subscriptions = customer.subscriptions.clone();
    subscriptions.sort_by_key(|subscription| subscription.current_period_starts_at);
    let mut needs_token_refresh = 0;
    for subscription in &subscriptions {
        let (key, original) = chain_key(subscription);
        if subscription.store == "play_store" && key.starts_with(NEEDS_TOKEN) {
            needs_token_refresh += 1;
        }
        let (product, plan) = product_and_plan(subscription);
        let period_type = period_type_of(subscription);
        let (expires, grace, subscription_notes) = grace_of(subscription);
        notes.extend(subscription_notes);
        let (unsubscribe, billing_issues, auto_resume) = detection_dates(subscription, expires);
        let entitlement = if subscription.store == "promotional" {
            subscription.entitlement_lookup_keys.first().cloned()
        } else {
            None
        };
        let (price_amount, price_currency) = json_price(subscription.price.as_ref());
        let country = subscription.country.as_deref().map(str::to_uppercase);
        let ownership = if subscription.ownership == "family_shared" {
            "FAMILY_SHARED"
        } else {
            "PURCHASED"
        };
        transaction
            .query_opt(
                "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
                    product_identifier, product_plan_identifier, is_sandbox, purchase_date, \
                    original_purchase_date, expires_date, period_type, ownership_type, \
                    unsubscribe_detected_at, billing_issues_detected_at, grace_period_expires_date, \
                    refunded_at, auto_resume_date, store_transaction_id, original_transaction_id, \
                    price_amount, price_currency, country_code, auto_renew_product_id, \
                    entitlement_identifier, updated_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                    $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27) \
                 on conflict (project_id, store, store_key) do update set \
                    customer_id = excluded.customer_id, app_id = excluded.app_id, \
                    product_identifier = excluded.product_identifier, \
                    product_plan_identifier = excluded.product_plan_identifier, \
                    is_sandbox = excluded.is_sandbox, purchase_date = excluded.purchase_date, \
                    original_purchase_date = case \
                        when subscriptions.original_purchase_date is null \
                            then excluded.original_purchase_date \
                        when excluded.original_purchase_date is null \
                            then subscriptions.original_purchase_date \
                        when subscriptions.original_purchase_date < excluded.original_purchase_date \
                            then subscriptions.original_purchase_date \
                        else excluded.original_purchase_date end, \
                    expires_date = excluded.expires_date, period_type = excluded.period_type, \
                    ownership_type = excluded.ownership_type, \
                    unsubscribe_detected_at = excluded.unsubscribe_detected_at, \
                    billing_issues_detected_at = excluded.billing_issues_detected_at, \
                    grace_period_expires_date = excluded.grace_period_expires_date, \
                    refunded_at = excluded.refunded_at, auto_resume_date = excluded.auto_resume_date, \
                    store_transaction_id = excluded.store_transaction_id, \
                    original_transaction_id = excluded.original_transaction_id, \
                    price_amount = excluded.price_amount, price_currency = excluded.price_currency, \
                    country_code = excluded.country_code, \
                    auto_renew_product_id = excluded.auto_renew_product_id, \
                    entitlement_identifier = excluded.entitlement_identifier, \
                    updated_at = excluded.updated_at \
                 returning id",
                &[
                    &new_id("sub_", 16),
                    &project_id.to_owned(),
                    &customer_id,
                    &subscription.app_id,
                    &subscription.store,
                    &key,
                    &product,
                    &plan,
                    &(subscription.environment == "sandbox"),
                    &subscription.current_period_starts_at,
                    &subscription.starts_at,
                    &expires,
                    &period_type,
                    &ownership.to_owned(),
                    &unsubscribe,
                    &billing_issues,
                    &grace,
                    &subscription.refunded_at,
                    &auto_resume,
                    &subscription.store_subscription_identifier,
                    &original,
                    &price_amount,
                    &price_currency,
                    &country,
                    &subscription.auto_renew_product_identifier,
                    &entitlement,
                    &now,
                ],
            )
            .await?;
        // 5. Revenue history: one row per store transaction.
        import_subscription_transactions(
            transaction,
            project_id,
            &customer_id,
            subscription,
            &product,
            &key,
            original.as_deref(),
            expires,
            now,
        )
        .await?;
    }
    // 6. One-time purchases.
    for purchase in &customer.purchases {
        let product = products.iter().find(|product| {
            product.store_identifier == purchase.product_identifier
                && purchase
                    .app_id
                    .as_ref()
                    .is_none_or(|app_id| &product.app_id == app_id)
        });
        let refunded_at = if purchase.status == "refunded" {
            Some(purchase.refunded_at.unwrap_or(purchase.purchased_at))
        } else {
            None
        };
        let is_consumable =
            purchase.consumable || product.is_some_and(|p| p.product_type == "consumable");
        let (price_amount, price_currency) = json_price(purchase.price.as_ref());
        let revenue = purchase.revenue_usd.or_else(|| match &purchase.price {
            Some((amount, currency)) if currency == "USD" => Some(*amount),
            _ => None,
        });
        let country = purchase.country.as_deref().map(str::to_uppercase);
        transaction
            .execute(
                "insert into non_subscriptions (id, project_id, customer_id, app_id, store, \
                    product_identifier, store_transaction_id, is_sandbox, is_consumable, \
                    purchase_date, refunded_at, price_amount, price_currency, price_usd, \
                    country_code) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
                 on conflict (project_id, store, store_transaction_id) do update set \
                    customer_id = excluded.customer_id, app_id = excluded.app_id, \
                    product_identifier = excluded.product_identifier, \
                    is_sandbox = excluded.is_sandbox, is_consumable = excluded.is_consumable, \
                    purchase_date = excluded.purchase_date, \
                    refunded_at = coalesce(non_subscriptions.refunded_at, excluded.refunded_at), \
                    price_amount = excluded.price_amount, \
                    price_currency = excluded.price_currency, price_usd = excluded.price_usd, \
                    country_code = excluded.country_code",
                &[
                    &new_id("", 10),
                    &project_id.to_owned(),
                    &customer_id,
                    &purchase.app_id,
                    &purchase.store,
                    &purchase.product_identifier,
                    &purchase.store_purchase_identifier,
                    &(purchase.environment == "sandbox"),
                    &is_consumable,
                    &purchase.purchased_at,
                    &refunded_at,
                    &price_amount,
                    &price_currency,
                    &revenue,
                    &country,
                ],
            )
            .await?;
        insert_transaction(
            transaction,
            project_id,
            &customer_id,
            purchase.app_id.as_deref(),
            &purchase.store,
            &purchase.store_purchase_identifier,
            &purchase.product_identifier,
            "one_time",
            purchase.environment == "sandbox",
            purchase.purchased_at,
            None,
            revenue.unwrap_or(0.0),
            price_amount,
            price_currency.as_deref(),
            country.as_deref(),
            None,
            now,
        )
        .await?;
        if let Some(at) = refunded_at {
            insert_transaction(
                transaction,
                project_id,
                &customer_id,
                purchase.app_id.as_deref(),
                &purchase.store,
                &purchase.store_purchase_identifier,
                &purchase.product_identifier,
                "refund",
                purchase.environment == "sandbox",
                at,
                None,
                -revenue.unwrap_or(0.0),
                price_amount,
                price_currency.as_deref(),
                country.as_deref(),
                None,
                now,
            )
            .await?;
        }
    }
    Ok(CustomerReport {
        id: customer.id.clone(),
        status,
        subscriptions: subscriptions.len() as i64,
        purchases: customer.purchases.len() as i64,
        needs_token_refresh,
        notes,
    })
}

#[allow(clippy::too_many_arguments)]
async fn import_subscription_transactions(
    transaction: &dyn fr_db::Executor,
    project_id: &str,
    customer_id: &str,
    subscription: &ImportSubscription,
    product: &str,
    key: &str,
    original: Option<&str>,
    expires: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    let transactions: Vec<ImportTransaction> = if subscription.transactions.is_empty() {
        vec![ImportTransaction {
            id: subscription.store_subscription_identifier.clone(),
            purchased_at: subscription.current_period_starts_at,
            expires_at: expires,
            revenue_usd: subscription.total_revenue_usd,
            price: subscription.price.clone(),
            offer_type: None,
        }]
    } else {
        subscription.transactions.clone()
    };
    let first = original.unwrap_or(key);
    for item in &transactions {
        let revenue = item
            .revenue_usd
            .or_else(|| match &item.price {
                Some((amount, currency)) if currency == "USD" => Some(*amount),
                _ => None,
            })
            .unwrap_or(0.0);
        let kind = if item.id == first
            || (transactions.len() == 1 && subscription.transactions.is_empty())
        {
            if revenue == 0.0 && subscription.status == "trialing" {
                "trial"
            } else {
                "purchase"
            }
        } else {
            "renewal"
        };
        let offer_type = match &item.offer_type {
            Some(value) => value.clone(),
            None => {
                if kind == "trial" {
                    Some("free_trial".to_owned())
                } else if kind == "purchase" && subscription.period_type.as_deref() == Some("intro")
                {
                    Some("introductory".to_owned())
                } else {
                    None
                }
            }
        };
        let (price_amount, price_currency) = json_price(item.price.as_ref());
        insert_transaction(
            transaction,
            project_id,
            customer_id,
            subscription.app_id.as_deref(),
            &subscription.store,
            &item.id,
            product,
            kind,
            subscription.environment == "sandbox",
            item.purchased_at,
            item.expires_at,
            revenue,
            price_amount,
            price_currency.as_deref(),
            subscription
                .country
                .as_deref()
                .map(str::to_uppercase)
                .as_deref(),
            offer_type.as_deref(),
            now,
        )
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_transaction(
    transaction: &dyn fr_db::Executor,
    project_id: &str,
    customer_id: &str,
    app_id: Option<&str>,
    store: &str,
    store_transaction_id: &str,
    product_identifier: &str,
    kind: &str,
    is_sandbox: bool,
    purchased_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    revenue_usd: f64,
    price_amount: Option<f64>,
    price_currency: Option<&str>,
    country_code: Option<&str>,
    offer_type: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    transaction
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
                store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, \
                expires_at, revenue_usd, price_amount, price_currency, country_code, offer_type, \
                source, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                'import', $17) \
             on conflict (project_id, store, store_transaction_id, kind) do nothing",
            &[
                &new_id("txn_", 16),
                &project_id.to_owned(),
                &customer_id.to_owned(),
                &app_id.map(str::to_owned),
                &store.to_owned(),
                &store_transaction_id.to_owned(),
                &product_identifier.to_owned(),
                &kind.to_owned(),
                &is_sandbox,
                &purchased_at,
                &expires_at,
                &revenue_usd,
                &price_amount,
                &price_currency.map(str::to_owned),
                &country_code.map(str::to_owned),
                &offer_type.map(str::to_owned),
                &now,
            ],
        )
        .await?;
    Ok(())
}

// ---- Public key -------------------------------------------------------------------------------

fn public_key_problem(key: &str) -> Option<&'static str> {
    if key.starts_with("sk_") {
        return Some("A public key cannot be a secret key.");
    }
    if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Some("public_key may only contain letters, digits and underscores.");
    }
    None
}

async fn import_public_key(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match import_public_key_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn import_public_key_answer(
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
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let parsed = read_json(body)?;
    let Some(map) = parsed.as_object() else {
        return Err(issue("", "Expected object, received null"));
    };
    let key = trimmed_string(map.get("public_key"), "public_key", 4, 255)?;
    let prefixes = key_prefixes(&app.app_type);
    if key.starts_with("sk_")
        || (key.contains('_')
            && !prefixes.is_empty()
            && !prefixes.iter().any(|prefix| key.starts_with(prefix)))
    {
        return Err(V2Error::param(
            format!(
                "A {} app's public key starts with {}.",
                app.app_type,
                prefixes.join(" or ")
            ),
            "public_key",
        ));
    }
    if let Some(message) = public_key_problem(&key) {
        return Err(V2Error::param(message, "public_key"));
    }
    if app.public_key != key {
        let taken = client
            .query_opt("select id from apps where public_key = $1 limit 1", &[&key])
            .await?;
        if taken.is_some() {
            return Err(V2Error {
                status: StatusCode::CONFLICT,
                kind: "resource_already_exists",
                message: "This public key is already used by another app.".to_owned(),
                param: Some("public_key".to_owned()),
                retryable: false,
            });
        }
        client
            .execute(
                "update apps set public_key = $2 where id = $1",
                &[&app.id, &key],
            )
            .await?;
    }
    Ok(json!({
        "object": "public_api_key",
        "id": format!("pk_{}", app.id),
        "key": key,
        "environment": if app.app_type == "test_store" { "sandbox" } else { "production" },
        "app_id": app.id,
        "created_at": app.created_at.timestamp_millis(),
    }))
}

// ---- Status -----------------------------------------------------------------------------------

async fn import_status(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match import_status_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn import_status_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read",
    )
    .await?;
    let customers: i64 = client
        .query_one(
            "select count(*) from customers where project_id = $1",
            &[&project_id],
        )
        .await?
        .get(0);
    let subscriptions: i64 = client
        .query_one(
            "select count(*) from subscriptions where project_id = $1",
            &[&project_id],
        )
        .await?
        .get(0);
    let pending = client
        .query(
            "select app_id, count(*) from subscriptions where project_id = $1 and store_key like $2 \
             group by app_id",
            &[&project_id, &format!("{NEEDS_TOKEN}%")],
        )
        .await?;
    let mut by_app: BTreeMap<String, i64> = BTreeMap::new();
    for row in &pending {
        let app: Option<String> = row.get(0);
        let count: i64 = row.get(1);
        by_app.insert(app.unwrap_or_else(|| "unknown".to_owned()), count);
    }
    Ok(json!({
        "object": "import_status",
        "customers": customers,
        "subscriptions": subscriptions,
        "needs_token_refresh": by_app.values().sum::<i64>(),
        "needs_token_refresh_by_app": by_app,
    }))
}

#[cfg(test)]
#[path = "import_v2_tests.rs"]
mod tests;
