//! `POST /v1/receipts` for a Samsung Galaxy Store app: the Android SDK built with
//! `purchases-store-galaxy` posts Samsung's purchase id as `fetch_token`.
//!
//! Source of truth: `apps/server/src/stores/galaxy/index.ts` (`createGalaxyStore().verify`,
//! `purchaseForId`) and `stores/galaxy/api.ts` (`toRCError`, the missing service account answer of
//! `GalaxyClient.accessToken`).
//!
//! - The receipt API (no credentials) proves the purchase; a receipt for another package is 400.
//! - A subscription receipt also reads the subscription's state with the app's service account; an
//!   item needs no service account.
//! - Samsung's errors answer like `toRCError`: unknown or invalid is 400 `7103` (`Galaxy Store: …`),
//!   a refused service account is 500 `7101` (`Galaxy credentials problem: …`, and the app is marked
//!   failing), Samsung down is 503 `7101`; an app without a service account is 500 `7101`.

use chrono::{DateTime, Utc};
use fr_stores::VerifiedPurchase;
use fr_stores::galaxy::api::{GalaxyApiError, GalaxyErrorKind};
use fr_stores::galaxy::map::{MapContext, Posted, is_subscription_receipt, map_purchase};

use crate::AppState;
use crate::error::SdkError;
use crate::receipts::{Catalog, ReceiptInput};

/// `toRCError`.
fn to_rc_error(error: GalaxyApiError) -> SdkError {
    match error.kind {
        GalaxyErrorKind::Invalid | GalaxyErrorKind::NotFound => {
            SdkError::InvalidReceipt(format!("Galaxy Store: {}", error.message))
        }
        GalaxyErrorKind::Credentials => {
            SdkError::StoreCredentials(format!("Galaxy credentials problem: {}", error.message))
        }
        GalaxyErrorKind::Transient => SdkError::StoreProblem(format!(
            "Samsung is temporarily unavailable: {}. Try again later.",
            error.message
        )),
    }
}

/// `galaxyStore.verify`.
pub(crate) async fn verify_galaxy(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    catalog: &Catalog,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let purchase_id = input.fetch_token.as_deref().map(str::trim).unwrap_or("");
    if purchase_id.is_empty() {
        return Err(SdkError::InvalidReceipt(
            "fetch_token (the Samsung purchase id) is required.".to_owned(),
        ));
    }
    let Some(api) = crate::state::galaxy_client::client(state) else {
        return Err(to_rc_error(GalaxyApiError::new(
            GalaxyErrorKind::Transient,
            "no Samsung transport is configured",
            0,
            None,
        )));
    };
    let receipt = api.receipt(purchase_id).await.map_err(to_rc_error)?;
    if let (Some(package), Some(bundle)) = (
        receipt
            .package_name
            .as_deref()
            .filter(|value| !value.is_empty()),
        app.bundle_id.as_deref().filter(|value| !value.is_empty()),
    ) && package != bundle
    {
        return Err(to_rc_error(GalaxyApiError::new(
            GalaxyErrorKind::Invalid,
            format!("This purchase belongs to {package}, not to this app's package {bundle}."),
            0,
            None,
        )));
    }
    let subscription = if is_subscription_receipt(&receipt, catalog) {
        // `GalaxyClient.accessToken` without a service account: a plain 500 `7101`, which does not
        // mark the credentials failing.
        let credentials =
            fr_stores::galaxy::api::credentials_of(&app.credentials, app.bundle_id.as_deref())
                .map_err(|error| SdkError::StoreCredentials(error.message))?;
        Some(
            api.subscription(&credentials, purchase_id, now)
                .await
                .map_err(to_rc_error)?,
        )
    } else {
        None
    };
    let context = MapContext {
        catalog,
        now,
        purchase_id: purchase_id.to_owned(),
        posted: Some(Posted {
            price: input.price,
            currency: input.currency.clone(),
        }),
    };
    let purchase = map_purchase(&receipt, subscription.as_ref(), &context).map_err(to_rc_error)?;
    Ok(vec![purchase])
}
