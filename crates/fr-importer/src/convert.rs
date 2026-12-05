//! Turns one RevenueCat customer into the FullRevenue import payload, ported from
//! `packages/importer/src/convert.ts`. Pure: no I/O, no clock.
//!
//! The mapping keeps what the SDK's existing user needs on day one: the same product identifiers,
//! store transaction ids, purchase tokens, entitlement lookup keys, prices and expiry dates. A
//! subscription whose product is not in the imported catalog is skipped with a problem, never
//! guessed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::revenuecat::{
    RcAttribute, RcCustomer, RcMoney, RcPurchase, RcSubscription, RcTransaction,
};
use crate::state::{CatalogMap, Problem, ProblemKind};

/// The stores FullRevenue records. Anything else becomes `external`.
pub const STORES: &[&str] = &[
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "stripe",
    "rc_billing",
    "promotional",
    "external",
    "paddle",
    "test_store",
    "roku",
    "galaxy",
];

/// `POST /v2/projects/{id}/import/customers` takes one customer of this shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportCustomer {
    pub id: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seen_at: Option<i64>,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub last_seen_app_version: Option<String>,
    #[serde(default)]
    pub last_seen_country: Option<String>,
    #[serde(default)]
    pub last_seen_platform: Option<String>,
    #[serde(default)]
    pub attributes: Vec<ImportAttribute>,
    #[serde(default)]
    pub subscriptions: Vec<ImportSubscription>,
    #[serde(default)]
    pub purchases: Vec<ImportPurchase>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportAttribute {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportPrice {
    pub amount: f64,
    pub currency: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportSubscription {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    pub store: String,
    pub product_identifier: String,
    pub environment: String,
    pub ownership: String,
    pub starts_at: i64,
    pub current_period_starts_at: i64,
    pub current_period_ends_at: Option<i64>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_renewal_status: Option<String>,
    pub store_subscription_identifier: String,
    #[serde(default)]
    pub original_transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_token: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub price: Option<ImportPrice>,
    #[serde(default)]
    pub total_revenue_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_period_expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entitlement_lookup_keys: Option<Vec<String>>,
    #[serde(default)]
    pub transactions: Vec<ImportTransaction>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportTransaction {
    pub id: String,
    pub purchased_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub revenue_usd: Option<f64>,
    #[serde(default)]
    pub price: Option<ImportPrice>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportPurchase {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    pub store: String,
    pub product_identifier: String,
    pub environment: String,
    pub purchased_at: i64,
    pub store_purchase_identifier: String,
    /// `owned` or `refunded`.
    pub status: String,
    pub consumable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<ImportPrice>,
    #[serde(default)]
    pub revenue_usd: Option<f64>,
    #[serde(default)]
    pub country: Option<String>,
}

/// Everything the importer fetched about one RevenueCat customer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RcCustomerBundle {
    pub customer: RcCustomer,
    pub aliases: Vec<String>,
    pub attributes: Vec<RcAttribute>,
    pub subscriptions: Vec<RcSubscription>,
    pub purchases: Vec<RcPurchase>,
}

/// Google purchase tokens from a RevenueCat support export: by order id, or by app user id plus
/// product id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TokenBook {
    pub by_order: BTreeMap<String, String>,
    pub by_user_product: BTreeMap<String, String>,
}

impl RcCustomerBundle {
    /// Sets the subscriptions (tests and snapshots build bundles field by field).
    pub fn with_subscriptions(mut self, subscriptions: Vec<RcSubscription>) -> Self {
        self.subscriptions = subscriptions;
        self
    }
}

impl TokenBook {
    pub fn is_empty(&self) -> bool {
        self.by_order.is_empty() && self.by_user_product.is_empty()
    }

    fn by_order(&self, order: Option<&str>) -> Option<&String> {
        order.and_then(|o| self.by_order.get(o))
    }

    fn by_user(&self, ids: &[String], product: &str) -> Option<&String> {
        let base = product.split(':').next().unwrap_or(product);
        for id in ids {
            if let Some(t) = self.by_user_product.get(&format!("{id}|{product}")) {
                return Some(t);
            }
            if let Some(t) = self.by_user_product.get(&format!("{id}|{base}")) {
                return Some(t);
            }
        }
        None
    }
}

/// What the mapping produced.
#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub customer: ImportCustomer,
    pub problems: Vec<Problem>,
    /// Google Play subscriptions that need their purchase token looked up later.
    pub google_without_token: u64,
}

/// The order id of a Google subscription without its renewal suffix (`GPA.1-2-3-4..2` →
/// `GPA.1-2-3-4`).
pub fn base_order_id(order_id: &str) -> &str {
    if let Some(pos) = order_id.rfind("..") {
        let suffix = &order_id[pos + 2..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
            return &order_id[..pos];
        }
    }
    order_id
}

fn money(m: Option<&RcMoney>) -> Option<ImportPrice> {
    m.map(|m| ImportPrice {
        amount: m.gross,
        currency: m.currency.clone(),
    })
}

fn problem(kind: ProblemKind, message: impl Into<String>) -> Problem {
    Problem {
        kind,
        message: message.into(),
    }
}

/// Maps one customer. Unknown products are skipped with a problem; the customer's other rows
/// still import.
pub fn to_import_customer(
    bundle: &RcCustomerBundle,
    map: &CatalogMap,
    tokens: Option<&TokenBook>,
) -> Conversion {
    let mut problems = Vec::new();
    let mut google_without_token = 0u64;
    let customer = &bundle.customer;
    let active_until: BTreeMap<&str, Option<i64>> = customer
        .active_entitlements
        .as_ref()
        .map(|l| {
            l.items
                .iter()
                .map(|e| (e.entitlement_id.as_str(), e.expires_at))
                .collect()
        })
        .unwrap_or_default();
    let ids: Vec<String> = std::iter::once(customer.id.clone())
        .chain(bundle.aliases.iter().cloned())
        .collect();

    let mut subscriptions = Vec::new();
    for subscription in &bundle.subscriptions {
        let mut store = if STORES.contains(&subscription.store.as_str()) {
            subscription.store.clone()
        } else {
            problems.push(problem(
                ProblemKind::Note,
                format!(
                    "Subscription {} ({}) is from store \"{}\", imported as \"external\".",
                    subscription.id, customer.id, subscription.store
                ),
            ));
            "external".to_string()
        };
        let entitlement_keys: Vec<String> = subscription
            .entitlements
            .as_ref()
            .map(|l| {
                l.items
                    .iter()
                    .filter_map(|e| {
                        if !e.lookup_key.is_empty() {
                            Some(e.lookup_key.clone())
                        } else {
                            map.entitlements.get(&e.id).map(|m| m.lookup_key.clone())
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let product_id = subscription.product_id.as_deref().filter(|p| !p.is_empty());
        let (product, app_id) = if store == "promotional" || product_id.is_none() {
            let Some(first) = entitlement_keys.first() else {
                problems.push(problem(
                    ProblemKind::Skipped,
                    format!(
                        "Subscription {} ({}) has no product and no entitlement.",
                        subscription.id, customer.id
                    ),
                ));
                continue;
            };
            store = "promotional".to_string();
            (format!("rc_promo_{first}_custom"), None)
        } else {
            let Some(product) = map.products.get(product_id.unwrap_or_default()) else {
                problems.push(problem(
                    ProblemKind::Skipped,
                    format!(
                        "Subscription {} ({}) is for product {}, which is not in the imported catalog.",
                        subscription.id,
                        customer.id,
                        product_id.unwrap_or_default()
                    ),
                ));
                continue;
            };
            (product.store_identifier.clone(), product.app_id.clone())
        };
        if store == "rc_billing" {
            problems.push(problem(
                ProblemKind::Note,
                format!("Subscription {} ({}) is billed by RevenueCat Billing: access is imported, but renewals stay with RevenueCat.", subscription.id, customer.id),
            ));
        }
        let mut transactions: Vec<&RcTransaction> = subscription.transactions.iter().collect();
        transactions.sort_by_key(|t| t.purchased_at);
        let last = transactions.last().copied();
        let local_price = last.and_then(|t| money(t.revenue_in_local_currency.as_ref()));
        let mut original_transaction_id = None;
        if store == "app_store" || store == "mac_app_store" {
            original_transaction_id = transactions.first().map(|t| t.id.clone());
        }
        if store == "play_store" {
            original_transaction_id = Some(
                transactions
                    .first()
                    .map(|t| t.id.as_str())
                    .unwrap_or(subscription.store_subscription_identifier.as_str())
                    .to_string(),
            );
            if let Some(original) = &original_transaction_id {
                original_transaction_id = Some(base_order_id(original).to_string());
            }
        }
        let mut purchase_token = None;
        if store == "play_store"
            && let Some(book) = tokens
        {
            purchase_token = book
                .by_order(Some(subscription.store_subscription_identifier.as_str()))
                .or_else(|| book.by_order(original_transaction_id.as_deref()))
                .cloned()
                .or_else(|| book.by_user(&ids, &product).cloned());
        }
        // In a grace period the entitlement runs past the period end; RevenueCat reports that end on the entitlement and the transaction.
        let grace_period_expires_at = if subscription.status == "in_grace_period" {
            let from_entitlements = subscription
                .entitlements
                .as_ref()
                .map(|l| {
                    l.items
                        .iter()
                        .filter_map(|e| active_until.get(e.id.as_str()).copied().flatten())
                        .collect::<Vec<i64>>()
                })
                .unwrap_or_default();
            let from_transactions: Vec<i64> = transactions
                .iter()
                .map(|t| t.effective_expiration_date.unwrap_or(0))
                .collect();
            let best = from_entitlements
                .iter()
                .chain(from_transactions.iter())
                .copied()
                .max()
                .unwrap_or(0)
                .max(0);
            (best > subscription.current_period_ends_at.unwrap_or(0)).then_some(best)
        } else {
            None
        };
        subscriptions.push(ImportSubscription {
            source_id: Some(subscription.id.clone()),
            app_id,
            store: store.clone(),
            product_identifier: product.clone(),
            environment: if subscription.environment.is_empty() {
                "production".into()
            } else {
                subscription.environment.clone()
            },
            ownership: subscription
                .ownership
                .clone()
                .unwrap_or_else(|| "purchased".into()),
            starts_at: subscription.starts_at,
            current_period_starts_at: subscription.current_period_starts_at,
            current_period_ends_at: subscription.current_period_ends_at,
            status: subscription.status.clone(),
            auto_renewal_status: subscription.auto_renewal_status.clone(),
            store_subscription_identifier: subscription.store_subscription_identifier.clone(),
            original_transaction_id,
            purchase_token: purchase_token.clone(),
            country: subscription.country.clone(),
            price: local_price,
            total_revenue_usd: subscription.total_revenue_in_usd.as_ref().map(|m| m.gross),
            grace_period_expires_at,
            entitlement_lookup_keys: (store == "promotional").then(|| entitlement_keys.clone()),
            transactions: transactions
                .iter()
                .map(|t| ImportTransaction {
                    id: t.id.clone(),
                    purchased_at: t.purchased_at,
                    expires_at: t.expiration_date,
                    revenue_usd: t.revenue_in_usd.as_ref().map(|m| m.gross),
                    price: money(t.revenue_in_local_currency.as_ref()),
                })
                .collect(),
        });
        if store == "play_store" && purchase_token.is_none() {
            google_without_token += 1;
        }
    }

    let mut purchases = Vec::new();
    for purchase in &bundle.purchases {
        let Some(product) = map.products.get(&purchase.product_id) else {
            problems.push(problem(
                ProblemKind::Skipped,
                format!(
                    "Purchase {} ({}) is for product {}, which is not in the imported catalog.",
                    purchase.id, customer.id, purchase.product_id
                ),
            ));
            continue;
        };
        if purchase.quantity.unwrap_or(1) > 1 {
            problems.push(problem(
                ProblemKind::Note,
                format!(
                    "Purchase {} ({}) has quantity {}; FullRevenue records one purchase.",
                    purchase.id,
                    customer.id,
                    purchase.quantity.unwrap_or(1)
                ),
            ));
        }
        purchases.push(ImportPurchase {
            source_id: Some(purchase.id.clone()),
            app_id: product.app_id.clone(),
            store: if STORES.contains(&purchase.store.as_str()) {
                purchase.store.clone()
            } else {
                "external".into()
            },
            product_identifier: product.store_identifier.clone(),
            environment: if purchase.environment.is_empty() {
                "production".into()
            } else {
                purchase.environment.clone()
            },
            purchased_at: purchase.purchased_at,
            store_purchase_identifier: purchase.store_purchase_identifier.clone(),
            status: if purchase.status == "refunded" {
                "refunded".into()
            } else {
                "owned".into()
            },
            consumable: product.product_type == "consumable",
            price: None,
            revenue_usd: purchase.revenue_in_usd.as_ref().map(|m| m.gross),
            country: purchase.country.clone(),
        });
    }

    let attributes = bundle
        .attributes
        .iter()
        .filter_map(|a| {
            a.value.as_ref().map(|value| ImportAttribute {
                name: a.name.clone(),
                value: value.clone(),
                updated_at: a.updated_at,
            })
        })
        .collect();
    let customer = ImportCustomer {
        id: customer.id.clone(),
        aliases: bundle
            .aliases
            .iter()
            .filter(|a| **a != customer.id)
            .cloned()
            .collect(),
        first_seen_at: customer.first_seen_at,
        last_seen_at: customer.last_seen_at,
        last_seen_app_version: customer.last_seen_app_version.clone(),
        last_seen_country: customer.last_seen_country.clone(),
        last_seen_platform: customer.last_seen_platform.clone(),
        attributes,
        subscriptions,
        purchases,
    };
    Conversion {
        customer,
        problems,
        google_without_token,
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq)]
pub enum TokenCsvError {
    #[error("The token CSV needs a purchase_token (or token) column.")]
    MissingTokenColumn,
}

/// Reads a CSV of Google purchase tokens (RevenueCat's support export or your own records).
/// Columns, in any order: `purchase_token` (or `token`), plus `order_id`, or `app_user_id` and
/// `product_id`.
pub fn parse_token_csv(text: &str) -> Result<TokenBook, TokenCsvError> {
    let mut book = TokenBook::default();
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    let Some(first) = lines.first() else {
        return Ok(book);
    };
    let split = |line: &str| -> Vec<String> {
        line.split([',', ';', '\t'])
            .map(|x| x.trim().trim_matches('"').to_string())
            .collect()
    };
    let head: Vec<String> = split(first).into_iter().map(|h| h.to_lowercase()).collect();
    let column = |names: &[&str]| head.iter().position(|h| names.contains(&h.as_str()));
    let Some(token_column) = column(&["purchase_token", "token", "fetch_token"]) else {
        return Err(TokenCsvError::MissingTokenColumn);
    };
    let order_column = column(&[
        "order_id",
        "orderid",
        "store_transaction_id",
        "store_subscription_identifier",
    ]);
    let user_column = column(&["app_user_id", "rc_original_app_user_id", "customer_id"]);
    let product_column = column(&["product_id", "product_identifier"]);
    for line in &lines[1..] {
        let values = split(line);
        let Some(token) = values.get(token_column).filter(|t| !t.is_empty()) else {
            continue;
        };
        if let Some(order) = order_column
            .and_then(|c| values.get(c))
            .filter(|o| !o.is_empty())
        {
            book.by_order.insert(order.clone(), token.clone());
            book.by_order
                .insert(base_order_id(order).to_string(), token.clone());
        }
        if let (Some(user), Some(product)) = (
            user_column
                .and_then(|c| values.get(c))
                .filter(|u| !u.is_empty()),
            product_column
                .and_then(|c| values.get(c))
                .filter(|p| !p.is_empty()),
        ) {
            book.by_user_product
                .insert(format!("{user}|{product}"), token.clone());
        }
    }
    Ok(book)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revenuecat::{RcActiveEntitlement, RcEntitlement, RcList};
    use crate::state::{MappedKey, MappedProduct};

    fn map() -> CatalogMap {
        let mut map = CatalogMap::new();
        map.products.insert(
            "prod_m".into(),
            MappedProduct {
                id: Some("p1".into()),
                store_identifier: "pro_monthly".into(),
                app_id: Some("app_ios".into()),
                rc_app_id: "a1".into(),
                product_type: "subscription".into(),
            },
        );
        map.products.insert(
            "prod_g".into(),
            MappedProduct {
                id: Some("p3".into()),
                store_identifier: "pro:monthly".into(),
                app_id: Some("app_play".into()),
                rc_app_id: "a2".into(),
                product_type: "subscription".into(),
            },
        );
        map.entitlements.insert(
            "entl_extra".into(),
            MappedKey {
                id: Some("e1".into()),
                lookup_key: "extra".into(),
            },
        );
        map
    }

    fn eur(gross: f64) -> RcMoney {
        RcMoney {
            currency: "EUR".into(),
            gross,
            ..RcMoney::default()
        }
    }

    fn base(id: &str) -> RcSubscription {
        RcSubscription {
            id: id.into(),
            starts_at: 1,
            current_period_starts_at: 100,
            auto_renewal_status: Some("will_renew".into()),
            environment: "production".into(),
            ownership: Some("purchased".into()),
            gives_access: true,
            ..RcSubscription::default()
        }
    }

    fn bundle(customer: RcCustomer) -> RcCustomerBundle {
        RcCustomerBundle {
            customer,
            ..RcCustomerBundle::default()
        }
    }

    #[test]
    fn apple_chains_key_on_their_first_transaction_take_grace_from_the_entitlement_and_keep_local_prices()
     {
        let mut sub = base("sub1");
        sub.product_id = Some("prod_m".into());
        sub.current_period_ends_at = Some(500);
        sub.status = "in_grace_period".into();
        sub.store = "app_store".into();
        sub.store_subscription_identifier = "t3".into();
        sub.entitlements = Some(RcList::new(vec![RcEntitlement {
            id: "entl_pro".into(),
            lookup_key: "pro".into(),
            display_name: "Pro".into(),
            ..RcEntitlement::default()
        }]));
        sub.transactions = vec![
            RcTransaction {
                id: "t3".into(),
                purchased_at: 100,
                product_store_identifier: "pro_monthly".into(),
                revenue_in_local_currency: Some(eur(8.99)),
                ..RcTransaction::default()
            },
            RcTransaction {
                id: "t1".into(),
                purchased_at: 10,
                product_store_identifier: "pro_monthly".into(),
                ..RcTransaction::default()
            },
        ];
        let mut customer = RcCustomer {
            id: "u".into(),
            first_seen_at: Some(1),
            ..RcCustomer::default()
        };
        customer.active_entitlements = Some(RcList::new(vec![RcActiveEntitlement {
            entitlement_id: "entl_pro".into(),
            expires_at: Some(900),
        }]));
        let conversion = to_import_customer(
            &RcCustomerBundle {
                customer,
                aliases: vec!["u".into(), "$RCAnonymousID:x".into()],
                attributes: vec![
                    RcAttribute {
                        name: "$email".into(),
                        value: Some("u@x.io".into()),
                        updated_at: Some(5),
                    },
                    RcAttribute {
                        name: "gone".into(),
                        value: None,
                        updated_at: None,
                    },
                ],
                subscriptions: vec![sub],
                purchases: vec![],
            },
            &map(),
            None,
        );
        let c = &conversion.customer;
        assert_eq!(c.aliases, vec!["$RCAnonymousID:x"]);
        assert_eq!(
            c.attributes,
            vec![ImportAttribute {
                name: "$email".into(),
                value: "u@x.io".into(),
                updated_at: Some(5)
            }]
        );
        let s = &c.subscriptions[0];
        assert_eq!(s.original_transaction_id.as_deref(), Some("t1"));
        assert_eq!(s.grace_period_expires_at, Some(900));
        assert_eq!(
            s.price,
            Some(ImportPrice {
                amount: 8.99,
                currency: "EUR".into()
            })
        );
        assert_eq!(s.app_id.as_deref(), Some("app_ios"));
        assert_eq!(s.product_identifier, "pro_monthly");
        assert_eq!(s.transactions.len(), 2);
        assert_eq!(conversion.google_without_token, 0);
    }

    #[test]
    fn google_tokens_are_found_by_order_id_with_or_without_the_renewal_suffix_or_by_user_and_product()
     {
        let by_order = parse_token_csv("order_id;purchase_token\nGPA.1-2-3-4..2;tok_a\n").unwrap();
        let by_user =
            parse_token_csv("app_user_id,product_id,purchase_token\nu,pro:monthly,tok_b\n")
                .unwrap();
        let with_sub = |identifier: &str, product: &str| {
            let mut sub = base("s");
            sub.product_id = Some(product.into());
            sub.current_period_ends_at = Some(500);
            sub.status = "active".into();
            sub.store = "play_store".into();
            sub.store_subscription_identifier = identifier.into();
            bundle(RcCustomer {
                id: "u".into(),
                first_seen_at: Some(1),
                ..RcCustomer::default()
            })
            .with_subscriptions(vec![sub])
        };
        let a = to_import_customer(
            &with_sub("GPA.1-2-3-4..2", "prod_g"),
            &map(),
            Some(&by_order),
        );
        assert_eq!(
            a.customer.subscriptions[0].purchase_token.as_deref(),
            Some("tok_a")
        );
        assert_eq!(
            a.customer.subscriptions[0]
                .original_transaction_id
                .as_deref(),
            Some("GPA.1-2-3-4")
        );
        let b = to_import_customer(
            &with_sub("GPA.1-2-3-4..5", "prod_g"),
            &map(),
            Some(&by_order),
        );
        assert_eq!(
            b.customer.subscriptions[0].purchase_token.as_deref(),
            Some("tok_a")
        );
        let c = to_import_customer(&with_sub("GPA.9", "prod_g"), &map(), Some(&by_user));
        assert_eq!(
            c.customer.subscriptions[0].purchase_token.as_deref(),
            Some("tok_b")
        );
        let none = to_import_customer(&with_sub("GPA.9", "prod_g"), &map(), None);
        assert_eq!(none.google_without_token, 1);
        assert!(none.customer.subscriptions[0].purchase_token.is_none());
        let unknown = to_import_customer(&with_sub("GPA.9", "prod_missing"), &map(), None);
        assert!(unknown.customer.subscriptions.is_empty());
        assert_eq!(unknown.problems[0].kind, ProblemKind::Skipped);
        assert!(matches!(
            parse_token_csv("order_id,other\nx,y"),
            Err(TokenCsvError::MissingTokenColumn)
        ));
    }

    #[test]
    fn promotional_subscriptions_keep_their_entitlements_and_unknown_stores_become_external() {
        let mut promo = base("sub_promo");
        promo.product_id = None;
        promo.store = "promotional".into();
        promo.status = "active".into();
        promo.entitlements = Some(RcList::new(vec![RcEntitlement {
            id: "entl_extra".into(),
            lookup_key: String::new(),
            display_name: String::new(),
            ..RcEntitlement::default()
        }]));
        promo.store_subscription_identifier = "promo_abc".into();
        let mut first = bundle(RcCustomer {
            id: "u".into(),
            first_seen_at: Some(1),
            ..RcCustomer::default()
        });
        first.subscriptions = vec![promo];
        let conversion = to_import_customer(&first, &map(), None);
        let s = &conversion.customer.subscriptions[0];
        assert_eq!(s.product_identifier, "rc_promo_extra_custom");
        assert_eq!(s.entitlement_lookup_keys, Some(vec!["extra".into()]));
        assert_eq!(s.store, "promotional");
        assert!(conversion.problems.is_empty());

        let mut other = base("sub_other");
        other.product_id = Some("prod_m".into());
        other.store = "corner_shop".into();
        let mut second = bundle(RcCustomer {
            id: "u".into(),
            ..RcCustomer::default()
        });
        second.subscriptions = vec![other];
        let conversion = to_import_customer(&second, &map(), None);
        assert_eq!(conversion.customer.subscriptions[0].store, "external");
        assert!(
            conversion.problems[0]
                .message
                .contains("imported as \"external\"")
        );
    }

    #[test]
    fn purchases_keep_refunds_and_consumables_and_note_quantities() {
        let mut b = bundle(RcCustomer {
            id: "u".into(),
            ..RcCustomer::default()
        });
        b.purchases = vec![
            RcPurchase {
                id: "purch_1".into(),
                product_id: "prod_m".into(),
                purchased_at: 5,
                status: "refunded".into(),
                store: "app_store".into(),
                store_purchase_identifier: "4000000002".into(),
                quantity: Some(2),
                environment: "production".into(),
                country: Some("US".into()),
                ..RcPurchase::default()
            },
            RcPurchase {
                id: "purch_2".into(),
                product_id: "nope".into(),
                ..RcPurchase::default()
            },
        ];
        let conversion = to_import_customer(&b, &map(), None);
        assert_eq!(conversion.customer.purchases.len(), 1);
        let p = &conversion.customer.purchases[0];
        assert_eq!(p.status, "refunded");
        assert!(!p.consumable);
        assert_eq!(p.app_id.as_deref(), Some("app_ios"));
        assert!(
            conversion
                .problems
                .iter()
                .any(|x| x.message.contains("has quantity 2"))
        );
        assert!(
            conversion
                .problems
                .iter()
                .any(|x| x.kind == ProblemKind::Skipped)
        );
    }

    #[test]
    fn a_price_keeps_the_currency_and_the_gross_amount() {
        assert_eq!(
            money(Some(&eur(8.99))),
            Some(ImportPrice {
                amount: 8.99,
                currency: "EUR".into()
            })
        );
        assert_eq!(money(None), None);
    }
}
