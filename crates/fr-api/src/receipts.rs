//! `POST /v1/receipts`: the Test Store purchase path.
//!
//! Source of truth: `apps/server/src/routes/sdk.ts` (the `receipts` handler),
//! `apps/server/src/stores/test-store.ts` (`testStore.verify`), `apps/server/src/services/purchases.ts`
//! (`applyPurchases`, `applySubscription`, `applyOneTime`, `resolveOwnership`),
//! `apps/server/src/services/events.ts` (`recordEvent`) and `apps/server/src/services/test-store-prices.ts`
//! / `repo/catalog.ts` (`productInfo`).
//!
//! What this module keeps on the wire and in the database, for a Test Store receipt:
//!
//! - the body is read exactly like `c.req.json().catch(() => ({}))` and `userId(String(...))`:
//!   invalid JSON is `{}`, a JSON `null` body is the 500 TypeError, an empty or over-long app user
//!   id is 400 code 7220;
//! - `fetch_token` must be `test_<epoch ms>_<uuid>`; the receipt is always sandbox; the product's
//!   type, period and Test Store price come from the catalog, and the price in the body wins when
//!   both `price` and `currency` are present;
//! - the response is the customer-info document built after the purchase, plus
//!   `purchased_products` (`should_consume` is true only for a consumable);
//! - the writes are the TypeScript pipeline's: the `customers` row (created and backdated to the
//!   purchase date), the `subscriptions` / `non_subscriptions` row, one `transactions` row per
//!   money-moving event, and one `events` row per derived lifecycle event, in RevenueCat's webhook
//!   shape. Re-posting the same token is idempotent: the stored row is updated with identical
//!   values, `diffSubscription` / `diffNonSubscription` derive nothing, and no row is added.
//! - ownership: a known chain posted by another customer follows `projects.transfer_behavior`
//!   (transfer, transfer_if_no_active, keep or share), anonymous-only customers are merged with
//!   `merge_customers`, and a transfer records a TRANSFER event.
//!
//! [`apply_from_store`] is the TypeScript's `applyFromStore`: the same writes with no device to
//! resolve ownership against, used by the App Store notification route
//! (`crate::notifications`) for a purchase Apple reported.
//!
//! Every recorded event is queued to the matching customer webhooks and partner integrations
//! (`crate::event_queue`, the TypeScript's `queueDeliveries`).
//!
//! Non-USD prices convert at the purchase date's rate from `fx_rates` or the bundled tables
//! (`fr_db::fx::usd_value`; the hourly job in `crate::fx` refreshes the cache).
//!
//! Not ported in this block (documented in `prd/rust-migration/EVIDENCE.md`): refund control
//! bookkeeping, payment recovery, attribution-row rebuilds, the background tick that records EXPIRATION when time passes
//! without a receipt, and sandbox-testing/blocked access in the returned body (an existing gap of
//! the SDK slice). Amazon (RVS) and Paddle (`sub_…`/`txn_…` read from Paddle's API with the app's
//! key) receipts are verified with the store, and their re-posts keep what notifications recorded
//! (`mergeStoredState`). App Store receipts (StoreKit 2 JWS, StoreKit 1 app receipts, Xcode test
//! receipts, and the App Store Server API when the app has a key) are verified in
//! `crate::apple_receipts`; Google Play purchase tokens (subscriptions and one-time products) are
//! read from the Play Developer API and acknowledged in `crate::google_receipts`; Stripe
//! subscription and Checkout Session ids are read with the app's key in `crate::stripe_receipts`;
//! Samsung purchase ids are read from the Galaxy receipt and subscription APIs in
//! `crate::galaxy_receipts`. A store failure the app's credentials caused marks them failing
//! (`withCredentialHealth`, Amazon included). Roku transaction ids are validated with Roku Pay in
//! `crate::roku_receipts`.
//!
//! A purchase that replaced another chain (`replaces_store_key`: a Google Play
//! `linkedPurchaseToken`, an Amazon immediate tier change) ends that chain at the switch with one
//! PRODUCT_CHANGE for the old product (`applyReplacement`).

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use fr_core::customer_info::{CustomerInfoOptions, build_customer_info};
use fr_core::entitlements::{ProductIdentity, product_keys_for};
use fr_core::events::{
    DerivedEvent, EventType, diff_non_subscription, diff_subscription, webhook_store,
};
use fr_core::ids::is_anonymous;
use fr_core::js::truncate_utf16;
use fr_core::tax::{TaxedRow, split_gross, tax_share};
use fr_core::types::{NonSubscription, OwnershipType, PeriodType, Price, Store, Subscription};
use fr_stores::apple::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use serde_json::{Map, Value, json};

use fr_db::catalog::{self, ProductPriceRow, ProductRow};
use fr_db::models::{CustomerRow, SubscriptionRow};
use fr_db::purchases::{
    self, AttributeValues, EventValues, NonSubscriptionValues, SubscriptionValues,
    TransactionValues,
};

use crate::AppState;
use crate::country::{alpha2, currency_of_country};
use crate::error::SdkError;
use crate::sdk::{self, KeyKind};

/// The SDK routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/receipts", post(receipts))
        // The SDK encodes the store user id but not the receipt id, which can contain "/": the
        // wildcard keeps the whole remainder, and the handler splits it like `amazonReceipt` does.
        .route(
            "/v1/receipts/amazon/{*rest}",
            axum::routing::get(amazon_receipt),
        )
}

/// `POST /v1/receipts`: every SDK purchase, restore and sync.
async fn receipts(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let deferred = crate::deferred::Deferred::default();
    let mut response = match receipts_answer(&state, &headers, &body, now, &deferred).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    deferred.attach(&mut response);
    sdk::set_request_time(&mut response, now);
    response
}

async fn receipts_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
    deferred: &crate::deferred::Deferred,
) -> Result<(StatusCode, Value), SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    // One client per request (on Workers it is the D1 binding); dropping the client releases it.
    let mut client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;

    // Authentication runs before the body is read, like the Hono middleware.
    let auth = sdk::authorize(&client, headers).await?;
    let body = sdk::parse_body(body);
    // `userId(String(b.app_user_id ?? ""))`, before the receipt input is read.
    let app_user_id = sdk::body_app_user_id(&body, "app_user_id")?;
    let input = parse_receipt_input(&body, headers)?;

    let (customer, created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    if let Some(attributes) = body.get("attributes").filter(|value| js_truthy(value)) {
        write_attributes(&client, &customer.id, attributes, headers, now).await?;
    }
    // iOS sends the AdServices token with the first receipt when attribution collection is on.
    if let Some(token) = body
        .get("aad_attribution_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
    {
        crate::adservices::resolve_in_background(state, deferred, &customer.id, token);
    }

    // `if (!app.id) throw new RCError(400, ... "X-Platform header is required with a secret key.")`
    let Some(app_id) = auth.app_id.clone() else {
        return Err(SdkError::MissingPlatform);
    };
    // `key.startsWith("test_") || app.type === "test_store" ? test_store : stores[storeFor(app.type)]`
    let key = sdk::bearer(headers);
    let app_type = auth.app_type.clone().unwrap_or_else(|| "none".to_owned());
    let store = if key.starts_with("test_") || app_type == "test_store" {
        ReceiptStore::TestStore
    } else {
        match app_type.as_str() {
            "amazon" => ReceiptStore::Amazon,
            "paddle" => ReceiptStore::Paddle,
            "app_store" | "mac_app_store" => ReceiptStore::Apple,
            "play_store" => ReceiptStore::Play,
            "stripe" => ReceiptStore::Stripe,
            "galaxy" => ReceiptStore::Galaxy,
            "roku" => ReceiptStore::Roku,
            // `if (!adapter) throw new RCError(400, Codes.UNSUPPORTED_RECEIPT, ...)`
            _ => {
                return Err(SdkError::UnsupportedReceiptRequest(format!(
                    "Receipts for {app_type} apps are not supported yet."
                )));
            }
        }
    };
    if !input.has_fetch_token && !input.has_app_transaction {
        return Err(SdkError::InvalidReceipt(
            "fetch_token or app_transaction is required.".to_owned(),
        ));
    }

    // `withStoreSecrets(deps, app)` runs before the token is read, so a sealed key this server
    // cannot open is a 500 even for an `app_transaction`-only post. An App Store receipt is verified
    // from Apple's signed transactions without the key (`withStoreSecretsOrNone`), so a key that
    // cannot be opened never blocks an iOS purchase.
    let store_app = match store {
        ReceiptStore::Paddle
        | ReceiptStore::Play
        | ReceiptStore::Stripe
        | ReceiptStore::Galaxy
        | ReceiptStore::Roku => Some(opened_store_app(state, &client, &app_id).await?),
        ReceiptStore::Apple => Some(crate::store_secrets::with_store_secrets_or_none(
            state,
            store_app_row(&client, &app_id).await?,
        )),
        ReceiptStore::TestStore | ReceiptStore::Amazon => None,
    };

    // An `app_transaction`-only post proves no purchase, exactly like
    // `const verified = input.fetchToken ? await adapter.verify(...) : []`.
    let mut play_extras = Vec::new();
    let purchases = match (&store_app, store) {
        _ if !input.has_fetch_token => Vec::new(),
        (_, ReceiptStore::Amazon) => {
            let verified = verify_amazon(state, &client, &app_id, &input, now).await;
            with_credential_health(&client, &app_id, verified, now).await?
        }
        (Some(app), ReceiptStore::Paddle) => {
            verify_paddle(state, &client, app, &input, now).await?
        }
        (Some(app), ReceiptStore::Apple) => {
            let catalog = Catalog::load(&client, &app_id).await?;
            let verified =
                crate::apple_receipts::verify_apple(state, app, &input, &catalog, now).await;
            with_credential_health(&client, &app.id, verified, now).await?
        }
        (Some(app), ReceiptStore::Play) => {
            let catalog = Catalog::load(&client, &app_id).await?;
            let verified =
                crate::google_receipts::verify_google(state, app, &input, &catalog, now).await;
            let verified = with_credential_health(&client, &app.id, verified, now).await?;
            play_extras = verified.extras;
            verified.purchases
        }
        (Some(app), ReceiptStore::Galaxy) => {
            let catalog = Catalog::load(&client, &app_id).await?;
            let verified =
                crate::galaxy_receipts::verify_galaxy(state, app, &input, &catalog, now).await;
            with_credential_health(&client, &app.id, verified, now).await?
        }
        (Some(app), ReceiptStore::Stripe) => {
            let verified =
                crate::stripe_receipts::verify_stripe(state, &client, app, &input, now).await;
            with_credential_health(&client, &app.id, verified, now).await?
        }
        (Some(app), ReceiptStore::Roku) => {
            let catalog = Catalog::load(&client, &app_id).await?;
            let verified =
                crate::roku_receipts::verify_roku(state, app, &input, &catalog, now).await;
            with_credential_health(&client, &app.id, verified, now).await?
        }
        _ => {
            let catalog = Catalog::load(&client, &app_id).await?;
            verify_test_store(&input, &catalog)?
        }
    };
    // `mergeStoredState`: a re-posted Amazon, Stripe or Paddle purchase keeps what notifications
    // recorded.
    let purchases = merge_stored_state(&client, &auth.project_id, purchases, now).await?;
    let context = ApplyContext {
        project_id: auth.project_id.clone(),
        app_id: Some(app_id),
        app_user_id: app_user_id.clone(),
        now,
        presented_offering_id: input.presented_offering_id.clone(),
        customer_created: created,
        from_device: true,
    };
    let customer = apply_purchases(&mut client, customer, &purchases, &context).await?;
    // The generic purchase shape carries neither Google field; they are written once the row exists.
    crate::google_receipts::write_extras(&client, &auth.project_id, &play_extras).await?;
    fr_db::models::touch_customer(&client, &customer.id, now).await?;

    let (domain_state, entitlement_map) =
        sdk::customer_state(&client, &auth.project_id, &customer).await?;
    let info = build_customer_info(
        &domain_state,
        &entitlement_map,
        now,
        CustomerInfoOptions {
            include_attributes: auth.kind == KeyKind::Secret,
        },
    );
    let mut body =
        serde_json::to_value(&info).map_err(|error| SdkError::Internal(error.to_string()))?;
    // `for (const p of purchases) purchased_products[p.productIdentifier] = { should_consume: ... }`
    let mut purchased_products = Map::new();
    for purchase in &purchases {
        let (product_identifier, should_consume) = match purchase {
            VerifiedPurchase::Subscription(subscription) => {
                (&subscription.product_identifier, false)
            }
            VerifiedPurchase::NonSubscription(purchase) => {
                (&purchase.product_identifier, purchase.is_consumable)
            }
        };
        purchased_products.insert(
            product_identifier.clone(),
            json!({ "should_consume": should_consume }),
        );
    }
    if let Value::Object(map) = &mut body {
        map.insert(
            "purchased_products".to_owned(),
            Value::Object(purchased_products),
        );
    }
    drop(client);
    // `c.json({ ...body, purchased_products })`: always 200, even when the customer was created.
    Ok((StatusCode::OK, body))
}

/// The store adapter a receipt goes to (`deps.stores[storeFor(app.type)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReceiptStore {
    TestStore,
    Amazon,
    Paddle,
    Apple,
    Play,
    Stripe,
    Galaxy,
    Roku,
}

/// The app row the store adapters read (credentials, bundle id, sealed secrets).
async fn store_app_row(
    client: &fr_db::Client,
    app_id: &str,
) -> Result<fr_db::notifications::NotificationAppRow, SdkError> {
    fr_db::notifications::notification_app(client, app_id)
        .await?
        .ok_or_else(|| SdkError::UnsupportedReceipt("This API key names no store app.".to_owned()))
}

/// `withStoreSecrets`: the app with its sealed keys opened; a sealed value this server cannot open
/// is a 500 `7101`, never a 4xx.
async fn opened_store_app(
    state: &AppState,
    client: &fr_db::Client,
    app_id: &str,
) -> Result<fr_db::notifications::NotificationAppRow, SdkError> {
    let app = store_app_row(client, app_id).await?;
    crate::store_secrets::with_store_secrets(state, app).map_err(|error| {
        SdkError::StoreCredentials(format!(
            "The app's store credentials could not be opened: {error}"
        ))
    })
}

/// `credentialFailureOf` (`services/credential-health.ts`) for the answers the receipt adapters
/// build: an App Store key problem (500 `7234`), and "<Store> credentials problem: ..." for Google
/// Play (503), Amazon, Stripe and Paddle (500).
pub(crate) fn credential_failure_of(error: &SdkError) -> Option<&str> {
    match error {
        SdkError::AppleKeyProblem(message) => Some(message),
        SdkError::StoreProblem(message)
            if message.starts_with("Google Play credentials problem") =>
        {
            Some(message)
        }
        SdkError::StoreCredentials(message)
            if ["Amazon", "Stripe", "Paddle", "Roku", "Galaxy"]
                .iter()
                .any(|store| message.starts_with(&format!("{store} credentials problem"))) =>
        {
            Some(message)
        }
        _ => None,
    }
}

/// `withCredentialHealth`: a verification the store refused for the app's credentials marks the
/// app failing, then the error is answered unchanged.
async fn with_credential_health<T>(
    client: &fr_db::Client,
    app_id: &str,
    verified: Result<T, SdkError>,
    now: DateTime<Utc>,
) -> Result<T, SdkError> {
    if let Err(error) = &verified
        && let Some(message) = credential_failure_of(error)
        && let Err(write) =
            fr_db::stripe::record_credential_failure(client, app_id, message, now).await
    {
        eprintln!("Recording a store credentials failure failed: {write}");
    }
    verified
}

// ---- Request body ------------------------------------------------------------------------------

/// `ReceiptInput` from `apps/server/src/stores/types.ts`, restricted to what this route reads.
pub(crate) struct ReceiptInput {
    /// The raw token text. Only a JSON string can ever match `test_<epoch>_<uuid>`.
    pub(crate) fetch_token: Option<String>,
    /// `b.fetch_token ?? null` is truthy (the required-token check, before verification).
    pub(crate) has_fetch_token: bool,
    /// `!!b.app_transaction`: the App Store's JWS app transaction, not verified here.
    pub(crate) has_app_transaction: bool,
    pub(crate) product_ids: Vec<String>,
    pub(crate) platform_products: Vec<String>,
    /// `platformProducts`: every `platform_product_ids` entry with its Play base plan.
    pub(crate) platform_entries: Vec<PlatformProduct>,
    /// `b.store_user_id`: the Amazon user id (Amazon receipts only).
    pub(crate) store_user_id: Option<String>,
    /// `Number.isFinite(Number(b.price))` with `null` excluded.
    pub(crate) price: Option<f64>,
    pub(crate) currency: Option<String>,
    pub(crate) store_country: Option<String>,
    pub(crate) normal_duration: Option<String>,
    pub(crate) presented_offering_id: Option<String>,
    /// `X-Is-Sandbox: true`: what an old StoreKit 1 receipt without an environment attribute is.
    pub(crate) is_sandbox_header: bool,
    /// `b.trial_duration` / `b.intro_duration`: the Roku SDK's free-trial and intro periods.
    pub(crate) trial_duration: Option<String>,
    pub(crate) intro_duration: Option<String>,
}

/// One `platform_product_ids` entry (`{ product_id, base_plan_id }`).
pub(crate) struct PlatformProduct {
    pub(crate) product_id: Option<String>,
    pub(crate) base_plan_id: Option<String>,
}

/// The receipt fields of the body, read in the TypeScript's order and with its coercions.
///
/// `is_restore` is parsed by the TypeScript but the Test Store adapter never reads it: re-posting
/// the same token is the whole restore path, flag or not.
fn parse_receipt_input(body: &Value, headers: &HeaderMap) -> Result<ReceiptInput, SdkError> {
    let map = match body {
        Value::Object(map) => Some(map),
        _ => None,
    };
    let get = |key: &str| map.and_then(|map| map.get(key));

    let fetch_token = get("fetch_token").filter(|value| !value.is_null());
    let has_fetch_token = fetch_token.is_some_and(js_truthy);
    let fetch_token = fetch_token.and_then(|value| value.as_str().map(str::to_owned));

    let product_ids = match get("product_ids") {
        Some(Value::Array(items)) => items.iter().filter_map(product_identifier).collect(),
        _ => match get("product_id") {
            Some(value) if js_truthy(value) => product_identifier(value).into_iter().collect(),
            _ => Vec::new(),
        },
    };
    let platform_products = match get("platform_product_ids") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.get("product_id"))
            .filter_map(product_identifier)
            .collect(),
        _ => Vec::new(),
    };
    // `{ productId: p.product_id, basePlanId: p.base_plan_id }` for every entry.
    let platform_entries = match get("platform_product_ids") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| PlatformProduct {
                product_id: item.get("product_id").and_then(product_identifier),
                base_plan_id: item.get("base_plan_id").and_then(product_identifier),
            })
            .collect(),
        _ => Vec::new(),
    };

    Ok(ReceiptInput {
        fetch_token,
        has_fetch_token,
        has_app_transaction: get("app_transaction").is_some_and(js_truthy),
        product_ids,
        platform_products,
        platform_entries,
        store_user_id: get("store_user_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        price: match get("price") {
            None | Some(Value::Null) => None,
            Some(value) => js_number(value),
        },
        currency: get("currency").and_then(Value::as_str).map(str::to_owned),
        store_country: get("store_country")
            .and_then(Value::as_str)
            .map(str::to_owned),
        normal_duration: get("normal_duration")
            .and_then(Value::as_str)
            .map(str::to_owned),
        presented_offering_id: get("presented_offering_identifier")
            .and_then(Value::as_str)
            .map(str::to_owned),
        is_sandbox_header: sdk::header_str(headers, "x-is-sandbox") == Some("true"),
        trial_duration: get("trial_duration")
            .and_then(Value::as_str)
            .map(str::to_owned),
        intro_duration: get("intro_duration")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// `b.product_ids[i] ?? b.product_id`: SDKs send strings; a scalar is coerced the way a text column
/// receives it, and an object or array is not a product id.
fn product_identifier(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(_) | Value::Bool(_) => Some(sdk::js_string(value)),
        _ => None,
    }
}

/// JavaScript truthiness of a JSON value (undefined is `None` at the call sites).
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `Number.isFinite(Number(value))`; `None` is JavaScript's `NaN` or a non-finite number.
fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()),
        Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                // `Number("") === 0` and `Number("  ") === 0`.
                return Some(0.0);
            }
            trimmed
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
        }
        Value::Null => Some(0.0),
        // `Number([]) === 0`, `Number([x]) === Number(x)`, `Number([1, 2]) === NaN`.
        Value::Array(items) => match items.as_slice() {
            [] => Some(0.0),
            [one] => js_number(one),
            _ => None,
        },
        Value::Object(_) => None,
    }
}

// ---- Attributes --------------------------------------------------------------------------------

/// `setAttributes(resolveDeviceAttributes(b.attributes, c))` for a receipt.
///
/// The `$ip` and `$deviceVersion` placeholders the SDKs send are filled from the request headers;
/// every value is upserted (a newer `updated_at_ms` wins; a stored attribution value is kept), and
/// the `customer_attribution` row is rebuilt when an attribution key was written.
async fn write_attributes(
    client: &fr_db::Client,
    customer_id: &str,
    attributes: &Value,
    headers: &HeaderMap,
    now: DateTime<Utc>,
) -> Result<(), SdkError> {
    let Value::Object(map) = attributes else {
        return Ok(());
    };
    let ip = client_ip(headers);
    let device_version = device_version(headers);
    let mut out = Vec::with_capacity(map.len());
    for (key, raw) in map {
        let mut value = raw.get("value").and_then(attribute_value);
        let updated_at_ms = raw
            .get("updated_at_ms")
            .and_then(js_integer)
            .unwrap_or_else(|| now.timestamp_millis());
        if key == "$ip" && value.as_deref() == Some("true") {
            value = Some(ip.clone());
        }
        if key == "$deviceVersion" && value.as_deref() == Some("true") {
            match &device_version {
                Some(version) => value = Some(version.clone()),
                // `if (!value) delete out.$deviceVersion`
                None => continue,
            }
        }
        out.push(AttributeValues {
            key: key.clone(),
            value,
            updated_at_ms,
        });
    }
    // `setAttributes(…, { attributionOnce: true })`, then the attribution row is rebuilt.
    let writes: Vec<fr_db::sdk_surface::AttributeWrite> = out
        .into_iter()
        .map(|attribute| (attribute.key, attribute.value, attribute.updated_at_ms))
        .collect();
    fr_db::sdk_surface::set_attributes(client, customer_id, &writes, true).await?;
    fr_db::customers::sync_attribution_after_write(
        client,
        customer_id,
        writes.iter().map(|(key, _, _)| key.as_str()),
        now,
    )
    .await?;
    Ok(())
}

/// `String(raw.value)`, with `null`, `undefined` and `""` becoming a null value.
fn attribute_value(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(value) if value.is_empty() => None,
        other => Some(sdk::js_string(other)),
    }
}

/// An attribute timestamp: a JSON integer, or a numeric string, that fits a `bigint` column.
fn js_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|number| number.fract() == 0.0)
                .and_then(|number| number.to_string().parse().ok())
        }),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
}

/// `clientIp`: Cloudflare's header, then the first proxy hop, then the real-IP header.
fn client_ip(headers: &HeaderMap) -> String {
    if let Some(value) = sdk::header_str(headers, "cf-connecting-ip") {
        return value.to_owned();
    }
    if let Some(value) = sdk::header_str(headers, "x-forwarded-for")
        && let Some(first) = value.split(',').next()
        && !first.trim().is_empty()
    {
        return first.trim().to_owned();
    }
    if let Some(value) = sdk::header_str(headers, "x-real-ip") {
        return value.to_owned();
    }
    "unknown".to_owned()
}

/// `resolveDeviceAttributes`' `$deviceVersion` value: the device name and the OS, or nothing.
fn device_version(headers: &HeaderMap) -> Option<String> {
    let device = sdk::header_str(headers, "x-platform-device").unwrap_or("");
    let os = [
        sdk::header_str(headers, "x-platform").unwrap_or(""),
        sdk::header_str(headers, "x-platform-version").unwrap_or(""),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    let value = [device, os.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    (!value.is_empty()).then(|| truncate_utf16(&value, 500))
}

// ---- Test Store verification -------------------------------------------------------------------

/// `testStore.verify`: one verified purchase, or the exact 400 body.
fn verify_test_store(
    input: &ReceiptInput,
    catalog: &Catalog,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let token = input.fetch_token.as_deref().unwrap_or("");
    let epoch_ms = parse_test_token(token).ok_or_else(|| {
        SdkError::InvalidReceipt("The receipt is not a valid Test Store purchase token.".to_owned())
    })?;
    let purchase_date = DateTime::from_timestamp_millis(epoch_ms).ok_or_else(|| {
        SdkError::Internal(format!("test receipt date {epoch_ms} is out of range"))
    })?;

    let product_id = input
        .product_ids
        .first()
        .or_else(|| input.platform_products.first())
        .filter(|product_id| !product_id.is_empty())
        .ok_or_else(|| {
            SdkError::InvalidReceipt("product_id is required for Test Store purchases.".to_owned())
        })?
        .clone();

    // `catalog.productType(productId) ?? (input.normalDuration ? "subscription" : "non_consumable")`
    let product_type = catalog
        .product_type(&product_id)
        .unwrap_or_else(|| {
            if input
                .normal_duration
                .as_deref()
                .is_some_and(|duration| !duration.is_empty())
            {
                "subscription"
            } else {
                "non_consumable"
            }
        })
        .to_owned();

    // The native SDKs post the price they showed; purchases-js posts none and the catalog's Test
    // Store price in that currency (or the store country's) answers instead.
    let price = match (input.price, input.currency.as_deref()) {
        (Some(amount), Some(currency)) if !currency.is_empty() => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        _ => catalog.product_price(
            &product_id,
            input.currency.as_deref(),
            alpha2(input.store_country.as_deref()).as_deref(),
        ),
    };

    if product_type == "subscription" {
        let duration = catalog
            .product_duration(&product_id)
            .or_else(|| input.normal_duration.clone())
            .unwrap_or_else(|| "P1M".to_owned());
        let expires_date = add_duration(purchase_date, &duration, 1)
            .ok_or_else(|| SdkError::BadDuration(duration.clone()))?;
        Ok(vec![VerifiedPurchase::Subscription(VerifiedSubscription {
            store: Store::TestStore,
            store_key: token.to_owned(),
            product_identifier: product_id,
            product_plan_identifier: None,
            is_sandbox: true,
            purchase_date,
            original_purchase_date: purchase_date,
            expires_date: Some(expires_date),
            period_type: PeriodType::Normal,
            ownership_type: OwnershipType::Purchased,
            unsubscribe_detected_at: None,
            billing_issues_detected_at: None,
            grace_period_expires_date: None,
            refunded_at: None,
            store_transaction_id: token.to_owned(),
            original_transaction_id: token.to_owned(),
            price,
            country_code: input.store_country.clone(),
            auto_renew_product_id: None,
            // `undefined` in the TypeScript: the Test Store says nothing, so a stored value stays.
            price_increase_status: Reported::Unstated,
            cancel_reason: Reported::Unstated,
            // `offerType: null, offerId: null`: the Test Store states there is no offer.
            offer_type: None,
            offer_id: None,
            eligible_win_back_offer_ids: Reported::Unstated,
            app_account_token: None,
            revocation_reason: None,
            replaces_store_key: None,
            replaced_expires_date: None,
            auto_resume_date: None,
            chain_transaction_ids: Vec::new(),
            replaced_order_ids: Vec::new(),
            plan_and_offer_unstated: false,
        })])
    } else {
        Ok(vec![VerifiedPurchase::NonSubscription(VerifiedOneTime {
            store: Store::TestStore,
            product_identifier: product_id,
            store_transaction_id: token.to_owned(),
            is_sandbox: true,
            is_consumable: product_type == "consumable",
            purchase_date,
            refunded_at: None,
            price,
            country_code: input.store_country.clone(),
            app_account_token: None,
            revocation_reason: None,
        })])
    }
}

/// `^test_(\d+)_([\w-]+)$` (JavaScript `\d` is ASCII, `\w` is `[A-Za-z0-9_]`), returning the epoch.
fn parse_test_token(token: &str) -> Option<i64> {
    let rest = token.strip_prefix("test_")?;
    let digits_end = rest
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return None;
    }
    let (digits, after) = rest.split_at(digits_end);
    let suffix = after.strip_prefix('_')?;
    if suffix.is_empty()
        || !suffix
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return None;
    }
    digits.parse().ok()
}

/// `addDuration`: an ISO 8601 `P1W` / `P1M` / `P1Y` / `P3D` added the way JavaScript's
/// `setUTCFullYear` → `setUTCMonth` → `setUTCDate` do, including the end-of-month rollover.
pub(crate) fn add_duration(
    date: DateTime<Utc>,
    duration: &str,
    times: i64,
) -> Option<DateTime<Utc>> {
    let (years, months, weeks, days) = parse_duration(duration)?;
    let naive = date.naive_utc();
    let year = i64::from(naive.year()) + years.checked_mul(times)?;
    let month_index = i64::from(naive.month0()) + months.checked_mul(times)?;
    let year = year + month_index.div_euclid(12);
    let month = u32::try_from(month_index.rem_euclid(12)).ok()? + 1;
    let year = i32::try_from(year).ok()?;
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let extra_days = i64::from(naive.day() - 1)
        + weeks
            .checked_mul(7)?
            .checked_add(days)?
            .checked_mul(times)?;
    let target = first.checked_add_signed(chrono::Duration::days(extra_days))?;
    Some(DateTime::from_naive_utc_and_offset(
        target.and_time(naive.time()),
        Utc,
    ))
}

/// The `^P(?:(\d+)Y)?(?:(\d+)M)?(?:(\d+)W)?(?:(\d+)D)?$` groups, in order.
fn parse_duration(duration: &str) -> Option<(i64, i64, i64, i64)> {
    let mut rest = duration.strip_prefix('P')?;
    if rest.is_empty() {
        return Some((0, 0, 0, 0));
    }
    let mut values = [0_i64; 4];
    for (index, unit) in ['Y', 'M', 'W', 'D'].into_iter().enumerate() {
        let Some(position) = rest.find(unit) else {
            continue;
        };
        let digits = &rest[..position];
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        values[index] = digits.parse().ok()?;
        rest = &rest[position + unit.len_utf8()..];
    }
    rest.is_empty()
        .then_some((values[0], values[1], values[2], values[3]))
}

// The store-action tests live here, not under `tests/`: the gateway traits are inside the crate.
#[cfg(test)]
#[path = "store_actions_tests.rs"]
mod store_actions_tests;

// ---- Amazon -----------------------------------------------------------------------------------

/// `amazonStore.verify`: the receipt id and the Amazon user id go to RVS, which is the only source
/// of truth for dates and state, and its receipt is mapped to one verified purchase.
async fn verify_amazon(
    state: &AppState,
    client: &fr_db::Client,
    app_id: &str,
    input: &ReceiptInput,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let receipt_id = input
        .fetch_token
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let Some(receipt_id) = receipt_id else {
        return Err(SdkError::InvalidReceipt(
            "fetch_token (the Amazon receipt id) is required.".to_owned(),
        ));
    };
    let store_user_id = input
        .store_user_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let Some(store_user_id) = store_user_id else {
        return Err(SdkError::InvalidReceipt(
            "store_user_id (the Amazon user id) is required for Amazon receipts.".to_owned(),
        ));
    };
    let app = fr_db::notifications::notification_app(client, app_id)
        .await?
        .ok_or_else(|| {
            SdkError::UnsupportedReceipt(
                "This API key does not belong to an Amazon Appstore app.".to_owned(),
            )
        })?;
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| SdkError::StoreCredentials(error.to_string()))?;
    // An Amazon app with no shared key is a 500 the device keeps retrying, never a 4xx.
    let secret = fr_stores::amazon::shared_secret_of(&app.credentials)
        .ok_or_else(|| {
            SdkError::StoreCredentials(
                fr_stores::amazon::AmazonApiError::missing_shared_secret().message,
            )
        })?
        .to_owned();
    let rvs = crate::state::amazon_client::rvs(state).ok_or_else(|| {
        SdkError::StoreProblem(
            "The Amazon Store could not be reached: no Amazon transport is configured.".to_owned(),
        )
    })?;
    let verified = rvs
        .verify_with_secret(&secret, store_user_id, receipt_id)
        .await
        .map_err(amazon_failure)?;
    let mut receipt = verified.receipt;
    if let Some(returned) = receipt.receipt_id.as_deref()
        && returned != receipt_id
    {
        return Err(SdkError::InvalidReceipt(
            "Amazon returned a different receipt.".to_owned(),
        ));
    }
    // `mapReceipt({ ...receipt, receiptId })`: the posted id names the chain even when RVS omits it.
    receipt.receipt_id = Some(receipt_id.to_owned());
    let catalog = Catalog::load(client, app_id).await?;
    let ctx = fr_stores::amazon::MapContext {
        catalog: &catalog,
        now,
        sandbox: verified.sandbox,
        posted: Some(fr_stores::amazon::Posted {
            product_id: input.product_ids.first().cloned(),
            price: input.price,
            currency: input.currency.clone(),
            country: input.store_country.clone(),
        }),
    };
    Ok(vec![fr_stores::amazon::map_receipt(&receipt, &ctx)])
}

/// `toRCError` for Amazon: a bad or cancelled receipt is 400 `7103`, a key problem 500 `7101`,
/// anything temporary 503 `7101` so the device keeps the purchase and retries.
fn amazon_failure(error: fr_stores::amazon::AmazonApiError) -> SdkError {
    use fr_stores::amazon::AmazonErrorKind;
    match error.kind {
        AmazonErrorKind::InvalidReceipt | AmazonErrorKind::Cancelled => {
            SdkError::InvalidReceipt(error.message)
        }
        AmazonErrorKind::Credentials => {
            SdkError::StoreCredentials(format!("Amazon credentials problem: {}", error.message))
        }
        AmazonErrorKind::Transient => SdkError::StoreProblem(format!(
            "Amazon is temporarily unavailable: {}. Try again later.",
            error.message
        )),
    }
}

// ---- Paddle ------------------------------------------------------------------------------------

/// Why a Paddle receipt could not be verified, before it becomes the SDK's answer
/// (`paddleReceiptError`).
enum PaddleReceiptFailure {
    /// `PaddleApiError`: `toRCError` decides the status.
    Api(fr_stores::paddle::PaddleApiError),
    /// `PaddleNotYetPaid`: a checkout not finished yet, 503 so the backend posts it again.
    NotYetPaid(String),
    /// The `RCError` the client throws itself (no key), passed through unchanged.
    Sdk(SdkError),
}

impl From<fr_stores::paddle::PaddleApiError> for PaddleReceiptFailure {
    fn from(error: fr_stores::paddle::PaddleApiError) -> Self {
        Self::Api(error)
    }
}

impl From<crate::paddle_client::PaddleFailure> for PaddleReceiptFailure {
    fn from(failure: crate::paddle_client::PaddleFailure) -> Self {
        use crate::paddle_client::PaddleFailure;
        match failure {
            PaddleFailure::Api(error) => Self::Api(error),
            // `paddleKeyOf(app)` is null for both: the client's own 500 `7101`.
            PaddleFailure::NoKey(_) | PaddleFailure::Sealed => Self::Sdk(
                SdkError::StoreCredentials(fr_stores::paddle::missing_key_message()),
            ),
        }
    }
}

impl From<fr_stores::paddle::MapError> for PaddleReceiptFailure {
    fn from(error: fr_stores::paddle::MapError) -> Self {
        match error {
            fr_stores::paddle::MapError::NotYetPaid => Self::NotYetPaid(error.message()),
            fr_stores::paddle::MapError::Api(error) => Self::Api(error),
        }
    }
}

impl From<fr_db::models::QueryError> for PaddleReceiptFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Sdk(SdkError::Query(error))
    }
}

impl From<PaddleReceiptFailure> for SdkError {
    /// `paddleReceiptError` + `toRCError`: what will never work is 400 `7103`, a key problem 500
    /// `7101`, anything that may work later 503 `7101`.
    fn from(failure: PaddleReceiptFailure) -> Self {
        use fr_stores::paddle::PaddleErrorKind;
        match failure {
            PaddleReceiptFailure::NotYetPaid(message) => SdkError::StoreProblem(format!(
                "{message} Post it again once Paddle reports the payment."
            )),
            PaddleReceiptFailure::Api(error) => match error.kind {
                PaddleErrorKind::NotFound | PaddleErrorKind::Invalid => {
                    SdkError::InvalidReceipt(format!("Paddle: {}", error.message))
                }
                PaddleErrorKind::Credentials => SdkError::StoreCredentials(format!(
                    "Paddle credentials problem: {}",
                    error.message
                )),
                PaddleErrorKind::Transient => SdkError::StoreProblem(format!(
                    "Paddle is temporarily unavailable: {}. Try again later.",
                    error.message
                )),
            },
            PaddleReceiptFailure::Sdk(error) => error,
        }
    }
}

/// `paddleStore.verify`: the developer's backend posts `fetch_token` = `sub_…` or `txn_…`, and
/// everything is read from Paddle's API with the app's key. A credentials failure marks the app
/// failing (`withCredentialHealth`) before the 500 is answered.
async fn verify_paddle(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let token = input
        .fetch_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return Err(SdkError::InvalidReceipt(
            "fetch_token (a Paddle subscription or transaction id) is required.".to_owned(),
        ));
    };
    match paddle_purchases_for_token(state, client, app, token, now).await {
        Ok(purchases) => Ok(purchases),
        Err(failure) => {
            let error = SdkError::from(failure);
            // `credentialFailureOf`: only "Paddle credentials problem: …" marks the app failing (a
            // missing key is the developer's setup, not a refused key).
            if let SdkError::StoreCredentials(message) = &error
                && message.starts_with("Paddle credentials problem")
                && let Err(write) =
                    fr_db::stripe::record_credential_failure(client, &app.id, message, now).await
            {
                eprintln!("Recording a Paddle credentials failure failed: {write}");
            }
            Err(error)
        }
    }
}

/// `purchasesForToken`: the subscription, a subscription's transaction (its subscription), or the
/// items of a one-time transaction.
async fn paddle_purchases_for_token(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    token: &str,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, PaddleReceiptFailure> {
    use fr_stores::paddle::PaddleApiError;
    let Some(gateway) = state.paddle_gateway() else {
        return Err(PaddleApiError::transient("Paddle could not be reached").into());
    };
    let reader = crate::paddle_client::PaddleReader::from_credentials(
        &app.credentials,
        &app.secret_hints,
        gateway,
    )?;
    let sandbox = crate::paddle_notifications::is_sandbox(&app.credentials);
    let catalog = crate::paddle_notifications::PaddleCatalog {
        products: fr_db::catalog::products_for_app(client, &app.id).await?,
    };
    let subscription_id = if is_paddle_id(token, "sub_") {
        token.to_owned()
    } else if is_paddle_id(token, "txn_") {
        let transaction = reader.transaction(token).await?;
        match transaction.status.as_str() {
            "canceled" => {
                return Err(PaddleApiError::invalid(
                    "The Paddle transaction was canceled without a payment.",
                )
                .into());
            }
            "draft" | "ready" => {
                return Err(PaddleReceiptFailure::NotYetPaid(
                    "The Paddle transaction is not paid yet (checkout not completed).".to_owned(),
                ));
            }
            _ => {}
        }
        match transaction.subscription_id.clone() {
            Some(id) => id,
            None => {
                if transaction.status == "billed" || transaction.status == "past_due" {
                    return Err(PaddleReceiptFailure::NotYetPaid(
                        "The Paddle transaction is billed but not paid yet.".to_owned(),
                    ));
                }
                let purchases = fr_stores::paddle::map_one_time(
                    &transaction,
                    &fr_stores::paddle::OneTimeContext {
                        catalog: &catalog,
                        now,
                        sandbox,
                    },
                )?;
                return Ok(purchases
                    .into_iter()
                    .map(VerifiedPurchase::NonSubscription)
                    .collect());
            }
        }
    } else {
        return Err(PaddleApiError::invalid(
            "fetch_token must be a Paddle subscription id (sub_…) or transaction id (txn_…).",
        )
        .into());
    };
    let (subscription, paid, latest) = reader.read_subscription(&subscription_id).await?;
    // The receipt's `storedPeriod` names the period's transaction, start and price, not its end.
    let stored =
        purchases::subscription_by_store_key(client, &app.project_id, "paddle", &subscription.id)
            .await?
            .map(|row| fr_stores::paddle::StoredPeriod {
                store_transaction_id: row.store_transaction_id.clone(),
                purchase_date: row.purchase_date,
                price: crate::paddle_notifications::row_price(
                    row.price_amount,
                    row.price_currency.as_deref(),
                ),
                expires_date: None,
            });
    let purchase = fr_stores::paddle::map_subscription(
        &subscription,
        &fr_stores::paddle::MapContext {
            catalog: &catalog,
            now,
            sandbox,
            paid: paid.as_ref(),
            latest: latest.as_ref(),
            stored: stored.as_ref(),
        },
    )?;
    Ok(vec![VerifiedPurchase::Subscription(purchase)])
}

/// `/^sub_[a-z0-9]+$/` and `/^txn_[a-z0-9]+$/`.
fn is_paddle_id(token: &str, prefix: &str) -> bool {
    token.strip_prefix(prefix).is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// Stores whose receipt re-posts are merged with the stored chain (`MERGED_ON_RECEIPT`): their
/// receipts carry no refund or first-seen history.
const MERGED_ON_RECEIPT: [Store; 5] = [
    Store::Amazon,
    Store::Stripe,
    Store::Paddle,
    Store::Roku,
    Store::Galaxy,
];

/// `mergeStoredState`: a purchase posted again keeps what notifications recorded. Without it a
/// re-post after a refund would clear the refund (a false REFUND_REVERSED), and every post would
/// move the first time a billing issue or cancellation was seen. Other stores pass unchanged.
async fn merge_stored_state(
    client: &fr_db::Client,
    project_id: &str,
    purchases: Vec<VerifiedPurchase>,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let mut out = Vec::with_capacity(purchases.len());
    for purchase in purchases {
        let merged = match purchase {
            VerifiedPurchase::Subscription(subscription)
                if MERGED_ON_RECEIPT.contains(&subscription.store) =>
            {
                let row = purchases::subscription_by_store_key(
                    client,
                    project_id,
                    subscription.store.as_str(),
                    &subscription.store_key,
                )
                .await?;
                VerifiedPurchase::Subscription(match row {
                    Some(row) => fr_stores::paddle::merge_snapshot(
                        &subscription,
                        &crate::paddle_notifications::stored_chain(&row),
                        now,
                    ),
                    None => subscription,
                })
            }
            VerifiedPurchase::NonSubscription(mut one_time)
                if MERGED_ON_RECEIPT.contains(&one_time.store) =>
            {
                if let Some(row) = purchases::non_subscription_by_store_transaction(
                    client,
                    project_id,
                    one_time.store.as_str(),
                    &one_time.store_transaction_id,
                )
                .await?
                {
                    one_time.refunded_at = one_time.refunded_at.or(row.refunded_at);
                    if one_time.price.is_none() {
                        one_time.price = crate::paddle_notifications::row_price(
                            row.price_amount,
                            row.price_currency.as_deref(),
                        );
                    }
                }
                VerifiedPurchase::NonSubscription(one_time)
            }
            other => other,
        };
        out.push(merged);
    }
    Ok(out)
}

/// `GET /v1/receipts/amazon/{store_user_id}/{receipt_id}`: RVS's receipt as Amazon returned it. The
/// SDK reads `termSku` and posts it as the product id.
async fn amazon_receipt(
    State(state): State<AppState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let mut response = match amazon_receipt_answer(&state, &uri, &headers, now).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

async fn amazon_receipt_answer(
    state: &AppState,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    _now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let auth = sdk::authorize(&client, headers).await?;
    let app_id = auth.app_id.clone().ok_or(SdkError::MissingPlatform)?;
    let app = fr_db::notifications::notification_app(&client, &app_id)
        .await?
        .ok_or_else(|| {
            SdkError::UnsupportedReceiptRequest(
                "This API key does not belong to an Amazon Appstore app.".to_owned(),
            )
        })?;
    if app.app_type != "amazon" {
        return Err(SdkError::UnsupportedReceiptRequest(
            "This API key does not belong to an Amazon Appstore app.".to_owned(),
        ));
    }
    // The receipt id can contain "/", which is why the route keeps the whole remainder: the store
    // user id ends at the first slash, the receipt id is everything after it.
    let rest = uri
        .path()
        .strip_prefix("/v1/receipts/amazon/")
        .unwrap_or_default();
    let (store_user_id, receipt_id) = match rest.find('/') {
        Some(slash) if slash > 0 && slash + 1 < rest.len() => {
            (safe_decode(&rest[..slash]), safe_decode(&rest[slash + 1..]))
        }
        _ => (String::new(), String::new()),
    };
    if store_user_id.is_empty() || receipt_id.is_empty() {
        return Err(SdkError::InvalidReceipt(
            "Expected /v1/receipts/amazon/{store_user_id}/{receipt_id}.".to_owned(),
        ));
    }
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| SdkError::StoreCredentials(error.to_string()))?;
    let secret = fr_stores::amazon::shared_secret_of(&app.credentials)
        .ok_or_else(|| {
            SdkError::StoreCredentials(
                fr_stores::amazon::AmazonApiError::missing_shared_secret().message,
            )
        })?
        .to_owned();
    let rvs = crate::state::amazon_client::rvs(state).ok_or_else(|| {
        SdkError::StoreProblem(
            "The Amazon Store could not be reached: no Amazon transport is configured.".to_owned(),
        )
    })?;
    let (receipt, _sandbox) = rvs
        .value_with_secret(&secret, &store_user_id, &receipt_id)
        .await
        .map_err(amazon_failure)?;
    Ok(receipt)
}

/// `safeDecode`: a malformed percent escape keeps the raw text instead of failing the route.
fn safe_decode(text: &str) -> String {
    crate::offerings::decode_uri_component(text).unwrap_or_else(|_| text.to_owned())
}

// ---- Catalog -----------------------------------------------------------------------------------

/// `productInfo(appId)` from `apps/server/src/repo/catalog.ts`.
pub(crate) struct Catalog {
    products: Vec<ProductRow>,
    /// `productsOf`'s map: only products with a default price have their per-currency rows.
    prices: BTreeMap<String, Vec<ProductPriceRow>>,
}

impl Catalog {
    pub(crate) async fn load(client: &fr_db::Client, app_id: &str) -> Result<Self, SdkError> {
        let products = catalog::products_for_app(client, app_id).await?;
        let priced: Vec<String> = products
            .iter()
            .filter(|product| product.test_store_price_micros.is_some())
            .map(|product| product.id.clone())
            .collect();
        let rows = catalog::product_prices_for(client, &priced).await?;
        let mut prices: BTreeMap<String, Vec<ProductPriceRow>> = BTreeMap::new();
        for row in rows {
            prices.entry(row.product_id.clone()).or_default().push(row);
        }
        Ok(Self { products, prices })
    }

    fn product(&self, store_identifier: &str) -> Option<&ProductRow> {
        self.products
            .iter()
            .find(|product| product.store_identifier == store_identifier)
    }

    /// `byId.get(id)?.type ?? byId.get(id.split(":")[0]!)?.type ?? null`.
    pub(crate) fn product_type(&self, store_identifier: &str) -> Option<&str> {
        self.product(store_identifier)
            .or_else(|| {
                self.product(
                    store_identifier
                        .split(':')
                        .next()
                        .unwrap_or(store_identifier),
                )
            })
            .map(|product| product.product_type.as_str())
    }

    /// `byId.get(id)?.duration ?? null` (no base-plan split, like `productDuration`).
    fn product_duration(&self, store_identifier: &str) -> Option<String> {
        self.product(store_identifier)
            .and_then(|product| product.duration.clone())
    }

    /// `productPrice(id, { currency, country })`: the default Test Store price, or the one in the
    /// wanted currency, or the one for the store country's currency.
    fn product_price(
        &self,
        store_identifier: &str,
        currency: Option<&str>,
        country: Option<&str>,
    ) -> Option<Price> {
        let product = self.product(store_identifier)?;
        let default = match (
            product.test_store_price_micros,
            product.test_store_price_currency.as_deref(),
        ) {
            (Some(micros), Some(currency)) if !currency.is_empty() => Some((currency, micros)),
            _ => None,
        };
        let entries = price_list(default, self.prices.get(&product.id));
        let chosen = pick_price(&entries, currency, country)?;
        Some(Price {
            amount: chosen.amount_micros as f64 / 1_000_000.0,
            currency: chosen.currency,
            tax: None,
        })
    }
}

/// The Stripe mappers' view of the catalog, the same facts.
impl fr_stores::stripe::Catalog for Catalog {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        Catalog::product_type(self, store_id)
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.product(store_id)
            .and_then(|product| product.duration.as_deref())
    }
}

/// The store mappers' view of the catalog: the product's type and its ISO 8601 period.
impl fr_stores::google::map::Catalog for Catalog {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        Catalog::product_type(self, store_id)
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.product(store_id)
            .and_then(|product| product.duration.as_deref())
    }
}

/// One price of a product.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PriceEntry {
    currency: String,
    amount_micros: i64,
}

/// `priceList`: the default price first, then every other currency alphabetically. The default
/// comes from its `product_prices` row when there is one (the row wins over the product column).
fn price_list(
    default: Option<(&str, i64)>,
    rows: Option<&Vec<ProductPriceRow>>,
) -> Vec<PriceEntry> {
    let mut by_currency: BTreeMap<String, PriceEntry> = BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let currency = row.currency.to_uppercase();
        by_currency.insert(
            currency.clone(),
            PriceEntry {
                currency,
                amount_micros: row.amount_micros,
            },
        );
    }
    let default = default.map(|(currency, amount_micros)| {
        let currency = currency.to_uppercase();
        by_currency.remove(&currency).unwrap_or(PriceEntry {
            currency,
            amount_micros,
        })
    });
    let mut out: Vec<PriceEntry> = default.into_iter().collect();
    out.extend(by_currency.into_values());
    out
}

/// `pickPrice`: the wanted currency, else the store country's currency, else the default (first).
fn pick_price(
    prices: &[PriceEntry],
    currency: Option<&str>,
    country: Option<&str>,
) -> Option<PriceEntry> {
    let find = |wanted: &str| {
        prices
            .iter()
            .find(|price| price.currency == wanted.to_uppercase())
            .cloned()
    };
    currency
        .and_then(find)
        .or_else(|| currency_of_country(country).and_then(find))
        .or_else(|| prices.first().cloned())
}

// ---- Purchases ---------------------------------------------------------------------------------

/// `ApplyContext` (`services/purchases.ts`). A receipt posts `fromDevice = true`; a store
/// notification passes `false`, so ownership never moves.
pub(crate) struct ApplyContext {
    pub(crate) project_id: String,
    pub(crate) app_id: Option<String>,
    pub(crate) app_user_id: String,
    pub(crate) now: DateTime<Utc>,
    pub(crate) presented_offering_id: Option<String>,
    /// The customer was created by this receipt: its first-seen moves back to the earliest purchase.
    pub(crate) customer_created: bool,
    /// Receipt posts transfer ownership; store notifications never do.
    pub(crate) from_device: bool,
}

/// `applyPurchases`: every purchase of the receipt, then the first-seen backdating and the reload.
pub(crate) async fn apply_purchases(
    client: &mut fr_db::Client,
    customer: CustomerRow,
    purchases: &[VerifiedPurchase],
    context: &ApplyContext,
) -> Result<CustomerRow, SdkError> {
    let mut owner = customer;
    for purchase in purchases {
        owner = match purchase {
            VerifiedPurchase::Subscription(subscription) => {
                apply_subscription(client, owner, subscription, context).await?
            }
            VerifiedPurchase::NonSubscription(purchase) => {
                apply_one_time(client, owner, purchase, context).await?
            }
        };
    }
    if context.customer_created
        && let Some(earliest) = purchases
            .iter()
            .map(|purchase| match purchase {
                VerifiedPurchase::Subscription(subscription) => subscription.original_purchase_date,
                VerifiedPurchase::NonSubscription(purchase) => purchase.purchase_date,
            })
            .min()
    {
        purchases::backdate_first_seen(client, &owner.id, earliest).await?;
        owner = fr_db::models::customer_by_id(client, &owner.id)
            .await?
            .unwrap_or(owner);
    }
    Ok(owner)
}

/// One promotional chain as the grant routes hand it to `applyPurchases` (`store: "promotional"`,
/// `periodType: "promotional"`, no price, no app).
pub(crate) struct PromotionalChain<'a> {
    pub(crate) project_id: &'a str,
    pub(crate) app_user_id: &'a str,
    pub(crate) store_key: &'a str,
    pub(crate) store_transaction_id: &'a str,
    pub(crate) product_identifier: &'a str,
    pub(crate) is_sandbox: bool,
    pub(crate) purchase_date: DateTime<Utc>,
    pub(crate) original_purchase_date: DateTime<Utc>,
    pub(crate) expires_date: Option<DateTime<Utc>>,
    /// The entitlement the chain unlocks, written on the row after the apply (the TypeScript's
    /// update of `entitlementIdentifier`).
    pub(crate) entitlement: &'a str,
    pub(crate) now: DateTime<Utc>,
}

/// A promotional grant or revocation through the purchase pipeline: the `subscriptions` row, the
/// derived INITIAL_PURCHASE / EXPIRATION events (no `app_id`) and their `transactions` rows, like
/// `applyPurchases(db, customer, [{ store: "promotional", … }], { appId: null, fromDevice: false })`.
pub(crate) async fn apply_promotional(
    client: &mut fr_db::Client,
    customer: CustomerRow,
    chain: &PromotionalChain<'_>,
) -> Result<CustomerRow, SdkError> {
    let purchase = VerifiedPurchase::Subscription(VerifiedSubscription {
        store: Store::Promotional,
        store_key: chain.store_key.to_owned(),
        product_identifier: chain.product_identifier.to_owned(),
        product_plan_identifier: None,
        is_sandbox: chain.is_sandbox,
        purchase_date: chain.purchase_date,
        original_purchase_date: chain.original_purchase_date,
        expires_date: chain.expires_date,
        period_type: PeriodType::Promotional,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at: None,
        billing_issues_detected_at: None,
        grace_period_expires_date: None,
        refunded_at: None,
        store_transaction_id: chain.store_transaction_id.to_owned(),
        original_transaction_id: chain.store_key.to_owned(),
        price: None,
        country_code: None,
        auto_renew_product_id: None,
        price_increase_status: Reported::Unstated,
        cancel_reason: Reported::Unstated,
        offer_type: None,
        offer_id: None,
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: None,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: true,
    });
    let context = ApplyContext {
        project_id: chain.project_id.to_owned(),
        app_id: None,
        app_user_id: chain.app_user_id.to_owned(),
        now: chain.now,
        presented_offering_id: None,
        customer_created: false,
        from_device: false,
    };
    let owner =
        apply_purchases(client, customer, std::slice::from_ref(&purchase), &context).await?;
    fr_db::ads::set_promotional_entitlement(
        client,
        chain.project_id,
        chain.store_key,
        chain.entitlement,
    )
    .await?;
    Ok(owner)
}

/// `applyFromStore` (`services/purchases.ts`): a purchase a store notified us about, with no device
/// to resolve ownership against.
///
/// The owner is the customer that already holds the chain, else the customer its `appAccountToken`
/// names, else (only with `credentials.track_new_purchases`) a new anonymous customer. Returns
/// `false` when the purchase is unknown and must not be created; that is what keeps
/// `apps.last_notification_at` still, exactly like the TypeScript.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_from_store(
    client: &mut fr_db::Client,
    project_id: &str,
    app_id: &str,
    purchase: &VerifiedPurchase,
    now: DateTime<Utc>,
    create_if_unknown: bool,
    app_user_id_hint: Option<&str>,
    presented_offering_id: Option<&str>,
) -> Result<bool, SdkError> {
    if let VerifiedPurchase::Subscription(subscription) = purchase {
        adopt_imported_chain(client, project_id, subscription, None).await?;
    }
    let owner_id = match purchase {
        VerifiedPurchase::Subscription(subscription) => purchases::subscription_by_store_key(
            client,
            project_id,
            subscription.store.as_str(),
            &subscription.store_key,
        )
        .await?
        .map(|row| row.customer_id),
        VerifiedPurchase::NonSubscription(one_time) => {
            purchases::non_subscription_by_store_transaction(
                client,
                project_id,
                one_time.store.as_str(),
                &one_time.store_transaction_id,
            )
            .await?
            .map(|row| row.customer_id)
        }
    };
    let mut owner = match &owner_id {
        Some(id) => fr_db::models::customer_by_id(client, id).await?,
        None => None,
    };
    if owner.is_none()
        && let Some(hint) = app_user_id_hint
    {
        owner = fr_db::models::find_customer(client, project_id, hint).await?;
    }
    // A purchase first recorded without its app user id belongs to the customer the store now
    // names: an anonymous owner is merged into it, as a receipt would, with SUBSCRIBER_ALIAS.
    if let Some(existing) = &owner
        && owner_id.is_some()
        && let Some(hint) = app_user_id_hint.filter(|hint| !is_anonymous(hint))
        && sdk::is_only_anonymous(client, existing).await?
    {
        let (target, _) =
            fr_db::models::get_or_create_customer(client, project_id, hint, now).await?;
        if target.id != existing.id {
            fr_db::models::merge_customers(client, &existing.id, &target.id, now).await?;
            crate::subscriber_alias::record_subscriber_alias(
                client,
                project_id,
                Some(app_id),
                &target.id,
                hint,
                purchase_is_sandbox(purchase),
                now,
            )
            .await?;
        }
        owner = Some(target);
    }
    let (owner, created) = match owner {
        Some(owner) => (owner, false),
        None => {
            if !create_if_unknown {
                return Ok(false);
            }
            let app_user_id = match app_user_id_hint {
                Some(hint) => hint.to_owned(),
                None => purchases::new_id(client, "$RCAnonymousID:", 32).await?,
            };
            let (owner, created) =
                fr_db::models::get_or_create_customer(client, project_id, &app_user_id, now)
                    .await?;
            (owner, created)
        }
    };
    let aliases = fr_db::models::aliases_of(client, &owner.id).await?;
    let app_user_id = aliases
        .iter()
        .find(|alias| !is_anonymous(alias))
        .cloned()
        .unwrap_or_else(|| owner.original_app_user_id.clone());
    let context = ApplyContext {
        project_id: project_id.to_owned(),
        app_id: Some(app_id.to_owned()),
        app_user_id,
        now,
        presented_offering_id: presented_offering_id.map(str::to_owned),
        customer_created: created,
        from_device: false,
    };
    apply_purchases(client, owner, std::slice::from_ref(purchase), &context).await?;
    Ok(true)
}

/// `adoptImportedChain(db, projectId, p, ownerId)` with the verified purchase's ids.
async fn adopt_imported_chain(
    client: &fr_db::Client,
    project_id: &str,
    purchase: &VerifiedSubscription,
    owner_id: Option<&str>,
) -> Result<(), SdkError> {
    crate::imported_chains::adopt_imported_chain(
        client,
        project_id,
        &crate::imported_chains::ChainIds {
            store: purchase.store.as_str(),
            store_key: &purchase.store_key,
            store_transaction_id: Some(&purchase.store_transaction_id),
            original_transaction_id: Some(&purchase.original_transaction_id),
            product_identifier: Some(&purchase.product_identifier),
            purchase_date: Some(purchase.purchase_date),
            original_purchase_date: Some(purchase.original_purchase_date),
            replaces_store_key: purchase.replaces_store_key.as_deref(),
            chain_transaction_ids: purchase.chain_transaction_ids.clone(),
            replaced_order_ids: purchase.replaced_order_ids.clone(),
        },
        owner_id,
    )
    .await?;
    Ok(())
}

/// One subscription chain: read, resolve ownership, write, derive events and ledger rows.
///
/// The read/write pair loops: when another request inserts the same chain between the read and the
/// insert, the chain is read again and applied over that row (the TypeScript's recursion), so the
/// purchase is recorded and announced once.
async fn apply_subscription(
    client: &mut fr_db::Client,
    customer: CustomerRow,
    purchase: &VerifiedSubscription,
    context: &ApplyContext,
) -> Result<CustomerRow, SdkError> {
    // A chain imported before its real store key was known takes that key now (instead of a second
    // row and a false INITIAL_PURCHASE).
    adopt_imported_chain(client, &context.project_id, purchase, Some(&customer.id)).await?;
    loop {
        let existing = purchases::subscription_by_store_key(
            client,
            &context.project_id,
            purchase.store.as_str(),
            &purchase.store_key,
        )
        .await?;
        let (owner, transfer_from) = match &existing {
            Some(row) => {
                let ownership = resolve_ownership(
                    client,
                    &customer,
                    &row.customer_id,
                    context,
                    purchase.is_sandbox,
                )
                .await?;
                (ownership.owner, ownership.transfer_from)
            }
            None => (customer.clone(), None),
        };
        let previous = existing
            .as_ref()
            .map(sdk::subscription_from_row)
            .transpose()?;
        let price_usd = usd_value(
            client,
            purchase.price.as_ref(),
            purchase.purchase_date,
            context.now,
        )
        .await?;
        // `p.productPlanIdentifier` is undefined for the Test Store and an unsigned StoreKit 1
        // receipt: keep the plan when the product is unchanged, drop it otherwise. A source that
        // states the plan (`MONTHLY`) wins.
        let product_plan_identifier =
            if purchase.store == Store::TestStore || purchase.plan_and_offer_unstated {
                existing.as_ref().and_then(|row| {
                    (row.product_identifier == purchase.product_identifier)
                        .then(|| row.product_plan_identifier.clone())
                        .flatten()
                })
            } else {
                purchase.product_plan_identifier.clone()
            };
        let presented_offering_id = existing
            .as_ref()
            .and_then(|row| row.presented_offering_id.clone())
            .or_else(|| context.presented_offering_id.clone());
        let live = match purchase.expires_date {
            None => true,
            Some(expires) => {
                expires > context.now
                    || purchase
                        .grace_period_expires_date
                        .is_some_and(|grace| grace > context.now)
            }
        };
        let id = match &existing {
            Some(row) => row.id.clone(),
            None => purchases::new_id(client, "sub_", 16).await?,
        };
        let values = SubscriptionValues {
            id: id.clone(),
            project_id: context.project_id.clone(),
            customer_id: owner.id.clone(),
            app_id: context.app_id.clone(),
            store: purchase.store.as_str().to_owned(),
            store_key: purchase.store_key.clone(),
            product_identifier: purchase.product_identifier.clone(),
            product_plan_identifier,
            is_sandbox: purchase.is_sandbox,
            purchase_date: purchase.purchase_date,
            original_purchase_date: purchase.original_purchase_date,
            expires_date: purchase.expires_date,
            period_type: purchase.period_type.as_str().to_owned(),
            ownership_type: purchase.ownership_type.as_str().to_owned(),
            unsubscribe_detected_at: purchase.unsubscribe_detected_at,
            billing_issues_detected_at: purchase.billing_issues_detected_at,
            grace_period_expires_date: purchase.grace_period_expires_date,
            refunded_at: purchase.refunded_at,
            auto_resume_date: purchase.auto_resume_date,
            store_transaction_id: Some(purchase.store_transaction_id.clone()),
            original_transaction_id: Some(purchase.original_transaction_id.clone()),
            price_amount: purchase.price.as_ref().map(|price| price.amount),
            price_currency: purchase.price.as_ref().map(|price| price.currency.clone()),
            price_usd,
            country_code: purchase.country_code.clone(),
            auto_renew_product_id: purchase.auto_renew_product_id.clone(),
            updated_at: context.now,
            // `undefined` means the store did not say: keep what we know. A cancel reason only lives
            // while auto-renew is off.
            cancel_reason: if purchase.unsubscribe_detected_at.is_none() {
                None
            } else {
                match &purchase.cancel_reason {
                    Reported::Unstated => {
                        existing.as_ref().and_then(|row| row.cancel_reason.clone())
                    }
                    reported => reported
                        .clone()
                        .into_option()
                        .map(|reason| reason.as_str().to_owned()),
                }
            },
            price_increase_status: match &purchase.price_increase_status {
                Reported::Unstated => existing
                    .as_ref()
                    .and_then(|row| row.price_increase_status.clone()),
                reported => reported
                    .clone()
                    .into_option()
                    .map(|status| status.as_str().to_owned()),
            },
            cancel_survey_reason: existing
                .as_ref()
                .and_then(|row| row.cancel_survey_reason.clone()),
            presented_offering_id,
            expired_event_at: if live {
                None
            } else {
                existing.as_ref().and_then(|row| row.expired_event_at)
            },
            // Each store read states the current period's offer; a source that knows nothing of
            // offers keeps the stored one.
            offer_type: if purchase.plan_and_offer_unstated {
                existing.as_ref().and_then(|row| row.offer_type.clone())
            } else {
                purchase
                    .offer_type
                    .map(|offer_type| offer_type.as_str().to_owned())
            },
            offer_id: if purchase.plan_and_offer_unstated {
                existing.as_ref().and_then(|row| row.offer_id.clone())
            } else {
                purchase.offer_id.clone()
            },
        };
        match &existing {
            Some(row) => purchases::update_subscription(client, &row.id, &values).await?,
            None => {
                if !purchases::insert_subscription(client, &values).await? {
                    // Another request stored this chain between the read and the insert.
                    continue;
                }
            }
        }

        if let Some(row) = &existing
            && row.store_transaction_id.as_deref() == Some(purchase.store_transaction_id.as_str())
            && row.price_amount == Some(0.0)
            && let Some(price) = purchase.price.as_ref().filter(|price| price.amount > 0.0)
            && row.period_type != "trial"
            && purchase.period_type != PeriodType::Trial
        {
            // The period was first recorded at a placeholder price of 0 (a Stripe invoice counted
            // while still open); its revenue is what was finally paid.
            purchases::reprice_placeholder_period(
                client,
                &context.project_id,
                purchase.store.as_str(),
                &purchase.store_transaction_id,
                price_usd.unwrap_or(0.0),
                price.amount,
                &price.currency,
                store_tax(purchase.price.as_ref()).map(|tax| (tax, "store")),
            )
            .await?;
        }
        let next = subscription_from_values(&values, existing.as_ref())?;
        let original_purchase_date = match owner.original_purchase_date {
            Some(date) if date < purchase.original_purchase_date => date,
            _ => purchase.original_purchase_date,
        };
        purchases::update_customer_original_purchase_date(
            client,
            &owner.id,
            original_purchase_date,
        )
        .await?;

        let subject = EventSubject {
            store: purchase.store,
            product_id: purchase.product_identifier.clone(),
            product_plan_id: values.product_plan_identifier.clone(),
            period_type: purchase.period_type.as_str().to_owned(),
            purchased_at: purchase.purchase_date,
            expires_at: purchase.expires_date,
            grace_period_expires_at: purchase.grace_period_expires_date,
            auto_resume_at: purchase.auto_resume_date,
            transaction_id: Some(purchase.store_transaction_id.clone()),
            original_transaction_id: Some(purchase.original_transaction_id.clone()),
            is_sandbox: purchase.is_sandbox,
            is_family_share: purchase.ownership_type == OwnershipType::FamilyShared,
            country_code: purchase.country_code.clone(),
            price: purchase.price.clone(),
            price_usd,
            // `ctx.presentedOfferingId ?? values.presentedOfferingId`
            presented_offering_id: context
                .presented_offering_id
                .clone()
                .or_else(|| values.presented_offering_id.clone()),
            offer_id: values.offer_id.clone(),
        };
        if let Some(from) = &transfer_from {
            record_transfer(client, context, from, &owner, &subject).await?;
        }
        let derived_events = diff_subscription(previous.as_ref(), &next, context.now);
        for derived in derived_events.iter().cloned() {
            record_event(
                client,
                context,
                &owner,
                &context.app_user_id,
                &derived,
                &subject,
                None,
            )
            .await?;
            if derived.event_type == EventType::Expiration {
                purchases::set_expired_event_at(
                    client,
                    &context.project_id,
                    purchase.store.as_str(),
                    &purchase.store_key,
                    context.now,
                )
                .await?;
            }
            let refund =
                derived.event_type == EventType::Cancellation && derived.is_refund == Some(true);
            if refund
                || matches!(
                    derived.event_type,
                    EventType::InitialPurchase | EventType::Renewal | EventType::RefundReversed
                )
            {
                let kind = if refund {
                    "refund"
                } else if derived.event_type == EventType::RefundReversed {
                    "refund_reversal"
                } else if derived.event_type == EventType::Renewal {
                    "renewal"
                } else if purchase.period_type == PeriodType::Trial {
                    "trial"
                } else {
                    "purchase"
                };
                let purchased_at = if refund {
                    purchase.refunded_at.unwrap_or(context.now)
                } else if derived.event_type == EventType::RefundReversed {
                    context.now
                } else {
                    purchase.purchase_date
                };
                let revenue_usd = if kind == "trial" {
                    0.0
                } else if refund {
                    -(price_usd.unwrap_or(0.0))
                } else {
                    price_usd.unwrap_or(0.0)
                };
                let (tax_amount, tax_source) = if kind == "trial" {
                    (None, None)
                } else {
                    row_tax(
                        client,
                        &context.project_id,
                        purchase.store.as_str(),
                        &purchase.store_transaction_id,
                        kind,
                        purchase.price.as_ref(),
                    )
                    .await?
                };
                let inserted = purchases::insert_transaction(
                    client,
                    &TransactionValues {
                        id: purchases::new_id(client, "txn_", 16).await?,
                        project_id: context.project_id.clone(),
                        customer_id: owner.id.clone(),
                        app_id: context.app_id.clone(),
                        store: purchase.store.as_str().to_owned(),
                        store_transaction_id: purchase.store_transaction_id.clone(),
                        product_identifier: purchase.product_identifier.clone(),
                        kind: kind.to_owned(),
                        is_sandbox: purchase.is_sandbox,
                        purchased_at,
                        expires_at: purchase.expires_date,
                        revenue_usd,
                        price_amount: purchase.price.as_ref().map(|price| price.amount),
                        price_currency: purchase.price.as_ref().map(|price| price.currency.clone()),
                        country_code: purchase.country_code.clone(),
                        tax_amount,
                        tax_source,
                        offer_type: values.offer_type.clone(),
                        offer_id: values.offer_id.clone(),
                        created_at: context.now,
                    },
                )
                .await?;
                if refund && inserted {
                    crate::refunds::refund_seen(
                        client,
                        &crate::refunds::SeenRefund {
                            project_id: &context.project_id,
                            app_id: context.app_id.as_deref(),
                            customer_id: &owner.id,
                            store: purchase.store.as_str(),
                            transaction_id: &purchase.store_transaction_id,
                            original_transaction_id: Some(
                                if purchase.original_transaction_id.is_empty() {
                                    &purchase.store_key
                                } else {
                                    &purchase.original_transaction_id
                                },
                            ),
                            product_id: &purchase.product_identifier,
                            sandbox: purchase.is_sandbox,
                            amount_usd: price_usd,
                            at: purchase.refunded_at.unwrap_or(context.now),
                            now: context.now,
                        },
                    )
                    .await;
                }
                // `grantForPurchase`: the currencies this product grants (the transaction id is
                // the ledger's key, so a replay credits nothing).
                if matches!(kind, "purchase" | "renewal" | "trial") {
                    crate::currency_grants::grant_for_purchase(
                        client,
                        &crate::currency_grants::Grant {
                            project_id: &context.project_id,
                            app_id: context.app_id.as_deref(),
                            customer: &owner,
                            app_user_id: &context.app_user_id,
                            store: purchase.store,
                            sandbox: purchase.is_sandbox,
                            product_identifier: &purchase.product_identifier,
                            product_plan_identifier: values.product_plan_identifier.as_deref(),
                            trial: kind == "trial",
                            transaction_id: &purchase.store_transaction_id,
                            now: context.now,
                        },
                    )
                    .await?;
                }
            }
        }
        // Payment recovery: a billing issue opens a case, a renewal recovers it.
        if !derived_events.is_empty()
            || existing
                .as_ref()
                .is_some_and(|row| row.customer_id != owner.id)
        {
            crate::outreach::track_recovery(
                client,
                &crate::outreach::ChainChange {
                    project_id: &context.project_id,
                    customer_id: &owner.id,
                    subscription_id: &values.id,
                    app_id: context.app_id.as_deref(),
                    store: purchase.store.as_str(),
                    store_key: &purchase.store_key,
                    product_id: &purchase.product_identifier,
                    is_sandbox: purchase.is_sandbox,
                    derived: &derived_events,
                    billing_issues_detected_at: purchase.billing_issues_detected_at,
                    grace_period_expires_at: purchase.grace_period_expires_date,
                    price_usd,
                    transaction_id: &purchase.store_transaction_id,
                    now: context.now,
                },
            )
            .await;
        }
        if let Some(replaced) = purchase.replaces_store_key.as_deref()
            && replaced != purchase.store_key
        {
            apply_replacement(client, context, purchase, replaced).await?;
        }
        return Ok(fr_db::models::customer_by_id(client, &owner.id)
            .await?
            .unwrap_or(owner));
    }
}

/// `taxColumns`: the tax the store reported inside the price, when it is a finite non-negative
/// amount (without one the columns stay null and readers estimate it).
fn store_tax(price: Option<&Price>) -> Option<f64> {
    price
        .and_then(|price| price.tax)
        .filter(|tax| tax.is_finite() && *tax >= 0.0)
}

/// `rowTax`: the tax columns of a new ledger row. A refund or reversal carries the tax of the
/// purchase it refunds (the refund notification's price rarely reports it), so a refunded sale nets
/// to zero net of taxes as well as gross.
async fn row_tax(
    client: &fr_db::Client,
    project_id: &str,
    store: &str,
    store_transaction_id: &str,
    kind: &str,
    price: Option<&Price>,
) -> Result<(Option<f64>, Option<String>), SdkError> {
    if matches!(kind, "refund" | "refund_reversal")
        && let Some((amount, source)) =
            purchases::purchase_tax(client, project_id, store, store_transaction_id).await?
    {
        return Ok((
            Some(amount),
            Some(source.unwrap_or_else(|| "store".to_owned())),
        ));
    }
    Ok(match store_tax(price) {
        Some(tax) => (Some(tax), Some("store".to_owned())),
        None => (None, None),
    })
}

fn purchase_is_sandbox(purchase: &VerifiedPurchase) -> bool {
    match purchase {
        VerifiedPurchase::Subscription(subscription) => subscription.is_sandbox,
        VerifiedPurchase::NonSubscription(purchase) => purchase.is_sandbox,
    }
}

/// `planKey`: a product and its base plan, when it has one.
fn plan_key(product_identifier: &str, product_plan_identifier: Option<&str>) -> String {
    match product_plan_identifier {
        Some(plan) if !plan.is_empty() => format!("{product_identifier}:{plan}"),
        _ => product_identifier.to_owned(),
    }
}

/// `applyReplacement`: an immediate upgrade, downgrade or crossgrade issues a new chain (a Google
/// Play purchase token whose `linkedPurchaseToken` is the old one, an Amazon receipt that names the
/// one it cancelled). The new chain is its own INITIAL_PURCHASE; the old chain ends at the switch
/// with a PRODUCT_CHANGE event for the old product (no CANCELLATION, no EXPIRATION), on whichever
/// path learns of the new chain first. Idempotent: the end is written again, the event once.
async fn apply_replacement(
    client: &fr_db::Client,
    context: &ApplyContext,
    next: &VerifiedSubscription,
    replaced: &str,
) -> Result<(), SdkError> {
    let Some(old) = purchases::subscription_by_store_key(
        client,
        &context.project_id,
        next.store.as_str(),
        replaced,
    )
    .await?
    else {
        return Ok(());
    };
    let old_original = old
        .original_transaction_id
        .clone()
        .unwrap_or_else(|| old.store_key.clone());
    let done = purchases::product_change_recorded(
        client,
        &context.project_id,
        &old.customer_id,
        &old_original,
        old.store_transaction_id.as_deref().unwrap_or(""),
    )
    .await?;
    let mut expires_date = match old.expires_date {
        Some(expires) => expires.min(next.original_purchase_date),
        None => next.original_purchase_date,
    };
    if let Some(replaced_expires) = next.replaced_expires_date {
        expires_date = expires_date.min(replaced_expires);
    }
    purchases::end_replaced_subscription(
        client,
        &old.id,
        expires_date,
        &next.product_identifier,
        context.now,
    )
    .await?;
    if done
        || plan_key(
            &old.product_identifier,
            old.product_plan_identifier.as_deref(),
        ) == plan_key(
            &next.product_identifier,
            next.product_plan_identifier.as_deref(),
        )
    {
        return Ok(());
    }
    let Some(old_owner) = fr_db::models::customer_by_id(client, &old.customer_id).await? else {
        return Ok(());
    };
    let aliases = fr_db::models::aliases_of(client, &old_owner.id).await?;
    let app_user_id = aliases
        .iter()
        .find(|alias| !is_anonymous(alias))
        .cloned()
        .unwrap_or_else(|| old_owner.original_app_user_id.clone());
    let previous = sdk::subscription_from_row(&old)?;
    let subject = EventSubject {
        store: previous.store,
        product_id: previous.product_identifier.clone(),
        product_plan_id: previous.product_plan_identifier.clone(),
        period_type: previous.period_type.as_str().to_owned(),
        purchased_at: previous.purchase_date,
        expires_at: Some(expires_date),
        grace_period_expires_at: None,
        auto_resume_at: None,
        transaction_id: old.store_transaction_id.clone(),
        original_transaction_id: Some(old_original),
        is_sandbox: previous.is_sandbox,
        is_family_share: previous.ownership_type == Some(OwnershipType::FamilyShared),
        country_code: old.country_code.clone(),
        price: previous.price.clone(),
        price_usd: old.price_usd,
        presented_offering_id: old.presented_offering_id.clone(),
        offer_id: None,
    };
    // Google's immediate replacement: `product_id` is the old product and there is no
    // `new_product_id` (RevenueCat sends it only for the App Store, deferred Google Play changes and
    // its own billing).
    let derived = DerivedEvent {
        event_type: EventType::ProductChange,
        cancel_reason: None,
        expiration_reason: None,
        new_product_id: None,
        from_product: None,
        is_refund: None,
        is_trial_conversion: None,
    };
    let old_context = ApplyContext {
        project_id: context.project_id.clone(),
        app_id: old.app_id.clone().or_else(|| context.app_id.clone()),
        app_user_id: app_user_id.clone(),
        now: context.now,
        presented_offering_id: None,
        customer_created: false,
        from_device: context.from_device,
    };
    record_event(
        client,
        &old_context,
        &old_owner,
        &app_user_id,
        &derived,
        &subject,
        None,
    )
    .await
}

/// One one-time purchase: read, resolve ownership, write, derive events and ledger rows.
async fn apply_one_time(
    client: &mut fr_db::Client,
    customer: CustomerRow,
    purchase: &VerifiedOneTime,
    context: &ApplyContext,
) -> Result<CustomerRow, SdkError> {
    loop {
        let existing = purchases::non_subscription_by_store_transaction(
            client,
            &context.project_id,
            purchase.store.as_str(),
            &purchase.store_transaction_id,
        )
        .await?;
        let (owner, transfer_from) = match &existing {
            Some(row) => {
                let ownership = resolve_ownership(
                    client,
                    &customer,
                    &row.customer_id,
                    context,
                    purchase.is_sandbox,
                )
                .await?;
                (ownership.owner, ownership.transfer_from)
            }
            None => (customer.clone(), None),
        };
        let previous = existing
            .as_ref()
            .map(sdk::non_subscription_from_row)
            .transpose()?;
        let price_usd = usd_value(
            client,
            purchase.price.as_ref(),
            purchase.purchase_date,
            context.now,
        )
        .await?;
        let presented_offering_id = existing
            .as_ref()
            .and_then(|row| row.presented_offering_id.clone())
            .or_else(|| context.presented_offering_id.clone());
        let id = match &existing {
            Some(row) => row.id.clone(),
            None => purchases::new_id(client, "", 10).await?,
        };
        let values = NonSubscriptionValues {
            id: id.clone(),
            project_id: context.project_id.clone(),
            customer_id: owner.id.clone(),
            app_id: context.app_id.clone(),
            store: purchase.store.as_str().to_owned(),
            product_identifier: purchase.product_identifier.clone(),
            store_transaction_id: purchase.store_transaction_id.clone(),
            is_sandbox: purchase.is_sandbox,
            is_consumable: purchase.is_consumable,
            purchase_date: purchase.purchase_date,
            refunded_at: purchase.refunded_at,
            price_amount: purchase.price.as_ref().map(|price| price.amount),
            price_currency: purchase.price.as_ref().map(|price| price.currency.clone()),
            price_usd,
            country_code: purchase.country_code.clone(),
            presented_offering_id,
        };
        match &existing {
            Some(row) => purchases::update_non_subscription(client, &row.id, &values).await?,
            None => {
                if !purchases::insert_non_subscription(client, &values).await? {
                    continue;
                }
            }
        }

        let next = non_subscription_from_values(&values)?;
        let subject = EventSubject {
            store: purchase.store,
            product_id: purchase.product_identifier.clone(),
            product_plan_id: None,
            period_type: "normal".to_owned(),
            purchased_at: purchase.purchase_date,
            expires_at: None,
            grace_period_expires_at: None,
            auto_resume_at: None,
            transaction_id: Some(purchase.store_transaction_id.clone()),
            original_transaction_id: Some(purchase.store_transaction_id.clone()),
            is_sandbox: purchase.is_sandbox,
            is_family_share: false,
            country_code: purchase.country_code.clone(),
            price: purchase.price.clone(),
            price_usd,
            // `ctx.presentedOfferingId ?? values.presentedOfferingId`
            presented_offering_id: context
                .presented_offering_id
                .clone()
                .or_else(|| values.presented_offering_id.clone()),
            offer_id: None,
        };
        if let Some(from) = &transfer_from {
            record_transfer(client, context, from, &owner, &subject).await?;
        }
        for derived in diff_non_subscription(previous.as_ref(), &next) {
            record_event(
                client,
                context,
                &owner,
                &context.app_user_id,
                &derived,
                &subject,
                None,
            )
            .await?;
            let refund = derived.is_refund == Some(true);
            let kind = if refund {
                "refund"
            } else if derived.event_type == EventType::RefundReversed {
                "refund_reversal"
            } else {
                "one_time"
            };
            let purchased_at = if kind == "refund" {
                purchase.refunded_at.unwrap_or(context.now)
            } else if kind == "refund_reversal" {
                context.now
            } else {
                purchase.purchase_date
            };
            let (tax_amount, tax_source) = row_tax(
                client,
                &context.project_id,
                purchase.store.as_str(),
                &purchase.store_transaction_id,
                kind,
                purchase.price.as_ref(),
            )
            .await?;
            let inserted = purchases::insert_transaction(
                client,
                &TransactionValues {
                    id: purchases::new_id(client, "txn_", 16).await?,
                    project_id: context.project_id.clone(),
                    customer_id: owner.id.clone(),
                    app_id: context.app_id.clone(),
                    store: purchase.store.as_str().to_owned(),
                    store_transaction_id: purchase.store_transaction_id.clone(),
                    product_identifier: purchase.product_identifier.clone(),
                    kind: kind.to_owned(),
                    is_sandbox: purchase.is_sandbox,
                    purchased_at,
                    expires_at: None,
                    revenue_usd: if refund {
                        -(price_usd.unwrap_or(0.0))
                    } else {
                        price_usd.unwrap_or(0.0)
                    },
                    price_amount: purchase.price.as_ref().map(|price| price.amount),
                    price_currency: purchase.price.as_ref().map(|price| price.currency.clone()),
                    country_code: purchase.country_code.clone(),
                    tax_amount,
                    tax_source,
                    offer_type: None,
                    offer_id: None,
                    created_at: context.now,
                },
            )
            .await?;
            if refund && inserted {
                crate::refunds::refund_seen(
                    client,
                    &crate::refunds::SeenRefund {
                        project_id: &context.project_id,
                        app_id: context.app_id.as_deref(),
                        customer_id: &owner.id,
                        store: purchase.store.as_str(),
                        transaction_id: &purchase.store_transaction_id,
                        original_transaction_id: None,
                        product_id: &purchase.product_identifier,
                        sandbox: purchase.is_sandbox,
                        amount_usd: price_usd,
                        at: purchase.refunded_at.unwrap_or(context.now),
                        now: context.now,
                    },
                )
                .await;
            }
            if kind == "one_time" {
                crate::currency_grants::grant_for_purchase(
                    client,
                    &crate::currency_grants::Grant {
                        project_id: &context.project_id,
                        app_id: context.app_id.as_deref(),
                        customer: &owner,
                        app_user_id: &context.app_user_id,
                        store: purchase.store,
                        sandbox: purchase.is_sandbox,
                        product_identifier: &purchase.product_identifier,
                        product_plan_identifier: None,
                        trial: false,
                        transaction_id: &purchase.store_transaction_id,
                        now: context.now,
                    },
                )
                .await?;
            }
        }
        return Ok(fr_db::models::customer_by_id(client, &owner.id)
            .await?
            .unwrap_or(owner));
    }
}

/// `resolveOwnership`: who owns the chain after this receipt, and whether it moved.
struct Ownership {
    owner: CustomerRow,
    transfer_from: Option<CustomerRow>,
}

/// `aliased`: SUBSCRIBER_ALIAS for the customer that survived a merge.
async fn aliased(
    client: &fr_db::Client,
    context: &ApplyContext,
    customer_id: &str,
    sandbox: bool,
) -> Result<(), SdkError> {
    crate::subscriber_alias::record_subscriber_alias(
        client,
        &context.project_id,
        context.app_id.as_deref(),
        customer_id,
        &context.app_user_id,
        sandbox,
        context.now,
    )
    .await?;
    Ok(())
}

async fn resolve_ownership(
    client: &mut fr_db::Client,
    current: &CustomerRow,
    existing_owner_id: &str,
    context: &ApplyContext,
    sandbox: bool,
) -> Result<Ownership, SdkError> {
    if existing_owner_id == current.id || !context.from_device {
        let owner = fr_db::models::customer_by_id(client, existing_owner_id)
            .await?
            .unwrap_or_else(|| current.clone());
        return Ok(Ownership {
            owner,
            transfer_from: None,
        });
    }
    let Some(previous_owner) = fr_db::models::customer_by_id(client, existing_owner_id).await?
    else {
        return Ok(Ownership {
            owner: current.clone(),
            transfer_from: None,
        });
    };
    // Every merge gives the surviving customer new app user ids: SUBSCRIBER_ALIAS (delivered only
    // where asked for).
    // An anonymous owner is always merged into the customer posting the receipt.
    if sdk::is_only_anonymous(client, &previous_owner).await? {
        fr_db::models::merge_customers(client, &previous_owner.id, &current.id, context.now)
            .await?;
        aliased(client, context, &current.id, sandbox).await?;
        return Ok(Ownership {
            owner: current.clone(),
            transfer_from: None,
        });
    }
    // The poster is anonymous and the receipt belongs to a known user: the anonymous id joins it.
    if is_anonymous(&context.app_user_id) && sdk::is_only_anonymous(client, current).await? {
        fr_db::models::merge_customers(client, &current.id, &previous_owner.id, context.now)
            .await?;
        aliased(client, context, &previous_owner.id, sandbox).await?;
        let owner = fr_db::models::customer_by_id(client, &previous_owner.id)
            .await?
            .unwrap_or_else(|| previous_owner.clone());
        return Ok(Ownership {
            owner,
            transfer_from: None,
        });
    }
    let rules = purchases::transfer_rules(client, &context.project_id).await?;
    let behavior = rules
        .as_ref()
        .and_then(|rules| {
            if sandbox {
                rules.sandbox_transfer_behavior.clone()
            } else {
                None
            }
        })
        .or_else(|| rules.as_ref().map(|rules| rules.transfer_behavior.clone()))
        .unwrap_or_else(|| "transfer".to_owned());
    // A blocked customer's purchases never move to another app user id (sharing keeps them blocked
    // and may go ahead).
    if behavior == "keep"
        || (behavior != "share"
            && purchases::customer_is_blocked(client, &context.project_id, &previous_owner.id)
                .await?)
    {
        return Err(SdkError::ReceiptAlreadyInUse(
            "The receipt is already in use by another subscriber.".to_owned(),
        ));
    }
    if behavior == "share" {
        fr_db::models::merge_customers(client, &current.id, &previous_owner.id, context.now)
            .await?;
        aliased(client, context, &previous_owner.id, sandbox).await?;
        let owner = fr_db::models::customer_by_id(client, &previous_owner.id)
            .await?
            .unwrap_or_else(|| previous_owner.clone());
        return Ok(Ownership {
            owner,
            transfer_from: None,
        });
    }
    if behavior == "transfer_if_no_active"
        && purchases::has_active_subscription(client, &previous_owner.id, context.now).await?
    {
        return Err(SdkError::ReceiptAlreadyInUse(
            "The receipt is already in use by another subscriber with an active subscription."
                .to_owned(),
        ));
    }
    Ok(Ownership {
        owner: current.clone(),
        transfer_from: Some(previous_owner),
    })
}

/// `subRowToDomain` over the values just written plus what the stored row keeps (`entitlement_identifier`,
/// which the pipeline never touches).
fn subscription_from_values(
    values: &SubscriptionValues,
    existing: Option<&SubscriptionRow>,
) -> Result<Subscription, SdkError> {
    Ok(Subscription {
        product_identifier: values.product_identifier.clone(),
        product_plan_identifier: values.product_plan_identifier.clone(),
        store: values
            .store
            .parse()
            .map_err(|_| unrepresentable("subscriptions", "store", &values.store))?,
        is_sandbox: values.is_sandbox,
        purchase_date: values.purchase_date,
        original_purchase_date: values.original_purchase_date,
        expires_date: values.expires_date,
        period_type: values
            .period_type
            .parse()
            .map_err(|_| unrepresentable("subscriptions", "period_type", &values.period_type))?,
        ownership_type: Some(values.ownership_type.parse().map_err(|_| {
            unrepresentable("subscriptions", "ownership_type", &values.ownership_type)
        })?),
        unsubscribe_detected_at: values.unsubscribe_detected_at,
        billing_issues_detected_at: values.billing_issues_detected_at,
        grace_period_expires_date: values.grace_period_expires_date,
        refunded_at: values.refunded_at,
        auto_resume_date: values.auto_resume_date,
        store_transaction_id: values.store_transaction_id.clone(),
        original_transaction_id: values.original_transaction_id.clone(),
        price: price(values.price_amount, values.price_currency.as_deref()),
        display_name: None,
        management_url: None,
        entitlement_identifier: existing.and_then(|row| row.entitlement_identifier.clone()),
        auto_renew_product_id: values.auto_renew_product_id.clone(),
        cancel_reason: values
            .cancel_reason
            .as_deref()
            .and_then(|reason| reason.parse().ok()),
        price_increase_status: values
            .price_increase_status
            .as_deref()
            .and_then(|status| status.parse().ok()),
    })
}

/// `nonSubRowToDomain` over the values just written.
fn non_subscription_from_values(
    values: &NonSubscriptionValues,
) -> Result<NonSubscription, SdkError> {
    Ok(NonSubscription {
        id: values.id.clone(),
        product_identifier: values.product_identifier.clone(),
        store: values
            .store
            .parse()
            .map_err(|_| unrepresentable("non_subscriptions", "store", &values.store))?,
        is_sandbox: values.is_sandbox,
        purchase_date: values.purchase_date,
        original_purchase_date: None,
        store_transaction_id: values.store_transaction_id.clone(),
        price: price(values.price_amount, values.price_currency.as_deref()),
        display_name: None,
        is_consumable: Some(values.is_consumable),
        refunded_at: values.refunded_at,
    })
}

fn price(amount: Option<f64>, currency: Option<&str>) -> Option<Price> {
    match (amount, currency) {
        (Some(amount), Some(currency)) if !currency.is_empty() => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        _ => None,
    }
}

/// `usdValue(db, p.price, p.purchaseDate, …)`: the price in USD at the purchase date's rate (ECB
/// first, the currency API for the rest), rounded to 4 decimals; USD passes through. The rates come
/// from `fx_rates` (kept current by the hourly refresh job, `crate::fx`) or the bundled tables; the
/// purchase path itself does not call the sources.
async fn usd_value(
    client: &fr_db::Client,
    price: Option<&Price>,
    at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<f64>, SdkError> {
    let Some(price) = price else {
        return Ok(None);
    };
    Ok(fr_db::fx::usd_value(client, price.amount, &price.currency, at, now).await?)
}

fn unrepresentable(table: &'static str, column: &'static str, value: &str) -> SdkError {
    SdkError::Unrepresentable {
        table,
        column,
        value: value.to_owned(),
    }
}

// ---- Events ------------------------------------------------------------------------------------

/// `EventSubject` (`services/events.ts`).
struct EventSubject {
    store: Store,
    product_id: String,
    product_plan_id: Option<String>,
    period_type: String,
    purchased_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    grace_period_expires_at: Option<DateTime<Utc>>,
    auto_resume_at: Option<DateTime<Utc>>,
    transaction_id: Option<String>,
    original_transaction_id: Option<String>,
    is_sandbox: bool,
    is_family_share: bool,
    country_code: Option<String>,
    price: Option<Price>,
    price_usd: Option<f64>,
    presented_offering_id: Option<String>,
    offer_id: Option<String>,
}

/// Events whose `price` is the money that moved (`REVENUE_EVENTS`).
fn is_revenue_event(event_type: EventType) -> bool {
    matches!(
        event_type,
        EventType::InitialPurchase
            | EventType::Renewal
            | EventType::NonRenewingPurchase
            | EventType::RefundReversed
    )
}

/// Events that carry price increase consent (`PRICE_CONSENT_EVENTS`).
fn is_price_consent_event(event_type: EventType) -> bool {
    matches!(
        event_type,
        EventType::PriceIncreaseConsentRequired | EventType::PriceIncreaseConsentApproved
    )
}

/// `TRANSFER`: the purchase moved from one customer to another; both alias lists are in the event.
async fn record_transfer(
    client: &fr_db::Client,
    context: &ApplyContext,
    from: &CustomerRow,
    to: &CustomerRow,
    subject: &EventSubject,
) -> Result<(), SdkError> {
    let from_aliases = fr_db::models::aliases_of(client, &from.id).await?;
    let to_aliases = fr_db::models::aliases_of(client, &to.id).await?;
    let mut extra = Map::new();
    extra.insert("transferred_from".to_owned(), json!(from_aliases));
    extra.insert("transferred_to".to_owned(), json!(to_aliases));
    let derived = DerivedEvent {
        event_type: EventType::Transfer,
        cancel_reason: None,
        expiration_reason: None,
        new_product_id: None,
        from_product: None,
        is_refund: None,
        is_trial_conversion: None,
    };
    record_event(
        client,
        context,
        to,
        &context.app_user_id,
        &derived,
        subject,
        Some(extra),
    )
    .await
}

/// `recordEvent`: the RevenueCat webhook payload, the `events` row and the delivery queue (every
/// matching customer webhook and partner integration, `crate::event_queue`).
async fn record_event(
    client: &fr_db::Client,
    context: &ApplyContext,
    customer: &CustomerRow,
    app_user_id: &str,
    derived: &DerivedEvent,
    subject: &EventSubject,
    extra: Option<Map<String, Value>>,
) -> Result<(), SdkError> {
    let event_type = derived.event_type;
    // A PRODUCT_CHANGE over a switch already known reports the product it switched from.
    let (product_id, product_plan_id) = match &derived.from_product {
        Some(from) => (from.product_id.clone(), from.product_plan_id.clone()),
        None => (subject.product_id.clone(), subject.product_plan_id.clone()),
    };
    let aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    let attributes = fr_db::models::attributes_for(client, &customer.id).await?;
    let mut subscriber_attributes = Map::new();
    for attribute in &attributes {
        subscriber_attributes.insert(
            attribute.key.clone(),
            json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
        );
    }
    let id = purchases::new_event_id(client).await?;
    let environment = if subject.is_sandbox {
        "SANDBOX"
    } else {
        "PRODUCTION"
    };
    let mut common = Map::new();
    common.insert("id".to_owned(), json!(id));
    common.insert("type".to_owned(), json!(event_type.as_str()));
    common.insert(
        "event_timestamp_ms".to_owned(),
        json!(context.now.timestamp_millis()),
    );
    if subject.store != Store::Promotional {
        common.insert("app_id".to_owned(), json!(context.app_id));
    }
    let mut identity = Map::new();
    identity.insert("app_user_id".to_owned(), json!(app_user_id));
    identity.insert(
        "original_app_user_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    identity.insert("aliases".to_owned(), json!(aliases));

    let event = if event_type == EventType::Transfer {
        let mut event = common;
        event.insert("store".to_owned(), json!(webhook_store(subject.store)));
        event.insert("environment".to_owned(), json!(environment));
        event.insert(
            "subscriber_attributes".to_owned(),
            Value::Object(subscriber_attributes),
        );
        event.extend(extra.unwrap_or_default());
        event
    } else if is_price_consent_event(event_type) {
        let mut event = common;
        event.extend(identity);
        event.insert("product_id".to_owned(), json!(product_id));
        event.insert("transaction_id".to_owned(), json!(subject.transaction_id));
        event.insert(
            "original_transaction_id".to_owned(),
            json!(subject.original_transaction_id),
        );
        event.insert("store".to_owned(), json!(webhook_store(subject.store)));
        event.insert("environment".to_owned(), json!(environment));
        event.insert(
            "currency".to_owned(),
            json!(subject.price.as_ref().map(|price| price.currency.clone())),
        );
        event.insert("country_code".to_owned(), json!(subject.country_code));
        event.insert(
            "subscriber_attributes".to_owned(),
            Value::Object(subscriber_attributes),
        );
        event.extend(extra.unwrap_or_default());
        event
    } else {
        let entitlement_map = fr_db::models::entitlement_map(client, &context.project_id).await?;
        let keys = product_keys_for(&ProductIdentity {
            store: subject.store.as_str(),
            product_identifier: &product_id,
            product_plan_identifier: product_plan_id.as_deref(),
        });
        let entitlement_ids: Vec<String> = entitlement_map
            .iter()
            .filter(|(_, products)| keys.iter().any(|key| products.contains(key)))
            .map(|(identifier, _)| identifier.clone())
            .collect();
        // The store's commission for this transaction (0 for the Test Store).
        let one_time = event_type == EventType::NonRenewingPurchase
            || (subject.expires_at.is_none() && subject.period_type != "prepaid");
        // Program dates and Google Play's yearly tier (`commissionRateFor`).
        let commission = round4(
            fr_db::commission::commission_rate_for(
                client,
                &context.project_id,
                &fr_db::commission::RateFor {
                    store: subject.store.as_str(),
                    app_id: context.app_id.as_deref(),
                    at: subject.purchased_at,
                    kind: if one_time { "one_time" } else { "renewal" },
                    is_sandbox: subject.is_sandbox,
                    country: subject.country_code.as_deref(),
                    first_seen: Some(customer.first_seen),
                },
            )
            .await?,
        );
        let moves = is_revenue_event(event_type)
            || (event_type == EventType::Cancellation && derived.is_refund == Some(true));
        let sign = if derived.is_refund == Some(true) {
            -1.0
        } else {
            1.0
        };
        let usd = subject.price_usd.or_else(|| {
            subject
                .price
                .as_ref()
                .filter(|price| price.currency == "USD")
                .map(|price| price.amount)
        });
        let local = subject.price.as_ref().map(|price| price.amount);
        let money = |value: Option<f64>| match value {
            None => Value::Null,
            Some(value) => json_number(if moves { sign * value } else { 0.0 }),
        };
        let taxed = TaxedRow {
            store: subject.store.as_str().to_owned(),
            country: subject.country_code.clone(),
            tax_amount: subject.price.as_ref().and_then(|price| price.tax),
            price_amount: subject.price.as_ref().map(|price| price.amount),
        };
        let split = split_gross(1.0, tax_share(&taxed), commission);

        let mut event = common;
        event.extend(identity);
        event.insert("product_id".to_owned(), json!(product_id));
        event.insert(
            "period_type".to_owned(),
            json!(subject.period_type.to_uppercase()),
        );
        event.insert(
            "purchased_at_ms".to_owned(),
            json!(subject.purchased_at.timestamp_millis()),
        );
        event.insert(
            "expiration_at_ms".to_owned(),
            json!(subject.expires_at.map(|date| date.timestamp_millis())),
        );
        event.insert("environment".to_owned(), json!(environment));
        event.insert("entitlement_id".to_owned(), Value::Null);
        event.insert(
            "entitlement_ids".to_owned(),
            if entitlement_ids.is_empty() {
                Value::Null
            } else {
                json!(entitlement_ids)
            },
        );
        event.insert(
            "presented_offering_id".to_owned(),
            json!(subject.presented_offering_id),
        );
        event.insert("transaction_id".to_owned(), json!(subject.transaction_id));
        event.insert(
            "original_transaction_id".to_owned(),
            json!(subject.original_transaction_id),
        );
        event.insert("is_family_share".to_owned(), json!(subject.is_family_share));
        event.insert("country_code".to_owned(), json!(subject.country_code));
        event.insert(
            "currency".to_owned(),
            json!(subject.price.as_ref().map(|price| price.currency.clone())),
        );
        event.insert("price".to_owned(), money(usd));
        event.insert("price_in_purchased_currency".to_owned(), money(local));
        event.insert(
            "subscriber_attributes".to_owned(),
            Value::Object(subscriber_attributes),
        );
        event.insert("store".to_owned(), json!(webhook_store(subject.store)));
        event.insert(
            "takehome_percentage".to_owned(),
            json_number(round4(
                1.0 - split.tax_percentage - split.commission_percentage,
            )),
        );
        event.insert(
            "tax_percentage".to_owned(),
            json_number(round4(split.tax_percentage)),
        );
        event.insert(
            "commission_percentage".to_owned(),
            json_number(round4(split.commission_percentage)),
        );
        event.insert("offer_code".to_owned(), json!(subject.offer_id));
        if event_type == EventType::BillingIssue {
            event.insert(
                "grace_period_expiration_at_ms".to_owned(),
                json!(
                    subject
                        .grace_period_expires_at
                        .map(|date| date.timestamp_millis())
                ),
            );
        }
        if event_type == EventType::SubscriptionPaused {
            event.insert(
                "auto_resume_at_ms".to_owned(),
                json!(subject.auto_resume_at.map(|date| date.timestamp_millis())),
            );
        }
        if event_type == EventType::Renewal {
            event.insert(
                "is_trial_conversion".to_owned(),
                json!(derived.is_trial_conversion.unwrap_or(false)),
            );
        }
        // `experiments`: the customer's experiment enrollments (`enrollmentsOf`).
        let enrolled = fr_db::experiments::enrollments_of(client, &customer.id).await?;
        if !enrolled.is_empty() {
            event.insert("experiments".to_owned(), Value::Array(enrolled));
        }
        if event_type == EventType::RefundReversed {
            // The renewals the subscription had gone through (RevenueCat's REFUND_REVERSED sample).
            let renewals =
                purchases::renewal_count(client, &customer.id, subject.store.as_str(), &product_id)
                    .await?;
            event.insert("renewal_number".to_owned(), json!(renewals));
        }
        if event_type == EventType::Cancellation
            && let Some(reason) = derived.cancel_reason
        {
            event.insert("cancel_reason".to_owned(), json!(reason.as_str()));
        }
        if event_type == EventType::Expiration
            && let Some(reason) = derived.expiration_reason
        {
            event.insert("expiration_reason".to_owned(), json!(reason.as_str()));
        }
        if event_type == EventType::ProductChange
            && let Some(new_product_id) = &derived.new_product_id
        {
            event.insert("new_product_id".to_owned(), json!(new_product_id));
        }
        event.extend(extra.unwrap_or_default());
        event
    };

    let created_at = purchases::event_created_at(client, &customer.id, context.now).await?;
    let event_object = event.clone();
    purchases::insert_event(
        client,
        &EventValues {
            id: id.clone(),
            project_id: context.project_id.clone(),
            customer_id: customer.id.clone(),
            event_type: event_type.as_str().to_owned(),
            environment: environment.to_lowercase(),
            app_id: context.app_id.clone(),
            payload: json!({ "api_version": "1.0", "event": Value::Object(event) }),
            event_timestamp_ms: context.now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    // Customer webhooks and partner integrations: one delivery per match (`queueDeliveries`).
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id: &context.project_id,
            event_id: &id,
            event_type: event_type.as_str(),
            environment,
            app_id: context.app_id.as_deref(),
            now: context.now,
            event: &event_object,
        },
    )
    .await?;
    Ok(())
}

/// How many subscriptions one tick looks at (`recordDueExpirations`' `limit(500)`).
const DUE_EXPIRATIONS_LIMIT: i64 = 500;

/// `recordDueExpirations` (`services/tick.ts`): EXPIRATION for every subscription whose access
/// (grace period included) has ended and that has none yet; `only` limits it to one chain.
///
/// Each subscription is claimed first (`expired_event_at` set only if still null), so two runs at
/// once record one EXPIRATION. D1 has no interactive transaction: where the TypeScript rolls the claim
/// back with a failed event, this clears the claim it just made, so the next tick retries. A moving
/// project's expirations are left to the server that serves it after the move. A refunded chain is
/// marked without an event, and so is a row whose customer is gone. Returns how many were recorded.
pub(crate) async fn record_due_expirations(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    only: Option<(&str, &str, &str)>,
) -> Result<usize, SdkError> {
    let rows = purchases::due_expirations(client, now, only, DUE_EXPIRATIONS_LIMIT).await?;
    let mut recorded = 0;
    for (project_id, subscription) in &rows {
        if !purchases::claim_expiration(client, &subscription.id, now).await? {
            continue;
        }
        if let Err(error) = record_expiration(client, project_id, subscription, now).await {
            let _ = purchases::unclaim_expiration(client, &subscription.id, now).await;
            return Err(error);
        }
        recorded += 1;
    }
    Ok(recorded)
}

/// `recordExpiration`: the EXPIRATION event of one ended chain, for its first non-anonymous alias.
async fn record_expiration(
    client: &fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
    now: DateTime<Utc>,
) -> Result<(), SdkError> {
    let Some(customer) = fr_db::models::customer_by_id(client, &row.customer_id).await? else {
        return Ok(());
    };
    if row.refunded_at.is_some() {
        return Ok(());
    }
    let aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    let app_user_id = aliases
        .iter()
        .find(|alias| !alias.starts_with("$RCAnonymousID:"))
        .cloned()
        .unwrap_or_else(|| customer.original_app_user_id.clone());
    let domain = fr_db::models::subscription_to_domain(row)
        .map_err(|error| SdkError::StoreProblem(format!("{error:?}")))?;
    let derived = fr_core::events::DerivedEvent {
        event_type: EventType::Expiration,
        cancel_reason: None,
        expiration_reason: Some(fr_core::events::expiration_reason_of(&domain)),
        new_product_id: None,
        from_product: None,
        is_refund: None,
        is_trial_conversion: None,
    };
    let subject = EventSubject {
        store: domain.store,
        product_id: domain.product_identifier.clone(),
        product_plan_id: domain.product_plan_identifier.clone(),
        period_type: domain.period_type.as_str().to_owned(),
        purchased_at: domain.purchase_date,
        expires_at: domain.expires_date,
        grace_period_expires_at: domain.grace_period_expires_date,
        auto_resume_at: None,
        transaction_id: domain.store_transaction_id.clone(),
        original_transaction_id: Some(
            domain
                .original_transaction_id
                .clone()
                .unwrap_or_else(|| row.store_key.clone()),
        ),
        is_sandbox: domain.is_sandbox,
        is_family_share: domain.ownership_type == Some(OwnershipType::FamilyShared),
        country_code: row.country_code.clone(),
        price: domain.price.clone(),
        price_usd: row.price_usd,
        presented_offering_id: row.presented_offering_id.clone(),
        offer_id: None,
    };
    let context = ApplyContext {
        project_id: project_id.to_owned(),
        app_id: row.app_id.clone(),
        app_user_id: app_user_id.clone(),
        now,
        presented_offering_id: None,
        customer_created: false,
        from_device: false,
    };
    record_event(
        client,
        &context,
        &customer,
        &app_user_id,
        &derived,
        &subject,
        None,
    )
    .await
}

/// `Math.round(n * 10_000) / 10_000`, the TypeScript `round4`.
fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// A JSON number the way `JSON.stringify` writes a JavaScript number: an integral value has no
/// fractional part (`0`, not `0.0`), which keeps webhook payloads byte-compatible.
fn json_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

#[cfg(test)]
#[path = "revenue_detail_tests.rs"]
mod revenue_detail_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn date(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn test_tokens_follow_the_typescript_regular_expression() {
        assert_eq!(
            parse_test_token("test_1730000000000_ab-12_CD"),
            Some(1_730_000_000_000)
        );
        assert_eq!(parse_test_token("test_0_a"), Some(0));
        assert_eq!(parse_test_token("test__abc"), None);
        assert_eq!(parse_test_token("test_12-3_abc"), None);
        assert_eq!(parse_test_token("test_123_"), None);
        assert_eq!(parse_test_token("test_123_a.b"), None);
        assert_eq!(parse_test_token("appl_123_abc"), None);
        assert_eq!(parse_test_token("test_123_abc\n"), None);
        // 21 digits do not fit an epoch millisecond; the TypeScript Date is invalid too.
        assert_eq!(parse_test_token("test_999999999999999999999_a"), None);
    }

    #[test]
    fn durations_roll_over_like_javascript_setters() {
        assert_eq!(
            add_duration(date("2024-01-31T10:20:30Z"), "P1M", 1),
            Some(date("2024-03-02T10:20:30Z"))
        );
        assert_eq!(
            add_duration(date("2024-02-29T10:20:30Z"), "P1Y", 1),
            Some(date("2025-03-01T10:20:30Z"))
        );
        assert_eq!(
            add_duration(date("2026-11-30T12:00:00Z"), "P1W", 1),
            Some(date("2026-12-07T12:00:00Z"))
        );
        assert_eq!(
            add_duration(date("2026-11-30T12:00:00Z"), "P1Y", 1),
            Some(date("2027-11-30T12:00:00Z"))
        );
        assert_eq!(
            add_duration(date("2026-11-30T12:00:00Z"), "P", 1),
            Some(date("2026-11-30T12:00:00Z"))
        );
        assert_eq!(add_duration(date("2026-11-30T12:00:00Z"), "1M", 1), None);
        assert_eq!(add_duration(date("2026-11-30T12:00:00Z"), "P1M2", 1), None);
        assert_eq!(
            add_duration(date("2026-11-30T12:00:00Z"), "P1W2D", 1),
            Some(date("2026-12-09T12:00:00Z"))
        );
    }

    #[test]
    fn number_coercion_matches_javascript_number() {
        assert_eq!(js_number(&json!(4.99)), Some(4.99));
        assert_eq!(js_number(&json!("4.99")), Some(4.99));
        assert_eq!(js_number(&json!("")), Some(0.0));
        assert_eq!(js_number(&json!(true)), Some(1.0));
        assert_eq!(js_number(&json!(null)), Some(0.0));
        assert_eq!(js_number(&json!([])), Some(0.0));
        assert_eq!(js_number(&json!([5])), Some(5.0));
        assert_eq!(js_number(&json!([1, 2])), None);
        assert_eq!(js_number(&json!({})), None);
        assert_eq!(js_number(&json!("nope")), None);
        assert_eq!(js_number(&json!("Infinity")), None);
    }

    #[test]
    fn json_numbers_match_json_stringify() {
        assert_eq!(json_number(0.0).to_string(), "0");
        assert_eq!(json_number(1.0).to_string(), "1");
        assert_eq!(json_number(-0.0).to_string(), "0");
        assert_eq!(json_number(9.99).to_string(), "9.99");
        assert_eq!(json_number(0.15).to_string(), "0.15");
    }

    #[test]
    fn price_picking_prefers_the_currency_then_the_country_then_the_default() {
        let prices = vec![
            PriceEntry {
                currency: "USD".to_owned(),
                amount_micros: 9_990_000,
            },
            PriceEntry {
                currency: "EUR".to_owned(),
                amount_micros: 8_990_000,
            },
        ];
        assert_eq!(
            pick_price(&prices, Some("eur"), None).map(|price| price.currency),
            Some("EUR".to_owned())
        );
        assert_eq!(
            pick_price(&prices, Some("GBP"), Some("FR")).map(|price| price.currency),
            Some("EUR".to_owned())
        );
        assert_eq!(
            pick_price(&prices, None, Some("ZZ")).map(|price| price.currency),
            Some("USD".to_owned())
        );
        assert_eq!(pick_price(&[], None, None), None);
    }
}
