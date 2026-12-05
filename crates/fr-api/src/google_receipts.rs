//! `POST /v1/receipts` for a Google Play app: the purchase token the Android SDK posts, read from
//! the Play Developer API with the app's service account and acknowledged.
//!
//! Source of truth: `apps/server/src/stores/google/index.ts` (`createGoogleStore().verify`,
//! `verifySubscription`, `replacedInfo`, `acknowledgeSubscriptionIfNeeded`, `verifyProduct`,
//! `acknowledgeProductIfNeeded`) and `stores/google/api.ts` (`toRCError`).
//!
//! - The product is `product_ids[0]`, else the first `platform_product_ids` entry; its base plan is
//!   the entry naming that product, else the first entry's. The catalog decides between a
//!   subscription (`productId:basePlan` first, then the product) and a one-time product; with no
//!   catalog entry a base plan or a `normal_duration` means a subscription, and otherwise the token
//!   is read as a subscription first and, when Google calls it invalid, as a one-time product.
//! - A pending subscription is 503 (the SDK retries), a cancelled pending one is 400; a pending
//!   one-time purchase is 503.
//! - A subscription that replaced another (`linkedPurchaseToken`) carries `replaces_store_key` and
//!   the replaced token's end of access, so the old chain ends now with PRODUCT_CHANGE.
//! - Unacknowledged purchases are acknowledged (subscriptions unless pending or expired;
//!   non-consumables only, the device consumes consumables). A failed acknowledgement is logged, not
//!   fatal: the SDK acknowledges too.
//! - Google's errors answer like `toRCError`: an invalid token is 400 `7103`; a credentials problem
//!   or an outage is 503 `7101` (and a credentials problem marks the app failing).
//!
//! The replaced token's order ids (`replacedOrderIds`) let an imported chain keyed by order id be
//! adopted. The OAuth exchange is the deployment's [`crate::google_client::PlayTokenSource`]: a
//! service account Google refuses is a credentials problem (503, the app marked failing), an
//! unreachable or 5xx token endpoint is transient (503 only).

use chrono::{DateTime, Utc};
use fr_stores::apple::VerifiedPurchase;
use fr_stores::google::api::{GoogleApiError, GoogleErrorKind, SubscriptionPurchaseV2};
use fr_stores::google::map::{
    ACKNOWLEDGEMENT_STATE_PENDING, MapContext, PURCHASE_STATE_PENDING, Posted, Reported, S_EXPIRED,
    S_PENDING, S_PENDING_CANCELED, line_item_of, map_product, map_subscription,
};

use crate::AppState;
use crate::error::SdkError;
use crate::google_client::PlayReader;
use crate::google_notifications::{replaced_info, to_apple_one_time, to_apple_subscription};
use crate::receipts::{Catalog, ReceiptInput};

const STORE: &str = "play_store";

/// What a Play receipt proved: the purchases, and the Google-only fields the generic purchase shape
/// does not carry, written once the rows exist.
pub(crate) struct PlayVerified {
    pub(crate) purchases: Vec<VerifiedPurchase>,
    pub(crate) extras: Vec<PlayExtras>,
}

/// A subscription's auto-resume date and cancel survey answer.
pub(crate) struct PlayExtras {
    store_key: String,
    auto_resume_date: Option<DateTime<Utc>>,
    cancel_survey_reason: Reported<String>,
}

/// Why a Play verification failed before it became an SDK answer.
enum Failure {
    Google(GoogleApiError),
    Sdk(SdkError),
}

impl From<GoogleApiError> for Failure {
    fn from(error: GoogleApiError) -> Self {
        Self::Google(error)
    }
}

/// `toRCError`.
fn to_rc_error(failure: Failure) -> SdkError {
    match failure {
        Failure::Sdk(error) => error,
        Failure::Google(error) => {
            let answer = error.rc_answer();
            if answer.status == 400 {
                SdkError::InvalidReceipt(answer.message)
            } else {
                SdkError::StoreProblem(answer.message)
            }
        }
    }
}

/// `googleStore.verify`.
pub(crate) async fn verify_google(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    catalog: &Catalog,
    now: DateTime<Utc>,
) -> Result<PlayVerified, SdkError> {
    let Some(token) = input
        .fetch_token
        .as_deref()
        .filter(|token| !token.is_empty())
    else {
        return Err(SdkError::InvalidReceipt(
            "fetch_token (the Google Play purchase token) is required.".to_owned(),
        ));
    };
    let product_id = input.product_ids.first().cloned().or_else(|| {
        input
            .platform_entries
            .first()
            .and_then(|entry| entry.product_id.clone())
    });
    let base_plan = input
        .platform_entries
        .iter()
        .find(|entry| entry.product_id == product_id)
        .and_then(|entry| entry.base_plan_id.clone())
        .or_else(|| {
            input
                .platform_entries
                .first()
                .and_then(|entry| entry.base_plan_id.clone())
        })
        .filter(|plan| !plan.is_empty());
    let product_type = product_id.as_deref().and_then(|product_id| {
        base_plan
            .as_deref()
            .and_then(|plan| catalog.product_type(&format!("{product_id}:{plan}")))
            .or_else(|| catalog.product_type(product_id))
    });
    let posted = Posted {
        product_id: product_id.clone(),
        price: input.price,
        currency: input.currency.clone(),
    };
    let verify = async {
        let reader = PlayReader::for_app(state, app).await?;
        // `MapContext` holds a `&dyn Catalog` (not `Send`), so it is built only at the mapping call.
        let context = Context {
            catalog,
            now,
            posted: &posted,
        };
        let has_duration = input
            .normal_duration
            .as_deref()
            .is_some_and(|duration| !duration.is_empty());
        if product_type == Some("subscription")
            || (product_type.is_none() && (base_plan.is_some() || has_duration))
        {
            return verify_subscription(&reader, token, context).await;
        }
        if product_type.is_some() {
            let Some(product_id) = product_id.as_deref() else {
                return Err(Failure::Sdk(SdkError::InvalidReceipt(
                    "product_ids is required for Google Play one-time purchases.".to_owned(),
                )));
            };
            return verify_product(&reader, product_id, token, context).await;
        }
        // Unknown product: a subscription token first, then a one-time product.
        match verify_subscription(&reader, token, context).await {
            Err(Failure::Google(error)) if error.kind == GoogleErrorKind::InvalidToken => {
                match product_id.as_deref() {
                    Some(product_id) => verify_product(&reader, product_id, token, context).await,
                    None => Err(Failure::Google(error)),
                }
            }
            other => other,
        }
    };
    verify.await.map_err(to_rc_error)
}

/// What the mappers need, kept `Send` across the Play calls.
#[derive(Clone, Copy)]
struct Context<'a> {
    catalog: &'a Catalog,
    now: DateTime<Utc>,
    posted: &'a Posted,
}

impl<'a> Context<'a> {
    fn map(self) -> MapContext<'a> {
        MapContext {
            catalog: self.catalog,
            now: self.now,
            posted: Some(self.posted),
        }
    }
}

/// `verifySubscription`.
async fn verify_subscription(
    reader: &PlayReader,
    token: &str,
    context: Context<'_>,
) -> Result<PlayVerified, Failure> {
    let subscription = reader
        .api()
        .get_subscription_v2(reader.auth(), token)
        .await?;
    match subscription.subscription_state.as_deref() {
        Some(S_PENDING) => {
            return Err(Failure::Sdk(SdkError::StoreProblem(
                "The Google Play purchase is still pending payment. Try again later.".to_owned(),
            )));
        }
        Some(S_PENDING_CANCELED) => {
            return Err(Failure::Sdk(SdkError::InvalidReceipt(
                "The pending Google Play purchase was cancelled.".to_owned(),
            )));
        }
        _ => {}
    }
    let mut verified = map_subscription(&subscription, token, context.map()).map_err(|error| {
        Failure::Sdk(SdkError::StoreProblem(format!(
            "There was a problem with Google Play: {error}"
        )))
    })?;
    // An upgrade or downgrade posted by the device ends the replaced chain now (PRODUCT_CHANGE), not
    // only when the notification comes.
    let mut replaced_order_ids = Vec::new();
    if let Some(old_token) = verified.replaces_store_key.clone() {
        let (expiry, order_ids) = replaced_info(reader, &old_token).await?;
        verified.replaced_expires_date = expiry;
        replaced_order_ids = order_ids;
    }
    acknowledge_subscription_if_needed(reader, token, &subscription).await;
    let extras = PlayExtras {
        store_key: verified.store_key.clone(),
        auto_resume_date: verified.auto_resume_date,
        cancel_survey_reason: verified.cancel_survey_reason.clone(),
    };
    let mut purchase = to_apple_subscription(&verified);
    // `replacedOrderIds`: a chain imported under the replaced token's order ids is adopted.
    purchase.replaced_order_ids = replaced_order_ids;
    Ok(PlayVerified {
        purchases: vec![VerifiedPurchase::Subscription(purchase)],
        extras: vec![extras],
    })
}

/// `acknowledgeSubscriptionIfNeeded`: failures are logged, not fatal.
async fn acknowledge_subscription_if_needed(
    reader: &PlayReader,
    token: &str,
    subscription: &SubscriptionPurchaseV2,
) {
    if subscription.acknowledgement_state.as_deref() != Some(ACKNOWLEDGEMENT_STATE_PENDING) {
        return;
    }
    if matches!(
        subscription.subscription_state.as_deref(),
        Some(S_PENDING | S_PENDING_CANCELED | S_EXPIRED)
    ) {
        return;
    }
    let Some(subscription_id) = line_item_of(subscription)
        .and_then(|item| item.product_id.as_deref())
        .filter(|product_id| !product_id.is_empty())
    else {
        return;
    };
    if let Err(error) = reader
        .api()
        .acknowledge_subscription(reader.auth(), subscription_id, token)
        .await
    {
        eprintln!("Google Play acknowledge failed: {error}");
    }
}

/// `verifyProduct`, with `acknowledgeProductIfNeeded`.
async fn verify_product(
    reader: &PlayReader,
    product_id: &str,
    token: &str,
    context: Context<'_>,
) -> Result<PlayVerified, Failure> {
    let purchase = reader
        .api()
        .get_product(reader.auth(), product_id, token)
        .await?;
    if purchase.purchase_state == Some(PURCHASE_STATE_PENDING) {
        return Err(Failure::Sdk(SdkError::StoreProblem(
            "The Google Play purchase is still pending payment. Try again later.".to_owned(),
        )));
    }
    let verified = map_product(&purchase, product_id, token, context.map());
    // Non-consumables are acknowledged here; the device consumes consumables (which acknowledges).
    if !verified.is_consumable
        && purchase.acknowledgement_state == Some(0)
        && purchase.purchase_state == Some(0)
        && let Err(error) = reader
            .api()
            .acknowledge_product(reader.auth(), product_id, token)
            .await
    {
        eprintln!("Google Play acknowledge failed: {error}");
    }
    Ok(PlayVerified {
        purchases: vec![VerifiedPurchase::NonSubscription(to_apple_one_time(
            &verified,
        ))],
        extras: Vec::new(),
    })
}

/// The auto-resume date and cancel survey answer of each verified subscription, written once the
/// row exists (the generic purchase pipeline carries neither).
pub(crate) async fn write_extras(
    client: &fr_db::Client,
    project_id: &str,
    extras: &[PlayExtras],
) -> Result<(), SdkError> {
    for extra in extras {
        fr_db::purchases::set_subscription_auto_resume_date(
            client,
            project_id,
            STORE,
            &extra.store_key,
            extra.auto_resume_date,
        )
        .await?;
        let reason = match &extra.cancel_survey_reason {
            Reported::Unstated => continue,
            Reported::Absent => None,
            Reported::Present(reason) => Some(reason.as_str()),
        };
        fr_db::purchases::set_subscription_cancel_survey_reason(
            client,
            project_id,
            STORE,
            &extra.store_key,
            reason,
        )
        .await?;
    }
    Ok(())
}
