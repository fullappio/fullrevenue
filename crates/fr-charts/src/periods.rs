//! Period dimensions — the renewal cycle and the offer type of the paid period or trial a measure
//! comes from — ported from `packages/core/src/charts/periods.ts`.
//!
//! Unlike other dimensions they are not a property of a ledger row alone: the cycle is the period's
//! place in its built subscription. Charts therefore build subscriptions from the whole ledger and
//! keep only the periods, moves and transactions whose tags match.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::{ChartTx, Sub, TxKind};

pub const RENEWAL_CYCLE: &str = "subscription_renewal_cycle_group";
pub const OFFER_TYPE: &str = "offer_type";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeriodDim {
    #[serde(rename = "subscription_renewal_cycle_group")]
    RenewalCycle,
    #[serde(rename = "offer_type")]
    OfferType,
}

impl PeriodDim {
    pub const fn as_str(self) -> &'static str {
        match self {
            PeriodDim::RenewalCycle => RENEWAL_CYCLE,
            PeriodDim::OfferType => OFFER_TYPE,
        }
    }
}

impl std::str::FromStr for PeriodDim {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            RENEWAL_CYCLE => Ok(PeriodDim::RenewalCycle),
            OFFER_TYPE => Ok(PeriodDim::OfferType),
            _ => Err(()),
        }
    }
}

pub fn is_period_dim(d: &str) -> Option<PeriodDim> {
    d.parse().ok()
}

/// Renewal cycle values: a trial is not a cycle; cycle 1 is the subscription's first paid period.
pub fn cycle_label(v: &str) -> Option<&'static str> {
    match v {
        "trial" => Some("Trial"),
        "cycle_1" => Some("Cycle 1"),
        "cycle_2" => Some("Cycle 2"),
        "cycle_3" => Some("Cycle 3"),
        "cycle_4" => Some("Cycle 4"),
        "cycle_5_plus" => Some("Cycle 5+"),
        "" => Some("Non-subscription"),
        _ => None,
    }
}

/// Offer type values. Win-back is Apple's offer type 4.
pub fn offer_label(v: &str) -> Option<&'static str> {
    match v {
        "free_trial" => Some("Free trial"),
        "introductory" => Some("Introductory price"),
        "promotional" => Some("Promotional offer"),
        "offer_code" => Some("Offer code"),
        "win_back" => Some("Win-back offer"),
        "no_offer" => Some("No offer"),
        _ => None,
    }
}

pub fn period_dim_label(dim: PeriodDim, v: &str) -> String {
    match dim {
        PeriodDim::RenewalCycle => cycle_label(v),
        PeriodDim::OfferType => offer_label(v),
    }
    .unwrap_or(v)
    .to_owned()
}

pub fn cycle_id(paid_index: usize) -> String {
    if paid_index >= 5 {
        "cycle_5_plus".to_owned()
    } else {
        format!("cycle_{paid_index}")
    }
}

/// The offer type of a ledger row, from the `transactions.offer_type` the store mappers write: a
/// trial row is always a free trial; Google's offers that are neither a free trial nor an
/// introductory price ("unspecified") count as promotional offers; anything else is "no offer".
pub fn offer_type_of(kind: TxKind, raw: Option<&str>) -> String {
    if kind == TxKind::Trial {
        return "free_trial".to_owned();
    }
    match raw {
        Some(v @ ("introductory" | "promotional" | "offer_code" | "win_back")) => v.to_owned(),
        Some("unspecified") => "promotional".to_owned(),
        _ => "no_offer".to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PeriodTag {
    pub cycle: String,
    pub offer: String,
}

/// One filter on a period dimension (`ChartInput.periodFilters`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodFilter {
    pub name: PeriodDim,
    pub values: Vec<String>,
    #[serde(default)]
    pub exclude: bool,
}

fn key(store: &str, store_transaction_id: &str, trial: bool) -> String {
    format!(
        "{store}|{store_transaction_id}|{}",
        if trial { 1 } else { 0 }
    )
}

/// The tags of every period of the built subscriptions, by period (subscription index, period
/// index) and by store transaction.
#[derive(Debug, Clone, Default)]
pub struct PeriodTags {
    pub by_period: Vec<Vec<PeriodTag>>,
    pub by_tx: HashMap<String, PeriodTag>,
}

pub fn period_tags(subs: &[Sub]) -> PeriodTags {
    let mut by_period = Vec::with_capacity(subs.len());
    let mut by_tx = HashMap::new();
    for s in subs {
        let mut paid = 0_usize;
        let mut tags = Vec::with_capacity(s.periods.len());
        for p in &s.periods {
            let tag = PeriodTag {
                cycle: if p.trial {
                    "trial".to_owned()
                } else {
                    paid += 1;
                    cycle_id(paid)
                },
                offer: p.offer_type.clone(),
            };
            by_tx.insert(key(&s.store, &p.store_transaction_id, p.trial), tag.clone());
            tags.push(tag);
        }
        by_period.push(tags);
    }
    PeriodTags { by_period, by_tx }
}

/// The tag of a ledger row: its period's, a refund's or reversal's the refunded period's. A one-time
/// purchase (or a row whose period a product change cut away) has no renewal cycle ("") and its own
/// offer type.
pub fn tx_tag(tags: &PeriodTags, t: &ChartTx) -> PeriodTag {
    let own = match t.kind {
        TxKind::Trial => tags
            .by_tx
            .get(&key(&t.store, &t.store_transaction_id, true)),
        TxKind::Refund | TxKind::RefundReversal => tags
            .by_tx
            .get(&key(&t.store, &t.store_transaction_id, false))
            .or_else(|| {
                tags.by_tx
                    .get(&key(&t.store, &t.store_transaction_id, true))
            }),
        TxKind::OneTime => None,
        _ => tags
            .by_tx
            .get(&key(&t.store, &t.store_transaction_id, false)),
    };
    own.cloned().unwrap_or_else(|| PeriodTag {
        cycle: String::new(),
        offer: offer_type_of(t.kind, t.offer_type.as_deref()),
    })
}

pub fn tag_value(tag: &PeriodTag, dim: PeriodDim) -> &str {
    match dim {
        PeriodDim::RenewalCycle => &tag.cycle,
        PeriodDim::OfferType => &tag.offer,
    }
}

/// Ad revenue (Revenue chart) belongs to no period: no renewal cycle and no offer.
pub fn ad_revenue_tag() -> PeriodTag {
    PeriodTag {
        cycle: String::new(),
        offer: "no_offer".to_owned(),
    }
}
