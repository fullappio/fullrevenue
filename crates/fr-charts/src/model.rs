//! Rows every chart is computed from, and the subscriptions built from the ledger, ported from
//! `packages/core/src/charts/model.ts`.
//!
//! The rows are already scoped to one project and one environment, with times in epoch
//! milliseconds. Nothing here reads a clock, a file or a network.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::periods::{PeriodFilter, offer_type_of};
use crate::time::{DAY, HOUR, mrr_factor};

/// A display-currency conversion: USD → display currency on a date (1 for USD).
pub type Fx = Arc<dyn Fn(i64) -> f64 + Send + Sync>;

/// The identity rate, what the TypeScript tests pass as `fx: () => 1`.
pub fn identity_fx() -> Fx {
    Arc::new(|_| 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxKind {
    Trial,
    Purchase,
    Renewal,
    OneTime,
    Refund,
    RefundReversal,
}

/// One row of the `transactions` ledger. `usd` is negative for refunds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartTx {
    pub id: String,
    pub customer_id: String,
    #[serde(default)]
    pub app_id: Option<String>,
    pub store: String,
    pub store_transaction_id: String,
    pub product_id: String,
    pub kind: TxKind,
    pub at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub usd: f64,
    #[serde(default)]
    pub country: Option<String>,
    /// The offering the SDK presented with the purchase, when known.
    #[serde(default)]
    pub offering: Option<String>,
    /// The store's commission rate for this transaction; the store's default when absent.
    #[serde(default)]
    pub commission: Option<f64>,
    /// `transactions.offer_type`: the offer the period was bought with.
    #[serde(default)]
    pub offer_type: Option<String>,
    /// The share of the gross price that is tax. 0 when absent.
    #[serde(default)]
    pub tax: Option<f64>,
}

impl ChartTx {
    pub fn new(
        id: impl Into<String>,
        customer_id: impl Into<String>,
        product_id: impl Into<String>,
        kind: TxKind,
        at: i64,
        usd: f64,
    ) -> Self {
        Self {
            id: id.into(),
            customer_id: customer_id.into(),
            app_id: None,
            store: "app_store".to_owned(),
            store_transaction_id: String::new(),
            product_id: product_id.into(),
            kind,
            at,
            expires_at: None,
            usd,
            country: None,
            offering: None,
            commission: None,
            offer_type: None,
            tax: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartCustomer {
    pub id: String,
    pub first_seen: i64,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,
    /// The customer's attribution (`customer_attribution`), by dimension.
    #[serde(default)]
    pub attribution: Option<HashMap<String, Option<String>>>,
    /// Custom attributes the project set (keys not starting with `$`).
    #[serde(default)]
    pub attributes: Option<HashMap<String, Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartProduct {
    #[serde(default)]
    pub app_id: Option<String>,
    pub store_identifier: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub duration: Option<String>,
}

/// The current state of one subscription chain (the `subscriptions` row).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSubState {
    pub customer_id: String,
    pub store: String,
    #[serde(default)]
    pub app_id: Option<String>,
    pub product_id: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
    pub auto_renew: bool,
    pub billing_issue: bool,
    #[serde(default)]
    pub grace_until: Option<i64>,
    pub family_shared: bool,
    #[serde(default)]
    pub offering: Option<String>,
    #[serde(default)]
    pub cancel_survey_reason: Option<String>,
    #[serde(default)]
    pub unsubscribe_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LifecycleType {
    Cancellation,
    Uncancellation,
    BillingIssue,
}

/// Lifecycle moments from the `events` table that the ledger does not hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartLifecycle {
    pub customer_id: String,
    pub store: String,
    pub product_id: String,
    #[serde(rename = "type")]
    pub kind: LifecycleType,
    pub at: i64,
}

/// A paywall, Customer Center or ad event the SDK posted to `/v1/events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSdkEvent {
    #[serde(default)]
    pub customer_id: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub at: i64,
    #[serde(default)]
    pub paywall_id: Option<String>,
    #[serde(default)]
    pub survey_option_id: Option<String>,
    #[serde(default)]
    pub revenue_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefundEventKind {
    Request,
    Granted,
    Declined,
    Reversed,
}

/// An Apple refund request or outcome, from store notifications.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartRefundEvent {
    pub transaction_id: String,
    pub kind: RefundEventKind,
    pub at: i64,
    #[serde(default)]
    pub app_id: Option<String>,
    pub store: String,
    #[serde(default)]
    pub customer_id: Option<String>,
    #[serde(default)]
    pub usd: Option<f64>,
    /// When the refunded transaction was bought: its money converts at that date's rate.
    #[serde(default)]
    pub purchased_at: Option<i64>,
}

/// One day with SDK activity (`activity` table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityDay {
    pub customer_id: String,
    pub day: i64,
}

/// The input every chart reads.
#[derive(Clone)]
pub struct ChartInput {
    pub now: i64,
    pub txs: Vec<ChartTx>,
    pub customers: Vec<ChartCustomer>,
    pub products: Vec<ChartProduct>,
    pub sub_states: Vec<ChartSubState>,
    pub lifecycle: Vec<ChartLifecycle>,
    pub sdk_events: Vec<ChartSdkEvent>,
    pub refund_events: Vec<ChartRefundEvent>,
    pub activity: Vec<ActivityDay>,
    /// USD → display currency multiplier on a date (1 for USD).
    pub fx: Fx,
    /// Renewal cycle and offer type filters (`periods.rs`).
    pub period_filters: Vec<PeriodFilter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChartInputData {
    now: i64,
    #[serde(default)]
    txs: Vec<ChartTx>,
    #[serde(default)]
    customers: Vec<ChartCustomer>,
    #[serde(default)]
    products: Vec<ChartProduct>,
    #[serde(default)]
    sub_states: Vec<ChartSubState>,
    #[serde(default)]
    lifecycle: Vec<ChartLifecycle>,
    #[serde(default)]
    sdk_events: Vec<ChartSdkEvent>,
    #[serde(default)]
    refund_events: Vec<ChartRefundEvent>,
    #[serde(default)]
    activity: Vec<ActivityDay>,
    #[serde(default)]
    period_filters: Vec<PeriodFilter>,
}

impl ChartInput {
    /// An input with no rows (the charts' measures without data).
    pub fn empty(now: i64) -> Self {
        Self {
            now,
            txs: Vec::new(),
            customers: Vec::new(),
            products: Vec::new(),
            sub_states: Vec::new(),
            lifecycle: Vec::new(),
            sdk_events: Vec::new(),
            refund_events: Vec::new(),
            activity: Vec::new(),
            fx: identity_fx(),
            period_filters: Vec::new(),
        }
    }
}

impl<'de> Deserialize<'de> for ChartInput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let data = ChartInputData::deserialize(deserializer)?;
        Ok(Self {
            now: data.now,
            txs: data.txs,
            customers: data.customers,
            products: data.products,
            sub_states: data.sub_states,
            lifecycle: data.lifecycle,
            sdk_events: data.sdk_events,
            refund_events: data.refund_events,
            activity: data.activity,
            fx: identity_fx(),
            period_filters: data.period_filters,
        })
    }
}

/// One paid or trial period of a subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct Period {
    pub start: i64,
    /// Effective end: expiry, cut short by a refund, extended by a grace period, or the moment a
    /// product change replaced it. `f64::INFINITY` when the ledger row has no expiry.
    pub end: f64,
    pub trial: bool,
    /// Price in the display currency at the purchase-date rate.
    pub money: f64,
    /// Monthly value in the display currency (0 for trials).
    pub monthly: f64,
    pub store_transaction_id: String,
    /// The offer the period was bought with (`periods.rs` `OFFER_LABEL` ids).
    pub offer_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    New,
    Resubscription,
    ProductChange,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    pub from: f64,
    pub to: f64,
}

/// A subscription the way RevenueCat's Charts v3 counts them: one product in one store and app for
/// one customer, from its first period until access lapses.
#[derive(Debug, Clone, PartialEq)]
pub struct Sub {
    pub id: String,
    pub customer_id: String,
    pub store: String,
    pub app_id: Option<String>,
    pub product_id: String,
    pub duration: Option<String>,
    pub offering: Option<String>,
    pub country: Option<String>,
    pub periods: Vec<Period>,
    pub start: i64,
    pub end: f64,
    /// First paid (non-trial) period start.
    pub paid_start: Option<i64>,
    pub trial_start: Option<i64>,
    pub trial_end: Option<i64>,
    pub origin: Origin,
    /// Index of the replaced subscription in the same vector, only on product changes.
    pub predecessor: Option<usize>,
    /// Set when a product change ended this subscription.
    pub replaced_at: Option<i64>,
    /// Billing-retry gaps the subscription recovered from: inactive in `[from, to)`.
    pub gaps: Vec<Gap>,
    /// Index of the chain's current state in `ChartInput::sub_states`, when this is the latest
    /// subscription of its chain.
    pub state: Option<usize>,
}

/// `chainKey`.
pub fn chain_key(x: &impl ChainKeyed) -> String {
    format!(
        "{}|{}|{}|{}",
        x.customer_id(),
        x.store(),
        x.app_id().unwrap_or(""),
        x.product_id()
    )
}

pub trait ChainKeyed {
    fn customer_id(&self) -> &str;
    fn store(&self) -> &str;
    fn app_id(&self) -> Option<&str>;
    fn product_id(&self) -> &str;
}

impl ChainKeyed for ChartTx {
    fn customer_id(&self) -> &str {
        &self.customer_id
    }
    fn store(&self) -> &str {
        &self.store
    }
    fn app_id(&self) -> Option<&str> {
        self.app_id.as_deref()
    }
    fn product_id(&self) -> &str {
        &self.product_id
    }
}

impl ChainKeyed for ChartSubState {
    fn customer_id(&self) -> &str {
        &self.customer_id
    }
    fn store(&self) -> &str {
        &self.store
    }
    fn app_id(&self) -> Option<&str> {
        self.app_id.as_deref()
    }
    fn product_id(&self) -> &str {
        &self.product_id
    }
}

impl ChainKeyed for Sub {
    fn customer_id(&self) -> &str {
        &self.customer_id
    }
    fn store(&self) -> &str {
        &self.store
    }
    fn app_id(&self) -> Option<&str> {
        self.app_id.as_deref()
    }
    fn product_id(&self) -> &str {
        &self.product_id
    }
}

fn tx_key(store: &str, id: &str) -> String {
    format!("{store}|{id}")
}

/// Refund time per store transaction, net of reversals: a reversed refund gives the period back.
pub fn refund_times(txs: &[ChartTx]) -> HashMap<String, i64> {
    let mut refunds: HashMap<String, Vec<i64>> = HashMap::new();
    let mut reversals: HashMap<String, i64> = HashMap::new();
    for t in txs {
        let k = tx_key(&t.store, &t.store_transaction_id);
        match t.kind {
            TxKind::Refund => refunds.entry(k).or_default().push(t.at),
            TxKind::RefundReversal => *reversals.entry(k).or_default() += 1,
            _ => {}
        }
    }
    let mut out = HashMap::new();
    for (k, at) in refunds {
        if at.len() as i64 > reversals.get(&k).copied().unwrap_or(0)
            && let Some(max) = at.into_iter().max()
        {
            out.insert(k, max);
        }
    }
    out
}

/// The purchase date of each store transaction (for converting its refund at that date's rate).
pub fn purchase_times(txs: &[ChartTx]) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for t in txs {
        if t.kind != TxKind::Refund && t.kind != TxKind::RefundReversal {
            out.insert(tx_key(&t.store, &t.store_transaction_id), t.at);
        }
    }
    out
}

/// Money of a ledger row in the display currency, at the rate of the purchase it belongs to.
pub fn money_of(t: &ChartTx, input: &ChartInput, purchases: &HashMap<String, i64>) -> f64 {
    let at = if t.kind == TxKind::Refund || t.kind == TxKind::RefundReversal {
        purchases
            .get(&tx_key(&t.store, &t.store_transaction_id))
            .copied()
            .unwrap_or(t.at)
    } else {
        t.at
    };
    t.usd * (input.fx)(at)
}

/// `productIndex`: products by app and identifier, with Google's `subscription:base_plan` also
/// reachable by its subscription id.
pub struct ProductIndex {
    by_app: HashMap<String, usize>,
    any: HashMap<String, usize>,
    products: Vec<ChartProduct>,
}

impl ProductIndex {
    pub fn new(products: &[ChartProduct]) -> Self {
        let mut by_app = HashMap::new();
        let mut any = HashMap::new();
        let mut add = |key: &str, index: usize, products: &[ChartProduct]| {
            let app_key = format!(
                "{}|{}",
                products[index].app_id.as_deref().unwrap_or(""),
                key
            );
            by_app.entry(app_key).or_insert(index);
            any.entry(key.to_owned()).or_insert(index);
        };
        for (i, p) in products.iter().enumerate() {
            add(&p.store_identifier, i, products);
        }
        for (i, p) in products.iter().enumerate() {
            if let Some((base, _)) = p.store_identifier.split_once(':') {
                add(base, i, products);
            }
        }
        Self {
            by_app,
            any,
            products: products.to_vec(),
        }
    }

    pub fn get(&self, app_id: Option<&str>, product_id: &str) -> Option<&ChartProduct> {
        let key = format!("{}|{}", app_id.unwrap_or(""), product_id);
        self.by_app
            .get(&key)
            .or_else(|| self.any.get(product_id))
            .map(|&i| &self.products[i])
    }
}

/// Excluded from every money and subscription measure: granted access and Family Sharing.
pub fn is_excluded_store(store: &str) -> bool {
    store == "promotional"
}

/// A small insertion-ordered map, so iteration order matches the JavaScript `Map`s the port
/// follows (subscription ids, product-change pairing, cohort order).
#[derive(Debug, Clone, Default)]
pub(crate) struct OrderedMap<V> {
    keys: Vec<String>,
    index: HashMap<String, usize>,
    values: Vec<V>,
}

impl<V> OrderedMap<V> {
    pub(crate) fn new() -> Self {
        Self {
            keys: Vec::new(),
            index: HashMap::new(),
            values: Vec::new(),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.values[i])
    }

    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.index.get(key).map(|&i| &mut self.values[i])
    }

    pub(crate) fn entry_or_insert_with(&mut self, key: &str, f: impl FnOnce() -> V) -> &mut V {
        if let Some(&i) = self.index.get(key) {
            return &mut self.values[i];
        }
        self.keys.push(key.to_owned());
        self.index.insert(key.to_owned(), self.values.len());
        self.values.push(f());
        self.values.last_mut().expect("just pushed")
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.keys.iter().map(String::as_str).zip(self.values.iter())
    }

    pub(crate) fn into_entries(self) -> impl Iterator<Item = (String, V)> {
        self.keys.into_iter().zip(self.values)
    }
}

struct Raw {
    tx: ChartTx,
    start: i64,
    end: f64,
}

/// Builds subscriptions from the ledger (see `prd/charts/PRD.md`, "How a subscription is built"):
/// periods from trial, purchase and renewal rows, cut by refunds; split into subscriptions at gaps
/// longer than an hour unless a billing issue explains the gap; the latest period extended by a
/// current grace period; product changes end the replaced subscription.
pub fn build_subscriptions(input: &ChartInput) -> Vec<Sub> {
    build_subscriptions_for(&input.txs, input)
}

/// Builds subscriptions from the given ledger rows (already scoped) and the input's states,
/// lifecycle and products.
pub fn build_subscriptions_for(txs: &[ChartTx], input: &ChartInput) -> Vec<Sub> {
    let product = ProductIndex::new(&input.products);
    let refunds = refund_times(txs);
    let mut states: HashMap<String, usize> = HashMap::new();
    for (i, s) in input.sub_states.iter().enumerate() {
        states.insert(chain_key(s), i);
    }
    let mut billing_issues: HashMap<String, Vec<i64>> = HashMap::new();
    for e in &input.lifecycle {
        if e.kind != LifecycleType::BillingIssue {
            continue;
        }
        let k = format!("{}|{}|{}", e.customer_id, e.store, e.product_id);
        billing_issues.entry(k).or_default().push(e.at);
    }

    // 1. Periods per chain.
    let mut chains: OrderedMap<Vec<Raw>> = OrderedMap::new();
    for t in txs {
        if !matches!(t.kind, TxKind::Trial | TxKind::Purchase | TxKind::Renewal) {
            continue;
        }
        if is_excluded_store(&t.store) {
            continue;
        }
        let k = chain_key(t);
        if states
            .get(&k)
            .is_some_and(|&i| input.sub_states[i].family_shared)
        {
            continue;
        }
        let mut end = t.expires_at.map(|e| e as f64).unwrap_or(f64::INFINITY);
        if let Some(&refunded_at) = refunds.get(&tx_key(&t.store, &t.store_transaction_id)) {
            end = end.min(refunded_at as f64);
        }
        let list = chains.entry_or_insert_with(&k, Vec::new);
        // The same store transaction can appear once per kind; keep the first.
        if !list
            .iter()
            .any(|r| r.tx.store_transaction_id == t.store_transaction_id && r.tx.kind == t.kind)
        {
            list.push(Raw {
                tx: t.clone(),
                start: t.at,
                end,
            });
        }
    }

    // 2. Split chains into subscriptions.
    let mut subs: Vec<Sub> = Vec::new();
    let mut n: usize = 0;
    for (k, mut raw) in chains.into_entries() {
        raw.sort_by_key(|a| a.start);
        let first = raw[0].tx.clone();
        let duration = product
            .get(first.app_id.as_deref(), &first.product_id)
            .and_then(|p| p.duration.clone());
        let factor_of = |r: &Raw| {
            mrr_factor(duration.as_deref()).unwrap_or_else(|| match r.tx.expires_at {
                Some(expires_at) => 30.0 * DAY as f64 / (DAY.max(expires_at - r.tx.at)) as f64,
                None => 0.0,
            })
        };
        let chain = raw;
        let mut cur: Option<usize> = None;
        let mut last_end = f64::NEG_INFINITY;
        for r in chain {
            let money = r.tx.usd * (input.fx)(r.tx.at);
            let trial = r.tx.kind == TxKind::Trial;
            let period = Period {
                start: r.start,
                end: (r.start as f64).max(r.end),
                trial,
                money: if trial { 0.0 } else { money },
                monthly: if trial { 0.0 } else { money * factor_of(&r) },
                store_transaction_id: r.tx.store_transaction_id.clone(),
                offer_type: offer_type_of(r.tx.kind, r.tx.offer_type.as_deref()),
            };
            let issue_key = format!("{}|{}|{}", first.customer_id, first.store, first.product_id);
            let explains_gap = || {
                billing_issues.get(&issue_key).is_some_and(|at| {
                    at.iter()
                        .any(|&x| x as f64 >= last_end - DAY as f64 && x as f64 <= r.start as f64)
                })
            };
            if let Some(ci) = cur {
                if r.start as f64 <= last_end + HOUR as f64 {
                    subs[ci].periods.push(period);
                } else if r.tx.kind == TxKind::Renewal
                    && r.start as f64 - last_end <= 60.0 * DAY as f64
                    && explains_gap()
                {
                    subs[ci].gaps.push(Gap {
                        from: last_end,
                        to: r.start as f64,
                    });
                    subs[ci].periods.push(period);
                } else {
                    let sub = new_sub(&format!("{k}#{n}"), &first, duration.clone(), &r, period);
                    n += 1;
                    subs.push(sub);
                    cur = Some(subs.len() - 1);
                }
            } else {
                let sub = new_sub(&format!("{k}#{n}"), &first, duration.clone(), &r, period);
                n += 1;
                subs.push(sub);
                cur = Some(subs.len() - 1);
            }
            let end = subs[cur.expect("chain has a subscription")]
                .periods
                .last()
                .expect("just pushed")
                .end;
            last_end = last_end.max(end);
        }
    }

    // 3. Grace period on each chain's latest subscription; derived fields.
    let mut latest: OrderedMap<usize> = OrderedMap::new();
    for (i, s) in subs.iter().enumerate() {
        let k = chain_key(s);
        match latest.get(&k).copied() {
            Some(l) if subs[l].start < s.start => {
                *latest.get_mut(&k).expect("just read") = i;
            }
            Some(_) => {}
            None => {
                latest.entry_or_insert_with(&k, || i);
            }
        }
    }
    let latest_entries: Vec<(String, usize)> =
        latest.iter().map(|(k, &v)| (k.to_owned(), v)).collect();
    for (k, si) in latest_entries {
        let st = states.get(&k).copied();
        subs[si].state = st;
        if let Some(state) = st.map(|i| &input.sub_states[i])
            && let Some(g) = state.grace_until
        {
            let last = subs[si]
                .periods
                .last_mut()
                .expect("subscription has periods");
            let anchor = state.expires_at.map(|e| e as f64).unwrap_or(last.end);
            if g != 0 && g as f64 > last.end && last.end >= anchor - HOUR as f64 {
                last.end = g as f64;
            }
        }
    }
    for s in &mut subs {
        finish(s);
    }

    // 4. Product changes within a customer's store and app; then resubscriptions.
    let mut by_customer_app: OrderedMap<Vec<usize>> = OrderedMap::new();
    for (i, s) in subs.iter().enumerate() {
        let k = format!(
            "{}|{}|{}",
            s.customer_id,
            s.store,
            s.app_id.as_deref().unwrap_or("")
        );
        by_customer_app.entry_or_insert_with(&k, Vec::new).push(i);
    }
    for (_, list_ref) in by_customer_app.iter() {
        let list = list_ref.clone();
        for i in 1..list.len() {
            let si = list[i];
            let mut candidates: Vec<usize> = list[..i]
                .iter()
                .copied()
                .filter(|&pi| {
                    subs[pi].product_id != subs[si].product_id
                        && subs[pi].start < subs[si].start
                        && subs[pi].end >= subs[si].start as f64 - HOUR as f64
                })
                .collect();
            candidates.sort_by(|&a, &b| subs[b].end.total_cmp(&subs[a].end));
            let Some(prev) = candidates.first().copied() else {
                continue;
            };
            subs[si].origin = Origin::ProductChange;
            subs[si].predecessor = Some(prev);
            if subs[prev].end > subs[si].start as f64 {
                subs[prev].replaced_at = Some(subs[si].start);
                let cut = subs[si].start as f64;
                subs[prev].periods.retain(|p| (p.start as f64) < cut);
                for p in &mut subs[prev].periods {
                    p.end = p.end.min(cut);
                }
                finish(&mut subs[prev]);
            } else {
                subs[prev].replaced_at = Some(subs[prev].end as i64);
            }
        }
    }
    let mut by_customer: OrderedMap<Vec<usize>> = OrderedMap::new();
    for (i, s) in subs.iter().enumerate() {
        by_customer
            .entry_or_insert_with(&s.customer_id, Vec::new)
            .push(i);
    }
    for (_, list_ref) in by_customer.iter() {
        let list = list_ref.clone();
        for &si in &list {
            if subs[si].origin != Origin::New {
                continue;
            }
            let hit = list.iter().any(|&oi| {
                let o = &subs[oi];
                oi != si
                    && o.paid_start.is_some()
                    && o.end <= subs[si].start as f64 + HOUR as f64
                    && o.start < subs[si].start
            });
            if hit {
                subs[si].origin = Origin::Resubscription;
            }
        }
    }
    subs
}

fn new_sub(id: &str, first: &ChartTx, duration: Option<String>, r: &Raw, period: Period) -> Sub {
    Sub {
        id: id.to_owned(),
        customer_id: first.customer_id.clone(),
        store: first.store.clone(),
        app_id: first.app_id.clone(),
        product_id: first.product_id.clone(),
        duration,
        offering: r.tx.offering.clone(),
        country: r.tx.country.clone(),
        periods: vec![period],
        start: r.start,
        end: 0.0,
        paid_start: None,
        trial_start: None,
        trial_end: None,
        origin: Origin::New,
        predecessor: None,
        replaced_at: None,
        gaps: Vec::new(),
        state: None,
    }
}

fn finish(s: &mut Sub) {
    s.end = s
        .periods
        .iter()
        .map(|p| p.end)
        .fold(f64::NEG_INFINITY, f64::max);
    s.paid_start = s
        .periods
        .iter()
        .find(|p| !p.trial && p.end > p.start as f64)
        .map(|p| p.start);
    let first = s.periods.first().expect("subscription has periods");
    if first.trial {
        s.trial_start = Some(first.start);
        s.trial_end = Some(first.end as i64);
    } else {
        s.trial_start = None;
        s.trial_end = None;
    }
}

/// The paid period that gives access at `t`, if any.
pub fn paid_at(s: &Sub, t: i64) -> Option<&Period> {
    if t < s.start || t as f64 >= s.end {
        return None;
    }
    s.periods
        .iter()
        .find(|p| !p.trial && p.start <= t && (t as f64) < p.end)
}

pub fn trial_at(s: &Sub, t: i64) -> Option<&Period> {
    if t < s.start || t as f64 >= s.end {
        return None;
    }
    s.periods
        .iter()
        .find(|p| p.trial && p.start <= t && (t as f64) < p.end)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveType {
    New,
    TrialConversion,
    Resubscription,
    ProductChange,
    Churn,
    Replaced,
    Lapse,
    Recovery,
    Reprice,
}

/// One change in a subscription's paid state or monthly value.
#[derive(Debug, Clone, PartialEq)]
pub struct SubMove {
    pub at: i64,
    /// Index of the subscription in `build_subscriptions`.
    pub sub: usize,
    pub kind: MoveType,
    /// Change in monthly value (display currency): positive for starts, negative for ends.
    pub mrr: f64,
    /// +1 for a paid start or recovery, −1 for an end or lapse, 0 for a reprice.
    pub actives: i64,
    /// Product change from a subscription that was paid at the moment of the change.
    pub paid_to_paid: bool,
    /// Index of the period the move starts, ends or reprices.
    pub period: usize,
}

/// Every paid start, end, lapse, recovery and price change, for the movement and churn charts.
/// Only moves up to `now`.
pub fn sub_moves(subs: &[Sub], now: i64) -> Vec<SubMove> {
    let mut out = Vec::new();
    for (si, s) in subs.iter().enumerate() {
        let paid: Vec<usize> = s
            .periods
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.trial && p.end > p.start as f64)
            .map(|(i, _)| i)
            .collect();
        if paid.is_empty() {
            continue;
        }
        let first = paid[0];
        let pred_paid = match s.predecessor {
            Some(pi) => {
                let pred = &subs[pi];
                if paid_at(pred, s.start - 1).is_some() {
                    true
                } else if pred.end >= s.start as f64 - HOUR as f64 {
                    pred.periods.iter().rev().any(|p| !p.trial)
                } else {
                    false
                }
            }
            None => false,
        };
        let kind = if s.origin == Origin::Resubscription {
            MoveType::Resubscription
        } else if s.origin == Origin::ProductChange {
            MoveType::ProductChange
        } else if s.trial_start.is_some() {
            MoveType::TrialConversion
        } else {
            MoveType::New
        };
        let p0 = &s.periods[first];
        if p0.start <= now {
            out.push(SubMove {
                at: p0.start,
                sub: si,
                kind,
                mrr: p0.monthly,
                actives: 1,
                paid_to_paid: s.origin == Origin::ProductChange && pred_paid && p0.start == s.start,
                period: first,
            });
        }
        // Walk the paid timeline: price changes between touching periods, lapses at gaps, the final
        // end.
        let mut prev = first;
        for &pi in &paid[1..] {
            let p = &s.periods[pi];
            if p.start > now {
                break;
            }
            let prev_end = s.periods[prev].end;
            let gap = s.gaps.iter().any(|g| g.to == p.start as f64);
            if gap || p.start as f64 > prev_end + HOUR as f64 {
                if prev_end <= now as f64 {
                    out.push(SubMove {
                        at: prev_end as i64,
                        sub: si,
                        kind: MoveType::Lapse,
                        mrr: -s.periods[prev].monthly,
                        actives: -1,
                        paid_to_paid: false,
                        period: prev,
                    });
                }
                out.push(SubMove {
                    at: p.start,
                    sub: si,
                    kind: MoveType::Recovery,
                    mrr: p.monthly,
                    actives: 1,
                    paid_to_paid: false,
                    period: pi,
                });
            } else if (p.monthly - s.periods[prev].monthly).abs() > 1e-9 {
                out.push(SubMove {
                    at: p.start,
                    sub: si,
                    kind: MoveType::Reprice,
                    mrr: p.monthly - s.periods[prev].monthly,
                    actives: 0,
                    paid_to_paid: false,
                    period: pi,
                });
            }
            prev = pi;
        }
        let last = *paid.last().expect("paid is not empty");
        let last_end = s.periods[last].end;
        if last_end <= now as f64 && last_end == s.end {
            out.push(SubMove {
                at: last_end as i64,
                sub: si,
                kind: if s.replaced_at.is_some() && s.replaced_at.map(|r| r as f64) == Some(s.end) {
                    MoveType::Replaced
                } else {
                    MoveType::Churn
                },
                mrr: -s.periods[last].monthly,
                actives: -1,
                paid_to_paid: false,
                period: last,
            });
        }
    }
    out
}
