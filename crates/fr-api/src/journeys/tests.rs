//! `apps/server/test/journeys.test.ts`: the rules that pick a step, the caps and send windows,
//! the tick pass with claims, and every template rendering cleanly.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};
use regex::Regex;

use super::*;
use crate::state::{MailFuture, Mailer, OutgoingMail};

const MIN: i64 = 60_000;

fn at(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value)
        .expect("date")
        .timestamp_millis()
}

fn since() -> i64 {
    at("2026-09-01T00:00:00Z")
}

/// Wednesday 2026-09-30, 15:00 UTC = 11:00 in New York: inside every send window.
fn wed() -> i64 {
    at("2026-09-30T15:00:00Z")
}

fn facts() -> Facts {
    Facts {
        user_id: "usr_1".to_owned(),
        email: "maya@habitly.app".to_owned(),
        name: Some("Maya Chen".to_owned()),
        created_at: wed() - 10 * MIN,
        verified: true,
        time_zone: Some("America/New_York".to_owned()),
        product_emails: true,
        project_id: Some("proj_1".to_owned()),
        project_name: Some("Habitly".to_owned()),
        owns_projects: true,
        plan: "none".to_owned(),
        ..Facts::default()
    }
}

fn sent(steps: &[(StepId, i64)]) -> BTreeMap<StepId, i64> {
    steps.iter().copied().collect()
}

fn pick(f: &Facts, now: i64) -> Option<StepId> {
    pick_step(f, now, since(), None)
}

#[test]
fn welcomes_a_new_owner_5_minutes_after_sign_up_and_only_once() {
    let w = wed();
    assert_eq!(
        pick(
            &Facts {
                created_at: w - MIN,
                ..facts()
            },
            w
        ),
        None
    );
    assert_eq!(pick(&facts(), w), Some(StepId::Welcome));
    let welcomed = Facts {
        sent: sent(&[(StepId::Welcome, w - 5 * MIN)]),
        ..facts()
    };
    assert_eq!(pick(&welcomed, w), None);
}

#[test]
fn no_onboarding_before_the_launch_but_a_pro_first_sale_is_celebrated() {
    let w = wed();
    let old = Facts {
        created_at: at("2026-08-01T00:00:00Z"),
        plan: "pro".to_owned(),
        ..facts()
    };
    assert_eq!(pick(&old, w), None);
    let live = Facts {
        live_at: Some(w - H),
        ..old.clone()
    };
    assert_eq!(pick(&live, w), Some(StepId::FirstSale));
    let enterprise = Facts {
        plan: "enterprise".to_owned(),
        ..live.clone()
    };
    assert_eq!(pick(&enterprise, w), Some(StepId::FirstSale));
    let stale = Facts {
        live_at: Some(w - 4 * D),
        ..old
    };
    assert_ne!(pick(&stale, w), Some(StepId::FirstSale));
    // Without a plan the go-live gate's email covers the first sale.
    let none = Facts {
        created_at: at("2026-08-01T00:00:00Z"),
        live_at: Some(w - H),
        ..facts()
    };
    assert_eq!(pick(&none, w), None);
}

#[test]
fn nudges_only_when_the_next_step_is_missing() {
    let w = wed();
    let welcomed = sent(&[(StepId::Welcome, w - 3 * D)]);
    let created = w - 3 * D;
    let base = Facts {
        created_at: created,
        sent: welcomed.clone(),
        ..facts()
    };
    assert_eq!(pick(&base, w), None);
    let tested = Facts {
        first_app_at: Some(created),
        test_purchase_at: Some(w - 21 * H),
        ..base.clone()
    };
    assert_eq!(pick(&tested, w), Some(StepId::ConnectApp));
    let sdk = Facts {
        first_app_at: Some(created),
        sdk_first_at: Some(w - 25 * H),
        sdk: Some(SdkFact {
            platform: "Flutter".to_owned(),
            version: "9.6.1".to_owned(),
        }),
        ..base.clone()
    };
    assert_eq!(pick(&sdk, w), Some(StepId::StoreKeys));
    let ready = Facts {
        created_at: w - 5 * D,
        sent: welcomed,
        first_app_at: Some(created),
        sdk_first_at: Some(w - 3 * D - H),
        store_connected: true,
        ..facts()
    };
    assert_eq!(pick(&ready, w), Some(StepId::Paywall));
    let published = Facts {
        paywall_published_at: Some(w - D),
        ..ready.clone()
    };
    assert_eq!(pick(&published, w), None);
    let switcher = Facts {
        path: Some("revenuecat".to_owned()),
        ..ready.clone()
    };
    assert_eq!(pick(&switcher, w), Some(StepId::NeedHand));
    let after_store = Facts {
        sent: sent(&[(StepId::Welcome, w - 5 * D), (StepId::StoreKeys, w - D)]),
        ..ready
    };
    assert_eq!(pick(&after_store, w), None);
}

#[test]
fn sends_one_email_matched_to_where_someone_is_stuck() {
    let w = wed();
    let builder = Facts {
        created_at: w - 5 * D - H,
        sent: sent(&[(StepId::Welcome, w - 5 * D)]),
        ..facts()
    };
    assert_eq!(pick(&builder, w), Some(StepId::NeedHand));
    assert_eq!(
        pick(
            &Facts {
                created_at: w - 4 * D,
                ..builder.clone()
            },
            w
        ),
        None
    );
    assert_eq!(
        pick(
            &Facts {
                sent: sent(&[(StepId::Welcome, w - 5 * D), (StepId::NeedHand, w - H)]),
                ..builder.clone()
            },
            w
        ),
        None
    );
    assert_eq!(
        pick(
            &Facts {
                sdk_first_at: Some(w - 2 * D),
                store_connected: true,
                paywall_published_at: Some(w - D),
                ..builder
            },
            w
        ),
        None
    );
    let switcher = Facts {
        path: Some("revenuecat".to_owned()),
        created_at: w - 3 * D - H,
        sent: sent(&[(StepId::Welcome, w - 3 * D)]),
        ..facts()
    };
    assert_eq!(pick(&switcher, w), Some(StepId::NeedHand));
    assert_eq!(
        pick(
            &Facts {
                rc_import_at: Some(w - 2 * D),
                sent: sent(&[
                    (StepId::Welcome, w - 3 * D),
                    (StepId::SideBySide, w - D - H)
                ]),
                ..switcher
            },
            w
        ),
        None
    );
    let no_store = Facts {
        created_at: w - 12 * D,
        sdk_first_at: Some(w - 7 * D),
        sent: sent(&[
            (StepId::Welcome, w - 12 * D),
            (StepId::StoreKeys, w - 5 * D - H),
        ]),
        ..facts()
    };
    assert_eq!(pick(&no_store, w), Some(StepId::NeedHand));
    assert_eq!(
        pick(
            &Facts {
                store_connected: true,
                paywall_published_at: Some(w - D),
                ..no_store
            },
            w
        ),
        None
    );
    let quiet = Facts {
        path: Some("revenuecat".to_owned()),
        created_at: w - 12 * D,
        rc_import_at: Some(w - 7 * D),
        sent: sent(&[
            (StepId::Welcome, w - 12 * D),
            (StepId::SideBySide, w - 5 * D - H),
        ]),
        ..facts()
    };
    assert_eq!(pick(&quiet, w), Some(StepId::NeedHand));
    assert_eq!(
        pick(
            &Facts {
                last_notification_at: Some(w - D),
                ..quiet
            },
            w
        ),
        None
    );
}

#[test]
fn asks_someone_already_selling_to_add_the_sdk() {
    let w = wed();
    let f = Facts {
        created_at: w - 3 * D - H,
        first_app_at: Some(w - 3 * D),
        store_connected: true,
        live_at: Some(w - 2 * D),
        last_sale_at: Some(w - H),
        sent: sent(&[(StepId::Welcome, w - 3 * D), (StepId::FirstSale, w - 2 * D)]),
        ..facts()
    };
    assert_eq!(pick(&f, w), Some(StepId::ConnectApp));
}

#[test]
fn never_nudges_for_a_step_already_done() {
    let w = wed();
    let f = Facts {
        created_at: w - 2 * D,
        sent: sent(&[(StepId::Welcome, w - 2 * D)]),
        test_purchase_at: Some(w - 30 * H),
        first_app_at: Some(w - 31 * H),
        sdk_first_at: Some(w - 2 * H),
        ..facts()
    };
    assert_eq!(pick(&f, w), None);
}

#[test]
fn sends_a_migrator_the_side_by_side_note_and_no_new_developer_nudges() {
    let w = wed();
    let base = Facts {
        created_at: w - 2 * D,
        sent: sent(&[(StepId::Welcome, w - 2 * D)]),
        ..facts()
    };
    assert_eq!(
        pick(
            &Facts {
                path: Some("revenuecat".to_owned()),
                ..base.clone()
            },
            w
        ),
        None
    );
    assert_eq!(
        pick(
            &Facts {
                rc_import_at: Some(w - 25 * H),
                first_app_at: Some(w - D),
                ..base.clone()
            },
            w
        ),
        Some(StepId::SideBySide)
    );
    assert_eq!(
        pick(
            &Facts {
                path: Some("revenuecat".to_owned()),
                first_app_at: Some(w - D),
                test_purchase_at: Some(w - 21 * H),
                ..base
            },
            w
        ),
        None
    );
}

#[test]
fn sends_the_cutover_a_week_after_a_migrators_first_live_sale() {
    let w = wed();
    let f = Facts {
        path: Some("revenuecat".to_owned()),
        created_at: w - 30 * D,
        rc_import_at: Some(w - 25 * D),
        live_at: Some(w - 8 * D),
        sdk_first_at: Some(w - 9 * D),
        sdk_customers: 25,
        last_sale_at: Some(w - H),
        tracked: 6_000.0,
        ..facts()
    };
    assert_eq!(pick(&f, w), Some(StepId::Cutover));
    assert_eq!(
        pick(
            &Facts {
                sdk_customers: 2,
                sent: sent(&[(StepId::FirstSale, w - 8 * D)]),
                ..f.clone()
            },
            w
        ),
        None
    );
    assert_eq!(
        pick(
            &Facts {
                live_at: Some(w - 40 * D),
                ..f.clone()
            },
            w
        ),
        Some(StepId::Cutover)
    );
    let with = |customers: i64, sdk: i64| Facts {
        customers,
        sdk_customers: sdk,
        ..f.clone()
    };
    assert_eq!(pick(&with(40, 4), w), Some(StepId::Cutover));
    assert_eq!(pick(&with(40, 2), w), None);
    assert_eq!(pick(&with(250, 24), w), None);
    assert_eq!(
        pick(
            &Facts {
                sent: sent(&[(StepId::Cutover, w - 2 * D)]),
                ..f
            },
            w
        ),
        None
    );
}

#[test]
fn keeps_at_most_one_email_every_44_hours() {
    let w = wed();
    let f = Facts {
        created_at: w - 10 * D - H,
        sent: sent(&[
            (StepId::Welcome, w - 10 * D),
            (StepId::ConnectApp, w - MIN_GAP_MS + H),
        ]),
        first_app_at: Some(w - 10 * D),
        ..facts()
    };
    assert_eq!(pick(&f, w), None);
    assert_eq!(pick(&f, w + H), Some(StepId::NeedHand));
    let unverified = Facts {
        created_at: w - 25 * H,
        verified: false,
        sent: sent(&[(StepId::Welcome, w - 25 * H)]),
        ..facts()
    };
    assert_eq!(pick(&unverified, w), Some(StepId::VerifyReminder));
}

#[test]
fn holds_nudges_outside_working_hours_in_the_readers_time_zone() {
    let w = wed();
    let f = Facts {
        created_at: w - 10 * D,
        sent: sent(&[(StepId::Welcome, w - 10 * D)]),
        ..facts()
    };
    let tokyo = Facts {
        time_zone: Some("Asia/Tokyo".to_owned()),
        ..f.clone()
    };
    assert_eq!(pick(&tokyo, w), None);
    let saturday = at("2026-10-03T15:00:00Z");
    assert_eq!(
        pick(
            &Facts {
                created_at: saturday - 10 * D,
                ..f
            },
            saturday
        ),
        None
    );
    assert_eq!(
        local_time(w, Some("Not/AZone")),
        local_time(w, Some("America/New_York"))
    );
    assert_eq!(local_time(w, Some("America/New_York")), (11, 3));
    assert_eq!(local_time(w, Some("Asia/Tokyo")), (0, 4));
    let first_sale = STEPS
        .iter()
        .find(|step| step.id == StepId::FirstSale)
        .expect("step");
    assert!(in_window(first_sale, saturday, Some("America/New_York")));
}

#[test]
fn stays_quiet_within_24_hours_of_an_alert_except_for_the_welcome() {
    let w = wed();
    let f = Facts {
        created_at: w - 10 * D - H,
        sent: sent(&[(StepId::Welcome, w - 10 * D)]),
        alert_at: Some(w - 2 * H),
        ..facts()
    };
    assert_eq!(pick(&f, w), None);
    assert_eq!(
        pick(
            &Facts {
                alert_at: Some(w - H),
                ..facts()
            },
            w
        ),
        Some(StepId::Welcome)
    );
}

#[test]
fn sends_a_first_sale_and_the_pro_receipt_right_away() {
    let w = wed();
    let recent = sent(&[(StepId::Welcome, w - 6 * D), (StepId::StoreKeys, w - H)]);
    let live = Facts {
        created_at: w - 6 * D,
        sdk_first_at: Some(w - 2 * D),
        store_connected: true,
        live_at: Some(w - H),
        last_sale_at: Some(w - H),
        sent: recent.clone(),
        ..facts()
    };
    assert_eq!(
        pick(
            &Facts {
                plan: "pro".to_owned(),
                ..live.clone()
            },
            w
        ),
        Some(StepId::FirstSale)
    );
    assert_ne!(pick(&live, w), Some(StepId::FirstSale));
    assert_eq!(
        pick(
            &Facts {
                created_at: w - 60 * D,
                plan: "pro".to_owned(),
                plan_since: Some(w - H),
                sent: recent,
                ..facts()
            },
            w
        ),
        Some(StepId::StandardWelcome)
    );
}

#[test]
fn sends_nothing_to_a_live_account_but_the_one_off_emails() {
    let w = wed();
    let live = Facts {
        created_at: w - 40 * D,
        live_at: Some(w - 29 * D),
        last_sale_at: Some(w - D),
        sdk_last_at: Some(w - H),
        tracked: 6_000.0,
        ..facts()
    };
    assert_eq!(pick(&live, w), None);
    assert_eq!(
        pick(
            &Facts {
                last_sale_at: Some(w - 9 * D),
                sdk_last_at: Some(w - 8 * D),
                ..live
            },
            w
        ),
        None
    );
    assert_eq!(
        pick(
            &Facts {
                created_at: w - 60 * D,
                canceled_at: Some(w - D),
                ..facts()
            },
            w
        ),
        None
    );
}

#[test]
fn counts_the_verification_reminder_towards_the_gap() {
    let w = wed();
    let f = Facts {
        created_at: w - 24 * H - 10 * MIN,
        verified: false,
        sent: sent(&[
            (StepId::Welcome, w - 24 * H),
            (StepId::VerifyReminder, w - 5 * MIN),
        ]),
        ..facts()
    };
    assert_eq!(pick(&f, w), None);
}

#[test]
fn thanks_pro_once_and_never_an_account_without_it() {
    let w = wed();
    let pro = |plan: &str, sent_steps: &[(StepId, i64)]| Facts {
        created_at: w - 60 * D,
        plan: plan.to_owned(),
        plan_since: Some(w - D),
        sent: sent(sent_steps),
        ..facts()
    };
    assert_eq!(pick(&pro("pro", &[]), w), Some(StepId::StandardWelcome));
    assert_eq!(
        pick(&pro("pro", &[(StepId::StandardWelcome, w - H)]), w),
        None
    );
    assert_eq!(pick(&pro("none", &[]), w), None);
    assert_eq!(pick(&pro("enterprise", &[]), w), None);
}

#[test]
fn gives_a_teammate_one_welcome_and_nothing_else() {
    let w = wed();
    let f = Facts {
        owns_projects: false,
        member_of: Some(MemberOf {
            project_id: "proj_9".to_owned(),
            project_name: "Habitly".to_owned(),
            inviter: Some("Maya".to_owned()),
        }),
        project_id: None,
        ..facts()
    };
    assert_eq!(pick(&f, w), Some(StepId::TeammateWelcome));
    assert_eq!(
        pick(
            &Facts {
                created_at: w - 3 * D,
                sent: sent(&[(StepId::TeammateWelcome, w - 3 * D)]),
                ..f
            },
            w
        ),
        None
    );
}

#[test]
fn the_sender_is_no_reply_on_the_public_domain() {
    assert_eq!(
        journey_from(Some("https://up.mabza.dev")).as_deref(),
        Some("FullRevenue <no-reply@mabza.dev>")
    );
    assert_eq!(
        journey_from(Some("https://up.vocostar.com/")).as_deref(),
        Some("FullRevenue <no-reply@vocostar.com>")
    );
    assert_eq!(
        journey_from(Some("https://example.com")).as_deref(),
        Some("FullRevenue <no-reply@example.com>")
    );
    assert_eq!(journey_from(None), None);
}

#[test]
fn excluded_matches_domains_and_addresses() {
    let list = vec!["circo.so".to_owned(), "qa@example.com".to_owned()];
    assert!(excluded("kai@circo.so", &list));
    assert!(excluded("QA@example.com", &list));
    assert!(!excluded("dev@example.com", &list));
}

// ---- templates -------------------------------------------------------------------------------

const APP: &str = "https://up.example.dev";

fn ctx(step: StepId) -> JourneyCtx {
    JourneyCtx {
        step,
        app: APP.to_owned(),
        unsubscribe_url: format!("{APP}/auth/journeys/unsubscribe/x"),
        bills: Some((10.0, 120.0)),
        ..JourneyCtx::default()
    }
}

#[test]
fn templates_render_every_step_cleanly_with_tagged_links() {
    let link = Regex::new(r#"href="(https://up\.example\.dev/[^"]*)""#).expect("regex");
    for step in StepId::ALL {
        let m = journey_email(&ctx(step));
        for part in [&m.subject, &m.text, &m.html] {
            for bad in ["undefined", "NaN", "[object", "href=\"\""] {
                assert!(!part.contains(bad), "{step:?}: {bad}");
            }
        }
        assert!(m.html.len() < 102_000, "{step:?}");
        assert!(
            m.text
                .contains(&format!("Unsubscribe: {APP}/auth/journeys/unsubscribe/x")),
            "{step:?}"
        );
        assert!(m.html.contains("Questions?"), "{step:?}");
        for caps in link.captures_iter(&m.html) {
            let url = &caps[1];
            if url.starts_with(&format!("{APP}/auth/")) {
                continue;
            }
            assert!(
                url.contains(&format!("utm_content={}", step.as_str())),
                "{step:?}: {url}"
            );
        }
    }
}

#[test]
fn templates_never_mention_revenuecat_to_someone_not_switching_and_stay_ascii() {
    let base = |step: StepId, migrating: bool| JourneyCtx {
        first: Some("Sam".to_owned()),
        project_id: Some("p".to_owned()),
        project_name: Some("Notes".to_owned()),
        sdk: Some(SdkCtx {
            platform: "Flutter".to_owned(),
            version: "9.6.1".to_owned(),
        }),
        sale: Some(SaleCtx {
            product: "pro_annual".to_owned(),
            amount: Some("$39.99".to_owned()),
            country: Some("Germany".to_owned()),
            existing: false,
        }),
        test_purchase: true,
        migrating,
        ..ctx(step)
    };
    for step in StepId::ALL {
        if matches!(step, StepId::SideBySide | StepId::Cutover) {
            continue;
        }
        let m = journey_email(&base(step, false));
        let text = if step == StepId::Welcome {
            m.text.replace("Switching from RevenueCat? Start here", "")
        } else {
            m.text.clone()
        };
        assert!(
            !format!("{}\n{text}", m.subject).contains("RevenueCat"),
            "{step:?}"
        );
    }
    for step in StepId::ALL {
        for migrating in [false, true] {
            let m = journey_email(&base(step, migrating));
            assert!(
                format!("{}{}{}", m.subject, m.text, m.html).is_ascii(),
                "{step:?}"
            );
        }
    }
}

#[test]
fn templates_tell_a_new_apps_first_sale_from_an_existing_one() {
    let base = |existing: bool| JourneyCtx {
        first: Some("Lee".to_owned()),
        project_id: Some("p".to_owned()),
        project_name: Some("Pocket Yoga".to_owned()),
        sale: Some(SaleCtx {
            product: "yoga_annual".to_owned(),
            amount: Some("$59.99".to_owned()),
            country: Some("Canada".to_owned()),
            existing,
        }),
        ..ctx(StepId::FirstSale)
    };
    assert_eq!(
        journey_email(&base(false)).subject,
        "You made your first real sale"
    );
    let existing = journey_email(&base(true));
    assert_eq!(
        existing.subject,
        "FullRevenue recorded its first Pocket Yoga sale"
    );
    assert!(!existing.text.contains("first real sale"));
    assert!(!existing.text.contains("Congratulations"));
}

#[test]
fn templates_never_turn_a_name_someone_else_chose_into_a_link() {
    let m = journey_email(&JourneyCtx {
        first: Some("Jo".to_owned()),
        project_id: Some("p".to_owned()),
        project_name: Some("[Your session expired, sign in](https://evil.example)".to_owned()),
        inviter: Some("**Admin**".to_owned()),
        ..ctx(StepId::TeammateWelcome)
    });
    assert!(!m.html.contains("href=\"https://evil.example"));
    assert!(!m.text.contains("(https://evil.example)"));
    assert!(!m.html.contains(">Admin</strong> added"));
}

// ---- the tick pass ---------------------------------------------------------------------------

#[derive(Default)]
struct Outbox {
    sent: Mutex<Vec<OutgoingMail>>,
    fail: bool,
}

impl Mailer for Outbox {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        let fail = self.fail;
        if !fail {
            self.sent.lock().expect("lock").push(mail);
        }
        Box::pin(async move {
            if fail {
                Err("rate limited".to_owned())
            } else {
                Ok(true)
            }
        })
    }
}

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("date")
        .with_timezone(&Utc)
}

fn config() -> JourneyConfig {
    JourneyConfig {
        since: ts("2026-09-01T00:00:00Z"),
        exclude: vec!["circo.so".to_owned(), "qa@example.com".to_owned()],
        plans_json: None,
    }
}

/// 10:00 in New York on a Wednesday.
const NOW: &str = "2026-09-30T14:00:00Z";

const SEED: &str = "\
insert into users (id, email, name, created_at, time_zone) values
  ('usr_maya', 'maya@habitly.app', 'Maya Chen', '2026-09-30T14:00:00.000Z', 'America/New_York'),
  ('usr_kai', 'kai@circo.so', null, '2026-09-30T14:00:00.000Z', null),
  ('usr_lena', 'lena@health.eu', null, '2026-09-30T14:00:00.000Z', null);
update users set product_emails = 0 where id = 'usr_lena';
update users set email_verified_at = '2026-09-30T14:00:00.000Z' where id = 'usr_maya';
insert into projects (id, name, owner_user_id, created_at) values
  ('proj_maya', 'Habitly', 'usr_maya', '2026-09-30T14:00:00.000Z'),
  ('proj_kai', 'Circo', 'usr_kai', '2026-09-30T14:00:00.000Z'),
  ('proj_lena', 'Health', 'usr_lena', '2026-09-30T14:00:00.000Z');
";

async fn pass(state: &AppState, client: &fr_db::Client, now: &str) -> JourneyRun {
    let clock = || 0;
    run_journeys(state, client, &config(), ts(now), JOURNEY_LIMITS, &clock)
        .await
        .expect("pass")
}

#[tokio::test]
async fn the_tick_pass_sends_the_welcome_once_and_skips_excluded_addresses() {
    let database = TestDb::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client.batch_execute(SEED).await.expect("seed");
    let outbox = Arc::new(Outbox::default());
    let mailer: Arc<dyn Mailer> = outbox.clone();
    let state = AppState::with_clock(&url, ts(NOW))
        .with_edition(Edition::Cloud)
        .with_public_url(Some("https://up.mabza.dev".to_owned()))
        .with_mailer(mailer);

    // Not 5 minutes yet.
    assert_eq!(pass(&state, &client, NOW).await.sent, 0);
    assert_eq!(pass(&state, &client, "2026-09-30T14:06:00Z").await.sent, 1);
    assert_eq!(pass(&state, &client, "2026-09-30T14:06:00Z").await.sent, 0);
    let sent = outbox.sent.lock().expect("lock").clone();
    assert_eq!(sent.len(), 1);
    let mail = &sent[0];
    assert_eq!(mail.to, "maya@habitly.app");
    assert_eq!(
        mail.from.as_deref(),
        Some("FullRevenue <no-reply@mabza.dev>")
    );
    assert_eq!(mail.reply_to, None);
    assert!(mail.subject.contains("Welcome to FullRevenue"));
    assert!(mail.text.contains("Welcome to FullRevenue, Maya"));
    let unsubscribe = mail
        .headers
        .iter()
        .find(|(name, _)| name == "List-Unsubscribe")
        .map(|(_, value)| value.clone())
        .expect("List-Unsubscribe");
    assert!(unsubscribe.starts_with("<https://up.mabza.dev/auth/journeys/unsubscribe/"));
    assert!(
        mail.headers
            .iter()
            .any(|(name, value)| name == "List-Unsubscribe-Post"
                && value == "List-Unsubscribe=One-Click")
    );
    // The welcome's path link reuses the unsubscribe token.
    let token = unsubscribe
        .trim_start_matches("<https://up.mabza.dev/auth/journeys/unsubscribe/")
        .trim_end_matches('>');
    assert!(mail.html.contains(&format!(
        "https://up.mabza.dev/auth/journeys/path/{token}?path=revenuecat"
    )));

    // Lena turned product emails off: no welcome, but the verification reminder on day 1.
    assert_eq!(pass(&state, &client, "2026-10-01T14:06:00Z").await.sent, 1);
    let sent = outbox.sent.lock().expect("lock").clone();
    let reminders: Vec<&OutgoingMail> = sent
        .iter()
        .filter(|mail| mail.to == "lena@health.eu")
        .collect();
    assert_eq!(reminders.len(), 1);
    assert!(reminders[0].subject.contains("Confirm your email"));
    assert!(sent.iter().all(|mail| mail.to != "kai@circo.so"));
}

#[tokio::test]
async fn a_failed_send_gives_the_step_back() {
    let database = TestDb::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client.batch_execute(SEED).await.expect("seed");
    let failing: Arc<dyn Mailer> = Arc::new(Outbox {
        fail: true,
        ..Outbox::default()
    });
    let state = AppState::with_clock(&url, ts(NOW))
        .with_edition(Edition::Cloud)
        .with_public_url(Some("https://up.mabza.dev".to_owned()))
        .with_mailer(failing);
    let facts = load_facts(&client, &["usr_maya".to_owned()], ts(NOW), config().since)
        .await
        .expect("facts");
    assert_eq!(facts.len(), 1);
    assert!(facts[0].owns_projects);
    assert_eq!(facts[0].live_at, None);
    let sent = send_step(
        &state,
        &client,
        &config(),
        &facts[0],
        StepId::Welcome,
        ts(NOW),
        "https://up.mabza.dev",
    )
    .await
    .expect("send");
    assert!(!sent);
    let rows = client
        .query(
            "select step from journey_sends where user_id = $1",
            &[&"usr_maya"],
        )
        .await
        .expect("rows");
    assert!(rows.is_empty());
}

#[tokio::test]
async fn facts_tell_a_converted_trial_from_an_app_that_already_sold() {
    let database = TestDb::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client.batch_execute(SEED).await.expect("seed");
    client
        .batch_execute(
            "insert into sdk_versions (project_id, platform, sdk_version, first_seen_at, last_seen_at) values
               ('proj_maya', 'iOS', '5.91.0', '2026-09-26T14:00:00.000Z', '2026-09-30T14:00:00.000Z');
             insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
               ('cus_t', 'proj_maya', 't', '2026-09-27T14:00:00.000Z', '2026-09-30T14:00:00.000Z');
             insert into transactions (id, project_id, customer_id, store, store_transaction_id, product_identifier, kind, purchased_at, revenue_usd, price_amount, price_currency, country_code, is_sandbox, created_at) values
               ('t1', 'proj_maya', 'cus_t', 'app_store', 't1', 'yoga_annual', 'purchase', '2026-09-27T14:00:00.000Z', 0, 0, 'USD', 'US', 0, '2026-09-27T14:00:00.000Z'),
               ('t2', 'proj_maya', 'cus_t', 'app_store', 't2', 'yoga_annual', 'renewal', '2026-09-30T14:00:00.000Z', 59.99, 59.99, 'USD', 'DE', 0, '2026-09-30T14:00:00.000Z');",
        )
        .await
        .expect("seed sale");
    let facts = load_facts(&client, &["usr_maya".to_owned()], ts(NOW), config().since)
        .await
        .expect("facts");
    let sale = facts[0].first_sale.clone().expect("first sale");
    assert_eq!(sale.product, "yoga_annual");
    assert!(!sale.existing);
    assert_eq!(facts[0].live_at, Some(at("2026-09-30T14:00:00Z")));
    assert_eq!(
        facts[0].sdk.as_ref().map(|sdk| sdk.platform.as_str()),
        Some("iOS")
    );

    // A renewal from a subscriber FullRevenue never saw start: the app sold before.
    client
        .batch_execute("delete from transactions where id = 't1';")
        .await
        .expect("delete");
    let facts = load_facts(&client, &["usr_maya".to_owned()], ts(NOW), config().since)
        .await
        .expect("facts");
    assert!(facts[0].first_sale.as_ref().expect("sale").existing);
}
