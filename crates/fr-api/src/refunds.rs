//! Refund Control (`services/refunds.ts`, `prd/lifecycle/PRD.md`): policies decide how this server
//! answers Apple's CONSUMPTION_REQUEST with the App Store Server API's Send Consumption Information
//! (V2; V1 for Advanced Commerce API transactions) and the app's In-App Purchase key, inside
//! Apple's 12-hour window. Every refund we learn of (Apple REFUND or REFUND_DECLINED, Google voided
//! purchases, Stripe and Amazon refunds) is a row in `refund_requests`, which feeds the Refund
//! Control cards.
//!
//! The Apple call goes through the deployment's [`crate::AppleGateway`]; tests inject a fake.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, TimeZone, Utc};
use fr_db::customers::{CustomerFullRow, RefundCustomer, ScanContext};
use fr_db::refund_control::{self, Attempt, RefundRequest, RequestValues};
use fr_stores::apple::{
    AppStoreServerApi, AppleEnv, AppleErrorKind, AppleRequest, AppleResponse, AppleTransaction,
    AppleTransport, ConsumptionDeliveryStatus, ConsumptionRequestV1, ConsumptionRequestV2,
    ConsumptionVersion, RefundPreference, consumption_version_of, consumption_version_of_body,
};
use serde_json::Value;

use crate::AppState;
use crate::apple_client::AppleGateway;
use fr_db::models::QueryError;

/// Apple's window to answer a CONSUMPTION_REQUEST.
pub(crate) const APPLE_WINDOW_MS: i64 = 12 * 3_600_000;
/// Stop retrying this long before Apple's deadline.
const DEADLINE_MARGIN_MS: i64 = 5 * 60_000;
const RETRY_STEPS_MS: [i64; 3] = [5 * 60_000, 15 * 60_000, 3_600_000];
/// Most retries one tick sends (each is one App Store call); the rest wait for the next tick.
pub(crate) const RETRIES_PER_TICK: i64 = 20;
/// A claimed retry is not picked up by another tick for this long, so two overlapping ticks never
/// answer twice.
const CLAIM_MS: i64 = 2 * 60_000;

const NO_CONSENT: &str = "Customer consent is not confirmed in Refund Control settings, so Apple gets no consumption information.";

// ---------- Policies ----------

/// The policy that decided, and its preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decision {
    pub policy_id: Option<String>,
    pub policy_name: String,
    pub preference: String,
}

/// `choosePolicy`: the first policy (by position) whose rules match decides; none matching uses
/// the default. A policy with no conditions matches everyone.
fn choose_policy(
    policies: &[fr_db::lifecycle::RefundPolicyRow],
    ctx: &ScanContext,
    now: i64,
    default_preference: &str,
) -> Decision {
    for policy in policies {
        let Ok(rules) = fr_db::audiences::parse_rules(&policy.rules) else {
            eprintln!(
                "Refund Control: the rules of policy {} cannot be read",
                policy.id
            );
            continue;
        };
        if fr_db::audiences::rules_match(ctx, &rules, now) {
            return Decision {
                policy_id: Some(policy.id.clone()),
                policy_name: policy.name.clone(),
                preference: policy.preference.clone(),
            };
        }
    }
    Decision {
        policy_id: None,
        policy_name: "Default policy".to_owned(),
        preference: default_preference.to_owned(),
    }
}

async fn settings_for(
    client: &fr_db::Client,
    project_id: &str,
) -> Result<fr_db::lifecycle::RefundSettings, QueryError> {
    let raw = fr_db::lifecycle::project_refund_settings(client, project_id).await?;
    Ok(fr_db::lifecycle::refund_settings_of(raw.as_ref()))
}

/// `decide`: the policy decision for one customer (or an unknown one), with the customer's data.
async fn decide(
    client: &fr_db::Client,
    project_id: &str,
    customer: Option<&CustomerFullRow>,
    now: DateTime<Utc>,
    default_preference: &str,
) -> Result<(Decision, Option<RefundCustomer>), QueryError> {
    let data = match customer {
        Some(customer) => {
            Some(fr_db::customers::refund_customer(client, project_id, customer, now).await?)
        }
        None => None,
    };
    let empty;
    let ctx = match &data {
        Some(data) => &data.context,
        None => {
            empty = fr_db::customers::header_context(&Default::default());
            &empty
        }
    };
    let policies = fr_db::lifecycle::refund_policies(client, project_id).await?;
    let decision = choose_policy(&policies, ctx, now.timestamp_millis(), default_preference);
    Ok((decision, data))
}

/// The customer's first app user id that is not anonymous, else the original one.
fn app_user_id_of(customer: &CustomerFullRow, data: &RefundCustomer) -> String {
    data.aliases
        .iter()
        .find(|alias| !alias.starts_with("$RCAnonymousID:"))
        .cloned()
        .unwrap_or_else(|| customer.original_app_user_id.clone())
}

// ---------- Apple's consumption request ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProductType {
    Subscription,
    NonConsumable,
    Consumable,
    NonRenewingSubscription,
}

impl ProductType {
    fn of(kind: Option<&str>) -> Self {
        match kind {
            Some("Non-Consumable") => Self::NonConsumable,
            Some("Consumable") => Self::Consumable,
            Some("Non-Renewing Subscription") => Self::NonRenewingSubscription,
            _ => Self::Subscription,
        }
    }
}

/// An in-app currency the purchase grants: the grant and the balance (V1), and, when the ledger
/// has this purchase's grant, how much of it is spent, oldest credits first (V2).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CurrencyFacts {
    pub granted: i64,
    pub balance: i64,
    /// `(spent, of)`.
    pub spent: Option<(i64, i64)>,
}

/// What the payload knows of the customer; `None` when the customer is unknown.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CustomerFacts {
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub platform: Option<String>,
    pub lifetime_purchased_usd: f64,
    pub lifetime_refunded_usd: f64,
    pub had_free_trial: bool,
    pub currency: Option<CurrencyFacts>,
    pub attributes: BTreeMap<String, Option<String>>,
}

/// What the payload is computed from (`ConsumptionInput`); every field comes from our own records.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConsumptionInput {
    pub now: i64,
    pub customer_consented: bool,
    /// Never `do_not_respond` (that answer is skipped).
    pub preference: String,
    pub app_account_token: Option<String>,
    pub product_type: ProductType,
    pub purchased_at: i64,
    pub expires_at: Option<i64>,
    pub customer: Option<CustomerFacts>,
}

const DAY_MS: f64 = 86_400_000.0;

/// Apple's accountTenure buckets: 0–3, 3–10, 10–30, 30–90, 90–180, 180–365 days, then over 365.
pub(crate) fn tenure_bucket(ms: i64) -> i64 {
    let days = ms as f64 / DAY_MS;
    match days {
        d if d < 3.0 => 1,
        d if d < 10.0 => 2,
        d if d < 30.0 => 3,
        d if d < 90.0 => 4,
        d if d < 180.0 => 5,
        d if d < 365.0 => 6,
        _ => 7,
    }
}

/// Apple's dollar buckets: 0, 0.01–49.99, 50–99.99, 100–499.99, 500–999.99, 1000–1999.99, then
/// over 2000.
pub(crate) fn dollars_bucket(usd: f64) -> i64 {
    match usd {
        u if u <= 0.0 => 1,
        u if u < 50.0 => 2,
        u if u < 100.0 => 3,
        u if u < 500.0 => 4,
        u if u < 1000.0 => 5,
        u if u < 2000.0 => 6,
        _ => 7,
    }
}

/// Apple's playTime buckets: 0–5 min, 5–60 min, 1–6 h, 6–24 h, 1–4 days, 4–16 days, then over 16
/// days.
pub(crate) fn play_time_bucket(minutes: f64) -> i64 {
    match minutes {
        m if m < 5.0 => 1,
        m if m < 60.0 => 2,
        m if m < 360.0 => 3,
        m if m < 1440.0 => 4,
        m if m < 4.0 * 1440.0 => 5,
        m if m < 16.0 * 1440.0 => 6,
        _ => 7,
    }
}

const APPLE_PLATFORMS: [&str; 8] = [
    "ios", "ipados", "macos", "tvos", "watchos", "visionos", "mac", "catalyst",
];

/// JavaScript's `Number(text)` for an attribute: trimmed, empty is 0, anything else unparsable is
/// NaN (`None`).
fn js_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn attribute<'a>(customer: &'a CustomerFacts, key: &str) -> Option<&'a str> {
    customer.attributes.get(key).and_then(Option::as_deref)
}

/// `buildConsumptionRequest`: the V1 body.
pub(crate) fn build_consumption_request_v1(input: &ConsumptionInput) -> ConsumptionRequestV1 {
    let c = input.customer.as_ref();
    let used_after_purchase = c.is_some_and(|c| c.last_seen_at > input.purchased_at + 60_000);
    let consumption_status = match input.product_type {
        ProductType::Subscription | ProductType::NonRenewingSubscription => {
            if input.expires_at.is_some_and(|expires| input.now >= expires) {
                3
            } else if used_after_purchase {
                2
            } else if c.is_some() {
                1
            } else {
                0
            }
        }
        ProductType::NonConsumable => {
            if used_after_purchase {
                2
            } else if c.is_some() {
                1
            } else {
                0
            }
        }
        ProductType::Consumable => match c.and_then(|c| c.currency.as_ref()) {
            Some(currency) if currency.balance <= 0 => 3,
            Some(currency) if currency.balance < currency.granted => 2,
            Some(_) => 1,
            None => 0,
        },
    };
    let platform = match c
        .and_then(|c| c.platform.as_deref())
        .filter(|p| !p.is_empty())
    {
        Some(platform) if APPLE_PLATFORMS.contains(&platform.to_lowercase().as_str()) => 1,
        Some(_) => 2,
        None => 0,
    };
    let play_time = c
        .and_then(|c| attribute(c, "rd_play_time_minutes"))
        .and_then(js_number)
        .filter(|minutes| *minutes >= 0.0)
        .map(play_time_bucket)
        .unwrap_or(0);
    let user_status = match c {
        Some(c) => match attribute(c, "rd_user_status")
            .map(str::to_lowercase)
            .as_deref()
        {
            Some("active") => 1,
            Some("suspended") => 2,
            Some("terminated") => 3,
            Some("limited") => 4,
            _ => 1,
        },
        None => 0,
    };
    ConsumptionRequestV1 {
        account_tenure: c.map_or(0, |c| tenure_bucket(input.now - c.first_seen_at)),
        app_account_token: input.app_account_token.clone().unwrap_or_default(),
        consumption_status,
        customer_consented: input.customer_consented,
        delivery_status: 0,
        lifetime_dollars_purchased: c.map_or(0, |c| dollars_bucket(c.lifetime_purchased_usd)),
        lifetime_dollars_refunded: c.map_or(0, |c| dollars_bucket(c.lifetime_refunded_usd)),
        platform,
        play_time,
        // V1 has no prorated refund: a prorated preference is sent as "prefer to grant".
        refund_preference: match input.preference.as_str() {
            "prefer_refund" | "prefer_prorated_refund" => 1,
            "prefer_no_refund" => 2,
            _ => 0,
        },
        sample_content_provided: c.is_some_and(|c| c.had_free_trial),
        user_status,
    }
}

const FULL: i64 = 100_000;

/// `consumptionPercentage`: how much of the purchase the customer used, in milliunits, or `None`
/// when our records cannot say (the field is then left out).
pub(crate) fn consumption_percentage(input: &ConsumptionInput) -> Option<i64> {
    let clamp = |x: f64| {
        x.is_finite()
            .then(|| ((x * FULL as f64).round() as i64).clamp(0, FULL))
    };
    match input.product_type {
        ProductType::Subscription => None,
        ProductType::NonRenewingSubscription => match input.expires_at {
            Some(expires) if expires > input.purchased_at => clamp(
                (input.now - input.purchased_at) as f64 / (expires - input.purchased_at) as f64,
            ),
            _ => None,
        },
        ProductType::Consumable => {
            // The balance alone cannot say which purchase was spent, so only the ledger counts.
            let (spent, of) = input.customer.as_ref()?.currency.as_ref()?.spent?;
            (of > 0).then(|| clamp(spent as f64 / of as f64)).flatten()
        }
        ProductType::NonConsumable => input
            .customer
            .as_ref()
            .filter(|c| c.last_seen_at <= input.purchased_at + 60_000)
            .map(|_| 0),
    }
}

/// `buildConsumptionRequestV2`. A prorated preference follows Apple's rules: auto-renewable
/// subscriptions send GRANT_PRORATED without a percentage; other products need a percentage
/// strictly between 0 and 100000, so 0 % used becomes GRANT_FULL, 100 % used becomes DECLINE, and
/// an unknown percentage sends no preference.
pub(crate) fn build_consumption_request_v2(input: &ConsumptionInput) -> ConsumptionRequestV2 {
    let percentage = consumption_percentage(input);
    let refund_preference = match input.preference.as_str() {
        "prefer_refund" => Some(RefundPreference::GrantFull),
        "prefer_no_refund" => Some(RefundPreference::Decline),
        "prefer_prorated_refund" => match (input.product_type, percentage) {
            (ProductType::Subscription, _) => Some(RefundPreference::GrantProrated),
            (_, None) => None,
            (_, Some(0)) => Some(RefundPreference::GrantFull),
            (_, Some(FULL)) => Some(RefundPreference::Decline),
            (_, Some(_)) => Some(RefundPreference::GrantProrated),
        },
        _ => None,
    };
    ConsumptionRequestV2 {
        customer_consented: input.customer_consented,
        consumption_percentage: percentage,
        delivery_status: ConsumptionDeliveryStatus::Delivered,
        refund_preference,
        sample_content_provided: input.customer.as_ref().is_some_and(|c| c.had_free_trial),
    }
}

// ---------- Loading what the payload needs ----------

fn store_of(app: &fr_db::notifications::NotificationAppRow) -> &'static str {
    if app.app_type == "mac_app_store" {
        "mac_app_store"
    } else {
        "app_store"
    }
}

fn ms_to_time(ms: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_millis_opt(ms).single()
}

/// `customerFor`: the owner of the chain or the one-time purchase, else the customer the
/// `appAccountToken` names.
async fn customer_for(
    client: &fr_db::Client,
    project_id: &str,
    store: &str,
    tx: &AppleTransaction,
) -> Result<Option<CustomerFullRow>, QueryError> {
    let owner = refund_control::owner_of_transaction(
        client,
        project_id,
        store,
        tx.transaction_id(),
        tx.original_transaction_id(),
    )
    .await?;
    if let Some(id) = owner
        && let Some(customer) = fr_db::customers::customer_by_id(client, project_id, &id).await?
    {
        return Ok(Some(customer));
    }
    match tx
        .app_account_token
        .as_deref()
        .filter(|token| !token.is_empty())
    {
        Some(token) => fr_db::customers::find_customer(client, project_id, token).await,
        None => Ok(None),
    }
}

fn round_cents(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// `customerFacts`: the customer's facts in the request's environment (sandbox requests count
/// sandbox purchases).
#[allow(clippy::too_many_arguments)]
async fn customer_facts(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
    customer: &CustomerFullRow,
    data: &RefundCustomer,
    tx: &AppleTransaction,
    sandbox: bool,
) -> Result<CustomerFacts, QueryError> {
    let product_id = tx.product_id();
    let lines: Vec<_> = data
        .transactions
        .iter()
        .filter(|line| line.sandbox == sandbox)
        .collect();
    let purchased: f64 = lines
        .iter()
        .filter(|line| line.usd > 0.0)
        .fold(0.0, |sum, line| sum + line.usd);
    let refunded: f64 = -lines
        .iter()
        .filter(|line| line.kind == "refund")
        .fold(0.0, |sum, line| sum + line.usd);
    let plan = fr_stores::apple::billing_plan_of(tx.billing_plan_type.as_deref());
    let keys = fr_core::entitlements::product_keys_for(&fr_core::entitlements::ProductIdentity {
        store: "app_store",
        product_identifier: product_id,
        product_plan_identifier: plan.as_deref(),
    });
    let mut currency = None;
    if let Some(product) =
        refund_control::product_by_keys(client, project_id, app_id, &keys).await?
        && let Some((code, granted, balance)) =
            refund_control::currency_grant(client, project_id, &product, &customer.id).await?
    {
        let spent = refund_control::spent_of_grant(
            client,
            project_id,
            &customer.id,
            &code,
            tx.transaction_id(),
        )
        .await?;
        currency = Some(CurrencyFacts {
            granted,
            balance,
            spent,
        });
    }
    let had_free_trial = lines
        .iter()
        .any(|line| line.kind == "trial" && line.product == product_id)
        || data.subscriptions.iter().any(|sub| {
            sub.product_identifier == product_id && sub.offer_type.as_deref() == Some("free_trial")
        });
    Ok(CustomerFacts {
        first_seen_at: customer.first_seen.timestamp_millis(),
        last_seen_at: customer.last_seen.timestamp_millis(),
        platform: customer.last_seen_platform.clone(),
        lifetime_purchased_usd: round_cents(purchased),
        lifetime_refunded_usd: round_cents(refunded),
        had_free_trial,
        currency,
        attributes: data.attributes.clone(),
    })
}

/// `nonRenewingExpiry`: Apple's payload has no expiry for a non-renewing subscription, so the
/// product's duration decides.
async fn non_renewing_expiry(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
    tx: &AppleTransaction,
) -> Result<Option<i64>, QueryError> {
    if let Some(expires) = tx.expires_date {
        return Ok(Some(expires));
    }
    if tx.kind.as_deref() != Some("Non-Renewing Subscription") {
        return Ok(None);
    }
    let Some(duration) =
        refund_control::product_duration(client, project_id, app_id, tx.product_id()).await?
    else {
        return Ok(None);
    };
    Ok(ms_to_time(tx.purchase_date_ms())
        .and_then(|start| crate::receipts::add_duration(start, &duration, 1))
        .map(|end| end.timestamp_millis()))
}

/// The purchase's price in USD at its purchase date, from the stored rates.
async fn amount_usd(
    client: &fr_db::Client,
    tx: &AppleTransaction,
    now: DateTime<Utc>,
) -> Result<Option<f64>, QueryError> {
    let (Some(price), Some(currency)) = (tx.price, tx.currency.as_deref()) else {
        return Ok(None);
    };
    if currency.is_empty() {
        return Ok(None);
    }
    let at = ms_to_time(tx.purchase_date_ms()).unwrap_or(now);
    fr_db::fx::usd_value(client, price as f64 / 1000.0, currency, at, now).await
}

// ---------- CONSUMPTION_REQUEST ----------

/// `handleConsumptionRequest`: Apple asks for consumption information: record the request, pick
/// the policy and answer at once. A repeated notification for the same transaction is a no-op
/// once an answer went out (or was deliberately skipped).
pub(crate) async fn handle_consumption_request(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    tx: &AppleTransaction,
    requested_at_ms: Option<i64>,
    reason: Option<&str>,
    now: DateTime<Utc>,
) -> Result<RefundRequest, QueryError> {
    let store = store_of(app);
    let environment = tx.environment.as_deref().unwrap_or_default();
    let sandbox = environment != "Production";
    let requested_at = requested_at_ms.and_then(ms_to_time).unwrap_or(now);
    let existing =
        refund_control::by_transaction(client, &app.project_id, store, tx.transaction_id()).await?;
    if let Some(existing) = &existing
        && existing.consumption_status != "pending"
        && existing.consumption_status != "failed"
    {
        return Ok(existing.clone());
    }

    let customer = customer_for(client, &app.project_id, store, tx).await?;
    let settings = settings_for(client, &app.project_id).await?;
    let (decision, data) = decide(
        client,
        &app.project_id,
        customer.as_ref(),
        now,
        &settings.default_preference,
    )
    .await?;
    let amount = amount_usd(client, tx, now).await?;
    let mut consumption_status = "pending";
    let mut consumption: Option<Value> = None;
    let mut last_error: Option<String> = None;
    if decision.preference == "do_not_respond" {
        consumption_status = "skipped";
        last_error = Some("The policy says not to respond.".to_owned());
    } else if !settings.customer_consented {
        consumption_status = "skipped";
        last_error = Some(NO_CONSENT.to_owned());
    } else if environment != "Production" && environment != "Sandbox" {
        consumption_status = "skipped";
        last_error = Some(format!(
            "Apple's {environment} environment has no App Store Server API."
        ));
    } else {
        let facts = match (&customer, &data) {
            (Some(customer), Some(data)) => Some(
                customer_facts(
                    client,
                    &app.project_id,
                    &app.id,
                    customer,
                    data,
                    tx,
                    sandbox,
                )
                .await?,
            ),
            _ => None,
        };
        let input = ConsumptionInput {
            now: now.timestamp_millis(),
            customer_consented: true,
            preference: decision.preference.clone(),
            app_account_token: tx.app_account_token.clone(),
            product_type: ProductType::of(tx.kind.as_deref()),
            purchased_at: tx.purchase_date_ms(),
            expires_at: non_renewing_expiry(client, &app.project_id, &app.id, tx).await?,
            customer: facts,
        };
        let body = match consumption_version_of(tx) {
            ConsumptionVersion::V1 => serde_json::to_value(build_consumption_request_v1(&input)),
            ConsumptionVersion::V2 => serde_json::to_value(build_consumption_request_v2(&input)),
        };
        consumption = body.ok();
    }
    let values = RequestValues {
        project_id: app.project_id.clone(),
        app_id: Some(app.id.clone()),
        customer_id: customer.as_ref().map(|customer| customer.id.clone()),
        app_user_id: customer
            .as_ref()
            .zip(data.as_ref())
            .map(|(customer, data)| app_user_id_of(customer, data)),
        store: store.to_owned(),
        is_sandbox: sandbox,
        transaction_id: tx.transaction_id().to_owned(),
        original_transaction_id: Some(tx.original_transaction_id().to_owned()),
        product_id: Some(tx.product_id().to_owned()),
        amount_usd: amount,
        reason: reason.map(str::to_owned),
        requested_at,
        deadline_at: Some(requested_at + Duration::milliseconds(APPLE_WINDOW_MS)),
        policy_id: decision.policy_id.clone(),
        policy_name: Some(decision.policy_name.clone()),
        preference: Some(decision.preference.clone()),
        consumption_status: consumption_status.to_owned(),
        consumption,
        last_error,
        next_attempt_at: (consumption_status == "pending").then_some(now),
        outcome: "pending".to_owned(),
        outcome_at: None,
    };
    let id = match &existing {
        Some(existing) => {
            refund_control::redecide(client, &existing.id, &values).await?;
            existing.id.clone()
        }
        None => {
            let id = fr_db::purchases::new_id(client, "rfq_", 16).await?;
            if !refund_control::insert(client, &id, &values, now).await? {
                // Apple delivered the same notification twice at once: the other delivery
                // recorded (and answers) it.
                return refund_control::by_transaction(
                    client,
                    &app.project_id,
                    store,
                    tx.transaction_id(),
                )
                .await?
                .ok_or_else(vanished);
            }
            id
        }
    };
    let row = refund_control::by_id(client, &id)
        .await?
        .ok_or_else(vanished)?;
    if row.consumption_status == "pending" {
        return send_consumption(state, client, &row, Some(app), now).await;
    }
    Ok(row)
}

/// The [`AppleTransport`] around the deployment's [`AppleGateway`].
struct GatewayTransport(Arc<dyn AppleGateway>);

impl AppleTransport for GatewayTransport {
    async fn send(&self, request: AppleRequest) -> Result<AppleResponse, String> {
        self.0.send(request).await
    }
}

type AppleOutcome = Result<bool, (AppleErrorKind, Option<i64>, String)>;

/// One `PUT /inApps/v1|v2/transactions/consumption/{id}` with the stored body, V1 or V2 by its shape.
async fn call_apple(
    gateway: Arc<dyn AppleGateway>,
    credentials: fr_stores::apple::AppleCredentials,
    env: AppleEnv,
    transaction_id: String,
    body: Value,
    now: DateTime<Utc>,
) -> AppleOutcome {
    let api = AppStoreServerApi::new(credentials, GatewayTransport(gateway));
    let sent = match consumption_version_of_body(&body) {
        Some(ConsumptionVersion::V1) => match serde_json::from_value(body) {
            Ok(request) => {
                api.send_consumption_information_v1(env, &transaction_id, &request, now)
                    .await
            }
            Err(_) => Err(unreadable_payload()),
        },
        _ => match serde_json::from_value(body) {
            Ok(request) => {
                api.send_consumption_information(env, &transaction_id, &request, now)
                    .await
            }
            Err(_) => Err(unreadable_payload()),
        },
    };
    sent.map_err(|error| (error.kind, error.error_code, error.message))
}

/// `sendConsumption`: one attempt to send the stored payload; failures back off (5 min, 15 min,
/// then hourly) until just before the deadline.
pub(crate) async fn send_consumption(
    state: &AppState,
    client: &fr_db::Client,
    row: &RefundRequest,
    app: Option<&fr_db::notifications::NotificationAppRow>,
    now: DateTime<Utc>,
) -> Result<RefundRequest, QueryError> {
    let update = |attempt: Attempt| async move {
        refund_control::record_attempt(client, &row.id, &attempt)
            .await?
            .ok_or_else(vanished)
    };
    let closed = |attempts: i32, last_error: Option<String>| Attempt {
        consumption_status: String::new(),
        attempts,
        next_attempt_at: None,
        last_error,
        sent_at: None,
    };
    if let Some(deadline) = row.deadline_at
        && now > deadline - Duration::milliseconds(DEADLINE_MARGIN_MS)
    {
        return update(Attempt {
            consumption_status: "expired".to_owned(),
            ..closed(
                row.attempts,
                Some(row.last_error.clone().unwrap_or_else(|| {
                    "Apple's 12-hour window closed before an answer went out.".to_owned()
                })),
            )
        })
        .await;
    }
    let loaded;
    let app = match app {
        Some(app) => Some(app),
        None => {
            loaded = match row.app_id.as_deref() {
                Some(app_id) => fr_db::notifications::notification_app(client, app_id)
                    .await?
                    .map(|app| crate::store_secrets::with_store_secrets_or_none(state, app)),
                None => None,
            };
            loaded.as_ref()
        }
    };
    let (Some(app), Some(body)) = (app, row.consumption.as_ref()) else {
        return update(Attempt {
            consumption_status: "failed".to_owned(),
            ..closed(
                row.attempts,
                Some("The app or the payload is gone.".to_owned()),
            )
        })
        .await;
    };
    // Consent is checked again at every attempt: turning it off stops answers still queued.
    if !settings_for(client, &row.project_id)
        .await?
        .customer_consented
    {
        return update(Attempt {
            consumption_status: "skipped".to_owned(),
            ..closed(row.attempts, Some(NO_CONSENT.to_owned()))
        })
        .await;
    }
    let attempts = row.attempts + 1;
    let credentials =
        fr_stores::apple::apple_credentials(&app.credentials, app.bundle_id.as_deref())
            .ok()
            .flatten();
    let Some(credentials) = credentials else {
        return update(Attempt {
            consumption_status: "failed".to_owned(),
            ..closed(
                attempts,
                Some("The app has no App Store In-App Purchase key, so this server cannot call the App Store Server API.".to_owned()),
            )
        })
        .await;
    };
    let env = if row.is_sandbox {
        AppleEnv::Sandbox
    } else {
        AppleEnv::Production
    };
    let result = match state.apple_gateway() {
        None => Err((
            AppleErrorKind::StoreProblem,
            None,
            "The App Store could not be reached: no App Store transport is configured.".to_owned(),
        )),
        Some(gateway) => {
            let call = call_apple(
                Arc::clone(gateway),
                credentials,
                env,
                row.transaction_id.clone(),
                body.clone(),
                now,
            );
            // The App Store client keeps its token cache in an `Rc` on wasm; a Workers isolate is
            // single-threaded, so `SendFuture` carries it like the other wasm seams.
            #[cfg(target_arch = "wasm32")]
            let sent = worker::send::SendFuture::new(call).await;
            #[cfg(not(target_arch = "wasm32"))]
            let sent = call.await;
            sent
        }
    };
    match result {
        Ok(false) => {
            update(Attempt {
                consumption_status: "failed".to_owned(),
                ..closed(
                    attempts,
                    Some("Apple does not know this transaction (404).".to_owned()),
                )
            })
            .await
        }
        Ok(true) => {
            update(Attempt {
                consumption_status: "sent".to_owned(),
                sent_at: Some(now),
                ..closed(attempts, None)
            })
            .await
        }
        // Apple refuses the request itself (4xx other than 401/404/429): retrying cannot help.
        Err((AppleErrorKind::Client, code, message)) => {
            let why = if code == Some(4_000_210) {
                format!(
                    "Apple says this is an Advanced Commerce API transaction, which only Send Consumption Information V1 accepts, but its signed transaction had no advancedCommerceInfo ({message})"
                )
            } else {
                message
            };
            update(Attempt {
                consumption_status: "failed".to_owned(),
                ..closed(attempts, Some(why))
            })
            .await
        }
        Err((_, _, message)) => {
            let step =
                RETRY_STEPS_MS[((attempts - 1).max(0) as usize).min(RETRY_STEPS_MS.len() - 1)];
            let next = now + Duration::milliseconds(step);
            let last_chance = row
                .deadline_at
                .map(|deadline| deadline - Duration::milliseconds(DEADLINE_MARGIN_MS))
                .unwrap_or(next);
            if next > last_chance && now >= last_chance {
                return update(Attempt {
                    consumption_status: "expired".to_owned(),
                    ..closed(attempts, Some(message))
                })
                .await;
            }
            update(Attempt {
                consumption_status: "pending".to_owned(),
                next_attempt_at: Some(next.min(last_chance)),
                ..closed(attempts, Some(message))
            })
            .await
        }
    }
}

/// A row this call just wrote is gone (deleted with its project meanwhile).
fn vanished() -> QueryError {
    QueryError::Unrepresentable {
        table: "refund_requests",
        column: "id",
        value: "a row written by this request is gone".to_owned(),
    }
}

fn unreadable_payload() -> fr_stores::apple::AppleApiError {
    fr_stores::apple::AppleApiError::new(
        AppleErrorKind::Client,
        0,
        "The stored consumption information cannot be read.",
    )
}

/// `retryDueConsumption`: retry answers that failed for a passing reason, nearest deadline first,
/// and close the ones whose window ended. Returns how many were attempted.
pub(crate) async fn retry_due_consumption(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    let due = refund_control::due_retries(client, now, RETRIES_PER_TICK).await?;
    let mut done = 0;
    for row in due {
        let until = now + Duration::milliseconds(CLAIM_MS);
        if !refund_control::claim_retry(client, &row.id, now, until).await? {
            continue;
        }
        send_consumption(state, client, &row, None, now).await?;
        done += 1;
    }
    Ok(done)
}

// ---------- Outcomes ----------

/// One refund any store reported (`noteRefund`'s argument).
#[derive(Debug, Clone)]
pub(crate) struct SeenRefund<'a> {
    pub project_id: &'a str,
    pub app_id: Option<&'a str>,
    pub customer_id: &'a str,
    pub store: &'a str,
    pub transaction_id: &'a str,
    pub original_transaction_id: Option<&'a str>,
    pub product_id: &'a str,
    pub sandbox: bool,
    pub amount_usd: Option<f64>,
    pub at: DateTime<Utc>,
    pub now: DateTime<Utc>,
}

/// `noteRefund`: a refund went through (any store). Apple: the matching request is approved, or
/// an approved request is recorded when Apple never asked. Google, Stripe and Amazon: recorded
/// approved, with the policy that would apply and nothing to answer.
pub(crate) async fn note_refund(
    client: &fr_db::Client,
    seen: &SeenRefund<'_>,
) -> Result<(), QueryError> {
    let apple = matches!(seen.store, "app_store" | "mac_app_store");
    if let Some((id, outcome)) = refund_control::refund_match(
        client,
        seen.project_id,
        seen.store,
        seen.transaction_id,
        seen.original_transaction_id,
    )
    .await?
    {
        if outcome != "approved" {
            refund_control::set_outcome(client, &id, "approved", seen.at).await?;
        }
        return Ok(());
    }
    let customer =
        fr_db::customers::customer_by_id(client, seen.project_id, seen.customer_id).await?;
    let settings = settings_for(client, seen.project_id).await?;
    let (decision, data) = decide(
        client,
        seen.project_id,
        customer.as_ref(),
        seen.now,
        &settings.default_preference,
    )
    .await?;
    let reason = if apple {
        None
    } else if seen.store == "play_store" {
        Some("Voided purchase or chargeback".to_owned())
    } else {
        Some("Refunded in the store".to_owned())
    };
    let values = RequestValues {
        project_id: seen.project_id.to_owned(),
        app_id: seen.app_id.map(str::to_owned),
        customer_id: Some(seen.customer_id.to_owned()),
        app_user_id: customer
            .as_ref()
            .zip(data.as_ref())
            .map(|(customer, data)| app_user_id_of(customer, data)),
        store: seen.store.to_owned(),
        is_sandbox: seen.sandbox,
        transaction_id: seen.transaction_id.to_owned(),
        original_transaction_id: seen.original_transaction_id.map(str::to_owned),
        product_id: Some(seen.product_id.to_owned()),
        amount_usd: seen.amount_usd,
        reason,
        requested_at: seen.at,
        deadline_at: None,
        policy_id: decision.policy_id,
        policy_name: Some(decision.policy_name),
        preference: Some(decision.preference),
        consumption_status: if apple {
            "not_requested"
        } else {
            "not_applicable"
        }
        .to_owned(),
        consumption: None,
        last_error: None,
        next_attempt_at: None,
        outcome: "approved".to_owned(),
        outcome_at: Some(seen.at),
    };
    let id = fr_db::purchases::new_id(client, "rfq_", 16).await?;
    refund_control::insert(client, &id, &values, seen.now).await?;
    Ok(())
}

/// `refundSeen`: [`note_refund`] that only logs a failure, so a refund is applied whatever
/// Refund Control's bookkeeping does.
pub(crate) async fn refund_seen(client: &fr_db::Client, seen: &SeenRefund<'_>) {
    if let Err(error) = note_refund(client, seen).await {
        eprintln!("Recording a refund for Refund Control failed: {error}");
    }
}

/// `noteAppleRefund`: Apple REFUND for a transaction with a refund request: approved (whether or
/// not the refund changes the customer's access).
pub(crate) async fn note_apple_refund(
    client: &fr_db::Client,
    project_id: &str,
    store: &str,
    transaction_id: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    refund_control::approve_pending(client, project_id, store, transaction_id, at).await
}

/// `noteRefundDeclined`: Apple REFUND_DECLINED: the request is declined (recorded even if the
/// CONSUMPTION_REQUEST never reached us).
pub(crate) async fn note_refund_declined(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    tx: &AppleTransaction,
    at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let store = store_of(app);
    if let Some(row) =
        refund_control::by_transaction(client, &app.project_id, store, tx.transaction_id()).await?
    {
        return refund_control::set_outcome(client, &row.id, "declined", at).await;
    }
    let customer = customer_for(client, &app.project_id, store, tx).await?;
    let settings = settings_for(client, &app.project_id).await?;
    let (decision, data) = decide(
        client,
        &app.project_id,
        customer.as_ref(),
        now,
        &settings.default_preference,
    )
    .await?;
    let values = RequestValues {
        project_id: app.project_id.clone(),
        app_id: Some(app.id.clone()),
        customer_id: customer.as_ref().map(|customer| customer.id.clone()),
        app_user_id: customer
            .as_ref()
            .zip(data.as_ref())
            .map(|(customer, data)| app_user_id_of(customer, data)),
        store: store.to_owned(),
        is_sandbox: tx.environment.as_deref() != Some("Production"),
        transaction_id: tx.transaction_id().to_owned(),
        original_transaction_id: Some(tx.original_transaction_id().to_owned()),
        product_id: Some(tx.product_id().to_owned()),
        amount_usd: amount_usd(client, tx, now).await?,
        reason: None,
        requested_at: at,
        deadline_at: None,
        policy_id: decision.policy_id,
        policy_name: Some(decision.policy_name),
        preference: Some(decision.preference),
        consumption_status: "not_requested".to_owned(),
        consumption: None,
        last_error: None,
        next_attempt_at: None,
        outcome: "declined".to_owned(),
        outcome_at: Some(at),
    };
    let id = fr_db::purchases::new_id(client, "rfq_", 16).await?;
    refund_control::insert(client, &id, &values, now).await?;
    Ok(())
}

#[cfg(test)]
#[path = "refunds_tests.rs"]
mod tests;
