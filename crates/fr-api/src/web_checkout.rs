//! Hosted checkout and redemption (port of `apps/server/src/services/web/{checkout,discounts,catalog}.ts`).
//!
//! A checkout is a `web_checkouts` row plus a Stripe Checkout Session created with the developer's
//! own key. Completion goes through the Stripe store path (the webhook or the success page), so the
//! usual events fire. Redemption links attach the anonymous purchase to the app user id the SDK
//! sends. The rendering and HTTP wiring live in [`crate::web_pages`] and [`crate::sdk`].

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use fr_db::models::CustomerRow;
use fr_db::web::DiscountRow;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::stripe_client::{StripeFailure, StripeReader};
use fr_db::Executor;

/// `CAPPED_CHECKOUT_MINUTES`: how long an unpaid checkout holds one use of a capped discount
/// (Stripe's minimum session expiry is 30 minutes, so 31 covers every session that can still pay).
pub(crate) const CAPPED_CHECKOUT_MINUTES: i64 = 31;
/// `HOLD_MS`: the hold outlives every session (`CAPPED_CHECKOUT_MINUTES + 2` minutes).
pub(crate) fn held_since(now: DateTime<Utc>) -> DateTime<Utc> {
    now - Duration::minutes(CAPPED_CHECKOUT_MINUTES + 2)
}

/// `USED_UP`.
pub(crate) const USED_UP: &str = "This code has been used the maximum number of times.";

/// A checkout that could not start, with the message the page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckoutError {
    pub(crate) status: u16,
    pub(crate) message: String,
}

impl CheckoutError {
    pub(crate) fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

/// An internal failure (database, unreadable secrets): the page answers 500.
#[derive(Debug)]
pub(crate) enum WebFailure {
    Checkout(CheckoutError),
    Internal(String),
}

impl From<fr_db::models::QueryError> for WebFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

impl From<fr_db::ConnectError> for WebFailure {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::Internal(error.to_string())
    }
}

/// `StartInput`.
pub(crate) struct StartInput {
    pub(crate) app: fr_db::catalog_v2::AppCatalogRow,
    pub(crate) offering: fr_db::catalog_v2::OfferingCatalogRow,
    pub(crate) package_key: String,
    pub(crate) source_type: String,
    pub(crate) source_id: Option<String>,
    pub(crate) discount_id: Option<String>,
    pub(crate) app_user_id: Option<String>,
    pub(crate) visitor_id: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) code: Option<String>,
    pub(crate) funnel_session_id: Option<String>,
    pub(crate) attributes: Map<String, Value>,
    pub(crate) page_url: String,
    pub(crate) success_url: Option<String>,
    pub(crate) cancel_url: Option<String>,
}

/// A started checkout: the saved row, the Stripe page and the package it sells.
pub(crate) struct StartedCheckout {
    pub(crate) checkout: fr_db::stripe::WebCheckoutRow,
    pub(crate) url: String,
}

/// `newAnonymousId`: `$RCAnonymousID:` and 32 hex characters.
pub(crate) fn new_anonymous_id() -> Result<String, WebFailure> {
    let bytes = crate::apps::random_bytes().map_err(|error| WebFailure::Internal(error.message))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("$RCAnonymousID:{hex}"))
}

fn valid_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !local.chars().any(char::is_whitespace)
        && !domain.is_empty()
        && !domain.chars().any(char::is_whitespace)
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn js_slice(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// `discountLabel` for a web package's currency.
pub(crate) fn discount_label(discount: &DiscountRow, currency: &str) -> String {
    let what = if discount.discount_type == "percentage" {
        format!("{}% off", discount.percentage.unwrap_or(0))
    } else {
        let amounts = discount.fixed_amounts.as_ref().and_then(Value::as_object);
        let upper = currency.to_uppercase();
        let (currency, amount) = match amounts {
            Some(amounts) if amounts.contains_key(&upper) => (
                upper.clone(),
                amounts.get(&upper).and_then(Value::as_f64).unwrap_or(0.0),
            ),
            Some(amounts) => match amounts.iter().next() {
                Some((currency, amount)) => (currency.clone(), amount.as_f64().unwrap_or(0.0)),
                None => ("USD".to_owned(), 0.0),
            },
            None => ("USD".to_owned(), 0.0),
        };
        format!(
            "{} off",
            crate::discounts::format_money(
                crate::discounts::major_to_minor(amount, &currency),
                &currency
            )
        )
    };
    if discount.duration_mode == "forever" {
        return format!("{what}, every payment");
    }
    if discount.duration_mode == "time_window" {
        let months = crate::discounts::months_of(discount.time_window.as_deref()).unwrap_or(0);
        return format!(
            "{what} for {months} month{}",
            if months == 1 { "" } else { "s" }
        );
    }
    format!("{what} your first payment")
}

/// One discount a checkout may use: the row, its code, the Stripe discount to send and its label.
pub(crate) struct AppliedDiscount {
    pub(crate) discount: DiscountRow,
    pub(crate) code: Option<fr_db::web::DiscountCodeRow>,
    pub(crate) stripe: Value,
    pub(crate) label: String,
}

/// `discountForCheckout`: a typed code, or an automatic discount (a link's or a paywall step's).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn discount_for_checkout(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
    code: Option<&str>,
    discount_id: Option<&str>,
    product: &fr_db::catalog_v2::ProductCatalogRow,
    currency: &str,
    app_user_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<AppliedDiscount>, WebFailure> {
    let refused = |message: &str| WebFailure::Checkout(CheckoutError::new(400, message));
    let (mut discount, mut code_row) =
        if let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) {
            let Some(row) =
                fr_db::web_checkout::discount_code_by_key(client, project_id, &code.to_uppercase())
                    .await?
            else {
                return Err(refused("This code is not valid."));
            };
            let Some(discount) =
                fr_db::web_checkout::discount_by_id(client, project_id, &row.discount_id).await?
            else {
                return Err(refused("This code is not valid."));
            };
            (discount, Some(row))
        } else if let Some(discount_id) = discount_id {
            match fr_db::web_checkout::discount_by_id(client, project_id, discount_id).await? {
                Some(discount) => (discount, None),
                None => return Ok(None),
            }
        } else {
            return Ok(None);
        };
    if discount.disabled_at.is_some() {
        return Err(refused("This code is no longer active."));
    }
    if discount.expires_at.is_some_and(|expires| expires <= now) {
        return Err(refused("This code has expired."));
    }
    if let Some(max) = discount.max_redemptions {
        let pending =
            fr_db::web_checkout::pending_uses(client, &discount.id, held_since(now)).await?;
        if i64::from(discount.times_redeemed) + pending >= i64::from(max) {
            return Err(refused(USED_UP));
        }
    }
    let identifiers = discount
        .product_identifiers
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matches_product = identifiers.iter().any(|identifier| {
        identifier.as_str() == Some(product.store_identifier.as_str())
            || identifier.as_str() == Some(product.id.as_str())
    });
    if !identifiers.is_empty() && !matches_product {
        return Err(refused("This code does not apply to this plan."));
    }
    if discount.discount_type == "fixed_amount"
        && discount
            .fixed_amounts
            .as_ref()
            .and_then(Value::as_object)
            .is_none_or(|amounts| !amounts.contains_key(&currency.to_uppercase()))
    {
        return Err(refused(&format!(
            "This code does not apply to payments in {}.",
            currency.to_uppercase()
        )));
    }
    if discount.eligibility != "everyone"
        && let Some(app_user_id) = app_user_id
        && let Some(customer) =
            fr_db::models::find_customer(client, project_id, app_user_id).await?
    {
        let (subscriptions, non_subscriptions) =
            fr_db::web_checkout::customer_purchase_counts(client, &customer.id).await?;
        let products =
            fr_db::web_checkout::customer_subscription_products(client, &customer.id).await?;
        let refused_for_eligibility = match discount.eligibility.as_str() {
            "never_purchased" => subscriptions + non_subscriptions > 0,
            "never_subscribed" => subscriptions > 0,
            _ => products
                .iter()
                .any(|identifier| identifier == &product.store_identifier),
        };
        if refused_for_eligibility {
            return Err(refused("This code is for new customers only."));
        }
    }
    // A discount or code made before the Stripe app had a key is created in Stripe now; a failed
    // sync is only logged, and the checkout is then refused below.
    let has_coupon = |discount: &fr_db::web::DiscountRow| {
        discount
            .stripe
            .get(app_id)
            .and_then(|entry| entry.get("coupon"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let code_missing = code_row
        .as_ref()
        .is_some_and(|code| code.stripe.get(app_id).is_none_or(Value::is_null));
    if has_coupon(&discount).is_none() || code_missing {
        let synced = async {
            if has_coupon(&discount).is_none() {
                discount =
                    crate::stripe_writes::sync_coupons(state, client, &discount, false).await?;
            }
            if let Some(code) = code_row.as_mut() {
                crate::stripe_writes::sync_codes(
                    state,
                    client,
                    &discount,
                    std::slice::from_mut(code),
                    false,
                )
                .await?;
            }
            Ok::<(), crate::stripe_writes::SyncFailure>(())
        }
        .await;
        if let Err(failure) = synced {
            let error = crate::v2::V2Error::from(failure);
            eprintln!("discount sync at checkout: {}", error.message);
        }
    }
    let Some(coupon) = has_coupon(&discount) else {
        return Err(refused("This code cannot be used right now."));
    };
    let stripe = match &code_row {
        Some(code) => match code.stripe.get(app_id).and_then(Value::as_str) {
            Some(promotion) => json!({"promotion_code": promotion}),
            None => return Err(refused("This code cannot be used right now.")),
        },
        None => json!({"coupon": coupon}),
    };
    let label = discount_label(&discount, currency);
    Ok(Some(AppliedDiscount {
        discount,
        code: code_row,
        stripe,
        label,
    }))
}

/// `startCheckout`: the row, the Stripe session and its page URL.
pub(crate) async fn start_checkout(
    state: &AppState,
    client: &mut fr_db::Client,
    input: StartInput,
) -> Result<StartedCheckout, WebFailure> {
    let now = state.now();
    let packages = fr_db::web_checkout::web_packages(
        client,
        &input.app.project_id,
        &input.app.id,
        &input.offering.id,
    )
    .await?;
    let Some(package) = packages
        .iter()
        .find(|package| {
            package.package.lookup_key == input.package_key
                || package.package.id == input.package_key
        })
        .cloned()
    else {
        return Err(WebFailure::Checkout(CheckoutError::new(
            400,
            "This plan is not for sale on the web.",
        )));
    };
    let mut app_user_id = input
        .app_user_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if app_user_id
        .as_deref()
        .is_some_and(|value| value.encode_utf16().count() > 100)
    {
        return Err(WebFailure::Checkout(CheckoutError::new(
            400,
            "app_user_id is too long.",
        )));
    }
    let anonymous = app_user_id.is_none();
    // A funnel visitor's anonymous id is used only while no customer has it: an id that is already
    // someone's would put the purchase on that customer, and redeeming it would move all of theirs.
    let visitor = match (app_user_id.is_some(), input.visitor_id.as_deref()) {
        (false, Some(visitor))
            if is_anonymous_id(visitor)
                && fr_db::models::find_customer(client, &input.app.project_id, visitor)
                    .await?
                    .is_none() =>
        {
            Some(visitor.to_owned())
        }
        _ => None,
    };
    if app_user_id.is_none() {
        app_user_id = Some(visitor.unwrap_or(new_anonymous_id()?));
    }
    let app_user_id = app_user_id.expect("set above");
    let email = input
        .email
        .as_deref()
        .map(str::trim)
        .filter(|email| valid_email(email))
        .map(|email| js_slice(email, 254));
    let code = input
        .code
        .as_deref()
        .map(|code| js_slice(code, 64))
        .filter(|code| !code.trim().is_empty());
    let discount_id = if code.is_some() {
        None
    } else {
        input.discount_id.as_deref()
    };
    let applied = discount_for_checkout(
        state,
        client,
        &input.app.project_id,
        &input.app.id,
        code.as_deref(),
        discount_id,
        &package.product,
        &package.web.currency,
        (!anonymous).then_some(app_user_id.as_str()),
        now,
    )
    .await?;
    let id = random_id("wco_", 16)?;
    let mut attributes = input.attributes.clone();
    if let Some(email) = &email {
        attributes.insert("$email".to_owned(), json!(email));
    }
    let attributes = Value::Object(attributes);
    let insert = fr_db::web_checkout::NewWebCheckout {
        id: &id,
        project_id: &input.app.project_id,
        app_id: &input.app.id,
        source_type: &input.source_type,
        source_id: input.source_id.as_deref(),
        offering_id: &input.offering.id,
        package_id: &package.package.id,
        product_id: &package.product.id,
        app_user_id: &app_user_id,
        anonymous,
        email: email.as_deref(),
        discount_id: applied.as_ref().map(|applied| applied.discount.id.as_str()),
        discount_code: applied
            .as_ref()
            .and_then(|applied| applied.code.as_ref())
            .map(|code| code.code_key.as_str()),
        funnel_session_id: input.funnel_session_id.as_deref(),
        attributes: &attributes,
        created_at: now,
    };
    let row = match applied
        .as_ref()
        .and_then(|applied| applied.discount.max_redemptions)
    {
        Some(max) => fr_db::web_checkout::insert_web_checkout_capped(
            client,
            &insert,
            &applied.as_ref().expect("applied").discount.id,
            i64::from(max),
            held_since(now),
        )
        .await?
        .ok_or_else(|| WebFailure::Checkout(CheckoutError::new(400, USED_UP)))?,
        None => fr_db::web_checkout::insert_web_checkout(client, &insert).await?,
    };
    let app = crate::store_secrets::with_store_secrets(state, input.app.clone())
        .map_err(|error| WebFailure::Internal(error.to_string()))?;
    let config = crate::web::web_config_of(client, &input.app)
        .await
        .map_err(|error| WebFailure::Internal(error.message))?;
    let Some(gateway) = state.stripe_gateway() else {
        fr_db::web_checkout::fail_web_checkout(client, &row.id).await?;
        return Err(WebFailure::Checkout(CheckoutError::new(
            503,
            "Checkout is not available right now. The seller has been told.",
        )));
    };
    let reader = match StripeReader::for_catalog_app(&app, gateway) {
        Ok(reader) => reader,
        Err(_) => {
            fr_db::web_checkout::fail_web_checkout(client, &row.id).await?;
            return Err(WebFailure::Checkout(CheckoutError::new(
                503,
                "Checkout is not available right now. The seller has been told.",
            )));
        }
    };
    let metadata_key = app
        .credentials
        .get("app_user_id_metadata_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or("app_user_id");
    let mut metadata = Map::new();
    metadata.insert(metadata_key.to_owned(), json!(app_user_id));
    metadata.insert("fr_app_user_id".to_owned(), json!(app_user_id));
    metadata.insert("fr_checkout".to_owned(), json!(row.id));
    metadata.insert(
        "fr_source".to_owned(),
        json!(format!(
            "{}:{}",
            input.source_type,
            input.source_id.as_deref().unwrap_or("")
        )),
    );
    metadata.insert("fr_offering".to_owned(), json!(input.offering.lookup_key));
    let metadata = Value::Object(metadata);
    let separator = if input.page_url.contains('?') {
        "&"
    } else {
        "?"
    };
    let success_url = input.success_url.clone().unwrap_or_else(|| {
        format!(
            "{}/success?co={}&session_id={{CHECKOUT_SESSION_ID}}",
            input.page_url.split('?').next().unwrap_or(""),
            row.id
        )
    });
    let cancel_url = input
        .cancel_url
        .clone()
        .or_else(|| {
            config
                .config
                .get("cancel_url")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("{}{separator}canceled=1", input.page_url));
    let mut params = Map::new();
    params.insert(
        "mode".to_owned(),
        json!(if package.web.interval.is_some() {
            "subscription"
        } else {
            "payment"
        }),
    );
    params.insert(
        "line_items".to_owned(),
        json!([{"price": package.web.stripe_price_id, "quantity": 1}]),
    );
    params.insert("success_url".to_owned(), json!(success_url));
    params.insert("cancel_url".to_owned(), json!(cancel_url));
    params.insert("client_reference_id".to_owned(), json!(row.id));
    params.insert("metadata".to_owned(), metadata.clone());
    if let Some(email) = &email {
        params.insert("customer_email".to_owned(), json!(email));
    }
    if let Some(applied) = &applied {
        params.insert("discounts".to_owned(), json!([applied.stripe.clone()]));
    }
    let capped = applied
        .as_ref()
        .and_then(|applied| applied.discount.max_redemptions);
    if capped.is_some() {
        params.insert(
            "expires_at".to_owned(),
            json!(now.timestamp() + CAPPED_CHECKOUT_MINUTES * 60),
        );
    }
    if package.web.interval.is_some() {
        let mut subscription = Map::new();
        subscription.insert("metadata".to_owned(), metadata);
        if let Some(days) = package.web.trial_days.filter(|days| *days > 0) {
            subscription.insert("trial_period_days".to_owned(), json!(days));
        }
        params.insert("subscription_data".to_owned(), Value::Object(subscription));
    } else {
        params.insert(
            "payment_intent_data".to_owned(),
            json!({"metadata": metadata}),
        );
    }
    let idempotency_key = format!("fr-checkout-{}", row.id);
    let session = match reader
        .create_checkout_session(&Value::Object(params), &idempotency_key)
        .await
    {
        Ok(session) => session,
        Err(failure) => {
            if let StripeFailure::Api(error) = &failure
                && error.kind == fr_stores::stripe::StripeErrorKind::Credentials
            {
                let _ =
                    fr_db::stripe::record_credential_failure(client, &app.id, &error.message, now)
                        .await;
            }
            fr_db::web_checkout::fail_web_checkout(client, &row.id).await?;
            return Err(match failure {
                StripeFailure::Api(error) => match error.kind {
                    fr_stores::stripe::StripeErrorKind::Credentials => {
                        WebFailure::Checkout(CheckoutError::new(
                            503,
                            "Checkout is not available right now. The seller has been told.",
                        ))
                    }
                    fr_stores::stripe::StripeErrorKind::Transient => {
                        WebFailure::Checkout(CheckoutError::new(
                            503,
                            "Checkout is busy right now. Try again in a moment.",
                        ))
                    }
                    _ => WebFailure::Checkout(CheckoutError::new(
                        400,
                        format!("Checkout could not start: {}", error.message),
                    )),
                },
                StripeFailure::NoKey(_) | StripeFailure::Sealed => {
                    WebFailure::Checkout(CheckoutError::new(
                        503,
                        "Checkout is not available right now. The seller has been told.",
                    ))
                }
            });
        }
    };
    let Some(saved) = fr_db::web_checkout::attach_web_checkout_session(
        client,
        &row.id,
        &session.id,
        !session.livemode,
    )
    .await?
    else {
        return Err(WebFailure::Internal(
            "the checkout row disappeared while saving its session".to_owned(),
        ));
    };
    let Some(url) = session.url else {
        return Err(WebFailure::Checkout(CheckoutError::new(
            503,
            "Stripe did not return a checkout page.",
        )));
    };
    if input.source_type == "funnel"
        && let Some(funnel_id) = &input.source_id
        && let Some(session_id) = &input.funnel_session_id
        && let Ok(Some(funnel)) = fr_db::web::funnel(client, &input.app.project_id, funnel_id).await
    {
        let mut event = crate::funnel_events::FunnelEvent::new(
            &input.app.project_id,
            &funnel,
            session_id,
            "checkout_started",
            now,
        );
        event.app_user_id = Some(app_user_id.clone());
        event.sandbox = !session.livemode;
        event
            .extra
            .insert("package".to_owned(), json!(package.package.lookup_key));
        if let Err(error) = crate::funnel_events::record(client, &event).await {
            eprintln!("funnel event: {error}");
        }
    }
    Ok(StartedCheckout {
        checkout: saved,
        url,
    })
}

fn is_anonymous_id(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("$RCAnonymousID:") else {
        return false;
    };
    rest.len() == 32
        && rest
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn random_id(prefix: &str, len: usize) -> Result<String, WebFailure> {
    let bytes = crate::apps::random_bytes().map_err(|error| WebFailure::Internal(error.message))?;
    Ok(fr_core::ids::new_id(prefix, len, &bytes))
}

// ---- Redemption tokens ------------------------------------------------------------------------

fn random_seed() -> Result<String, WebFailure> {
    let bytes = crate::apps::random_bytes().map_err(|error| WebFailure::Internal(error.message))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `tokenFor`: `frrt_` and base64url(SHA-256(seed.generation)).
pub(crate) fn token_for(seed: &str, generation: i32) -> String {
    let digest = Sha256::digest(format!("{seed}.{generation}").as_bytes());
    format!("frrt_{}", URL_SAFE_NO_PAD.encode(digest))
}

/// `obfuscateEmail`: `t***@e******e.com`.
pub(crate) fn obfuscate_email(email: &str) -> String {
    let (name, domain) = email.split_once('@').unwrap_or((email, ""));
    let mut parts = domain.split('.');
    let label = parts.next().unwrap_or("");
    let hidden = if label.chars().count() <= 2 {
        format!(
            "{}*",
            label.chars().next().map(String::from).unwrap_or_default()
        )
    } else {
        let chars: Vec<char> = label.chars().collect();
        format!(
            "{}{}{}",
            chars[0],
            "*".repeat(chars.len() - 2),
            chars[chars.len() - 1]
        )
    };
    let rest: Vec<&str> = parts.collect();
    let mut domain = hidden;
    if !rest.is_empty() {
        domain.push('.');
        domain.push_str(&rest.join("."));
    }
    format!(
        "{}***@{domain}",
        name.chars().next().map(String::from).unwrap_or_default()
    )
}

/// `issueToken`: the next generation, written only over the generation the caller read. Another
/// call that wrote first answers the token it wrote (`issued` false).
async fn issue_token(
    client: &fr_db::Client,
    row: &fr_db::stripe::WebCheckoutRow,
    hours: i64,
    now: DateTime<Utc>,
) -> Result<(String, fr_db::stripe::WebCheckoutRow, bool), WebFailure> {
    let seed = row.redemption_seed.clone().unwrap_or(random_seed()?);
    let generation = row.redemption_generation + 1;
    let token = token_for(&seed, generation);
    let mut previous: Vec<Value> = row
        .previous_token_hashes
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(old) = &row.redemption_token_hash {
        previous.push(json!(old));
    }
    if previous.len() > 20 {
        previous.drain(0..previous.len() - 20);
    }
    let previous = Value::Array(previous);
    let expires_at = now + Duration::hours(hours);
    let saved = fr_db::web_checkout::issue_redemption_token(
        client,
        &row.id,
        row.redemption_generation,
        &seed,
        generation,
        &fr_db::models::sha256_hex(&token),
        expires_at,
        &previous,
    )
    .await?;
    if let Some(saved) = saved {
        return Ok((token, saved, true));
    }
    let Some(current) = fr_db::stripe::web_checkout_by_id(client, &row.id).await? else {
        return Err(WebFailure::Internal("the checkout disappeared".to_owned()));
    };
    let Some(seed) = current.redemption_seed.as_deref() else {
        return Err(WebFailure::Internal(
            "a checkout has a generation but no redemption seed".to_owned(),
        ));
    };
    Ok((
        token_for(seed, current.redemption_generation),
        current,
        false,
    ))
}

/// `currentToken`: what the success page shows, or a new token when the old one expired.
pub(crate) async fn current_token(
    state: &AppState,
    client: &fr_db::Client,
    row: &fr_db::stripe::WebCheckoutRow,
    hours: i64,
) -> Result<Option<String>, WebFailure> {
    if !row.anonymous || row.status != "completed" || row.redeemed_at.is_some() {
        return Ok(None);
    }
    let now = state.now();
    match (&row.redemption_seed, row.redemption_expires_at) {
        (Some(seed), Some(expires)) if expires > now => {
            Ok(Some(token_for(seed, row.redemption_generation)))
        }
        _ => Ok(Some(issue_token(client, row, hours, now).await?.0)),
    }
}

/// `deepLinkFor`.
pub(crate) fn deep_link_for(scheme: &str, token: &str) -> String {
    format!(
        "{scheme}://redeem_web_purchase?redemption_token={}",
        fr_stores::stripe::encode_uri_component(token)
    )
}

/// `redeemUrlFor`.
pub(crate) fn redeem_url_for(pay_base: &str, token: &str) -> String {
    format!(
        "{pay_base}/r/{}",
        fr_stores::stripe::encode_uri_component(token)
    )
}

/// `mailPayBase`: configured URLs only, never the request's Host or X-Forwarded-Host. `origin` is
/// the last resort for a deployment with neither setting; a notification has no request origin, so
/// it passes `None` and answers `None` when nothing is configured.
pub(crate) fn mail_pay_base(state: &AppState, origin: Option<&str>) -> Option<String> {
    if let Some(pay_url) = state.pay_url().map(str::trim).filter(|url| !url.is_empty()) {
        return Some(crate::web::pay_base_of(Some(pay_url), origin.unwrap_or("")));
    }
    if let Some(public_url) = state
        .public_url()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        return Some(format!("{}/pay", public_url.trim_end_matches('/')));
    }
    origin.map(|origin| crate::web::pay_base_of(None, origin))
}

fn redemption_email(app_name: &str, url: &str, expires_in_hours: i64) -> (String, String, String) {
    let cleaned: String = app_name
        .chars()
        .map(|c| {
            if c <= '\u{1f}' || c == '\u{7f}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let subject = format!("Your {cleaned} purchase is ready");
    let text = [
        "Thanks for your purchase.".to_owned(),
        String::new(),
        format!("Open this link on the phone where {app_name} is installed to unlock it:"),
        url.to_owned(),
        String::new(),
        format!("The link works for {expires_in_hours} hours. If it expires, open it anyway and we will send a new one."),
    ]
    .join("\n");
    let html = format!(
        "<!doctype html><html><body style=\"margin:0;padding:32px 16px;background:#FFFFFF;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#0A0A0A\"><div style=\"max-width:480px;margin:0 auto\"><h1 style=\"font-size:22px;line-height:30px;margin:0 0 16px\">{}</h1><p style=\"font-size:15px;line-height:24px;margin:0 0 16px\">Thanks for your purchase. Open this link on the phone where {} is installed to unlock it.</p><p style=\"margin:0 0 24px\"><a href=\"{}\" style=\"display:inline-block;padding:12px 20px;background:#0A0A0A;color:#FFFFFF;text-decoration:none;font-weight:600\">Open {}</a></p><p style=\"font-size:13px;line-height:20px;color:#525252;margin:0\">The link works for {expires_in_hours} hours. If it expires, open it anyway and we will send a new one.</p></div></body></html>",
        crate::web_pages::esc(&subject),
        crate::web_pages::esc(app_name),
        crate::web_pages::esc(url),
        crate::web_pages::esc(app_name),
    );
    (subject, text, html)
}

/// `sendRedemption`: emails the link; `pay_base` must come from configuration, never the request
/// host. Answers whether the mailer accepted it.
pub(crate) async fn send_redemption(
    state: &AppState,
    client: &fr_db::Client,
    row: &fr_db::stripe::WebCheckoutRow,
    token: &str,
    pay_base: &str,
) -> Result<bool, WebFailure> {
    let (Some(email), Some(mailer)) = (row.email.as_deref(), state.mailer()) else {
        return Ok(false);
    };
    let Some(app) = fr_db::catalog_v2::app(client, &row.project_id, &row.app_id).await? else {
        return Ok(false);
    };
    let config = crate::web::web_config_of(client, &app)
        .await
        .map_err(|error| WebFailure::Internal(error.message))?;
    let app_name = config
        .config
        .get("app_name")
        .and_then(Value::as_str)
        .unwrap_or(&app.name)
        .to_owned();
    let hours = config
        .config
        .get("redemption_link_hours")
        .and_then(Value::as_i64)
        .unwrap_or(24);
    let url = redeem_url_for(pay_base, token);
    let (subject, text, html) = redemption_email(&app_name, &url, hours);
    let reply_to = config
        .config
        .get("support_email")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mail = crate::OutgoingMail {
        to: email.to_owned(),
        subject,
        text,
        html,
        reply_to,
        headers: Vec::new(),
        from_name: None,
        from: None,
    };
    match mailer.send(mail).await {
        Ok(true) => {
            fr_db::web_checkout::mark_redemption_sent(client, &row.id, state.now()).await?;
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(error) => {
            eprintln!("redemption email: {error}");
            Ok(false)
        }
    }
}

// ---- Redemption ------------------------------------------------------------------------------

/// Why `POST /v1/subscribers/redeem_purchase` refused.
#[derive(Debug)]
pub(crate) enum RedeemError {
    /// 7849
    InvalidToken,
    /// 7853, with the buyer's obfuscated email when one is known.
    Expired(Option<String>),
    /// 7852
    AlreadyRedeemed,
    /// 7101: another request is moving the purchase.
    Busy,
    Internal(String),
}

impl From<fr_db::models::QueryError> for RedeemError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

impl From<crate::v2::V2Error> for RedeemError {
    fn from(error: crate::v2::V2Error) -> Self {
        Self::Internal(error.message)
    }
}

impl From<WebFailure> for RedeemError {
    fn from(error: WebFailure) -> Self {
        match error {
            WebFailure::Internal(message) => Self::Internal(message),
            WebFailure::Checkout(error) => Self::Internal(error.message),
        }
    }
}

fn token_shape(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("frrt_") else {
        return false;
    };
    (20..=100).contains(&rest.len())
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `redeemWebPurchase`: attach the anonymous web purchase to this app user id.
pub(crate) async fn redeem_web_purchase(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    app_user_id: &str,
    token: &str,
    platform: Option<&str>,
    pay_base: &str,
) -> Result<CustomerRow, RedeemError> {
    let now = state.now();
    if !token_shape(token) {
        return Err(RedeemError::InvalidToken);
    }
    let hash = fr_db::models::sha256_hex(token);
    let mut row =
        fr_db::web_checkout::web_checkout_by_token_hash(client, project_id, &hash).await?;
    let mut replaced = false;
    if row.is_none() {
        row = fr_db::web_checkout::web_checkout_by_previous_token_hash(client, project_id, &hash)
            .await?;
        replaced = row.is_some();
    }
    let Some(row) = row else {
        return Err(RedeemError::InvalidToken);
    };
    if row.status != "completed" || !row.anonymous {
        return Err(RedeemError::InvalidToken);
    }
    let target = fr_db::models::find_customer(client, project_id, app_user_id).await?;
    if row.redeemed_at.is_some() {
        return already_redeemed(client, &row, app_user_id, target.as_ref()).await;
    }
    if replaced
        || row.redemption_expires_at.is_none()
        || row
            .redemption_expires_at
            .is_some_and(|expires| expires <= now)
    {
        if let Some(app) = fr_db::catalog_v2::app(client, project_id, &row.app_id).await?
            && row.email.is_some()
            && row
                .redemption_sent_at
                .is_none_or(|sent| now - sent > Duration::hours(1))
        {
            let config = crate::web::web_config_of(client, &app)
                .await
                .map_err(|error| RedeemError::Internal(error.message))?;
            let hours = config
                .config
                .get("redemption_link_hours")
                .and_then(Value::as_i64)
                .unwrap_or(24);
            let (fresh, saved, issued) = issue_token(client, &row, hours, now).await?;
            // Two expired redeems at once send one email.
            if issued {
                let _ = send_redemption(state, client, &saved, &fresh, pay_base).await;
            }
        }
        return Err(RedeemError::Expired(
            row.email.as_deref().map(obfuscate_email),
        ));
    }
    let Some(_claim) =
        fr_db::web_checkout::claim_redemption(client, &row.id, app_user_id, now).await?
    else {
        let Some(current) = fr_db::stripe::web_checkout_by_id(client, &row.id).await? else {
            return Err(RedeemError::InvalidToken);
        };
        return already_redeemed(client, &current, app_user_id, target.as_ref()).await;
    };
    let owner = match apply_redemption(client, project_id, &row, app_user_id, target, now).await {
        Ok(owner) => owner,
        Err(error) => {
            let _ = fr_db::web_checkout::clear_redemption_claim(client, &row.id, app_user_id).await;
            return Err(error);
        }
    };
    fr_db::web_checkout::set_redeemed_customer(client, &row.id, &owner.id).await?;
    purchase_redeemed_event(client, &row, app_user_id, &owner.id, platform, now).await?;
    Ok(owner)
}

async fn apply_redemption(
    client: &mut fr_db::Client,
    project_id: &str,
    row: &fr_db::stripe::WebCheckoutRow,
    app_user_id: &str,
    target: Option<CustomerRow>,
    now: DateTime<Utc>,
) -> Result<CustomerRow, RedeemError> {
    let web = fr_db::models::find_customer(client, project_id, &row.app_user_id).await?;
    match (web, target) {
        (None, Some(target)) => Ok(target),
        (None, None) => {
            Ok(
                fr_db::models::get_or_create_customer(client, project_id, app_user_id, now)
                    .await?
                    .0,
            )
        }
        (Some(web), Some(target)) if target.id != web.id => {
            fr_db::models::merge_customers(client, &web.id, &target.id, now).await?;
            Ok(target)
        }
        (Some(_), Some(target)) => Ok(target),
        (Some(web), None) => {
            let added =
                fr_db::models::insert_alias(client, project_id, app_user_id, &web.id, now).await?;
            if added {
                return Ok(web);
            }
            // The app user id was created meanwhile (the app's own request): move the purchase into
            // it instead.
            match fr_db::models::find_customer(client, project_id, app_user_id).await? {
                Some(raced) if raced.id != web.id => {
                    let raced_id = raced.id.clone();
                    fr_db::models::merge_customers(client, &web.id, &raced_id, now).await?;
                    Ok(raced)
                }
                Some(raced) => Ok(raced),
                None => Ok(web),
            }
        }
    }
}

/// `alreadyRedeemed`: the same app user id (or the customer it went to) gets that customer; anyone
/// else gets 7852. A redeem still moving the purchase is waited for, briefly (the TypeScript polls
/// 30 × 100 ms).
async fn already_redeemed(
    client: &fr_db::Client,
    row: &fr_db::stripe::WebCheckoutRow,
    app_user_id: &str,
    target: Option<&CustomerRow>,
) -> Result<CustomerRow, RedeemError> {
    #[allow(unused_mut)]
    let mut current = row.clone();
    // A Worker has no blocking sleep: a second request there answers "try again" instead of waiting
    // for the first (the SDK retries). Native servers poll like the TypeScript.
    #[cfg(not(target_arch = "wasm32"))]
    {
        for _ in 0..30 {
            if current.redeemed_at.is_none()
                || current.redeemed_customer_id.is_some()
                || current.redeemed_app_user_id.as_deref() != Some(app_user_id)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            match fr_db::stripe::web_checkout_by_id(client, &row.id).await? {
                Some(fresh) => current = fresh,
                None => break,
            }
        }
    }
    let mine = current.redeemed_app_user_id.as_deref() == Some(app_user_id)
        || target
            .zip(current.redeemed_customer_id.as_deref())
            .is_some_and(|(target, customer_id)| target.id == customer_id);
    if mine && current.redeemed_customer_id.is_some() {
        if let Some(owner) =
            fr_db::models::find_customer(client, &row.project_id, app_user_id).await?
        {
            return Ok(owner);
        }
        if let Some(target) = target {
            return Ok(target.clone());
        }
    }
    if mine {
        return Err(RedeemError::Busy);
    }
    Err(RedeemError::AlreadyRedeemed)
}

/// `PURCHASE_REDEEMED`, in RevenueCat's sample shape plus `app_user_id`.
async fn purchase_redeemed_event(
    client: &fr_db::Client,
    row: &fr_db::stripe::WebCheckoutRow,
    app_user_id: &str,
    customer_id: &str,
    platform: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), RedeemError> {
    let product_store_identifier = match row.product_id.as_deref() {
        Some(product_id) => {
            let row = client
                .query_opt(
                    "select store_identifier from products where id = $1 limit 1",
                    &[&product_id],
                )
                .await
                .map_err(|error| RedeemError::Internal(error.to_string()))?;
            row.map(|row| row.get::<_, String>("store_identifier"))
        }
        None => None,
    };
    let map = fr_db::models::entitlement_map(client, &row.project_id).await?;
    let entitlement_ids: Vec<String> = match &product_store_identifier {
        Some(product) => map
            .iter()
            .filter(|(_, products)| products.contains(product))
            .map(|(entitlement, _)| entitlement.clone())
            .collect(),
        None => Vec::new(),
    };
    let id = fr_db::purchases::new_event_id(client).await?;
    let environment = if row.is_sandbox {
        "SANDBOX"
    } else {
        "PRODUCTION"
    };
    let redemption_platform = platform.unwrap_or("").to_lowercase();
    let event = json!({
        "app_id": row.app_id,
        "event_timestamp_ms": now.timestamp_millis(),
        "id": id,
        "store": "STRIPE",
        "environment": environment,
        "redeemed_from": [row.app_user_id],
        "redeemed_by": [app_user_id],
        "redemption_outcome": "alias",
        "redemption_platform": if redemption_platform.is_empty() { Value::Null } else { json!(redemption_platform) },
        "product_id": product_store_identifier,
        "entitlement_ids": if entitlement_ids.is_empty() { Value::Null } else { json!(entitlement_ids) },
        "workflow_id": if row.source_type == "funnel" { row.source_id.clone().map_or(Value::Null, |id| json!(id)) } else { Value::Null },
        "workflow_step_id": Value::Null,
        "trace_id": row.id,
        "app_user_id": app_user_id,
        "type": "PURCHASE_REDEEMED",
    });
    fr_db::purchases::insert_event(
        client,
        &fr_db::purchases::EventValues {
            id: id.clone(),
            project_id: row.project_id.clone(),
            customer_id: customer_id.to_owned(),
            event_type: "PURCHASE_REDEEMED".to_owned(),
            environment: environment.to_lowercase(),
            app_id: Some(row.app_id.clone()),
            payload: json!({"api_version": "1.0", "event": event}),
            event_timestamp_ms: now.timestamp_millis(),
            created_at: now,
        },
    )
    .await?;
    if let Value::Object(event) = &event {
        crate::event_queue::queue_deliveries(
            client,
            &crate::event_queue::RecordedEvent {
                project_id: &row.project_id,
                event_id: &id,
                event_type: "PURCHASE_REDEEMED",
                environment,
                app_id: Some(row.app_id.as_str()),
                now,
                event,
            },
        )
        .await?;
    }
    Ok(())
}
