//! FullRevenue Cloud billing (`prd/cloud-billing/PRD.md`): the Billing page's data, Stripe Checkout
//! and Customer Portal, and the webhook of FullRevenue's own Stripe account.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/billing.ts` (the four handlers, `writeGuard`, the exact error bodies);
//! - `apps/server/src/services/billing/plans.ts` (`Plan`, `DEFAULT_PLANS`, `NO_PLAN`,
//!   `accountPlanOf`, `plansFrom`, `planOf`, `billCents`, `monthOf`, `monthBounds`);
//! - `apps/server/src/services/billing/gate.ts` (`GRACE_DAYS`, `HOLD_DAYS`, `GATE_SHIPPED`,
//!   `Gate`, `gateOn`, `gateOf`, `projectGate`, `pausedMessage`, `markLive`, `holdAndRelease`,
//!   `liveNotices`);
//! - `apps/server/src/services/billing/meter.ts` (`accountUsage`, `reportMeter`, `reportAccountNow`,
//!   `runBilling`, `runGate`, `meterMonth`, `usageNotices`, `reconcileAccounts`);
//! - `apps/server/src/services/billing/stripe.ts` (`stripeProblem`, `datafastIds`, the platform
//!   Stripe client: customers, Checkout, Portal, the meter, subscriptions, invoices);
//! - `apps/server/src/services/billing/webhook.ts` (`statusOf`, `currentSubscription`,
//!   `syncCustomer`, `upsertInvoice`, `notice`, `handleBillingEvent`, `claim`) and
//!   `billingPaymentEmail` in `apps/server/src/mail/templates.ts`.
//!
//! Wire rules kept exactly:
//! - self-hosted servers answer 404 `resource_missing` "Billing is only on FullRevenue Cloud.";
//! - a signed-out request is 401, a cross-site write 403;
//! - Checkout only sells Pro (`standard` is Pro's old name); Enterprise and an existing Pro
//!   subscription are 409, Stripe not set up is 503, Stripe failing is 502;
//! - the Billing page answers plans, usage (owned projects at $0 too), the bill and Pro's bill, the
//!   go-live gate, flags, the last 24 invoices and `stripe_ready`/`stripe_problem`;
//! - the webhook verifies Stripe's signature, reads the customer from Stripe (never from the event
//!   body) and answers `{received, result}`.
//!
//! The scheduled half: [`run_billing_tick`] (`runBilling`) and [`run_gate_tick`] (`runGate`) are
//! the entry points the Worker cron and the self-hosted interval call, with a [`BillingTickDeps`]
//! built from the deployment (its Stripe transport, its mailer and `deps.publicUrl`). Both keep the
//! TypeScript's claims (`billing_notices`), its once-an-hour freshness window, its
//! `reconcile:{iso hour}` and `gate:{10-minute bucket}` keys, and its exact email copy.
//!
//! The three dunning emails (`payment_failed`, `unpaid`, `recovered`) follow the invoice's real
//! status in the webhook and in the hourly reconcile: one per invoice (or subscription and
//! invoice), claimed in `billing_notices`, sent through the deployment's mailer with a button to
//! the Billing page and the invoice link under it.
//!
//! Known gaps versus the TypeScript (recorded in the block report): `syncCustomer` has no
//! per-customer advisory lock (concurrent webhooks for one customer can write a stale read), and
//! `pausedProject`/`pausedEvent` are not applied to the scheduled data exports.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
use fr_stores::stripe::{
    BILLING_API_VERSION, StripeApiError, StripeAuth, StripeRequest, StripeResponse,
    cancel_subscription_request, classify_error, create_checkout_session_request,
    create_customer_request, create_meter_event_request, create_portal_session_request,
    expire_checkout_session_request, get_request, invoice_request, verify_stripe_signature,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::BillingConfig;
use crate::stripe_client::StripeGateway;
use crate::v2::{self, V2Error, database, read_json};
use crate::{AppState, Edition, Mailer, OutgoingMail};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/v2/billing", get(billing))
        .route("/v2/billing/checkout", post(checkout))
        .route("/v2/billing/portal", post(portal))
        .route("/v2/billing/stripe/webhook", post(stripe_webhook))
}

/// `PRO_CHECKOUT_TEXT`: under Checkout's button, so the $0 today is never a surprise.
pub(crate) const PRO_CHECKOUT_TEXT: &str = "$0 today. Pro costs nothing until your apps make \
$10,000 in a month; then 0.5% of revenue above $10,000, never more than $999 a month. Cancel any \
time.";

/// `GRACE_DAYS`.
pub(crate) const GRACE_DAYS: i64 = 14;

/// `SYSTEM_USER`: system rows in `billing_notices` (no user), claimed with an insert that wins once.
pub(crate) const SYSTEM_USER: &str = "__billing__";

// ---- Plans ------------------------------------------------------------------------------------

/// One plan of the table (`Plan` in `plans.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Plan {
    pub id: String,
    pub name: String,
    pub price_label: String,
    pub description: String,
    pub free_up_to_usd: f64,
    pub rate: f64,
    pub cap_usd: Option<f64>,
    pub limit_usd: Option<f64>,
    pub self_serve: bool,
    pub includes: Vec<String>,
    pub ee_features: Vec<String>,
    pub audit_log_days: Option<i64>,
    pub features: PlanFeatures,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            price_label: String::new(),
            description: String::new(),
            free_up_to_usd: 0.0,
            rate: 0.0,
            cap_usd: None,
            limit_usd: None,
            self_serve: false,
            includes: Vec::new(),
            ee_features: Vec::new(),
            audit_log_days: None,
            features: PlanFeatures::default(),
        }
    }
}

/// `features` of a plan: today only the uptime SLA.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PlanFeatures {
    pub sla: bool,
}

/// `PRO_EE_FEATURES`.
pub(crate) const PRO_EE_FEATURES: [&str; 3] = ["organizations", "custom_roles", "sso"];
/// `CLOUD_AUDIT_LOG_DAYS`.
pub(crate) const CLOUD_AUDIT_LOG_DAYS: i64 = 90;

/// `DEFAULT_PLANS`.
pub(crate) fn default_plans() -> Vec<Plan> {
    vec![
        Plan {
            id: "pro".to_owned(),
            name: "Pro".to_owned(),
            price_label: "$0 until $10K a month".to_owned(),
            description: "$0 until your apps make $10,000 a month, then 0.5% of revenue above \
                          $10,000, never more than $999 a month. The rate never rises."
                .to_owned(),
            free_up_to_usd: 10_000.0,
            rate: 0.005,
            cap_usd: Some(999.0),
            limit_usd: Some(1_000_000.0),
            self_serve: true,
            includes: vec![
                "Every feature: paywalls, experiments, charts, integrations and webhooks"
                    .to_owned(),
                "Unlimited apps, projects and teammates".to_owned(),
                "Organizations, custom roles and single sign-on".to_owned(),
                "Email support, first reply within 2 business days".to_owned(),
            ],
            ee_features: PRO_EE_FEATURES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            audit_log_days: Some(CLOUD_AUDIT_LOG_DAYS),
            features: PlanFeatures { sla: false },
        },
        Plan {
            id: "enterprise".to_owned(),
            name: "Enterprise".to_owned(),
            price_label: "From $50K a year".to_owned(),
            description: "Custom pricing for apps above $1M a month or with security, legal or \
                          support requirements."
                .to_owned(),
            free_up_to_usd: 0.0,
            rate: 0.0,
            cap_usd: None,
            limit_usd: None,
            self_serve: false,
            includes: vec![
                "Everything in Pro, with volume pricing".to_owned(),
                "SCIM provisioning and compliance exports".to_owned(),
                "Audit log kept 30 days to 10 years".to_owned(),
                "99.9% uptime SLA, 1-hour support when purchases fail".to_owned(),
                "Commercial licence to run it on your own servers".to_owned(),
            ],
            ee_features: vec!["*".to_owned()],
            audit_log_days: None,
            features: PlanFeatures { sla: true },
        },
    ]
}

/// `NO_PLAN`: what an account with no plan computes with; never listed and never sold.
pub(crate) fn no_plan() -> Plan {
    Plan {
        id: "none".to_owned(),
        name: "No plan".to_owned(),
        price_label: "$0".to_owned(),
        description: "Building and testing are free. Start Pro to go live.".to_owned(),
        free_up_to_usd: 10_000.0,
        rate: 0.0,
        cap_usd: Some(0.0),
        limit_usd: None,
        self_serve: false,
        includes: Vec::new(),
        ee_features: Vec::new(),
        audit_log_days: Some(CLOUD_AUDIT_LOG_DAYS),
        features: PlanFeatures { sla: false },
    }
}

/// `accountPlanOf`: "standard" was Pro and "free" was no plan.
pub(crate) fn account_plan_of(id: Option<&str>) -> &'static str {
    match id {
        Some("pro") | Some("standard") => "pro",
        Some("enterprise") => "enterprise",
        _ => "none",
    }
}

/// `plansFrom`: the built-in table, or `FULLREVENUE_BILLING_PLANS` with the built-in plan's
/// `includes`, `ee_features` and `audit_log_days` where the JSON leaves them out.
pub(crate) fn plans_from(json: Option<&str>) -> Vec<Plan> {
    let Some(json) = json.filter(|json| !json.trim().is_empty()) else {
        return default_plans();
    };
    let build = || -> Result<Vec<Plan>, String> {
        let parsed: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
        let Value::Array(items) = parsed else {
            return Err("needs a list of plans".to_owned());
        };
        let defaults = default_plans();
        let mut plans = Vec::new();
        for item in items {
            let Value::Object(mut object) = item else {
                return Err("each plan must be an object".to_owned());
            };
            let raw_id = object.get("id").and_then(Value::as_str).unwrap_or_default();
            if raw_id == "free" {
                continue;
            }
            let id = account_plan_of(Some(raw_id));
            if id == "none" {
                continue;
            }
            let default = defaults
                .iter()
                .find(|plan| plan.id == id)
                .cloned()
                .ok_or_else(|| format!("unknown plan {id}"))?;
            if object
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name == "Cloud Standard")
            {
                object.insert("name".to_owned(), json!(default.name));
            }
            if !object.contains_key("includes") {
                object.insert("includes".to_owned(), json!(default.includes));
            }
            let ee = object.get("ee_features");
            if !ee.is_some_and(Value::is_array) {
                object.insert("ee_features".to_owned(), json!(default.ee_features));
            }
            if !object.contains_key("audit_log_days") {
                object.insert("audit_log_days".to_owned(), json!(default.audit_log_days));
            }
            let sla = object
                .get("features")
                .and_then(|features| features.get("sla"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            object.insert("features".to_owned(), json!({ "sla": sla }));
            object.insert("id".to_owned(), json!(id));
            plans.push(
                serde_json::from_value::<Plan>(Value::Object(object))
                    .map_err(|error| error.to_string())?,
            );
        }
        if !plans.iter().any(|plan| plan.id == "pro") {
            return Err("needs a pro plan".to_owned());
        }
        Ok(plans)
    };
    match build() {
        Ok(plans) => plans,
        Err(error) => {
            eprintln!(
                "FULLREVENUE_BILLING_PLANS is not valid ({error}); using the built-in plans."
            );
            default_plans()
        }
    }
}

/// `planOf`: the plan an account computes with.
pub(crate) fn plan_of(plans: &[Plan], id: Option<&str>) -> Plan {
    let account = account_plan_of(id);
    if account == "none" {
        return no_plan();
    }
    plans
        .iter()
        .find(|plan| plan.id == account)
        .cloned()
        .unwrap_or_else(|| {
            if account == "pro" {
                default_plans()[0].clone()
            } else {
                default_plans()[1].clone()
            }
        })
}

/// `billCents`: the month's bill in whole cents, capped.
pub(crate) fn bill_cents(plan: &Plan, tracked_usd: f64) -> i64 {
    if plan.id != "pro" || plan.rate <= 0.0 {
        return 0;
    }
    let tracked = (tracked_usd.max(0.0) * 100.0).round() as i64;
    let over = (tracked - (plan.free_up_to_usd * 100.0).round() as i64).max(0);
    let bill = (over as f64 * plan.rate).round() as i64;
    match plan.cap_usd {
        Some(cap) => bill.min((cap * 100.0).round() as i64),
        None => bill,
    }
}

/// `monthOf`: "YYYY-MM" of a date (UTC).
pub(crate) fn month_of(now: DateTime<Utc>) -> String {
    format!("{:04}-{:02}", now.year(), now.month())
}

/// `monthBounds`.
pub(crate) fn month_bounds(month: &str) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let (year, month) = month.split_once('-')?;
    let year: i32 = year.parse().ok()?;
    let month: u32 = month.parse().ok()?;
    let start = Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0).single()?;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = Utc
        .with_ymd_and_hms(next_year, next_month, 1, 0, 0, 0)
        .single()?;
    Some((start, end))
}

// ---- Gate -------------------------------------------------------------------------------------

/// One account's go-live stage (`Gate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gate {
    pub(crate) stage: &'static str,
    pub(crate) live_at: Option<i64>,
    pub(crate) grace_ends_at: Option<i64>,
}

/// `gateOn`: Cloud with its Stripe set up; self-hosted servers never gate.
pub(crate) fn gate_on(state: &AppState) -> bool {
    state.edition() == Edition::Cloud && stripe_problem(state).is_none()
}

/// `gateOf`.
pub(crate) fn gate_of(
    account: Option<&fr_db::billing::BillingAccountRow>,
    now: DateTime<Utc>,
    on: bool,
) -> Gate {
    let live_at = account.and_then(|account| account.live_at);
    let grace_ends_at = account.and_then(|account| account.grace_ends_at);
    let gate = Gate {
        stage: "off",
        live_at: live_at.map(|at| at.timestamp_millis()),
        grace_ends_at: grace_ends_at.map(|at| at.timestamp_millis()),
    };
    if !on {
        return gate;
    }
    if account_plan_of(account.map(|account| account.plan.as_str())) != "none" {
        return Gate {
            stage: "active",
            ..gate
        };
    }
    if live_at.is_none() {
        return Gate {
            stage: "building",
            ..gate
        };
    }
    let in_grace = grace_ends_at.is_some_and(|ends| now < ends);
    Gate {
        stage: if in_grace { "grace" } else { "paused" },
        ..gate
    }
}

/// `HOLD_DAYS`: held deliveries older than this are marked failed instead of sent when Pro starts.
pub(crate) const HOLD_DAYS: i64 = 30;

/// `EXISTING_GRACE_DAYS`: accounts live before the gate shipped got 30 days, not 14.
pub(crate) const EXISTING_GRACE_DAYS: i64 = 30;

/// `GATE_SHIPPED`: the day the gate shipped, from which a first live sale starts 14 days.
pub(crate) fn gate_shipped() -> DateTime<Utc> {
    DateTime::from_timestamp(1_791_331_200, 0).unwrap_or_else(Utc::now)
}

/// The owner a paused gate addresses (`projectGate`'s join of the project's owner and their row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GateOwner {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) email: String,
}

/// A project's gate and owner (`projectGate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectGate {
    pub(crate) gate: Gate,
    pub(crate) owner: Option<GateOwner>,
}

/// `projectGate`: the gate of a project, which is its owner's account. A project without an owner
/// is never paused.
pub(crate) async fn project_gate(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
    on: bool,
) -> Result<ProjectGate, fr_db::models::QueryError> {
    if !on {
        return Ok(ProjectGate {
            gate: Gate {
                stage: "off",
                live_at: None,
                grace_ends_at: None,
            },
            owner: None,
        });
    }
    let Some(row) = fr_db::billing::project_owner_account(client, project_id).await? else {
        return Ok(ProjectGate {
            gate: Gate {
                stage: "off",
                live_at: None,
                grace_ends_at: None,
            },
            owner: None,
        });
    };
    let account = row
        .plan
        .as_ref()
        .map(|plan| fr_db::billing::BillingAccountRow {
            user_id: row.owner_id.clone(),
            plan: plan.clone(),
            status: String::new(),
            stripe_customer_id: None,
            stripe_subscription_id: None,
            current_period_end: None,
            cancel_at: None,
            standard_started_at: None,
            live_at: row.live_at,
            grace_ends_at: row.grace_ends_at,
            updated_at: now,
            created_at: now,
        });
    Ok(ProjectGate {
        gate: gate_of(account.as_ref(), now, on),
        owner: Some(GateOwner {
            id: row.owner_id,
            name: row.name,
            email: row.email,
        }),
    })
}

/// `pausedMessage`: the words of a 402. The owner can start Pro; anyone else asks the owner.
pub(crate) fn paused_message(owner: Option<&GateOwner>, viewer_id: Option<&str>) -> String {
    let Some(owner) = owner else {
        return "Live data is paused because this account has no plan. Start Pro on the Billing \
                page: it costs $0 until your apps make $10,000 a month."
            .to_owned();
    };
    if Some(owner.id.as_str()) == viewer_id {
        return "Live data is paused because this account has no plan. Start Pro on the Billing \
                page: it costs $0 until your apps make $10,000 a month."
            .to_owned();
    }
    // A secret key has no person behind it: say what to do without naming the owner.
    if viewer_id.is_none() {
        return "Live data is paused because this project's owner has no plan. The owner can start \
                Pro on the Billing page: it costs $0 until their apps make $10,000 a month."
            .to_owned();
    }
    format!(
        "Live data is paused because the project owner, {}, has not started Pro. Ask them to \
         start it on their Billing page: it costs $0 until their apps make $10,000 a month.",
        owner
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| owner.email.clone())
    )
}

// ---- Stripe -----------------------------------------------------------------------------------

/// `stripeProblem`: `None` when FullRevenue's Stripe is ready.
pub(crate) fn stripe_problem(state: &AppState) -> Option<&'static str> {
    stripe_problem_of(state.billing())
}

/// `stripeProblem` of a configuration a tick was handed (`None` when the deployment has none).
pub(crate) fn stripe_problem_of(config: Option<&BillingConfig>) -> Option<&'static str> {
    match config {
        Some(config) => config.problem(),
        None => Some("Billing is not set up on this server yet (no Stripe key)."),
    }
}

/// `BillingStripeError`.
#[derive(Debug, Clone)]
pub(crate) struct BillingStripeError {
    pub(crate) message: String,
    pub(crate) status: Option<u16>,
    pub(crate) code: Option<String>,
}

impl BillingStripeError {
    /// The object does not exist on this Stripe account: retrying will not help.
    fn missing(&self) -> bool {
        self.status == Some(404) || self.code.as_deref() == Some("resource_missing")
    }
}

impl From<StripeApiError> for BillingStripeError {
    fn from(error: StripeApiError) -> Self {
        Self {
            message: error.message,
            status: (error.status > 0).then_some(error.status),
            code: error.code,
        }
    }
}

/// `billingStripe`: FullRevenue's own account, plain form calls. The transport is the deployment's
/// Stripe seam (the router's state, or the tick's [`BillingTickDeps`]).
struct BillingStripe<'a> {
    config: &'a BillingConfig,
    gateway: Option<&'a dyn StripeGateway>,
}

impl<'a> BillingStripe<'a> {
    fn new(config: &'a BillingConfig, gateway: Option<&'a dyn StripeGateway>) -> Self {
        Self { config, gateway }
    }

    fn auth(&self) -> StripeAuth<'_> {
        StripeAuth::new(&self.config.secret_key)
    }

    async fn call(&self, request: StripeRequest) -> Result<Value, BillingStripeError> {
        if let Some(problem) = self.config.problem() {
            return Err(BillingStripeError {
                message: problem.to_owned(),
                status: None,
                code: None,
            });
        }
        let gateway = self.gateway.ok_or_else(|| BillingStripeError {
            message: "Stripe did not answer: no transport is configured.".to_owned(),
            status: None,
            code: None,
        })?;
        let mut request = request;
        request.api_version = Some(BILLING_API_VERSION.to_owned());
        let response: StripeResponse =
            gateway
                .send(request)
                .await
                .map_err(|message| BillingStripeError {
                    message: format!("Stripe did not answer: {message}"),
                    status: None,
                    code: None,
                })?;
        let body = response.json_value().unwrap_or_else(|| json!({}));
        if (200..300).contains(&response.status) {
            return Ok(body);
        }
        let error = classify_error(response.status, &body);
        Err(BillingStripeError {
            message: error.message,
            status: Some(response.status),
            code: error.code,
        })
    }

    async fn create_customer(
        &self,
        email: &str,
        name: Option<&str>,
        user_id: &str,
        replacing: Option<&str>,
    ) -> Result<String, BillingStripeError> {
        let params = json!({
            "email": email,
            "name": name,
            "metadata": { "fullrevenue_user_id": user_id },
        });
        let key = replacing.map_or_else(
            || format!("fr-customer-{user_id}"),
            |replacing| format!("fr-customer-{user_id}-after-{replacing}"),
        );
        let body = self
            .call(create_customer_request(self.auth(), &params, Some(&key)))
            .await?;
        Ok(body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    async fn create_checkout(
        &self,
        customer: &str,
        user_id: &str,
        anchor: DateTime<Utc>,
        datafast: &BTreeMap<String, String>,
        success_url: &str,
        cancel_url: &str,
    ) -> Result<Value, BillingStripeError> {
        let mut metadata = serde_json::Map::new();
        metadata.insert("fullrevenue_user_id".to_owned(), json!(user_id));
        metadata.insert("plan".to_owned(), json!("pro"));
        for (key, value) in datafast {
            metadata.insert(key.clone(), json!(value));
        }
        let subscription_metadata = metadata.clone();
        let params = json!({
            "mode": "subscription",
            "customer": customer,
            "client_reference_id": user_id,
            "success_url": success_url,
            "cancel_url": cancel_url,
            "line_items": [{ "price": self.config.price_pro }],
            "payment_method_collection": "always",
            "custom_text": { "submit": { "message": PRO_CHECKOUT_TEXT } },
            "subscription_data": {
                "billing_cycle_anchor": anchor.timestamp(),
                "proration_behavior": "none",
                "metadata": Value::Object(subscription_metadata),
            },
            "metadata": Value::Object(metadata),
        });
        self.call(create_checkout_session_request(self.auth(), &params, None))
            .await
    }

    async fn create_portal(
        &self,
        customer: &str,
        return_url: &str,
    ) -> Result<Value, BillingStripeError> {
        let params = json!({ "customer": customer, "return_url": return_url });
        self.call(create_portal_session_request(self.auth(), &params))
            .await
    }

    async fn meter_event(
        &self,
        customer: &str,
        cents: i64,
        identifier: &str,
        timestamp: DateTime<Utc>,
    ) -> Result<Value, BillingStripeError> {
        self.call(create_meter_event_request(
            self.auth(),
            &self.config.meter_event,
            customer,
            cents,
            identifier,
            timestamp.timestamp(),
        ))
        .await
    }

    async fn subscriptions(&self, customer: &str) -> Result<Vec<Value>, BillingStripeError> {
        let mut all = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..10 {
            let params: Vec<(&str, Vec<&str>)> = match after.as_deref() {
                Some(after) => vec![
                    ("customer", vec![customer]),
                    ("status", vec!["all"]),
                    ("limit", vec!["100"]),
                    ("starting_after", vec![after]),
                ],
                None => vec![
                    ("customer", vec![customer]),
                    ("status", vec!["all"]),
                    ("limit", vec!["100"]),
                ],
            };
            let params: Vec<(&str, &[&str])> = params
                .iter()
                .map(|(key, values)| (*key, values.as_slice()))
                .collect();
            let body = self
                .call(fr_stores::stripe::list_request(
                    self.auth(),
                    "/v1/subscriptions",
                    &params,
                ))
                .await?;
            let data = body
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            all.extend(data.iter().cloned());
            let has_more = body
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !has_more || data.is_empty() {
                break;
            }
            after = data
                .last()
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        Ok(all)
    }

    async fn invoice(&self, id: &str) -> Result<Value, BillingStripeError> {
        self.call(invoice_request(self.auth(), id)).await
    }

    async fn cancel_subscription(&self, id: &str) -> Result<Value, BillingStripeError> {
        self.call(cancel_subscription_request(self.auth(), id))
            .await
    }

    async fn open_checkouts(&self, customer: &str) -> Result<Vec<Value>, BillingStripeError> {
        let body = self
            .call(get_request(
                self.auth(),
                "/v1/checkout/sessions",
                &[
                    ("customer", &[customer]),
                    ("status", &["open"]),
                    ("limit", &["100"]),
                ],
            ))
            .await?;
        Ok(body
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    async fn expire_checkout(&self, id: &str) -> Result<Value, BillingStripeError> {
        self.call(expire_checkout_session_request(self.auth(), id))
            .await
    }
}

fn billing_stripe<'a>(state: &'a AppState, config: &'a BillingConfig) -> BillingStripe<'a> {
    BillingStripe::new(
        config,
        state.stripe_gateway().map(|gateway| gateway.as_ref()),
    )
}

/// `datafastIds`: the visitor and session ids DataFast's script keeps in cookies.
fn datafast_ids(cookie_header: Option<&str>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(cookie_header) = cookie_header else {
        return out;
    };
    for part in cookie_header.split(';') {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if (name == "datafast_visitor_id" || name == "datafast_session_id") && datafast_id(value) {
            out.insert(name.to_owned(), value.to_owned());
        }
    }
    out
}

/// `/^[A-Za-z0-9-]{8,64}$/`.
fn datafast_id(value: &str) -> bool {
    (8..=64).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

// ---- Webhook: Stripe's status → the account ------------------------------------------------

/// `statusOf`: Stripe's subscription status as the account's plan and status.
pub(crate) fn status_of(stripe_status: &str) -> (&'static str, &'static str) {
    match stripe_status {
        "active" | "trialing" => ("active", "pro"),
        "past_due" => ("past_due", "pro"),
        "unpaid" => ("unpaid", "none"),
        "incomplete" => ("incomplete", "none"),
        "paused" => ("paused", "none"),
        _ => ("canceled", "none"),
    }
}

const LIVE_STATUSES: [&str; 6] = [
    "active",
    "trialing",
    "past_due",
    "unpaid",
    "incomplete",
    "paused",
];
const BILLING_STATUSES: [&str; 3] = ["active", "trialing", "past_due"];

/// `currentSubscription`: the subscription that decides the account, and its duplicates.
pub(crate) fn current_subscription(
    subscriptions: &[Value],
    on_file: Option<&str>,
) -> (Option<Value>, Vec<Value>) {
    let id_of = |subscription: &Value| {
        subscription
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let created = |subscription: &Value| {
        subscription
            .get("created")
            .and_then(Value::as_i64)
            .unwrap_or(0)
    };
    let by_age = |a: &Value, b: &Value| {
        created(a)
            .cmp(&created(b))
            .then_with(|| id_of(a).cmp(&id_of(b)))
    };
    let status = |subscription: &Value| {
        subscription
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let mut live: Vec<Value> = subscriptions
        .iter()
        .filter(|subscription| LIVE_STATUSES.contains(&status(subscription).as_str()))
        .cloned()
        .collect();
    live.sort_by(by_age);
    let ending = |subscription: &Value| {
        let cancel_at_period_end = subscription
            .get("cancel_at_period_end")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cancel_at = subscription
            .get("cancel_at")
            .is_some_and(|value| !value.is_null());
        u8::from(cancel_at_period_end || cancel_at)
    };
    let mut billing: Vec<Value> = live
        .iter()
        .filter(|subscription| BILLING_STATUSES.contains(&status(subscription).as_str()))
        .cloned()
        .collect();
    billing.sort_by(|a, b| {
        ending(a)
            .cmp(&ending(b))
            .then_with(|| u8::from(status(a) == "past_due").cmp(&u8::from(status(b) == "past_due")))
            .then_with(|| {
                let a_on_file = u8::from(on_file == Some(id_of(a).as_str()));
                let b_on_file = u8::from(on_file == Some(id_of(b).as_str()));
                b_on_file.cmp(&a_on_file)
            })
            .then_with(|| by_age(a, b))
    });
    let current = billing.first().cloned().or_else(|| {
        on_file
            .and_then(|id| live.iter().find(|subscription| id_of(subscription) == id))
            .cloned()
            .or_else(|| live.first().cloned())
    });
    let mut newest_first = subscriptions.to_vec();
    newest_first.sort_by(|a, b| by_age(b, a));
    let current = current.or_else(|| newest_first.first().cloned());
    let duplicates = match &current {
        Some(current) if BILLING_STATUSES.contains(&status(current).as_str()) => billing
            .into_iter()
            .filter(|subscription| id_of(subscription) != id_of(current))
            .collect(),
        _ => Vec::new(),
    };
    (current, duplicates)
}

fn ts_seconds(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let seconds = value.and_then(Value::as_i64)?;
    (seconds > 0)
        .then(|| DateTime::from_timestamp(seconds, 0))
        .flatten()
}

fn js_id(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(id)) if !id.is_empty() => Some(id.clone()),
        Some(Value::Object(object)) => object.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

/// Where a webhook email goes: `deps.mailer` and `deps.publicUrl` of `BillingWebhookDeps`. The
/// router fills it from its state; a tick from [`BillingTickDeps`].
#[derive(Clone, Copy, Default)]
pub(crate) struct BillingMail<'a> {
    pub(crate) mailer: Option<&'a dyn Mailer>,
    pub(crate) public_url: Option<&'a str>,
}

/// One invoice as Stripe has it, after the row write (`InvoiceRow` in `webhook.ts`).
#[derive(Debug, Clone, PartialEq)]
struct InvoiceRow {
    amount_due: i32,
    amount_paid: i32,
    hosted_invoice_url: Option<String>,
}

/// `notice`: claims a dunning email in `billing_notices` (once per key), reads the account's
/// address and sends it. The claim is the gate: a repeated, late or concurrent Stripe event finds
/// the row and sends nothing. True when this call sent the mail.
#[allow(clippy::too_many_arguments)]
async fn notice(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    mail: BillingMail<'_>,
    user_id: &str,
    key: &str,
    kind: &str,
    amount_cents: i64,
    invoice_url: Option<&str>,
) -> bool {
    match fr_db::billing::claim(client, user_id, key, now).await {
        Ok(true) => {}
        Ok(false) => return false,
        Err(error) => {
            eprintln!("billing: notice {key} could not be claimed: {error}");
            return false;
        }
    }
    let user = match fr_db::settings::user(client, user_id).await {
        Ok(Some(user)) => user,
        Ok(None) => return false,
        Err(error) => {
            eprintln!("billing: notice {key} could not read the account: {error}");
            return false;
        }
    };
    let base = base_url(mail.public_url);
    let rendered = billing_payment_email(&base, kind, amount_cents as f64 / 100.0, invoice_url);
    try_send(mail.mailer, &user.email, rendered).await
}

/// One customer read from Stripe (`SyncResult`).
#[derive(Debug, Clone)]
pub(crate) struct SyncResult {
    pub(crate) plan: String,
    pub(crate) status: String,
    pub(crate) subscription: Option<String>,
    pub(crate) missing: bool,
    pub(crate) enterprise: bool,
}

/// `syncCustomer`: read the customer's subscriptions from Stripe and write what Stripe says now.
async fn sync_customer(
    state: &AppState,
    client: &fr_db::Client,
    config: &BillingConfig,
    customer: &str,
    user_id: Option<&str>,
) -> Result<Option<SyncResult>, BillingStripeError> {
    sync_customer_at(
        client,
        config,
        state.stripe_gateway().map(|gateway| gateway.as_ref()),
        state.now(),
        customer,
        user_id,
        BillingMail {
            mailer: state.mailer().map(|mailer| mailer.as_ref() as &dyn Mailer),
            public_url: state.public_url(),
        },
    )
    .await
}

/// `syncCustomer` with the clock, Stripe transport and mailer a tick was handed.
#[allow(clippy::too_many_arguments)]
async fn sync_customer_at(
    client: &fr_db::Client,
    config: &BillingConfig,
    gateway: Option<&dyn StripeGateway>,
    now: DateTime<Utc>,
    customer: &str,
    user_id: Option<&str>,
    mail: BillingMail<'_>,
) -> Result<Option<SyncResult>, BillingStripeError> {
    let mut account = fr_db::billing::account_by_customer(client, customer)
        .await
        .map_err(|error| BillingStripeError {
            message: error.to_string(),
            status: None,
            code: None,
        })?;
    if account.is_none() {
        let Some(user_id) = user_id else {
            return Ok(None);
        };
        // A user row must exist (`select … from users where id = $1`).
        let user = fr_db::settings::user(client, user_id)
            .await
            .map_err(|error| BillingStripeError {
                message: error.to_string(),
                status: None,
                code: None,
            })?;
        if user.is_none() {
            return Ok(None);
        }
        fr_db::billing::link_customer(client, user_id, customer, now)
            .await
            .map_err(|error| BillingStripeError {
                message: error.to_string(),
                status: None,
                code: None,
            })?;
        account = fr_db::billing::account(client, user_id)
            .await
            .map_err(|error| BillingStripeError {
                message: error.to_string(),
                status: None,
                code: None,
            })?;
    }
    let Some(account) = account else {
        return Ok(None);
    };
    let before = (account.plan.clone(), account.status.clone());
    if account.plan == "enterprise" {
        return Ok(Some(SyncResult {
            plan: before.0,
            status: before.1,
            subscription: account.stripe_subscription_id.clone(),
            missing: false,
            enterprise: true,
        }));
    }
    let stripe = BillingStripe::new(config, gateway);
    let subscriptions = match stripe.subscriptions(customer).await {
        Ok(subscriptions) => subscriptions,
        Err(error) if error.missing() => {
            eprintln!(
                "billing: Stripe has no customer {customer} (account {}); leaving the account \
                 with no plan",
                account.user_id
            );
            let changed = account.plan != "none" || account.status != "canceled";
            if changed {
                fr_db::billing::clear_plan(client, &account.user_id, now)
                    .await
                    .map_err(|error| BillingStripeError {
                        message: error.to_string(),
                        status: None,
                        code: None,
                    })?;
            }
            return Ok(Some(SyncResult {
                plan: "none".to_owned(),
                status: "canceled".to_owned(),
                subscription: None,
                missing: true,
                enterprise: false,
            }));
        }
        Err(error) => return Err(error),
    };
    let (current, duplicates) =
        current_subscription(&subscriptions, account.stripe_subscription_id.as_deref());
    for duplicate in duplicates {
        let id = duplicate
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Err(error) = stripe.cancel_subscription(id).await {
            eprintln!(
                "billing: DUPLICATE subscription {id} of {customer} could not be cancelled; it \
                 bills the meter twice: {error:?}"
            );
        }
    }
    let Some(current) = current else {
        return Ok(Some(SyncResult {
            plan: before.0,
            status: before.1,
            subscription: None,
            missing: false,
            enterprise: false,
        }));
    };
    let stripe_status = current
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (status, plan) = status_of(stripe_status);
    let item_period_end = current
        .get("items")
        .and_then(|items| items.get("data"))
        .and_then(Value::as_array)
        .and_then(|data| data.first())
        .and_then(|item| item.get("current_period_end"));
    let period_end =
        ts_seconds(item_period_end).or_else(|| ts_seconds(current.get("current_period_end")));
    let cancel_at = if status == "canceled" {
        None
    } else {
        ts_seconds(current.get("cancel_at")).or_else(|| {
            if current
                .get("cancel_at_period_end")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                period_end
            } else {
                None
            }
        })
    };
    let subscription_id = current
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let same = |a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>| a == b;
    let changed = account.plan != plan
        || account.status != status
        || account.stripe_customer_id.as_deref() != Some(customer)
        || account.stripe_subscription_id.as_deref() != Some(subscription_id.as_str())
        || !same(account.current_period_end, period_end)
        || !same(account.cancel_at, cancel_at);
    if changed {
        let state_row = fr_db::billing::AccountState {
            plan,
            status,
            stripe_customer_id: customer,
            stripe_subscription_id: &subscription_id,
            current_period_end: period_end,
            cancel_at,
            start_pro: plan == "pro" && account.standard_started_at.is_none(),
        };
        fr_db::billing::sync_account(client, &account.user_id, &state_row, now)
            .await
            .map_err(|error| BillingStripeError {
                message: error.to_string(),
                status: None,
                code: None,
            })?;
    }
    // Past due or unpaid: the latest invoice too, so its row and emails are right.
    let latest = js_id(current.get("latest_invoice"));
    let mut invoice_row = None;
    if let Some(latest) = latest
        .as_deref()
        .filter(|_| status == "past_due" || status == "unpaid")
    {
        let invoice = stripe.invoice(latest).await?;
        invoice_row = upsert_invoice(client, &account.user_id, &invoice, now, mail).await;
    }
    // Unpaid: Pro ended because the card failed. Once per subscription and invoice, after the
    // `past_due` status it follows (a settled account never delivers this late notice).
    if status == "unpaid" && before.1 != "unpaid" {
        let key = format!(
            "unpaid:{subscription_id}:{}",
            latest.as_deref().unwrap_or("")
        );
        let amount_cents = invoice_row
            .as_ref()
            .map(|row| i64::from(row.amount_due) - i64::from(row.amount_paid))
            .unwrap_or(0);
        let invoice_url = invoice_row
            .as_ref()
            .and_then(|row| row.hosted_invoice_url.clone());
        notice(
            client,
            now,
            mail,
            &account.user_id,
            &key,
            "unpaid",
            amount_cents,
            invoice_url.as_deref(),
        )
        .await;
    }
    Ok(Some(SyncResult {
        plan: plan.to_owned(),
        status: status.to_owned(),
        subscription: Some(subscription_id),
        missing: false,
        enterprise: false,
    }))
}

/// `upsertInvoice`: writes the invoice as Stripe has it and sends its emails — `payment_failed`
/// while open after an attempt, `recovered` once paid and only after a failed one. None when the
/// invoice has no id or its row could not be written (no email then, never a mail for a row that
/// does not exist).
async fn upsert_invoice(
    client: &fr_db::Client,
    user_id: &str,
    invoice: &Value,
    now: DateTime<Utc>,
    mail: BillingMail<'_>,
) -> Option<InvoiceRow> {
    let id = invoice
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }
    let number = invoice.get("number").and_then(Value::as_str);
    let status = invoice
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("draft");
    let amount_due = invoice
        .get("amount_due")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let amount_paid = invoice
        .get("amount_paid")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let currency = invoice
        .get("currency")
        .and_then(Value::as_str)
        .unwrap_or("usd");
    let created_at = ts_seconds(invoice.get("created")).unwrap_or(now);
    let row = fr_db::billing::NewInvoice {
        id,
        user_id,
        number,
        status,
        amount_due,
        amount_paid,
        currency,
        period_start: ts_seconds(invoice.get("period_start")),
        period_end: ts_seconds(invoice.get("period_end")),
        hosted_invoice_url: invoice.get("hosted_invoice_url").and_then(Value::as_str),
        invoice_pdf: invoice.get("invoice_pdf").and_then(Value::as_str),
        created_at,
    };
    if let Err(error) = fr_db::billing::upsert_invoice(client, &row, now).await {
        eprintln!("billing: invoice {id} could not be written: {error}");
        return None;
    }
    let stored = InvoiceRow {
        amount_due,
        amount_paid,
        hosted_invoice_url: row.hosted_invoice_url.map(str::to_owned),
    };
    // Failed: the invoice is open after an attempt and still owes money.
    if status == "open"
        && invoice
            .get("attempt_count")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            > 0
        && amount_due > amount_paid
    {
        notice(
            client,
            now,
            mail,
            user_id,
            &format!("payment_failed:{id}"),
            "failed",
            i64::from(amount_due) - i64::from(amount_paid),
            stored.hosted_invoice_url.as_deref(),
        )
        .await;
    }
    // Recovered: paid, and only when this invoice had a failed email (a card that worked all along
    // gets none).
    if status == "paid"
        && fr_db::billing::notice_sent(client, user_id, &format!("payment_failed:{id}"))
            .await
            .unwrap_or(false)
    {
        notice(
            client,
            now,
            mail,
            user_id,
            &format!("recovered:{id}"),
            "recovered",
            i64::from(amount_paid),
            stored.hosted_invoice_url.as_deref(),
        )
        .await;
    }
    Some(stored)
}

/// One Stripe event of FullRevenue's account (`handleBillingEvent`).
async fn handle_billing_event(
    state: &AppState,
    client: &fr_db::Client,
    config: &BillingConfig,
    event: &Value,
) -> Result<String, BillingStripeError> {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let object = event
        .get("data")
        .and_then(|data| data.get("object"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    match kind {
        "checkout.session.completed" => {
            if object.get("mode").and_then(Value::as_str) != Some("subscription") {
                return Ok("ignored".to_owned());
            }
            let Some(customer) = object.get("customer").and_then(Value::as_str) else {
                return Ok("ignored".to_owned());
            };
            let user_id = object
                .get("client_reference_id")
                .and_then(Value::as_str)
                .or_else(|| {
                    object
                        .get("metadata")
                        .and_then(|metadata| metadata.get("fullrevenue_user_id"))
                        .and_then(Value::as_str)
                });
            let Some(result) = sync_customer(state, client, config, customer, user_id).await?
            else {
                return Ok("unknown user".to_owned());
            };
            if result.enterprise {
                return Ok("enterprise kept".to_owned());
            }
            Ok(if result.plan == "pro" {
                "subscribed".to_owned()
            } else {
                result.status
            })
        }
        "customer.subscription.created"
        | "customer.subscription.updated"
        | "customer.subscription.deleted"
        | "customer.subscription.paused"
        | "customer.subscription.resumed" => {
            let Some(customer) = object.get("customer").and_then(Value::as_str) else {
                return Ok("ignored".to_owned());
            };
            let user_id = object
                .get("metadata")
                .and_then(|metadata| metadata.get("fullrevenue_user_id"))
                .and_then(Value::as_str);
            let Some(result) = sync_customer(state, client, config, customer, user_id).await?
            else {
                return Ok("unknown customer".to_owned());
            };
            Ok(if result.enterprise {
                "enterprise kept".to_owned()
            } else {
                result.status
            })
        }
        "invoice.created"
        | "invoice.finalized"
        | "invoice.updated"
        | "invoice.paid"
        | "invoice.payment_failed"
        | "invoice.payment_succeeded"
        | "invoice.voided"
        | "invoice.marked_uncollectible" => {
            let Some(id) = object.get("id").and_then(Value::as_str) else {
                return Ok("ignored".to_owned());
            };
            let customer = match object.get("customer").and_then(Value::as_str) {
                Some(customer) => customer.to_owned(),
                None => {
                    let invoice = billing_stripe(state, config).invoice(id).await?;
                    invoice
                        .get("customer")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                }
            };
            if customer.is_empty() {
                return Ok("unknown customer".to_owned());
            }
            let Some(account) = fr_db::billing::account_by_customer(client, &customer)
                .await
                .map_err(|error| BillingStripeError {
                    message: error.to_string(),
                    status: None,
                    code: None,
                })?
            else {
                return Ok("unknown customer".to_owned());
            };
            let invoice = billing_stripe(state, config).invoice(id).await?;
            upsert_invoice(
                client,
                &account.user_id,
                &invoice,
                state.now(),
                BillingMail {
                    mailer: state.mailer().map(|mailer| mailer.as_ref() as &dyn Mailer),
                    public_url: state.public_url(),
                },
            )
            .await;
            sync_customer(state, client, config, &customer, None).await?;
            Ok(invoice
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("draft")
                .to_owned())
        }
        _ => Ok("ignored".to_owned()),
    }
}

/// `reportAccountNow`: the month's bill so far goes to the meter at once.
async fn report_account_now(
    state: &AppState,
    client: &fr_db::Client,
    config: &BillingConfig,
    user_id: &str,
) {
    report_account_now_at(
        client,
        config,
        state.stripe_gateway().map(|gateway| gateway.as_ref()),
        state.now(),
        user_id,
    )
    .await;
}

/// `reportAccountNow` with the clock and Stripe transport a tick was handed.
async fn report_account_now_at(
    client: &fr_db::Client,
    config: &BillingConfig,
    gateway: Option<&dyn StripeGateway>,
    now: DateTime<Utc>,
    user_id: &str,
) {
    let month = month_of(now);
    let Some((start, end)) = month_bounds(&month) else {
        return;
    };
    if let Err(error) = fr_db::billing::meter_month(client, &month, start, end, now).await {
        eprintln!("billing: meter pass failed: {error}");
        return;
    }
    let Some(account) = fr_db::billing::account(client, user_id)
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    let plan = plan_of(
        &plans_from(config.plans_json.as_deref()),
        Some(&account.plan),
    );
    let usage = fr_db::billing::account_usage(client, user_id, &month)
        .await
        .unwrap_or_default();
    let tracked: f64 =
        (usage.iter().map(|row| row.tracked_revenue_usd).sum::<f64>() * 100.0).round() / 100.0;
    let cents = bill_cents(&plan, tracked);
    report_meter(
        client,
        Some(config),
        gateway,
        now,
        Some(&account),
        &plan,
        &month,
        cents,
    )
    .await;
}

/// `reportMeter`: sends the month's bill (cents) to Stripe's meter when it changed since the last
/// report. Returns whether an event went out.
#[allow(clippy::too_many_arguments)]
async fn report_meter(
    client: &fr_db::Client,
    config: Option<&BillingConfig>,
    gateway: Option<&dyn StripeGateway>,
    now: DateTime<Utc>,
    account: Option<&fr_db::billing::BillingAccountRow>,
    plan: &Plan,
    month: &str,
    cents: i64,
) -> bool {
    let Some(account) = account else {
        return false;
    };
    let Some(config) = config else {
        return false;
    };
    let Some(customer) = account.stripe_customer_id.clone() else {
        return false;
    };
    if plan.rate <= 0.0
        || !["active", "past_due"].contains(&account.status.as_str())
        || config.problem().is_some()
    {
        return false;
    }
    let Some((_, end)) = month_bounds(month) else {
        return false;
    };
    // An equal bill is not reported twice (`billingMeterReports`): Stripe's identifier is unique,
    // and the meter keeps the last value anyway.
    match fr_db::billing::meter_report(client, &account.user_id, month).await {
        Ok(Some(previous)) if i64::from(previous.cents) == cents => return false,
        Ok(_) => {}
        Err(error) => eprintln!("billing: meter report read failed: {error}"),
    }
    let at = if end <= now {
        end - Duration::seconds(1)
    } else {
        now
    };
    let identifier = format!(
        "fr-{}-{}-{}-{}",
        account.user_id,
        month,
        cents,
        now.timestamp()
    );
    let identifier: String = identifier.chars().take(100).collect();
    match BillingStripe::new(config, gateway)
        .meter_event(&customer, cents, &identifier, at)
        .await
    {
        Ok(_) => {
            if let Err(error) = fr_db::billing::save_meter_report(
                client,
                &account.user_id,
                month,
                cents as i32,
                &identifier,
                now,
            )
            .await
            {
                eprintln!("billing: meter report write failed: {error}");
            }
            true
        }
        Err(error) => {
            eprintln!(
                "billing: meter event for {} {month} failed: {error:?}",
                account.user_id
            );
            false
        }
    }
}

// ---- The periodic tick (`services/billing/{meter,gate}.ts`) ------------------------------------

/// What a billing tick reads and where it sends: the Worker cron and the self-hosted interval build
/// it from their state (`BillingRuntime` in `services/billing/meter.ts`).
#[derive(Default)]
pub struct BillingTickDeps<'a> {
    /// `deps.billing`: FullRevenue's own Stripe configuration, when the deployment has one.
    pub config: Option<&'a BillingConfig>,
    /// The deployment's Stripe transport; without one no Stripe call can be made.
    pub stripe: Option<&'a dyn StripeGateway>,
    /// `deps.mailer`: where the gate and usage emails go.
    pub mailer: Option<&'a dyn Mailer>,
    /// `deps.publicUrl`: the dashboard links in emails (`https://up.vocostar.com` when unset).
    pub public_url: Option<&'a str>,
    /// Run the hourly steps even when the hour was already claimed (tests, a manual run).
    pub force: bool,
    /// `runGate` only: hold new deliveries, nothing else (a request-kicked run; the cron releases).
    pub hold_only: bool,
}

/// What the billing tick did (`runBilling`'s work count, with the parts named).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BillingTickReport {
    /// `runBilling`'s return: the meter rows written, the emails sent and the accounts reconciled.
    pub work: u64,
    pub reconciled: usize,
    pub projects: u64,
    pub reported: usize,
    pub notices: usize,
}

/// What the gate tick did (`runGate`'s work count, with the parts named).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GateTickReport {
    pub work: u64,
    pub held: u64,
    pub released: u64,
    pub expired: u64,
    pub marked_live: usize,
    pub notices: usize,
}

/// Why a tick could not run: no database, or the database failed.
#[derive(Debug)]
pub enum BillingTickError {
    /// The deployment has no `FULLREVENUE_DATABASE_URL`; the tick is off.
    NoDatabase,
    Connect(fr_db::ConnectError),
    Db(fr_db::models::QueryError),
}

impl std::fmt::Display for BillingTickError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDatabase => f.write_str("no database URL configured"),
            Self::Connect(error) => error.fmt(f),
            Self::Db(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BillingTickError {}

impl From<fr_db::ConnectError> for BillingTickError {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::Connect(error)
    }
}

impl From<fr_db::models::QueryError> for BillingTickError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Db(error)
    }
}

/// `runBilling`: one billing pass — meter every owned project, report each account's bill to
/// Stripe when it changed, send usage emails, and (once an hour) reconcile the accounts Stripe
/// knows. Opens one connection to `database_url` and closes it before returning.
pub async fn run_billing_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<BillingTickReport, BillingTickError> {
    let database_url = database_url.ok_or(BillingTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let report = billing_pass(&client, now, deps).await;
    drop(client);
    report
}

/// `runGate`: the go-live gate's part of a tick — hold the deliveries of paused accounts, then on
/// the cron release what Pro turned back on, mark accounts that went live and send the gate's
/// emails.
pub async fn run_gate_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<GateTickReport, BillingTickError> {
    if stripe_problem_of(deps.config).is_some() {
        return Ok(GateTickReport::default());
    }
    let database_url = database_url.ok_or(BillingTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let report = gate_pass(&client, now, deps).await;
    drop(client);
    report
}

async fn billing_pass(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<BillingTickReport, BillingTickError> {
    let month = month_of(now);
    // Usage emails point at the upgrade: none goes out until Stripe is set up.
    let ready = stripe_problem_of(deps.config).is_none();
    let mut report = BillingTickReport::default();
    // The safety net for lost or failed webhooks: re-read unsettled accounts from Stripe, once an
    // hour. The hour is claimed with a row (billing_notices, system user), so overlapping cron runs
    // and months without usage rows never run it twice.
    if ready
        && (deps.force
            || fr_db::billing::claim(
                client,
                SYSTEM_USER,
                &format!("reconcile:{}", now.format("%Y-%m-%dT%H")),
                now,
            )
            .await?)
    {
        if let Err(error) =
            fr_db::billing::expire_notices(client, SYSTEM_USER, now - Duration::days(7)).await
        {
            eprintln!("billing: notice prune failed: {error}");
        }
        match reconcile_accounts(client, now, deps).await {
            Ok(reconciled) => report.reconciled = reconciled,
            Err(error) => eprintln!("billing: reconcile failed: {error}"),
        }
    }
    if !deps.force
        && let Some(last) = fr_db::billing::last_usage_computed_at(client, &month).await?
        && now - last < Duration::hours(1)
    {
        report.work = report.reconciled as u64;
        return Ok(report);
    }
    let months = if now.day() <= 2 {
        vec![previous_month(&month), month.clone()]
    } else {
        vec![month.clone()]
    };
    let plans = plans_from(deps.config.and_then(|config| config.plans_json.as_deref()));
    for current in months {
        let Some((start, end)) = month_bounds(&current) else {
            continue;
        };
        report.projects += fr_db::billing::meter_month(client, &current, start, end, now).await?;
        for user_id in fr_db::billing::usage_owners(client, &current).await? {
            let account = fr_db::billing::account(client, &user_id).await?;
            let plan = plan_of(
                &plans,
                account.as_ref().map(|account| account.plan.as_str()),
            );
            let usage = fr_db::billing::account_usage(client, &user_id, &current).await?;
            let tracked = round2(usage.iter().map(|row| row.tracked_revenue_usd).sum::<f64>());
            let cents = bill_cents(&plan, tracked);
            if current == month && ready {
                report.notices +=
                    usage_notices(client, now, deps, &user_id, &plan, &current, tracked, cents)
                        .await?;
            }
            if report_meter(
                client,
                deps.config,
                deps.stripe,
                now,
                account.as_ref(),
                &plan,
                &current,
                cents,
            )
            .await
            {
                report.reported += 1;
            }
        }
    }
    report.work =
        report.projects + report.notices as u64 + report.reconciled as u64 + report.reported as u64;
    Ok(report)
}

async fn gate_pass(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<GateTickReport, BillingTickError> {
    let held =
        fr_db::billing::hold_and_release(client, now, HOLD_DAYS as i32, !deps.hold_only).await?;
    let mut report = GateTickReport {
        held: held.held,
        released: held.released,
        expired: held.expired,
        work: held.held + held.released + held.expired,
        ..GateTickReport::default()
    };
    if deps.hold_only {
        return Ok(report);
    }
    if deps.force
        || fr_db::billing::claim(
            client,
            SYSTEM_USER,
            &format!("gate:{}", now.timestamp_millis() / 600_000),
            now,
        )
        .await?
    {
        report.marked_live = fr_db::billing::mark_live(
            client,
            now,
            gate_shipped(),
            GRACE_DAYS as i32,
            EXISTING_GRACE_DAYS as i32,
        )
        .await?
        .len();
        report.notices = live_notices(client, now, deps).await?;
    }
    report.work = report.held
        + report.released
        + report.expired
        + report.marked_live as u64
        + report.notices as u64;
    Ok(report)
}

/// `reconcileAccounts`: re-reads accounts that have a Stripe customer and are not settled, so a
/// lost webhook is repaired within the hour. At most `max` accounts a run, in a window that moves
/// every hour.
async fn reconcile_accounts(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<usize, BillingTickError> {
    const MAX: usize = 200;
    let since = now - Duration::days(7);
    let rows = fr_db::billing::reconcile_candidates(client, since).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let batch: Vec<(String, String)> = if rows.len() <= MAX {
        rows
    } else {
        let start = ((now.timestamp_millis() / 3_600_000) * MAX as i64)
            .rem_euclid(rows.len() as i64) as usize;
        (0..MAX)
            .map(|i| rows[(start + i) % rows.len()].clone())
            .collect()
    };
    let Some(config) = deps.config else {
        return Ok(0);
    };
    let mut reconciled = 0;
    let mail = BillingMail {
        mailer: deps.mailer,
        public_url: deps.public_url,
    };
    for (user_id, customer) in batch {
        match sync_customer_at(
            client,
            config,
            deps.stripe,
            now,
            &customer,
            Some(&user_id),
            mail,
        )
        .await
        {
            Ok(_) => reconciled += 1,
            Err(error) => eprintln!("billing: reconcile of {user_id} failed: {error:?}"),
        }
    }
    Ok(reconciled)
}

/// `liveNotices`: at most three emails per go-live, only to accounts without a plan — the first
/// live sale (with the date), a reminder two days before it, and the pause. Each once.
async fn live_notices(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
) -> Result<usize, BillingTickError> {
    let base = base_url(deps.public_url);
    let mut sent = 0;
    for row in fr_db::billing::live_notice_accounts(client).await? {
        let Some(ends) = row.grace_ends_at else {
            continue;
        };
        let tag = ends.timestamp_millis().to_string();
        let kind = if now >= ends {
            "paused"
        } else if now >= ends - Duration::days(2) {
            "reminder"
        } else {
            "grace"
        };
        // An account that lost Pro because every payment failed already got the unpaid email.
        if kind == "paused" && row.status == "unpaid" {
            continue;
        }
        // A reminder or pause first seen late still goes out once; the first-sale email is skipped
        // once the reminder is due.
        let won =
            fr_db::billing::claim(client, &row.user_id, &format!("live_{kind}:{tag}"), now).await?;
        if kind != "grace" {
            fr_db::billing::claim(client, &row.user_id, &format!("live_grace:{tag}"), now).await?;
        }
        if kind == "paused" {
            fr_db::billing::claim(client, &row.user_id, &format!("live_reminder:{tag}"), now)
                .await?;
        }
        if !won {
            continue;
        }
        // 30 days instead of 14: live before the gate shipped, so "your first live sale" is wrong.
        let existing = row
            .live_at
            .is_some_and(|live_at| ends - live_at > Duration::days(GRACE_DAYS));
        let mail = billing_live_email(&base, kind, ends, existing);
        if try_send(deps.mailer, &row.email, mail).await {
            sent += 1;
        }
    }
    Ok(sent)
}

/// Pro's usage emails once per account, month and threshold: the cap, and near and past the
/// Enterprise ceiling.
#[allow(clippy::too_many_arguments)]
async fn usage_notices(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    deps: &BillingTickDeps<'_>,
    user_id: &str,
    plan: &Plan,
    month: &str,
    tracked: f64,
    cents: i64,
) -> Result<usize, BillingTickError> {
    let mut keys: Vec<(&str, f64)> = Vec::new();
    if plan.rate > 0.0 {
        if let Some(cap) = plan.cap_usd
            && cents >= (cap * 100.0).round() as i64
        {
            keys.push(("cap", cap));
        }
        if let Some(limit) = plan.limit_usd {
            if tracked >= limit {
                keys.push(("ceiling_100", limit));
            } else if tracked >= 0.8 * limit {
                keys.push(("ceiling_80", limit));
            }
        }
    }
    if keys.is_empty() {
        return Ok(0);
    }
    let Some(user) = fr_db::settings::user(client, user_id).await? else {
        return Ok(0);
    };
    let base = base_url(deps.public_url);
    let mut sent = 0;
    for (key, limit) in keys {
        // 100% implies 80%: do not send both the same hour.
        let extra: &[&str] = if key == "ceiling_100" {
            &["ceiling_80"]
        } else {
            &[]
        };
        let won = fr_db::billing::claim(client, user_id, &format!("{month}:{key}"), now).await?;
        for x in extra {
            fr_db::billing::claim(client, user_id, &format!("{month}:{x}"), now).await?;
        }
        if !won {
            continue;
        }
        let mail = billing_usage_email(&base, key, month, tracked, limit, cents as f64 / 100.0);
        if try_send(deps.mailer, &user.email, mail).await {
            sent += 1;
        }
    }
    Ok(sent)
}

/// `previousMonth`: the month before `month` ("YYYY-MM").
fn previous_month(month: &str) -> String {
    month_bounds(month)
        .and_then(|(start, _)| start.checked_sub_signed(Duration::days(1)))
        .map(month_of)
        .unwrap_or_else(|| month.to_owned())
}

// ---- Mail ------------------------------------------------------------------------------------

/// `trySend`: false without a mailer, and when the provider refuses.
async fn try_send(
    mailer: Option<&dyn Mailer>,
    to: &str,
    (subject, text, html): (String, String, String),
) -> bool {
    let Some(mailer) = mailer else {
        return false;
    };
    matches!(
        mailer
            .send(OutgoingMail {
                to: to.to_owned(),
                subject,
                text,
                html,
                reply_to: None,
                headers: Vec::new(),
                from_name: None,
                from: None,
            })
            .await,
        Ok(true)
    )
}

/// `deps.publicUrl`, trimmed of trailing slashes, defaulting to the hosted dashboard.
fn base_url(public_url: Option<&str>) -> String {
    let base = public_url.unwrap_or("https://up.vocostar.com");
    base.trim_end_matches('/').to_owned()
}

/// `billingUrl`.
fn billing_url(base: &str) -> String {
    format!("{base}/account/billing")
}

/// `settingsUrl`.
pub(crate) fn settings_url(base: &str) -> String {
    format!("{base}/account/notifications")
}

/// `usd(n)`: `$1,000`, or two decimals when the amount has cents.
fn usd(amount: f64) -> String {
    let cents = (amount * 100.0).round() as i64;
    let whole = cents / 100;
    let rest = (cents % 100).abs();
    let mut digits = whole.to_string();
    let mut grouped = String::new();
    while digits.len() > 3 {
        let split = digits.len() - 3;
        grouped.insert_str(0, &format!(",{}", &digits[split..]));
        digits.truncate(split);
    }
    grouped.insert_str(0, &digits);
    if rest == 0 {
        format!("${grouped}")
    } else {
        format!("${grouped}.{rest:02}")
    }
}

/// `toLocaleDateString("en-US", { month: "long", day: "numeric", timeZone: "UTC" })`.
fn long_date(at: DateTime<Utc>) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    format!("{} {}", MONTHS[(at.month0() as usize).min(11)], at.day())
}

/// `new Date(`${month}-01T00:00:00Z`).toLocaleDateString(..., { month: "long", year: "numeric" })`.
fn month_name(month: &str) -> String {
    month_bounds(month)
        .map(|(start, _)| {
            long_date(start)
                .split_once(' ')
                .map(|(name, _)| format!("{name} {}", start.year()))
                .unwrap_or_else(|| month.to_owned())
        })
        .unwrap_or_else(|| month.to_owned())
}

/// One rendered email (`Rendered`): subject, plain text and HTML.
pub(crate) type Rendered = (String, String, String);

/// `esc`.
fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `layout(...)`: the branded shell the billing emails share (headings, paragraphs, one button,
/// the small print under it, the reason line and the notification-settings link).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout(
    subject: &str,
    preheader: &str,
    heading: &str,
    paragraphs: &[String],
    button: &str,
    url: &str,
    after: &[String],
    reason: &str,
    settings: &str,
) -> Rendered {
    let mut text = String::new();
    text.push_str(heading);
    text.push_str("\n\n");
    for paragraph in paragraphs {
        text.push_str(paragraph);
        text.push_str("\n\n");
    }
    text.push_str(button);
    text.push_str(": ");
    text.push_str(url);
    text.push_str("\n\n");
    for line in after {
        text.push_str(line);
        text.push_str("\n\n");
    }
    text.push_str("--\n");
    text.push_str(reason);
    text.push_str("\nFullRevenue · Notification settings: ");
    text.push_str(settings);
    let after_html = after
        .iter()
        .map(|line| {
            format!(
                "<p style=\"margin:0 0 12px;font-size:13px;line-height:20px;color:#525252;\">{}</p>",
                escape_html(line)
            )
        })
        .collect::<String>();
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title>\
</head><body style=\"margin:0;padding:0;background:#FFFFFF;font-family:Manrope,-apple-system,\
BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#0A0A0A;\">\
<div style=\"display:none;max-height:0;overflow:hidden;opacity:0;\">{preheader}</div>\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\">\
<tr><td align=\"center\" style=\"padding:32px 16px;\"><table role=\"presentation\" width=\"600\" \
cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:600px;\"><tr><td>\
<h1 style=\"margin:0 0 16px;font-size:22px;line-height:30px;font-weight:600;color:#0A0A0A;\">{heading}</h1>\
{paragraphs}\
<p style=\"margin:8px 0 24px;\"><a href=\"{url}\" style=\"display:inline-block;padding:12px 20px;\
background:#0A0A0A;color:#FFFFFF;font-size:13px;font-weight:600;text-decoration:none;\">{button}</a></p>\
{after_html}\
</td></tr><tr><td style=\"border-top:1px solid #E5E5E5;padding:20px 0 0;font-size:12px;line-height:18px;color:#737373;\">\
{reason}<br>FullRevenue · <a href=\"{settings}\" style=\"color:#737373;\">Notification settings</a>\
</td></tr></table></td></tr></table></body></html>",
        title = escape_html(subject),
        preheader = escape_html(preheader),
        heading = escape_html(heading),
        paragraphs = paragraphs
            .iter()
            .map(|paragraph| format!(
                "<p style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:#0A0A0A;\">{}</p>",
                escape_html(paragraph)
            ))
            .collect::<String>(),
        url = escape_html(url),
        button = escape_html(button),
        after_html = after_html,
        reason = escape_html(reason),
        settings = escape_html(settings),
    );
    (subject.to_owned(), text, html)
}

/// `billingPaymentEmail`: the three dunning emails of `webhook.ts` — the failed charge, Pro ended
/// after the retries, and the payment that went through. One button to the Billing page, the
/// invoice link under it when Stripe has one, and the plan's copy verbatim.
fn billing_payment_email(
    base: &str,
    kind: &str,
    amount: f64,
    invoice_url: Option<&str>,
) -> Rendered {
    let (subject, heading, body, button): (String, String, Vec<String>, &str) = match kind {
        "unpaid" => (
            "Your FullRevenue Pro plan ended".to_owned(),
            "Pro ended because the payment failed".to_owned(),
            vec![
                format!(
                    "We could not collect {} after several tries, so your Pro plan ended. Live \
                     charts, customer data and webhooks are paused; your apps keep working and \
                     every purchase still unlocks.",
                    usd(amount)
                ),
                "Pay the open invoice and start Pro again from the Billing page to turn everything \
                 back on."
                    .to_owned(),
            ],
            "Open billing",
        ),
        "recovered" => (
            "Your FullRevenue payment went through".to_owned(),
            "Thanks, you are all set".to_owned(),
            vec![format!(
                "We received your payment of {}. Your Pro plan is active.",
                usd(amount)
            )],
            "Open billing",
        ),
        _ => (
            "Your FullRevenue payment failed".to_owned(),
            "We could not charge your card".to_owned(),
            vec![
                format!(
                    "The payment of {} for FullRevenue Pro did not go through. Stripe tries again \
                     over the next days.",
                    usd(amount)
                ),
                "Your apps and your dashboard keep working while it does. Update your card to \
                 settle the invoice."
                    .to_owned(),
            ],
            "Update payment method",
        ),
    };
    let after: Vec<String> = invoice_url
        .map(|url| vec![format!("Invoice: {url}")])
        .unwrap_or_default();
    layout(
        &subject,
        &body[0],
        &heading,
        &body,
        button,
        &billing_url(base),
        &after,
        "You received this because you pay for FullRevenue Cloud.",
        &settings_url(base),
    )
}

/// `billingLiveEmail`: the first live sale, the reminder two days before the days end, and the
/// pause. Plain ASCII, one button.
fn billing_live_email(
    base: &str,
    kind: &str,
    grace_ends_at: DateTime<Utc>,
    existing: bool,
) -> Rendered {
    let date = long_date(grace_ends_at);
    let price = "Pro costs $0 until your apps make $10,000 a month, then 0.5% of revenue above \
                 that, never more than $999 a month.";
    let (subject, heading, body): (String, String, Vec<String>) = match kind {
        "reminder" => (
            format!("Start Pro by {date} to keep your live data"),
            "Two days left to start Pro".to_owned(),
            vec![
                format!(
                    "On {date}, live charts, customer data and webhooks pause for accounts \
                     without a plan. Your app keeps working and every purchase still unlocks."
                ),
                price.to_owned(),
            ],
        ),
        "paused" => (
            "Your live data and webhooks are paused".to_owned(),
            "Live data is paused".to_owned(),
            vec![
                "Your account has no plan, so live charts, customer data and exports are paused, \
                 and webhooks for live purchases are held. Your app still works and every purchase \
                 still unlocks."
                    .to_owned(),
                format!("Start Pro to see your data again and send the held webhooks. {price}"),
            ],
        ),
        _ => {
            if existing {
                (
                    format!("Live apps on FullRevenue now need Pro, by {date}"),
                    "Live apps now start Pro".to_owned(),
                    vec![
                        format!(
                            "Your apps already sell through FullRevenue. From now on, apps with \
                             live purchases need Pro: start it by {date} to keep live charts, \
                             customer data and webhooks running. Your app keeps working and every \
                             purchase still unlocks."
                        ),
                        price.to_owned(),
                    ],
                )
            } else {
                (
                    "FullRevenue recorded your first live sale".to_owned(),
                    "Your app is live on FullRevenue".to_owned(),
                    vec![
                        format!(
                            "FullRevenue just recorded a live purchase in your app. Start Pro by \
                             {date} to keep live charts, customer data and webhooks running."
                        ),
                        price.to_owned(),
                    ],
                )
            }
        }
    };
    layout(
        &subject,
        &body[0],
        &heading,
        &body,
        "Start Pro",
        &billing_url(base),
        &[],
        "You received this because you own a project with live purchases on FullRevenue Cloud.",
        &settings_url(base),
    )
}

/// `billingUsageEmail`: Pro's cap, and near and past the Enterprise ceiling.
fn billing_usage_email(
    base: &str,
    kind: &str,
    month: &str,
    tracked: f64,
    limit: f64,
    bill: f64,
) -> Rendered {
    let name = month_name(month);
    let (subject, heading, body): (String, String, Vec<String>) = match kind {
        "cap" => (
            format!("Your FullRevenue bill for {name} reached the $999 cap"),
            "You will not pay more this month".to_owned(),
            vec![
                format!(
                    "Your apps tracked {} in {name}, so your Pro bill reached its cap of {}.",
                    usd(tracked),
                    usd(bill)
                ),
                "Revenue above this point is free for the rest of the month.".to_owned(),
            ],
        ),
        "ceiling_100" => (
            format!("Your apps passed {} tracked revenue in {name}", usd(limit)),
            "Your apps outgrew Pro".to_owned(),
            vec![
                format!(
                    "Your apps tracked {} in {name}, above Pro's {} a month.",
                    usd(tracked),
                    usd(limit)
                ),
                "Nothing changes in your apps, and your bill stays capped. Reply to this email \
                 and we will set up FullRevenue Enterprise with you."
                    .to_owned(),
            ],
        ),
        _ => (
            format!("Your apps are near {} a month", usd(limit)),
            "Close to the top of Pro".to_owned(),
            vec![
                format!(
                    "Your apps tracked {} in {name}. Pro is for apps up to {} a month.",
                    usd(tracked),
                    usd(limit)
                ),
                "Above that, FullRevenue Enterprise adds volume pricing, a support promise and an \
                 uptime SLA. Reply to this email to talk about it."
                    .to_owned(),
            ],
        ),
    };
    layout(
        &subject,
        &body[0],
        &heading,
        &body,
        "See your usage",
        &billing_url(base),
        &[],
        "You received this because you own projects on FullRevenue Cloud.",
        &settings_url(base),
    )
}

// ---- Session and answers ----------------------------------------------------------------------

fn error_response(status: StatusCode, kind: &str, message: &str) -> Response {
    (
        status,
        axum::Json(json!({ "object": "error", "type": kind, "message": message })),
    )
        .into_response()
}

/// The Cloud check every billing route makes first (`r.use` in `routes/billing.ts`).
fn cloud_or_404(state: &AppState) -> Option<Response> {
    (state.edition() != Edition::Cloud).then(|| {
        error_response(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Billing is only on FullRevenue Cloud.",
        )
    })
}

async fn session_user(
    state: &AppState,
    client: &fr_db::Client,
    headers: &HeaderMap,
) -> Result<Option<fr_db::auth::UserRow>, V2Error> {
    let Some(sid) = v2::session_cookie(headers) else {
        return Ok(None);
    };
    Ok(fr_db::auth::session_user(client, &sid, state.now()).await?)
}

/// `writeGuard`: cross-site and same-site dashboard writes are refused.
fn write_guard(headers: &HeaderMap) -> bool {
    matches!(
        headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok()),
        Some("cross-site") | Some("same-site")
    )
}

/// `linkBase(deps, requestOrigin)`.
fn base(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    state
        .public_url()
        .map(str::to_owned)
        .or_else(|| Some(crate::offerings::request_origin(headers, uri)))
        .filter(|origin| !origin.is_empty())
        .unwrap_or_else(|| "http://localhost:8787".to_owned())
        .trim_end_matches('/')
        .to_owned()
}

fn account_plan_value(plan: Option<&str>) -> &'static str {
    account_plan_of(plan)
}

// ---- Routes -----------------------------------------------------------------------------------

async fn billing(
    State(state): State<AppState>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Some(response) = cloud_or_404(&state) {
        return response;
    }
    match billing_answer(&state, &query, &headers, &uri).await {
        Ok(body) => axum::Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

async fn billing_answer(
    state: &AppState,
    query: &[(String, String)],
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let _ = uri;
    let client = database(state).await?;
    let Some(user) = session_user(state, &client, headers).await? else {
        return Err(V2Error::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in to see billing.",
        ));
    };
    let now = state.now();
    let month = month_of(now);
    let mut account = fr_db::billing::account(&client, &user.id).await?;
    // Back from Checkout (?sync=1): read Stripe now, at most once every 5 seconds per account.
    if v2::first(query, "sync") == Some("1")
        && account
            .as_ref()
            .and_then(|account| account.stripe_customer_id.as_deref())
            .is_some()
        && stripe_problem(state).is_none()
    {
        let key = format!("sync:{}:{}", user.id, now.timestamp_millis() / 5000);
        if fr_db::billing::claim(&client, "__billing__", &key, now).await?
            && let (Some(config), Some(customer)) = (
                state.billing(),
                account
                    .as_ref()
                    .and_then(|account| account.stripe_customer_id.clone()),
            )
        {
            if let Err(error) =
                sync_customer(state, &client, config, &customer, Some(&user.id)).await
            {
                eprintln!("billing: sync on return from Checkout failed: {error:?}");
            }
            account = fr_db::billing::account(&client, &user.id).await?;
        }
    }
    let plans = plans_from(
        state
            .billing()
            .and_then(|config| config.plans_json.as_deref()),
    );
    let plan = plan_of(
        &plans,
        account.as_ref().map(|account| account.plan.as_str()),
    );
    let usage_rows = fr_db::billing::account_usage(&client, &user.id, &month).await?;
    let mut projects: Vec<Value> = usage_rows
        .iter()
        .map(|row| {
            json!({
                "project_id": row.project_id,
                "name": row.project_name,
                "tracked_revenue_usd": row.tracked_revenue_usd,
                "transactions": row.transactions,
            })
        })
        .collect();
    projects.sort_by(|a, b| {
        b["tracked_revenue_usd"]
            .as_f64()
            .partial_cmp(&a["tracked_revenue_usd"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let total = round2(
        usage_rows
            .iter()
            .map(|row| row.tracked_revenue_usd)
            .sum::<f64>(),
    );
    let owned = fr_db::billing::owned_projects(&client, &user.id).await?;
    for (id, name) in owned {
        if !projects
            .iter()
            .any(|project| project["project_id"].as_str() == Some(id.as_str()))
        {
            projects.push(json!({
                "project_id": id,
                "name": name,
                "tracked_revenue_usd": 0,
                "transactions": 0,
            }));
        }
    }
    let computed_at = usage_rows
        .iter()
        .map(|row| row.computed_at.timestamp_millis())
        .max();
    let pro = plan_of(&plans, Some("pro"));
    let invoices = fr_db::billing::invoices(&client, &user.id, 24).await?;
    let (_, period_end) = month_bounds(&month).unwrap_or((now, now));
    let gate = gate_of(account.as_ref(), now, gate_on(state));
    let mut flags = Vec::new();
    if account.as_ref().map(|account| account.status.as_str()) == Some("past_due") {
        flags.push("past_due");
    }
    if account.as_ref().map(|account| account.status.as_str()) == Some("unpaid") {
        flags.push("unpaid");
    }
    if gate.stage == "grace" {
        flags.push("live_grace");
    }
    if gate.stage == "paused" {
        flags.push("live_paused");
    }
    if plan.id == "pro"
        && plan.rate > 0.0
        && plan.limit_usd.is_some()
        && total > plan.limit_usd.unwrap_or(0.0)
    {
        flags.push("over_pro_limit");
    }
    let invoices: Vec<Value> = invoices
        .iter()
        .map(|invoice| {
            json!({
                "id": invoice.id,
                "number": invoice.number,
                "status": invoice.status,
                "amount_due": invoice.amount_due as f64 / 100.0,
                "amount_paid": invoice.amount_paid as f64 / 100.0,
                "currency": invoice.currency,
                "period_start": invoice.period_start.map(|at| at.timestamp_millis()),
                "period_end": invoice.period_end.map(|at| at.timestamp_millis()),
                "hosted_invoice_url": invoice.hosted_invoice_url,
                "invoice_pdf": invoice.invoice_pdf,
                "created_at": invoice.created_at.timestamp_millis(),
            })
        })
        .collect();
    Ok(json!({
        "object": "billing",
        "edition": "cloud",
        "account": {
            "plan": account_plan_value(account.as_ref().map(|account| account.plan.as_str())),
            "status": account.as_ref().map(|account| account.status.as_str()).unwrap_or("none"),
            "cancel_at": account.as_ref().and_then(|account| account.cancel_at).map(|at| at.timestamp_millis()),
            "current_period_end": account.as_ref().and_then(|account| account.current_period_end).map(|at| at.timestamp_millis()),
            "has_payment_method": account.as_ref().and_then(|account| account.stripe_customer_id.as_ref()).is_some(),
        },
        "gate": { "stage": gate.stage, "live_at": gate.live_at, "grace_ends_at": gate.grace_ends_at, "grace_days": GRACE_DAYS },
        "plans": plans,
        "usage": {
            "month": month,
            "tracked_revenue_usd": total,
            "projects": projects,
            "computed_at": computed_at,
            "bill_usd": bill_cents(&plan, total) as f64 / 100.0,
            "pro_bill_usd": bill_cents(&pro, total) as f64 / 100.0,
            "free_up_to_usd": pro.free_up_to_usd,
            "cap_usd": pro.cap_usd,
            "ceiling_usd": pro.limit_usd,
            "period_end": period_end.timestamp_millis(),
        },
        "flags": flags,
        "invoices": invoices,
        "stripe_ready": stripe_problem(state).is_none(),
        "stripe_problem": stripe_problem(state),
    }))
}

async fn checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Some(response) = cloud_or_404(&state) {
        return response;
    }
    match checkout_answer(&state, &headers, &uri, &body).await {
        Ok(body) => axum::Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn checkout_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let Some(user) = session_user(state, &client, headers).await? else {
        return Err(V2Error::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in first.",
        ));
    };
    if write_guard(headers) {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }
    let request = read_json(body)?;
    let plan = request.get("plan").and_then(Value::as_str);
    // "standard" is Pro's old name (dashboards open before 2026-10-05 still send it).
    if plan != Some("pro") && plan != Some("standard") {
        return Err(V2Error::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            "Only Pro starts with a self-serve checkout. For Enterprise, contact sales at \
             https://github.com/fullappio/fullrevenue/issues.",
        ));
    }
    if let Some(problem) = stripe_problem(state) {
        return Err(V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            problem,
        ));
    }
    let config = state.billing().cloned().ok_or_else(|| {
        V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "Billing is not set up on this server yet (no Stripe key).",
        )
    })?;
    let stripe = billing_stripe(state, &config);
    let account = fr_db::billing::account(&client, &user.id).await?;
    if account.as_ref().map(|account| account.plan.as_str()) == Some("enterprise") {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            "You are on Enterprise, which includes everything in Pro. Contact sales at \
             https://github.com/fullappio/fullrevenue/issues to change it.",
        ));
    }
    if account_plan_of(account.as_ref().map(|account| account.plan.as_str())) == "pro"
        && account
            .as_ref()
            .is_some_and(|account| ["active", "past_due"].contains(&account.status.as_str()))
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            "You are on Pro already. Manage it with Manage billing.",
        ));
    }
    let mut customer = account
        .as_ref()
        .and_then(|account| account.stripe_customer_id.clone());
    let mut replacing: Option<String> = None;
    if let Some(existing) = customer.clone() {
        let result = sync_customer(state, &client, &config, &existing, Some(&user.id)).await;
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                return Err(V2Error::new(
                    StatusCode::BAD_GATEWAY,
                    "server_error",
                    error.message,
                ));
            }
        };
        if let Some(result) = &result {
            if ["active", "past_due"].contains(&result.status.as_str()) {
                return Err(V2Error::new(
                    StatusCode::CONFLICT,
                    "resource_already_exists",
                    "You are on Pro already. Manage it with Manage billing.",
                ));
            }
            if result.status == "unpaid"
                && let Some(subscription) = result.subscription.as_deref()
            {
                let _ = stripe.cancel_subscription(subscription).await;
            }
            if result.missing {
                replacing = Some(existing.clone());
                customer = None;
            }
        }
        if let Some(existing) = customer.as_deref() {
            match stripe.open_checkouts(existing).await {
                Ok(checkouts) => {
                    for session in checkouts {
                        if let Some(id) = session.get("id").and_then(Value::as_str)
                            && let Err(error) = stripe.expire_checkout(id).await
                        {
                            eprintln!("billing: could not expire checkout {id}: {error:?}");
                        }
                    }
                }
                Err(error) => {
                    return Err(V2Error::new(
                        StatusCode::BAD_GATEWAY,
                        "server_error",
                        error.message,
                    ));
                }
            }
        }
    }
    let customer = match customer {
        Some(customer) => customer,
        None => {
            let customer = stripe
                .create_customer(
                    &user.email,
                    user.name.as_deref(),
                    &user.id,
                    replacing.as_deref(),
                )
                .await
                .map_err(|error| {
                    V2Error::new(StatusCode::BAD_GATEWAY, "server_error", error.message)
                })?;
            fr_db::billing::set_customer(&client, &user.id, &customer, state.now()).await?;
            customer
        }
    };
    let now = state.now();
    let anchor = {
        let (year, month) = if now.month() == 12 {
            (now.year() + 1, 1)
        } else {
            (now.year(), now.month() + 1)
        };
        Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0)
            .single()
            .unwrap_or(now)
    };
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok());
    let datafast = datafast_ids(cookie);
    let base = base(state, headers, uri);
    let session = stripe
        .create_checkout(
            &customer,
            &user.id,
            anchor,
            &datafast,
            &format!("{base}/account/billing?checkout=success"),
            &format!("{base}/account/billing?checkout=cancelled"),
        )
        .await
        .map_err(|error| V2Error::new(StatusCode::BAD_GATEWAY, "server_error", error.message))?;
    Ok(json!({
        "object": "checkout",
        "url": session.get("url").and_then(Value::as_str),
        "id": session.get("id").and_then(Value::as_str),
    }))
}

async fn portal(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Some(response) = cloud_or_404(&state) {
        return response;
    }
    match portal_answer(&state, &headers, &uri).await {
        Ok(body) => axum::Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn portal_answer(state: &AppState, headers: &HeaderMap, uri: &Uri) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let Some(user) = session_user(state, &client, headers).await? else {
        return Err(V2Error::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in first.",
        ));
    };
    if write_guard(headers) {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }
    if let Some(problem) = stripe_problem(state) {
        return Err(V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            problem,
        ));
    }
    let account = fr_db::billing::account(&client, &user.id).await?;
    let Some(customer) = account.and_then(|account| account.stripe_customer_id) else {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_missing",
            "There is no payment method yet. Start Pro first.",
        ));
    };
    let config = state.billing().cloned().ok_or_else(|| {
        V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "Billing is not set up on this server yet (no Stripe key).",
        )
    })?;
    let return_url = format!("{}/account/billing", base(state, headers, uri));
    let session = billing_stripe(state, &config)
        .create_portal(&customer, &return_url)
        .await
        .map_err(|error| V2Error::new(StatusCode::BAD_GATEWAY, "server_error", error.message))?;
    Ok(json!({
        "object": "portal",
        "url": session.get("url").and_then(Value::as_str),
    }))
}

/// `POST /v2/billing/stripe/webhook`.
async fn stripe_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(response) = cloud_or_404(&state) {
        return response;
    }
    match stripe_webhook_answer(&state, &headers, &body).await {
        Ok(body) => axum::Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn stripe_webhook_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let config = state.billing().cloned();
    let secret = config
        .as_ref()
        .map(|config| config.webhook_secret.clone())
        .filter(|secret| !secret.is_empty());
    let Some(secret) = secret else {
        return Err(V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "Billing webhooks are not set up on this server.",
        ));
    };
    let raw = String::from_utf8_lossy(body);
    let signature = headers
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok());
    if let Err(error) = verify_stripe_signature(
        &raw,
        signature,
        &secret,
        state.now().timestamp(),
        fr_stores::stripe::STRIPE_TOLERANCE_SECONDS,
    ) {
        return Err(V2Error::new(
            StatusCode::BAD_REQUEST,
            "authentication_error",
            error.to_string(),
        ));
    }
    let event: Value = serde_json::from_str(&raw).map_err(|_| {
        V2Error::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "The body is not JSON.",
        )
    })?;
    if let Some(problem) = stripe_problem(state) {
        return Err(V2Error::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            problem,
        ));
    }
    let config = config.expect("a webhook secret implies a billing config");
    let client = database(state).await?;
    let result = match handle_billing_event(state, &client, &config, &event).await {
        Ok(result) => result,
        Err(error) => {
            eprintln!(
                "billing: webhook {} {} failed: {error:?}",
                event
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                event.get("id").and_then(Value::as_str).unwrap_or_default()
            );
            return Err(V2Error {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                kind: "server_error",
                message: "Could not read Stripe; retry.".to_owned(),
                param: None,
                retryable: true,
            });
        }
    };
    // A new subscription gets this month's bill on the meter now, not at the next hourly pass.
    if event.get("type").and_then(Value::as_str) == Some("checkout.session.completed")
        && result == "subscribed"
    {
        let object = event
            .get("data")
            .and_then(|data| data.get("object"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let user_id = object
            .get("client_reference_id")
            .and_then(Value::as_str)
            .or_else(|| {
                object
                    .get("metadata")
                    .and_then(|metadata| metadata.get("fullrevenue_user_id"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_owned();
        if !user_id.is_empty() {
            report_account_now(state, &client, &config, &user_id).await;
        }
    }
    Ok(json!({ "received": true, "result": result }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bill_cents_matches_the_typescript_table() {
        let pro = default_plans()[0].clone();
        assert_eq!(
            [
                0.0,
                9_999.99,
                10_000.0,
                10_001.0,
                50_000.0,
                209_800.0,
                2_000_000.0
            ]
            .map(|tracked| bill_cents(&pro, tracked)),
            [0, 0, 0, 1, 20_000, 99_900, 99_900],
            "the TypeScript's billCents table"
        );
        assert_eq!(bill_cents(&pro, 10_000.99), 0);
        assert_eq!(bill_cents(&pro, 10_001.5), 1);
        assert_eq!(bill_cents(&pro, 0.0), 0);
        assert_eq!(bill_cents(&pro, 10_000.0), 0);
        assert_eq!(bill_cents(&pro, 10_001.0), 1, "one cent over is rounded up");
        assert_eq!(bill_cents(&pro, 20_000.0), 5_000, "0.5% of $10,000 over");
        assert_eq!(bill_cents(&pro, 1_000_000.0), 99_900);
        assert_eq!(
            bill_cents(&pro, 10_000_000.0),
            99_900,
            "the cap is $999 a month"
        );
        let no_plan = no_plan();
        assert_eq!(bill_cents(&no_plan, 50_000.0), 0);
        let enterprise = default_plans()[1].clone();
        assert_eq!(bill_cents(&enterprise, 50_000.0), 0, "billed by contract");
    }

    #[test]
    fn plans_from_renames_standard_and_drops_free() {
        let plans = plans_from(Some(
            r#"[{"id":"standard","name":"Cloud Standard","price_label":"$0","description":"x",
                 "free_up_to_usd":10000,"rate":0.005,"cap_usd":999,"limit_usd":1000000,
                 "self_serve":true},
                {"id":"free","name":"Free"}]"#,
        ));
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].id, "pro");
        assert_eq!(plans[0].name, "Pro", "Cloud Standard is Pro's old name");
        assert!(!plans[0].includes.is_empty(), "built-in includes fill in");
        assert_eq!(plans[0].audit_log_days, Some(CLOUD_AUDIT_LOG_DAYS));
    }

    #[test]
    fn a_custom_plan_table_keeps_its_numbers_and_fills_the_built_in_features() {
        // `billing.test.ts` ("reads FULLREVENUE_BILLING_PLANS").
        let plans = plans_from(Some(
            r#"[{"id":"standard","name":"Cloud Standard","price_label":"Custom","description":"x",
                 "free_up_to_usd":20000,"rate":0.004,"cap_usd":500,"limit_usd":null,
                 "self_serve":true}]"#,
        ));
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].id, "pro");
        assert_eq!(plans[0].name, "Pro");
        assert_eq!(plans[0].rate, 0.004);
        assert_eq!(plans[0].free_up_to_usd, 20_000.0);
        assert_eq!(plans[0].cap_usd, Some(500.0));
        assert_eq!(plans[0].ee_features, PRO_EE_FEATURES);
        assert_eq!(
            bill_cents(&plan_of(&plans, Some("standard")), 30_000.0),
            4_000,
            "0.4% of the $10,000 over"
        );
        assert_eq!(
            plan_of(&plans, Some("enterprise")).id,
            "enterprise",
            "a table without Enterprise keeps the built-in one"
        );
    }

    #[test]
    fn an_invalid_plan_table_falls_back_to_the_built_in_plans() {
        assert_eq!(plans_from(Some("not json")), default_plans());
        assert_eq!(plans_from(Some(r#"{"id":"pro"}"#)), default_plans());
        assert_eq!(
            plans_from(Some(r#"[{"id":"enterprise"}]"#)),
            default_plans(),
            "a table without Pro is refused"
        );
    }

    #[test]
    fn the_gate_stages_follow_the_typescript() {
        let now = DateTime::from_timestamp_millis(1_788_264_000_000).unwrap();
        let account =
            |plan: &str, live: Option<i64>, grace: Option<i64>| fr_db::billing::BillingAccountRow {
                user_id: "usr_1".to_owned(),
                plan: plan.to_owned(),
                status: "none".to_owned(),
                stripe_customer_id: None,
                stripe_subscription_id: None,
                current_period_end: None,
                cancel_at: None,
                standard_started_at: None,
                live_at: live.and_then(DateTime::from_timestamp_millis),
                grace_ends_at: grace.and_then(DateTime::from_timestamp_millis),
                updated_at: now,
                created_at: now,
            };
        let ms = now.timestamp_millis();
        assert_eq!(gate_of(None, now, false).stage, "off");
        assert_eq!(gate_of(None, now, true).stage, "building");
        assert_eq!(
            gate_of(Some(&account("pro", None, None)), now, true).stage,
            "active"
        );
        assert_eq!(
            gate_of(Some(&account("none", Some(ms), Some(ms + 1))), now, true).stage,
            "grace"
        );
        assert_eq!(
            gate_of(Some(&account("none", Some(ms), Some(ms - 1))), now, true).stage,
            "paused"
        );
        assert_eq!(
            gate_of(Some(&account("none", Some(ms), None)), now, true).stage,
            "paused"
        );
    }

    #[test]
    fn the_current_subscription_prefers_a_paying_one_that_is_not_ending() {
        let subs = vec![
            json!({"id":"sub_a","status":"active","created":1,"cancel_at_period_end":true}),
            json!({"id":"sub_b","status":"active","created":2}),
            json!({"id":"sub_c","status":"past_due","created":3}),
            json!({"id":"sub_d","status":"unpaid","created":4}),
        ];
        let (current, duplicates) = current_subscription(&subs, None);
        assert_eq!(current.unwrap()["id"], "sub_b");
        let ids: Vec<&str> = duplicates
            .iter()
            .map(|subscription| subscription["id"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            ids,
            vec!["sub_c", "sub_a"],
            "a paying one that is not ending comes first"
        );
        // A non-paying subscription only decides when nothing pays.
        let (current, duplicates) =
            current_subscription(&[json!({"id":"sub_x","status":"unpaid","created":1})], None);
        assert_eq!(current.unwrap()["id"], "sub_x");
        assert!(duplicates.is_empty());
        // The subscription on file wins over age among paying ones that are otherwise equal.
        let (current, _) = current_subscription(
            &[
                json!({"id":"sub_old","status":"active","created":1}),
                json!({"id":"sub_new","status":"active","created":2}),
            ],
            Some("sub_old"),
        );
        assert_eq!(current.unwrap()["id"], "sub_old");
    }

    #[test]
    fn status_of_covers_every_stripe_status() {
        assert_eq!(status_of("active"), ("active", "pro"));
        assert_eq!(status_of("trialing"), ("active", "pro"));
        assert_eq!(status_of("past_due"), ("past_due", "pro"));
        assert_eq!(status_of("unpaid"), ("unpaid", "none"));
        assert_eq!(status_of("incomplete"), ("incomplete", "none"));
        assert_eq!(status_of("paused"), ("paused", "none"));
        assert_eq!(status_of("canceled"), ("canceled", "none"));
    }

    #[test]
    fn datafast_ids_keep_only_plain_ids() {
        let ids = datafast_ids(Some(
            "datafast_visitor_id=abc12345; datafast_session_id=bad value; other=xyz",
        ));
        assert_eq!(ids.len(), 1);
        assert_eq!(ids["datafast_visitor_id"], "abc12345");
        assert!(datafast_ids(None).is_empty());
    }

    #[test]
    fn the_free_trial_counts_fourteen_days_and_standard_is_pro() {
        let now = DateTime::from_timestamp_millis(1_788_264_000_000).unwrap();
        let account =
            |plan: &str, status: &str, live: i64, grace: i64| fr_db::billing::BillingAccountRow {
                user_id: "usr_1".to_owned(),
                plan: plan.to_owned(),
                status: status.to_owned(),
                stripe_customer_id: None,
                stripe_subscription_id: None,
                current_period_end: None,
                cancel_at: None,
                standard_started_at: None,
                live_at: Some(now).map(|_| DateTime::from_timestamp_millis(live).unwrap()),
                grace_ends_at: DateTime::from_timestamp_millis(grace),
                updated_at: now,
                created_at: now,
            };
        let day = 86_400_000;
        let live = now.timestamp_millis();
        // Day 0: the first live sale starts 14 days.
        assert_eq!(
            gate_of(
                Some(&account("none", "none", live, live + 14 * day)),
                now,
                true
            )
            .stage,
            "grace"
        );
        // The last second of day 13 is still grace; day 14 (the end) is paused, like `now < ends`.
        assert_eq!(
            gate_of(
                Some(&account("none", "none", live - 13 * day, live + day - 1)),
                now,
                true
            )
            .stage,
            "grace"
        );
        assert_eq!(
            gate_of(
                Some(&account("none", "none", live - 14 * day, live)),
                now,
                true
            )
            .stage,
            "paused"
        );
        // Day 15 and later stay paused.
        assert_eq!(
            gate_of(
                Some(&account("none", "none", live - 15 * day, live - day)),
                now,
                true
            )
            .stage,
            "paused"
        );
        // "standard" is Pro's old id: an account written before 2026-10-05 is active.
        assert_eq!(account_plan_of(Some("standard")), "pro");
        assert_eq!(
            gate_of(
                Some(&account("standard", "active", live, live + day)),
                now,
                true
            )
            .stage,
            "active"
        );
        // A card that failed to pay keeps Pro, so the gate stays open.
        assert_eq!(
            gate_of(
                Some(&account("pro", "past_due", live, live + day)),
                now,
                true
            )
            .stage,
            "active"
        );
        // A canceled plan is no plan: paused once the days are over.
        assert_eq!(
            gate_of(
                Some(&account(
                    "none",
                    "canceled",
                    live - 20 * day,
                    live - 6 * day
                )),
                now,
                true
            )
            .stage,
            "paused"
        );
    }

    #[test]
    fn a_paused_gate_speaks_to_the_owner_a_key_or_a_teammate() {
        let owner = GateOwner {
            id: "usr_owner".to_owned(),
            name: Some("Paused Owner".to_owned()),
            email: "paused@example.com".to_owned(),
        };
        let own = "Live data is paused because this account has no plan. Start Pro on the Billing \
                   page: it costs $0 until your apps make $10,000 a month.";
        let key = "Live data is paused because this project's owner has no plan. The owner can start \
                   Pro on the Billing page: it costs $0 until their apps make $10,000 a month.";
        assert_eq!(paused_message(Some(&owner), Some("usr_owner")), own);
        assert_eq!(paused_message(None, Some("usr_owner")), own);
        assert_eq!(paused_message(Some(&owner), None), key);
        assert_eq!(
            paused_message(Some(&owner), Some("usr_viewer")),
            "Live data is paused because the project owner, Paused Owner, has not started Pro. Ask \
             them to start it on their Billing page: it costs $0 until their apps make $10,000 a \
             month."
        );
        // No name: the email stands in.
        let nameless = GateOwner {
            name: None,
            ..owner
        };
        assert!(paused_message(Some(&nameless), Some("usr_viewer")).contains("paused@example.com"));
    }

    #[test]
    fn previous_month_crosses_the_year() {
        assert_eq!(previous_month("2026-01"), "2025-12");
        assert_eq!(previous_month("2026-09"), "2026-08");
    }

    #[test]
    fn usd_and_dates_match_the_email_copy() {
        assert_eq!(usd(1_000.0), "$1,000");
        assert_eq!(usd(1_234.5), "$1,234.50");
        assert_eq!(usd(0.0), "$0");
        let at = DateTime::parse_from_rfc3339("2026-10-06T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(long_date(at), "October 6");
        assert_eq!(month_name("2026-09"), "September 2026");
    }

    #[test]
    fn month_helpers_use_utc_calendar_months() {
        let now = DateTime::parse_from_rfc3339("2026-01-31T23:59:59Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(month_of(now), "2026-01");
        let (start, end) = month_bounds("2026-12").unwrap();
        assert_eq!(start.to_rfc3339(), "2026-12-01T00:00:00+00:00");
        assert_eq!(end.to_rfc3339(), "2027-01-01T00:00:00+00:00");
    }

    #[test]
    fn the_dunning_emails_carry_the_typescript_copy() {
        let base = "https://app.example";
        let (subject, text, html) = billing_payment_email(
            base,
            "failed",
            29.0,
            Some("https://invoice.stripe.test/in_1"),
        );
        assert_eq!(subject, "Your FullRevenue payment failed");
        assert!(text.contains("We could not charge your card"));
        assert!(text.contains("The payment of $29 for FullRevenue Pro did not go through."));
        assert!(text.contains("Update payment method: https://app.example/account/billing"));
        assert!(text.contains("Invoice: https://invoice.stripe.test/in_1"));
        assert!(text.contains("You received this because you pay for FullRevenue Cloud."));
        assert!(html.contains("We could not charge your card"));

        let (subject, text, _) = billing_payment_email(base, "unpaid", 29.0, None);
        assert_eq!(subject, "Your FullRevenue Pro plan ended");
        assert!(text.contains("Pro ended because the payment failed"));
        assert!(text.contains(
            "We could not collect $29 after several tries, so your Pro plan ended. Live charts, \
             customer data and webhooks are paused; your apps keep working and every purchase \
             still unlocks."
        ));
        assert!(text.contains("Open billing: https://app.example/account/billing"));
        assert!(!text.contains("Invoice:"), "no invoice link without one");

        let (subject, text, _) = billing_payment_email(base, "recovered", 29.0, None);
        assert_eq!(subject, "Your FullRevenue payment went through");
        assert!(text.contains("We received your payment of $29. Your Pro plan is active."));
    }
}
