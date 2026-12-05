//! Block G2 on SQLite: accounts, auth, settings and apps.
//!
//! Every statement this block ported is exercised against an in-memory SQLite database created from
//! the generated schema (`fr_db::migrations_sqlite`, Enterprise tables included). The dialect layer
//! rewrites `$n`, the casts, `= any(…)`, `ilike` and `unnest(…)`; the module code keeps its `$n`
//! placeholders, its timestamps are [`fr_db::Value::Timestamp`], its arrays are JSON text and its
//! booleans are 0/1. No statement in this block starts an interactive transaction: the account
//! delete, a sign-up, the recovery-code replacement and ending an identity session are one
//! [`fr_db::Executor::batch`] each, because D1 rejects `BEGIN`.
//!
//! What it proves, statement by statement:
//! - API keys: the list envelope and its array column, lookup, create (the SHA-256 is what is
//!   stored, never the plaintext), delete, `last_used_at` bookkeeping and the confirmed-email rule;
//! - apps: create with a sealed secret and its hints, the partial update (forward URL turned off,
//!   credentials merged, secrets re-sealed, recheck) and the delete;
//! - setup health: the apps, the webhooks, the 24-hour delivery window, the newest/last-attempted
//!   delivery, the notification health counters, the SDK versions and the 30-day customer counts;
//! - project settings: the read, the coalesced patch, `sandbox_testers` as a JSON array, the brand;
//! - collaborators and invites: roles, the admin count, the open-invite list, insert/update/revoke;
//! - audit log: the project range, the multi-project export range, the actor emails;
//! - blocked customers: the `ilike` search, the row lookup, the actor emails and the aliases that are
//!   real customers, the delete;
//! - verified pages: the insert and the update, the slug and domain conflicts, the domain check, the
//!   icon asset rule, published metrics as JSON;
//! - media and fonts: the rows, the count, the font delete;
//! - role mappings and the compliance review: the mapping upsert/list, membership sources, org
//!   members, SCIM activity, last SSO;
//! - the retention tick: `ee_job_runs` claimed once, the audit purge and its org audit row;
//! - OAuth: the client, registration and metadata update, the one-time code (single use, expiry),
//!   the membership check, the secret key an exchange creates, the token list and revocation;
//! - identity: provider rows with audiences as JSON, the identity list and its cursor, the link
//!   insert/advance, the session insert/rotation/replay/end, the subscriber tokens, the stale prune;
//! - account: link tokens (single use, expiry, retirement), sessions (order with a null
//!   `last_seen_at` last, delete one, delete the others), two-factor (pending secret, the step
//!   guard, recovery codes), the partial user patch, sign-up, invites (create, look up, accept),
//!   notification preferences and the unsubscribe links, journey feedback, the account list with
//!   owner/plan/member counts, Stripe accounts, and the account delete as one batch.
//!
//! Run it with `cargo test -p fr-api --test sqlite_auth_settings`.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use fr_db::Client;
use fr_db::Executor;

const NOW: &str = "2026-09-01T12:00:00Z";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    ts(NOW)
}

/// An empty in-memory database with the generated schema applied, Enterprise tables included (the
/// role mappings, membership sources and retention tick this block reads live there).
async fn database() -> Client {
    let client = fr_db::open_sqlite_memory().expect("open an in-memory database");
    fr_db::migrations_sqlite::apply(&client, true)
        .await
        .expect("apply the SQLite schema");
    client
}

async fn exec(client: &Client, sql: &str) {
    client.execute(sql, &[]).await.expect(sql);
}

/// Two accounts, one project each and the membership that makes the first its admin.
async fn seed_people(client: &Client) {
    exec(
        client,
        "insert into users (id, email, name, email_verified_at, created_at) values \
         ('usr_owner', 'owner@example.com', 'Ona Owner', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'), \
         ('usr_admin', 'admin@example.com', 'Ada Admin', null, '2026-01-02T00:00:00.000Z'), \
         ('usr_member', 'member@example.com', null, null, '2026-01-03T00:00:00.000Z'), \
         ('usr_other', 'other@example.com', 'Otto Other', null, '2026-01-04T00:00:00.000Z')",
    )
    .await;
    exec(
        client,
        "insert into projects (id, name, owner_user_id, created_at) values \
         ('proj_1', 'One', 'usr_owner', '2026-01-01T00:00:00.000Z'), \
         ('proj_2', 'Two', 'usr_other', '2026-01-05T00:00:00.000Z')",
    )
    .await;
    exec(
        client,
        "insert into memberships (user_id, project_id, role) values \
         ('usr_owner', 'proj_1', 'owner'), \
         ('usr_admin', 'proj_1', 'admin'), \
         ('usr_member', 'proj_1', 'viewer'), \
         ('usr_other', 'proj_2', 'owner')",
    )
    .await;
}

// ---- API keys, apps and setup health ---------------------------------------------------------

#[tokio::test]
async fn api_keys_apps_and_setup_health() {
    let client = database().await;
    seed_people(&client).await;
    exec(
        &client,
        "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secrets, \
         secret_hints, notification_forward_url, created_at) values \
         ('app_ios', 'proj_1', 'iOS', 'app_store', 'com.one.ios', 'pk_ios', '{\"key_id\":\"K1\"}', \
          null, '{}', 'https://hooks.example.com/store', '2026-02-01T00:00:00.000Z'), \
         ('app_stripe', 'proj_1', 'Stripe', 'stripe', null, 'pk_stripe', '{}', null, '{}', null, \
          '2026-02-02T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into api_keys (id, project_id, name, hash, prefix, permissions, created_at) values \
         ('key_old', 'proj_1', 'Old', 'hash_old', 'sk_old', '[\"*\"]', '2026-03-01T00:00:00.000Z'), \
         ('key_new', 'proj_1', 'New', 'hash_new', 'sk_new', '[\"project:read\"]', '2026-03-02T00:00:00.000Z'), \
         ('key_other', 'proj_2', 'Other', 'hash_other', 'sk_oth', '[\"*\"]', '2026-03-03T00:00:00.000Z')",
    )
    .await;

    // The list is the project's, oldest first, with `permissions` decoded from JSON text.
    let list = fr_db::api_keys::list(&client, "proj_1").await.unwrap();
    assert_eq!(
        list.iter().map(|key| key.id.as_str()).collect::<Vec<_>>(),
        ["key_old", "key_new"]
    );
    assert_eq!(list[1].permissions, ["project:read"]);
    assert_eq!(list[0].prefix, "sk_old");
    assert!(list[0].last_used_at.is_none());
    assert!(
        fr_db::api_keys::find(&client, "proj_2", "key_old")
            .await
            .unwrap()
            .is_none()
    );

    // Create stores the hash the caller computed, never the key.
    let plaintext = "sk_live_0123456789abcdef";
    let permissions = vec!["*".to_owned()];
    fr_db::api_keys::insert(
        &client,
        &fr_db::api_keys::NewApiKey {
            id: "key_created",
            project_id: "proj_1",
            name: "Created",
            hash: &fr_db::models::sha256_hex(plaintext),
            prefix: "sk_liv",
            permissions: &permissions,
        },
    )
    .await
    .unwrap();
    let found = fr_db::api_keys::find(&client, "proj_1", "key_created")
        .await
        .unwrap()
        .expect("the created key");
    assert_eq!(found.permissions, ["*"]);
    assert_eq!(found.prefix, "sk_liv");
    let stored: String = client
        .query_one("select hash from api_keys where id = $1", &[&"key_created"])
        .await
        .unwrap()
        .get("hash");
    assert_eq!(stored, fr_db::models::sha256_hex(plaintext));
    assert!(!stored.contains(plaintext));

    // `last_used_at` moves once a minute at most.
    fr_db::api_keys::touch_last_used(&client, "key_created", now())
        .await
        .unwrap();
    let touched = fr_db::api_keys::find(&client, "proj_1", "key_created")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(touched.last_used_at, Some(now()));
    fr_db::api_keys::touch_last_used(&client, "key_created", now() + Duration::seconds(30))
        .await
        .unwrap();
    let untouched = fr_db::api_keys::find(&client, "proj_1", "key_created")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untouched.last_used_at, Some(now()));
    fr_db::api_keys::touch_last_used(&client, "key_created", now() + Duration::minutes(2))
        .await
        .unwrap();
    let touched = fr_db::api_keys::find(&client, "proj_1", "key_created")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(touched.last_used_at, Some(now() + Duration::minutes(2)));

    assert_eq!(
        fr_db::api_keys::email_verified_at(&client, "usr_owner")
            .await
            .unwrap(),
        Some(ts("2026-01-01T00:00:00Z"))
    );
    assert_eq!(
        fr_db::api_keys::email_verified_at(&client, "usr_admin")
            .await
            .unwrap(),
        None
    );

    // The delete is scoped to the project: another project's id deletes nothing.
    assert!(
        !fr_db::api_keys::delete(&client, "proj_2", "key_created")
            .await
            .unwrap()
    );
    assert!(
        fr_db::api_keys::delete(&client, "proj_1", "key_created")
            .await
            .unwrap()
    );
    assert!(
        fr_db::api_keys::find(&client, "proj_1", "key_created")
            .await
            .unwrap()
            .is_none()
    );

    // ---- An app with a sealed secret, then a partial update ---------------------------------
    let credentials = json!({"key_id": "K2", "issuer_id": "ISS"});
    let hints = json!({"private_key": "…abcd"});
    fr_db::apps::insert(
        &client,
        &fr_db::apps::NewApp {
            id: "app_new",
            project_id: "proj_1",
            name: "New app",
            app_type: "app_store",
            bundle_id: Some("com.one.new"),
            public_key: "pk_new",
            credentials: &credentials,
            secrets: Some("sealed"),
            secret_hints: &hints,
            notification_forward_url: Some("https://hooks.example.com/new"),
            created_at: ts("2026-04-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    let apps = fr_db::setup::apps(&client, "proj_1").await.unwrap();
    let created = apps
        .iter()
        .find(|app| app.id == "app_new")
        .expect("the new app");
    assert_eq!(created.credentials, credentials);
    assert_eq!(created.secret_hints, hints);
    assert_eq!(created.app_type, "app_store");
    assert_eq!(
        fr_db::setup::notification_forward_url(&client, "proj_1", "app_new")
            .await
            .unwrap()
            .as_deref(),
        Some("https://hooks.example.com/new")
    );

    let merged = json!({"key_id": "K3"});
    let resealed = json!({"private_key": "…wxyz"});
    let updated = fr_db::apps::apply_update(
        &client,
        "proj_1",
        "app_new",
        &fr_db::apps::AppUpdate {
            name: Some("Renamed"),
            bundle_id: None,
            notification_forward_url: Some(None),
            credentials: &merged,
            secrets: Some("sealed-2"),
            secret_hints: Some(&resealed),
            recheck: true,
        },
    )
    .await
    .unwrap();
    assert!(updated);
    let row = client
        .query_one(
            "select name, bundle_id, notification_forward_url, credentials, secrets, secret_hints, \
             credentials_checked_at from apps where id = $1",
            &[&"app_new"],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("name"), "Renamed");
    assert_eq!(row.get::<_, String>("bundle_id"), "com.one.new");
    assert!(
        row.get::<_, Option<String>>("notification_forward_url")
            .is_none()
    );
    assert_eq!(row.get::<_, Value>("credentials"), merged);
    assert_eq!(
        row.get::<_, Option<String>>("secrets").as_deref(),
        Some("sealed-2")
    );
    assert_eq!(row.get::<_, Value>("secret_hints"), resealed);
    assert!(
        row.get::<_, Option<String>>("credentials_checked_at")
            .is_none()
    );

    // ---- Setup health: notifications, webhooks and deliveries --------------------------------
    exec(
        &client,
        "insert into store_notifications (id, project_id, app_id, store, type, error, forward_status, \
         created_at, rejected, body) values \
         ('ntf_ok', 'proj_1', 'app_ios', 'app_store', 'DID_RENEW', null, 200, \
          '2026-05-01T10:00:00.000Z', 0, '{}'), \
         ('ntf_bad', 'proj_1', 'app_ios', 'app_store', 'DID_FAIL', 'bad signature', null, \
          '2026-05-01T11:00:00.000Z', 0, '{}'), \
         ('ntf_rejected', 'proj_1', 'app_ios', 'app_store', null, null, null, \
          '2026-05-01T12:00:00.000Z', 1, '{}')",
    )
    .await;
    let latest = fr_db::setup::latest_notification(&client, "app_ios")
        .await
        .unwrap()
        .expect("the newest accepted notification");
    assert_eq!(latest.received_at, ts("2026-05-01T11:00:00Z"));
    assert_eq!(latest.notification_type.as_deref(), Some("DID_FAIL"));
    let failed = fr_db::setup::latest_failed_notification(&client, "app_ios")
        .await
        .unwrap()
        .expect("the newest failure");
    assert_eq!(failed.error.as_deref(), Some("bad signature"));
    assert_eq!(
        fr_db::setup::rejected_count_since(&client, "app_ios", ts("2026-05-01T00:00:00Z"))
            .await
            .unwrap(),
        1
    );
    let (rejected_at, _) = fr_db::setup::latest_rejected(&client, "app_ios")
        .await
        .unwrap()
        .expect("the rejected request");
    assert_eq!(rejected_at, ts("2026-05-01T12:00:00Z"));
    let forward = fr_db::setup::latest_forward(&client, "app_ios")
        .await
        .unwrap()
        .expect("the newest forward");
    assert_eq!(forward.status, Some(200));

    exec(
        &client,
        "insert into events (id, project_id, type, environment, app_id, payload, \
         event_timestamp_ms) values \
         ('evt_1', 'proj_1', 'INITIAL_PURCHASE', 'production', 'app_ios', '{}', 1), \
         ('evt_2', 'proj_1', 'RENEWAL', 'production', 'app_ios', '{}', 2)",
    )
    .await;
    exec(
        &client,
        "insert into webhooks (id, project_id, name, url, signing_secret, created_at) values \
         ('whk_1', 'proj_1', 'Hook', 'https://hooks.example.com/rd', 'secret', \
          '2026-05-01T00:00:00.000Z'), \
         ('whk_2', 'proj_1', 'Quiet', 'https://hooks.example.com/quiet', 'secret', \
          '2026-05-01T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into webhook_deliveries (id, webhook_id, event_id, status, attempts, \
         next_attempt_at, response_status, last_error, created_at) values \
         ('dlv_1', 'whk_1', 'evt_1', 'delivered', 1, '2026-05-02T10:00:00.000Z', 204, null, \
          '2026-05-02T09:59:00.000Z'), \
         ('dlv_2', 'whk_1', 'evt_2', 'failed', 3, '2026-05-03T10:00:00.000Z', 500, 'boom', \
          '2026-05-03T09:00:00.000Z')",
    )
    .await;
    let hooks = fr_db::setup::webhooks(&client, "proj_1").await.unwrap();
    assert_eq!(hooks.len(), 2);
    assert_eq!(hooks[1].name, "Quiet");
    let deliveries =
        fr_db::setup::deliveries_since(&client, &["whk_1".to_owned()], ts("2026-05-01T00:00:00Z"))
            .await
            .unwrap();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[1].attempts, 3);
    assert_eq!(deliveries[1].last_error.as_deref(), Some("boom"));
    let last = fr_db::setup::last_attempted_delivery(&client, "whk_1")
        .await
        .unwrap()
        .expect("the last attempted delivery");
    assert_eq!(last.status, "failed");
    assert_eq!(last.next_attempt_at, ts("2026-05-03T10:00:00Z"));
    assert!(
        fr_db::setup::deliveries_since(&client, &[], now())
            .await
            .unwrap()
            .is_empty()
    );

    exec(
        &client,
        "insert into sdk_versions (project_id, app_id, platform, platform_flavor, \
         platform_flavor_version, sdk_version, first_seen_at, last_seen_at) values \
         ('proj_1', 'app_ios', 'iOS', 'native', '17.0', '5.0.0', \
          '2026-08-01T00:00:00.000Z', '2026-08-20T00:00:00.000Z'), \
         ('proj_1', 'app_ios', 'iOS', 'native', '17.1', '5.1.0', \
          '2026-08-02T00:00:00.000Z', '2026-08-25T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, \
         last_seen_platform, last_seen_sdk_flavor, last_seen_sdk_version) values \
         ('cus_1', 'proj_1', 'u1', '2026-08-01T00:00:00.000Z', '2026-08-20T00:00:00.000Z', \
          'iOS', 'native', '5.0.0'), \
         ('cus_2', 'proj_1', 'u2', '2026-08-01T00:00:00.000Z', '2026-08-21T00:00:00.000Z', \
          'iOS', 'native', '5.0.0'), \
         ('cus_3', 'proj_1', 'u3', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', \
          'iOS', 'native', '4.0.0')",
    )
    .await;
    let versions = fr_db::setup::sdk_versions(&client, "proj_1").await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].sdk_version, "5.1.0");
    let counts = fr_db::setup::sdk_customer_counts(&client, "proj_1", ts("2026-08-01T00:00:00Z"))
        .await
        .unwrap();
    assert_eq!(counts.len(), 1);
    assert_eq!(counts[0].customers, 2);
    assert_eq!(counts[0].sdk_version.as_deref(), Some("5.0.0"));

    // Deleting the app takes its rows with it (the foreign keys cascade).
    assert!(
        fr_db::apps::delete(&client, "proj_1", "app_new")
            .await
            .unwrap()
    );
    assert!(
        !fr_db::apps::delete(&client, "proj_1", "app_new")
            .await
            .unwrap()
    );
    assert!(
        client
            .query_opt("select id from apps where id = $1", &[&"app_new"])
            .await
            .unwrap()
            .is_none()
    );
}

// ---- Project settings, collaborators, audits, blocked customers, verified pages, media --------

#[tokio::test]
async fn project_settings_collaborators_and_compliance_review() {
    let client = database().await;
    seed_people(&client).await;

    // ---- The project read and the coalesced patch -------------------------------------------
    let project = fr_db::settings::project(&client, "proj_1")
        .await
        .unwrap()
        .expect("the project");
    assert_eq!(project.name, "One");
    assert_eq!(project.transfer_behavior, "transfer");
    assert_eq!(project.sandbox_testing_access, "anybody");
    assert!(project.sandbox_testers.is_empty());
    assert!(project.brand.is_none());

    let testers = vec!["tester@example.com".to_owned()];
    let patched = fr_db::settings::update_project(
        &client,
        "proj_1",
        &fr_db::settings::ProjectUpdate {
            name: Some("One (renamed)"),
            transfer_behavior: Some("keep"),
            sandbox_transfer_behavior: Some(Some("transfer")),
            sandbox_testing_access: Some("testers"),
            sandbox_testers: Some(&testers),
        },
    )
    .await
    .unwrap()
    .expect("the updated project");
    assert_eq!(patched.name, "One (renamed)");
    assert_eq!(patched.transfer_behavior, "keep");
    assert_eq!(
        patched.sandbox_transfer_behavior.as_deref(),
        Some("transfer")
    );
    assert_eq!(patched.sandbox_testers, ["tester@example.com"]);
    // A patch that names no field leaves every column alone.
    let untouched = fr_db::settings::update_project(
        &client,
        "proj_1",
        &fr_db::settings::ProjectUpdate {
            name: None,
            transfer_behavior: None,
            sandbox_transfer_behavior: None,
            sandbox_testing_access: None,
            sandbox_testers: None,
        },
    )
    .await
    .unwrap()
    .expect("the project");
    assert_eq!(untouched.name, "One (renamed)");
    assert_eq!(untouched.sandbox_testers, ["tester@example.com"]);

    let brand = json!({"primary": "#C8A24A", "logo": null});
    fr_db::settings::set_project_brand(&client, "proj_1", &brand)
        .await
        .unwrap();
    assert_eq!(
        fr_db::settings::project_brand(&client, "proj_1")
            .await
            .unwrap(),
        Some(brand.clone())
    );

    // ---- Collaborators ----------------------------------------------------------------------
    let collaborators = fr_db::settings::collaborators(&client, "proj_1")
        .await
        .unwrap();
    assert_eq!(collaborators.len(), 3);
    let ada = collaborators
        .iter()
        .find(|row| row.user_id == "usr_admin")
        .expect("the admin");
    assert_eq!(ada.role, "admin");
    assert_eq!(ada.email, "admin@example.com");
    assert_eq!(
        fr_db::settings::membership_role(&client, "proj_1", "usr_member")
            .await
            .unwrap()
            .as_deref(),
        Some("viewer")
    );
    fr_db::settings::set_membership_role(&client, "proj_1", "usr_member", "admin")
        .await
        .unwrap();
    assert_eq!(
        fr_db::settings::admin_count(&client, "proj_1")
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        fr_db::settings::member_by_email(&client, "proj_1", "member@example.com")
            .await
            .unwrap()
            .as_deref(),
        Some("usr_member")
    );
    fr_db::settings::delete_membership(&client, "proj_1", "usr_member")
        .await
        .unwrap();
    assert!(
        fr_db::settings::membership_role(&client, "proj_1", "usr_member")
            .await
            .unwrap()
            .is_none()
    );

    // ---- Invites -----------------------------------------------------------------------------
    assert!(
        fr_db::settings::open_invites(&client, "proj_1")
            .await
            .unwrap()
            .is_empty()
    );
    let invite = fr_db::settings::insert_invite(
        &client,
        &fr_db::settings::NewInvite {
            id: "inv_1",
            project_id: "proj_1",
            email: "new@example.com",
            role: "viewer",
            token_hash: "hash_1",
            invited_by: Some("usr_owner"),
            expires_at: ts("2026-09-08T00:00:00Z"),
            last_sent_at: ts("2026-09-01T00:00:00Z"),
            created_at: ts("2026-09-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert_eq!(invite.token_hash, "hash_1");
    let open = fr_db::settings::open_invites(&client, "proj_1")
        .await
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].email, "new@example.com");
    let refreshed = fr_db::settings::update_invite(
        &client,
        "inv_1",
        Some("admin"),
        "hash_2",
        ts("2026-09-15T00:00:00Z"),
        ts("2026-09-02T00:00:00Z"),
        Some("usr_owner"),
    )
    .await
    .unwrap();
    assert_eq!(refreshed.role, "admin");
    assert_eq!(refreshed.token_hash, "hash_2");
    assert_eq!(
        fr_db::settings::invite(&client, "proj_1", "inv_1")
            .await
            .unwrap()
            .unwrap()
            .role,
        "admin"
    );
    fr_db::settings::revoke_invite(&client, "inv_1", now())
        .await
        .unwrap();
    assert!(
        fr_db::settings::open_invites(&client, "proj_1")
            .await
            .unwrap()
            .is_empty()
    );

    // ---- Audit log ranges and actor emails ---------------------------------------------------
    exec(
        &client,
        "insert into audit_logs (id, project_id, action_type, target_type, target_identifier, \
         actor_type, actor_identifier, additional_data, occurred_at) values \
         ('log_1', 'proj_1', 'app_created', 'app', 'app_ios', 'user', 'usr_owner', '{\"a\":1}', \
          '2026-06-01T00:00:00.000Z'), \
         ('log_2', 'proj_1', 'app_deleted', 'app', 'app_ios', 'user', 'usr_owner', '{}', \
          '2026-06-02T00:00:00.000Z'), \
         ('log_3', 'proj_2', 'app_created', 'app', 'app_two', 'key', 'key:abc', '{}', \
          '2026-06-03T00:00:00.000Z')",
    )
    .await;
    let rows = fr_db::settings::project_audit_rows(
        &client,
        "proj_1",
        Some(ts("2026-06-02T00:00:00Z")),
        None,
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "log_2");
    let exported = fr_db::settings::audits_for_projects(
        &client,
        &["proj_1".to_owned(), "proj_2".to_owned()],
        None,
        Some(ts("2026-06-03T00:00:00Z")),
    )
    .await
    .unwrap();
    assert_eq!(
        exported
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["log_1", "log_2"]
    );
    assert_eq!(exported[1].additional_data, json!({}));
    assert!(
        fr_db::settings::audits_for_projects(&client, &[], None, None)
            .await
            .unwrap()
            .is_empty()
    );
    let emails = fr_db::settings::emails_for(&client, &["usr_owner".to_owned()])
        .await
        .unwrap();
    assert_eq!(
        emails,
        [("usr_owner".to_owned(), "owner@example.com".to_owned())]
    );

    // ---- Blocked customers ------------------------------------------------------------------
    let blocked = fr_db::settings::insert_blocked(
        &client,
        "proj_1",
        "abusive-user",
        Some("chargebacks"),
        Some("key:abc"),
        ts("2026-07-01T00:00:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(blocked.note.as_deref(), Some("chargebacks"));
    fr_db::settings::insert_blocked(
        &client,
        "proj_1",
        "noisy-user",
        None,
        Some("usr_owner"),
        ts("2026-07-02T00:00:00Z"),
    )
    .await
    .unwrap();
    exec(
        &client,
        "insert into customers (id, project_id, original_app_user_id) values \
         ('cus_1', 'proj_1', 'aliased-user')",
    )
    .await;
    exec(
        &client,
        "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values \
         ('proj_1', 'noisy-user', 'cus_1', '2026-01-01T00:00:00.000Z')",
    )
    .await;
    let found = fr_db::settings::blocked_customers(&client, "proj_1", Some("noisy"))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].app_user_id, "noisy-user");
    let all = fr_db::settings::blocked_customers(&client, "proj_1", None)
        .await
        .unwrap();
    assert_eq!(
        all.iter()
            .map(|row| row.app_user_id.as_str())
            .collect::<Vec<_>>(),
        ["noisy-user", "abusive-user"]
    );
    assert_eq!(
        fr_db::settings::blocked_customer(&client, "proj_1", "abusive-user")
            .await
            .unwrap()
            .unwrap()
            .blocked_by
            .as_deref(),
        Some("key:abc")
    );
    let (actors, known) = fr_db::settings::blocked_extras(&client, "proj_1", &all)
        .await
        .unwrap();
    assert_eq!(
        actors,
        [("usr_owner".to_owned(), "owner@example.com".to_owned())]
    );
    assert_eq!(known, ["noisy-user"]);
    fr_db::settings::delete_blocked(&client, "proj_1", "abusive-user")
        .await
        .unwrap();
    assert!(
        fr_db::settings::blocked_customer(&client, "proj_1", "abusive-user")
            .await
            .unwrap()
            .is_none()
    );

    // ---- Verified pages and their domain ----------------------------------------------------
    let media = fr_db::settings::insert_media_asset(
        &client,
        &fr_db::settings::NewMediaAsset {
            id: "med_icon",
            project_id: "proj_1",
            kind: "image",
            object_name: "icon.png",
            original_name: "icon.png",
            content_type: "image/png",
            size: 12,
            width: Some(64),
            height: Some(64),
            meta: &json!({}),
            data_base64: "iVBORw0KGgo=",
            created_at: now(),
        },
    )
    .await
    .unwrap();
    assert_eq!(media.size, 12);
    assert!(
        fr_db::settings::verified_icon_exists(&client, "proj_1", "med_icon")
            .await
            .unwrap()
    );
    assert!(
        !fr_db::settings::verified_icon_exists(&client, "proj_1", "med_missing")
            .await
            .unwrap()
    );
    let page = fr_db::settings::upsert_verified(
        &client,
        "proj_1",
        &fr_db::settings::VerifiedValues {
            slug: "one",
            display_name: "One Metrics",
            chart_type: "number_sparkline",
            metrics: &json!(["mrr"]),
            show_icon: true,
            icon_asset_id: Some("med_icon"),
            show_store_links: true,
            app_store_url: Some("https://apps.apple.com/app/id1"),
            play_store_url: None,
            status: "published",
            published_at: Some(now()),
            updated_at: now(),
        },
        false,
    )
    .await
    .unwrap();
    assert_eq!(page.slug, "one");
    assert_eq!(page.metrics, json!(["mrr"]));
    assert!(page.show_icon);
    assert_eq!(page.published_at, Some(now()));
    // A second save of the same project updates the row rather than inserting a second page.
    let republished = fr_db::settings::upsert_verified(
        &client,
        "proj_1",
        &fr_db::settings::VerifiedValues {
            slug: "one",
            display_name: "One",
            chart_type: "line",
            metrics: &json!(["mrr", "revenue"]),
            show_icon: false,
            icon_asset_id: None,
            show_store_links: false,
            app_store_url: None,
            play_store_url: None,
            status: "published",
            published_at: Some(now()),
            updated_at: ts("2026-09-02T00:00:00Z"),
        },
        true,
    )
    .await
    .unwrap();
    assert_eq!(republished.display_name, "One");
    assert_eq!(republished.chart_type, "line");
    assert_eq!(republished.updated_at, ts("2026-09-02T00:00:00Z"));
    assert!(
        fr_db::settings::verified_page(&client, "proj_1")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        fr_db::settings::verified_slug_taken(&client, "one", "proj_2")
            .await
            .unwrap()
    );
    assert!(
        !fr_db::settings::verified_slug_taken(&client, "one", "proj_1")
            .await
            .unwrap()
    );

    let domain = fr_db::settings::set_verified_domain(
        &client,
        "proj_1",
        &fr_db::settings::DomainUpdate {
            domain: Some("metrics.example.com"),
            token: Some("token-1"),
            status: "pending",
            now: now(),
        },
    )
    .await
    .unwrap();
    assert_eq!(domain.custom_domain.as_deref(), Some("metrics.example.com"));
    assert_eq!(domain.domain_status, "pending");
    let verified = fr_db::settings::finish_verified_domain(
        &client,
        "proj_1",
        &fr_db::settings::DomainCheck {
            ok: true,
            error: None,
            now: now(),
        },
    )
    .await
    .unwrap();
    assert_eq!(verified.domain_status, "verified");
    assert_eq!(verified.domain_verified_at, Some(now()));
    assert!(
        fr_db::settings::verified_domain_taken(&client, "metrics.example.com", "proj_2")
            .await
            .unwrap()
    );
    assert!(
        !fr_db::settings::verified_domain_taken(&client, "metrics.example.com", "proj_1")
            .await
            .unwrap()
    );
    assert!(
        !fr_db::settings::web_domain_owns(&client, "metrics.example.com")
            .await
            .unwrap()
    );
    exec(
        &client,
        "insert into web_domains (project_id, slug, custom_domain, verification_token, status) \
         values ('proj_2', 'two', 'shop.example.com', 'tok', 'verified')",
    )
    .await;
    assert!(
        fr_db::settings::web_domain_owns(&client, "shop.example.com")
            .await
            .unwrap()
    );
    let failed = fr_db::settings::finish_verified_domain(
        &client,
        "proj_1",
        &fr_db::settings::DomainCheck {
            ok: false,
            error: Some("the CNAME does not point here"),
            now: ts("2026-09-03T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert_eq!(failed.domain_status, "failed");
    assert!(failed.domain_verified_at.is_none());
    assert_eq!(
        failed.domain_error.as_deref(),
        Some("the CNAME does not point here")
    );

    // ---- Fonts ------------------------------------------------------------------------------
    fr_db::settings::insert_media_asset(
        &client,
        &fr_db::settings::NewMediaAsset {
            id: "med_font",
            project_id: "proj_1",
            kind: "font",
            object_name: "brand.ttf",
            original_name: "Brand.ttf",
            content_type: "font/ttf",
            size: 4096,
            width: None,
            height: None,
            meta: &json!({"family": "Brand", "weight": 400, "style": "normal"}),
            data_base64: "AAAB",
            created_at: now(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        fr_db::settings::media_asset_count(&client, "proj_1")
            .await
            .unwrap(),
        2
    );
    let fonts = fr_db::settings::media_assets(&client, "proj_1", "font")
        .await
        .unwrap();
    assert_eq!(fonts.len(), 1);
    assert_eq!(fonts[0].meta["family"], "Brand");
    assert_eq!(
        fr_db::settings::delete_font(&client, "proj_1", "med_font")
            .await
            .unwrap()
            .as_deref(),
        Some("med_font")
    );
    assert!(
        fr_db::settings::delete_font(&client, "proj_1", "med_font")
            .await
            .unwrap()
            .is_none()
    );

    // ---- Role mappings and the compliance access review -------------------------------------
    exec(
        &client,
        "insert into ee_organizations (id, name, audit_retention_days) values \
         ('org_1', 'Org One', 90)",
    )
    .await;
    exec(
        &client,
        "insert into ee_org_projects (project_id, org_id) values ('proj_1', 'org_1')",
    )
    .await;
    exec(
        &client,
        "insert into ee_org_members (org_id, user_id, role, source, active, last_sso_at) values \
         ('org_1', 'usr_owner', 'member', 'manual', 1, null), \
         ('org_1', 'usr_admin', 'member', 'scim', 0, '2026-08-01T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into ee_membership_sources (project_id, user_id, source, role) values \
         ('proj_1', 'usr_admin', 'group:eng', 'admin')",
    )
    .await;
    exec(
        &client,
        "insert into ee_scim_users (id, org_id, user_id, user_name, user_name_key, active) values \
         ('scu_1', 'org_1', 'usr_admin', 'admin@example.com', 'admin@example.com', 0)",
    )
    .await;
    exec(
        &client,
        "insert into sessions (id, user_id, expires_at, created_at, method) values \
         ('ses_sso', 'usr_admin', '2026-12-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', 'sso')",
    )
    .await;
    exec(
        &client,
        "insert into ee_sso_sessions (session_id, org_id, user_id, created_at) values \
         ('ses_sso', 'org_1', 'usr_admin', '2026-08-01T00:00:00.000Z')",
    )
    .await;

    let mapping = fr_db::ee::upsert_role_mapping(
        &client,
        &fr_db::ee::RoleMappingWrite {
            id: "map_1",
            org_id: "org_1",
            group_name: "Engineering",
            group_key: "eng",
            project_id: "proj_1",
            role: "admin",
            created_at: ts("2026-08-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert!(!mapping.1);
    assert_eq!(mapping.0.project_name, "One (renamed)");
    let mappings = fr_db::ee::role_mappings(&client, "org_1").await.unwrap();
    assert_eq!(mappings.len(), 1);
    assert_eq!(mappings[0].group_key, "eng");
    let updated = fr_db::ee::upsert_role_mapping(
        &client,
        &fr_db::ee::RoleMappingWrite {
            id: "map_ignored",
            org_id: "org_1",
            group_name: "Engineering",
            group_key: "eng",
            project_id: "proj_1",
            role: "viewer",
            created_at: ts("2026-08-02T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert!(updated.1);
    assert_eq!(updated.0.id, "map_1");
    assert_eq!(updated.0.role, "viewer");

    let members = fr_db::settings::org_members(&client, "org_1")
        .await
        .unwrap();
    assert_eq!(members.len(), 2);
    let admin = members
        .iter()
        .find(|row| row.user_id == "usr_admin")
        .expect("the SCIM member");
    assert!(!admin.active);
    assert!(!admin.has_password);
    assert_eq!(admin.last_sso_at, Some(ts("2026-08-01T00:00:00Z")));
    let people = fr_db::settings::memberships_for_projects(&client, &["proj_1".to_owned()])
        .await
        .unwrap();
    assert_eq!(people.len(), 2);
    assert_eq!(people[0].project_name, "One (renamed)");
    let sources = fr_db::settings::membership_sources(&client, &["proj_1".to_owned()])
        .await
        .unwrap();
    assert_eq!(
        sources,
        [(
            "proj_1".to_owned(),
            "usr_admin".to_owned(),
            "group:eng".to_owned()
        )]
    );
    let scim = fr_db::settings::scim_user_activity(&client, "org_1")
        .await
        .unwrap();
    assert_eq!(scim, [("usr_admin".to_owned(), false)]);
    let sso = fr_db::settings::last_sso_by_user(&client, "org_1")
        .await
        .unwrap();
    assert_eq!(sso, [("usr_admin".to_owned(), ts("2026-08-01T00:00:00Z"))]);

    // ---- The retention tick and the purge ----------------------------------------------------
    assert!(
        fr_db::settings::due(&client, "audit_purge", now(), 60 * 60 * 1000)
            .await
            .unwrap()
    );
    assert!(
        !fr_db::settings::due(&client, "audit_purge", now(), 60 * 60 * 1000)
            .await
            .unwrap()
    );
    assert!(
        fr_db::settings::due(
            &client,
            "audit_purge",
            now() + Duration::hours(2),
            60 * 60 * 1000
        )
        .await
        .unwrap()
    );

    exec(
        &client,
        "insert into audit_logs (id, project_id, action_type, target_type, target_identifier, \
         actor_type, actor_identifier, additional_data, occurred_at) values \
         ('log_old', 'proj_1', 'app_created', 'app', 'old', 'user', 'usr_owner', '{}', \
          '2025-01-01T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into ee_org_audit_logs (id, org_id, action, actor_type, target_type, data, \
         occurred_at) values \
         ('oal_old', 'org_1', 'role_mapping_created', 'user', 'role_mapping', '{}', \
          '2025-01-01T00:00:00.000Z')",
    )
    .await;
    let (purged, more) = fr_db::settings::purge_audit_logs(&client, now(), 100, None)
        .await
        .unwrap();
    assert_eq!(purged, 4);
    assert!(!more);
    assert!(
        client
            .query_opt("select id from audit_logs where id = $1", &[&"log_old"])
            .await
            .unwrap()
            .is_none()
    );
    let report = client
        .query_one(
            "select data from ee_org_audit_logs where action = $1",
            &[&"audit_logs_purged"],
        )
        .await
        .unwrap()
        .get::<_, Value>("data");
    assert_eq!(report["rows"], 4);
    assert_eq!(report["retention_days"], 90);
    // A project outside every organization keeps its audit rows untouched by a second tick.
    let (again, _) = fr_db::settings::purge_audit_logs(&client, now(), 100, None)
        .await
        .unwrap();
    assert_eq!(again, 0);
    assert_eq!(
        fr_db::settings::purge_audit_logs(&client, now(), 100, Some(&[]))
            .await
            .unwrap(),
        (0, false)
    );
}

// ---- OAuth: clients, codes, tokens ------------------------------------------------------------

#[tokio::test]
async fn oauth_clients_codes_and_tokens() {
    let client = database().await;
    seed_people(&client).await;

    assert!(
        fr_db::oauth::client(&client, "oac_1")
            .await
            .unwrap()
            .is_none()
    );
    let uris = vec!["https://client.example.com/callback".to_owned()];
    fr_db::oauth::insert_client(&client, "oac_1", "MCP client", &uris, now())
        .await
        .unwrap();
    let registered = fr_db::oauth::client(&client, "oac_1")
        .await
        .unwrap()
        .expect("the registered client");
    assert_eq!(registered.name, "MCP client");
    assert_eq!(registered.redirect_uris, uris);
    assert_eq!(registered.created_at, now());

    let updated_uris = vec!["https://client.example.com/other".to_owned()];
    fr_db::oauth::update_client(
        &client,
        "oac_1",
        "Renamed client",
        &updated_uris,
        ts("2026-09-02T00:00:00Z"),
    )
    .await
    .unwrap();
    let renamed = fr_db::oauth::client(&client, "oac_1")
        .await
        .unwrap()
        .expect("the client");
    assert_eq!(renamed.name, "Renamed client");
    assert_eq!(renamed.redirect_uris, updated_uris);
    assert_eq!(renamed.created_at, ts("2026-09-02T00:00:00Z"));

    // ---- The one-time authorization code ----------------------------------------------------
    let permissions = vec!["project:read".to_owned()];
    fr_db::oauth::insert_code(
        &client,
        &fr_db::oauth::NewOAuthCode {
            hash: "code_hash",
            client_id: "oac_1",
            user_id: "usr_owner",
            project_id: "proj_1",
            redirect_uri: "https://client.example.com/other",
            code_challenge: "challenge",
            scope: "project:read",
            permissions: &permissions,
            resource: Some("https://mcp.example.com"),
            expires_at: ts("2026-09-01T12:10:00Z"),
        },
    )
    .await
    .unwrap();
    // An expired code is refused and stays gone.
    fr_db::oauth::insert_code(
        &client,
        &fr_db::oauth::NewOAuthCode {
            hash: "code_expired",
            client_id: "oac_1",
            user_id: "usr_owner",
            project_id: "proj_1",
            redirect_uri: "https://client.example.com/other",
            code_challenge: "challenge",
            scope: "project:read",
            permissions: &permissions,
            resource: None,
            expires_at: ts("2026-08-31T12:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert!(
        fr_db::oauth::consume_code(&client, "code_expired", now())
            .await
            .unwrap()
            .is_none()
    );
    let code = fr_db::oauth::consume_code(&client, "code_hash", now())
        .await
        .unwrap()
        .expect("the code");
    assert_eq!(code.permissions, ["project:read"]);
    assert_eq!(code.resource.as_deref(), Some("https://mcp.example.com"));
    assert_eq!(code.redirect_uri, "https://client.example.com/other");
    assert_eq!(code.expires_at, ts("2026-09-01T12:10:00Z"));
    // Single use: the row the exchange read is gone.
    assert!(
        fr_db::oauth::consume_code(&client, "code_hash", now())
            .await
            .unwrap()
            .is_none()
    );

    assert_eq!(
        fr_db::oauth::membership(&client, "usr_owner", "proj_1")
            .await
            .unwrap()
            .as_deref(),
        Some("owner")
    );
    assert!(
        fr_db::oauth::membership(&client, "usr_owner", "proj_2")
            .await
            .unwrap()
            .is_none()
    );

    // ---- The access token is an ordinary secret key ------------------------------------------
    let token = "sk_oauth_0123456789";
    fr_db::oauth::insert_secret_key(
        &client,
        "key_oauth",
        "proj_1",
        "MCP client",
        &fr_db::models::sha256_hex(token),
        "sk_oau",
        &permissions,
        "usr_owner",
        "oac_1",
    )
    .await
    .unwrap();
    let stored: String = client
        .query_one("select hash from api_keys where id = $1", &[&"key_oauth"])
        .await
        .unwrap()
        .get("hash");
    assert_eq!(stored, fr_db::models::sha256_hex(token));

    let tokens = fr_db::account::oauth_tokens_for_user(&client, "usr_owner")
        .await
        .unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].client_name.as_deref(), Some("Renamed client"));
    assert_eq!(tokens[0].project_name, "One");
    assert_eq!(tokens[0].permissions, ["project:read"]);
    assert_eq!(tokens[0].redirect_uris, Some(updated_uris.clone()));

    fr_db::account::audit_api_key_deleted(
        &client,
        "log_revoked",
        "proj_1",
        "key_oauth",
        "MCP client",
        "usr_owner",
        now(),
    )
    .await
    .unwrap();
    let deleted = fr_db::account::delete_oauth_token(&client, "usr_owner", "key_oauth")
        .await
        .unwrap()
        .expect("the revoked key");
    assert_eq!(deleted.1, "proj_1");
    assert!(
        fr_db::account::oauth_tokens_for_user(&client, "usr_owner")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        fr_db::account::delete_oauth_token(&client, "usr_owner", "key_oauth")
            .await
            .unwrap()
            .is_none()
    );
    let audit = client
        .query_one(
            "select action_type, additional_data from audit_logs where id = $1",
            &[&"log_revoked"],
        )
        .await
        .unwrap();
    assert_eq!(audit.get::<_, String>("action_type"), "api_key_deleted");
    assert_eq!(
        audit.get::<_, Value>("additional_data")["name"],
        "MCP client"
    );
}

// ---- Identity: providers, links, sessions -----------------------------------------------------

#[tokio::test]
async fn identity_providers_links_and_sessions() {
    let client = database().await;
    seed_people(&client).await;
    exec(
        &client,
        "insert into apps (id, project_id, name, type, public_key, created_at) values \
         ('app_auth', 'proj_1', 'Auth', 'app_store', 'pk_auth', '2026-02-01T00:00:00.000Z')",
    )
    .await;

    // ---- Providers, with `audiences` stored as a JSON array ----------------------------------
    assert!(
        fr_db::project_auth::providers(&client, "proj_1")
            .await
            .unwrap()
            .is_empty()
    );
    let audiences = vec!["aud-one".to_owned(), "aud-two".to_owned()];
    let provider = fr_db::project_auth::insert_provider(
        &client,
        &fr_db::project_auth::NewProvider {
            id: "idp_oidc",
            project_id: "proj_1",
            kind: "oidc",
            name: "OIDC",
            issuer: "https://issuer.example.com",
            audiences: &audiences,
            jwks_url: Some("https://issuer.example.com/jwks"),
            firebase_project_id: None,
            app_user_id_claim: "sub",
            app_user_id_prefix: "oidc_",
            enabled: true,
            created_at: ts("2026-03-01T00:00:00Z"),
            updated_at: ts("2026-03-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert_eq!(provider.audiences, audiences);
    assert!(provider.enabled);
    assert_eq!(
        fr_db::project_auth::provider_count(&client, "proj_1")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        fr_db::project_auth::provider(&client, "proj_1", "idp_oidc")
            .await
            .unwrap()
            .unwrap()
            .app_user_id_prefix,
        "oidc_"
    );
    let changed_audiences = vec!["aud-three".to_owned()];
    let updated = fr_db::project_auth::update_provider(
        &client,
        "idp_oidc",
        &fr_db::project_auth::ProviderUpdate {
            name: Some("OIDC (renamed)"),
            issuer: None,
            audiences: Some(&changed_audiences),
            jwks_url: Some(None),
            firebase_project_id: None,
            app_user_id_claim: None,
            app_user_id_prefix: None,
            enabled: Some(false),
            updated_at: ts("2026-03-02T00:00:00Z"),
        },
    )
    .await
    .unwrap()
    .expect("the updated provider");
    assert_eq!(updated.name, "OIDC (renamed)");
    assert_eq!(updated.audiences, ["aud-three"]);
    assert!(updated.jwks_url.is_none());
    assert!(!updated.enabled);
    assert_eq!(updated.updated_at, ts("2026-03-02T00:00:00Z"));
    assert!(
        !fr_db::identity::provider_enabled(&client, "idp_oidc")
            .await
            .unwrap()
            .unwrap()
    );

    // ---- Links --------------------------------------------------------------------------------
    fr_db::project_auth::insert_link(
        &client,
        "proj_1",
        "idp_oidc",
        "subject-1",
        "app-user-1",
        ts("2026-08-01T00:00:00Z"),
    )
    .await
    .unwrap();
    // A concurrent sign-in that inserts the same identity is a no-op.
    fr_db::project_auth::insert_link(
        &client,
        "proj_1",
        "idp_oidc",
        "subject-1",
        "app-user-1",
        ts("2026-08-01T00:00:00Z"),
    )
    .await
    .unwrap();
    let link = fr_db::project_auth::link_for_subject(&client, "idp_oidc", "subject-1")
        .await
        .unwrap()
        .expect("the link");
    assert_eq!(link.app_user_id, "app-user-1");
    assert_eq!(link.logins, 1);
    fr_db::project_auth::insert_link(
        &client,
        "proj_1",
        "idp_oidc",
        "subject-2",
        "app-user-2",
        ts("2026-08-02T00:00:00Z"),
    )
    .await
    .unwrap();
    fr_db::project_auth::touch_link_login(&client, "idp_oidc", "subject-1", now())
        .await
        .unwrap();
    let touched = fr_db::project_auth::identity(&client, "proj_1", "idp_oidc", "subject-1")
        .await
        .unwrap()
        .expect("the identity");
    assert_eq!(touched.logins, 2);
    assert_eq!(touched.last_login_at, now());

    let all = fr_db::project_auth::identities(
        &client,
        "proj_1",
        fr_db::project_auth::IdentityFilter {
            provider_id: Some("idp_oidc"),
            ..Default::default()
        },
        None,
        10,
    )
    .await
    .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].subject, "subject-1");
    let first_page =
        fr_db::project_auth::identities(&client, "proj_1", Default::default(), None, 1)
            .await
            .unwrap();
    // The module asks for one row more than the page so the handler can tell there is a next
    // page; the test sees that extra row.
    assert_eq!(first_page.len(), 2);
    let cursor = fr_db::project_auth::identity_cursor(&client, "proj_1", "idp_oidc", "subject-1")
        .await
        .unwrap()
        .expect("the cursor");
    let second_page =
        fr_db::project_auth::identities(&client, "proj_1", Default::default(), Some(&cursor), 1)
            .await
            .unwrap();
    assert_eq!(second_page.len(), 1);
    assert_eq!(second_page[0].subject, "subject-2");

    // ---- Sessions and subscriber tokens ------------------------------------------------------
    fr_db::identity::insert_session(
        &client,
        &fr_db::identity::NewSession {
            id: "ses_id_1",
            project_id: "proj_1",
            app_id: "app_auth",
            app_user_id: "app-user-1",
            provider_id: Some("idp_oidc"),
            subject: Some("subject-1"),
            method: "oidc",
            refresh_hash: "refresh_1",
            expires_at: ts("2026-09-08T00:00:00Z"),
            last_used_at: ts("2026-09-01T00:00:00Z"),
            created_at: ts("2026-09-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    let session = fr_db::identity::session_by_refresh(&client, "refresh_1")
        .await
        .unwrap()
        .expect("the session");
    assert_eq!(session.app_user_id, "app-user-1");
    assert_eq!(session.method, "oidc");
    assert_eq!(session.provider_id.as_deref(), Some("idp_oidc"));

    assert!(
        fr_db::identity::rotate_refresh(
            &client,
            "ses_id_1",
            "refresh_1",
            "refresh_2",
            ts("2026-09-09T00:00:00Z"),
            now(),
        )
        .await
        .unwrap()
    );
    // The old hash no longer rotates: a replay loses.
    assert!(
        !fr_db::identity::rotate_refresh(
            &client,
            "ses_id_1",
            "refresh_1",
            "refresh_3",
            ts("2026-09-10T00:00:00Z"),
            now(),
        )
        .await
        .unwrap()
    );
    let rotated = fr_db::identity::session_by_refresh(&client, "refresh_2")
        .await
        .unwrap()
        .expect("the rotated session");
    assert_eq!(rotated.previous_refresh_hash.as_deref(), Some("refresh_1"));
    assert_eq!(rotated.expires_at, ts("2026-09-09T00:00:00Z"));
    assert_eq!(rotated.last_used_at, Some(now()));
    assert!(
        fr_db::identity::session_by_previous_refresh(&client, "refresh_1")
            .await
            .unwrap()
            .is_some()
    );

    fr_db::identity::insert_subscriber_token(
        &client,
        &fr_db::identity::NewSubscriberToken {
            hash: &fr_db::models::sha256_hex("frat_1"),
            project_id: "proj_1",
            app_id: "app_auth",
            app_user_id: "app-user-1",
            session_id: "ses_id_1",
            expires_at: ts("2026-09-01T13:00:00Z"),
            created_at: ts("2026-09-01T12:00:00Z"),
        },
    )
    .await
    .unwrap();
    assert!(
        !fr_db::identity::delete_subscriber_token(&client, "unknown", "app_auth")
            .await
            .unwrap()
    );
    // Ending the session is one batch: the session is revoked and its access tokens go.
    fr_db::identity::end_session(&client, "ses_id_1", now())
        .await
        .unwrap();
    let ended = fr_db::identity::session_by_refresh(&client, "refresh_2")
        .await
        .unwrap()
        .expect("the ended session");
    assert_eq!(ended.revoked_at, Some(now()));
    assert!(
        client
            .query_opt(
                "select hash from subscriber_tokens where session_id = $1",
                &[&"ses_id_1"],
            )
            .await
            .unwrap()
            .is_none()
    );

    // Stale sessions go with their tokens; a live one stays.
    fr_db::identity::insert_session(
        &client,
        &fr_db::identity::NewSession {
            id: "ses_stale",
            project_id: "proj_1",
            app_id: "app_auth",
            app_user_id: "app-user-2",
            provider_id: None,
            subject: None,
            method: "anonymous",
            refresh_hash: "refresh_stale",
            expires_at: ts("2026-08-01T00:00:00Z"),
            last_used_at: ts("2026-07-01T00:00:00Z"),
            created_at: ts("2026-07-01T00:00:00Z"),
        },
    )
    .await
    .unwrap();
    fr_db::identity::delete_stale_sessions(&client, "proj_1", ts("2026-08-02T00:00:00Z"))
        .await
        .unwrap();
    assert!(
        fr_db::identity::session_by_refresh(&client, "refresh_stale")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fr_db::identity::session_by_refresh(&client, "refresh_2")
            .await
            .unwrap()
            .is_some()
    );

    // Revoking a provider's sessions, and a subject list of them, are plain deletes.
    assert_eq!(
        fr_db::project_auth::revoke_sessions_for_provider(&client, "proj_1", "idp_oidc")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        fr_db::project_auth::revoke_sessions_for_subjects(
            &client,
            "proj_1",
            "idp_oidc",
            &["subject-1".to_owned()],
        )
        .await
        .unwrap(),
        0
    );
    // `auth_settings` is `{}` until a project sets one.
    assert_eq!(
        fr_db::identity::auth_settings(&client, "proj_1")
            .await
            .unwrap(),
        json!({})
    );
    let settings = fr_db::project_auth::auth_settings(&client, "proj_1")
        .await
        .unwrap()
        .expect("the project's auth settings");
    assert!(!settings.enabled);
    assert!(!settings.allow_anonymous);
}

// ---- Account: tokens, sessions, two-factor, sign-up, invites, preferences ---------------------

#[tokio::test]
async fn account_tokens_sessions_two_factor_signup_and_invites() {
    let client = database().await;
    seed_people(&client).await;

    // ---- Link tokens --------------------------------------------------------------------------
    fr_db::account::insert_token(
        &client,
        "tok_change",
        "email_change",
        "usr_owner",
        "owner@example.com",
        Some("new@example.com"),
        ts("2026-09-08T00:00:00Z"),
        now(),
    )
    .await
    .unwrap();
    let pending =
        fr_db::auth::pending_email_change(&client, "usr_owner", "owner@example.com", now())
            .await
            .unwrap()
            .expect("the pending change");
    assert_eq!(pending.0, "new@example.com");
    assert_eq!(pending.1, ts("2026-09-08T00:00:00Z"));
    let checked = fr_db::account::check_token(&client, "email_change", "tok_change", now())
        .await
        .unwrap()
        .expect("the token");
    assert_eq!(checked.row.user_id, "usr_owner");
    assert_eq!(checked.user.email, "owner@example.com");
    let consumed = fr_db::account::consume_token(&client, "email_change", "tok_change", now())
        .await
        .unwrap()
        .expect("the consumed token");
    assert_eq!(consumed.row.hash, "tok_change");
    assert!(matches!(
        fr_db::account::consume_token(&client, "email_change", "tok_change", now())
            .await
            .unwrap(),
        Err(fr_db::account::TokenProblem::Used)
    ));
    // An expired link is expired, and another kind is invalid.
    fr_db::account::insert_token(
        &client,
        "tok_expired",
        "email_change",
        "usr_owner",
        "owner@example.com",
        Some("late@example.com"),
        ts("2026-08-01T00:00:00Z"),
        now(),
    )
    .await
    .unwrap();
    assert!(matches!(
        fr_db::account::check_token(&client, "email_change", "tok_expired", now())
            .await
            .unwrap(),
        Err(fr_db::account::TokenProblem::Expired)
    ));
    assert!(matches!(
        fr_db::account::check_token(&client, "two_factor", "tok_expired", now())
            .await
            .unwrap(),
        Err(fr_db::account::TokenProblem::Invalid)
    ));
    fr_db::auth::insert_auth_token(
        &client,
        "tok_reset",
        "password_reset",
        "usr_owner",
        "owner@example.com",
        now(),
        ts("2026-09-08T00:00:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(
        fr_db::account::retire_tokens(&client, "email_change", "usr_owner", now())
            .await
            .unwrap(),
        1
    );
    assert!(matches!(
        fr_db::account::check_token(&client, "email_change", "tok_expired", now())
            .await
            .unwrap(),
        Err(fr_db::account::TokenProblem::Used)
    ));

    // ---- Sessions ------------------------------------------------------------------------------
    exec(
        &client,
        "insert into sessions (id, user_id, expires_at, created_at, last_seen_at, user_agent, ip, method) values \
         ('ses_seen', 'usr_owner', '2026-12-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', \
          '2026-08-20T00:00:00.000Z', 'agent', '10.0.0.1', 'password'), \
         ('ses_never', 'usr_owner', '2026-12-01T00:00:00.000Z', '2026-08-02T00:00:00.000Z', \
          null, null, null, 'password'), \
         ('ses_late', 'usr_owner', '2026-12-01T00:00:00.000Z', '2026-08-03T00:00:00.000Z', \
          '2026-08-25T00:00:00.000Z', null, null, 'password'), \
         ('ses_gone', 'usr_owner', '2026-08-30T00:00:00.000Z', '2026-07-01T00:00:00.000Z', \
          '2026-07-01T00:00:00.000Z', null, null, 'password'), \
         ('ses_other', 'usr_admin', '2026-12-01T00:00:00.000Z', '2026-08-04T00:00:00.000Z', \
          null, null, null, 'password')",
    )
    .await;
    let sessions = fr_db::account::sessions_for_user(&client, "usr_owner", now())
        .await
        .unwrap();
    // Newest activity first; the session that was never seen comes last (nulls last).
    assert_eq!(
        sessions
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["ses_late", "ses_seen", "ses_never"]
    );
    assert_eq!(sessions[1].user_agent.as_deref(), Some("agent"));
    assert!(
        !fr_db::account::delete_session_of_user(&client, "usr_owner", "ses_missing")
            .await
            .unwrap()
    );
    assert!(
        fr_db::account::delete_session_of_user(&client, "usr_owner", "ses_late")
            .await
            .unwrap()
    );
    assert_eq!(
        fr_db::account::delete_other_sessions(&client, "usr_owner", "ses_seen")
            .await
            .unwrap(),
        2
    );
    let left = fr_db::account::sessions_for_user(&client, "usr_owner", now())
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "ses_seen");
    assert_eq!(
        fr_db::auth::session_user(&client, "ses_seen", now())
            .await
            .unwrap()
            .unwrap()
            .id,
        "usr_owner"
    );
    assert!(
        fr_db::auth::touch_session(&client, "ses_seen", now())
            .await
            .unwrap()
    );
    assert!(
        !fr_db::auth::touch_session(&client, "ses_seen", now() + Duration::seconds(5))
            .await
            .unwrap()
    );

    // ---- Two-factor ----------------------------------------------------------------------------
    fr_db::account::set_pending_totp(&client, "usr_owner", "sealed-secret")
        .await
        .unwrap();
    let user = fr_db::settings::user(&client, "usr_owner")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(user.totp_secret.as_deref(), Some("sealed-secret"));
    assert!(user.totp_enabled_at.is_none());
    fr_db::account::enable_totp(&client, "usr_owner", now())
        .await
        .unwrap();
    let user = fr_db::settings::user(&client, "usr_owner")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(user.totp_enabled_at, Some(now()));
    // The step guard: a later step wins once, its own step and the ones before it lose.
    assert!(
        fr_db::account::set_totp_step(&client, "usr_owner", 100)
            .await
            .unwrap()
    );
    assert!(
        !fr_db::account::set_totp_step(&client, "usr_owner", 100)
            .await
            .unwrap()
    );
    assert!(
        !fr_db::account::set_totp_step(&client, "usr_owner", 99)
            .await
            .unwrap()
    );
    assert!(
        fr_db::account::set_totp_step(&client, "usr_owner", 101)
            .await
            .unwrap()
    );

    let hashes = vec!["rc_1".to_owned(), "rc_2".to_owned(), "rc_3".to_owned()];
    fr_db::account::replace_recovery_codes(&client, "usr_owner", &hashes, now())
        .await
        .unwrap();
    assert_eq!(
        fr_db::auth::recovery_codes_left(&client, "usr_owner")
            .await
            .unwrap(),
        3
    );
    assert!(
        fr_db::account::use_recovery_code(&client, "usr_owner", "rc_2", now())
            .await
            .unwrap()
    );
    assert!(
        !fr_db::account::use_recovery_code(&client, "usr_owner", "rc_2", now())
            .await
            .unwrap()
    );
    assert_eq!(
        fr_db::auth::recovery_codes_left(&client, "usr_owner")
            .await
            .unwrap(),
        2
    );
    // Replacing the set is one batch: the old hashes are gone before the new ones land.
    let next = vec!["rc_4".to_owned()];
    fr_db::account::replace_recovery_codes(&client, "usr_owner", &next, now())
        .await
        .unwrap();
    assert_eq!(
        fr_db::auth::recovery_codes_left(&client, "usr_owner")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        fr_db::account::delete_recovery_codes(&client, "usr_owner")
            .await
            .unwrap(),
        1
    );
    assert!(
        !fr_db::account::use_recovery_code(&client, "usr_owner", "rc_4", now())
            .await
            .unwrap()
    );
    fr_db::account::clear_totp(&client, "usr_owner")
        .await
        .unwrap();
    let user = fr_db::settings::user(&client, "usr_owner")
        .await
        .unwrap()
        .unwrap();
    assert!(user.totp_secret.is_none());
    assert!(user.totp_enabled_at.is_none());

    // ---- The partial user patch ---------------------------------------------------------------
    let patched = fr_db::account::update_user_fields(
        &client,
        "usr_owner",
        &[
            (
                "theme",
                fr_db::account::UserField::Text(Some("dark".to_owned())),
            ),
            ("alert_emails", fr_db::account::UserField::Boolean(false)),
            ("week_start", fr_db::account::UserField::Integer(0)),
            ("totp_last_step", fr_db::account::UserField::BigInt(None)),
        ],
    )
    .await
    .unwrap()
    .expect("the patched user");
    assert_eq!(patched.theme, "dark");
    assert!(!patched.alert_emails);
    assert_eq!(patched.week_start, 0);
    assert!(patched.totp_last_step.is_none());
    assert_eq!(patched.email, "owner@example.com");
    let read = fr_db::account::update_user_fields(&client, "usr_owner", &[])
        .await
        .unwrap()
        .expect("the unchanged user");
    assert_eq!(read.theme, "dark");

    // ---- Sign-up: the user, the project and its admin membership in one batch ----------------
    let created = fr_db::account::signup(
        &client,
        "usr_signup",
        "signup@example.com",
        "hash",
        Some("Sam Signup"),
        None,
        Some("Europe/Paris"),
        None,
        Some(fr_db::account::NewProject {
            id: "proj_signup",
            name: "Sam's project",
        }),
    )
    .await
    .unwrap();
    assert!(created);
    let signed_up = fr_db::settings::user(&client, "usr_signup")
        .await
        .unwrap()
        .expect("the new user");
    assert_eq!(signed_up.email, "signup@example.com");
    assert_eq!(
        fr_db::settings::membership_role(&client, "proj_signup", "usr_signup")
            .await
            .unwrap()
            .as_deref(),
        Some("admin")
    );
    let projects = fr_db::auth::projects_for_user(&client, "usr_signup")
        .await
        .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "Sam's project");
    // A second sign-up with the same address reports "taken" without a second row.
    assert!(
        !fr_db::account::signup(
            &client,
            "usr_signup_2",
            "signup@example.com",
            "hash",
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap()
    );
    assert_eq!(fr_db::auth::users_count(&client).await.unwrap(), 5);

    // ---- Invites ------------------------------------------------------------------------------
    let invite = fr_db::account::upsert_invite(
        &client,
        "inv_acc_1",
        "proj_1",
        "invitee@example.com",
        "viewer",
        "invite_hash_1",
        "usr_owner",
        ts("2026-09-08T00:00:00Z"),
        now(),
    )
    .await
    .unwrap();
    assert_eq!(invite.id, "inv_acc_1");
    assert_eq!(invite.last_sent_at, now());
    // Sending again refreshes the open invite instead of adding a second one.
    let resent = fr_db::account::upsert_invite(
        &client,
        "inv_acc_2",
        "proj_1",
        "invitee@example.com",
        "admin",
        "invite_hash_2",
        "usr_admin",
        ts("2026-09-09T00:00:00Z"),
        ts("2026-09-02T00:00:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(resent.id, "inv_acc_1");
    assert_eq!(resent.role, "admin");
    assert_eq!(resent.last_sent_at, ts("2026-09-02T00:00:00Z"));
    let lookup = fr_db::account::invite_by_token(&client, "invite_hash_2", now())
        .await
        .unwrap()
        .expect("the invite");
    assert_eq!(lookup.project_name, "One");
    assert_eq!(lookup.inviter_name.as_deref(), Some("Ada Admin"));
    assert!(
        !fr_db::account::project_member_with_email(&client, "proj_1", "invitee@example.com")
            .await
            .unwrap()
    );
    assert!(
        fr_db::account::accept_invite(&client, &lookup.invite, "usr_signup", now())
            .await
            .unwrap()
    );
    assert!(
        !fr_db::account::accept_invite(&client, &lookup.invite, "usr_signup", now())
            .await
            .unwrap()
    );
    assert_eq!(
        fr_db::settings::membership_role(&client, "proj_1", "usr_signup")
            .await
            .unwrap()
            .as_deref(),
        Some("admin")
    );
    assert!(matches!(
        fr_db::account::invite_by_token(&client, "invite_hash_2", now())
            .await
            .unwrap(),
        Err(fr_db::account::InviteProblem::Accepted)
    ));
    let revoked = fr_db::account::upsert_invite(
        &client,
        "inv_acc_3",
        "proj_1",
        "revoked@example.com",
        "viewer",
        "invite_hash_3",
        "usr_owner",
        ts("2026-09-08T00:00:00Z"),
        now(),
    )
    .await
    .unwrap();
    fr_db::settings::revoke_invite(&client, &revoked.id, now())
        .await
        .unwrap();
    assert!(matches!(
        fr_db::account::invite_by_token(&client, "invite_hash_3", now())
            .await
            .unwrap(),
        Err(fr_db::account::InviteProblem::Revoked)
    ));
    assert!(matches!(
        fr_db::account::invite_by_token(&client, "invite_hash_missing", now())
            .await
            .unwrap(),
        Err(fr_db::account::InviteProblem::Invalid)
    ));

    // ---- Notification preferences and the one-click links -------------------------------------
    let projects = fr_db::account::notification_projects(&client, "usr_owner")
        .await
        .unwrap();
    assert_eq!(projects.len(), 1);
    assert!(projects[0].weekly_summary.is_none());
    let default = fr_db::account::notification_pref(&client, "usr_owner", "proj_1")
        .await
        .unwrap();
    assert!(!default.weekly_summary);
    assert_eq!(default.anomaly_sensitivity, "medium");
    let saved = fr_db::account::save_notification_pref(
        &client,
        "usr_owner",
        "proj_1",
        &fr_db::account::NotificationPref {
            weekly_summary: true,
            experiment_results: true,
            anomaly_alerts: false,
            anomaly_sensitivity: "high".to_owned(),
        },
        now(),
    )
    .await
    .unwrap();
    assert!(saved.weekly_summary);
    assert_eq!(saved.anomaly_sensitivity, "high");
    // A second save updates the row in place.
    let resaved = fr_db::account::save_notification_pref(
        &client,
        "usr_owner",
        "proj_1",
        &fr_db::account::NotificationPref {
            weekly_summary: false,
            experiment_results: true,
            anomaly_alerts: true,
            anomaly_sensitivity: "low".to_owned(),
        },
        now(),
    )
    .await
    .unwrap();
    assert!(!resaved.weekly_summary);
    assert!(resaved.anomaly_alerts);
    let with_prefs = fr_db::account::notification_projects(&client, "usr_owner")
        .await
        .unwrap();
    assert_eq!(with_prefs[0].weekly_summary, Some(false));

    exec(
        &client,
        "insert into notification_sends (user_id, project_id, kind, key, token_hash, sent_at) \
         values ('usr_owner', 'proj_1', 'weekly_summary', '2026-08-31', 'unsub_hash', \
                 '2026-08-31T08:00:00.000Z')",
    )
    .await;
    let send = fr_db::account::notification_send_by_token(&client, "unsub_hash")
        .await
        .unwrap()
        .expect("the send");
    assert_eq!(send.kind, "weekly_summary");
    assert_eq!(send.project_name, "One");
    assert_eq!(
        fr_db::account::unsubscribe_notification(
            &client,
            "usr_owner",
            "proj_1",
            "weekly_summary",
            now(),
        )
        .await
        .unwrap(),
        1
    );
    exec(
        &client,
        "insert into journey_sends (user_id, step, token_hash, sent_at) values \
         ('usr_owner', 'day_1', 'journey_hash', '2026-08-30T08:00:00.000Z')",
    )
    .await;
    let journey = fr_db::account::journey_send_by_token(&client, "journey_hash")
        .await
        .unwrap()
        .expect("the journey send");
    assert_eq!(journey.email, "owner@example.com");
    fr_db::account::save_journey_feedback(
        &client,
        "usr_owner",
        "goal",
        "grow",
        Some("just launched"),
        now(),
    )
    .await
    .unwrap();
    fr_db::account::save_journey_feedback(&client, "usr_owner", "goal", "retain", None, now())
        .await
        .unwrap();
    let feedback = client
        .query_one(
            "select value, comment from journey_feedback where user_id = $1 and kind = $2",
            &[&"usr_owner", &"goal"],
        )
        .await
        .unwrap();
    assert_eq!(feedback.get::<_, String>("value"), "retain");
    assert!(feedback.get::<_, Option<String>>("comment").is_none());

    // ---- The account list, Stripe accounts and the billing row --------------------------------
    exec(
        &client,
        "insert into billing_accounts (user_id, plan, status) values ('usr_owner', 'pro', 'active')",
    )
    .await;
    exec(
        &client,
        "insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, \
         created_at) values \
         ('app_stripe', 'proj_1', 'Stripe', 'stripe', 'pk_stripe', '{\"stripe_connect_mode\":\"live\"}', \
          '{}', '2026-02-01T00:00:00.000Z')",
    )
    .await;
    exec(
        &client,
        "insert into stripe_connections (app_id, project_id, status, method, charges_enabled, \
         details_submitted, connected_at) values \
         ('app_stripe', 'proj_1', 'connected', 'standard', 1, 1, '2026-08-01T00:00:00.000Z')",
    )
    .await;
    let accounts = fr_db::account::account_projects(&client, "usr_owner")
        .await
        .unwrap();
    assert_eq!(accounts.len(), 1);
    let one = accounts
        .iter()
        .find(|row| row.id == "proj_1")
        .expect("project one");
    assert_eq!(one.role, "owner");
    assert_eq!(one.members, 4);
    assert_eq!(one.owner_name.as_deref(), Some("Ona Owner"));
    assert_eq!(one.plan.as_deref(), Some("pro"));
    assert_eq!(one.billing_status.as_deref(), Some("active"));
    let stripe = fr_db::account::stripe_account_rows(&client, "usr_owner")
        .await
        .unwrap();
    assert_eq!(stripe.len(), 1);
    assert_eq!(stripe[0].credentials["stripe_connect_mode"], "live");
    assert_eq!(stripe[0].method.as_deref(), Some("standard"));
    assert_eq!(stripe[0].charges_enabled, Some(true));
    let membership = fr_db::account::memberships_with_people(&client, "usr_owner")
        .await
        .unwrap();
    let one = membership
        .iter()
        .find(|row| row.id == "proj_1")
        .expect("project one");
    assert_eq!(one.owner_user_id.as_deref(), Some("usr_owner"));
    assert_eq!(one.members.len(), 4);
    let billing = fr_db::account::billing_row(&client, "usr_owner")
        .await
        .unwrap()
        .expect("the billing row");
    assert_eq!(billing.plan, "pro");
    assert_eq!(billing.status, "active");
    assert_eq!(
        fr_db::auth::billing_status(&client, "usr_owner")
            .await
            .unwrap()
            .as_deref(),
        Some("active")
    );
    assert_eq!(
        fr_db::account::member_count(&client, "proj_1")
            .await
            .unwrap(),
        4
    );

    // ---- Deleting an account is one batch -----------------------------------------------------
    // The person owns a solo project and holds an OAuth key in a project they leave.
    fr_db::account::insert_token(
        &client,
        "tok_two_factor",
        "two_factor",
        "usr_admin",
        "admin@example.com",
        None,
        ts("2026-09-08T00:00:00Z"),
        now(),
    )
    .await
    .unwrap();
    fr_db::oauth::insert_client(
        &client,
        "oac_1",
        "MCP client",
        &["https://client.example.com/callback".to_owned()],
        now(),
    )
    .await
    .unwrap();
    fr_db::oauth::insert_secret_key(
        &client,
        "key_admin_oauth",
        "proj_1",
        "MCP client",
        "hash_admin_oauth",
        "sk_adm",
        &["*".to_owned()],
        "usr_admin",
        "oac_1",
    )
    .await
    .unwrap();
    exec(
        &client,
        "insert into projects (id, name, owner_user_id) values ('proj_solo', 'Solo', 'usr_admin')",
    )
    .await;
    exec(
        &client,
        "insert into memberships (user_id, project_id, role) values ('usr_admin', 'proj_solo', 'owner')",
    )
    .await;
    let solo = vec!["proj_solo".to_owned()];
    let left_projects = vec!["proj_1".to_owned()];
    let log_ids = vec!["log_delete_admin".to_owned()];
    let deleted = fr_db::account::delete_account(
        &client,
        "usr_admin",
        "admin@example.com",
        Some("Ada Admin"),
        &solo,
        &left_projects,
        &log_ids,
        now(),
    )
    .await
    .unwrap();
    assert_eq!(deleted, ["proj_solo"]);
    assert!(
        fr_db::settings::user(&client, "usr_admin")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        client
            .query_opt("select id from projects where id = $1", &[&"proj_solo"])
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        client
            .query_opt(
                "select id from api_keys where created_by_user_id = $1",
                &[&"usr_admin"],
            )
            .await
            .unwrap()
            .is_none()
    );
    let audit = client
        .query_one(
            "select action_type, target_identifier, additional_data from audit_logs where id = $1",
            &[&"log_delete_admin"],
        )
        .await
        .unwrap();
    assert_eq!(
        audit.get::<_, String>("action_type"),
        "collaborator_account_deleted"
    );
    assert_eq!(audit.get::<_, String>("target_identifier"), "usr_admin");
    let data = audit.get::<_, Value>("additional_data");
    assert_eq!(data["oauth_keys_revoked"], 1);
    assert_eq!(data["via"], "account_settings");
}
