//! Amazon RVS receipts → the verified purchases the purchase pipeline stores.
//!
//! Ported from `apps/server/src/stores/amazon/map.ts`:
//!
//! - a `SUBSCRIPTION` receipt becomes one chain keyed by the receipt id (Amazon keeps the id across
//!   renewals), each period by `{receipt}.{period start}`;
//! - `CONSUMABLE` and `ENTITLED` receipts become one-time purchases; a `cancelDate` on one of those
//!   is a refund;
//! - the period end is `renewalDate`, else the trial end while in a trial, else purchase + term;
//!   the period start is one term before it, never before the purchase or the trial end;
//! - `gracePeriodEndDate` in the future is a billing issue with access until that date;
//!   `autoRenewing: false` (or a cancellation) is an unsubscribe;
//! - `deferredSku` names the product the next period renews into.

use chrono::{DateTime, Utc};
use fr_core::Price;
use fr_core::types::{
    OwnershipType, PeriodType, PriceIncreaseStatus, Store, SubscriptionCancelReason,
};

use crate::apple::map::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use crate::google::map::{Catalog, add_duration};

use super::api::AmazonReceipt;

/// What the device posted about this purchase (the receipt path only).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Posted {
    pub product_id: Option<String>,
    pub price: Option<f64>,
    pub currency: Option<String>,
    pub country: Option<String>,
}

/// The mapping context: the catalog, the clock, whether the sandbox answered, what the device posted.
#[derive(Clone)]
pub struct MapContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub sandbox: bool,
    pub posted: Option<Posted>,
}

fn date(ms: Option<f64>) -> Option<DateTime<Utc>> {
    ms.filter(|ms| ms.is_finite())
        .and_then(|ms| DateTime::<Utc>::from_timestamp_millis(ms as i64))
}

/// RVS's `term` ("1 Week", "3 Months", "1 Year", or a period name such as "Quarterly") as an ISO
/// 8601 duration.
pub fn term_duration(term: Option<&str>) -> Option<String> {
    let term = term?.trim().to_lowercase();
    if term.is_empty() {
        return None;
    }
    // `^(\d+)\s*-?\s*(day|week|month|year)s?$`
    let digits: String = term.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() {
        let rest = term[digits.len()..].trim_start();
        let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
        let unit = match rest {
            "day" | "days" => Some("D"),
            "week" | "weeks" => Some("W"),
            "month" | "months" => Some("M"),
            "year" | "years" => Some("Y"),
            _ => None,
        };
        if let Some(unit) = unit {
            return Some(format!("P{digits}{unit}"));
        }
    }
    let named: String = term.chars().filter(char::is_ascii_alphabetic).collect();
    let named = match named.as_str() {
        "weekly" => Some("P1W"),
        "biweekly" => Some("P2W"),
        "monthly" => Some("P1M"),
        "bimonthly" => Some("P2M"),
        "quarterly" => Some("P3M"),
        "semiannually" | "semiannual" => Some("P6M"),
        "annually" | "annual" | "yearly" => Some("P1Y"),
        _ => None,
    };
    named.map(str::to_owned)
}

/// The catalog identifier of a receipt: the term SKU for subscriptions (what the SDK posts), else
/// the SKU.
pub fn product_id_of(receipt: &AmazonReceipt, catalog: &dyn Catalog) -> String {
    let product_id = receipt.product_id.clone().unwrap_or_default();
    if receipt.product_type.as_deref() != Some("SUBSCRIPTION") {
        return product_id;
    }
    if let Some(term_sku) = receipt.term_sku.as_deref()
        && (catalog.product_type(term_sku).is_some() || catalog.product_type(&product_id).is_none())
    {
        return term_sku.to_owned();
    }
    product_id
}

fn is_sandbox(receipt: &AmazonReceipt, sandbox_endpoint: bool) -> bool {
    sandbox_endpoint || receipt.test_transaction == Some(true) || receipt.beta_product == Some(true)
}

fn posted_price(posted: Option<&Posted>, ids: &[&str]) -> Option<Price> {
    let posted = posted?;
    let amount = posted.price?;
    let currency = posted.currency.as_deref()?;
    if let Some(product_id) = posted.product_id.as_deref()
        && !ids.contains(&product_id)
    {
        return None;
    }
    Some(Price {
        amount,
        currency: currency.to_owned(),
        tax: None,
    })
}

/// An RVS subscription receipt as one chain keyed by the receipt id.
pub fn map_subscription(receipt: &AmazonReceipt, ctx: &MapContext) -> VerifiedSubscription {
    let catalog = ctx.catalog;
    let now = ctx.now;
    let product_id = product_id_of(receipt, catalog);
    let purchase = date(receipt.purchase_date).unwrap_or(now);
    let renewal = date(receipt.renewal_date);
    let cancel = date(receipt.cancel_date);
    let trial_end = date(receipt.free_trial_end_date);
    let grace_end = date(receipt.grace_period_end_date);
    let duration = term_duration(receipt.term.as_deref())
        .or_else(|| catalog.product_duration(&product_id).map(str::to_owned))
        .or_else(|| {
            receipt
                .term_sku
                .as_deref()
                .and_then(|sku| catalog.product_duration(sku))
                .map(str::to_owned)
        })
        .or_else(|| {
            receipt
                .product_id
                .as_deref()
                .and_then(|sku| catalog.product_duration(sku))
                .map(str::to_owned)
        });

    let in_trial = trial_end.is_some_and(|end| end > purchase && renewal.is_none_or(|r| r <= end));
    let mut period_end = renewal
        .or(if in_trial { trial_end } else { None })
        .or_else(|| {
            duration
                .as_deref()
                .and_then(|duration| add_duration(purchase, duration, 1))
        });
    let mut start = purchase;
    if !in_trial && let (Some(end), Some(duration)) = (period_end, duration.as_deref()) {
        start = add_duration(end, duration, -1).unwrap_or(purchase);
        if let Some(trial_end) = trial_end
            && trial_end > purchase
            && end > trial_end
        {
            start = start.max(trial_end);
        }
        start = start.max(purchase);
    }
    if period_end.is_none() {
        period_end = cancel.or(Some(now));
    }
    let mut expires_date = match (cancel, period_end) {
        (Some(cancel), Some(end)) => Some(cancel.min(end)),
        (None, end) => end,
        (Some(cancel), None) => Some(cancel),
    };

    let mut billing_issues_detected_at = None;
    let mut grace_period_expires_date = None;
    if let Some(grace_end) = grace_end
        && grace_end > now
        && cancel.is_none()
    {
        billing_issues_detected_at = Some(now);
        grace_period_expires_date = Some(grace_end);
        let reference = renewal.unwrap_or(now).max(start);
        expires_date = expires_date.map(|expires| expires.min(reference));
    }
    let auto_renew_off = receipt.auto_renewing == Some(false) || cancel.is_some();
    let unsubscribe_detected_at = if auto_renew_off || billing_issues_detected_at.is_some() {
        Some(match cancel {
            Some(cancel) if cancel < now => cancel,
            _ => now,
        })
    } else {
        None
    };
    let cancel_reason = match unsubscribe_detected_at {
        None => Reported::Absent,
        Some(_) => {
            if billing_issues_detected_at.is_some() || receipt.cancel_reason == Some(2.0) {
                Reported::Present(SubscriptionCancelReason::BillingError)
            } else {
                Reported::Absent
            }
        }
    };

    let intro = receipt.promotions.as_deref().is_some_and(|promotions| {
        promotions.iter().any(|promotion| {
            let kind = promotion.promotion_type.as_deref().unwrap_or("");
            let status = promotion
                .promotion_status
                .as_deref()
                .unwrap_or("")
                .replace([' ', '\t', '\n', '\r'], "");
            kind.to_lowercase().contains("introductory")
                && status.to_lowercase().contains("inprogress")
        })
    });
    let period_type = if in_trial {
        PeriodType::Trial
    } else if intro {
        PeriodType::Intro
    } else {
        PeriodType::Normal
    };
    let mut ids: Vec<&str> = vec![&product_id];
    if let Some(product_id) = receipt.product_id.as_deref() {
        ids.push(product_id);
    }
    if let Some(term_sku) = receipt.term_sku.as_deref() {
        ids.push(term_sku);
    }
    let price = if period_type == PeriodType::Trial {
        match posted_price(ctx.posted.as_ref(), &ids) {
            Some(price) => Some(Price {
                amount: 0.0,
                ..price
            }),
            None => ctx
                .posted
                .as_ref()
                .and_then(|posted| posted.currency.clone())
                .map(|currency| Price {
                    amount: 0.0,
                    currency,
                    tax: None,
                }),
        }
    } else {
        posted_price(ctx.posted.as_ref(), &ids)
    };

    let receipt_id = receipt.receipt_id.clone().unwrap_or_default();
    VerifiedSubscription {
        store: Store::Amazon,
        store_key: receipt_id.clone(),
        product_identifier: product_id.clone(),
        product_plan_identifier: None,
        is_sandbox: is_sandbox(receipt, ctx.sandbox),
        purchase_date: start,
        original_purchase_date: purchase,
        expires_date,
        period_type,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at,
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: None,
        store_transaction_id: if start == purchase {
            receipt_id.clone()
        } else {
            format!("{receipt_id}.{}", start.timestamp_millis())
        },
        original_transaction_id: receipt_id,
        price,
        country_code: receipt.country_code.clone().or_else(|| {
            ctx.posted
                .as_ref()
                .and_then(|posted| posted.country.clone())
        }),
        auto_renew_product_id: Some(
            receipt
                .deferred_sku
                .clone()
                .unwrap_or_else(|| product_id.clone()),
        ),
        price_increase_status: Reported::Unstated,
        cancel_reason,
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
    }
}

/// `CONSUMABLE` and `ENTITLED` receipts. A `cancelDate` on a one-time purchase is a refund.
pub fn map_one_time(receipt: &AmazonReceipt, ctx: &MapContext) -> VerifiedOneTime {
    let catalog = ctx.catalog;
    let product_id = receipt.product_id.clone().unwrap_or_default();
    let item_type = catalog.product_type(&product_id);
    let cancel = date(receipt.cancel_date);
    VerifiedOneTime {
        store: Store::Amazon,
        product_identifier: product_id.clone(),
        store_transaction_id: receipt.receipt_id.clone().unwrap_or_default(),
        is_sandbox: is_sandbox(receipt, ctx.sandbox),
        is_consumable: match item_type {
            Some(item_type) => item_type == "consumable",
            None => receipt.product_type.as_deref() == Some("CONSUMABLE"),
        },
        purchase_date: date(receipt.purchase_date).unwrap_or(ctx.now),
        refunded_at: cancel.map(|cancel| cancel.min(ctx.now)),
        price: posted_price(ctx.posted.as_ref(), &[product_id.as_str()]),
        country_code: receipt.country_code.clone().or_else(|| {
            ctx.posted
                .as_ref()
                .and_then(|posted| posted.country.clone())
        }),
        app_account_token: None,
        revocation_reason: None,
    }
}

/// `mapReceipt`: a subscription receipt or a one-time purchase.
pub fn map_receipt(receipt: &AmazonReceipt, ctx: &MapContext) -> VerifiedPurchase {
    if receipt.product_type.as_deref() == Some("SUBSCRIPTION") {
        VerifiedPurchase::Subscription(map_subscription(receipt, ctx))
    } else {
        VerifiedPurchase::NonSubscription(map_one_time(receipt, ctx))
    }
}

/// `PriceIncreaseStatus` is not reported by RVS; kept here so a caller can name the type it maps to.
pub type AmazonPriceIncreaseStatus = PriceIncreaseStatus;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::map::CatalogMap;
    use serde_json::json;

    fn catalog() -> CatalogMap {
        CatalogMap::new()
            .with_product("amzn.sub.monthly", "subscription", Some("P1M"))
            .with_product("amzn.coins", "consumable", None)
            .with_product("amzn.pro", "non_consumable", None)
    }

    fn receipt(value: serde_json::Value) -> AmazonReceipt {
        serde_json::from_value(value).unwrap()
    }

    fn utc(ms: i64) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp_millis(ms).unwrap()
    }

    #[test]
    fn terms_become_iso_durations() {
        for (term, expected) in [
            (Some("1 Week"), Some("P1W")),
            (Some("3 Months"), Some("P3M")),
            (Some("1 Year"), Some("P1Y")),
            (Some("30 days"), Some("P30D")),
            (Some("quarterly"), Some("P3M")),
            (Some("Annual"), Some("P1Y")),
            (Some("fortnight"), None),
            (None, None),
        ] {
            assert_eq!(term_duration(term).as_deref(), expected, "{term:?}");
        }
    }

    #[test]
    fn a_subscription_receipt_becomes_one_chain() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc(1_700_000_000_000),
            sandbox: false,
            posted: None,
        };
        let r = receipt(json!({
            "receiptId": "rcpt-1", "productId": "amzn.sub.monthly", "productType": "SUBSCRIPTION",
            "purchaseDate": 1_690_000_000_000i64, "renewalDate": 1_692_592_000_000i64, "term": "1 Month",
            "autoRenewing": true, "countryCode": "US"
        }));
        let VerifiedPurchase::Subscription(subscription) = map_receipt(&r, &ctx) else {
            panic!("expected a subscription");
        };
        assert_eq!(subscription.store, Store::Amazon);
        assert_eq!(subscription.store_key, "rcpt-1");
        assert_eq!(subscription.product_identifier, "amzn.sub.monthly");
        assert_eq!(subscription.original_purchase_date, utc(1_690_000_000_000));
        assert_eq!(subscription.expires_date, Some(utc(1_692_592_000_000)));
        assert_eq!(subscription.purchase_date, utc(1_690_000_000_000));
        assert_eq!(subscription.store_transaction_id, "rcpt-1");
        assert_eq!(subscription.period_type, PeriodType::Normal);
        assert_eq!(subscription.unsubscribe_detected_at, None);
        assert_eq!(subscription.country_code.as_deref(), Some("US"));
        assert!(!subscription.is_sandbox);
    }

    #[test]
    fn a_trial_receipt_is_a_trial_period_with_a_zero_price() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc(1_700_000_000_000),
            sandbox: true,
            posted: Some(Posted {
                product_id: Some("amzn.sub.monthly".to_owned()),
                price: Some(4.99),
                currency: Some("USD".to_owned()),
                country: None,
            }),
        };
        let r = receipt(json!({
            "receiptId": "rcpt-2", "productId": "amzn.sub.monthly", "productType": "SUBSCRIPTION",
            "purchaseDate": 1_690_000_000_000i64, "freeTrialEndDate": 1_690_604_800_000i64,
            "renewalDate": 1_690_604_800_000i64, "term": "1 Month"
        }));
        let VerifiedPurchase::Subscription(subscription) = map_receipt(&r, &ctx) else {
            panic!("expected a subscription");
        };
        assert_eq!(subscription.period_type, PeriodType::Trial);
        assert_eq!(
            subscription.price,
            Some(Price {
                amount: 0.0,
                currency: "USD".to_owned(),
                tax: None
            })
        );
        assert!(subscription.is_sandbox);
    }

    #[test]
    fn a_cancelled_one_time_purchase_is_a_refund() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc(1_700_000_000_000),
            sandbox: false,
            posted: None,
        };
        let r = receipt(json!({
            "receiptId": "rcpt-3", "productId": "amzn.coins", "productType": "CONSUMABLE",
            "purchaseDate": 1_690_000_000_000i64, "cancelDate": 1_695_000_000_000i64
        }));
        let VerifiedPurchase::NonSubscription(purchase) = map_receipt(&r, &ctx) else {
            panic!("expected a one-time purchase");
        };
        assert!(purchase.is_consumable);
        assert_eq!(purchase.refunded_at, Some(utc(1_695_000_000_000)));
        assert_eq!(purchase.store_transaction_id, "rcpt-3");
    }
}
