//! Stripe writes for web billing, through the deployment's Stripe gateway
//! ([`crate::stripe_client::StripeGateway`]).
//!
//! Sources: `apps/server/src/services/web/discounts.ts` (`couponParams`, `syncCoupons`,
//! `syncCodes`, `setCodesActive`, `deleteCoupons`, `StripeSyncError`) and the Stripe part of
//! `POST /v2/projects/{id}/apps/{app_id}/web_products` in `apps/server/src/routes/v2/web.ts`.
//!
//! A discount is one Stripe coupon in every Stripe app of the project that has a key, and each of
//! its codes one promotion code per app; the ids are kept in `discounts.stripe`
//! (`{app_id: {coupon}}`) and `discount_codes.stripe` (`{app_id: promotion_code}`). Idempotency
//! keys make a retried create return the same object. Metadata names the FullRevenue ids
//! (`fullrevenue_discount`, `fullrevenue_identifier`, `fullrevenue_project`).

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use fr_db::Executor;
use fr_db::catalog_v2::AppCatalogRow;
use fr_db::web::{DiscountCodeRow, DiscountRow};
use fr_stores::stripe::StripeErrorKind;

use crate::AppState;
use crate::stripe_client::{StripeFailure, StripeReader};
use crate::v2::V2Error;

/// `StripeSyncError`: "Stripe: …", retryable when Stripe was unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StripeSyncError {
    pub(crate) message: String,
    pub(crate) retryable: bool,
}

impl StripeSyncError {
    pub(crate) fn of(failure: StripeFailure) -> Self {
        match failure {
            StripeFailure::Api(error) => Self {
                message: format!("Stripe: {}", error.message),
                retryable: error.kind == StripeErrorKind::Transient,
            },
            StripeFailure::NoKey(message) => Self {
                message: format!("Stripe: {message}"),
                retryable: false,
            },
            StripeFailure::Sealed => Self {
                message: "Stripe: the app's Stripe key could not be opened.".to_owned(),
                retryable: false,
            },
        }
    }

    fn unreachable() -> Self {
        Self {
            message: "Stripe: Stripe could not be reached".to_owned(),
            retryable: true,
        }
    }
}

/// `storeError`: 422 `store_error` with Stripe's message.
impl From<StripeSyncError> for V2Error {
    fn from(error: StripeSyncError) -> Self {
        V2Error {
            status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: error.message,
            param: None,
            retryable: error.retryable,
        }
    }
}

/// Why a sync could not run: the database, or Stripe.
pub(crate) enum SyncFailure {
    Api(V2Error),
    Stripe(StripeSyncError),
}

impl From<V2Error> for SyncFailure {
    fn from(error: V2Error) -> Self {
        Self::Api(error)
    }
}

impl From<fr_db::models::QueryError> for SyncFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Api(V2Error::from(error))
    }
}

impl From<fr_db::DbError> for SyncFailure {
    fn from(error: fr_db::DbError) -> Self {
        Self::Api(V2Error::from(error))
    }
}

impl From<StripeSyncError> for SyncFailure {
    fn from(error: StripeSyncError) -> Self {
        Self::Stripe(error)
    }
}

impl From<SyncFailure> for V2Error {
    fn from(failure: SyncFailure) -> Self {
        match failure {
            SyncFailure::Api(error) => error,
            SyncFailure::Stripe(error) => error.into(),
        }
    }
}

/// One Stripe app with its key opened.
pub(crate) struct KeyedStripeApp {
    pub(crate) app: AppCatalogRow,
    pub(crate) reader: StripeReader,
}

/// The app's key opened and a reader for it, or `None` when it has no key (`stripeKeyOf`).
pub(crate) fn keyed_app(
    state: &AppState,
    app: AppCatalogRow,
) -> Result<Option<KeyedStripeApp>, SyncFailure> {
    let opened = crate::store_secrets::with_store_secrets(state, app).map_err(|error| {
        V2Error::internal(format!(
            "The app's store credentials could not be opened: {error}"
        ))
    })?;
    if fr_stores::stripe::stripe_key_of(&opened.credentials).is_none() {
        return Ok(None);
    }
    let Some(gateway) = state.stripe_gateway() else {
        return Err(StripeSyncError::unreachable().into());
    };
    match StripeReader::for_catalog_app(&opened, gateway) {
        Ok(reader) => Ok(Some(KeyedStripeApp {
            app: opened,
            reader,
        })),
        Err(StripeFailure::NoKey(_)) => Ok(None),
        Err(failure) => Err(StripeSyncError::of(failure).into()),
    }
}

/// `stripeApps`: the project's Stripe apps that have a key, oldest first.
pub(crate) async fn keyed_stripe_apps(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
) -> Result<Vec<KeyedStripeApp>, SyncFailure> {
    let mut out = Vec::new();
    for app in crate::web::stripe_apps(client, project_id).await? {
        if let Some(keyed) = keyed_app(state, app)? {
            out.push(keyed);
        }
    }
    Ok(out)
}

fn hex16(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `stripeProductsFor`: the Stripe product ids of the discount's products in one app (a web
/// product's Stripe product, or a product whose store identifier is a Stripe product id).
async fn stripe_products_for(
    client: &fr_db::Client,
    discount: &DiscountRow,
    app_id: &str,
) -> Result<Option<Vec<String>>, SyncFailure> {
    let ids: Vec<String> = discount
        .product_identifiers
        .as_ref()
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(None);
    }
    let rows = client
        .query(
            "select p.id, p.store_identifier, w.stripe_product_id from products p \
             left join web_products w on w.product_id = p.id \
             where p.project_id = $1 and p.app_id = $2 order by p.created_at, p.id",
            &[&discount.project_id, &app_id],
        )
        .await?;
    let mut out: Vec<String> = Vec::new();
    for row in &rows {
        let id: String = row.get("id");
        let store_identifier: String = row.get("store_identifier");
        if !ids.contains(&id) && !ids.contains(&store_identifier) {
            continue;
        }
        let web: Option<String> = row.get("stripe_product_id");
        let product = match web {
            Some(product) => Some(product),
            None => store_identifier
                .starts_with("prod_")
                .then_some(store_identifier),
        };
        if let Some(product) = product
            && !out.contains(&product)
        {
            out.push(product);
        }
    }
    Ok(Some(out))
}

/// `couponParams`: the Stripe coupon for a discount.
pub(crate) async fn coupon_params(
    client: &fr_db::Client,
    discount: &DiscountRow,
    app_id: &str,
) -> Result<Value, SyncFailure> {
    let name: String = discount.customer_facing_name.chars().take(40).collect();
    let mut params = Map::new();
    params.insert("name".to_owned(), json!(name));
    params.insert(
        "metadata".to_owned(),
        json!({ "fullrevenue_discount": discount.id, "fullrevenue_identifier": discount.identifier }),
    );
    if discount.discount_type == "percentage" {
        params.insert("percent_off".to_owned(), json!(discount.percentage));
    } else {
        // USD first when present, then alphabetical: a stable primary currency.
        let mut entries: Vec<(String, f64)> = discount
            .fixed_amounts
            .as_ref()
            .and_then(Value::as_object)
            .map(|amounts| {
                amounts
                    .iter()
                    .map(|(currency, amount)| (currency.clone(), amount.as_f64().unwrap_or(0.0)))
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by(|(a, _), (b, _)| match (a.as_str(), b.as_str()) {
            ("USD", "USD") => std::cmp::Ordering::Equal,
            ("USD", _) => std::cmp::Ordering::Less,
            (_, "USD") => std::cmp::Ordering::Greater,
            _ => a.cmp(b),
        });
        if let Some(((currency, amount), rest)) = entries.split_first() {
            params.insert(
                "amount_off".to_owned(),
                json!(crate::discounts::major_to_minor(*amount, currency)),
            );
            params.insert("currency".to_owned(), json!(currency.to_lowercase()));
            if !rest.is_empty() {
                let options: Map<String, Value> = rest
                    .iter()
                    .map(|(currency, amount)| {
                        (
                            currency.to_lowercase(),
                            json!({ "amount_off": crate::discounts::major_to_minor(*amount, currency) }),
                        )
                    })
                    .collect();
                params.insert("currency_options".to_owned(), Value::Object(options));
            }
        }
    }
    match discount.duration_mode.as_str() {
        "forever" => {
            params.insert("duration".to_owned(), json!("forever"));
        }
        "time_window" => {
            params.insert("duration".to_owned(), json!("repeating"));
            params.insert(
                "duration_in_months".to_owned(),
                json!(crate::discounts::months_of(discount.time_window.as_deref())),
            );
        }
        _ => {
            params.insert("duration".to_owned(), json!("once"));
        }
    }
    // A re-created coupon starts Stripe's count at 0: it may be redeemed only the uses left.
    if let Some(max) = discount.max_redemptions.filter(|max| *max > 0) {
        params.insert(
            "max_redemptions".to_owned(),
            json!((max - discount.times_redeemed).max(1)),
        );
    }
    if let Some(expires) = discount.expires_at {
        params.insert("redeem_by".to_owned(), json!(expires.timestamp()));
    }
    if let Some(products) = stripe_products_for(client, discount, app_id).await?
        && !products.is_empty()
    {
        params.insert("applies_to".to_owned(), json!({ "products": products }));
    }
    Ok(Value::Object(params))
}

/// Deletes a coupon; one Stripe no longer knows is already gone.
async fn delete_coupon(reader: &StripeReader, coupon: &str) -> Result<(), StripeSyncError> {
    match reader
        .delete(&format!(
            "/v1/coupons/{}",
            fr_stores::stripe::encode_uri_component(coupon)
        ))
        .await
    {
        Ok(_) => Ok(()),
        Err(StripeFailure::Api(error)) if error.kind == StripeErrorKind::NotFound => Ok(()),
        Err(failure) => Err(StripeSyncError::of(failure)),
    }
}

fn coupon_of(discount: &DiscountRow, app_id: &str) -> Option<String> {
    discount
        .stripe
        .get(app_id)
        .and_then(|entry| entry.get("coupon"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `syncCoupons`: the discount's coupon in every keyed Stripe app that has none yet (or a new one
/// for every app with `recreate`). Returns the row with its stored Stripe map.
pub(crate) async fn sync_coupons(
    state: &AppState,
    client: &fr_db::Client,
    discount: &DiscountRow,
    recreate: bool,
) -> Result<DiscountRow, SyncFailure> {
    let mut map = discount.stripe.as_object().cloned().unwrap_or_default();
    for keyed in keyed_stripe_apps(state, client, &discount.project_id).await? {
        let app_id = keyed.app.id.clone();
        let existing = coupon_of(discount, &app_id);
        if existing.is_some() && !recreate {
            continue;
        }
        if recreate && let Some(coupon) = existing.as_deref() {
            delete_coupon(&keyed.reader, coupon).await?;
        }
        let params = coupon_params(client, discount, &app_id).await?;
        // A retried create returns the same coupon; a changed discount (or a re-creation) a new one.
        let salt = if recreate {
            format!(":{}", existing.as_deref().unwrap_or_default())
        } else {
            String::new()
        };
        let key = format!(
            "rd-coupon-{}-{}-{}",
            discount.id,
            app_id,
            hex16(&format!("{params}{salt}"))
        );
        let coupon = keyed
            .reader
            .post("/v1/coupons", &params, Some(&key))
            .await
            .map_err(StripeSyncError::of)?;
        let id = coupon
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        map.insert(app_id, json!({ "coupon": id }));
    }
    let stripe = Value::Object(map);
    client
        .execute(
            "update discounts set stripe = $1 where id = $2",
            &[&stripe, &discount.id],
        )
        .await?;
    let mut row = discount.clone();
    row.stripe = stripe;
    Ok(row)
}

/// `syncCodes`: a promotion code for each code in every keyed Stripe app of the discount; active
/// unless the discount is disabled. Each code's Stripe map is saved as it is created.
pub(crate) async fn sync_codes(
    state: &AppState,
    client: &fr_db::Client,
    discount: &DiscountRow,
    codes: &mut [DiscountCodeRow],
    recreate: bool,
) -> Result<(), SyncFailure> {
    for keyed in keyed_stripe_apps(state, client, &discount.project_id).await? {
        let app_id = keyed.app.id.clone();
        let Some(coupon) = coupon_of(discount, &app_id) else {
            continue;
        };
        for code in codes.iter_mut() {
            let have = code
                .stripe
                .get(&app_id)
                .and_then(Value::as_str)
                .map(str::to_owned);
            if have.is_some() && !recreate {
                continue;
            }
            if recreate && let Some(have) = have.as_deref() {
                let _ = keyed
                    .reader
                    .post(
                        &format!(
                            "/v1/promotion_codes/{}",
                            fr_stores::stripe::encode_uri_component(have)
                        ),
                        &json!({ "active": false }),
                        None,
                    )
                    .await;
            }
            let metadata = json!({ "fullrevenue_discount": discount.id });
            let expires = discount.expires_at.map(|expires| expires.timestamp());
            let active = discount.disabled_at.is_none();
            let key = format!(
                "rd-promo-{}-{}-{}-{}",
                discount.id, app_id, code.code_key, coupon
            );
            // API 2025-09-30 moved the coupon under `promotion` and refuses `coupon`; older accounts
            // refuse `promotion`. No version is pinned, so the account's own decides.
            let current = fr_stores::stripe::promotion_code_params(
                &code.code,
                active,
                fr_stores::stripe::PromotionTarget::Promotion(&coupon),
                expires,
                Some(&metadata),
            );
            let created = match keyed
                .reader
                .post("/v1/promotion_codes", &current, Some(&key))
                .await
            {
                Ok(created) => created,
                Err(StripeFailure::Api(error))
                    if error.kind == StripeErrorKind::Invalid
                        && error.message.to_lowercase().contains("unknown parameter") =>
                {
                    let legacy = fr_stores::stripe::promotion_code_params(
                        &code.code,
                        active,
                        fr_stores::stripe::PromotionTarget::Coupon(&coupon),
                        expires,
                        Some(&metadata),
                    );
                    keyed
                        .reader
                        .post(
                            "/v1/promotion_codes",
                            &legacy,
                            Some(&format!("{key}-legacy")),
                        )
                        .await
                        .map_err(StripeSyncError::of)?
                }
                Err(failure) => return Err(StripeSyncError::of(failure).into()),
            };
            let id = created
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let mut stripe = code.stripe.as_object().cloned().unwrap_or_default();
            stripe.insert(app_id.clone(), json!(id));
            let stripe = Value::Object(stripe);
            client
                .execute(
                    "update discount_codes set stripe = $1 where project_id = $2 and code_key = $3",
                    &[&stripe, &discount.project_id, &code.code_key],
                )
                .await?;
            code.stripe = stripe;
        }
    }
    Ok(())
}

/// `setCodesActive`: turns the codes' promotion codes on or off in every keyed Stripe app.
pub(crate) async fn set_codes_active(
    state: &AppState,
    client: &fr_db::Client,
    discount: &DiscountRow,
    codes: &[DiscountCodeRow],
    active: bool,
) -> Result<(), SyncFailure> {
    for keyed in keyed_stripe_apps(state, client, &discount.project_id).await? {
        for code in codes {
            if let Some(id) = code.stripe.get(&keyed.app.id).and_then(Value::as_str) {
                keyed
                    .reader
                    .post(
                        &format!(
                            "/v1/promotion_codes/{}",
                            fr_stores::stripe::encode_uri_component(id)
                        ),
                        &json!({ "active": active }),
                        None,
                    )
                    .await
                    .map_err(StripeSyncError::of)?;
            }
        }
    }
    Ok(())
}

/// `deleteCoupons`.
pub(crate) async fn delete_coupons(
    state: &AppState,
    client: &fr_db::Client,
    discount: &DiscountRow,
) -> Result<(), SyncFailure> {
    for keyed in keyed_stripe_apps(state, client, &discount.project_id).await? {
        if let Some(coupon) = coupon_of(discount, &keyed.app.id) {
            delete_coupon(&keyed.reader, &coupon).await?;
        }
    }
    Ok(())
}
