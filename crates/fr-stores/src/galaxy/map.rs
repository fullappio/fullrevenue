//! Galaxy Store receipts and subscriptions → the verified purchases the pipeline stores.
//!
//! Ported from `apps/server/src/stores/galaxy/map.ts`:
//!
//! - a `Subscription` receipt is one chain keyed by its first purchase id
//!   (`subscriptionFirstPurchaseID`), each period by its latest order id;
//! - `ACTIVE` means access to `subscriptionEndDate`; `currentPaymentPlan` `F`/`T` is a free trial or
//!   the tiered (intro) price, `R` (or `freeTrial: N`) a normal period; `CANCEL` means auto-renew is
//!   off and access runs to the end date; `gracePeriodYN: Y` is a billing issue with access until
//!   `gracePeriodEndDate`;
//! - an in-app item is one purchase keyed by its purchase id; `status: cancel` is a refund;
//! - Samsung reports three-letter country codes; FullRevenue stores two (`countries.ts`).

use chrono::{DateTime, Utc};
use fr_core::Price;
use fr_core::types::{OwnershipType, PeriodType, PriceIncreaseStatus, Store};

use crate::apple::map::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use crate::google::map::Catalog;

use super::api::{
    GalaxyApiError, GalaxyErrorKind, GalaxyReceipt, GalaxySubscription, samsung_date,
};

/// What the SDK posted about the purchase, used only when Samsung reports no price.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Posted {
    pub price: Option<f64>,
    pub currency: Option<String>,
}

/// The mapping context: the catalog, the clock, the purchase id and what the SDK posted.
#[derive(Clone)]
pub struct MapContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub purchase_id: String,
    pub posted: Option<Posted>,
}

fn money(amount: Option<f64>, currency: Option<&str>) -> Option<Price> {
    let amount = amount?;
    let currency = currency
        .map(str::trim)
        .filter(|currency| {
            currency.len() == 3 && currency.chars().all(|ch| ch.is_ascii_alphabetic())
        })
        .map(|currency| currency.to_uppercase())?;
    Some(Price {
        amount: (amount * 100.0).round() / 100.0,
        currency,
        tax: None,
    })
}

/// `Number(text)` for a numeric string (Samsung sends `paymentAmount` as text).
fn number_text(text: Option<&str>) -> Option<f64> {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| text.parse().ok())
}

/// `Number(value)` with JavaScript's coercion: a number, or a trimmed numeric string.
fn js_number(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(number) => number.as_f64(),
        serde_json::Value::String(text) if !text.trim().is_empty() => text.trim().parse().ok(),
        _ => None,
    }
}

/// `isSubscriptionReceipt`: Samsung's `itemType`, else the catalog's type.
pub fn is_subscription_receipt(receipt: &GalaxyReceipt, catalog: &dyn Catalog) -> bool {
    match receipt.item_type.as_deref() {
        Some(item_type) => item_type.eq_ignore_ascii_case("subscription"),
        None => {
            receipt
                .item_id
                .as_deref()
                .and_then(|item_id| catalog.product_type(item_id))
                == Some("subscription")
        }
    }
}

/// `isTestReceipt`: the receipt's `mode: TEST`, or the subscription's `realMode: N`.
pub fn is_test_receipt(
    receipt: Option<&GalaxyReceipt>,
    subscription: Option<&GalaxySubscription>,
) -> bool {
    receipt.and_then(|receipt| receipt.mode.as_deref()) == Some("TEST")
        || subscription.and_then(|subscription| subscription.real_mode.as_deref()) == Some("N")
}

/// A Galaxy Store subscription: one chain keyed by its first purchase id.
pub fn map_subscription(
    receipt: Option<&GalaxyReceipt>,
    subscription: &GalaxySubscription,
    ctx: &MapContext,
) -> Result<VerifiedSubscription, GalaxyApiError> {
    let now = ctx.now;
    let product_id = subscription
        .item_id
        .clone()
        .or_else(|| receipt.and_then(|receipt| receipt.item_id.clone()))
        .ok_or_else(|| {
            GalaxyApiError::new(
                GalaxyErrorKind::Invalid,
                "Samsung returned a subscription without an item id.",
                0,
                None,
            )
        })?;
    let origin = samsung_date(subscription.subscription_purchase_date.as_deref())
        .or_else(|| samsung_date(receipt.and_then(|receipt| receipt.purchase_date.as_deref())))
        .unwrap_or(now);
    let start = samsung_date(subscription.latest_renewal_date.as_deref()).unwrap_or(origin);
    let end = samsung_date(subscription.subscription_end_date.as_deref()).ok_or_else(|| {
        GalaxyApiError::new(
            GalaxyErrorKind::Transient,
            "Samsung returned a subscription without an end date.",
            0,
            None,
        )
    })?;
    let plan = subscription
        .current_payment_plan
        .clone()
        .unwrap_or_else(|| match subscription.free_trial.as_deref() {
            Some("Y") => "F".to_owned(),
            Some("T") => "T".to_owned(),
            _ => "R".to_owned(),
        });
    let period_type = match plan.as_str() {
        "F" => PeriodType::Trial,
        "T" => PeriodType::Intro,
        _ => PeriodType::Normal,
    };
    let mut price = money(
        subscription
            .price
            .as_ref()
            .and_then(|price| price.local_price.as_ref())
            .and_then(js_number),
        subscription
            .price
            .as_ref()
            .and_then(|price| price.local_currency_code.as_deref()),
    )
    .or_else(|| {
        receipt.and_then(|receipt| {
            money(
                number_text(receipt.payment_amount.as_deref()),
                receipt.currency_code.as_deref(),
            )
        })
    })
    .or_else(|| {
        ctx.posted
            .as_ref()
            .and_then(|posted| money(posted.price, posted.currency.as_deref()))
    });
    if period_type == PeriodType::Trial {
        price = Some(Price {
            amount: 0.0,
            currency: price
                .map(|price| price.currency)
                .unwrap_or_else(|| "USD".to_owned()),
            tax: None,
        });
    }
    let cancelled = subscription.subscription_status.as_deref() == Some("CANCEL");
    let grace = if subscription.grace_period_yn.as_deref() == Some("Y") {
        samsung_date(subscription.grace_period_end_date.as_deref())
    } else {
        None
    };
    let first_purchase_id = subscription
        .subscription_first_purchase_id
        .clone()
        .unwrap_or_else(|| ctx.purchase_id.clone());
    let store_transaction_id = subscription
        .latest_order_id
        .clone()
        .or_else(|| receipt.and_then(|receipt| receipt.order_id.clone()))
        .unwrap_or_else(|| ctx.purchase_id.clone());
    let accepted_price_increase = subscription
        .price_change
        .as_ref()
        .and_then(|change| change.agree_yn.as_deref())
        == Some("Y");
    Ok(VerifiedSubscription {
        store: Store::Galaxy,
        store_key: first_purchase_id.clone(),
        product_identifier: product_id.clone(),
        product_plan_identifier: None,
        is_sandbox: is_test_receipt(receipt, Some(subscription)),
        purchase_date: start,
        original_purchase_date: origin,
        expires_date: Some(end),
        period_type,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at: if cancelled {
            Some(
                samsung_date(subscription.cancel_subscription_date.as_deref())
                    .unwrap_or(now)
                    .min(now),
            )
        } else {
            None
        },
        billing_issues_detected_at: grace.map(|_| end.min(now)),
        grace_period_expires_date: grace,
        refunded_at: None,
        store_transaction_id,
        original_transaction_id: first_purchase_id,
        price,
        country_code: alpha2_of(
            subscription
                .country_code
                .as_deref()
                .or_else(|| receipt.and_then(|receipt| receipt.country_code.as_deref())),
        ),
        auto_renew_product_id: Some(product_id),
        price_increase_status: if accepted_price_increase {
            Reported::Present(PriceIncreaseStatus::Accepted)
        } else {
            Reported::Absent
        },
        cancel_reason: Reported::Absent,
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
    })
}

/// An in-app item: a one-time purchase keyed by its purchase id; `status: cancel` is a refund.
pub fn map_item(receipt: &GalaxyReceipt, ctx: &MapContext) -> VerifiedOneTime {
    let item_id = receipt.item_id.clone().unwrap_or_default();
    VerifiedOneTime {
        store: Store::Galaxy,
        product_identifier: item_id.clone(),
        store_transaction_id: ctx.purchase_id.clone(),
        is_sandbox: is_test_receipt(Some(receipt), None),
        is_consumable: ctx.catalog.product_type(&item_id) == Some("consumable"),
        purchase_date: samsung_date(receipt.purchase_date.as_deref()).unwrap_or(ctx.now),
        refunded_at: if receipt.status.as_deref() == Some("cancel") {
            Some(
                samsung_date(receipt.cancel_date.as_deref())
                    .unwrap_or(ctx.now)
                    .min(ctx.now),
            )
        } else {
            None
        },
        price: money(
            number_text(receipt.payment_amount.as_deref()),
            receipt.currency_code.as_deref(),
        )
        .or_else(|| {
            ctx.posted
                .as_ref()
                .and_then(|posted| money(posted.price, posted.currency.as_deref()))
        }),
        country_code: alpha2_of(receipt.country_code.as_deref()),
        app_account_token: None,
        revocation_reason: None,
    }
}

/// `purchaseForId`'s choice: a subscription receipt is a subscription, an item receipt a purchase.
pub fn map_purchase(
    receipt: &GalaxyReceipt,
    subscription: Option<&GalaxySubscription>,
    ctx: &MapContext,
) -> Result<VerifiedPurchase, GalaxyApiError> {
    match subscription {
        Some(subscription) => Ok(VerifiedPurchase::Subscription(map_subscription(
            Some(receipt),
            subscription,
            ctx,
        )?)),
        None => Ok(VerifiedPurchase::NonSubscription(map_item(receipt, ctx))),
    }
}

/// ISO 3166-1 alpha-3 → alpha-2, the pairs from `stores/galaxy/countries.ts` (one compact string,
/// exactly like the TypeScript).
const COUNTRY_PAIRS: &str = "AFGAF ALAAX ALBAL DZADZ ASMAS ANDAD AGOAO AIAAI ATAAQ ATGAG ARGAR ARMAM ABWAW AUSAU AUTAT AZEAZ BHSBS BHRBH BGDBD BRBBB BLRBY BELBE BLZBZ BENBJ BMUBM BTNBT BOLBO BESBQ BIHBA BWABW BVTBV BRABR IOTIO BRNBN BGRBG BFABF BDIBI CPVCV KHMKH CMRCM CANCA CYMKY CAFCF TCDTD CHLCL CHNCN CXRCX CCKCC COLCO COMKM COGCG CODCD COKCK CRICR CIVCI HRVHR CUBCU CUWCW CYPCY CZECZ DNKDK DJIDJ DMADM DOMDO ECUEC EGYEG SLVSV GNQGQ ERIER ESTEE SWZSZ ETHET FLKFK FROFO FJIFJ FINFI FRAFR GUFGF PYFPF ATFTF GABGA GMBGM GEOGE DEUDE GHAGH GIBGI GRCGR GRLGL GRDGD GLPGP GUMGU GTMGT GGYGG GINGN GNBGW GUYGY HTIHT HMDHM VATVA HNDHN HKGHK HUNHU ISLIS INDIN IDNID IRNIR IRQIQ IRLIE IMNIM ISRIL ITAIT JAMJM JPNJP JEYJE JORJO KAZKZ KENKE KIRKI PRKKP KORKR KWTKW KGZKG LAOLA LVALV LBNLB LSOLS LBRLR LBYLY LIELI LTULT LUXLU MACMO MDGMG MWIMW MYSMY MDVMV MLIML MLTMT MHLMH MTQMQ MRTMR MUSMU MYTYT MEXMX FSMFM MDAMD MCOMC MNGMN MNEME MSRMS MARMA MOZMZ MMRMM NAMNA NRUNR NPLNP NLDNL NCLNC NZLNZ NICNI NERNE NGANG NIUNU NFKNF MKDMK MNPMP NORNO OMNOM PAKPK PLWPW PSEPS PANPA PNGPG PRYPY PERPE PHLPH PCNPN POLPL PRTPT PRIPR QATQA REURE ROURO RUSRU RWARW BLMBL SHNSH KNAKN LCALC MAFMF SPMPM VCTVC WSMWS SMRSM STPST SAUSA SENSN SRBRS SYCSC SLESL SGPSG SXMSX SVKSK SVNSI SLBSB SOMSO ZAFZA SGSGS SSDSS ESPES LKALK SDNSD SURSR SJMSJ SWESE CHECH SYRSY TWNTW TJKTJ TZATZ THATH TLSTL TGOTG TKLTK TONTO TTOTT TUNTN TURTR TKMTM TCATC TUVTV UGAUG UKRUA AREAE GBRGB USAUS UMIUM URYUY UZBUZ VUTVU VENVE VNMVN VGBVG VIRVI WLFWF ESHEH YEMYE ZMBZM ZWEZW";

/// `alpha2Of`: a two-letter code passes through, a three-letter one is mapped, anything else is
/// `None`.
pub fn alpha2_of(code: Option<&str>) -> Option<String> {
    let code = code?.trim().to_uppercase();
    if code.len() == 2 && code.chars().all(|ch| ch.is_ascii_uppercase()) {
        return Some(code);
    }
    COUNTRY_PAIRS
        .split(' ')
        .find(|pair| pair.len() == 5 && pair[0..3] == *code)
        .map(|pair| pair[3..5].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::map::CatalogMap;
    use serde_json::json;

    fn catalog() -> CatalogMap {
        CatalogMap::new()
            .with_product("galaxy.sub.monthly", "subscription", Some("P1M"))
            .with_product("galaxy.coins", "consumable", None)
    }

    fn receipt(value: serde_json::Value) -> GalaxyReceipt {
        serde_json::from_value(value).unwrap()
    }

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn an_active_subscription_is_one_chain_until_the_end_date() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc("2024-06-10T00:00:00Z"),
            purchase_id: "purchase-1".to_owned(),
            posted: None,
        };
        let receipt = receipt(json!({
            "itemId": "galaxy.sub.monthly", "itemType": "Subscription", "purchaseDate": "2024-06-01 01:02:03",
            "countryCode": "USA", "mode": "PRODUCTION"
        }));
        let subscription: GalaxySubscription = serde_json::from_value(json!({
            "subscriptionPurchaseDate": "2024-06-01 01:02:03", "subscriptionEndDate": "2024-07-01 01:02:03",
            "subscriptionStatus": "ACTIVE", "subscriptionFirstPurchaseID": "first-1", "latestOrderId": "order-2",
            "latestRenewalDate": "2024-06-01 01:02:03", "currentPaymentPlan": "R",
            "price": {"localCurrencyCode": "USD", "localPrice": 4.999}
        }))
        .unwrap();
        let VerifiedPurchase::Subscription(mapped) =
            map_purchase(&receipt, Some(&subscription), &ctx).unwrap()
        else {
            panic!("expected a subscription");
        };
        assert_eq!(mapped.store, Store::Galaxy);
        assert_eq!(mapped.store_key, "first-1");
        assert_eq!(mapped.original_transaction_id, "first-1");
        assert_eq!(mapped.store_transaction_id, "order-2");
        assert_eq!(mapped.expires_date, Some(utc("2024-07-01T01:02:03Z")));
        assert_eq!(
            mapped.price,
            Some(Price {
                amount: 5.0,
                currency: "USD".to_owned(),
                tax: None
            })
        );
        assert_eq!(mapped.country_code.as_deref(), Some("US"));
        assert!(!mapped.is_sandbox);
        assert_eq!(mapped.period_type, PeriodType::Normal);
    }

    #[test]
    fn a_cancelled_subscription_unsubscribes_and_a_grace_period_is_a_billing_issue() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc("2024-06-10T00:00:00Z"),
            purchase_id: "purchase-1".to_owned(),
            posted: None,
        };
        let subscription: GalaxySubscription = serde_json::from_value(json!({
            "subscriptionPurchaseDate": "2024-06-01 01:02:03", "subscriptionEndDate": "2024-07-01 01:02:03",
            "subscriptionStatus": "CANCEL", "subscriptionFirstPurchaseID": "first-1", "itemID": "galaxy.sub.monthly",
            "cancelSubscriptionDate": "2024-06-05 00:00:00", "gracePeriodYN": "Y",
            "gracePeriodEndDate": "2024-06-12 00:00:00", "freeTrial": "N", "realMode": "N"
        }))
        .unwrap();
        let mapped = map_subscription(None, &subscription, &ctx).unwrap();
        assert_eq!(
            mapped.unsubscribe_detected_at,
            Some(utc("2024-06-05T00:00:00Z"))
        );
        assert_eq!(
            mapped.grace_period_expires_date,
            Some(utc("2024-06-12T00:00:00Z"))
        );
        assert_eq!(
            mapped.billing_issues_detected_at,
            Some(utc("2024-06-10T00:00:00Z"))
        );
        assert!(mapped.is_sandbox);
    }

    #[test]
    fn an_item_receipt_is_a_one_time_purchase_and_a_cancel_is_a_refund() {
        let ctx = MapContext {
            catalog: &catalog(),
            now: utc("2024-06-10T00:00:00Z"),
            purchase_id: "purchase-9".to_owned(),
            posted: None,
        };
        let receipt = receipt(json!({
            "itemId": "galaxy.coins", "itemType": "Item", "purchaseDate": "2024-06-01 01:02:03",
            "paymentAmount": "1.99", "currencyCode": "usd", "status": "cancel",
            "cancelDate": "2024-06-02 00:00:00", "countryCode": "FRA"
        }));
        let VerifiedPurchase::NonSubscription(mapped) = map_purchase(&receipt, None, &ctx).unwrap()
        else {
            panic!("expected a one-time purchase");
        };
        assert!(mapped.is_consumable);
        assert_eq!(mapped.refunded_at, Some(utc("2024-06-02T00:00:00Z")));
        assert_eq!(
            mapped.price,
            Some(Price {
                amount: 1.99,
                currency: "USD".to_owned(),
                tax: None
            })
        );
        assert_eq!(mapped.country_code.as_deref(), Some("FR"));
    }

    #[test]
    fn country_codes_map_both_ways() {
        assert_eq!(alpha2_of(Some("USA")), Some("US".to_owned()));
        assert_eq!(alpha2_of(Some("de")), Some("DE".to_owned()));
        assert_eq!(alpha2_of(Some("ZZZ")), None);
        assert_eq!(alpha2_of(None), None);
    }
}
