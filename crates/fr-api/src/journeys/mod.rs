//! Onboarding and growth emails to Cloud accounts (`prd/onboarding-emails/PRD.md`).
//!
//! Source: `apps/server/src/services/journeys.ts`. A rules pass in the tick (every 5 minutes,
//! Cloud only, `FULLREVENUE_JOURNEYS=on`): read each candidate's facts fresh from the database,
//! pick the highest-priority step that is due and allowed, claim it in `journey_sends`, send it.
//! Every send re-checks the facts, so nobody gets a nudge for a step they just finished.
//!
//! Differences from the TypeScript, on purpose:
//! - the sender is `FullRevenue <no-reply@…>`, the public URL's host without its first label
//!   (`up.mabza.dev` → `no-reply@mabza.dev`), with no reply-to address;
//! - local time comes from `chrono-tz` (the IANA database compiled in), where the TypeScript used
//!   `Intl.DateTimeFormat`; an unknown zone falls back to America/New_York in both.

pub mod mail;
mod tz;
mod zones;

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use serde_json::Value;

use crate::AppState;
use crate::state::Edition;

pub use mail::{JourneyCtx, Progress, SaleCtx, SdkCtx, StepId, journey_email};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;

/// `JOURNEY_LIMITS`: emails per pass, the pass's wall-clock budget, and the facts chunk.
#[derive(Debug, Clone, Copy)]
pub struct JourneyLimits {
    pub emails: usize,
    pub budget_ms: i64,
    pub chunk: usize,
}

pub const JOURNEY_LIMITS: JourneyLimits = JourneyLimits {
    emails: 25,
    budget_ms: 15_000,
    chunk: 200,
};
/// At most one journey email per person every 44 hours, and three in any 7 days.
pub const MIN_GAP_MS: i64 = 44 * H;
pub const WEEK_MAX: usize = 3;
pub const DEFAULT_TIME_ZONE: &str = "America/New_York";
const DEFAULT_SINCE: &str = "2026-10-04T00:00:00Z";

/// `JourneyConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct JourneyConfig {
    /// Onboarding steps go only to accounts created at or after this time (the launch); event
    /// steps go to everyone.
    pub since: DateTime<Utc>,
    /// Domains (`circo.so`) and addresses never emailed.
    pub exclude: Vec<String>,
    pub plans_json: Option<String>,
}

impl JourneyConfig {
    /// `journeyConfig`: Cloud only; `FULLREVENUE_JOURNEYS=on` turns the emails on.
    pub fn from_env(read: &dyn Fn(&str) -> Option<String>, edition: Edition) -> Option<Self> {
        if edition != Edition::Cloud {
            return None;
        }
        if read("FULLREVENUE_JOURNEYS")
            .map(|value| value.trim().to_lowercase())
            .as_deref()
            != Some("on")
        {
            return None;
        }
        let default = || {
            DateTime::parse_from_rfc3339(DEFAULT_SINCE)
                .map(|at| at.with_timezone(&Utc))
                .unwrap_or_default()
        };
        let since = read("FULLREVENUE_JOURNEYS_SINCE")
            .and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
            .map(|at| at.with_timezone(&Utc))
            .unwrap_or_else(default);
        Some(Self {
            since,
            exclude: read("FULLREVENUE_JOURNEYS_EXCLUDE")
                .unwrap_or_default()
                .split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect(),
            plans_json: read("FULLREVENUE_BILLING_PLANS"),
        })
    }
}

/// The first project an account joined as a member (`memberOf`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MemberOf {
    pub project_id: String,
    pub project_name: String,
    pub inviter: Option<String>,
}

/// The first SDK seen (`sdk`), with its display label.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SdkFact {
    pub platform: String,
    pub version: String,
}

/// The first live sale; `existing` means the app already had subscribers before FullRevenue saw it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FirstSale {
    pub product: String,
    pub amount: Option<f64>,
    pub currency: Option<String>,
    pub country: Option<String>,
    pub existing: bool,
}

/// `Facts`: everything the rules read about one account, across the projects it owns. Times are
/// epoch ms.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Facts {
    pub user_id: String,
    pub email: String,
    pub name: Option<String>,
    pub created_at: i64,
    pub verified: bool,
    pub time_zone: Option<String>,
    /// `new` or `revenuecat`.
    pub path: Option<String>,
    pub referral_code: Option<String>,
    pub product_emails: bool,
    /// The owned project to link to: the one with SDK activity, else the oldest.
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub owns_projects: bool,
    pub member_of: Option<MemberOf>,
    pub first_app_at: Option<i64>,
    pub test_purchase_at: Option<i64>,
    pub sdk_first_at: Option<i64>,
    pub sdk_last_at: Option<i64>,
    pub sdk: Option<SdkFact>,
    pub store_connected: bool,
    pub live_at: Option<i64>,
    pub last_sale_at: Option<i64>,
    pub first_sale: Option<FirstSale>,
    pub rc_import_at: Option<i64>,
    pub imported_customers: i64,
    pub paywall_published_at: Option<i64>,
    pub experiment_started_at: Option<i64>,
    pub teammates: i64,
    pub recovery_on: bool,
    pub assistant_connected: bool,
    pub plan: String,
    pub plan_since: Option<i64>,
    pub canceled_at: Option<i64>,
    pub tracked: f64,
    pub alert_at: Option<i64>,
    pub last_notification_at: Option<i64>,
    /// Switchers waiting for the cutover email: customers whose app called FullRevenue (up to 25)
    /// and all customers (up to 250); else 0.
    pub sdk_customers: i64,
    pub customers: i64,
    pub referral_joined_at: Option<i64>,
    pub sent: BTreeMap<StepId, i64>,
}

/// One step of the plan (`Step`).
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub id: StepId,
    /// Onboarding steps only go to accounts created after the launch (`config.since`).
    pub onboarding: bool,
    /// Celebrations and the welcome may go out on weekends and in the evening.
    pub any_day: bool,
    /// Any hour of any day (the welcome follows the sign-up right away).
    pub any_hour: bool,
    /// Not held back by the 44-hour and weekly caps.
    pub uncapped: bool,
    /// Not sent when it became due longer ago than this.
    pub fresh_for: i64,
}

const fn step(
    id: StepId,
    onboarding: bool,
    any_day: bool,
    any_hour: bool,
    uncapped: bool,
    fresh_for: i64,
) -> Step {
    Step {
        id,
        onboarding,
        any_day,
        any_hour,
        uncapped,
        fresh_for,
    }
}

/// The plan, in priority order: when two steps are due, the first one wins and the other waits.
pub const STEPS: [Step; 11] = [
    step(StepId::Welcome, true, false, true, true, 2 * D),
    step(StepId::TeammateWelcome, false, true, false, false, 3 * D),
    step(StepId::VerifyReminder, true, true, false, true, 3 * D),
    // Celebrations and receipts answer something that just happened, so they skip the caps. An
    // account with no plan hears about its first sale from the go-live gate's email instead.
    step(StepId::FirstSale, false, true, false, true, 3 * D),
    step(StepId::StandardWelcome, false, true, false, true, 3 * D),
    // Switching: the cutover, after a week of live sales and once the app update reaches real
    // customers. The rollout can take weeks, so it stays fresh for 60 days.
    step(StepId::Cutover, false, false, false, false, 60 * D),
    step(StepId::SideBySide, true, false, false, false, 7 * D),
    step(StepId::StoreKeys, true, false, false, false, 10 * D),
    step(StepId::ConnectApp, true, false, false, false, 10 * D),
    step(StepId::Paywall, true, false, false, false, 10 * D),
    // One email to anyone stuck, at the first step where they stall.
    step(StepId::NeedHand, true, false, false, false, 6 * D),
];

/// Customers seen through the SDK that show the app update reached real users: a tenth, at
/// least 3 and at most 25.
fn update_shipped(f: &Facts) -> i64 {
    let tenth = (f.customers as f64 * 0.1).ceil() as i64;
    tenth.clamp(3, 25)
}

/// Moving from RevenueCat: chose that path, or imported.
pub fn migrating(f: &Facts) -> bool {
    f.path.as_deref() == Some("revenuecat") || f.rc_import_at.is_some()
}

/// When the step becomes due (epoch ms), or `None` when it does not apply to this account now.
fn due(id: StepId, f: &Facts, now: i64) -> Option<i64> {
    match id {
        StepId::Welcome => f.owns_projects.then_some(f.created_at + 5 * 60_000),
        StepId::TeammateWelcome => {
            (!f.owns_projects && f.member_of.is_some()).then_some(f.created_at + 10 * 60_000)
        }
        StepId::VerifyReminder => (f.owns_projects && !f.verified).then_some(f.created_at + D),
        StepId::FirstSale => {
            if f.plan != "none" {
                f.live_at
            } else {
                None
            }
        }
        StepId::StandardWelcome => {
            if f.plan == "pro" {
                f.plan_since
            } else {
                None
            }
        }
        StepId::Cutover => {
            let live = f.live_at.filter(|at| *at != 0)?;
            let last = f.last_sale_at.filter(|at| *at != 0)?;
            (migrating(f) && f.sdk_customers >= update_shipped(f) && now - last < 3 * D)
                .then_some(live + 7 * D)
        }
        StepId::SideBySide => match (f.rc_import_at, f.live_at) {
            (Some(import), None) if import != 0 => Some(import + D),
            _ => None,
        },
        StepId::StoreKeys => match f.sdk_first_at {
            Some(first) if first != 0 && !f.store_connected && f.live_at.is_none() => {
                Some(first + D)
            }
            _ => None,
        },
        StepId::ConnectApp => {
            let started = f.test_purchase_at.is_some() || f.first_app_at.is_some();
            if migrating(f) || f.sdk_first_at.is_some() || !started {
                return None;
            }
            Some(match f.test_purchase_at {
                Some(test) => test + 20 * H,
                None => f.created_at + 3 * D,
            })
        }
        StepId::Paywall => {
            let first = f.sdk_first_at?;
            if migrating(f)
                || !f.store_connected
                || f.paywall_published_at.is_some()
                || f.live_at.is_some()
            {
                return None;
            }
            let store_keys = f.sent.get(&StepId::StoreKeys).copied().unwrap_or(0);
            Some(
                (first + 3 * D)
                    .max(f.created_at + 3 * D)
                    .max(store_keys + 2 * D),
            )
        }
        StepId::NeedHand => {
            if f.live_at.is_some() {
                return None;
            }
            if migrating(f) {
                let Some(import) = f.rc_import_at else {
                    return Some(f.created_at + 3 * D);
                };
                let forwarding = f.last_notification_at.is_some_and(|at| at >= import);
                if forwarding {
                    return None;
                }
                let side = f
                    .sent
                    .get(&StepId::SideBySide)
                    .copied()
                    .unwrap_or(import + D);
                return Some(side + 5 * D);
            }
            let Some(first) = f.sdk_first_at else {
                return Some(f.created_at + 5 * D);
            };
            if f.store_connected {
                return None;
            }
            let store_keys = f.sent.get(&StepId::StoreKeys).copied().unwrap_or(first + D);
            Some(store_keys + 5 * D)
        }
    }
}

/// `localTime`: hour (0–23) and weekday (0 = Sunday) in a time zone; an unknown zone falls back to
/// the default.
pub fn local_time(at: i64, time_zone: Option<&str>) -> (u32, u32) {
    let seconds = at.div_euclid(1000);
    let offset = time_zone
        .filter(|zone| !zone.is_empty())
        .and_then(|zone| tz::offset_at(zone, seconds))
        .or_else(|| tz::offset_at(DEFAULT_TIME_ZONE, seconds))
        .unwrap_or(0);
    let local = DateTime::from_timestamp(seconds + offset, 0).unwrap_or_default();
    (local.hour(), local.weekday().num_days_from_sunday())
}

/// `inWindow`: nudges 09:00–17:00 on weekdays; the welcome and celebrations 08:00–21:00 any day.
pub fn in_window(step: &Step, at: i64, time_zone: Option<&str>) -> bool {
    if step.any_hour {
        return true;
    }
    let (hour, weekday) = local_time(at, time_zone);
    if step.any_day {
        return (8..21).contains(&hour);
    }
    (1..=5).contains(&weekday) && (9..17).contains(&hour)
}

/// `pickStep`: the step to send now, or `None`. Pure: tests drive it with hand-made facts.
pub fn pick_step(f: &Facts, now: i64, since: i64, only: Option<&[StepId]>) -> Option<StepId> {
    // The welcome is sign-up mail: it neither waits for the caps nor counts towards them. The
    // verification reminder skips the caps but counts, so the day-1 nudge does not follow it.
    let times: Vec<i64> = f
        .sent
        .iter()
        .filter(|(step, _)| **step != StepId::Welcome)
        .map(|(_, at)| *at)
        .collect();
    let last = times.iter().copied().max().unwrap_or(0);
    let capped =
        now - last < MIN_GAP_MS || times.iter().filter(|at| now - **at < 7 * D).count() >= WEEK_MAX;
    let near_alert = f.alert_at.is_some_and(|at| now - at < D);
    for step in &STEPS {
        if f.sent.contains_key(&step.id) || only.is_some_and(|only| !only.contains(&step.id)) {
            continue;
        }
        // People who only joined someone else's project get the teammate welcome and nothing else.
        if !f.owns_projects && step.id != StepId::TeammateWelcome {
            continue;
        }
        if step.onboarding && f.created_at < since {
            continue;
        }
        let Some(due) = due(step.id, f, now) else {
            continue;
        };
        if due > now || now - due > step.fresh_for {
            continue;
        }
        if !step.uncapped && capped {
            continue;
        }
        if step.id != StepId::Welcome && near_alert {
            continue;
        }
        if !in_window(step, now, f.time_zone.as_deref()) {
            continue;
        }
        return Some(step.id);
    }
    None
}

/// `firstName`: the first word of the name when it looks like a name.
fn first_name(name: Option<&str>) -> Option<String> {
    let word = name?.split_whitespace().next()?;
    let mut chars = word.chars();
    let first = chars.next()?;
    let rest: Vec<char> = chars.collect();
    let ok = first.is_alphabetic()
        && rest.len() <= 23
        && rest
            .iter()
            .all(|c| c.is_alphabetic() || *c == '\'' || *c == '-');
    if !ok {
        return None;
    }
    let mut out: String = first.to_uppercase().collect();
    out.extend(rest);
    Some(out)
}

/// `SDK_NAMES` + `sdkLabel`.
fn sdk_label(flavor: &str, os: &str) -> String {
    let named = match flavor.to_lowercase().as_str() {
        "native" => Some(""),
        "flutter" => Some("Flutter"),
        "react-native" => Some("React Native"),
        "unity" => Some("Unity"),
        "capacitor" => Some("Capacitor"),
        "cordova" => Some("Cordova"),
        "kmp" => Some("Kotlin Multiplatform"),
        _ => None,
    };
    let label = named
        .map(str::to_owned)
        .unwrap_or_else(|| flavor.to_owned());
    if !label.is_empty() {
        return label;
    }
    let lower = os.to_lowercase();
    if lower.contains("android") {
        "Android".to_owned()
    } else if lower.contains("ios") || lower.contains("mac") || lower.contains("apple") {
        "iOS".to_owned()
    } else {
        os.to_owned()
    }
}

fn ms(at: Option<DateTime<Utc>>) -> Option<i64> {
    at.map(|at| at.timestamp_millis())
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// `loadFacts`' mapping of one row.
pub fn facts_of(row: fr_db::journeys::FactsRow, since: i64) -> Facts {
    let sent: BTreeMap<StepId, i64> = row
        .sent
        .as_ref()
        .and_then(Value::as_object)
        .map(|sent| {
            sent.iter()
                .filter_map(|(step, at)| {
                    let step = StepId::parse(step)?;
                    let at = DateTime::parse_from_rfc3339(at.as_str()?).ok()?;
                    Some((step, at.timestamp_millis()))
                })
                .collect()
        })
        .unwrap_or_default();
    let plan = crate::billing::account_plan_of(row.ba_plan.as_deref()).to_owned();
    let sdk_first_at = ms(row.sdk_first_at);
    let live_at = ms(row.live_at);
    let first_sale = row.first_sale.as_ref().map(|sale| {
        let existing = matches!(sale.get("existing"), Some(Value::Bool(true)))
            || sale.get("existing").and_then(Value::as_i64) == Some(1);
        FirstSale {
            product: text(sale, "product").unwrap_or_default(),
            amount: sale.get("amount").and_then(Value::as_f64),
            currency: text(sale, "currency"),
            country: text(sale, "country"),
            // A brand-new app sells only through the SDK, so a first sale before any SDK call
            // means the app sold before FullRevenue.
            existing: existing
                || sdk_first_at.is_none()
                || sdk_first_at.unwrap_or(0) > live_at.unwrap_or(0),
        }
    });
    let ba_started = ms(row.ba_started);
    let plan_since = if plan == "pro" && ba_started.unwrap_or(0) >= since {
        ba_started
    } else {
        None
    };
    let canceled_at = if plan == "none"
        && row.ba_sub.is_some()
        && row.ba_started.is_some()
        && row.ba_status.as_deref() == Some("canceled")
    {
        ms(row.ba_updated_at)
    } else {
        None
    };
    Facts {
        user_id: row.id,
        email: row.email,
        name: row.name,
        created_at: row.created_at.timestamp_millis(),
        verified: row.email_verified_at.is_some(),
        time_zone: row.time_zone,
        path: row
            .journey_path
            .filter(|path| path == "revenuecat" || path == "new"),
        referral_code: row.referral_code,
        product_emails: row.product_emails,
        project_id: row.project_id,
        project_name: row.project_name,
        owns_projects: row.owned > 0,
        member_of: row.member_of.as_ref().map(|member| MemberOf {
            project_id: text(member, "project_id").unwrap_or_default(),
            project_name: text(member, "project_name").unwrap_or_default(),
            inviter: text(member, "inviter"),
        }),
        first_app_at: ms(row.first_app_at),
        test_purchase_at: ms(row.test_purchase_at),
        sdk_first_at,
        sdk_last_at: ms(row.sdk_last_at),
        sdk: row.sdk.as_ref().map(|sdk| SdkFact {
            platform: sdk_label(
                &text(sdk, "platform").unwrap_or_default(),
                &text(sdk, "os").unwrap_or_default(),
            ),
            version: text(sdk, "version").unwrap_or_default(),
        }),
        store_connected: row.store_connected,
        live_at,
        last_sale_at: ms(row.last_sale_at),
        first_sale,
        rc_import_at: ms(row.rc_import_at),
        imported_customers: 0,
        paywall_published_at: ms(row.paywall_published_at),
        experiment_started_at: ms(row.experiment_started_at),
        teammates: row.teammates,
        recovery_on: row.recovery_on,
        assistant_connected: row.assistant_connected,
        plan,
        plan_since,
        canceled_at,
        tracked: row.tracked,
        alert_at: ms(row.alert_at),
        last_notification_at: ms(row.last_notification_at),
        sdk_customers: row.sdk_customers,
        customers: row.customers,
        referral_joined_at: ms(row.referral_joined_at),
        sent,
    }
}

/// `loadFacts`.
pub async fn load_facts(
    client: &fr_db::Client,
    user_ids: &[String],
    now: DateTime<Utc>,
    since: DateTime<Utc>,
) -> Result<Vec<Facts>, fr_db::models::QueryError> {
    let month = crate::billing::month_of(now);
    let rows = fr_db::journeys::load_facts(client, user_ids, &month).await?;
    let since = since.timestamp_millis();
    Ok(rows.into_iter().map(|row| facts_of(row, since)).collect())
}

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

/// `toLocaleDateString("en-US", { month: "long", day: "numeric", timeZone: "UTC" })`.
fn month_day(at: i64) -> String {
    let date = DateTime::from_timestamp_millis(at).unwrap_or_default();
    format!("{} {}", MONTHS[date.month0() as usize], date.day())
}

/// `money`: the amount in its currency, or `None` without one.
fn money(amount: Option<f64>, currency: Option<&str>) -> Option<String> {
    let currency = currency.filter(|currency| !currency.is_empty())?;
    Some(fr_paywalls::designer::money(amount?, currency))
}

/// `COUNTRY`: the region's English name, else the code.
fn country(code: Option<&str>) -> Option<String> {
    let code = code.filter(|code| !code.is_empty())?;
    let upper = code.to_uppercase();
    Some(crate::charts::country_name(&upper).unwrap_or_else(|| code.to_owned()))
}

/// `contextFor`: the context a step's copy needs. Creates the verification token for the
/// reminder.
#[allow(clippy::too_many_arguments)]
pub async fn context_for(
    client: &fr_db::Client,
    f: &Facts,
    step: StepId,
    base: &str,
    unsubscribe_url: &str,
    token: Option<&str>,
    now: DateTime<Utc>,
    plans_json: Option<&str>,
) -> Result<JourneyCtx, JourneyError> {
    let plans = crate::billing::plans_from(plans_json);
    let pro = crate::billing::plan_of(&plans, Some("pro"));
    let rd = |revenue: f64| crate::billing::bill_cents(&pro, revenue) as f64 / 100.0;
    let rc = |revenue: f64| {
        if revenue >= 2_500.0 {
            fr_core::js::js_round(revenue) / 100.0
        } else {
            0.0
        }
    };
    let member = if f.owns_projects {
        None
    } else {
        f.member_of.as_ref()
    };
    let mut c = JourneyCtx {
        step,
        app: base.to_owned(),
        first: first_name(f.name.as_deref()),
        unsubscribe_url: unsubscribe_url.to_owned(),
        to: Some(f.email.clone()),
        project_id: match member {
            Some(member) => Some(member.project_id.clone()),
            None => f.project_id.clone(),
        },
        project_name: match member {
            Some(member) => Some(member.project_name.clone()),
            None => f.project_name.clone(),
        },
        test_purchase: f.test_purchase_at.is_some(),
        sdk: f.sdk.as_ref().map(|sdk| SdkCtx {
            platform: sdk.platform.clone(),
            version: sdk.version.clone(),
        }),
        imported_customers: f.imported_customers,
        migrating: migrating(f),
        live_since: f.live_at.map(month_day),
        inviter: member.and_then(|member| member.inviter.clone()),
        sale: f.first_sale.as_ref().map(|sale| SaleCtx {
            product: sale.product.clone(),
            amount: money(sale.amount, sale.currency.as_deref()),
            country: country(sale.country.as_deref()),
            existing: sale.existing,
        }),
        app_created: f.first_app_at.is_some(),
        ..JourneyCtx::default()
    };
    // The cutover prices a month at the last 7 days' pace; read only for the steps that show it.
    let mut last7 = 0.0;
    if step == StepId::Cutover {
        last7 = fr_db::journeys::revenue_since(client, &f.user_id, now - Duration::days(7)).await?;
    }
    if step == StepId::SideBySide {
        c.imported_customers = fr_db::journeys::imported_customers(client, &f.user_id).await?;
    }
    let projected = fr_core::js::js_round(last7 * 30.0 / 7.0);
    let basis = if step == StepId::Cutover {
        projected
    } else {
        f.tracked
    };
    c.bills = Some((rd(basis), rc(basis)));
    c.imported_on = f.rc_import_at.map(month_day);
    // The send's token (the unsubscribe link's) also identifies the reader for the welcome's path
    // links.
    if let Some(token) = token
        && step == StepId::Welcome
    {
        c.path_base = Some(format!("{base}/auth/journeys/path/{token}"));
    }
    c.progress = Some(Progress {
        test_purchase: f.test_purchase_at.is_some(),
        app: f.sdk_first_at.is_some(),
        store: f.store_connected,
        live: f.live_at.is_some(),
    });
    if step == StepId::VerifyReminder {
        fr_db::account::retire_tokens(client, "email_verify", &f.user_id, now).await?;
        let token = crate::auth::new_token().map_err(|_| JourneyError::Random)?;
        fr_db::account::insert_token(
            client,
            &fr_db::models::sha256_hex(&token),
            "email_verify",
            &f.user_id,
            &f.email,
            None,
            now + Duration::hours(24),
            now,
        )
        .await?;
        c.verify_url = Some(format!(
            "{base}/verify-email?token={}",
            crate::v2::encode_uri_component(&token)
        ));
    }
    Ok(c)
}

/// `excluded`: whether an address is internal (never emailed): a listed domain or address.
pub fn excluded(email: &str, list: &[String]) -> bool {
    let email = email.to_lowercase();
    list.iter().any(|item| {
        let item = item.trim().to_lowercase();
        !item.is_empty()
            && if item.contains('@') {
                email == item
            } else {
                email.ends_with(&format!("@{item}"))
            }
    })
}

/// Why a send failed.
#[derive(Debug, thiserror::Error)]
pub enum JourneyError {
    #[error(transparent)]
    Query(#[from] fr_db::models::QueryError),
    #[error("no randomness for the token")]
    Random,
}

/// The sender: `FullRevenue <no-reply@…>` on the public URL's host without its first label
/// (`https://up.mabza.dev` → `no-reply@mabza.dev`); `None` without a public URL.
pub fn journey_from(public_url: Option<&str>) -> Option<String> {
    let url = public_url?;
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()?
        .split(':')
        .next()?
        .to_lowercase();
    let domain = match host.split_once('.') {
        Some((_, rest)) if rest.contains('.') => rest.to_owned(),
        _ => host,
    };
    if domain.is_empty() {
        return None;
    }
    Some(format!("FullRevenue <no-reply@{domain}>"))
}

/// What one pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JourneyRun {
    pub sent: usize,
    pub checked: usize,
}

/// `linkBase(deps)`: the public URL, without a trailing slash.
fn link_base(state: &AppState) -> String {
    state
        .public_url()
        .unwrap_or("http://localhost:8787")
        .trim_end_matches('/')
        .to_owned()
}

/// `runJourneys`: one pass. `clock` is the wall clock in ms (the budget is measured on it).
pub async fn run_journeys(
    state: &AppState,
    client: &fr_db::Client,
    config: &JourneyConfig,
    now: DateTime<Utc>,
    limits: JourneyLimits,
    clock: &(dyn Fn() -> i64 + Sync),
) -> Result<JourneyRun, fr_db::models::QueryError> {
    let started = clock();
    let base = link_base(state);
    let mut out = JourneyRun::default();
    let now_ms = now.timestamp_millis();
    // Candidates: anyone who may get product email and was not emailed in the last 44 hours,
    // plus brand-new accounts. Rotated by the clock so a large list is covered in turn.
    let recent = now - Duration::milliseconds(3 * D);
    let gap = now - Duration::milliseconds(MIN_GAP_MS);
    let candidates: Vec<fr_db::journeys::Candidate> =
        fr_db::journeys::candidates(client, recent, gap)
            .await?
            .into_iter()
            .filter(|user| !excluded(&user.email, &config.exclude))
            .collect();
    if candidates.is_empty() {
        return Ok(out);
    }
    let (fresh, older): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|user| user.created_at >= recent);
    let chunk = limits.chunk.max(1);
    let slices = older.len().div_ceil(chunk).max(1);
    let slice = usize::try_from(now_ms.div_euclid(300_000)).unwrap_or(0) % slices;
    let order: Vec<String> = fresh
        .iter()
        .chain(older.iter().skip(slice * chunk).take(chunk))
        .map(|user| user.id.clone())
        .collect();
    let since = config.since.timestamp_millis();
    let mut i = 0;
    while i < order.len() && out.sent < limits.emails && clock() - started < limits.budget_ms {
        let ids: Vec<String> = order[i..(i + chunk).min(order.len())].to_vec();
        let facts = load_facts(client, &ids, now, config.since).await?;
        for f in &facts {
            if out.sent >= limits.emails || clock() - started >= limits.budget_ms {
                break;
            }
            out.checked += 1;
            // The verification reminder is account mail, not product mail: it goes even to people
            // who turned tips off.
            let only: Option<&[StepId]> = if f.product_emails {
                None
            } else {
                Some(&[StepId::VerifyReminder])
            };
            let Some(step) = pick_step(f, now_ms, since, only) else {
                continue;
            };
            match send_step(state, client, config, f, step, now, &base).await {
                Ok(true) => out.sent += 1,
                Ok(false) => {}
                Err(error) => {
                    eprintln!(
                        "journeys: {} to {} failed: {error}",
                        step.as_str(),
                        f.user_id
                    );
                }
            }
        }
        i += chunk;
    }
    Ok(out)
}

/// `sendStep`: claims the step in `journey_sends`, then sends it. A claim that loses (another
/// tick sent it) sends nothing; a send that fails gives the claim back.
pub async fn send_step(
    state: &AppState,
    client: &fr_db::Client,
    config: &JourneyConfig,
    f: &Facts,
    step: StepId,
    now: DateTime<Utc>,
    base: &str,
) -> Result<bool, JourneyError> {
    let token = crate::auth::new_token().map_err(|_| JourneyError::Random)?;
    let hash = fr_db::models::sha256_hex(&token);
    if !fr_db::journeys::claim_send(client, &f.user_id, step.as_str(), &hash, now).await? {
        return Ok(false);
    }
    let unsubscribe = format!("{base}/auth/journeys/unsubscribe/{token}");
    let sent = async {
        let ctx = context_for(
            client,
            f,
            step,
            base,
            &unsubscribe,
            Some(&token),
            now,
            config.plans_json.as_deref(),
        )
        .await?;
        let mail = journey_email(&ctx);
        let Some(mailer) = state.mailer() else {
            return Ok::<bool, JourneyError>(false);
        };
        let outgoing = crate::state::OutgoingMail {
            to: f.email.clone(),
            subject: mail.subject,
            text: mail.text,
            html: mail.html,
            reply_to: None,
            headers: vec![
                ("List-Unsubscribe".to_owned(), format!("<{unsubscribe}>")),
                (
                    "List-Unsubscribe-Post".to_owned(),
                    "List-Unsubscribe=One-Click".to_owned(),
                ),
            ],
            from_name: None,
            from: journey_from(state.public_url()),
        };
        Ok(matches!(mailer.send(outgoing).await, Ok(true)))
    }
    .await;
    match sent {
        Ok(true) => Ok(true),
        Ok(false) => {
            fr_db::journeys::release_send(client, &f.user_id, step.as_str(), now).await?;
            Ok(false)
        }
        Err(error) => {
            fr_db::journeys::release_send(client, &f.user_id, step.as_str(), now).await?;
            Err(error)
        }
    }
}

/// The tick's share: every 5 minutes on Cloud with journeys on.
pub(crate) async fn run_due_journeys(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
    clock: &(dyn Fn() -> i64 + Sync),
) -> Result<usize, fr_db::models::QueryError> {
    if state.edition() != Edition::Cloud || !now.minute().is_multiple_of(5) {
        return Ok(0);
    }
    let Some(config) = state.journeys() else {
        return Ok(0);
    };
    Ok(
        run_journeys(state, client, config, now, JOURNEY_LIMITS, clock)
            .await?
            .sent,
    )
}

#[cfg(test)]
mod tests;
