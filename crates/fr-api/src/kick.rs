//! `deps.kick()`: which answered requests run the delivery tick at once instead of waiting for the
//! next minute.
//!
//! The TypeScript calls `deps.kick?.()` after a write that may have queued webhook or integration
//! deliveries (a receipt, a store notification, a logIn alias, a customer action, a test or retry
//! of a webhook or integration, an import, a web checkout…). The Worker then runs a tick after the
//! response on the request's own `waitUntil`, and the Node entry runs it on a timer of 0 ms. The
//! router here has no execution context, so the decision is made from the answered request instead:
//! each adapter asks [`kicks`] once the response is ready and, when it is `true`, runs the delivery
//! halves of the tick (webhooks and partner integrations) in the background — `ctx.wait_until` on
//! the Worker, a notified task in the self-hosted binary.
//!
//! The rule is by route, mirroring every TypeScript call site (`grep -rn "kick?.()" apps/server/src`):
//! a successful (2xx) write to one of those routes. It may kick a little more often than the
//! TypeScript (a receipt that queued nothing still kicks there too); an extra tick only finds
//! nothing due, so it can never send a delivery early or twice — the delivery lease guards that.

use http::{Method, StatusCode};

/// Whether an answered request runs the delivery tick now (`deps.kick()`).
pub fn kicks(method: &Method, path: &str, status: StatusCode) -> bool {
    if !status.is_success() {
        return false;
    }
    let segments: Vec<&str> = path
        .trim_end_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    // AdMob's server-side verification callback is a GET (`services/ads/rewards.ts`).
    if matches!(segments.as_slice(), ["v1", "ads", ..]) {
        return *method == Method::GET || *method == Method::POST;
    }
    if *method != Method::POST {
        return false;
    }
    match segments.as_slice() {
        // SDK: receipts, logIn and alias (`routes/sdk.ts`), signed-in identities (`identity.ts`).
        ["v1", "receipts"]
        | ["v1", "subscribers", "identify"]
        | ["v1", "subscribers", _, "alias"] => true,
        ["auth", "login"] | ["v1", "auth", "login"] => true,
        // REST v1 store actions (`services/store-actions.ts` through `routes/rest-v1.ts`).
        [
            "v1",
            "subscribers",
            _,
            "subscriptions" | "transactions",
            _,
            action,
        ] => {
            matches!(*action, "revoke" | "cancel" | "extend" | "refund" | "defer")
        }
        // Every store's server notifications (`stores/*/notifications.ts`).
        ["v1", "notifications", ..] => true,
        // Web checkout and hosted pages (`services/web/checkout.ts`, `routes/pay.ts`).
        ["rcbilling", ..] => true,
        [.., "api", "events" | "checkout"] => true,
        // Dashboard and REST v2 writes (`routes/v2/*.ts`).
        ["v2", "projects", _, rest @ ..] => match rest {
            // Customer, subscription and purchase actions; partner replay; an export run.
            _ if rest.contains(&"actions") => true,
            // Webhook and partner integration tests and retries, partner settings.
            ["integrations", ..] | ["webhooks", ..] => true,
            ["test_purchases"] | ["import", ..] | ["exports"] => true,
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: StatusCode = StatusCode::OK;

    #[test]
    fn every_typescript_kick_site_kicks() {
        for path in [
            "/v1/receipts",
            "/v1/subscribers/identify",
            "/v1/subscribers/user%201/alias",
            "/auth/login",
            "/v1/auth/login",
            "/v1/subscribers/u1/subscriptions/pro.monthly/revoke",
            "/v1/subscribers/u1/subscriptions/pro.monthly/cancel",
            "/v1/subscribers/u1/subscriptions/pro.monthly/extend",
            "/v1/subscribers/u1/transactions/tx_1/refund",
            "/v1/notifications/apple/app_1",
            "/v1/notifications/google/app_1",
            "/v1/notifications/amazon/app_1",
            "/v1/notifications/galaxy/app_1",
            "/v1/notifications/paddle/app_1",
            "/v1/notifications/stripe/app_1",
            "/v1/notifications/stripe-connect",
            "/rcbilling/v1/checkout/start",
            "/pay/api/events",
            "/api/events",
            "/pay/api/checkout",
            "/v2/projects/p1/customers/c1/actions/grant_entitlement",
            "/v2/projects/p1/customers/c1/actions/revoke_granted_entitlement",
            "/v2/projects/p1/customers/c1/actions/transfer",
            "/v2/projects/p1/customers/c1/subscriptions/s1/actions/refund",
            "/v2/projects/p1/integrations/partners/int_1",
            "/v2/projects/p1/integrations/partners/int_1/test",
            "/v2/projects/p1/integrations/partners/int_1/deliveries/d1/retry",
            "/v2/projects/p1/integrations/partners/int_1/actions/replay",
            "/v2/projects/p1/integrations/webhooks/wh_1/test",
            "/v2/projects/p1/integrations/exports/exp_1/actions/run",
            "/v2/projects/p1/webhooks/wh_1/deliveries/d1/retry",
            "/v2/projects/p1/test_purchases",
            "/v2/projects/p1/import/customers",
            "/v2/projects/p1/exports",
        ] {
            assert!(kicks(&Method::POST, path, OK), "{path}");
        }
        assert!(kicks(&Method::GET, "/v1/ads/admob/ssv", OK));
    }

    #[test]
    fn reads_failures_and_other_writes_do_not_kick() {
        // A failed write queued nothing.
        assert!(!kicks(
            &Method::POST,
            "/v1/receipts",
            StatusCode::BAD_REQUEST
        ));
        assert!(!kicks(
            &Method::POST,
            "/v1/receipts",
            StatusCode::INTERNAL_SERVER_ERROR
        ));
        // Reads.
        assert!(!kicks(&Method::GET, "/v1/subscribers/u1", OK));
        assert!(!kicks(&Method::GET, "/v2/projects/p1/customers/c1", OK));
        assert!(!kicks(
            &Method::GET,
            "/v2/projects/p1/integrations/webhooks",
            OK
        ));
        // Frequent SDK writes the TypeScript does not kick on.
        assert!(!kicks(&Method::POST, "/v1/subscribers/u1/attributes", OK));
        assert!(!kicks(&Method::POST, "/v1/events", OK));
        // Catalog and settings writes.
        assert!(!kicks(&Method::POST, "/v2/projects/p1/products", OK));
        assert!(!kicks(&Method::POST, "/v2/projects/p1/apps", OK));
        assert!(!kicks(&Method::DELETE, "/v2/projects/p1/webhooks/wh_1", OK));
        assert!(!kicks(&Method::POST, "/v2/billing/stripe/webhook", OK));
    }
}
