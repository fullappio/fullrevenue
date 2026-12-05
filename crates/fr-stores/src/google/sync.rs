//! The decisions `syncSubscription`, `syncOneTime` and `applyVoided` take from a Play payload.
//!
//! Ported from `apps/server/src/stores/google/sync.ts`, with the database removed. The adapter reads
//! what it stores (a subscription or one-time row shaped as the verified purchase) and passes it in;
//! these functions decide whether to ignore the message, what purchase to apply, and the follow-up
//! reads and writes the adapter must do. Event types (`INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION`,
//! `BILLING_ISSUE`, `PRODUCT_CHANGE`, `SUBSCRIPTION_PAUSED`, `EXPIRATION`, …) are derived from the old
//! and new state by `fr-core`'s `apply`; the sync only decides that state and the purchase kind.
//!
//! Two adapter duties cannot be pure and are named in the plans: reading the replaced token
//! (`replacedInfo`) and fetching a scheduled pause's resume time from the v1 subscription.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::google::api::{ProductPurchase, SubscriptionPurchaseV2};
use crate::google::map::{
    Catalog, MapContext, MapError, PURCHASE_STATE_PENDING, S_ACTIVE, S_EXPIRED, S_GRACE, S_PENDING,
    S_PENDING_CANCELED, VerifiedOneTime, VerifiedSubscription, line_item_of, map_product,
    map_subscription, needs_acknowledgement, needs_product_acknowledgement,
};
use crate::google::notifications::VoidedPurchaseNotification;

/// The status a notification handler reports (`SyncResult.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// The purchase was applied.
    Processed,
    /// Google proved a purchase no customer owns, and tracking new purchases is off.
    UnknownPurchase,
    /// The message needs no change (pending payment, a partial refund, a replacement's old chain).
    Ignored,
}

impl SyncStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::UnknownPurchase => "unknown_purchase",
            Self::Ignored => "ignored",
        }
    }
}

/// `SyncResult`: the status and, when the payload said, whether the purchase is a sandbox one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SyncResult {
    pub status: SyncStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
}

impl SyncResult {
    pub fn new(status: SyncStatus, sandbox: Option<bool>) -> Self {
        Self { status, sandbox }
    }

    pub fn processed(sandbox: bool) -> Self {
        Self::new(SyncStatus::Processed, Some(sandbox))
    }

    pub fn unknown_purchase(sandbox: bool) -> Self {
        Self::new(SyncStatus::UnknownPurchase, Some(sandbox))
    }

    pub fn ignored(sandbox: bool) -> Self {
        Self::new(SyncStatus::Ignored, Some(sandbox))
    }
}

/// Why a sync cannot decide.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SyncError {
    /// The payload cannot be mapped (no line items).
    #[error(transparent)]
    Map(#[from] MapError),
    /// A refund was asked for a token that is neither fetched nor stored.
    #[error("the purchase token is unknown and nothing is stored to refund")]
    UnknownToken,
}

/// What the subscription sync needs from outside the payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionSyncOptions {
    /// `app.credentials.track_new_purchases`: give an unknown purchase a new anonymous customer.
    pub create_if_unknown: bool,
    /// The app user id of the customer that already holds the linked token, when the adapter found it.
    pub linked_customer_hint: Option<String>,
    /// Set by a voided-purchase refund: the notification's event time (already capped at `now`).
    pub refund_at: Option<DateTime<Utc>>,
    /// The order the voided purchase names; only the current period is refunded.
    pub voided_order_id: Option<String>,
    /// `SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED`: read the v1 subscription for the scheduled pause, which
    /// v2 does not report.
    pub pause_schedule_for: Option<String>,
}

/// A chain imported by order id (no token yet) takes this token: its order ids, or those of the token
/// it replaced, match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptChain {
    pub store_key: String,
    pub chain_transaction_ids: Vec<String>,
    pub replaces_store_key: Option<String>,
}

/// What to do with a subscription state that is applied (status aside).
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionPlan {
    /// The state to apply.
    pub purchase: VerifiedSubscription,
    /// A new order on a token whose stored access had ended: Google renewing it (recovery from account
    /// hold, resume from a pause). The adapter moves the stored end to `now` first so the event stays
    /// a RENEWAL.
    pub renewal_of_ended_chain: bool,
    /// Whether an unknown purchase becomes a new anonymous customer.
    pub create_if_unknown: bool,
    /// The subscription id to read from v1 for a scheduled pause's resume time.
    pub pause_schedule_for: Option<String>,
    /// The token this purchase replaced, when Google says it did. The adapter reads its end and finds
    /// the customer through the stored row; when no stored row matches, it clears
    /// `purchase.replaces_store_key`, like the TypeScript.
    pub linked_store_key: Option<String>,
    /// A new order on an existing row: the adapter clears `expired_event_at` so EXPIRATION fires again
    /// at the new period's end.
    pub clear_expired_event_at: bool,
    /// The purchase is unacknowledged and Google should be asked to acknowledge it.
    pub acknowledge: bool,
}

/// What the sync decided.
#[derive(Debug, Clone, PartialEq)]
pub enum SubscriptionDisposition {
    Ignored,
    /// A replacement (upgrade/downgrade) cancellation of a chain this server already stores: the new
    /// token's sync ends it, not this notification.
    ReplacementEnded,
    Apply(Box<SubscriptionPlan>),
}

/// The subscription decision plus the follow-ups that apply to every disposition.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionSync {
    pub result: SyncResult,
    /// No stored row yet: the adapter may adopt a chain imported by order id. When adoption finds
    /// one, it applies and reports `Processed` even if `result.status` was `UnknownPurchase`.
    pub adopt: Option<AdoptChain>,
    pub disposition: SubscriptionDisposition,
}

/// Reconciles a Play subscription snapshot with what is stored.
///
/// The stored row is the verified shape the adapter built from it (`rowToVerified`): the period's
/// start, type and price, when a billing issue or cancellation was first seen, a refund, the
/// pre-grace expiry and a scheduled pause survive a re-read, so the same state produces no new event.
/// `payload` is `None` when Google no longer knows the token (a voided purchase can outlive it by 60
/// days): only a refund from the stored chain can answer that.
pub fn sync_subscription(
    payload: Option<&SubscriptionPurchaseV2>,
    token: &str,
    stored: Option<&VerifiedSubscription>,
    options: &SubscriptionSyncOptions,
    catalog: &dyn Catalog,
    now: DateTime<Utc>,
) -> Result<SubscriptionSync, SyncError> {
    let Some(subscription) = payload else {
        let Some(stored) = stored else {
            return Err(SyncError::UnknownToken);
        };
        if options.refund_at.is_none() {
            return Err(SyncError::UnknownToken);
        }
        let mut purchase = stored.clone();
        let stored_refunded_at = purchase.refunded_at;
        apply_refund(
            &mut purchase,
            stored_refunded_at,
            options.refund_at,
            options.voided_order_id.as_deref(),
        );
        return Ok(SubscriptionSync {
            result: SyncResult::processed(purchase.is_sandbox),
            adopt: None,
            disposition: SubscriptionDisposition::Apply(Box::new(SubscriptionPlan {
                purchase,
                renewal_of_ended_chain: false,
                create_if_unknown: false,
                pause_schedule_for: None,
                linked_store_key: None,
                clear_expired_event_at: false,
                acknowledge: false,
            })),
        });
    };
    let state = subscription.subscription_state.as_deref();
    let adopt = stored.is_none().then(|| AdoptChain {
        store_key: token.to_owned(),
        chain_transaction_ids: chain_order_ids(subscription),
        replaces_store_key: subscription.linked_purchase_token.clone(),
    });
    if state == Some(S_PENDING) || state == Some(S_PENDING_CANCELED) {
        return Ok(SubscriptionSync {
            result: SyncResult::ignored(subscription.test_purchase.is_some()),
            adopt,
            disposition: SubscriptionDisposition::Ignored,
        });
    }
    let replacement = subscription
        .canceled_state_context
        .as_ref()
        .is_some_and(|cancel| cancel.replacement_cancellation.is_some());
    if replacement
        && options.refund_at.is_none()
        && let Some(stored) = stored
    {
        return Ok(SubscriptionSync {
            result: SyncResult::processed(stored.is_sandbox),
            adopt,
            disposition: SubscriptionDisposition::ReplacementEnded,
        });
    }

    let mut purchase = map_subscription(
        subscription,
        token,
        MapContext {
            catalog,
            now,
            posted: None,
        },
    )?;
    if let Some(stored) = stored {
        purchase = merge_with_stored(&purchase, stored, state, now);
    }
    let pause_schedule_for = (state == Some(S_ACTIVE))
        .then(|| options.pause_schedule_for.clone())
        .flatten()
        .filter(|subscription_id| !subscription_id.is_empty());
    let stored_refunded_at = purchase.refunded_at;
    apply_refund(
        &mut purchase,
        stored_refunded_at,
        options.refund_at,
        options.voided_order_id.as_deref(),
    );

    let new_order = stored
        .is_some_and(|row| row.store_transaction_id != purchase.store_transaction_id)
        && purchase.expires_date.is_some_and(|expires| expires > now);
    let renewal_of_ended_chain = new_order
        && stored
            .and_then(|row| row.expires_date)
            .is_some_and(|end| end < now);
    let status = if stored.is_some()
        || options.create_if_unknown
        || options.linked_customer_hint.is_some()
    {
        SyncStatus::Processed
    } else {
        SyncStatus::UnknownPurchase
    };
    let result = SyncResult::new(status, Some(purchase.is_sandbox));
    let linked_store_key = subscription.linked_purchase_token.clone();
    let acknowledge = needs_acknowledgement(subscription);
    Ok(SubscriptionSync {
        result,
        adopt,
        disposition: SubscriptionDisposition::Apply(Box::new(SubscriptionPlan {
            purchase,
            renewal_of_ended_chain,
            create_if_unknown: options.create_if_unknown,
            pause_schedule_for,
            linked_store_key,
            clear_expired_event_at: new_order,
            acknowledge,
        })),
    })
}

fn chain_order_ids(subscription: &SubscriptionPurchaseV2) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(order_id) = subscription
        .latest_order_id
        .as_ref()
        .filter(|order_id| !order_id.is_empty())
    {
        ids.push(order_id.clone());
    }
    if let Some(order_id) = line_item_of(subscription)
        .and_then(|item| item.latest_successful_order_id.as_ref())
        .filter(|order_id| !order_id.is_empty())
    {
        ids.push(order_id.clone());
    }
    ids
}

fn apply_refund(
    purchase: &mut VerifiedSubscription,
    stored_refunded_at: Option<DateTime<Utc>>,
    refund_at: Option<DateTime<Utc>>,
    voided_order_id: Option<&str>,
) {
    let Some(refund_at) = refund_at else {
        return;
    };
    let is_current_order = voided_order_id
        .is_none_or(|order_id| order_id.is_empty() || order_id == purchase.store_transaction_id);
    if !is_current_order {
        return;
    }
    let refunded_at = stored_refunded_at.unwrap_or(refund_at);
    purchase.refunded_at = Some(refunded_at);
    if let Some(expires) = purchase.expires_date {
        purchase.expires_date = Some(expires.min(refunded_at));
    }
}

/// Keeps what Google's snapshot cannot repeat from the stored chain, so that re-reading the same state
/// produces no new events: the period's start, type and price, when a billing issue or cancellation was
/// first seen, a refund, the pre-grace expiry and a scheduled pause.
pub fn merge_with_stored(
    next: &VerifiedSubscription,
    row: &VerifiedSubscription,
    state: Option<&str>,
    now: DateTime<Utc>,
) -> VerifiedSubscription {
    let mut out = next.clone();
    let same_order = row.store_transaction_id == next.store_transaction_id;
    let stored_price = row.price.clone();
    if same_order {
        out.purchase_date = row.purchase_date;
        out.period_type = row.period_type;
        if stored_price.is_some() {
            out.price = stored_price.clone();
        }
        if row.refunded_at.is_some() {
            out.refunded_at = row.refunded_at;
        }
        // The paid period ended when grace began; keep that as the expiry and report the grace end
        // separately.
        if state == Some(S_GRACE)
            && let (Some(row_expires), Some(next_expires)) = (row.expires_date, next.expires_date)
            && row_expires < next_expires
        {
            out.expires_date = Some(row_expires);
        }
        if out.auto_resume_date.is_none()
            && let Some(auto_resume) = row.auto_resume_date
            && auto_resume > now
            && state == Some(S_ACTIVE)
        {
            out.auto_resume_date = Some(auto_resume);
        }
    } else if next.price.is_none()
        && let Some(stored) = &stored_price
        && stored.amount > 0.0
        && next.period_type != fr_core::PeriodType::Trial
    {
        // Renewals are assumed to cost what the last period cost.
        out.price = Some(stored.clone());
    }
    if row.billing_issues_detected_at.is_some()
        && (out.billing_issues_detected_at.is_some() || state == Some(S_EXPIRED))
    {
        out.billing_issues_detected_at = row.billing_issues_detected_at;
    }
    if row.unsubscribe_detected_at.is_some()
        && (out.unsubscribe_detected_at.is_some() || state == Some(S_EXPIRED))
    {
        out.unsubscribe_detected_at = row.unsubscribe_detected_at;
    }
    out
}

/// What the one-time sync needs from outside the payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OneTimeSyncOptions {
    /// `app.credentials.track_new_purchases`.
    pub create_if_unknown: bool,
}

/// What to do with a one-time purchase that is applied.
#[derive(Debug, Clone, PartialEq)]
pub struct OneTimePlan {
    pub purchase: VerifiedOneTime,
    pub acknowledge: bool,
    pub create_if_unknown: bool,
}

/// What the one-time sync decided.
#[derive(Debug, Clone, PartialEq)]
pub enum OneTimeDisposition {
    Ignored,
    Apply(Box<OneTimePlan>),
}

/// The one-time decision.
#[derive(Debug, Clone, PartialEq)]
pub struct OneTimeSync {
    pub result: SyncResult,
    pub disposition: OneTimeDisposition,
}

/// `oneTimeProductNotification` `PURCHASED`: a one-time purchase, pending payment ignored.
pub fn sync_one_time(
    purchase: &ProductPurchase,
    sku: &str,
    token: &str,
    stored: Option<&VerifiedOneTime>,
    options: OneTimeSyncOptions,
    catalog: &dyn Catalog,
    now: DateTime<Utc>,
) -> OneTimeSync {
    if purchase.purchase_state == Some(PURCHASE_STATE_PENDING) {
        return OneTimeSync {
            result: SyncResult::ignored(purchase.purchase_type == Some(0)),
            disposition: OneTimeDisposition::Ignored,
        };
    }
    let mut verified = map_product(
        purchase,
        sku,
        token,
        MapContext {
            catalog,
            now,
            posted: None,
        },
    );
    if let Some(row) = stored {
        verified.price = row.price.clone().or(verified.price);
        verified.refunded_at = row.refunded_at.or(verified.refunded_at);
        verified.purchase_date = row.purchase_date;
    }
    let status = if stored.is_some() || options.create_if_unknown {
        SyncStatus::Processed
    } else {
        SyncStatus::UnknownPurchase
    };
    let result = SyncResult::new(status, Some(verified.is_sandbox));
    let acknowledge = needs_product_acknowledgement(purchase, verified.is_consumable);
    OneTimeSync {
        result,
        disposition: OneTimeDisposition::Apply(Box::new(OneTimePlan {
            purchase: verified,
            acknowledge,
            create_if_unknown: options.create_if_unknown,
        })),
    }
}

/// The stored one-time purchase with the refund recorded (the first refund time is kept).
pub fn refund_one_time(stored: &VerifiedOneTime, refund_at: DateTime<Utc>) -> VerifiedOneTime {
    let mut out = stored.clone();
    out.refunded_at = Some(stored.refunded_at.unwrap_or(refund_at));
    out
}

/// What a `voidedPurchaseNotification` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoidedSync {
    /// No token, or a partial (quantity) refund of a one-time purchase: nothing changes.
    Ignored,
    /// Re-read the subscription and refund its current period.
    RefundSubscription {
        token: String,
        refund_at: DateTime<Utc>,
        voided_order_id: Option<String>,
    },
    /// Look the one-time purchase up by these ids (order id, then token) and refund it.
    RefundOneTime {
        ids: Vec<String>,
        refund_at: DateTime<Utc>,
    },
}

/// `voidedPurchaseNotification`: a refund, chargeback or revocation. `productType` 1 is a subscription,
/// 2 a one-time purchase; `refundType` 2 is a partial (quantity) refund, which leaves the purchase in
/// place.
pub fn voided_sync(
    notification: &VoidedPurchaseNotification,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> VoidedSync {
    let Some(token) = notification
        .purchase_token
        .clone()
        .filter(|token| !token.is_empty())
    else {
        return VoidedSync::Ignored;
    };
    let refund_at = event_time.min(now);
    if notification.product_type == Some(1) {
        return VoidedSync::RefundSubscription {
            token,
            refund_at,
            voided_order_id: notification.order_id.clone(),
        };
    }
    if notification.refund_type == Some(2) {
        return VoidedSync::Ignored;
    }
    let mut ids = Vec::new();
    if let Some(order_id) = notification
        .order_id
        .as_ref()
        .filter(|order_id| !order_id.is_empty())
    {
        ids.push(order_id.clone());
    }
    ids.push(token);
    VoidedSync::RefundOneTime { ids, refund_at }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::map::{
        MapContext, S_PAUSED, VerifiedOneTime, VerifiedSubscription, map_product,
    };
    use crate::google::notifications::VoidedPurchaseNotification;
    use crate::google::test_support::{
        at, catalog, from_value, product, product_value, subscription, subscription_value, t0, utc,
    };
    use chrono::{DateTime, Duration};
    use serde_json::json;

    fn subscribe(
        payload: &SubscriptionPurchaseV2,
        stored: Option<&VerifiedSubscription>,
        options: &SubscriptionSyncOptions,
        now: DateTime<Utc>,
    ) -> SubscriptionSync {
        sync_subscription(Some(payload), "tok_pro_1", stored, options, &catalog(), now)
            .expect("syncs")
    }

    fn plan(decision: &SubscriptionSync) -> &SubscriptionPlan {
        match &decision.disposition {
            SubscriptionDisposition::Apply(plan) => plan,
            other => panic!("expected an apply decision, got {other:?}"),
        }
    }

    fn one_time(
        purchase: &crate::google::api::ProductPurchase,
        stored: Option<&VerifiedOneTime>,
        create_if_unknown: bool,
        now: DateTime<Utc>,
    ) -> OneTimeSync {
        sync_one_time(
            purchase,
            "coins_100",
            "tok_coins",
            stored,
            OneTimeSyncOptions { create_if_unknown },
            &catalog(),
            now,
        )
    }

    fn one_time_plan(decision: &OneTimeSync) -> &OneTimePlan {
        match &decision.disposition {
            OneTimeDisposition::Apply(plan) => plan,
            OneTimeDisposition::Ignored => panic!("expected an apply decision"),
        }
    }

    fn mapped_product(now: DateTime<Utc>) -> VerifiedOneTime {
        map_product(
            &product(product_value(Some("GPA.C1"), t0())),
            "coins_100",
            "tok_coins",
            MapContext {
                catalog: &catalog(),
                now,
                posted: None,
            },
        )
    }

    #[test]
    fn pending_purchases_are_ignored() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PENDING);
        value["testPurchase"] = json!({});
        let decision = subscribe(
            &from_value(value),
            None,
            &SubscriptionSyncOptions::default(),
            t0(),
        );
        assert_eq!(decision.result, SyncResult::ignored(true));
        assert_eq!(decision.disposition, SubscriptionDisposition::Ignored);
        // Adoption is still offered, like the TypeScript, which adopts before checking the state.
        assert!(decision.adopt.is_some());

        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PENDING_CANCELED);
        let decision = subscribe(
            &from_value(value),
            None,
            &SubscriptionSyncOptions::default(),
            t0(),
        );
        assert_eq!(decision.result, SyncResult::ignored(false));
    }

    #[test]
    fn a_replacement_cancellation_of_a_stored_chain_ends_quietly() {
        let stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), at(10));
        let mut value = subscription_value("GPA.1", t0(), at(10));
        value["subscriptionState"] = json!(S_EXPIRED);
        value["canceledStateContext"] = json!({"replacementCancellation": {}});
        let decision = subscribe(
            &from_value(value),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(10),
        );
        assert_eq!(decision.result, SyncResult::processed(false));
        assert_eq!(
            decision.disposition,
            SubscriptionDisposition::ReplacementEnded
        );
        assert_eq!(decision.adopt, None);
    }

    #[test]
    fn a_new_order_on_an_ended_chain_is_a_renewal() {
        let stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), t0());
        let payload = subscription("GPA.1..0", t0(), at(61));
        let now = at(30) + Duration::minutes(5);
        let decision = subscribe(
            &payload,
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            now,
        );
        assert_eq!(decision.result, SyncResult::processed(false));
        assert_eq!(decision.adopt, None);
        let plan = plan(&decision);
        assert!(plan.renewal_of_ended_chain);
        assert!(plan.clear_expired_event_at);
        assert!(plan.acknowledge);
        assert_eq!(plan.purchase.purchase_date, at(30));
        assert_eq!(plan.purchase.original_purchase_date, t0());
        assert_eq!(plan.purchase.expires_date, Some(at(61)));
        assert_eq!(plan.purchase.store_transaction_id, "GPA.1..0");
        assert_eq!(
            plan.purchase.original_transaction_id.as_deref(),
            Some("GPA.1")
        );
        assert_eq!(plan.linked_store_key, None);
    }

    #[test]
    fn reading_the_same_state_again_changes_nothing() {
        let payload = subscription("GPA.1", t0(), at(30));
        let mut stored = crate::google::test_support::mapped(&payload, t0());
        stored.purchase_date = at(-1);
        stored.price = Some(fr_core::Price {
            amount: 7.5,
            currency: "USD".to_owned(),
            tax: None,
        });
        let decision = subscribe(
            &payload,
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(5),
        );
        let plan = plan(&decision);
        assert!(!plan.renewal_of_ended_chain);
        assert!(!plan.clear_expired_event_at);
        // The stored period's start and price win over a re-read of the same order.
        assert_eq!(plan.purchase.purchase_date, at(-1));
        assert_eq!(
            plan.purchase.price.as_ref().map(|price| price.amount),
            Some(7.5)
        );
    }

    #[test]
    fn a_new_order_without_a_mapped_price_keeps_the_stored_price() {
        let stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), t0());
        let mut value = subscription_value("GPA.1..0", t0(), at(61));
        value["lineItems"][0]["autoRenewingPlan"]
            .as_object_mut()
            .expect("plan")
            .remove("recurringPrice");
        let decision = subscribe(
            &from_value(value),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(30) + Duration::minutes(5),
        );
        assert_eq!(
            plan(&decision)
                .purchase
                .price
                .as_ref()
                .map(|price| price.amount),
            Some(9.99)
        );
    }

    #[test]
    fn grace_keeps_the_paid_expiry_and_the_first_billing_issue() {
        let mut stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), t0());
        stored.billing_issues_detected_at = Some(at(-1));
        let mut value = subscription_value("GPA.1", t0(), at(37));
        value["subscriptionState"] = json!(S_GRACE);
        let now = utc(2026, 10, 1, 13);
        let decision = subscribe(
            &from_value(value),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            now,
        );
        let purchase = &plan(&decision).purchase;
        assert_eq!(purchase.expires_date, Some(at(30)));
        assert_eq!(purchase.grace_period_expires_date, Some(at(37)));
        assert_eq!(purchase.billing_issues_detected_at, Some(at(-1)));
        assert_eq!(purchase.unsubscribe_detected_at, Some(now));
    }

    #[test]
    fn an_expiration_keeps_the_stored_cancellation_times() {
        let payload = subscription("GPA.1", t0(), at(30));
        let mut stored = crate::google::test_support::mapped(&payload, t0());
        stored.unsubscribe_detected_at = Some(at(1));
        stored.billing_issues_detected_at = Some(at(2));
        let mut value = subscription_value("GPA.1", t0(), at(2));
        value["subscriptionState"] = json!(S_EXPIRED);
        let decision = subscribe(
            &from_value(value),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(5),
        );
        let purchase = &plan(&decision).purchase;
        assert_eq!(purchase.unsubscribe_detected_at, Some(at(1)));
        assert_eq!(purchase.billing_issues_detected_at, Some(at(2)));
    }

    #[test]
    fn a_restore_clears_a_stored_cancellation() {
        let payload = subscription("GPA.1", t0(), at(30));
        let mut stored = crate::google::test_support::mapped(&payload, t0());
        stored.unsubscribe_detected_at = Some(at(1));
        stored.billing_issues_detected_at = Some(at(2));
        let decision = subscribe(
            &subscription("GPA.1", t0(), at(30)),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(6),
        );
        let purchase = &plan(&decision).purchase;
        assert_eq!(purchase.unsubscribe_detected_at, None);
        assert_eq!(purchase.billing_issues_detected_at, None);
    }

    #[test]
    fn a_refund_of_the_current_order_ends_access() {
        let stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), t0());
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_EXPIRED);
        let options = SubscriptionSyncOptions {
            refund_at: Some(at(3)),
            voided_order_id: Some("GPA.1".to_owned()),
            ..SubscriptionSyncOptions::default()
        };
        let decision = subscribe(&from_value(value.clone()), Some(&stored), &options, at(4));
        let purchase = &plan(&decision).purchase;
        assert_eq!(purchase.refunded_at, Some(at(3)));
        assert_eq!(purchase.expires_date, Some(at(3)));

        // A voided earlier period leaves the current one in place.
        let options = SubscriptionSyncOptions {
            refund_at: Some(at(3)),
            voided_order_id: Some("GPA.0".to_owned()),
            ..SubscriptionSyncOptions::default()
        };
        let decision = subscribe(&from_value(value), Some(&stored), &options, at(4));
        let purchase = &plan(&decision).purchase;
        assert_eq!(purchase.refunded_at, None);
        assert_eq!(purchase.expires_date, Some(at(30)));
    }

    #[test]
    fn a_refund_survives_a_token_google_no_longer_knows() {
        let stored =
            crate::google::test_support::mapped(&subscription("GPA.1", t0(), at(30)), t0());
        let options = SubscriptionSyncOptions {
            refund_at: Some(at(3)),
            ..SubscriptionSyncOptions::default()
        };
        let decision = sync_subscription(
            None,
            "tok_pro_1",
            Some(&stored),
            &options,
            &catalog(),
            at(4),
        )
        .expect("refunds from the stored row");
        assert_eq!(decision.result, SyncResult::processed(false));
        let plan = plan(&decision);
        assert_eq!(plan.purchase.refunded_at, Some(at(3)));
        assert_eq!(plan.purchase.expires_date, Some(at(3)));
        assert!(!plan.acknowledge);

        let error = sync_subscription(
            None,
            "tok_pro_1",
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            &catalog(),
            at(4),
        )
        .expect_err("no refund, no payload");
        assert_eq!(error, SyncError::UnknownToken);
        let error = sync_subscription(None, "tok_missing", None, &options, &catalog(), at(4))
            .expect_err("nothing stored");
        assert_eq!(error, SyncError::UnknownToken);
    }

    #[test]
    fn unknown_purchases_wait_for_tracking_or_a_linked_customer() {
        let payload = subscription("GPA.N", t0(), at(30));
        let decision = subscribe(&payload, None, &SubscriptionSyncOptions::default(), t0());
        assert_eq!(decision.result, SyncResult::unknown_purchase(false));
        let adopt = decision.adopt.as_ref().expect("adoption is offered");
        assert_eq!(adopt.store_key, "tok_pro_1");
        assert_eq!(
            adopt.chain_transaction_ids.first().map(String::as_str),
            Some("GPA.N")
        );
        assert_eq!(adopt.replaces_store_key, None);

        let options = SubscriptionSyncOptions {
            create_if_unknown: true,
            ..SubscriptionSyncOptions::default()
        };
        assert_eq!(
            subscribe(&payload, None, &options, t0()).result.status,
            SyncStatus::Processed
        );

        let options = SubscriptionSyncOptions {
            linked_customer_hint: Some("user_a".to_owned()),
            ..SubscriptionSyncOptions::default()
        };
        assert_eq!(
            subscribe(&payload, None, &options, t0()).result.status,
            SyncStatus::Processed
        );
    }

    #[test]
    fn a_scheduled_pause_reads_v1_only_while_active() {
        let payload = subscription("GPA.1", t0(), at(30));
        let options = SubscriptionSyncOptions {
            pause_schedule_for: Some("pro".to_owned()),
            ..SubscriptionSyncOptions::default()
        };
        assert_eq!(
            plan(&subscribe(&payload, None, &options, t0()))
                .pause_schedule_for
                .as_deref(),
            Some("pro")
        );
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PAUSED);
        assert_eq!(
            plan(&subscribe(&from_value(value), None, &options, t0())).pause_schedule_for,
            None
        );
    }

    #[test]
    fn linked_tokens_are_reported_for_the_adapter() {
        let mut value = subscription_value("GPA.2", t0(), at(30));
        value["linkedPurchaseToken"] = json!("tok_old");
        let decision = subscribe(
            &from_value(value),
            None,
            &SubscriptionSyncOptions::default(),
            t0(),
        );
        let applied = plan(&decision);
        assert_eq!(applied.linked_store_key.as_deref(), Some("tok_old"));
        assert_eq!(
            applied.purchase.replaces_store_key.as_deref(),
            Some("tok_old")
        );
        assert_eq!(
            decision
                .adopt
                .as_ref()
                .and_then(|adopt| adopt.replaces_store_key.as_deref()),
            Some("tok_old")
        );

        let decision = subscribe(
            &subscription("GPA.2", t0(), at(30)),
            None,
            &SubscriptionSyncOptions::default(),
            t0(),
        );
        assert_eq!(plan(&decision).linked_store_key, None);
    }

    #[test]
    fn acknowledgement_follows_the_payload() {
        assert!(
            plan(&subscribe(
                &subscription("GPA.1", t0(), at(30)),
                None,
                &SubscriptionSyncOptions::default(),
                t0()
            ))
            .acknowledge
        );
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["acknowledgementState"] = json!("ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED");
        assert!(
            !plan(&subscribe(
                &from_value(value),
                None,
                &SubscriptionSyncOptions::default(),
                t0()
            ))
            .acknowledge
        );
    }

    #[test]
    fn a_one_time_purchase_is_unknown_until_tracking_is_on() {
        let purchase = product(product_value(Some("GPA.C1"), t0()));
        let decision = one_time(&purchase, None, false, t0());
        assert_eq!(decision.result, SyncResult::unknown_purchase(false));
        let plan = one_time_plan(&decision);
        // `coins_100` is a consumable: the device consumes it, the server never acknowledges it.
        assert!(!plan.acknowledge);
        assert_eq!(plan.purchase.store_transaction_id, "GPA.C1");
        assert!(plan.purchase.is_consumable);

        let decision = one_time(&purchase, None, true, t0());
        assert_eq!(decision.result.status, SyncStatus::Processed);
        assert!(one_time_plan(&decision).create_if_unknown);
    }

    #[test]
    fn a_pending_one_time_purchase_is_ignored() {
        let mut value = product_value(Some("GPA.C1"), t0());
        value["purchaseState"] = json!(2);
        value["purchaseType"] = json!(0);
        let decision = one_time(&product(value), None, true, t0());
        assert_eq!(decision.result, SyncResult::ignored(true));
        assert_eq!(decision.disposition, OneTimeDisposition::Ignored);
    }

    #[test]
    fn a_stored_one_time_purchase_keeps_its_price_dates_and_refund() {
        let mut stored = mapped_product(t0());
        stored.price = Some(fr_core::Price {
            amount: 0.99,
            currency: "EUR".to_owned(),
            tax: None,
        });
        stored.refunded_at = Some(at(2));
        let mut value = product_value(Some("GPA.C1"), at(1));
        value["purchaseState"] = json!(1);
        let decision = one_time(&product(value), Some(&stored), false, at(3));
        assert_eq!(decision.result.status, SyncStatus::Processed);
        let plan = one_time_plan(&decision);
        assert_eq!(plan.purchase.purchase_date, t0());
        assert_eq!(plan.purchase.refunded_at, Some(at(2)));
        assert_eq!(
            plan.purchase
                .price
                .as_ref()
                .map(|price| price.currency.as_str()),
            Some("EUR")
        );
    }

    #[test]
    fn a_consumable_is_not_acknowledged() {
        let purchase = product(product_value(Some("GPA.C1"), t0()));
        assert!(!one_time_plan(&one_time(&purchase, None, true, t0())).acknowledge);
        let purchase = product(product_value(Some("GPA.L1"), t0()));
        let decision = sync_one_time(
            &purchase,
            "lifetime_unlock",
            "tok_life",
            None,
            OneTimeSyncOptions::default(),
            &catalog(),
            t0(),
        );
        assert!(one_time_plan(&decision).acknowledge);
    }

    #[test]
    fn voided_purchases_pick_the_kind_and_ignore_partial_one_time_refunds() {
        let at_3 = at(3);
        let notification = VoidedPurchaseNotification {
            purchase_token: Some("tok_pro_1".to_owned()),
            order_id: Some("GPA.1".to_owned()),
            product_type: Some(1),
            refund_type: Some(2),
        };
        assert_eq!(
            voided_sync(&notification, at_3, at(4)),
            VoidedSync::RefundSubscription {
                token: "tok_pro_1".to_owned(),
                refund_at: at_3,
                voided_order_id: Some("GPA.1".to_owned()),
            }
        );

        let notification = VoidedPurchaseNotification {
            purchase_token: Some("tok_coins".to_owned()),
            order_id: Some("GPA.C1".to_owned()),
            product_type: Some(2),
            refund_type: Some(2),
        };
        assert_eq!(voided_sync(&notification, at_3, at(4)), VoidedSync::Ignored);

        let notification = VoidedPurchaseNotification {
            purchase_token: Some("tok_coins".to_owned()),
            order_id: Some("GPA.C1".to_owned()),
            product_type: Some(2),
            refund_type: Some(1),
        };
        assert_eq!(
            voided_sync(&notification, at_3, at(4)),
            VoidedSync::RefundOneTime {
                ids: vec!["GPA.C1".to_owned(), "tok_coins".to_owned()],
                refund_at: at_3,
            }
        );

        let notification = VoidedPurchaseNotification {
            purchase_token: Some("tok_coins".to_owned()),
            order_id: None,
            product_type: Some(2),
            refund_type: Some(1),
        };
        assert_eq!(
            voided_sync(&notification, at_3, at(4)),
            VoidedSync::RefundOneTime {
                ids: vec!["tok_coins".to_owned()],
                refund_at: at_3,
            }
        );

        // The refund time never runs ahead of the server clock.
        assert_eq!(
            voided_sync(&notification, at(9), at(4)),
            VoidedSync::RefundOneTime {
                ids: vec!["tok_coins".to_owned()],
                refund_at: at(4),
            }
        );

        let notification = VoidedPurchaseNotification {
            purchase_token: None,
            order_id: Some("GPA.C1".to_owned()),
            product_type: Some(2),
            refund_type: Some(1),
        };
        assert_eq!(voided_sync(&notification, at_3, at(4)), VoidedSync::Ignored);
    }

    #[test]
    fn refunding_a_one_time_purchase_keeps_the_first_refund_time() {
        let mut stored = mapped_product(t0());
        assert_eq!(refund_one_time(&stored, at(2)).refunded_at, Some(at(2)));
        stored.refunded_at = Some(at(1));
        assert_eq!(refund_one_time(&stored, at(2)).refunded_at, Some(at(1)));
    }

    #[test]
    fn a_stored_pause_survives_an_active_reread_and_the_payload_wins_when_paused() {
        let payload = subscription("GPA.1", t0(), at(30));
        let mut stored = crate::google::test_support::mapped(&payload, t0());
        stored.auto_resume_date = Some(at(61));
        let decision = subscribe(
            &payload,
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(5),
        );
        assert_eq!(plan(&decision).purchase.auto_resume_date, Some(at(61)));

        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PAUSED);
        value["pausedStateContext"] =
            json!({"autoResumeTime": crate::google::test_support::stamp(at(90))});
        let decision = subscribe(
            &from_value(value),
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(5),
        );
        // A paused payload's own resume date wins over the stored one.
        assert_eq!(plan(&decision).purchase.auto_resume_date, Some(at(90)));
    }

    #[test]
    fn a_scheduled_pause_keeps_the_stored_resume_date_when_v2_omits_it() {
        let payload = subscription("GPA.1", t0(), at(30));
        let mut stored = crate::google::test_support::mapped(&payload, t0());
        stored.auto_resume_date = Some(at(61));
        // An active re-read without a pause context keeps a future stored resume date.
        let decision = subscribe(
            &payload,
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(30),
        );
        assert_eq!(plan(&decision).purchase.auto_resume_date, Some(at(61)));

        // A resume date in the past is not carried forward.
        stored.auto_resume_date = Some(at(1));
        let decision = subscribe(
            &payload,
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            at(30),
        );
        assert_eq!(plan(&decision).purchase.auto_resume_date, None);
    }

    #[test]
    fn a_posted_price_is_not_used_for_notifications() {
        // Notifications have no device-posted price: the recurring price is used, not stale data.
        let payload = subscription("GPA.1", t0(), at(30));
        let decision = subscribe(&payload, None, &SubscriptionSyncOptions::default(), t0());
        assert_eq!(
            plan(&decision)
                .purchase
                .price
                .as_ref()
                .map(|price| price.amount),
            Some(9.99)
        );
    }
}

/// The state the sync decides, run through `fr-core`'s event diff: the exact events FullRevenue
/// records for a Play purchase (`INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION`, `BILLING_ISSUE`, …).
#[cfg(test)]
mod event_tests {
    use super::*;
    use crate::google::map::{S_CANCELED, S_PAUSED, VerifiedOneTime, VerifiedSubscription};
    use crate::google::test_support::{
        at, catalog, from_value, product, product_value, subscription, subscription_value, t0, utc,
    };
    use chrono::{DateTime, Duration};
    use fr_core::{
        CancelReason, DerivedEvent, EventType, NonSubscription, Subscription,
        diff_non_subscription, diff_subscription,
    };
    use serde_json::json;

    fn core_subscription(purchase: &VerifiedSubscription) -> Subscription {
        Subscription {
            product_identifier: purchase.product_identifier.clone(),
            product_plan_identifier: purchase.product_plan_identifier.clone(),
            store: purchase.store,
            is_sandbox: purchase.is_sandbox,
            purchase_date: purchase.purchase_date,
            original_purchase_date: purchase.original_purchase_date,
            expires_date: purchase.expires_date,
            period_type: purchase.period_type,
            ownership_type: None,
            unsubscribe_detected_at: purchase.unsubscribe_detected_at,
            billing_issues_detected_at: purchase.billing_issues_detected_at,
            grace_period_expires_date: purchase.grace_period_expires_date,
            refunded_at: purchase.refunded_at,
            auto_resume_date: purchase.auto_resume_date,
            store_transaction_id: Some(purchase.store_transaction_id.clone()),
            original_transaction_id: purchase.original_transaction_id.clone(),
            price: purchase.price.clone(),
            display_name: None,
            management_url: None,
            entitlement_identifier: None,
            auto_renew_product_id: purchase.auto_renew_product_id.clone(),
            cancel_reason: purchase.cancel_reason,
            price_increase_status: purchase.price_increase_status,
        }
    }

    fn core_one_time(purchase: &VerifiedOneTime) -> NonSubscription {
        NonSubscription {
            id: purchase.store_transaction_id.clone(),
            product_identifier: purchase.product_identifier.clone(),
            store: purchase.store,
            is_sandbox: purchase.is_sandbox,
            purchase_date: purchase.purchase_date,
            original_purchase_date: None,
            store_transaction_id: purchase.store_transaction_id.clone(),
            price: purchase.price.clone(),
            display_name: None,
            is_consumable: Some(purchase.is_consumable),
            refunded_at: purchase.refunded_at,
        }
    }

    fn types(events: &[DerivedEvent]) -> Vec<&'static str> {
        events
            .iter()
            .map(|event| event.event_type.as_str())
            .collect()
    }

    fn mapped_at(
        payload: &crate::google::api::SubscriptionPurchaseV2,
        now: DateTime<Utc>,
    ) -> Subscription {
        core_subscription(&crate::google::test_support::mapped(payload, now))
    }

    #[test]
    fn the_first_purchase_renewal_and_trial_conversion_map_to_their_events() {
        let first = subscription("GPA.1", t0(), at(30));
        let initial = diff_subscription(None, &mapped_at(&first, t0()), t0());
        assert_eq!(types(&initial), ["INITIAL_PURCHASE"]);

        let renewal = subscription("GPA.1..0", t0(), at(61));
        let renewed = diff_subscription(
            Some(&mapped_at(&first, t0())),
            &mapped_at(&renewal, at(30) + Duration::minutes(5)),
            at(30) + Duration::minutes(5),
        );
        assert_eq!(types(&renewed), ["RENEWAL"]);
        assert_eq!(renewed[0].is_trial_conversion, Some(false));

        let mut trial_value = subscription_value("GPA.T", t0(), at(7));
        trial_value["lineItems"][0]["offerDetails"]["offerId"] = json!("free-week");
        trial_value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["freetrial"]);
        let trial = from_value(trial_value);
        let mut converted_value = subscription_value("GPA.T..0", t0(), at(37));
        converted_value["lineItems"][0]["offerDetails"]["offerId"] = json!("free-week");
        converted_value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["freetrial"]);
        let converted = from_value(converted_value);
        let events = diff_subscription(
            Some(&mapped_at(&trial, t0())),
            &mapped_at(&converted, at(7)),
            at(7),
        );
        assert_eq!(types(&events), ["RENEWAL"]);
        assert_eq!(events[0].is_trial_conversion, Some(true));
    }

    #[test]
    fn billing_issue_pause_cancellation_and_recovery_map_to_their_events() {
        let first = subscription("GPA.1", t0(), at(30));
        let previous = mapped_at(&first, t0());

        let mut grace_value = subscription_value("GPA.1", t0(), at(37));
        grace_value["subscriptionState"] = json!(S_GRACE);
        let now = utc(2026, 10, 1, 13);
        // Grace keeps the paid period's end as the expiry and reports the grace end separately.
        let stored = crate::google::test_support::mapped(&first, t0());
        let decision = sync_subscription(
            Some(&from_value(grace_value)),
            "tok_pro_1",
            Some(&stored),
            &SubscriptionSyncOptions::default(),
            &catalog(),
            now,
        )
        .expect("syncs");
        let SubscriptionDisposition::Apply(plan) = decision.disposition else {
            panic!("expected an apply decision");
        };
        let events = diff_subscription(Some(&previous), &core_subscription(&plan.purchase), now);
        assert_eq!(types(&events), ["BILLING_ISSUE", "CANCELLATION"]);
        assert_eq!(events[1].cancel_reason, Some(CancelReason::BillingError));
        assert_eq!(plan.purchase.expires_date, Some(at(30)));
        assert_eq!(plan.purchase.grace_period_expires_date, Some(at(37)));

        let mut paused_value = subscription_value("GPA.1", t0(), at(30));
        paused_value["subscriptionState"] = json!(S_PAUSED);
        paused_value["pausedStateContext"] =
            json!({"autoResumeTime": crate::google::test_support::stamp(at(61))});
        let pause_now = at(30) + Duration::minutes(1);
        let events = diff_subscription(
            Some(&previous),
            &mapped_at(&from_value(paused_value), pause_now),
            pause_now,
        );
        assert_eq!(types(&events), ["SUBSCRIPTION_PAUSED"]);

        let mut cancel_value = subscription_value("GPA.1", t0(), at(30));
        cancel_value["subscriptionState"] = json!(S_CANCELED);
        cancel_value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        cancel_value["canceledStateContext"] = json!({"userInitiatedCancellation": {"cancelTime": crate::google::test_support::stamp(at(4))}});
        let cancelled = mapped_at(&from_value(cancel_value), at(5));
        let events = diff_subscription(Some(&previous), &cancelled, at(5));
        assert_eq!(types(&events), ["CANCELLATION"]);
        assert_eq!(events[0].cancel_reason, Some(CancelReason::Unsubscribe));

        let events = diff_subscription(Some(&cancelled), &previous, at(6));
        assert_eq!(types(&events), ["UNCANCELLATION"]);
    }

    #[test]
    fn a_refund_is_a_cancellation_with_a_negative_price() {
        let first = subscription("GPA.1", t0(), at(30));
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_EXPIRED);
        let options = SubscriptionSyncOptions {
            refund_at: Some(at(3)),
            voided_order_id: Some("GPA.1".to_owned()),
            ..SubscriptionSyncOptions::default()
        };
        let decision = sync_subscription(
            Some(&from_value(value)),
            "tok_pro_1",
            Some(&crate::google::test_support::mapped(&first, t0())),
            &options,
            &catalog(),
            at(4),
        )
        .expect("syncs");
        let SubscriptionDisposition::Apply(plan) = decision.disposition else {
            panic!("expected an apply decision");
        };
        let events = diff_subscription(
            Some(&core_subscription(&crate::google::test_support::mapped(
                &first,
                t0(),
            ))),
            &core_subscription(&plan.purchase),
            at(4),
        );
        assert_eq!(types(&events), ["CANCELLATION"]);
        assert_eq!(events[0].cancel_reason, Some(CancelReason::CustomerSupport));
        assert_eq!(events[0].is_refund, Some(true));
    }

    #[test]
    fn a_one_time_purchase_and_its_refund_map_to_their_events() {
        let purchase = map_product(
            &product(product_value(Some("GPA.C1"), t0())),
            "coins_100",
            "tok_coins",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: None,
            },
        );
        let events = diff_non_subscription(None, &core_one_time(&purchase));
        assert_eq!(types(&events), ["NON_RENEWING_PURCHASE"]);

        let mut refunded = core_one_time(&purchase);
        refunded.refunded_at = Some(at(2));
        let events = diff_non_subscription(Some(&core_one_time(&purchase)), &refunded);
        assert_eq!(types(&events), ["CANCELLATION"]);
        assert_eq!(events[0].cancel_reason, Some(CancelReason::CustomerSupport));
        assert_eq!(events[0].is_refund, Some(true));
    }

    #[test]
    fn recovering_from_account_hold_is_a_renewal_not_an_uncancellation() {
        let mut hold_value = subscription_value("GPA.1", t0(), at(30));
        hold_value["subscriptionState"] = json!("SUBSCRIPTION_STATE_ON_HOLD");
        let hold_now = at(30) + Duration::hours(1);
        let held = mapped_at(&from_value(hold_value), hold_now);
        let recovered = mapped_at(&subscription("GPA.1..0", t0(), at(61)), hold_now);
        let events = diff_subscription(Some(&held), &recovered, hold_now);
        assert_eq!(types(&events), ["RENEWAL"]);
        assert_eq!(events[0].event_type, EventType::Renewal);
    }
}
