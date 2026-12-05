//! Exact counts over every customer of a large project, counted by the tick (`prd/lifecycle/PRD.md`
//! "Scale").
//!
//! Source: `apps/server/src/services/customer-counts.ts`. A project with at most
//! [`INLINE_LIMIT`] customers (`AppState::count_inline_limit`) is counted in the request by the
//! routes' own code ([`stored_count`] answers `None`). A larger one is counted by the tick
//! ([`run_count_jobs`]), which walks the project in id order from a saved cursor within a time
//! budget; the request answers the last stored count with when it was made, or "counting" (empty
//! totals) the first time. Each kind adds one customer at a time into JSON totals, so a count can
//! stop after any page and go on in the next tick.
//!
//! The four kinds and their specs (the key is a SHA-256 of `[project_id, kind, spec]`):
//!
//! | kind | spec | result |
//! |---|---|---|
//! | `customer_list` | `{list, audience_rules, rules, search}` | the list's four summary cards |
//! | `audience` | `{rules}` | the audience preview's stats |
//! | `refund_policies` | `{policies: [{id, rules}]}` | `{byPolicy, default}` |
//! | `winback` | `{campaign_id, audience, audience_rules}` | `{eligible}` |

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use fr_db::audiences::{Rules, parse_rules, rules_match};
use fr_db::customer_counts as store;
use fr_db::customers::{BuiltInList, ListQuery, ScanCustomer};
use fr_db::lifecycle::WinbackAudience;
use fr_db::models::QueryError;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;

/// Projects up to this many customers are counted in the request.
pub(crate) const INLINE_LIMIT: i64 = 5_000;
/// A stored count older than this is refreshed in the background (the old one is shown until then).
const FRESH_MS: i64 = 10 * 60_000;
/// Counts nobody asked for in this long are removed.
const KEEP_MS: i64 = 7 * 86_400_000;
const LEASE_MS: i64 = 2 * 60_000;
/// A failed count waits this long.
const RETRY_MS: i64 = 3_600_000;
/// The tick's wall-clock budget for counts (`budgetMs`).
pub(crate) const COUNT_BUDGET_MS: i64 = 15_000;
/// Customers per page (`contextPages`' page size).
pub(crate) const COUNT_PAGE_SIZE: i64 = 1_000;

/// The stored answer for a project over the inline limit. `result` is `None` while the first
/// count runs (`counting`).
#[derive(Debug, Clone)]
pub(crate) struct Stored {
    pub result: Option<Value>,
    pub counted_at: Option<DateTime<Utc>>,
}

impl Stored {
    pub fn counting(&self) -> bool {
        self.result.is_none()
    }

    /// `counted_at` in ms, or null while counting.
    pub fn counted_at_json(&self) -> Value {
        self.counted_at
            .map(|at| json!(at.timestamp_millis()))
            .unwrap_or(Value::Null)
    }
}

/// `keyOf`: SHA-256 hex of `JSON.stringify([projectId, kind, spec])`.
fn key_of(project_id: &str, kind: &str, spec: &Value) -> String {
    let text = serde_json::to_string(&json!([project_id, kind, spec])).unwrap_or_default();
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `exactCount` for a large project: `None` when the project is small enough to count in the
/// request (the caller counts it), else the stored count (queued or refreshed as needed).
pub(crate) async fn stored_count(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    kind: &str,
    spec: &Value,
    now: DateTime<Utc>,
) -> Result<Option<Stored>, QueryError> {
    if fr_db::customers::customer_count(client, project_id).await? <= state.count_inline_limit() {
        return Ok(None);
    }
    let key = key_of(project_id, kind, spec);
    let Some(row) = store::find(client, &key).await? else {
        store::insert_pending(client, &key, project_id, kind, spec, now).await?;
        return Ok(Some(Stored {
            result: None,
            counted_at: None,
        }));
    };
    let ms = now.timestamp_millis();
    let stale = row
        .counted_at
        .is_none_or(|at| ms - at.timestamp_millis() > FRESH_MS);
    let refresh = stale && row.state == "idle";
    if refresh || ms - row.read_at.timestamp_millis() > 3_600_000 {
        store::touch(client, &key, now, refresh).await?;
    }
    Ok(Some(match row.result {
        None => Stored {
            result: None,
            counted_at: None,
        },
        Some(result) => Stored {
            result: Some(result),
            counted_at: row.counted_at,
        },
    }))
}

/// The spec of a `customer_list` count (`ListCountSpec`).
pub(crate) fn list_spec(
    list: BuiltInList,
    audience_rules: Option<&Rules>,
    rules: Option<&Rules>,
    search: Option<&str>,
) -> Value {
    let search = search
        .map(|search| search.trim().to_lowercase())
        .filter(|search| !search.is_empty());
    json!({
        "list": list.as_str(),
        "audience_rules": audience_rules.map(Rules::to_json),
        "rules": rules.map(Rules::to_json),
        "search": search,
    })
}

/// A counter with its spec read and its lookups loaded (`prepare`).
enum Prepared {
    List {
        query: ListQuery,
        audience_rules: Option<Rules>,
        rules: Option<Rules>,
    },
    Audience {
        rules: Rules,
    },
    Refund {
        /// Each policy's rules; `None` when they no longer parse (the policy matches no one).
        policies: Vec<(String, Option<Rules>)>,
    },
    Winback {
        audience: WinbackAudience,
        audience_rules: Option<Value>,
        suppressed: HashSet<String>,
        already_sent: HashSet<String>,
        bundle_ids: BTreeMap<String, Option<String>>,
    },
}

fn optional_rules(value: Option<&Value>) -> Option<Rules> {
    value
        .filter(|value| !value.is_null())
        .and_then(|value| parse_rules(value).ok())
}

/// `prepare`: `None` for a kind this server does not know (the row is removed).
async fn prepare(
    client: &fr_db::Client,
    project_id: &str,
    kind: &str,
    spec: &Value,
) -> Result<Option<Prepared>, QueryError> {
    Ok(Some(match kind {
        "customer_list" => {
            let list = spec
                .get("list")
                .and_then(Value::as_str)
                .and_then(BuiltInList::parse)
                .unwrap_or(BuiltInList::All);
            Prepared::List {
                query: ListQuery {
                    list,
                    search: spec
                        .get("search")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    sort: None,
                    direction: "asc".to_owned(),
                },
                audience_rules: optional_rules(spec.get("audience_rules")),
                rules: optional_rules(spec.get("rules")),
            }
        }
        "audience" => Prepared::Audience {
            rules: optional_rules(spec.get("rules")).unwrap_or_default(),
        },
        "refund_policies" => Prepared::Refund {
            policies: spec
                .get("policies")
                .and_then(Value::as_array)
                .map(|policies| {
                    policies
                        .iter()
                        .filter_map(|policy| {
                            let id = policy.get("id").and_then(Value::as_str)?;
                            let rules = policy
                                .get("rules")
                                .and_then(|rules| parse_rules(rules).ok());
                            Some((id.to_owned(), rules))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        "winback" => {
            let campaign_id = spec
                .get("campaign_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Prepared::Winback {
                audience: crate::lifecycle::audience_from(
                    spec.get("audience").unwrap_or(&Value::Null),
                ),
                audience_rules: spec
                    .get("audience_rules")
                    .filter(|rules| !rules.is_null())
                    .cloned(),
                suppressed: fr_db::lifecycle::suppressed_emails(client, project_id).await?,
                already_sent: fr_db::lifecycle::campaign_sent_customers(client, campaign_id)
                    .await?,
                bundle_ids: fr_db::lifecycle::bundle_ids(client, project_id).await?,
            }
        }
        _ => return Ok(None),
    }))
}

/// The first policy whose rules match (`choosePolicy` with every preference `do_not_respond`):
/// empty rules match everyone.
pub(crate) fn policy_of<'a>(
    policies: &'a [(String, Option<Rules>)],
    context: &fr_db::customers::ScanContext,
    now_ms: i64,
) -> Option<&'a str> {
    policies.iter().find_map(|(id, rules)| {
        let rules = rules.as_ref()?;
        (rules.groups.is_empty() || rules_match(context, rules, now_ms)).then_some(id.as_str())
    })
}

/// `empty`: the zero totals of the kind.
fn empty(prepared: &Prepared) -> Value {
    match prepared {
        Prepared::List { .. } => json!({
            "customers": 0,
            "trialing_subscribers": 0,
            "paid_subscribers": 0,
            "total_revenue_in_usd": 0.0,
        }),
        Prepared::Audience { .. } => json!({
            "total_customers": 0,
            "active_subscriptions": 0,
            "active_trials": 0,
            "total_revenue": 0.0,
        }),
        Prepared::Refund { policies } => {
            let by_policy: Map<String, Value> = policies
                .iter()
                .map(|(id, _)| (id.clone(), json!(0)))
                .collect();
            json!({ "byPolicy": by_policy, "default": 0 })
        }
        Prepared::Winback { .. } => json!({ "eligible": 0 }),
    }
}

/// The zero totals of a kind before its spec is loaded (what a `counting` answer shows).
pub(crate) fn empty_result(kind: &str, spec: &Value) -> Value {
    match kind {
        "refund_policies" => {
            let by_policy: Map<String, Value> = spec
                .get("policies")
                .and_then(Value::as_array)
                .map(|policies| {
                    policies
                        .iter()
                        .filter_map(|policy| policy.get("id").and_then(Value::as_str))
                        .map(|id| (id.to_owned(), json!(0)))
                        .collect()
                })
                .unwrap_or_default();
            json!({ "byPolicy": by_policy, "default": 0 })
        }
        "customer_list" => json!({
            "customers": 0,
            "trialing_subscribers": 0,
            "paid_subscribers": 0,
            "total_revenue_in_usd": 0.0,
        }),
        "audience" => json!({
            "total_customers": 0,
            "active_subscriptions": 0,
            "active_trials": 0,
            "total_revenue": 0.0,
        }),
        _ => json!({ "eligible": 0 }),
    }
}

fn bump(acc: &mut Value, field: &str) {
    let next = acc.get(field).and_then(Value::as_i64).unwrap_or(0) + 1;
    acc[field] = json!(next);
}

fn add_money(acc: &mut Value, field: &str, amount: f64) {
    let next = acc.get(field).and_then(Value::as_f64).unwrap_or(0.0) + amount;
    acc[field] = json!(next);
}

/// `add`: one customer into the totals.
fn add(acc: &mut Value, scan: &ScanCustomer, prepared: &Prepared, now: DateTime<Utc>) {
    let now_ms = now.timestamp_millis();
    let context = &scan.context;
    match prepared {
        Prepared::List {
            audience_rules,
            rules,
            ..
        } => {
            let matches = audience_rules
                .as_ref()
                .is_none_or(|rules| rules_match(context, rules, now_ms))
                && rules
                    .as_ref()
                    .is_none_or(|rules| rules_match(context, rules, now_ms));
            if !matches {
                return;
            }
            bump(acc, "customers");
            let production: Vec<&fr_db::models::SubscriptionRow> = scan
                .subscriptions
                .iter()
                .filter(|subscription| {
                    subscription.store != "promotional" && !subscription.is_sandbox
                })
                .collect();
            if production.iter().any(|subscription| {
                fr_db::customers::sub_active(now, subscription)
                    && subscription.period_type == "trial"
            }) {
                bump(acc, "trialing_subscribers");
            }
            if production.iter().any(|subscription| {
                fr_db::customers::sub_active(now, subscription)
                    && subscription.period_type != "trial"
            }) {
                bump(acc, "paid_subscribers");
            }
            add_money(acc, "total_revenue_in_usd", context.total_spent());
        }
        Prepared::Audience { rules } => {
            if !rules_match(context, rules, now_ms) {
                return;
            }
            bump(acc, "total_customers");
            if context.status() == "active" {
                bump(acc, "active_subscriptions");
            }
            if context.status() == "trialing" {
                bump(acc, "active_trials");
            }
            add_money(acc, "total_revenue", context.total_spent());
        }
        Prepared::Refund { policies } => match policy_of(policies, context, now_ms) {
            Some(id) => {
                if !acc["byPolicy"].is_object() {
                    acc["byPolicy"] = json!({});
                }
                bump(&mut acc["byPolicy"], id);
            }
            None => bump(acc, "default"),
        },
        Prepared::Winback {
            audience,
            audience_rules,
            suppressed,
            already_sent,
            bundle_ids,
        } => {
            if crate::lifecycle::candidate_for(
                scan,
                audience,
                now,
                suppressed,
                already_sent,
                audience_rules.as_ref(),
                bundle_ids,
            )
            .is_some()
            {
                bump(acc, "eligible");
            }
        }
    }
}

/// `finish`: money is rounded to cents once, at the end.
fn finish(mut acc: Value, prepared: &Prepared) -> Value {
    let field = match prepared {
        Prepared::List { .. } => "total_revenue_in_usd",
        Prepared::Audience { .. } => "total_revenue",
        _ => return acc,
    };
    let total = acc.get(field).and_then(Value::as_f64).unwrap_or(0.0);
    acc[field] = json!(crate::customers::round2(total));
    acc
}

/// One page of the kind's customers after `after` (`contextPages`).
async fn page(
    client: &fr_db::Client,
    project_id: &str,
    prepared: &Prepared,
    as_of: DateTime<Utc>,
    after: Option<&str>,
    size: i64,
) -> Result<Vec<ScanCustomer>, QueryError> {
    match prepared {
        Prepared::List { query, .. } => {
            fr_db::customers::scan_list_page(client, project_id, as_of, query, after, size).await
        }
        _ => fr_db::customers::scan_page(client, project_id, as_of, after, size).await,
    }
}

/// What one [`run_count_jobs`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CountJobs {
    pub pages: usize,
    pub finished: usize,
}

/// `runCountJobs`: go on with pending counts, oldest request first, page by page until
/// `budget_ms` of `clock` (wall-clock ms) is spent. Progress is saved after every page under a
/// lease, so a stopped Worker loses at most one page and two ticks never count the same pass.
pub async fn run_count_jobs(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    budget_ms: i64,
    page_size: i64,
    clock: &(dyn Fn() -> i64 + Sync),
) -> Result<CountJobs, QueryError> {
    let until = clock() + budget_ms;
    let mut run = CountJobs::default();
    store::prune(client, now - Duration::milliseconds(KEEP_MS)).await?;
    // At least one page per tick, then pages until the budget is spent.
    while run.pages == 0 || clock() < until {
        let Some(due) = store::next_due(client, now).await? else {
            break;
        };
        let lease = now + Duration::milliseconds(LEASE_MS);
        if !store::lease(client, &due.key, now, lease).await? {
            continue;
        }
        let outcome = count_due(client, &due, now, lease, page_size, clock, until, &mut run).await;
        match outcome {
            Ok(true) => {}
            Ok(false) => break,
            Err(error) => {
                // A count that fails waits an hour and goes to the back of the queue, so it never
                // blocks the others.
                eprintln!("customer counts: a {} count failed: {error}", due.kind);
                store::fail(
                    client,
                    &due.key,
                    lease,
                    now + Duration::milliseconds(RETRY_MS),
                    now,
                )
                .await?;
            }
        }
    }
    Ok(run)
}

/// Counts one leased row; `Ok(false)` when the budget ran out before it finished.
#[allow(clippy::too_many_arguments)]
async fn count_due(
    client: &fr_db::Client,
    due: &store::CountRow,
    now: DateTime<Utc>,
    lease: DateTime<Utc>,
    page_size: i64,
    clock: &(dyn Fn() -> i64 + Sync),
    until: i64,
    run: &mut CountJobs,
) -> Result<bool, QueryError> {
    let Some(prepared) = prepare(client, &due.project_id, &due.kind, &due.spec).await? else {
        store::delete(client, &due.key).await?;
        return Ok(true);
    };
    let as_of = due.as_of.unwrap_or(now);
    let mut acc = due.partial.clone().unwrap_or_else(|| empty(&prepared));
    let mut cursor = due.cursor.clone();
    loop {
        let items = page(
            client,
            &due.project_id,
            &prepared,
            as_of,
            cursor.as_deref(),
            page_size,
        )
        .await?;
        if items.is_empty() {
            break;
        }
        for scan in &items {
            add(&mut acc, scan, &prepared, as_of);
        }
        run.pages += 1;
        if i64::try_from(items.len()).unwrap_or(0) < page_size {
            break;
        }
        cursor = items.last().map(|scan| scan.customer.id.clone());
        store::save_progress(client, &due.key, lease, cursor.as_deref(), &acc, as_of).await?;
        if clock() >= until {
            store::release(client, &due.key, lease).await?;
            return Ok(false);
        }
    }
    let result = finish(acc, &prepared);
    store::finish(client, &due.key, lease, &result, now).await?;
    run.finished += 1;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_hex() {
        let spec = json!({ "rules": { "groups": [] } });
        let key = key_of("proj_1", "audience", &spec);
        assert_eq!(key.len(), 64);
        assert_eq!(key, key_of("proj_1", "audience", &spec));
        assert_ne!(key, key_of("proj_2", "audience", &spec));
    }

    #[test]
    fn list_specs_normalise_search() {
        let spec = list_spec(BuiltInList::All, None, None, Some("  Ana "));
        assert_eq!(spec["search"], "ana");
        assert_eq!(spec["list"], "all");
        let blank = list_spec(BuiltInList::All, None, None, Some("   "));
        assert_eq!(blank["search"], Value::Null);
    }
}
