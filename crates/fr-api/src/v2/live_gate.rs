//! The go-live gate on API v2 (`apps/server/src/routes/v2/live-gate.ts`).
//!
//! While a project's owner is paused (live, no plan, past the 14 days), reads of live data answer
//! 402 `plan_required`, and so do edits of paywalls, experiments and targeting. Sandbox reads
//! (`environment=sandbox`) keep working. A secret key can still read one customer, subscription or
//! purchase (also looked up by its store identifier): app backends check access with those, and an
//! app's paying customers must never lose what they bought.
//! Everything else (setup, catalog, apps, keys, members, imports, moves and their full exports,
//! webhook settings) is never gated: a paused account can always take its data elsewhere.
//!
//! Mounted as one app-wide layer by `crate::router_with_state`; it only looks at
//! `/v2/projects/{id}/…`, and self-hosted servers bypass it (`gateOn`).

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::billing::{gate_on, paused_message, project_gate};
use crate::v2::{self, Principal, V2Error};

/// Live data, read or written: gated for every caller.
const DATA: [&str; 13] = [
    "metrics",
    "charts",
    "attribution",
    "benchmarks",
    "customer_lists",
    "transactions",
    "events",
    "overview",
    "stats",
    "customer_summaries",
    "ads",
    "payment_recovery",
    "winback_campaigns",
];
/// FullRevenue AI: its conversations, insights and the first-sale card read live data; its status
/// and settings do not.
const AI_DATA: [&str; 6] = [
    "conversations",
    "insights",
    "first_sale",
    "files",
    "actions",
    "mentions",
];
/// Records: their lists are gated for every caller, one record only in the dashboard.
const RECORDS: [&str; 3] = ["customers", "subscriptions", "purchases"];
/// Editing is gated, reading is not (RevenueCat locks the same; live ones keep serving).
const EDIT: [&str; 3] = ["paywalls", "experiments", "targeting_rules"];

fn has(set: &[&str], value: &str) -> bool {
    set.contains(&value)
}

/// Reads that `environment=sandbox` really limits to sandbox data, so they stay open: only handlers
/// that filter on it. A handler that ignores the parameter (the customer list, metrics/revenue,
/// win-back, benchmarks) would answer with live data.
fn sandbox_only(rest: &[&str], query: &[(String, String)]) -> bool {
    let head = rest.first().copied().unwrap_or_default();
    let second = rest.get(1).copied();
    match head {
        "metrics" => second == Some("overview") || second == Some("history"),
        "charts" | "attribution" | "transactions" | "events" => true,
        // The built-in Sandbox list; every other list holds live customers.
        "customer_lists" => v2::first(query, "list") == Some("sandbox"),
        "ads" => second == Some("overview"),
        "payment_recovery" => second == Some("stats") || second == Some("cases"),
        // One customer's records, read by the dashboard's sandbox customer page; the lists hold live
        // customers.
        "customer_summaries" => true,
        "customers" | "subscriptions" | "purchases" => rest.len() > 1,
        _ => false,
    }
}

/// `needsPlan`: whether this request reads live data or edits something the gate locks.
pub(crate) fn needs_plan(
    method: &Method,
    rest: &[&str],
    query: &[(String, String)],
    by_key: bool,
) -> bool {
    let Some(head) = rest.first().copied() else {
        return false;
    };
    let second = rest.get(1).copied();
    let read = *method == Method::GET || *method == Method::HEAD;
    let sandbox =
        read && v2::first(query, "environment") == Some("sandbox") && sandbox_only(rest, query);
    if head == "integrations" && second == Some("exports") {
        return !(read && v2::first(query, "environment") == Some("sandbox"));
    }
    // Settings, not data: benchmark sharing, payment recovery's switch and steps, and the ads setup
    // (AdMob, reward rules, reward verifications). Ad revenue (the overview, Apple Search Ads) is
    // live data.
    if head == "benchmarks" && second == Some("settings") {
        return false;
    }
    if head == "payment_recovery" && second.is_none() {
        return false;
    }
    if head == "ads" && second != Some("overview") && second != Some("apple_search_ads") {
        return false;
    }
    if head == "ads" && second == Some("apple_search_ads") && !read {
        return false;
    }
    // Win-back: pausing or deleting a campaign (it emails the app's customers) is never blocked; its
    // lists, stats, previews and runs are live data.
    if head == "winback_campaigns"
        && rest.len() == 2
        && (*method == Method::POST || *method == Method::DELETE)
    {
        return false;
    }
    if has(&DATA, head) {
        return !sandbox;
    }
    if head == "ai" {
        return second.is_some_and(|second| has(&AI_DATA, second));
    }
    // Audience definitions are read by targeting and experiments; creating, changing and previewing
    // them count customers.
    if head == "audiences" {
        return !read;
    }
    if has(&RECORDS, head) {
        if !read {
            return false;
        }
        // Subscription and purchase lookups need a store identifier and return its one record:
        // backends use them like a customer read. The customer list is a list.
        if rest.len() == 1 {
            return head == "customers" || !by_key;
        }
        return !by_key && !sandbox;
    }
    if has(&EDIT, head) {
        return !read;
    }
    false
}

/// `/v2/projects/{project_id}/…`: the project id and the path after it.
fn project_path(path: &str) -> Option<(&str, Vec<&str>)> {
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    if segments.next()? != "v2" || segments.next()? != "projects" {
        return None;
    }
    let project_id = segments.next()?;
    Some((project_id, segments.collect()))
}

/// The layer `crate::router_with_state` mounts: 402 `plan_required` for a paused project.
pub(crate) async fn live_gate(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if !gate_on(&state) {
        return next.run(request).await;
    }
    let Some((project_id, rest)) = project_path(request.uri().path()) else {
        return next.run(request).await;
    };
    if rest.is_empty() {
        return next.run(request).await;
    }
    // `c.req.query(k)`: the first value of each name, parsed without rejecting the request (the
    // handler keeps its own answer for anything malformed).
    let query: Vec<(String, String)> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let method = request.method().clone();
    // Nothing on this path can be gated, whichever kind of caller: no auth work at all.
    if !needs_plan(&method, &rest, &query, false) && !needs_plan(&method, &rest, &query, true) {
        return next.run(request).await;
    }
    // The principal and the project check are the handler's own work: a request that fails them
    // keeps the handler's exact answer (401/403/404), never the gate's.
    let headers = request.headers().clone();
    let Ok(client) = v2::database(&state).await else {
        return next.run(request).await;
    };
    let now = state.now();
    let Ok(principal) = v2::principal(&client, &state, &headers, project_id, now).await else {
        return next.run(request).await;
    };
    let by_key = matches!(principal, Principal::Key { .. });
    if !needs_plan(&method, &rest, &query, by_key) {
        drop(client);
        return next.run(request).await;
    }
    let Ok(gate) = project_gate(&client, project_id, now, true).await else {
        drop(client);
        return next.run(request).await;
    };
    drop(client);
    if gate.gate.stage != "paused" {
        return next.run(request).await;
    }
    let viewer = match &principal {
        Principal::User { user_id, .. } => Some(user_id.as_str()),
        Principal::Key { .. } => None,
    };
    V2Error::new(
        StatusCode::PAYMENT_REQUIRED,
        "plan_required",
        paused_message(gate.owner.as_ref(), viewer),
    )
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(method: Method, rest: &[&str]) -> bool {
        needs_plan(&method, rest, &[], false)
    }

    #[test]
    fn live_reads_are_gated_and_sandbox_reads_are_not() {
        assert!(at(Method::GET, &["metrics", "overview"]));
        assert!(at(Method::GET, &["charts"]));
        assert!(at(Method::GET, &["customers"]));
        assert!(at(Method::GET, &["benchmarks", "comparison"]));
        assert!(
            !at(Method::GET, &["benchmarks", "settings"]),
            "settings, not data"
        );
        assert!(at(Method::GET, &["metrics", "revenue"]));
        assert!(
            needs_plan(
                &Method::GET,
                &["metrics", "revenue"],
                &[("environment".to_owned(), "sandbox".to_owned())],
                false
            ),
            "the revenue metric ignores the parameter, so it would answer live data"
        );
        assert!(!needs_plan(
            &Method::GET,
            &["metrics", "overview"],
            &[("environment".to_owned(), "sandbox".to_owned())],
            false
        ));
    }

    #[test]
    fn edits_of_paywalls_experiments_and_targeting_are_gated() {
        assert!(at(Method::POST, &["paywalls"]));
        assert!(at(Method::DELETE, &["experiments", "exp_1"]));
        assert!(at(Method::PATCH, &["targeting_rules", "tr_1"]));
        assert!(
            !at(Method::GET, &["paywalls"]),
            "live paywalls keep serving"
        );
        assert!(
            !at(Method::POST, &["customers"]),
            "writing a record is not gated"
        );
    }

    #[test]
    fn a_key_can_still_read_one_record_but_a_person_cannot() {
        let rest = ["customers", "cust_1"];
        assert!(!needs_plan(&Method::GET, &rest, &[], true));
        assert!(needs_plan(&Method::GET, &rest, &[], false));
        assert!(
            needs_plan(&Method::GET, &["customers"], &[], true),
            "a list is a list"
        );
        assert!(!needs_plan(
            &Method::GET,
            &["subscriptions", "sub_1"],
            &[],
            true
        ));
        assert!(needs_plan(
            &Method::GET,
            &["subscriptions", "sub_1"],
            &[],
            false
        ));
    }

    #[test]
    fn setup_catalog_and_exports_are_never_gated() {
        assert!(!at(Method::POST, &["apps"]));
        assert!(!at(Method::POST, &["products"]));
        assert!(!at(Method::GET, &["webhooks"]));
        assert!(at(Method::GET, &["integrations", "exports"]));
        assert!(!at(Method::GET, &["benchmarks", "settings"]));
        assert!(!at(Method::POST, &["payment_recovery"]));
        assert!(!at(Method::POST, &["winback_campaigns", "wb_1"]));
    }

    #[test]
    fn the_project_path_is_the_v2_prefix_only() {
        assert_eq!(
            project_path("/v2/projects/proj_1/metrics/overview"),
            Some(("proj_1", vec!["metrics", "overview"]))
        );
        assert_eq!(
            project_path("/v2/projects/proj_1"),
            Some(("proj_1", vec![]))
        );
        assert_eq!(project_path("/v1/projects/proj_1/metrics"), None);
        assert_eq!(project_path("/v2/billing"), None);
    }
}
