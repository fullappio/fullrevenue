//! The tick's email jobs (win-back campaigns, payment recovery, alerts) against a real SQLite
//! database and a fake mailer, with the cases of the TypeScript tests (`test/winback.test.ts`,
//! `test/payment-recovery.test.ts`, `test/alerts.test.ts`).

use std::sync::{Arc, Mutex};

use fr_db::Executor;
use fr_test_support::TestDb;

use super::tests::at;
use crate::AppState;
use crate::state::{MailFuture, Mailer, OutgoingMail};

const SEED: &str = r#"
insert into projects (id, name, recovery_settings) values
  ('proj_o', 'Outreach', '{"enabled": true, "window_days": 30, "include_sandbox": false, "sender_name": null, "steps": [
    {"day": 0, "subject": "Your payment for {app} didn''t go through", "heading": "Update your payment method", "body": "We couldn''t charge you.", "button_label": "Update payment"},
    {"day": 3, "subject": "Action needed: keep your {app} subscription", "heading": "At risk", "body": "Still failing.", "button_label": "Update payment"},
    {"day": 7, "subject": "Last reminder: your {app} subscription", "heading": "Don''t lose it", "body": "Update today.\n\nIt takes a minute.", "button_label": "Fix {app}"}]}');
insert into users (id, email, name, alert_emails, integration_alert_emails) values
  ('usr_admin', 'admin@outreach.test', 'Admin', 1, 1),
  ('usr_quiet', 'quiet@outreach.test', 'Quiet', 0, 1),
  ('usr_member', 'member@outreach.test', 'Member', 1, 1);
insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_o', 'admin'), ('usr_quiet', 'proj_o', 'admin'), ('usr_member', 'proj_o', 'member');
insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) values
  ('app_ios', 'proj_o', 'iOS', 'app_store', 'com.example.outreach', 'appl_outreach', '{}');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_ana', 'proj_o', 'ana', '2026-01-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z'),
  ('cus_ben', 'proj_o', 'ben', '2026-01-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z'),
  ('cus_cy', 'proj_o', 'cy', '2026-01-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z');
insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_o', 'ana', 'cus_ana'), ('proj_o', 'ben', 'cus_ben'), ('proj_o', 'cy', 'cus_cy');
insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_ana', '$email', 'ana@example.com', 1756000000000),
  ('cus_ben', '$email', ' ben@example.com ', 1756000000000),
  ('cus_cy', '$email', 'cy@example.com', 1756000000000);
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
  is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, price_usd,
  billing_issues_detected_at) values
  ('sub_ana', 'proj_o', 'cus_ana', 'app_ios', 'app_store', 'key_ana', 'pro', 0,
   '2026-07-22T00:00:00.000Z', '2026-06-22T00:00:00.000Z', '2026-08-22T00:00:00.000Z', 'normal', 9.99, null),
  ('sub_ben', 'proj_o', 'cus_ben', 'app_ios', 'app_store', 'key_ben', 'pro', 0,
   '2026-08-24T00:00:00.000Z', '2026-06-24T00:00:00.000Z', '2026-09-24T00:00:00.000Z', 'normal', 9.99,
   '2026-08-24T00:00:00.000Z'),
  ('sub_cy', 'proj_o', 'cus_cy', 'app_ios', 'app_store', 'key_cy', 'pro', 0,
   '2026-08-24T00:00:00.000Z', '2026-06-24T00:00:00.000Z', '2026-09-24T00:00:00.000Z', 'normal', 9.99, null);
insert into recovery_cases (id, project_id, customer_id, subscription_id, app_id, store, store_key,
  product_id, is_sandbox, status, detected_at, at_risk_usd, next_step_at, token, center_token) values
  ('rcv_ben', 'proj_o', 'cus_ben', 'sub_ben', 'app_ios', 'app_store', 'key_ben', 'pro', 0, 'open',
   '2026-08-24T00:00:00.000Z', 9.99, '2026-08-24T00:00:00.000Z', 'tok_ben_1234567890', 'ctr_ben'),
  ('rcv_cy', 'proj_o', 'cus_cy', 'sub_cy', 'app_ios', 'app_store', 'key_cy', 'pro', 0, 'open',
   '2026-08-30T00:00:00.000Z', 9.99, '2026-08-30T00:00:00.000Z', 'tok_cy_12345678901', 'ctr_cy'),
  ('rcv_old', 'proj_o', 'cus_ana', 'sub_ana', 'app_ios', 'app_store', 'key_ana', 'pro', 0, 'open',
   '2026-07-01T00:00:00.000Z', 9.99, '2026-07-08T00:00:00.000Z', 'tok_old_1234567890', 'ctr_old');
insert into winback_campaigns (id, project_id, name, status, audience, email, offer, send_hour_utc,
  track_opens, created_at) values
  ('wbc_1', 'proj_o', 'Come back', 'active',
   '{"churned_min_days":3,"churned_max_days":60,"product_ids":[],"stores":[],"audience_id":null}',
   '{"subject":"We miss you","heading":"Come back","body":"Your offer is waiting.\n\nSee you soon.","button_label":"See offer","sender_name":null}',
   '{"type":"store"}', 16, 1, '2026-07-01T00:00:00.000Z');
"#;

#[derive(Default)]
struct FakeMailer {
    sent: Mutex<Vec<OutgoingMail>>,
}

impl FakeMailer {
    fn take(&self) -> Vec<OutgoingMail> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        Box::pin(async move {
            self.sent.lock().unwrap().push(mail);
            Ok(true)
        })
    }
}

async fn setup(now: &str) -> (TestDb, AppState, fr_db::Client, Arc<FakeMailer>) {
    let database = TestDb::start(SEED).await;
    let mailer = Arc::new(FakeMailer::default());
    let state = AppState::with_clock(database.url(), at(now))
        .with_public_url(Some("https://up.test".to_owned()))
        .with_mailer(mailer.clone());
    let client = database.client();
    (database, state, client, mailer)
}

fn header<'a>(mail: &'a OutgoingMail, name: &str) -> Option<&'a str> {
    mail.headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[tokio::test]
async fn a_winback_campaign_runs_once_a_day_at_its_hour_with_the_full_email() {
    let (_db, state, client, mailer) = setup("2026-09-01T15:30:00Z").await;
    // Before the campaign's hour nothing goes out.
    let sent = crate::lifecycle::run_due_campaigns(&state, &client, at("2026-09-01T15:30:00Z"))
        .await
        .expect("run");
    assert_eq!(sent, 0);
    assert!(mailer.take().is_empty());

    let now = at("2026-09-01T16:30:00Z");
    let sent = crate::lifecycle::run_due_campaigns(&state, &client, now)
        .await
        .expect("run");
    assert_eq!(sent, 1, "ana churned 10 days ago");
    let mails = mailer.take();
    assert_eq!(mails.len(), 1);
    let mail = &mails[0];
    assert_eq!(mail.to, "ana@example.com");
    assert_eq!(mail.subject, "We miss you");
    assert_eq!(mail.from_name.as_deref(), Some("Outreach"));
    // Replies go to the project's support address (by default, its owner's).
    assert_eq!(mail.reply_to.as_deref(), Some("admin@outreach.test"));
    let row = client
        .query_one(
            "select token, offer_url, last_run_at from winback_sends s join winback_campaigns c \
             on c.id = s.campaign_id where s.customer_id = 'cus_ana'",
            &[],
        )
        .await
        .expect("send row");
    let token: String = row.get("token");
    let offer: String = row.get("offer_url");
    assert_eq!(offer, "https://apps.apple.com/account/subscriptions");
    assert!(
        mail.html
            .contains(&format!("href=\"https://up.test/v1/winback/c/{token}\""))
    );
    assert!(
        mail.html
            .contains(&format!("src=\"https://up.test/v1/winback/o/{token}\""))
    );
    assert!(mail.html.contains(">See offer</a>"));
    assert!(mail.html.contains(">Your offer is waiting.</p>"));
    assert!(mail.html.contains(">See you soon.</p>"));
    assert!(
        mail.text
            .contains(&format!("See offer: https://up.test/v1/winback/c/{token}"))
    );
    assert_eq!(
        header(mail, "List-Unsubscribe"),
        Some(format!("<https://up.test/v1/winback/u/{token}>").as_str())
    );
    assert_eq!(
        header(mail, "List-Unsubscribe-Post"),
        Some("List-Unsubscribe=One-Click")
    );
    assert!(
        row.get::<_, Option<chrono::DateTime<chrono::Utc>>>("last_run_at")
            .is_some()
    );

    // The same day's later ticks do nothing; ana never gets the campaign twice.
    let again = crate::lifecycle::run_due_campaigns(&state, &client, at("2026-09-01T17:30:00Z"))
        .await
        .expect("run");
    assert_eq!(again, 0);
    let next_day = crate::lifecycle::run_due_campaigns(&state, &client, at("2026-09-02T16:30:00Z"))
        .await
        .expect("run");
    assert_eq!(next_day, 0);
    assert!(mailer.take().is_empty());
}

#[tokio::test]
async fn payment_recovery_sends_the_latest_due_step_and_closes_old_cases() {
    let now = at("2026-09-01T16:30:00Z");
    let (_db, state, client, mailer) = setup("2026-09-01T16:30:00Z").await;
    // Without an address for links (no public URL, no saved `link_base`), nothing is picked.
    let run = crate::lifecycle::run_payment_recovery(&state, &client, now, None, None, 100)
        .await
        .expect("run");
    assert_eq!(run.closed, 1, "the July case's 30-day window passed");
    assert_eq!((run.sent, run.failed, run.skipped), (0, 0, 0));
    let lost: String = client
        .query_one(
            "select lost_reason from recovery_cases where id = 'rcv_old'",
            &[],
        )
        .await
        .expect("case")
        .get("lost_reason");
    assert_eq!(lost, "window_passed");

    let run = crate::lifecycle::run_payment_recovery(
        &state,
        &client,
        now,
        Some("https://up.test"),
        None,
        100,
    )
    .await
    .expect("run");
    assert_eq!(
        (run.sent, run.failed, run.skipped, run.closed),
        (1, 0, 1, 0),
        "ben gets a step; cy's billing issue was settled"
    );
    let mails = mailer.take();
    assert_eq!(mails.len(), 1);
    let mail = &mails[0];
    assert_eq!(mail.to, "ben@example.com");
    // Day 8: steps 0 and 3 were never sent, so the day-7 step goes and the earlier ones are skipped.
    assert_eq!(mail.subject, "Last reminder: your Outreach subscription");
    assert_eq!(mail.from_name.as_deref(), Some("Outreach"));
    assert!(
        mail.html
            .contains("href=\"https://up.test/v1/recovery/l/tok_ben_1234567890\"")
    );
    assert!(mail.html.contains(">Fix Outreach</a>"));
    assert!(
        mail.html
            .contains("a payment for your Outreach subscription failed.")
    );
    assert_eq!(
        header(mail, "List-Unsubscribe"),
        Some("<https://up.test/v1/recovery/u/tok_ben_1234567890>")
    );
    let case = client
        .query_one(
            "select steps_sent, next_step_at, email, first_sent_at from recovery_cases where id = 'rcv_ben'",
            &[],
        )
        .await
        .expect("case");
    assert_eq!(case.get::<_, i32>("steps_sent"), 3);
    assert_eq!(
        case.get::<_, Option<chrono::DateTime<chrono::Utc>>>("next_step_at"),
        None
    );
    assert_eq!(case.get::<_, String>("email"), "ben@example.com");
    let step: i32 = client
        .query_one(
            "select step from recovery_messages where case_id = 'rcv_ben'",
            &[],
        )
        .await
        .expect("message")
        .get("step");
    assert_eq!(step, 2);
    let cy = client
        .query_one(
            "select skip_reason, next_step_at from recovery_cases where id = 'rcv_cy'",
            &[],
        )
        .await
        .expect("case");
    assert_eq!(cy.get::<_, String>("skip_reason"), "issue_cleared");
    assert_eq!(
        cy.get::<_, Option<chrono::DateTime<chrono::Utc>>>("next_step_at"),
        None
    );

    // Nothing is due any more.
    let run = crate::lifecycle::run_payment_recovery(
        &state,
        &client,
        now,
        Some("https://up.test"),
        None,
        100,
    )
    .await
    .expect("run");
    assert_eq!((run.sent, run.skipped), (0, 0));
    assert!(mailer.take().is_empty());
}

#[tokio::test]
async fn alerts_open_once_remind_daily_probe_webhooks_and_resolve() {
    let (_db, state, client, mailer) = setup("2026-09-01T12:00:00Z").await;
    client
        .batch_execute(
            "insert into webhooks (id, project_id, name, url, signing_secret, consecutive_failures, last_error) \
               values ('wh_1', 'proj_o', 'Hooks', 'https://hooks.test/in', 'whsec_x', 5, 'HTTP 500'); \
             update apps set credentials_status = 'failing', credentials_error = 'Apple answered 401.' \
               where id = 'app_ios';",
        )
        .await
        .expect("seed");
    let t0 = at("2026-09-01T12:00:00Z");
    let run = crate::alerts::run_alerts(&state, &client, t0)
        .await
        .expect("run");
    assert_eq!((run.opened, run.reminded, run.resolved), (2, 0, 0));
    let mut subjects: Vec<(String, String)> = mailer
        .take()
        .into_iter()
        .map(|mail| (mail.to, mail.subject))
        .collect();
    subjects.sort();
    assert_eq!(
        subjects,
        vec![
            (
                "admin@outreach.test".to_owned(),
                "The store rejected the credentials for iOS".to_owned()
            ),
            (
                "admin@outreach.test".to_owned(),
                "Webhook Hooks is failing".to_owned()
            ),
        ],
        "admins with alert emails only"
    );

    // A second run while nothing changed sends nothing.
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-01T12:01:00Z"))
        .await
        .expect("run");
    assert_eq!((run.opened, run.reminded), (0, 0));
    assert!(mailer.take().is_empty());

    // A day later: the credentials get a reminder; the idle webhook gets a TEST probe instead.
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-02T12:30:00Z"))
        .await
        .expect("run");
    assert_eq!(run.reminded, 1);
    let mails = mailer.take();
    assert_eq!(mails.len(), 1);
    assert_eq!(
        mails[0].subject,
        "Still failing: The store rejected the credentials for iOS"
    );
    assert!(mails[0].text.contains("Last error: Apple answered 401."));
    assert!(
        mails[0]
            .html
            .contains("https://up.test/projects/proj_o/apps/app_ios")
    );
    let probes: i64 = client
        .query_one(
            "select count(*) as n from webhook_deliveries d join events e on e.id = d.event_id \
             where d.webhook_id = 'wh_1' and e.type = 'TEST' and d.status = 'pending'",
            &[],
        )
        .await
        .expect("probe")
        .get("n");
    assert_eq!(probes, 1);
    // The reminder waits 15 minutes for the probe's answer.
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-02T12:40:00Z"))
        .await
        .expect("run");
    assert_eq!(run.reminded, 0);
    assert!(mailer.take().is_empty());
    // The probe is still in flight after that: the reminder goes, and no second probe.
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-02T12:50:00Z"))
        .await
        .expect("run");
    assert_eq!(run.reminded, 1);
    let mails = mailer.take();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].subject, "Still failing: Webhook Hooks is failing");
    assert!(mails[0].text.contains("Last error: HTTP 500"));
    let deliveries: i64 = client
        .query_one(
            "select count(*) as n from webhook_deliveries where webhook_id = 'wh_1'",
            &[],
        )
        .await
        .expect("probe")
        .get("n");
    assert_eq!(deliveries, 1);

    // Both work again: one "resolved" email each.
    client
        .batch_execute(
            "update webhooks set consecutive_failures = 0 where id = 'wh_1'; \
             update apps set credentials_status = 'ok', credentials_error = null where id = 'app_ios';",
        )
        .await
        .expect("fix");
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-02T13:00:00Z"))
        .await
        .expect("run");
    assert_eq!(run.resolved, 2);
    let mut resolved: Vec<String> = mailer.take().into_iter().map(|mail| mail.subject).collect();
    resolved.sort();
    assert_eq!(
        resolved,
        vec![
            "Resolved: store credentials for iOS".to_owned(),
            "Resolved: webhook Hooks".to_owned()
        ]
    );
}

#[tokio::test]
async fn an_integration_alert_opens_on_the_hours_failure_rate() {
    let (_db, state, client, mailer) = setup("2026-09-01T12:00:00Z").await;
    let attempt = |error: bool, minute: i64| {
        let at_ms = at("2026-09-01T11:00:00Z").timestamp_millis() + minute * 60_000;
        if error {
            format!(r#"{{"at": {at_ms}, "error": "HTTP 400"}}"#)
        } else {
            format!(r#"{{"at": {at_ms}, "status": 200}}"#)
        }
    };
    // 12 attempts in the last hour, 8 failed (67 %), and one attempt before the window.
    let failed: Vec<String> = (0..8).map(|minute| attempt(true, 10 + minute)).collect();
    let ok: Vec<String> = (0..4).map(|minute| attempt(false, 30 + minute)).collect();
    let old = format!(
        r#"{{"at": {}, "error": "old"}}"#,
        at("2026-09-01T09:00:00Z").timestamp_millis()
    );
    client
        .batch_execute(&format!(
            "insert into integrations (id, project_id, kind, name, last_error, created_at) values \
               ('int_1', 'proj_o', 'amplitude', 'Product analytics', 'HTTP 400', '2026-08-01T00:00:00.000Z'); \
             insert into events (id, project_id, type, environment, payload, event_timestamp_ms) values \
               ('evt_1', 'proj_o', 'RENEWAL', 'production', '{{}}', 1), \
               ('evt_2', 'proj_o', 'RENEWAL', 'production', '{{}}', 2); \
             insert into integration_deliveries (id, integration_id, event_id, status, next_attempt_at, last_error, attempt_log) values \
               ('del_1', 'int_1', 'evt_1', 'failed', '2026-09-01T11:20:00.000Z', 'HTTP 400', '[{old}, {}]'), \
               ('del_2', 'int_1', 'evt_2', 'delivered', '2026-09-01T11:40:00.000Z', null, '[{}]');",
            failed.join(", "),
            ok.join(", ")
        ))
        .await
        .expect("seed");
    let rates = fr_db::alerts::integration_failure_rates(&client, at("2026-09-01T11:00:00Z"))
        .await
        .expect("rates");
    assert_eq!(rates.get("int_1"), Some(&(12, 8)));
    let run = crate::alerts::run_alerts(&state, &client, at("2026-09-01T12:00:00Z"))
        .await
        .expect("run");
    assert_eq!(run.opened, 1);
    let mails = mailer.take();
    assert_eq!(mails.len(), 1);
    assert_eq!(
        mails[0].subject,
        "Integration Product analytics (Amplitude) is failing"
    );
    assert!(
        mails[0]
            .text
            .contains("8 of 12 delivery attempts in the last hour failed (67%).")
    );
    assert!(
        mails[0]
            .html
            .contains("https://up.test/projects/proj_o/integrations/amplitude?id=int_1#deliveries")
    );
}

#[tokio::test]
async fn the_maintenance_tick_runs_the_email_jobs() {
    let (_db, state, _client, mailer) = setup("2026-09-01T16:30:00Z").await;
    let report = super::run_maintenance_tick(
        &state,
        at("2026-09-01T16:30:00Z"),
        super::MaintenanceOptions::default(),
    )
    .await
    .expect("tick");
    assert_eq!(report.winback_sent, 1);
    assert_eq!(report.recovery_sent, 1);
    assert_eq!(report.recovery_closed, 1);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(mailer.take().len(), 2);
}
