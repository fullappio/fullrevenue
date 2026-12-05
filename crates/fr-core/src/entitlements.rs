//! Entitlements and renewal rules (`entitlements.ts`).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};

use crate::types::{ActiveEntitlement, CustomerState, EntitlementMap, Store, Subscription};

/// When a subscription stops granting access.
///
/// A refund ends access at the refund time; a grace period extends access to its end; otherwise the
/// store expiry. `None` means it never ends (promotional lifetime).
pub fn access_ends_at(s: &Subscription) -> Option<DateTime<Utc>> {
    if let Some(refunded_at) = s.refunded_at {
        return Some(refunded_at);
    }
    let expires = s.expires_date?;
    match s.grace_period_expires_date {
        Some(grace) if grace > expires => Some(grace),
        _ => Some(expires),
    }
}

/// The catalog identifiers a subscription matches, most specific first.
///
/// - with a plan (a Google Play base plan, an App Store billing plan such as `monthly`):
///   `product:plan`, then the bare `product`;
/// - an App Store purchase without a billing plan: `product`, then `product:upFront` (the key iOS
///   files under the bare product for offline entitlements).
pub fn product_keys_for(s: &ProductIdentity<'_>) -> Vec<String> {
    if let Some(plan) = s.product_plan_identifier.filter(|plan| !plan.is_empty()) {
        return vec![
            format!("{}:{}", s.product_identifier, plan),
            s.product_identifier.to_owned(),
        ];
    }
    if matches!(s.store, "app_store" | "mac_app_store") {
        vec![
            s.product_identifier.to_owned(),
            format!("{}:upFront", s.product_identifier),
        ]
    } else {
        vec![s.product_identifier.to_owned()]
    }
}

/// The fields [`product_keys_for`] reads, so callers need not build a full subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductIdentity<'a> {
    pub store: &'a str,
    pub product_identifier: &'a str,
    pub product_plan_identifier: Option<&'a str>,
}

impl<'a> From<&'a Subscription> for ProductIdentity<'a> {
    fn from(s: &'a Subscription) -> Self {
        Self {
            store: s.store.as_str(),
            product_identifier: &s.product_identifier,
            product_plan_identifier: s.product_plan_identifier.as_deref(),
        }
    }
}

/// The entitlements block of customer info, computed from the catalog mapping.
///
/// Every entitlement any purchase of the customer has ever unlocked is listed (active or expired),
/// like RevenueCat; the SDK decides `isActive` by comparing `expires_date` with the request date.
/// Choice per entitlement: a lifetime unlock wins; otherwise the purchase whose access ends last;
/// ties go to the later purchase date.
pub fn compute_entitlements(
    state: &CustomerState,
    catalog: &EntitlementMap,
) -> Vec<ActiveEntitlement> {
    let mut out = Vec::new();
    // A blocked customer has no paid features anywhere.
    if state
        .access
        .as_ref()
        .and_then(|access| access.blocked)
        .unwrap_or(false)
    {
        return out;
    }
    let counts = |is_sandbox: bool| {
        state.access.as_ref().and_then(|access| access.sandbox) != Some(false) || !is_sandbox
    };
    let mut map = catalog.clone();
    for s in &state.subscriptions {
        // `if (s.store === "promotional" && s.entitlementIdentifier) map[id] ??= []`
        if s.store == Store::Promotional
            && let Some(identifier) = s
                .entitlement_identifier
                .as_deref()
                .filter(|identifier| !identifier.is_empty())
        {
            map.entry(identifier.to_owned()).or_default();
        }
    }
    for (identifier, product_ids) in &map {
        let products: BTreeSet<&String> = product_ids.iter().collect();
        let mut best: Option<ActiveEntitlement> = None;
        for s in &state.subscriptions {
            if !counts(s.is_sandbox) {
                continue;
            }
            let promo = s.store == Store::Promotional
                && s.entitlement_identifier.as_deref() == Some(identifier.as_str());
            if !promo
                && !product_keys_for(&ProductIdentity::from(s))
                    .iter()
                    .any(|key| products.contains(key))
            {
                continue;
            }
            let candidate = ActiveEntitlement {
                identifier: identifier.clone(),
                product_identifier: s.product_identifier.clone(),
                product_plan_identifier: s.product_plan_identifier.clone(),
                purchase_date: s.purchase_date,
                expires_date: access_ends_at(s),
                grace_period_expires_date: s.grace_period_expires_date,
            };
            if is_better(&candidate, best.as_ref()) {
                best = Some(candidate);
            }
        }
        for p in &state.non_subscriptions {
            if !products.contains(&p.product_identifier)
                || p.is_consumable == Some(true)
                || !counts(p.is_sandbox)
            {
                continue;
            }
            let candidate = ActiveEntitlement {
                identifier: identifier.clone(),
                product_identifier: p.product_identifier.clone(),
                product_plan_identifier: None,
                purchase_date: p.purchase_date,
                expires_date: p.refunded_at,
                grace_period_expires_date: None,
            };
            if is_better(&candidate, best.as_ref()) {
                best = Some(candidate);
            }
        }
        if let Some(best) = best {
            out.push(best);
        }
    }
    out
}

/// The choice rule of `computeEntitlements`: lifetime wins, then latest access end, then latest
/// purchase.
fn is_better(candidate: &ActiveEntitlement, best: Option<&ActiveEntitlement>) -> bool {
    let Some(best) = best else {
        return true;
    };
    match (best.expires_date, candidate.expires_date) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(best_end), Some(candidate_end)) => {
            if candidate_end != best_end {
                candidate_end > best_end
            } else {
                candidate.purchase_date > best.purchase_date
            }
        }
    }
}

/// Whether an entitlement grants access at `now`.
pub fn is_active(e: &ActiveEntitlement, now: DateTime<Utc>) -> bool {
    e.expires_date.is_none_or(|expires| expires > now)
}

/// RevenueCat's `willRenew` rule, used by dashboards and webhooks.
pub fn will_renew(s: &Subscription) -> bool {
    !(s.store == Store::Promotional
        || s.expires_date.is_none()
        || s.unsubscribe_detected_at.is_some()
        || s.billing_issues_detected_at.is_some()
        || s.period_type == crate::types::PeriodType::Prepaid
        || s.refunded_at.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PeriodType, Subscription};

    fn d(value: &str) -> DateTime<Utc> {
        crate::dates::parse_iso(value).unwrap()
    }

    fn now() -> DateTime<Utc> {
        d("2026-09-01T12:00:00Z")
    }

    fn sub(over: impl FnOnce(&mut Subscription)) -> Subscription {
        let mut s = Subscription::new(
            "max",
            Store::AppStore,
            now(),
            now(),
            Some(d("2026-09-02T12:00:00Z")),
            PeriodType::Normal,
        );
        over(&mut s);
        s
    }

    fn state(s: Subscription) -> CustomerState {
        let mut state = CustomerState::new("u", now(), now());
        state.subscriptions.push(s);
        state
    }

    fn ents(s: Subscription, map: EntitlementMap) -> Vec<String> {
        let mut identifiers: Vec<String> = compute_entitlements(&state(s), &map)
            .into_iter()
            .map(|e| e.identifier)
            .collect();
        identifiers.sort();
        identifiers
    }

    fn map(entries: &[(&str, &[&str])]) -> EntitlementMap {
        entries
            .iter()
            .map(|(identifier, products)| {
                (
                    (*identifier).to_owned(),
                    products.iter().map(|p| (*p).to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn product_keys_with_a_plan_match_plan_then_product() {
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "play_store",
                product_identifier: "pro",
                product_plan_identifier: Some("monthly"),
            }),
            ["pro:monthly", "pro"]
        );
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "app_store",
                product_identifier: "max",
                product_plan_identifier: Some("monthly"),
            }),
            ["max:monthly", "max"]
        );
    }

    #[test]
    fn app_store_without_a_plan_also_matches_upfront() {
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "app_store",
                product_identifier: "max",
                product_plan_identifier: None,
            }),
            ["max", "max:upFront"]
        );
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "mac_app_store",
                product_identifier: "max",
                product_plan_identifier: None,
            }),
            ["max", "max:upFront"]
        );
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "play_store",
                product_identifier: "legacy",
                product_plan_identifier: None,
            }),
            ["legacy"]
        );
        assert_eq!(
            product_keys_for(&ProductIdentity {
                store: "stripe",
                product_identifier: "prod_1",
                product_plan_identifier: None,
            }),
            ["prod_1"]
        );
    }

    #[test]
    fn compute_entitlements_with_app_store_billing_plans() {
        let catalog = map(&[
            ("max", &["max:monthly", "max:upFront"][..]),
            ("pro", &["max:upFront"][..]),
            ("plus", &["plus"][..]),
        ]);

        assert_eq!(
            ents(
                sub(|s| s.product_plan_identifier = Some("monthly".into())),
                catalog.clone()
            ),
            ["max"]
        );
        assert_eq!(ents(sub(|_| {}), catalog.clone()), ["max", "pro"]);
        assert_eq!(
            ents(
                sub(|s| {
                    s.product_identifier = "plus".into();
                    s.product_plan_identifier = Some("monthly".into());
                }),
                catalog.clone()
            ),
            ["plus"]
        );
        assert_eq!(
            ents(
                sub(|s| s.product_identifier = "plus".into()),
                catalog.clone()
            ),
            ["plus"]
        );
        assert_eq!(
            ents(sub(|s| s.store = Store::PlayStore), catalog),
            Vec::<String>::new()
        );
    }

    #[test]
    fn lifetime_wins_and_late_expiry_beats_early_expiry() {
        let catalog = map(&[("pro", &["pro"][..])]);
        let mut first = sub(|s| {
            s.product_identifier = "pro".into();
            s.purchase_date = d("2026-01-01T00:00:00Z");
            s.expires_date = Some(d("2027-01-01T00:00:00Z"));
        });
        let mut state = state(first.clone());
        let lifetime = sub(|s| {
            s.product_identifier = "pro".into();
            s.purchase_date = d("2026-02-01T00:00:00Z");
            s.expires_date = None;
            s.store = Store::Promotional;
            s.entitlement_identifier = Some("pro".into());
        });
        state.subscriptions.push(lifetime.clone());
        let result = compute_entitlements(&state, &catalog);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].expires_date, None);
        assert_eq!(result[0].purchase_date, lifetime.purchase_date);

        // Without the lifetime row, the later expiry wins.
        state.subscriptions.pop();
        first.expires_date = Some(d("2026-06-01T00:00:00Z"));
        let mut later = first.clone();
        later.purchase_date = d("2026-01-15T00:00:00Z");
        later.expires_date = Some(d("2027-06-01T00:00:00Z"));
        state.subscriptions = vec![first, later.clone()];
        let result = compute_entitlements(&state, &catalog);
        assert_eq!(result[0].expires_date, later.expires_date);
    }

    #[test]
    fn access_ends_at_uses_refund_then_grace() {
        let s = sub(|s| {
            s.expires_date = Some(d("2026-09-02T00:00:00Z"));
            s.grace_period_expires_date = Some(d("2026-09-05T00:00:00Z"));
        });
        assert_eq!(access_ends_at(&s), Some(d("2026-09-05T00:00:00Z")));
        let refunded = sub(|s| {
            s.expires_date = Some(d("2026-09-02T00:00:00Z"));
            s.grace_period_expires_date = Some(d("2026-09-05T00:00:00Z"));
            s.refunded_at = Some(d("2026-09-01T18:00:00Z"));
        });
        assert_eq!(access_ends_at(&refunded), Some(d("2026-09-01T18:00:00Z")));
        let lifetime = sub(|s| {
            s.expires_date = None;
            s.grace_period_expires_date = Some(d("2026-09-05T00:00:00Z"));
        });
        assert_eq!(access_ends_at(&lifetime), None);
        // A grace end before the store expiry does not shorten access.
        let shorter_grace = sub(|s| {
            s.expires_date = Some(d("2026-09-10T00:00:00Z"));
            s.grace_period_expires_date = Some(d("2026-09-05T00:00:00Z"));
        });
        assert_eq!(
            access_ends_at(&shorter_grace),
            Some(d("2026-09-10T00:00:00Z"))
        );
    }

    #[test]
    fn blocked_customers_get_nothing_and_sandbox_rules_apply() {
        let catalog = map(&[("pro", &["pro"][..])]);
        let mut state = state(sub(|s| s.product_identifier = "pro".into()));
        state.access = Some(crate::types::Access {
            blocked: Some(true),
            sandbox: None,
        });
        assert!(compute_entitlements(&state, &catalog).is_empty());

        let mut sandbox = state.clone();
        sandbox.access = Some(crate::types::Access {
            blocked: None,
            sandbox: Some(false),
        });
        sandbox.subscriptions[0].is_sandbox = true;
        assert!(compute_entitlements(&sandbox, &catalog).is_empty());
        sandbox.subscriptions[0].is_sandbox = false;
        assert_eq!(compute_entitlements(&sandbox, &catalog).len(), 1);

        let mut allowed = state.clone();
        allowed.access = Some(crate::types::Access {
            blocked: None,
            sandbox: Some(true),
        });
        allowed.subscriptions[0].is_sandbox = true;
        assert_eq!(compute_entitlements(&allowed, &catalog).len(), 1);
    }

    #[test]
    fn non_consumables_grant_lifetime_but_consumables_do_not() {
        let catalog = map(&[("pro", &["lifetime"][..])]);
        let mut state = CustomerState::new("u", now(), now());
        let mut purchase = crate::types::NonSubscription::new(
            "n1",
            "lifetime",
            Store::AppStore,
            false,
            now(),
            "t1",
        );
        state.non_subscriptions.push(purchase.clone());
        let result = compute_entitlements(&state, &catalog);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].expires_date, None);

        purchase.is_consumable = Some(true);
        state.non_subscriptions = vec![purchase.clone()];
        assert!(compute_entitlements(&state, &catalog).is_empty());

        purchase.is_consumable = Some(false);
        purchase.refunded_at = Some(d("2026-09-01T13:00:00Z"));
        state.non_subscriptions = vec![purchase.clone()];
        let result = compute_entitlements(&state, &catalog);
        assert_eq!(result[0].expires_date, purchase.refunded_at);
    }

    #[test]
    fn promotional_grants_unlock_their_entitlement_without_a_catalog_entry() {
        let promo = sub(|s| {
            s.store = Store::Promotional;
            s.entitlement_identifier = Some("vip".into());
            s.expires_date = None;
        });
        let result = compute_entitlements(&state(promo), &EntitlementMap::new());
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].identifier, "vip");
    }

    #[test]
    fn is_active_and_will_renew() {
        let active = ActiveEntitlement {
            identifier: "pro".into(),
            product_identifier: "pro".into(),
            product_plan_identifier: None,
            purchase_date: now(),
            expires_date: Some(d("2026-09-02T00:00:00Z")),
            grace_period_expires_date: None,
        };
        assert!(is_active(&active, now()));
        assert!(!is_active(&active, d("2026-09-02T00:00:00Z")));
        let lifetime = ActiveEntitlement {
            expires_date: None,
            ..active.clone()
        };
        assert!(is_active(&lifetime, d("2030-01-01T00:00:00Z")));

        assert!(will_renew(&sub(|_| {})));
        assert!(!will_renew(&sub(|s| {
            s.period_type = PeriodType::Prepaid;
        })));
        assert!(!will_renew(&sub(|s| {
            s.expires_date = None;
        })));
        assert!(!will_renew(&sub(|s| {
            s.unsubscribe_detected_at = Some(now());
        })));
        assert!(!will_renew(&sub(|s| {
            s.billing_issues_detected_at = Some(now());
        })));
        assert!(!will_renew(&sub(|s| {
            s.refunded_at = Some(now());
        })));
        assert!(!will_renew(&sub(|s| {
            s.store = Store::Promotional;
        })));
    }
}
