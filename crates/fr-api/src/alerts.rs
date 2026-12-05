//! Alert emails to project admins (`services/alerts.ts`, run by the minute tick):
//!
//! - `store_notifications`: an App Store or Google Play app whose newest server notification
//!   failed (the setup page's `notification_status` is `failing`);
//! - `webhook`: a webhook that is on and whose last [`WEBHOOK_FAILURE_THRESHOLD`] attempts failed;
//! - `store_credentials`: an app whose credentials Apple or Google rejected;
//! - `integration`: an enabled integration whose last [`INTEGRATION_FAILED_DELIVERIES`] deliveries
//!   ended failed, or more than half of its attempts in the last hour failed (at least
//!   [`INTEGRATION_MIN_ATTEMPTS`]). It stays open until a delivery succeeds and the hour's failure
//!   rate is at most a quarter, closes as idle after 7 days without a failure, or when the
//!   integration is turned off or deleted.
//!
//! One email when an issue opens, at most one reminder a day while it stays open, one when it
//! resolves. A failing webhook only recovers when a delivery succeeds, so before a reminder, when
//! nothing is being sent to it, a signed `TEST` event goes first (at most once every 6 hours) and
//! the reminder waits 15 minutes for its answer. Each email is sent only by the run whose write
//! changed the alert row, so overlapping runs never email twice.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use fr_db::alerts::{self, AlertRow};

use crate::AppState;
use crate::v2::V2Error;

pub(crate) const WEBHOOK_FAILURE_THRESHOLD: i64 = 5;
pub(crate) const INTEGRATION_FAILED_DELIVERIES: i64 = 10;
const INTEGRATION_FAILURE_RATE: f64 = 0.5;
pub(crate) const INTEGRATION_MIN_ATTEMPTS: i64 = 10;
const INTEGRATION_WINDOW_MS: i64 = 3_600_000;
const INTEGRATION_RECOVERED_RATE: f64 = 0.25;
const INTEGRATION_IDLE_MS: i64 = 7 * 24 * 3_600_000;
const REMIND_AFTER_MS: i64 = 24 * 3_600_000;
const WEBHOOK_PROBE_EVERY_MS: i64 = 6 * 3_600_000;
const WEBHOOK_PROBE_WAIT_MS: i64 = 15 * 60_000;
const RECENT_MS: i64 = 7 * 24 * 3_600_000;

/// What one run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AlertRun {
    pub opened: usize,
    pub reminded: usize,
    pub resolved: usize,
}

/// One failing subject (`Failing`).
#[derive(Debug, Clone, Default)]
struct Failing {
    project_id: String,
    kind: &'static str,
    subject_id: String,
    subject_name: String,
    detail: Option<String>,
    partner: Option<String>,
    facts: Vec<String>,
    path: Option<String>,
    turned_off: bool,
    idle: bool,
}

fn key(kind: &str, id: &str) -> String {
    format!("{kind}|{id}")
}

fn ms(value: i64) -> Duration {
    Duration::milliseconds(value)
}

/// `runAlerts`.
pub(crate) async fn run_alerts(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
) -> Result<AlertRun, V2Error> {
    let mut failing: Vec<Failing> = Vec::new();
    let open = alerts::open_alerts(client).await?;

    // 1. Store notifications: apps with a recent failed notification, and apps whose alert is open.
    let mut app_ids: Vec<String> =
        alerts::apps_with_failed_notifications(client, now - ms(RECENT_MS)).await?;
    for alert in open.iter().filter(|a| a.kind == "store_notifications") {
        if !app_ids.contains(&alert.subject_id) {
            app_ids.push(alert.subject_id.clone());
        }
    }
    for app in alerts::store_apps(client, &app_ids).await? {
        let newest = fr_db::setup::latest_notification(client, &app.id).await?;
        let notifications_failing = newest.as_ref().is_some_and(|newest| {
            newest.error.is_some()
                && app
                    .last_notification_at
                    .is_none_or(|ok| newest.received_at >= ok)
        });
        if notifications_failing {
            let failed = fr_db::setup::latest_failed_notification(client, &app.id).await?;
            failing.push(Failing {
                project_id: app.project_id,
                kind: "store_notifications",
                subject_id: app.id,
                subject_name: app.name,
                detail: failed.and_then(|failed| failed.error),
                ..Failing::default()
            });
        }
    }

    // 2. Webhooks with WEBHOOK_FAILURE_THRESHOLD failed attempts in a row (paused ones never alert).
    for hook in alerts::failing_webhooks(client, WEBHOOK_FAILURE_THRESHOLD).await? {
        failing.push(Failing {
            project_id: hook.project_id,
            kind: "webhook",
            subject_id: hook.id,
            subject_name: hook.name,
            detail: hook.detail,
            ..Failing::default()
        });
    }

    // 3. Store credentials the store rejected.
    for app in alerts::failing_credentials(client).await? {
        failing.push(Failing {
            project_id: app.project_id,
            kind: "store_credentials",
            subject_id: app.id,
            subject_name: app.name,
            detail: app.detail,
            ..Failing::default()
        });
    }

    // 4. Integrations. A failed check never resolves their alerts: they stay as they are.
    let open_integrations: Vec<&AlertRow> =
        open.iter().filter(|a| a.kind == "integration").collect();
    let mut idle = HashSet::new();
    let mut integrations_checked = true;
    match failing_integrations(client, now, &open_integrations).await {
        Ok((found, quiet)) => {
            failing.extend(found);
            idle = quiet;
        }
        Err(error) => {
            eprintln!("alerts: integration check failed: {error}");
            integrations_checked = false;
        }
    }

    let mut run = AlertRun::default();
    let mut failing_keys: HashSet<String> =
        failing.iter().map(|f| key(f.kind, &f.subject_id)).collect();
    if !integrations_checked {
        for alert in &open_integrations {
            failing_keys.insert(key(&alert.kind, &alert.subject_id));
        }
    }
    let subject_ids: Vec<String> = failing
        .iter()
        .map(|f| f.subject_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let by_key: HashMap<String, AlertRow> = alerts::alerts_of_subjects(client, &subject_ids)
        .await?
        .into_iter()
        .map(|alert| (key(&alert.kind, &alert.subject_id), alert))
        .collect();

    for f in &failing {
        let row = by_key.get(&key(f.kind, &f.subject_id));
        if let Some(row) = row
            && row.status != "open"
            && f.kind == "integration"
            && row
                .resolved_at
                .is_some_and(|resolved| now - resolved < ms(REMIND_AFTER_MS))
        {
            // Failing again within a day of resolving: open quietly; the reminders go on from the
            // last email.
            alerts::reopen_quietly(client, row, &f.project_id, f.detail.as_deref(), now).await?;
            continue;
        }
        match row {
            Some(row) if row.status == "open" => {
                let due = row
                    .last_notified_at
                    .is_none_or(|last| now - last >= ms(REMIND_AFTER_MS));
                if due {
                    let due_before = now - ms(REMIND_AFTER_MS);
                    // A failing webhook with nothing in flight gets a TEST probe first, and the
                    // reminder moves WEBHOOK_PROBE_WAIT_MS later to wait for its answer.
                    if f.kind == "webhook"
                        && alerts::webhook_can_probe(
                            client,
                            &f.subject_id,
                            now - ms(WEBHOOK_PROBE_EVERY_MS),
                        )
                        .await?
                    {
                        let postponed = now - ms(REMIND_AFTER_MS) + ms(WEBHOOK_PROBE_WAIT_MS);
                        if alerts::claim_reminder(client, &row.id, due_before, postponed, None)
                            .await?
                            && let Some(hook) =
                                fr_db::webhooks::webhook(client, &f.project_id, &f.subject_id)
                                    .await?
                        {
                            crate::webhooks_write::queue_test_delivery(client, &hook, now).await?;
                        }
                        continue;
                    }
                    if !alerts::claim_reminder(
                        client,
                        &row.id,
                        due_before,
                        now,
                        Some(f.detail.as_deref()),
                    )
                    .await?
                    {
                        continue;
                    }
                    notify(state, client, f, AlertState::Reminder).await?;
                    run.reminded += 1;
                } else if row.message != f.detail {
                    alerts::set_message(client, &row.id, f.detail.as_deref()).await?;
                }
            }
            _ => {
                let won = match row {
                    Some(row) => {
                        alerts::reopen(client, &row.id, &f.project_id, f.detail.as_deref(), now)
                            .await?
                    }
                    None => {
                        let id = fr_core::ids::new_id("alrt_", 12, &crate::apps::random_bytes()?);
                        alerts::insert_alert(
                            client,
                            &id,
                            &f.project_id,
                            f.kind,
                            &f.subject_id,
                            f.detail.as_deref(),
                            now,
                        )
                        .await?
                    }
                };
                if !won {
                    continue;
                }
                notify(state, client, f, AlertState::Open).await?;
                run.opened += 1;
            }
        }
    }

    for row in &open {
        if failing_keys.contains(&key(&row.kind, &row.subject_id)) {
            continue;
        }
        if !alerts::resolve(client, &row.id, now).await? {
            continue;
        }
        // A deleted app, webhook or integration resolves without an email.
        if let Some(mut subject) = subject_of(client, row).await?
            && row.last_notified_at.is_some()
        {
            subject.idle = idle.contains(&row.subject_id) && !subject.turned_off;
            notify(state, client, &subject, AlertState::Resolved).await?;
        }
        run.resolved += 1;
    }
    Ok(run)
}

fn kind_of(kind: &str) -> &'static str {
    match kind {
        "webhook" => "webhook",
        "store_credentials" => "store_credentials",
        "integration" => "integration",
        _ => "store_notifications",
    }
}

/// `subjectOf`: the subject of a resolved alert, `None` when it was deleted.
async fn subject_of(client: &fr_db::Client, row: &AlertRow) -> Result<Option<Failing>, V2Error> {
    let base = Failing {
        project_id: row.project_id.clone(),
        kind: kind_of(&row.kind),
        subject_id: row.subject_id.clone(),
        ..Failing::default()
    };
    if row.kind == "integration" {
        return Ok(alerts::integration(client, &row.subject_id)
            .await?
            .map(|integration| Failing {
                subject_name: integration.name,
                partner: Some(partner_of(&integration.kind)),
                path: Some(delivery_log_path(&integration.kind, &row.subject_id)),
                turned_off: !integration.enabled,
                ..base
            }));
    }
    Ok(alerts::subject_name(client, &row.kind, &row.subject_id)
        .await?
        .map(|name| Failing {
            subject_name: name,
            ..base
        }))
}

fn partner_of(kind: &str) -> String {
    crate::integrations_partners::partner_name(kind)
        .unwrap_or(kind)
        .to_owned()
}

/// `deliveryLogPath`: the integration's dashboard page, scrolled to its delivery log.
fn delivery_log_path(kind: &str, id: &str) -> String {
    format!(
        "integrations/{}?id={}#deliveries",
        crate::v2::encode_uri_component(kind),
        crate::v2::encode_uri_component(id)
    )
}

fn trips_rate(rate: Option<(i64, i64)>) -> bool {
    rate.is_some_and(|(attempts, failed)| {
        attempts >= INTEGRATION_MIN_ATTEMPTS
            && failed as f64 > attempts as f64 * INTEGRATION_FAILURE_RATE
    })
}

fn rate_recovered(rate: Option<(i64, i64)>) -> bool {
    rate.is_none_or(|(attempts, failed)| {
        attempts < INTEGRATION_MIN_ATTEMPTS
            || failed as f64 <= attempts as f64 * INTEGRATION_RECOVERED_RATE
    })
}

/// `failingIntegrations`: the integrations whose alert should be open, and the open ones that
/// close as idle.
async fn failing_integrations(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    open: &[&AlertRow],
) -> Result<(Vec<Failing>, HashSet<String>), fr_db::models::QueryError> {
    let rates = alerts::integration_failure_rates(client, now - ms(INTEGRATION_WINDOW_MS)).await?;
    let mut ids: Vec<String> = rates
        .iter()
        .filter(|(_, rate)| trips_rate(Some(**rate)))
        .map(|(id, _)| id.clone())
        .collect();
    for alert in open {
        if !ids.contains(&alert.subject_id) {
            ids.push(alert.subject_id.clone());
        }
    }
    let open_ids: Vec<String> = open.iter().map(|a| a.subject_id.clone()).collect();
    let failed = alerts::last_integration_failures(client, &open_ids).await?;
    let mut out = Vec::new();
    let mut idle = HashSet::new();
    for integration in
        alerts::integrations_to_check(client, INTEGRATION_FAILED_DELIVERIES, &ids).await?
    {
        let rate = rates.get(&integration.id).copied();
        let in_row = integration.failed_deliveries_in_row >= INTEGRATION_FAILED_DELIVERIES;
        let trips = trips_rate(rate);
        let alert = open.iter().find(|a| a.subject_id == integration.id);
        let mut holding = false;
        if let Some(alert) = alert
            && !in_row
            && !trips
        {
            let recovered = integration.failed_deliveries_in_row == 0
                && integration
                    .last_delivered_at
                    .is_some_and(|at| at > alert.opened_at)
                && rate_recovered(rate);
            let quiet = failed
                .get(&integration.id)
                .is_none_or(|last| now - *last >= ms(INTEGRATION_IDLE_MS));
            if recovered {
                continue;
            }
            if quiet {
                idle.insert(integration.id.clone());
                continue;
            }
            holding = true;
        }
        if !in_row && !trips && !holding {
            continue;
        }
        let mut facts = Vec::new();
        if in_row {
            facts.push(format!(
                "The last {} deliveries failed, one after the other.",
                integration.failed_deliveries_in_row
            ));
        }
        if trips && let Some((attempts, failed)) = rate {
            facts.push(format!(
                "{failed} of {attempts} delivery attempts in the last hour failed ({}%).",
                js_round(failed as f64 / attempts as f64 * 100.0)
            ));
        }
        if facts.is_empty() {
            facts.push(match rate {
                Some((attempts, failed)) if attempts > 0 => {
                    format!("{failed} of {attempts} delivery attempts in the last hour failed.")
                }
                _ => "Deliveries are still failing since the first email about this.".to_owned(),
            });
        }
        out.push(Failing {
            project_id: integration.project_id,
            kind: "integration",
            path: Some(delivery_log_path(&integration.kind, &integration.id)),
            partner: Some(partner_of(&integration.kind)),
            subject_id: integration.id,
            subject_name: integration.name,
            detail: integration.last_error,
            facts,
            ..Failing::default()
        });
    }
    Ok((out, idle))
}

/// `Math.round`: halves round up.
fn js_round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlertState {
    Open,
    Reminder,
    Resolved,
}

/// `notify`: emails every admin of the project who has alert emails on.
async fn notify(
    state: &AppState,
    client: &fr_db::Client,
    f: &Failing,
    alert_state: AlertState,
) -> Result<usize, V2Error> {
    let Some(project_name) = alerts::project_name(client, &f.project_id).await? else {
        return Ok(0);
    };
    let admins = alerts::alert_recipients(client, &f.project_id, f.kind == "integration").await?;
    let base = state
        .public_url()
        .unwrap_or("http://localhost:8787")
        .trim_end_matches('/')
        .to_owned();
    let path = f.path.clone().unwrap_or_else(|| {
        if f.kind == "webhook" {
            format!("integrations/webhooks/{}", f.subject_id)
        } else {
            format!("apps/{}", f.subject_id)
        }
    });
    let url = format!("{base}/projects/{}/{path}", f.project_id);
    let (subject, text, html) = alert_email(&base, alert_state, f, &project_name, &url);
    let Some(mailer) = state.mailer() else {
        return Ok(0);
    };
    let mut sent = 0;
    for to in admins {
        let mail = crate::OutgoingMail {
            to: to.clone(),
            subject: subject.clone(),
            text: text.clone(),
            html: html.clone(),
            reply_to: None,
            headers: Vec::new(),
            from_name: None,
            from: None,
        };
        match mailer.send(mail).await {
            Ok(true) => sent += 1,
            Ok(false) => {}
            Err(error) => eprintln!("[mail] sending \"{subject}\" to {to} failed: {error}"),
        }
    }
    Ok(sent)
}

/// `integrationLabel`: the integration's name, with the partner's when they differ.
fn integration_label(f: &Failing) -> String {
    match &f.partner {
        Some(partner) if *partner != f.subject_name => format!("{} ({partner})", f.subject_name),
        _ => f.subject_name.clone(),
    }
}

/// `alertEmail` with `ALERT_COPY` (`mail/templates.ts`), in the account emails' layout.
fn alert_email(
    base: &str,
    alert_state: AlertState,
    f: &Failing,
    project: &str,
    url: &str,
) -> crate::billing::Rendered {
    let name = &f.subject_name;
    let resolved = alert_state == AlertState::Resolved;
    let (subject, heading, body): (String, String, Vec<String>) = match (f.kind, resolved) {
        ("store_notifications", false) => (
            format!("Store notifications are failing for {name}"),
            format!("Store notifications are failing for {name}"),
            vec![format!(
                "FullRevenue could not process the latest server notification for {name} in {project}. Renewals, cancellations and refunds can arrive late until this is fixed."
            )],
        ),
        ("store_notifications", true) => (
            format!("Resolved: store notifications for {name}"),
            format!("Store notifications work again for {name}"),
            vec![format!(
                "The latest notification for {name} in {project} was processed. Nothing else to do."
            )],
        ),
        ("webhook", false) => (
            format!("Webhook {name} is failing"),
            format!("Webhook {name} is failing"),
            vec![format!(
                "The last 5 deliveries to the webhook {name} in {project} failed. FullRevenue keeps retrying each event 5 times over about 2.5 hours, then gives up; you can resend failed deliveries from the delivery log."
            )],
        ),
        ("webhook", true) => (
            format!("Resolved: webhook {name}"),
            format!("Webhook {name} works again"),
            vec![format!(
                "A delivery to {name} in {project} succeeded. Check the delivery log for events that failed earlier."
            )],
        ),
        ("integration", false) => {
            let label = integration_label(f);
            let mut body = vec![format!(
                "Events from {project} are not reaching the integration {label}."
            )];
            body.extend(f.facts.iter().cloned());
            body.push("FullRevenue retries an event 5 times over about 2.5 hours when the partner times out or answers with a server error. Fix the settings, then use Replay failed in the delivery log to send the failed events again.".to_owned());
            (
                format!("Integration {label} is failing"),
                format!("Integration {label} is failing"),
                body,
            )
        }
        ("integration", true) => {
            let label = integration_label(f);
            if f.idle {
                (
                    format!("Resolved: integration {label}"),
                    format!("No failures for {label} in 7 days"),
                    vec![format!(
                        "No delivery to {label} in {project} has failed for 7 days, so this alert is closed. It opens again if deliveries keep failing."
                    )],
                )
            } else if f.turned_off {
                (
                    format!("Resolved: integration {label}"),
                    format!("Integration {label} is turned off"),
                    vec![format!(
                        "{label} in {project} was turned off, so this alert is closed. Failed deliveries wait until you turn it back on."
                    )],
                )
            } else {
                (
                    format!("Resolved: integration {label}"),
                    format!("Integration {label} works again"),
                    vec![format!(
                        "Events from {project} reach {label} again. Check the delivery log for events that failed earlier, and replay them."
                    )],
                )
            }
        }
        (_, false) => (
            format!("The store rejected the credentials for {name}"),
            format!("The store rejected the credentials for {name}"),
            vec![format!(
                "{name} in {project} could not authenticate with the store, so FullRevenue cannot check purchases or read subscription changes for it. Upload a working key in the app's settings."
            )],
        ),
        (_, true) => (
            format!("Resolved: store credentials for {name}"),
            format!("The store accepts the credentials for {name} again"),
            vec![format!(
                "{name} in {project} authenticates with the store again."
            )],
        ),
    };
    let subject = if alert_state == AlertState::Reminder {
        format!("Still failing: {subject}")
    } else {
        subject
    };
    let mut paragraphs = body.clone();
    if !resolved && let Some(detail) = f.detail.as_deref().filter(|d| !d.is_empty()) {
        paragraphs.push(format!("Last error: {detail}"));
    }
    let button = if f.kind == "integration" {
        "Open the delivery log"
    } else if resolved {
        "Open the dashboard"
    } else {
        "Fix it in the dashboard"
    };
    let after: Vec<String> = if resolved {
        Vec::new()
    } else {
        vec![
            "You get at most one email a day while this stays broken, and one when it recovers."
                .to_owned(),
        ]
    };
    let reason = if f.kind == "integration" {
        format!(
            "You received this because you are an admin of {project}. Turn integration failure emails off in your notification settings."
        )
    } else {
        format!(
            "You received this because you are an admin of {project}. Turn these emails off in your notification settings."
        )
    };
    crate::billing::layout(
        &subject,
        &body[0],
        &heading,
        &paragraphs,
        button,
        url,
        &after,
        &reason,
        &format!("{base}/account/notifications"),
    )
}
