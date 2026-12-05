//! Lifecycle events a change to a customer's purchases produces (`events.ts`).
//!
//! This is the pure half of the webhook pipeline: [`diff_subscription`] and
//! [`diff_non_subscription`] turn two versions of a purchase into RevenueCat's event vocabulary,
//! and the helpers here name the reasons, store labels and commission rates the rest of the server
//! stamps on those events. There is no clock: `now` is always a parameter.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::commission::{CommissionContext, CommissionSettings, commission_rate};
use crate::types::{
    NonSubscription, PeriodType, PriceIncreaseStatus, Store, Subscription, SubscriptionCancelReason,
};
use crate::wire_str::wire_str_enum;

wire_str_enum! {
    /// Event types as webhooks and integrations receive them.
    pub enum EventType {
        Test => "TEST",
        InitialPurchase => "INITIAL_PURCHASE",
        Renewal => "RENEWAL",
        Cancellation => "CANCELLATION",
        Uncancellation => "UNCANCELLATION",
        NonRenewingPurchase => "NON_RENEWING_PURCHASE",
        SubscriptionPaused => "SUBSCRIPTION_PAUSED",
        Expiration => "EXPIRATION",
        BillingIssue => "BILLING_ISSUE",
        ProductChange => "PRODUCT_CHANGE",
        SubscriptionExtended => "SUBSCRIPTION_EXTENDED",
        RefundReversed => "REFUND_REVERSED",
        Transfer => "TRANSFER",
        TemporaryEntitlementGrant => "TEMPORARY_ENTITLEMENT_GRANT",
        VirtualCurrencyTransaction => "VIRTUAL_CURRENCY_TRANSACTION",
        InvoiceIssuance => "INVOICE_ISSUANCE",
        ExperimentEnrollment => "EXPERIMENT_ENROLLMENT",
        PurchaseRedeemed => "PURCHASE_REDEEMED",
        SubscriberAlias => "SUBSCRIBER_ALIAS",
        PriceIncreaseConsentRequired => "PRICE_INCREASE_CONSENT_REQUIRED",
        PriceIncreaseConsentApproved => "PRICE_INCREASE_CONSENT_APPROVED",
    }
}

/// Every event type, in the order of the TypeScript `EVENT_TYPES` array.
pub const EVENT_TYPES: &[EventType] = EventType::ALL;

/// FullRevenue's own web funnel events (`prd/web-billing/PRD.md` §5); there is no webhook type for
/// them upstream. Opt-in.
pub const FUNNEL_WEBHOOK_TYPES: [&str; 3] =
    ["FUNNEL_VIEWED", "FUNNEL_STEP_COMPLETED", "FUNNEL_PURCHASE"];

/// Paywall events the SDKs post to `/v1/events` (`services/sdk-events.ts`), forwarded to webhooks
/// and integrations whose event filter names them (`prd/integrations/PRD.md` "Paywall events").
/// The first five are the ones RevenueCat sends to Amplitude, Mixpanel, PostHog and Segment;
/// `PAYWALL_PURCHASE_INITIATED` and `PAYWALL_PURCHASE_ERROR` are FullRevenue additions. Opt-in.
pub const PAYWALL_WEBHOOK_TYPES: [&str; 7] = [
    "PAYWALL_IMPRESSION",
    "PAYWALL_CLOSE",
    "PAYWALL_CANCEL",
    "PAYWALL_EXIT_OFFER",
    "PAYWALL_COMPONENT_INTERACTED",
    "PAYWALL_PURCHASE_INITIATED",
    "PAYWALL_PURCHASE_ERROR",
];

/// Types delivered only to webhooks and integrations whose event filter names them.
///
/// `SUBSCRIBER_ALIAS` is deprecated upstream and "new projects don't receive this webhook", so an
/// endpoint without a filter never gets it. For an integration (not a webhook), naming paywall
/// types adds them to the other events: they never narrow its filter
/// (`services/integrations/queue.ts`). Insertion order matches the TypeScript `Set`.
pub const OPT_IN_EVENT_TYPES: [&str; 11] = [
    "SUBSCRIBER_ALIAS",
    "FUNNEL_VIEWED",
    "FUNNEL_STEP_COMPLETED",
    "FUNNEL_PURCHASE",
    "PAYWALL_IMPRESSION",
    "PAYWALL_CLOSE",
    "PAYWALL_CANCEL",
    "PAYWALL_EXIT_OFFER",
    "PAYWALL_COMPONENT_INTERACTED",
    "PAYWALL_PURCHASE_INITIATED",
    "PAYWALL_PURCHASE_ERROR",
];

/// Types FullRevenue never produces, because it never has the fact behind them
/// (`prd/webhooks/PRD.md`). They stay valid filters.
pub const NEVER_SENT_EVENT_TYPES: [&str; 2] = ["TEMPORARY_ENTITLEMENT_GRANT", "INVOICE_ISSUANCE"];

/// `OPT_IN_EVENT_TYPES.has(type)`.
pub fn is_opt_in_event_type(event_type: &str) -> bool {
    OPT_IN_EVENT_TYPES.contains(&event_type)
}

/// `NEVER_SENT_EVENT_TYPES.has(type)`.
pub fn is_never_sent_event_type(event_type: &str) -> bool {
    NEVER_SENT_EVENT_TYPES.contains(&event_type)
}

wire_str_enum! {
    /// `cancel_reason` of a CANCELLATION: why auto-renew is off.
    pub enum CancelReason {
        Unsubscribe => "UNSUBSCRIBE",
        BillingError => "BILLING_ERROR",
        DeveloperInitiated => "DEVELOPER_INITIATED",
        PriceIncrease => "PRICE_INCREASE",
        CustomerSupport => "CUSTOMER_SUPPORT",
        Unknown => "UNKNOWN",
    }
}

// The TypeScript type is `CancelReason | "SUBSCRIPTION_PAUSED"`: the `expiration_reason` of an
// EXPIRATION can also say the subscription is paused.
wire_str_enum! {
    /// `expiration_reason` of an EXPIRATION: why access ended, or that the subscription is paused.
    pub enum ExpirationReason {
        Unsubscribe => "UNSUBSCRIBE",
        BillingError => "BILLING_ERROR",
        DeveloperInitiated => "DEVELOPER_INITIATED",
        PriceIncrease => "PRICE_INCREASE",
        CustomerSupport => "CUSTOMER_SUPPORT",
        Unknown => "UNKNOWN",
        SubscriptionPaused => "SUBSCRIPTION_PAUSED",
    }
}

impl From<SubscriptionCancelReason> for CancelReason {
    fn from(reason: SubscriptionCancelReason) -> Self {
        match reason {
            SubscriptionCancelReason::PriceIncrease => Self::PriceIncrease,
            SubscriptionCancelReason::DeveloperInitiated => Self::DeveloperInitiated,
            SubscriptionCancelReason::BillingError => Self::BillingError,
        }
    }
}

impl From<CancelReason> for ExpirationReason {
    fn from(reason: CancelReason) -> Self {
        match reason {
            CancelReason::Unsubscribe => Self::Unsubscribe,
            CancelReason::BillingError => Self::BillingError,
            CancelReason::DeveloperInitiated => Self::DeveloperInitiated,
            CancelReason::PriceIncrease => Self::PriceIncrease,
            CancelReason::CustomerSupport => Self::CustomerSupport,
            CancelReason::Unknown => Self::Unknown,
        }
    }
}

/// The product a PRODUCT_CHANGE switched from (the event's `product_id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FromProduct {
    pub product_id: String,
    pub product_plan_id: Option<String>,
}

/// One event a change produces, in RevenueCat's vocabulary.
///
/// The TypeScript object is `{ type, cancelReason?, ... }`; the fields are optional exactly as
/// there, so a `RENEWAL` always carries `isTrialConversion` (including `false`) and no other event
/// carries it. Serialized with the TypeScript property names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedEvent {
    #[serde(rename = "type")]
    pub event_type: EventType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<CancelReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiration_reason: Option<ExpirationReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_product_id: Option<String>,
    /// PRODUCT_CHANGE on a chain that already switched: the product the customer switched from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_product: Option<FromProduct>,
    /// For refunds the price is negative.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_refund: Option<bool>,
    /// RENEWAL only: the first paid period after a free trial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_trial_conversion: Option<bool>,
}

/// An event with only its type set.
fn bare(event_type: EventType) -> DerivedEvent {
    DerivedEvent {
        event_type,
        cancel_reason: None,
        expiration_reason: None,
        new_product_id: None,
        from_product: None,
        is_refund: None,
        is_trial_conversion: None,
    }
}

/// `cancel_reason` of a CANCELLATION that turns auto-renew off: a failed charge wins, then what the
/// store said, else the customer.
pub fn cancel_reason_of(s: &Subscription) -> CancelReason {
    if s.billing_issues_detected_at.is_some() {
        CancelReason::BillingError
    } else {
        s.cancel_reason
            .map(CancelReason::from)
            .unwrap_or(CancelReason::Unsubscribe)
    }
}

/// `expiration_reason` of an EXPIRATION: paused, a failed charge, the stored cancel reason, else the
/// customer unsubscribed.
pub fn expiration_reason_of(s: &Subscription) -> ExpirationReason {
    if s.auto_resume_date.is_some() {
        ExpirationReason::SubscriptionPaused
    } else {
        ExpirationReason::from(cancel_reason_of(s))
    }
}

/// Price-increase consent events for a change of the consent state (nothing outstanding = no event).
fn price_increase_events(
    prev: Option<PriceIncreaseStatus>,
    next: Option<PriceIncreaseStatus>,
) -> Vec<DerivedEvent> {
    if prev == next {
        return Vec::new();
    }
    match next {
        Some(PriceIncreaseStatus::Pending) => {
            vec![bare(EventType::PriceIncreaseConsentRequired)]
        }
        Some(PriceIncreaseStatus::Accepted) => {
            vec![bare(EventType::PriceIncreaseConsentApproved)]
        }
        None => Vec::new(),
    }
}

/// Which lifecycle events a change to one subscription chain produces, in RevenueCat's vocabulary.
///
/// `prev` is `None` for a chain seen for the first time. Dates are compared with millisecond
/// precision, like `Date.getTime()`.
pub fn diff_subscription(
    prev: Option<&Subscription>,
    next: &Subscription,
    now: DateTime<Utc>,
) -> Vec<DerivedEvent> {
    let mut out = Vec::new();
    let Some(prev) = prev else {
        out.push(bare(EventType::InitialPurchase));
        if next.unsubscribe_detected_at.is_some() && next.refunded_at.is_none() {
            out.push(DerivedEvent {
                cancel_reason: Some(cancel_reason_of(next)),
                ..bare(EventType::Cancellation)
            });
        }
        if next.refunded_at.is_some() {
            out.push(DerivedEvent {
                cancel_reason: Some(CancelReason::CustomerSupport),
                is_refund: Some(true),
                ..bare(EventType::Cancellation)
            });
        }
        out.extend(price_increase_events(None, next.price_increase_status));
        return out;
    };

    let next_purchase_ms = next.purchase_date.timestamp_millis();
    let prev_purchase_ms = prev.purchase_date.timestamp_millis();
    // A renewal, or a lapsed customer resubscribing: both are RENEWAL. INITIAL_PURCHASE is only the
    // first purchase of a chain.
    let new_period = next_purchase_ms > prev_purchase_ms
        && next.store_transaction_id.as_deref().unwrap_or("")
            != prev.store_transaction_id.as_deref().unwrap_or("");
    let renewal = DerivedEvent {
        is_trial_conversion: Some(
            prev.period_type == PeriodType::Trial && next.period_type != PeriodType::Trial,
        ),
        ..bare(EventType::Renewal)
    };
    if prev.product_identifier != next.product_identifier {
        // A switch announced earlier (a scheduled downgrade reached renewal) is only the renewal
        // now; an immediate one is PRODUCT_CHANGE from the old product, plus RENEWAL when the new
        // product starts a new period (App Store upgrades).
        if prev.auto_renew_product_id.as_deref() != Some(next.product_identifier.as_str()) {
            out.push(DerivedEvent {
                new_product_id: Some(next.product_identifier.clone()),
                from_product: Some(FromProduct {
                    product_id: prev.product_identifier.clone(),
                    product_plan_id: prev.product_plan_identifier.clone(),
                }),
                ..bare(EventType::ProductChange)
            });
        }
        if new_period {
            out.push(renewal);
        }
    } else if new_period {
        out.push(renewal);
    } else if let (Some(next_expires), Some(prev_expires)) = (next.expires_date, prev.expires_date)
        && next_expires.timestamp_millis() > prev_expires.timestamp_millis()
        && next_purchase_ms == prev_purchase_ms
        && !(prev.refunded_at.is_some() && next.refunded_at.is_none())
    {
        // (A refund taken back restores the period's own end: REFUND_REVERSED below, not an
        // extension.)
        out.push(bare(EventType::SubscriptionExtended));
    }
    // A downgrade or crossgrade scheduled for the next renewal (App Store DOWNGRADE, deferred
    // Google Play replacement).
    let scheduled = next.auto_renew_product_id.as_deref();
    let known = prev
        .auto_renew_product_id
        .as_deref()
        .unwrap_or(prev.product_identifier.as_str());
    if prev.product_identifier == next.product_identifier
        && scheduled.is_some_and(|scheduled| {
            // The TypeScript guard is truthiness: an empty id never schedules anything.
            !scheduled.is_empty() && scheduled != next.product_identifier && scheduled != known
        })
    {
        out.push(DerivedEvent {
            new_product_id: scheduled.map(str::to_owned),
            ..bare(EventType::ProductChange)
        });
    }
    let renewed_now = out
        .iter()
        .any(|event| event.event_type == EventType::Renewal);
    if prev.refunded_at.is_none() && next.refunded_at.is_some() {
        out.push(DerivedEvent {
            cancel_reason: Some(CancelReason::CustomerSupport),
            is_refund: Some(true),
            ..bare(EventType::Cancellation)
        });
    // A new period after a refunded one is a renewal (Stripe keeps billing a subscription whose
    // last invoice was refunded), not a reversal.
    } else if prev.refunded_at.is_some() && next.refunded_at.is_none() && !new_period {
        out.push(bare(EventType::RefundReversed));
    }
    if prev.billing_issues_detected_at.is_none() && next.billing_issues_detected_at.is_some() {
        out.push(bare(EventType::BillingIssue));
    }
    if prev.unsubscribe_detected_at.is_none()
        && next.unsubscribe_detected_at.is_some()
        && next.refunded_at.is_none()
    {
        out.push(DerivedEvent {
            cancel_reason: Some(cancel_reason_of(next)),
            ..bare(EventType::Cancellation)
        });
    } else if prev.unsubscribe_detected_at.is_some()
        && next.unsubscribe_detected_at.is_none()
        && !(renewed_now && prev.billing_issues_detected_at.is_some())
    {
        // Recovering a failed payment is a RENEWAL, not the customer turning auto-renew back on.
        out.push(bare(EventType::Uncancellation));
    }
    if prev.auto_resume_date.is_none() && next.auto_resume_date.is_some() {
        out.push(bare(EventType::SubscriptionPaused));
    }
    out.extend(price_increase_events(
        prev.price_increase_status,
        next.price_increase_status,
    ));
    // Access during a grace period is access too: a chain that ends while in grace expires then.
    let now_ms = now.timestamp_millis();
    let live = |s: &Subscription| match s.expires_date {
        None => true,
        Some(expires) => {
            expires.timestamp_millis() > now_ms
                || s.grace_period_expires_date
                    .is_some_and(|grace| grace.timestamp_millis() > now_ms)
        }
    };
    if live(prev) && !live(next) && next.refunded_at.is_none() {
        out.push(DerivedEvent {
            expiration_reason: Some(expiration_reason_of(next)),
            ..bare(EventType::Expiration)
        });
    }
    out
}

/// One-time purchases: the purchase, a refund (CANCELLATION with CUSTOMER_SUPPORT), and a refund
/// being reversed.
pub fn diff_non_subscription(
    prev: Option<&NonSubscription>,
    next: &NonSubscription,
) -> Vec<DerivedEvent> {
    let Some(prev) = prev else {
        return if next.refunded_at.is_some() {
            vec![
                bare(EventType::NonRenewingPurchase),
                DerivedEvent {
                    cancel_reason: Some(CancelReason::CustomerSupport),
                    is_refund: Some(true),
                    ..bare(EventType::Cancellation)
                },
            ]
        } else {
            vec![bare(EventType::NonRenewingPurchase)]
        };
    };
    if prev.refunded_at.is_none() && next.refunded_at.is_some() {
        return vec![DerivedEvent {
            cancel_reason: Some(CancelReason::CustomerSupport),
            is_refund: Some(true),
            ..bare(EventType::Cancellation)
        }];
    }
    if prev.refunded_at.is_some() && next.refunded_at.is_none() {
        return vec![bare(EventType::RefundReversed)];
    }
    Vec::new()
}

/// Store names in webhook payloads are upper case (`APP_STORE`, `PLAY_STORE` ...).
pub fn webhook_store(store: Store) -> String {
    store.as_str().to_uppercase()
}

/// The store's commission rate without transaction context (no program dates, under Google Play's
/// $1M tier): App Store, Amazon and Galaxy Store 30% (15% with `small_business`), Google Play 15%,
/// Roku 20%, Paddle 5%. Per-transaction rates, with the Small Business Program dates and Google
/// Play's yearly tier, come from [`commission_rate`] (`commission.rs`).
pub fn commission(store: Store, small_business: bool) -> f64 {
    if small_business
        && matches!(
            store,
            Store::AppStore | Store::MacAppStore | Store::PlayStore | Store::Amazon | Store::Galaxy
        )
    {
        return 0.15;
    }
    commission_rate(
        &CommissionContext {
            store: store.as_str(),
            app_id: None,
            at: 0,
            kind: "purchase",
            country: None,
            first_seen: None,
        },
        &CommissionSettings::default(),
        0.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;

    fn d(value: &str) -> DateTime<Utc> {
        crate::dates::parse_iso(value).unwrap()
    }

    fn base() -> DateTime<Utc> {
        d("2026-01-01T00:00:00Z")
    }

    fn day(n: i64) -> DateTime<Utc> {
        crate::dates::from_epoch_ms(base().timestamp_millis() + n * DAY_MS).unwrap()
    }

    fn sub(over: impl FnOnce(&mut Subscription)) -> Subscription {
        let mut s = Subscription::new(
            "pro_monthly",
            Store::AppStore,
            base(),
            base(),
            Some(day(7)),
            PeriodType::Trial,
        );
        s.store_transaction_id = Some("t1".into());
        over(&mut s);
        s
    }

    fn types(events: &[DerivedEvent]) -> Vec<EventType> {
        events.iter().map(|event| event.event_type).collect()
    }

    #[test]
    fn flags_the_first_paid_period_after_a_trial_as_a_trial_conversion() {
        let prev = sub(|_| {});
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.purchase_date = day(7);
            s.expires_date = Some(day(37));
            s.store_transaction_id = Some("t2".into());
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(8)),
            vec![DerivedEvent {
                is_trial_conversion: Some(true),
                ..bare(EventType::Renewal)
            }]
        );
    }

    #[test]
    fn does_not_flag_an_ordinary_renewal() {
        let prev = sub(|s| s.period_type = PeriodType::Normal);
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.purchase_date = day(7);
            s.expires_date = Some(day(14));
            s.store_transaction_id = Some("t2".into());
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(8)),
            vec![DerivedEvent {
                is_trial_conversion: Some(false),
                ..bare(EventType::Renewal)
            }]
        );
    }

    #[test]
    fn a_refund_taken_back_in_the_same_period_is_refund_reversed() {
        let prev = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.refunded_at = Some(day(1));
        });
        let next = sub(|s| s.period_type = PeriodType::Normal);
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(2)),
            vec![bare(EventType::RefundReversed)]
        );
    }

    #[test]
    fn a_new_paid_period_after_a_refunded_one_is_a_renewal_not_a_reversal() {
        // Stripe keeps billing a subscription whose last invoice was refunded.
        let prev = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.refunded_at = Some(day(1));
            s.expires_date = Some(day(1));
        });
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.purchase_date = day(7);
            s.expires_date = Some(day(14));
            s.store_transaction_id = Some("t2".into());
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(8)),
            vec![DerivedEvent {
                is_trial_conversion: Some(false),
                ..bare(EventType::Renewal)
            }]
        );
    }

    #[test]
    fn event_type_wire_strings_match_the_typescript_union() {
        let expected = [
            "TEST",
            "INITIAL_PURCHASE",
            "RENEWAL",
            "CANCELLATION",
            "UNCANCELLATION",
            "NON_RENEWING_PURCHASE",
            "SUBSCRIPTION_PAUSED",
            "EXPIRATION",
            "BILLING_ISSUE",
            "PRODUCT_CHANGE",
            "SUBSCRIPTION_EXTENDED",
            "REFUND_REVERSED",
            "TRANSFER",
            "TEMPORARY_ENTITLEMENT_GRANT",
            "VIRTUAL_CURRENCY_TRANSACTION",
            "INVOICE_ISSUANCE",
            "EXPERIMENT_ENROLLMENT",
            "PURCHASE_REDEEMED",
            "SUBSCRIBER_ALIAS",
            "PRICE_INCREASE_CONSENT_REQUIRED",
            "PRICE_INCREASE_CONSENT_APPROVED",
        ];
        assert_eq!(
            EVENT_TYPES
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        for kind in EVENT_TYPES {
            assert_eq!(serde_json::to_string(kind).unwrap(), format!("\"{kind}\""));
            assert_eq!(kind.as_str().parse::<EventType>().unwrap(), *kind);
        }
    }

    #[test]
    fn cancel_and_expiration_reason_wire_strings_match_the_typescript_unions() {
        assert_eq!(
            CancelReason::ALL
                .iter()
                .map(|reason| reason.as_str())
                .collect::<Vec<_>>(),
            [
                "UNSUBSCRIBE",
                "BILLING_ERROR",
                "DEVELOPER_INITIATED",
                "PRICE_INCREASE",
                "CUSTOMER_SUPPORT",
                "UNKNOWN",
            ]
        );
        assert_eq!(
            ExpirationReason::ALL
                .iter()
                .map(|reason| reason.as_str())
                .collect::<Vec<_>>(),
            [
                "UNSUBSCRIBE",
                "BILLING_ERROR",
                "DEVELOPER_INITIATED",
                "PRICE_INCREASE",
                "CUSTOMER_SUPPORT",
                "UNKNOWN",
                "SUBSCRIPTION_PAUSED",
            ]
        );
    }

    #[test]
    fn opt_in_and_never_sent_sets_match_the_typescript_sets() {
        let mut expected = vec!["SUBSCRIBER_ALIAS"];
        expected.extend(FUNNEL_WEBHOOK_TYPES);
        expected.extend(PAYWALL_WEBHOOK_TYPES);
        assert_eq!(OPT_IN_EVENT_TYPES.to_vec(), expected);
        for event_type in OPT_IN_EVENT_TYPES {
            assert!(is_opt_in_event_type(event_type), "{event_type}");
        }
        assert!(!is_opt_in_event_type("INITIAL_PURCHASE"));
        assert_eq!(
            NEVER_SENT_EVENT_TYPES,
            ["TEMPORARY_ENTITLEMENT_GRANT", "INVOICE_ISSUANCE"]
        );
        for event_type in NEVER_SENT_EVENT_TYPES {
            assert!(is_never_sent_event_type(event_type), "{event_type}");
        }
        assert!(!is_never_sent_event_type("INITIAL_PURCHASE"));
    }

    #[test]
    fn cancel_and_expiration_reasons_follow_the_typescript_precedence() {
        let mut s = sub(|_| {});
        assert_eq!(cancel_reason_of(&s), CancelReason::Unsubscribe);
        s.cancel_reason = Some(SubscriptionCancelReason::DeveloperInitiated);
        assert_eq!(cancel_reason_of(&s), CancelReason::DeveloperInitiated);
        s.billing_issues_detected_at = Some(day(1));
        assert_eq!(cancel_reason_of(&s), CancelReason::BillingError);
        assert_eq!(expiration_reason_of(&s), ExpirationReason::BillingError);
        s.auto_resume_date = Some(day(2));
        assert_eq!(
            expiration_reason_of(&s),
            ExpirationReason::SubscriptionPaused
        );
    }

    #[test]
    fn price_increase_consent_changes_produce_their_events() {
        let prev = sub(|_| {});
        let pending = sub(|s| s.price_increase_status = Some(PriceIncreaseStatus::Pending));
        let accepted = sub(|s| s.price_increase_status = Some(PriceIncreaseStatus::Accepted));
        assert_eq!(
            types(&diff_subscription(Some(&prev), &pending, day(1))),
            [EventType::PriceIncreaseConsentRequired]
        );
        assert_eq!(
            types(&diff_subscription(Some(&pending), &accepted, day(1))),
            [EventType::PriceIncreaseConsentApproved]
        );
        assert_eq!(
            diff_subscription(Some(&pending), &prev, day(1)),
            Vec::<DerivedEvent>::new()
        );
        assert_eq!(
            diff_subscription(Some(&prev), &prev, day(1)),
            Vec::<DerivedEvent>::new()
        );
    }

    #[test]
    fn an_immediate_product_switch_is_product_change_from_the_old_product() {
        let prev = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.product_identifier = "pro_monthly".into();
            s.product_plan_identifier = Some("monthly".into());
            s.auto_renew_product_id = Some("pro_monthly".into());
        });
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.product_identifier = "pro_annual".into();
            s.purchase_date = day(7);
            s.expires_date = Some(day(372));
            s.store_transaction_id = Some("t2".into());
            s.auto_renew_product_id = Some("pro_annual".into());
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(8)),
            vec![
                DerivedEvent {
                    new_product_id: Some("pro_annual".into()),
                    from_product: Some(FromProduct {
                        product_id: "pro_monthly".into(),
                        product_plan_id: Some("monthly".into()),
                    }),
                    ..bare(EventType::ProductChange)
                },
                DerivedEvent {
                    is_trial_conversion: Some(false),
                    ..bare(EventType::Renewal)
                },
            ]
        );
    }

    #[test]
    fn a_scheduled_downgrade_is_product_change_to_the_next_product() {
        let prev = sub(|s| s.period_type = PeriodType::Normal);
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.auto_renew_product_id = Some("pro_weekly".into());
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(1)),
            vec![DerivedEvent {
                new_product_id: Some("pro_weekly".into()),
                ..bare(EventType::ProductChange)
            }]
        );
    }

    #[test]
    fn a_chain_that_stops_being_live_expires_with_its_reason() {
        let prev = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.expires_date = Some(day(9));
        });
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.expires_date = Some(day(7));
            s.cancel_reason = Some(SubscriptionCancelReason::PriceIncrease);
        });
        assert_eq!(
            diff_subscription(Some(&prev), &next, day(8)),
            vec![DerivedEvent {
                expiration_reason: Some(ExpirationReason::PriceIncrease),
                ..bare(EventType::Expiration)
            }]
        );
        // A grace period still counts as access, so the chain has not expired yet.
        let mut in_grace = next.clone();
        in_grace.grace_period_expires_date = Some(day(10));
        assert_eq!(
            diff_subscription(Some(&prev), &in_grace, day(8)),
            Vec::<DerivedEvent>::new()
        );
    }

    #[test]
    fn turn_off_billing_issue_and_pause_follow_the_typescript_order() {
        let prev = sub(|s| s.period_type = PeriodType::Normal);
        let next = sub(|s| {
            s.period_type = PeriodType::Normal;
            s.unsubscribe_detected_at = Some(day(1));
            s.billing_issues_detected_at = Some(day(1));
            s.auto_resume_date = Some(day(4));
        });
        let events = diff_subscription(Some(&prev), &next, day(2));
        assert_eq!(
            types(&events),
            [
                EventType::BillingIssue,
                EventType::Cancellation,
                EventType::SubscriptionPaused,
            ]
        );
        assert_eq!(events[1].cancel_reason, Some(CancelReason::BillingError));
    }

    #[test]
    fn one_time_purchases_produce_purchase_refund_and_reversal_events() {
        let purchase = NonSubscription::new("n1", "credits", Store::AppStore, false, base(), "t1");
        let refund = DerivedEvent {
            cancel_reason: Some(CancelReason::CustomerSupport),
            is_refund: Some(true),
            ..bare(EventType::Cancellation)
        };
        assert_eq!(
            diff_non_subscription(None, &purchase),
            vec![bare(EventType::NonRenewingPurchase)]
        );

        let mut refunded = purchase.clone();
        refunded.refunded_at = Some(day(1));
        assert_eq!(
            diff_non_subscription(None, &refunded),
            vec![bare(EventType::NonRenewingPurchase), refund.clone()]
        );
        assert_eq!(
            diff_non_subscription(Some(&purchase), &refunded),
            vec![refund.clone()]
        );
        assert_eq!(
            diff_non_subscription(Some(&refunded), &purchase),
            vec![bare(EventType::RefundReversed)]
        );
        assert_eq!(
            diff_non_subscription(Some(&purchase), &purchase),
            Vec::<DerivedEvent>::new()
        );
        assert_eq!(
            diff_non_subscription(Some(&refunded), &refunded),
            Vec::<DerivedEvent>::new()
        );
    }

    #[test]
    fn webhook_store_upper_cases_the_wire_name() {
        assert_eq!(webhook_store(Store::AppStore), "APP_STORE");
        assert_eq!(webhook_store(Store::MacAppStore), "MAC_APP_STORE");
        assert_eq!(webhook_store(Store::PlayStore), "PLAY_STORE");
        assert_eq!(webhook_store(Store::RcBilling), "RC_BILLING");
        assert_eq!(webhook_store(Store::TestStore), "TEST_STORE");
    }

    #[test]
    fn commission_uses_the_small_business_rate_only_where_the_typescript_does() {
        assert_eq!(commission(Store::PlayStore, false), 0.15);
        assert_eq!(commission(Store::AppStore, false), 0.3);
        assert_eq!(commission(Store::AppStore, true), 0.15);
        assert_eq!(commission(Store::MacAppStore, true), 0.15);
        assert_eq!(commission(Store::PlayStore, true), 0.15);
        assert_eq!(commission(Store::Amazon, true), 0.15);
        assert_eq!(commission(Store::Galaxy, true), 0.15);
        // The flag does not change stores with a flat rate.
        assert_eq!(commission(Store::Roku, true), 0.2);
        assert_eq!(commission(Store::Paddle, true), 0.05);
        assert_eq!(commission(Store::Stripe, true), 0.0);
    }

    #[test]
    fn derived_events_serialize_with_the_typescript_property_names() {
        let event = DerivedEvent {
            new_product_id: Some("pro_annual".into()),
            from_product: Some(FromProduct {
                product_id: "pro_monthly".into(),
                product_plan_id: None,
            }),
            ..bare(EventType::ProductChange)
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "PRODUCT_CHANGE",
                "newProductId": "pro_annual",
                "fromProduct": { "productId": "pro_monthly", "productPlanId": null },
            })
        );
        let renewal = DerivedEvent {
            is_trial_conversion: Some(false),
            ..bare(EventType::Renewal)
        };
        assert_eq!(
            serde_json::to_value(&renewal).unwrap(),
            serde_json::json!({ "type": "RENEWAL", "isTrialConversion": false })
        );
        let back: DerivedEvent = serde_json::from_value(serde_json::json!({
            "type": "CANCELLATION",
            "cancelReason": "CUSTOMER_SUPPORT",
            "isRefund": true,
        }))
        .unwrap();
        assert_eq!(
            back,
            DerivedEvent {
                cancel_reason: Some(CancelReason::CustomerSupport),
                is_refund: Some(true),
                ..bare(EventType::Cancellation)
            }
        );
    }
}
