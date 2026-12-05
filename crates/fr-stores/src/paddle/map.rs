//! Paddle purchases as verified purchases: subscriptions from `sub_…`, one-time purchases from
//! their transaction.
//!
//! Ported from `apps/server/src/stores/paddle/map.ts`. The mapping is pure: the caller passes the
//! catalog lookup, the clock, the environment and the stored chain, and gets the same
//! [`VerifiedSubscription`] / [`VerifiedOneTime`] shapes the receipt pipeline takes from Apple,
//! Google and Stripe.
//!
//! A Paddle subscription is one chain keyed by its id; each paid period is a transaction. RevenueCat
//! treats Paddle as its own store: amounts carry the tax inside them (Paddle is the merchant of
//! record), and `paddle_is_sandbox` (or a `pdl_sdbx_…` key) decides the environment.

use chrono::{DateTime, Utc};
use fr_core::types::{OwnershipType, PeriodType, Price, Store, SubscriptionCancelReason};

use crate::apple::{Reported, VerifiedOneTime, VerifiedSubscription};
use crate::stripe::from_minor;

use super::api::{
    PaddleApiError, PaddleBillingCycle, PaddlePrice, PaddleSubscription, PaddleTransaction,
};

/// RevenueCat: "event data always shows a 30-day grace period" for Paddle; Paddle's own dunning
/// decides the real end.
pub const PADDLE_GRACE_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;

/// The catalog facts Paddle does not tell us: a price id's product type and duration.
pub trait Catalog {
    fn product_type(&self, store_id: &str) -> Option<&str>;
    fn product_duration(&self, store_id: &str) -> Option<&str>;
}

/// What the chain looked like before (the stored row), for periods Paddle has started but nobody
/// has paid for.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPeriod {
    pub store_transaction_id: Option<String>,
    pub purchase_date: DateTime<Utc>,
    pub price: Option<Price>,
    pub expires_date: Option<DateTime<Utc>>,
}

/// Why a Paddle object could not become a purchase.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MapError {
    /// The subscription's first transaction is not paid yet (checkout still open).
    #[error("The subscription's first transaction is not paid yet.")]
    NotYetPaid,
    /// Paddle's object is not usable as a purchase.
    #[error("{0}")]
    Api(PaddleApiError),
}

impl MapError {
    pub fn is_not_yet_paid(&self) -> bool {
        matches!(self, Self::NotYetPaid)
    }

    pub fn message(&self) -> String {
        self.to_string()
    }
}

impl From<PaddleApiError> for MapError {
    fn from(error: PaddleApiError) -> Self {
        Self::Api(error)
    }
}

/// `date(s)`: Paddle's ISO 8601 timestamp, or nothing when it does not parse.
pub fn date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&Utc))
        .ok()
}

fn min_date(a: DateTime<Utc>, b: DateTime<Utc>) -> DateTime<Utc> {
    a.min(b)
}

/// `sameTime`: two reads of a period start that differ only by rounding.
fn same_time(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a.timestamp_millis() - b.timestamp_millis()).abs() < 2_000,
        _ => false,
    }
}

/// Transactions that pay for a period. Proration (`subscription_update`) and card changes are not a
/// period of their own.
pub fn is_period_payment(t: &PaddleTransaction) -> bool {
    (t.status == "completed" || t.status == "paid")
        && t.origin.as_deref() != Some("subscription_update")
        && t.origin.as_deref() != Some("subscription_payment_method_change")
}

/// `minor`: a Paddle amount as an integer in the lowest denomination.
fn minor(value: Option<&str>) -> Option<i64> {
    let value = value?;
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit() || b == b'-') || value == "-" {
        return None;
    }
    value.parse().ok()
}

/// A Paddle amount with the tax inside it (both in the lowest denomination, as strings).
fn paddle_price(total: Option<&str>, tax: Option<&str>, currency: &str) -> Option<Price> {
    let total = minor(total)?;
    if currency.is_empty() {
        return None;
    }
    let amount = from_minor(total, currency);
    match minor(tax) {
        None => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        Some(tax) => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: Some(amount.abs().min(from_minor(tax.max(0), currency))),
        }),
    }
}

/// The amount the customer paid: `details.totals.total` (tax included, the tax in
/// `details.totals.tax`) in the lowest denomination, as a string.
pub fn transaction_price(t: &PaddleTransaction) -> Option<Price> {
    let totals = t.details.as_ref()?.totals.as_ref()?;
    let currency = totals
        .currency_code
        .clone()
        .filter(|code| !code.is_empty())
        .or_else(|| t.currency_code.clone())
        .unwrap_or_default()
        .to_uppercase();
    paddle_price(totals.total.as_deref(), totals.tax.as_deref(), &currency)
}

fn unit_price(price: &PaddlePrice) -> Option<Price> {
    let amount = minor(Some(&price.unit_price.amount))?;
    if price.unit_price.currency_code.is_empty() {
        return None;
    }
    Some(Price {
        amount: from_minor(amount, &price.unit_price.currency_code),
        currency: price.unit_price.currency_code.to_uppercase(),
        tax: None,
    })
}

/// A catalog product of a Paddle app is the price id (`pri_…`): RevenueCat maps a Paddle price to a
/// product. A catalog product with the price's product id (`pro_…`) also matches when no product has
/// the price id.
pub fn product_id_of_price(
    price: Option<&PaddlePrice>,
    catalog: &dyn Catalog,
) -> Result<String, MapError> {
    let price = price
        .filter(|price| !price.id.is_empty())
        .ok_or_else(|| PaddleApiError::invalid("The Paddle purchase has no price."))?;
    if catalog.product_type(&price.id).is_some() {
        return Ok(price.id.clone());
    }
    if !price.product_id.is_empty() && catalog.product_type(&price.product_id).is_some() {
        return Ok(price.product_id.clone());
    }
    Ok(price.id.clone())
}

/// When a renewal charge failed: the first failed payment attempt of the unpaid transaction.
fn failed_at(transaction: Option<&PaddleTransaction>, now: DateTime<Utc>) -> DateTime<Utc> {
    let mut attempts: Vec<DateTime<Utc>> = transaction
        .map(|t| t.payments.as_deref().unwrap_or(&[]))
        .unwrap_or(&[])
        .iter()
        .filter_map(|payment| date(payment.created_at.as_deref()))
        .collect();
    attempts.sort();
    let at = attempts
        .first()
        .copied()
        .or_else(|| transaction.and_then(|t| date(t.billed_at.as_deref())))
        .or_else(|| transaction.and_then(|t| date(t.updated_at.as_deref())))
        .unwrap_or(now);
    min_date(at, now)
}

/// The context one subscription read is mapped with.
pub struct MapContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub sandbox: bool,
    /// The newest transaction that paid for a period.
    pub paid: Option<&'a PaddleTransaction>,
    /// The newest transaction of any kind (a past-due renewal).
    pub latest: Option<&'a PaddleTransaction>,
    pub stored: Option<&'a StoredPeriod>,
}

fn zero_price(currency: &str) -> Option<Price> {
    Some(Price {
        amount: 0.0,
        currency: currency.to_owned(),
        tax: None,
    })
}

/// A Paddle subscription as one chain keyed by its id; each paid period is a transaction
/// (transaction id = `txn_…`).
///
/// - `trialing`: trial until the item's trial end, price 0;
/// - `active`: the current billing period, paid by `paid`;
/// - `past_due`: the renewal is unpaid: billing issue, access to the end of the paid period plus a
///   30-day grace period;
/// - `canceled`: access ended at `canceled_at` (a billing error when the last renewal was never
///   paid);
/// - `paused`: access ended when the pause started; `scheduled_change.resume_at` is the auto-resume
///   date;
/// - `scheduled_change` cancel: auto-renew off, access to `effective_at`; `scheduled_change` pause:
///   paused from `effective_at`.
pub fn map_subscription(
    subscription: &PaddleSubscription,
    context: &MapContext<'_>,
) -> Result<VerifiedSubscription, MapError> {
    let now = context.now;
    let item = subscription
        .items
        .iter()
        .find(|item| item.status != "inactive")
        .or_else(|| subscription.items.first())
        .ok_or_else(|| PaddleApiError::invalid("The Paddle subscription has no items."))?;
    let product_id = product_id_of_price(Some(&item.price), context.catalog)?;
    let origin = date(subscription.started_at.as_deref())
        .or_else(|| date(Some(&subscription.created_at)))
        .unwrap_or(now);
    let period_start = subscription
        .current_billing_period
        .as_ref()
        .and_then(|period| date(Some(&period.starts_at)));
    let period_end = subscription
        .current_billing_period
        .as_ref()
        .and_then(|period| date(Some(&period.ends_at)));
    let paid_start = context
        .paid
        .and_then(|paid| paid.billing_period.as_ref())
        .and_then(|period| date(Some(&period.starts_at)));
    let paid_end = context
        .paid
        .and_then(|paid| paid.billing_period.as_ref())
        .and_then(|period| date(Some(&period.ends_at)));
    let trial = subscription.status == "trialing";
    let trial_end = item
        .trial_dates
        .as_ref()
        .and_then(|dates| date(Some(&dates.ends_at)));
    let currency = context
        .paid
        .and_then(|paid| paid.currency_code.clone())
        .or_else(|| Some(subscription.currency_code.clone()))
        .or_else(|| {
            Some(item.price.unit_price.currency_code.clone()).filter(|code| !code.is_empty())
        })
        .unwrap_or_else(|| "USD".to_owned())
        .to_uppercase();

    if context.paid.is_none() && !trial && subscription.status != "canceled" {
        return Err(MapError::NotYetPaid);
    }

    let period_paid =
        context.paid.is_some() && (period_start.is_none() || same_time(period_start, paid_start));
    let purchase_date;
    let mut expires_date;
    let store_transaction_id;
    let price;
    if period_paid {
        let paid = context.paid.expect("checked above");
        purchase_date = period_start.or(paid_start).unwrap_or(origin);
        expires_date = if trial {
            trial_end
                .or(period_end)
                .or(paid_end)
                .unwrap_or(purchase_date)
        } else {
            period_end.or(paid_end).unwrap_or(purchase_date)
        };
        store_transaction_id = paid.id.clone();
        price = if trial {
            zero_price(&currency)
        } else {
            transaction_price(paid).or_else(|| unit_price(&item.price))
        };
    } else if trial {
        purchase_date = period_start.unwrap_or(origin);
        expires_date = trial_end.or(period_end).unwrap_or(purchase_date);
        store_transaction_id = context
            .paid
            .map(|paid| paid.id.clone())
            .or_else(|| {
                context
                    .stored
                    .and_then(|stored| stored.store_transaction_id.clone())
            })
            .unwrap_or_else(|| subscription.id.clone());
        price = zero_price(&currency);
    } else {
        // Paddle moved to a new period that nobody has paid for (a failed renewal): the paid period
        // is the one before.
        purchase_date = context
            .stored
            .map(|stored| stored.purchase_date)
            .or(paid_start)
            .unwrap_or(origin);
        store_transaction_id = context
            .stored
            .and_then(|stored| stored.store_transaction_id.clone())
            .or_else(|| context.paid.map(|paid| paid.id.clone()))
            .unwrap_or_else(|| subscription.id.clone());
        price = context
            .stored
            .and_then(|stored| stored.price.clone())
            .or_else(|| context.paid.and_then(transaction_price))
            .or_else(|| unit_price(&item.price));
        expires_date = period_start
            .or(paid_end)
            .or_else(|| context.stored.and_then(|stored| stored.expires_date))
            .unwrap_or(purchase_date);
    }

    let mut billing_issues_detected_at: Option<DateTime<Utc>> = None;
    let mut grace_period_expires_date: Option<DateTime<Utc>> = None;
    let mut unsubscribe_detected_at: Option<DateTime<Utc>> = None;
    let mut auto_resume_date: Option<DateTime<Utc>> = None;
    let mut cancel_reason: Reported<SubscriptionCancelReason> = Reported::Unstated;
    let unpaid_renewal = context.latest.filter(|latest| {
        latest.status == "past_due"
            && Some(latest.id.as_str()) != context.paid.map(|p| p.id.as_str())
    });

    match subscription.status.as_str() {
        "past_due" => {
            let at = failed_at(unpaid_renewal, now);
            billing_issues_detected_at = Some(at);
            grace_period_expires_date =
                Some(at + chrono::Duration::milliseconds(PADDLE_GRACE_DAYS * DAY_MS));
        }
        "canceled" => {
            let ended = date(subscription.canceled_at.as_deref()).unwrap_or(now);
            expires_date = min_date(expires_date, ended);
            unsubscribe_detected_at = Some(ended);
            if unpaid_renewal.is_some() {
                // Paddle's dunning gave up on the renewal.
                cancel_reason = Reported::Present(SubscriptionCancelReason::BillingError);
                billing_issues_detected_at = Some(failed_at(unpaid_renewal, now));
            }
        }
        "paused" => {
            expires_date = min_date(
                expires_date,
                date(subscription.paused_at.as_deref()).unwrap_or(now),
            );
        }
        _ => {}
    }
    if let Some(change) = &subscription.scheduled_change
        && subscription.status != "canceled"
    {
        let effective = date(Some(&change.effective_at));
        match change.action.as_str() {
            "cancel" => {
                if unsubscribe_detected_at.is_none() {
                    unsubscribe_detected_at = Some(now);
                }
                if let Some(effective) = effective {
                    expires_date = min_date(expires_date, effective);
                }
            }
            "pause" => {
                if let Some(effective) = effective {
                    expires_date = min_date(expires_date, effective);
                }
                auto_resume_date = date(change.resume_at.as_deref());
            }
            "resume" if subscription.status == "paused" => {
                auto_resume_date = date(change.resume_at.as_deref()).or(effective);
            }
            _ => {}
        }
    }
    // A resume date already passed is not a pause any more.
    if auto_resume_date.is_some_and(|resume| resume <= now) {
        auto_resume_date = None;
    }
    let period_type = if trial {
        PeriodType::Trial
    } else {
        PeriodType::Normal
    };
    let country_code = context
        .paid
        .and_then(|paid| paid.address.as_ref())
        .and_then(|address| address.country_code.clone());
    Ok(VerifiedSubscription {
        store: Store::Paddle,
        store_key: subscription.id.clone(),
        product_identifier: product_id.clone(),
        product_plan_identifier: None,
        is_sandbox: context.sandbox,
        purchase_date,
        original_purchase_date: origin,
        expires_date: Some(expires_date),
        period_type,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at,
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: None,
        store_transaction_id,
        original_transaction_id: subscription.id.clone(),
        price,
        country_code,
        auto_renew_product_id: Some(product_id),
        price_increase_status: Reported::Unstated,
        cancel_reason,
        offer_type: None,
        offer_id: None,
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    })
}

/// The context one one-time transaction is mapped with.
pub struct OneTimeContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub sandbox: bool,
}

/// A paid transaction without a subscription: one one-time purchase per item, keyed by the
/// transaction id (`{id}` and `{id}:{n}` for further items).
pub fn map_one_time(
    transaction: &PaddleTransaction,
    context: &OneTimeContext<'_>,
) -> Result<Vec<VerifiedOneTime>, MapError> {
    if transaction.items.is_empty() {
        return Err(PaddleApiError::invalid("The Paddle transaction has no items.").into());
    }
    let currency = transaction
        .currency_code
        .clone()
        .unwrap_or_else(|| "USD".to_owned())
        .to_uppercase();
    let lines = transaction
        .details
        .as_ref()
        .and_then(|details| details.line_items.as_deref())
        .unwrap_or(&[]);
    let mut purchases = Vec::with_capacity(transaction.items.len());
    for (index, item) in transaction.items.iter().enumerate() {
        let product_identifier = product_id_of_price(Some(&item.price), context.catalog)?;
        let line = lines
            .iter()
            .find(|line| line.price_id.as_deref() == Some(item.price.id.as_str()))
            .or_else(|| lines.get(index));
        let price = if transaction.items.len() == 1 {
            transaction_price(transaction)
        } else {
            line.and_then(|line| line.totals.as_ref())
                .and_then(|totals| {
                    paddle_price(Some(&totals.total), totals.tax.as_deref(), &currency)
                })
                .or_else(|| unit_price(&item.price))
        };
        purchases.push(VerifiedOneTime {
            store: Store::Paddle,
            product_identifier: product_identifier.clone(),
            store_transaction_id: if index == 0 {
                transaction.id.clone()
            } else {
                format!("{}:{}", transaction.id, index)
            },
            is_sandbox: context.sandbox,
            is_consumable: context.catalog.product_type(&product_identifier) == Some("consumable"),
            purchase_date: date(transaction.billed_at.as_deref())
                .or_else(|| date(transaction.created_at.as_deref()))
                .unwrap_or(context.now),
            refunded_at: None,
            price,
            country_code: transaction
                .address
                .as_ref()
                .and_then(|address| address.country_code.clone()),
            app_account_token: None,
            revocation_reason: None,
        });
    }
    Ok(purchases)
}

/// ISO 8601 duration of a Paddle billing cycle (`{ interval: "month", frequency: 3 }` → `P3M`).
pub fn cycle_duration(cycle: Option<&PaddleBillingCycle>) -> Option<String> {
    let cycle = cycle?;
    if cycle.frequency < 1 {
        return None;
    }
    let unit = match cycle.interval.as_str() {
        "day" => "D",
        "week" => "W",
        "month" => "M",
        "year" => "Y",
        _ => return None,
    };
    Some(format!("P{}{unit}", cycle.frequency))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct CatalogOf(Vec<(&'static str, &'static str)>);

    impl Catalog for CatalogOf {
        fn product_type(&self, store_id: &str) -> Option<&str> {
            self.0
                .iter()
                .find(|(id, _)| *id == store_id)
                .map(|(_, product_type)| *product_type)
        }

        fn product_duration(&self, _store_id: &str) -> Option<&str> {
            None
        }
    }

    fn at(value: &str) -> DateTime<Utc> {
        date(Some(value)).expect("a valid timestamp")
    }

    fn subscription(value: serde_json::Value) -> PaddleSubscription {
        serde_json::from_value(value).expect("a Paddle subscription")
    }

    fn transaction(value: serde_json::Value) -> PaddleTransaction {
        serde_json::from_value(value).expect("a Paddle transaction")
    }

    const NOW: &str = "2026-09-01T12:00:00Z";

    fn active_subscription() -> PaddleSubscription {
        subscription(json!({
            "id": "sub_1", "status": "active", "customer_id": "ctm_1", "currency_code": "USD",
            "created_at": "2026-01-01T00:00:00Z", "started_at": "2026-01-01T00:00:00Z",
            "current_billing_period": {"starts_at": "2026-09-01T00:00:00Z", "ends_at": "2026-10-01T00:00:00Z"},
            "items": [{"status": "active", "quantity": 1, "recurring": true,
                       "price": {"id": "pri_monthly", "product_id": "pro_1",
                                 "unit_price": {"amount": "999", "currency_code": "USD"}}}]
        }))
    }

    fn paid_transaction() -> PaddleTransaction {
        transaction(json!({
            "id": "txn_1", "status": "completed", "currency_code": "USD", "origin": "web",
            "billing_period": {"starts_at": "2026-09-01T00:00:00Z", "ends_at": "2026-10-01T00:00:00Z"},
            "items": [{"price": {"id": "pri_monthly", "product_id": "pro_1",
                                  "unit_price": {"amount": "999", "currency_code": "USD"}}, "quantity": 1}],
            "details": {"totals": {"total": "1069", "tax": "70", "currency_code": "USD"}},
            "address": {"country_code": "FR"}
        }))
    }

    #[test]
    fn an_active_period_is_paid_by_its_transaction_with_the_tax_inside() {
        let subscription = active_subscription();
        let paid = paid_transaction();
        let catalog = CatalogOf(vec![("pri_monthly", "subscription")]);
        let context = MapContext {
            catalog: &catalog,
            now: at(NOW),
            sandbox: true,
            paid: Some(&paid),
            latest: Some(&paid),
            stored: None,
        };
        let mapped = map_subscription(&subscription, &context).expect("a purchase");
        assert_eq!(mapped.store, Store::Paddle);
        assert_eq!(mapped.store_key, "sub_1");
        assert_eq!(mapped.product_identifier, "pri_monthly");
        assert!(mapped.is_sandbox);
        assert_eq!(mapped.purchase_date, at("2026-09-01T00:00:00Z"));
        assert_eq!(mapped.expires_date, Some(at("2026-10-01T00:00:00Z")));
        assert_eq!(mapped.period_type, PeriodType::Normal);
        assert_eq!(mapped.store_transaction_id, "txn_1");
        assert_eq!(
            mapped.price,
            Some(Price {
                amount: 10.69,
                currency: "USD".to_owned(),
                tax: Some(0.7)
            })
        );
        assert_eq!(mapped.country_code.as_deref(), Some("FR"));
        assert_eq!(mapped.cancel_reason, Reported::Unstated);
    }

    #[test]
    fn an_unpaid_first_period_is_not_a_purchase_yet() {
        let mut subscription = active_subscription();
        subscription.status = "active".to_owned();
        let catalog = CatalogOf(vec![("pri_monthly", "subscription")]);
        let context = MapContext {
            catalog: &catalog,
            now: at(NOW),
            sandbox: false,
            paid: None,
            latest: None,
            stored: None,
        };
        assert_eq!(
            map_subscription(&subscription, &context),
            Err(MapError::NotYetPaid)
        );
    }

    #[test]
    fn a_trial_maps_to_a_zero_price_and_the_trial_end() {
        let mut subscription = active_subscription();
        subscription.status = "trialing".to_owned();
        subscription.items[0].trial_dates = Some(super::super::api::PaddleTrialDates {
            starts_at: "2026-09-01T00:00:00Z".to_owned(),
            ends_at: "2026-09-08T00:00:00Z".to_owned(),
        });
        let catalog = CatalogOf(vec![("pri_monthly", "subscription")]);
        let context = MapContext {
            catalog: &catalog,
            now: at(NOW),
            sandbox: false,
            paid: None,
            latest: None,
            stored: None,
        };
        let mapped = map_subscription(&subscription, &context).expect("a trial");
        assert_eq!(mapped.period_type, PeriodType::Trial);
        assert_eq!(mapped.expires_date, Some(at("2026-09-08T00:00:00Z")));
        assert_eq!(mapped.price.as_ref().map(|price| price.amount), Some(0.0));
        assert_eq!(mapped.store_transaction_id, "sub_1");
    }

    #[test]
    fn past_due_carries_the_billing_issue_and_thirty_day_grace() {
        let mut subscription = active_subscription();
        subscription.status = "past_due".to_owned();
        subscription.current_billing_period = Some(super::super::api::PaddlePeriod {
            starts_at: "2026-10-01T00:00:00Z".to_owned(),
            ends_at: "2026-11-01T00:00:00Z".to_owned(),
        });
        let paid = paid_transaction();
        let mut failed = transaction(json!({
            "id": "txn_2", "status": "past_due", "subscription_id": "sub_1",
            "payments": [{"amount": "1069", "status": "failed", "created_at": "2026-10-01T00:00:05Z"}]
        }));
        failed.billing_period = None;
        let catalog = CatalogOf(vec![("pri_monthly", "subscription")]);
        let context = MapContext {
            catalog: &catalog,
            now: at("2026-10-02T00:00:00Z"),
            sandbox: false,
            paid: Some(&paid),
            latest: Some(&failed),
            stored: None,
        };
        let mapped = map_subscription(&subscription, &context).expect("a past-due chain");
        assert_eq!(
            mapped.billing_issues_detected_at,
            Some(at("2026-10-01T00:00:05Z"))
        );
        assert_eq!(
            mapped.grace_period_expires_date,
            Some(at("2026-10-01T00:00:05Z") + chrono::Duration::days(30))
        );
        // The stored period stays the one Paddle was paid for.
        assert_eq!(mapped.store_transaction_id, "txn_1");
    }

    #[test]
    fn a_canceled_subscription_ends_at_canceled_at() {
        let mut subscription = active_subscription();
        subscription.status = "canceled".to_owned();
        subscription.canceled_at = Some("2026-09-15T00:00:00Z".to_owned());
        let paid = paid_transaction();
        let catalog = CatalogOf(vec![("pri_monthly", "subscription")]);
        let context = MapContext {
            catalog: &catalog,
            now: at(NOW),
            sandbox: false,
            paid: Some(&paid),
            latest: None,
            stored: None,
        };
        let mapped = map_subscription(&subscription, &context).expect("canceled");
        assert_eq!(
            mapped.unsubscribe_detected_at,
            Some(at("2026-09-15T00:00:00Z"))
        );
        assert_eq!(mapped.expires_date, Some(at("2026-09-15T00:00:00Z")));
        assert_eq!(mapped.cancel_reason, Reported::Unstated);
    }

    #[test]
    fn a_one_time_transaction_is_one_purchase_per_item() {
        let transaction = transaction(json!({
            "id": "txn_9", "status": "completed", "currency_code": "EUR", "origin": "web",
            "billed_at": "2026-08-01T10:00:00Z",
            "items": [
                {"price": {"id": "pri_gems", "unit_price": {"amount": "499", "currency_code": "EUR"}}, "quantity": 1},
                {"price": {"id": "pri_coins", "unit_price": {"amount": "199", "currency_code": "EUR"}}, "quantity": 1}
            ],
            "details": {
                "totals": {"total": "831", "tax": "139", "currency_code": "EUR"},
                "line_items": [
                    {"price_id": "pri_gems", "quantity": 1, "totals": {"total": "594", "tax": "99"}},
                    {"price_id": "pri_coins", "quantity": 1, "totals": {"total": "237", "tax": "40"}}
                ]
            },
            "address": {"country_code": "DE"}
        }));
        let catalog = CatalogOf(vec![
            ("pri_gems", "consumable"),
            ("pri_coins", "consumable"),
        ]);
        let purchases = map_one_time(
            &transaction,
            &OneTimeContext {
                catalog: &catalog,
                now: at(NOW),
                sandbox: false,
            },
        )
        .expect("two purchases");
        assert_eq!(purchases.len(), 2);
        assert_eq!(purchases[0].store_transaction_id, "txn_9");
        assert_eq!(purchases[1].store_transaction_id, "txn_9:1");
        assert!(purchases[0].is_consumable);
        assert_eq!(purchases[0].price.as_ref().map(|p| p.amount), Some(5.94));
        assert_eq!(purchases[1].price.as_ref().and_then(|p| p.tax), Some(0.4));
        assert_eq!(purchases[0].country_code.as_deref(), Some("DE"));
    }

    #[test]
    fn a_single_item_transaction_prices_the_whole_transaction() {
        let transaction = transaction(json!({
            "id": "txn_10", "status": "paid", "currency_code": "USD",
            "items": [{"price": {"id": "pri_pro", "unit_price": {"amount": "1200", "currency_code": "USD"}}, "quantity": 1}],
            "details": {"totals": {"total": "1200", "currency_code": "USD"}}
        }));
        let catalog = CatalogOf(vec![("pri_pro", "non_consumable")]);
        let purchases = map_one_time(
            &transaction,
            &OneTimeContext {
                catalog: &catalog,
                now: at(NOW),
                sandbox: true,
            },
        )
        .expect("one purchase");
        assert_eq!(purchases.len(), 1);
        assert!(!purchases[0].is_consumable);
        assert_eq!(purchases[0].price.as_ref().map(|p| p.amount), Some(12.0));
        assert_eq!(purchases[0].price.as_ref().and_then(|p| p.tax), None);
    }

    #[test]
    fn a_price_matches_its_product_id_when_no_price_is_a_catalog_product() {
        let catalog = CatalogOf(vec![("pro_1", "subscription")]);
        let price = PaddlePrice {
            id: "pri_new".to_owned(),
            product_id: "pro_1".to_owned(),
            ..PaddlePrice::default()
        };
        assert_eq!(
            product_id_of_price(Some(&price), &catalog).unwrap(),
            "pro_1"
        );
        let catalog = CatalogOf(vec![("pri_new", "subscription")]);
        assert_eq!(
            product_id_of_price(Some(&price), &catalog).unwrap(),
            "pri_new"
        );
        assert!(product_id_of_price(None, &catalog).is_err());
    }

    #[test]
    fn billing_cycles_become_iso_durations() {
        let cycle = |interval: &str, frequency: i64| PaddleBillingCycle {
            interval: interval.to_owned(),
            frequency,
        };
        assert_eq!(
            cycle_duration(Some(&cycle("month", 3))).as_deref(),
            Some("P3M")
        );
        assert_eq!(
            cycle_duration(Some(&cycle("year", 1))).as_deref(),
            Some("P1Y")
        );
        assert_eq!(cycle_duration(Some(&cycle("fortnight", 1))), None);
        assert_eq!(cycle_duration(None), None);
    }

    #[test]
    fn period_payments_exclude_proration_and_card_changes() {
        let mut transaction = paid_transaction();
        assert!(is_period_payment(&transaction));
        transaction.origin = Some("subscription_update".to_owned());
        assert!(!is_period_payment(&transaction));
        transaction.origin = Some("subscription_payment_method_change".to_owned());
        assert!(!is_period_payment(&transaction));
        transaction.origin = Some("web".to_owned());
        transaction.status = "past_due".to_owned();
        assert!(!is_period_payment(&transaction));
    }
}
/// The stored chain columns `mergeSnapshot` reads (`subRowToVerified`'s inputs).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredChain {
    pub store_transaction_id: Option<String>,
    pub purchase_date: DateTime<Utc>,
    pub period_type: PeriodType,
    pub price: Option<Price>,
    pub expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
}

/// `mergeSnapshot` (`stores/rows.ts`): a store snapshot re-read for a notification, merged with the
/// stored chain so re-reading the same state records no new events — the same period keeps its
/// start, type and price (a stored zero for a paid period is a placeholder the paid amount
/// replaces); an access end already in the past stays where it was; a renewal without a price costs
/// what the last period cost; the first time a billing issue or cancellation was seen wins.
pub fn merge_snapshot(
    next: &VerifiedSubscription,
    stored: &StoredChain,
    now: DateTime<Utc>,
) -> VerifiedSubscription {
    let mut out = next.clone();
    let stored_price = stored.price.clone();
    if stored.store_transaction_id.as_deref() == Some(out.store_transaction_id.as_str()) {
        out.purchase_date = stored.purchase_date;
        out.period_type = stored.period_type;
        let placeholder = stored_price
            .as_ref()
            .is_some_and(|price| price.amount == 0.0)
            && next.price.as_ref().is_some_and(|price| price.amount > 0.0)
            && stored.period_type != PeriodType::Trial
            && next.period_type != PeriodType::Trial;
        out.price = if placeholder {
            next.price.clone()
        } else {
            stored_price.clone().or_else(|| next.price.clone())
        };
        if let (Some(row_expires), Some(next_expires)) = (stored.expires_date, next.expires_date)
            && row_expires <= now
            && next_expires > row_expires
            && next_expires <= now
        {
            out.expires_date = Some(row_expires);
        }
        if let Some(refunded_at) = stored.refunded_at
            && next.refunded_at.is_none()
        {
            // A refunded period stays refunded, and its access stays ended, however often the store
            // state is re-read.
            out.refunded_at = Some(refunded_at);
            if out
                .expires_date
                .is_some_and(|expires| expires > refunded_at)
            {
                out.expires_date = Some(refunded_at);
            }
        }
    } else if next.price.is_none()
        && let Some(price) = &stored_price
        && price.amount > 0.0
        && next.period_type != PeriodType::Trial
    {
        out.price = Some(price.clone());
    }
    if stored.billing_issues_detected_at.is_some() && next.billing_issues_detected_at.is_some() {
        out.billing_issues_detected_at = stored.billing_issues_detected_at;
    }
    if stored.unsubscribe_detected_at.is_some() && next.unsubscribe_detected_at.is_some() {
        out.unsubscribe_detected_at = stored.unsubscribe_detected_at;
    }
    out
}
