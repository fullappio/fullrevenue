#![recursion_limit = "512"]
#![allow(dead_code)]

//! The weekly insights digest email: one mail per project admin, once per ISO week.
//!
//! Sources, ported literally: `apps/server/src/services/insights/digest.ts` (`runInsightsDigest`,
//! `emailDigest`, `digestOpen`, `numberLine`) and `insightsDigestEmail` in
//! `apps/server/src/mail/templates.ts`.
//!
//! What it proves: before Monday 06:00 UTC nothing goes out; after it, a project whose digest is
//! ready and never emailed gets exactly one email to its admin, with the week's ideas, the
//! Overview link and the signed `/auth/insights/unsubscribe?token=…` link (and the RFC 8058
//! headers); the row is stamped `emailed_at` and a second tick in the same week is silent; an
//! admin with the digest off gets no mail; a project with FullRevenue AI disabled is not picked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use fr_api::{AppState, MailFuture, Mailer, OutgoingMail, run_insights_digest};
use fr_db::Client;
use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};

/// `2026-08-31` is a Monday; the digest time that week is 06:00 UTC.
const NOW: &str = "2026-08-31T07:00:00Z";
const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const WEEK: &str = "2026-08-31";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

#[derive(Default)]
struct FakeMailer {
    mails: Mutex<Vec<OutgoingMail>>,
}

impl FakeMailer {
    fn new() -> Self {
        Self::default()
    }

    fn to(&self, address: &str) -> Vec<OutgoingMail> {
        self.mails
            .lock()
            .unwrap()
            .iter()
            .filter(|mail| mail.to == address)
            .cloned()
            .collect()
    }

    fn count(&self) -> usize {
        self.mails.lock().unwrap().len()
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        self.mails.lock().unwrap().push(mail);
        Box::pin(async { Ok(true) })
    }
}

fn cloud_state(url: &str, mailer: Arc<FakeMailer>) -> AppState {
    let vars: HashMap<String, String> = HashMap::from([
        ("FULLREVENUE_EDITION".to_owned(), "cloud".to_owned()),
        (
            "FULLREVENUE_PUBLIC_URL".to_owned(),
            "https://app.example".to_owned(),
        ),
        ("FULLREVENUE_SIGNING_KEY".to_owned(), SIGNING_KEY.to_owned()),
        // A runtime exists (the digest needs one); no model call happens in this test.
        ("FULLREVENUE_ASSISTANT_FAKE".to_owned(), "1".to_owned()),
    ]);
    AppState::from_vars(
        &|name| vars.get(name).cloned(),
        Some(url.to_owned()),
        || ts(NOW),
    )
    .expect("a valid signing key")
    .with_mailer(mailer)
}

const SEED: &str = r#"
begin;
insert into users (id, email, name, email_verified_at, insights_emails) values
  ('usr_owner', 'owner@example.com', 'Owner',      '2026-01-01T00:00:00Z', true),
  ('usr_off',   'off@example.com',   'Off Admin',  '2026-01-01T00:00:00Z', false);
insert into projects (id, name, owner_user_id, ai_access) values
  ('proj_dig', 'Digest Project', 'usr_owner', 'read_write'),
  ('proj_off', 'Off Project',    'usr_off',   'read_write'),
  ('proj_ai',  'AI Off Project', 'usr_owner', 'disabled');
insert into memberships (user_id, project_id, role) values
  ('usr_owner', 'proj_dig', 'admin'),
  ('usr_off',   'proj_off', 'admin'),
  ('usr_owner', 'proj_ai',  'admin');
insert into ai_insights (project_id, week, status, insights, generated_by) values
  ('proj_dig', '2026-08-31', 'ready', @INSIGHTS@, 'usr_owner'),
  ('proj_ai',  '2026-08-31', 'ready', @INSIGHTS@, 'usr_owner');
commit;
"#;

/// The digest the model wrote: two ideas, each citing numbers of the pack.
fn insights() -> Value {
    json!([
        {
            "id": "ins_1",
            "title": "Raise the monthly price",
            "finding": "Paid conversion grew while the price stayed put.",
            "recommendation": "Test a higher monthly price on one offering.",
            "metric_ids": ["mrr"],
            "numbers": [{
                "id": "mrr",
                "label": "MRR (last 28 days)",
                "unit": "$",
                "value": 4210,
                "previous": 4000,
                "change_pct": 5.25,
                "window": "last 28 days",
            }],
            "link": "/projects/proj_dig/metrics/mrr",
            "ask": "Tell me more",
        },
        {
            "id": "ins_2",
            "title": "Win back churned trials",
            "finding": "Churn fell but still leaves money on the table.",
            "recommendation": "Send a win-back campaign to churned trials.",
            "metric_ids": ["churn"],
            "numbers": [{
                "id": "churn",
                "label": "Churn",
                "unit": "%",
                "value": 3.1,
                "previous": 4.0,
                "change_pct": -22.5,
                "window": "last 28 days",
            }],
            "link": "/projects/proj_dig/metrics/churn",
            "ask": "Tell me more",
        }
    ])
}

fn seed() -> String {
    SEED.replace("@INSIGHTS@", &format!("'{}'", insights()))
}

async fn stamp(client: &Client, project_id: &str) -> i64 {
    let row = client
        .query_one(
            "select count(*) from ai_insights where project_id = $1 and emailed_at is not null",
            &[&project_id],
        )
        .await
        .expect("the emailed_at stamp");
    row.get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_weekly_digest_emails_once_with_its_unsubscribe_link() {
    let database = TestDb::start(&seed()).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let mailer = Arc::new(FakeMailer::new());
    let state = cloud_state(&url, mailer.clone());

    // Before Monday 06:00 UTC the week's digest has not opened yet.
    let report = run_insights_digest(&state, Some(&url), ts("2026-08-31T05:00:00Z"), false)
        .await
        .expect("the early tick");
    assert_eq!(report, fr_api::InsightsDigestReport::default());
    assert_eq!(mailer.count(), 0);
    assert_eq!(stamp(&client, "proj_dig").await, 0);

    // After it, the ready digest goes to the admin with the digest on.
    let report = run_insights_digest(&state, Some(&url), ts(NOW), false)
        .await
        .expect("the digest tick");
    assert_eq!(report.emailed, 1);
    assert_eq!(report.project.as_deref(), Some("proj_dig"));
    let mails = mailer.to("owner@example.com");
    assert_eq!(mails.len(), 1);
    assert_eq!(
        mails[0].subject,
        "Digest Project: 2 growth ideas for the week of August 31"
    );
    assert_eq!(
        mails[0].text.lines().next(),
        Some("2 growth ideas for Digest Project")
    );
    assert!(
        mails[0]
            .text
            .contains("FullRevenue AI read your charts for the week of August 31"),
        "{}",
        mails[0].text
    );
    // The numbers come from the pack, with the TypeScript's formatting: the label loses its
    // parenthesis, `$` keeps its cents rule, `%` one decimal, and the sign is a real minus.
    assert!(
        mails[0].text.contains("MRR $4,210 (+5.2%)"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0].text.contains("Churn 3.1% (−22.5%)"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("What to do: Test a higher monthly price on one offering.")
    );
    assert!(
        mails[0]
            .text
            .contains("Open the chart: https://app.example/projects/proj_dig/metrics/mrr"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("Open the Overview: https://app.example/projects/proj_dig/overview")
    );
    assert!(
        mails[0].text.contains(
            "Stop the weekly digest: https://app.example/auth/insights/unsubscribe?token="
        ),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("You received this because you are an admin of Digest Project")
    );
    // The one-click headers ride along on an https link.
    let headers: Vec<(&str, &str)> = mails[0]
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(
        headers.first().map(|(name, _)| *name),
        Some("List-Unsubscribe")
    );
    assert_eq!(
        headers.get(1).map(|(name, _)| *name),
        Some("List-Unsubscribe-Post")
    );
    assert_eq!(
        headers.get(1).map(|(_, value)| *value),
        Some("List-Unsubscribe=One-Click")
    );
    // The row is stamped, so the week is done.
    assert_eq!(stamp(&client, "proj_dig").await, 1);

    // A second tick in the same week is silent.
    let report = run_insights_digest(&state, Some(&url), ts(NOW), false)
        .await
        .expect("the second tick");
    assert_eq!(report, fr_api::InsightsDigestReport::default());
    assert_eq!(mailer.count(), 1);

    // A project whose admin turned the digest off sends nothing: the row is claimed (so the tick
    // moves on, as the TypeScript) but no address is mailed.
    client
        .execute(
            "insert into ai_insights (project_id, week, status, insights, generated_by) \
             values ('proj_off', $1, 'ready', $2, 'usr_off')",
            &[&WEEK, &insights()],
        )
        .await
        .expect("the off project's digest");
    let report = run_insights_digest(&state, Some(&url), ts(NOW), false)
        .await
        .expect("the off tick");
    assert_eq!(report.emailed, 0);
    assert_eq!(mailer.to("off@example.com").len(), 0);
    assert_eq!(stamp(&client, "proj_off").await, 1);

    // A project with FullRevenue AI off is never picked, stamped or mailed.
    assert_eq!(stamp(&client, "proj_ai").await, 0);
    let report = run_insights_digest(&state, Some(&url), ts(NOW), false)
        .await
        .expect("the quiet tick");
    assert_eq!(report, fr_api::InsightsDigestReport::default());
    assert_eq!(stamp(&client, "proj_ai").await, 0);
    assert_eq!(mailer.count(), 1);

    // A deployment without a database says so instead of panicking.
    assert!(matches!(
        run_insights_digest(&state, None, ts(NOW), false).await,
        Err(fr_api::InsightsDigestError::NoDatabase)
    ));
}
