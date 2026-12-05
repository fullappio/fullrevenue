//! `POST /v1/receipts` for a Stripe app: the developer's backend posts a subscription id (`sub_…`)
//! or a Checkout Session id (`cs_…`), read from Stripe's API with the app's restricted key.
//!
//! Source of truth: `apps/server/src/stores/stripe/index.ts` (`createStripeStore().verify`,
//! `purchasesForToken`, `stripeReceiptError`) and `stores/stripe/api.ts` (`toRCError`, the missing
//! key answer of `StripeClient.request`).
//!
//! - A subscription is mapped with the chain's stored period (`storedPeriod`), so an unpaid renewal
//!   does not replace the paid one; a Checkout Session gives its subscription (subscription mode) or
//!   its one-time items keyed by the PaymentIntent (payment mode).
//! - What can never succeed (an unknown id, another token kind, an expired session, a subscription
//!   whose first payment expired) is 400 `7103`; what may succeed later (a session not completed, a
//!   first invoice not paid yet, Stripe down or rate limited) is 503 `7101`; a key Stripe refuses is
//!   500 `7101` and marks the app's credentials failing; an app without a key is 500 `7101`.
//! - The re-post merge with what notifications recorded (`mergeStoredState`) happens in
//!   `crate::receipts` for every merged store.

use chrono::{DateTime, Utc};
use fr_stores::VerifiedPurchase;
use fr_stores::stripe::{
    Expandable, MapError, RcAnswer, RegisterOn, StoredPeriod, StripeApiError, TokenContext,
    TokenKind, purchases_for_token, token_kind,
};

use crate::AppState;
use crate::error::SdkError;
use crate::receipts::{Catalog, ReceiptInput};
use crate::stripe_client::{StripeFailure, StripeReader};

const STORE: &str = "stripe";

/// An `RCError` as the SDK error with the same status and code.
fn from_answer(answer: RcAnswer) -> SdkError {
    match answer.status {
        400 => SdkError::InvalidReceipt(answer.message),
        500 => SdkError::StoreCredentials(answer.message),
        _ => SdkError::StoreProblem(answer.message),
    }
}

/// `toRCError` for a failed read.
fn read_error(failure: StripeFailure) -> SdkError {
    match failure {
        StripeFailure::Api(error) => from_answer(error.rc_answer()),
        // `StripeClient.request` without a key: 500 `7101`, not a credentials failure.
        StripeFailure::NoKey(message) => SdkError::StoreCredentials(message),
        // `assertStoreSecretsOpened`.
        StripeFailure::Sealed => SdkError::StoreCredentials(
            "The app's store credentials are sealed and were not opened for this request."
                .to_owned(),
        ),
    }
}

/// `stripeReceiptError` for a mapping failure.
fn map_error(error: MapError) -> SdkError {
    from_answer(error.rc_answer())
}

/// `stripeStore.verify`.
pub(crate) async fn verify_stripe(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let token = input.fetch_token.as_deref().map(str::trim).unwrap_or("");
    if token.is_empty() {
        return Err(SdkError::InvalidReceipt(
            "fetch_token (a Stripe subscription or Checkout Session id) is required.".to_owned(),
        ));
    }
    let kind = token_kind(token).map_err(map_error)?;
    let Some(gateway) = state.stripe_gateway() else {
        return Err(read_error(StripeFailure::Api(StripeApiError::transient(
            "Stripe could not be reached",
        ))));
    };
    let reader = StripeReader::for_app(app, gateway).map_err(read_error)?;
    let catalog = Catalog::load(client, &app.id).await?;

    let (subscription, session) = match kind {
        TokenKind::Subscription => (
            Some(reader.subscription(token).await.map_err(read_error)?),
            None,
        ),
        TokenKind::CheckoutSession => {
            let session = reader.checkout_session(token).await.map_err(read_error)?;
            // An expired or open session fails before its subscription is read.
            let settled = !matches!(session.status.as_deref(), Some("expired" | "open"));
            let subscription_id = session
                .subscription
                .as_ref()
                .map(Expandable::id)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let subscription = match subscription_id {
                Some(id) if settled && session.mode == "subscription" => {
                    Some(reader.subscription(&id).await.map_err(read_error)?)
                }
                _ => None,
            };
            (subscription, Some(session))
        }
    };
    let stored = match &subscription {
        Some(subscription) => fr_db::purchases::subscription_by_store_key(
            client,
            &app.project_id,
            STORE,
            &subscription.id,
        )
        .await?
        .map(|row| StoredPeriod {
            store_transaction_id: row.store_transaction_id.clone(),
            purchase_date: row.purchase_date,
            price: crate::paddle_notifications::row_price(
                row.price_amount,
                row.price_currency.as_deref(),
            ),
        }),
        None => None,
    };
    let verified = purchases_for_token(
        kind,
        subscription.as_ref(),
        session.as_ref(),
        TokenContext {
            catalog: &catalog,
            register_on: RegisterOn::of(&app.credentials),
            now,
            stored: stored.as_ref(),
        },
    )
    .map_err(map_error)?;
    Ok(verified
        .purchases
        .iter()
        .map(crate::stripe_notifications::to_store_purchase)
        .collect())
}
