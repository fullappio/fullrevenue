//! Block G1 on SQLite: enterprise (organizations, SCIM, SSO) and the assistant store.
//!
//! Every statement this block ported runs against an in-memory database created from the generated
//! enterprise schema (`migrations_sqlite::apply(…, true)`), with the dialect layer rewriting `$n`,
//! casts, `= any(…)`, `not in`, `ilike` and the `json_each` array sources. The block has no
//! interactive transaction: each write is one statement or a small guarded sequence, so a D1
//! database never sees `BEGIN`.
//!
//! What it proves, statement by statement:
//! - organizations: create/read/update, the member list and one member, add/reactivate a member,
//!   add from a project, roles, owners, seats, projects in and out, custom roles (create, rename,
//!   scope change, use count, delete), group role mappings (insert, replace, list, delete) and the
//!   provisioning reconciliation that turns organization roles and IdP groups into memberships;
//! - SCIM: token rows and revocation, users (pages, equality filters, versioned update, delete),
//!   groups (pages, filters, member add/remove) and the users×groups outlines;
//! - SSO: connections (list, owned, first enabled, update, delete), domains (claim, verify, delete),
//!   single-use sign-in state, SSO sessions, JIT provisioning and the last-owner guard;
//! - audit pages: organization and project audit rows inside a date range;
//! - assistant: conversations (create, search, rename, delete), the transcript, a running stream
//!   with chunks, the tool-run claim, usage counters and the turn caps.
//!
//! Run it with `cargo test -p fr-api --test sqlite_ee`.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};

use fr_db::{Client, Executor, assistant, ee, ee_scim, ee_sso, settings};

const NOW: i64 = 1_788_264_000_000; // 2026-09-01T12:00:00Z

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(NOW).expect("a valid timestamp")
}

fn later(minutes: i64) -> DateTime<Utc> {
    now() + Duration::minutes(minutes)
}

/// An empty in-memory database with the core and enterprise schema applied.
async fn database() -> Client {
    let client = fr_db::open_sqlite_memory().expect("open an in-memory database");
    fr_db::migrations_sqlite::apply(&client, true)
        .await
        .expect("apply the SQLite schema");
    client
}

/// Three people, two projects and the memberships every suite hangs off.
async fn seed_core(client: &Client) {
    const SQL: &str = r#"
insert into users (id, email, name, password_hash, email_verified_at) values
  ('usr_owner', 'owner@acme.test', 'Ona Owner', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_alice', 'alice@acme.test', 'Alice', null, '2026-01-01T00:01:00.000Z'),
  ('usr_bob', 'bob@acme.test', 'Bob', 'pbkdf2$seed', '2026-01-01T00:02:00.000Z');
insert into projects (id, name, owner_user_id) values
  ('proj_a', 'Alpha', 'usr_owner'),
  ('proj_b', 'Beta', 'usr_bob');
insert into memberships (user_id, project_id, role) values
  ('usr_owner', 'proj_a', 'admin'),
  ('usr_bob', 'proj_b', 'admin');
insert into sessions (id, user_id, expires_at, created_at, method) values
  ('sess_owner', 'usr_owner', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password');
insert into billing_accounts (user_id, plan) values ('usr_owner', 'pro');
insert into customers (id, project_id, original_app_user_id) values
  ('cus_a', 'proj_a', 'app_user_a');
insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_a', 'app_user_a', 'cus_a'),
  ('proj_a', 'app_user_ab', 'cus_a');
insert into offerings (id, project_id, lookup_key, display_name, is_current) values
  ('ofr_default', 'proj_a', 'default', 'Default', 1),
  ('ofr_mrr', 'proj_a', 'mrr', 'Monthly', 0);
"#;
    client.batch_execute(SQL).await.expect("seed the core rows");
}

async fn seed_organization(client: &Client) {
    ee::insert_organization(
        client,
        &ee::NewOrganization {
            id: "org_acme",
            name: "Acme",
            region: "us",
            created_by: "usr_owner",
            now: now(),
        },
    )
    .await
    .expect("insert the organization");
    ee::upsert_member(client, "org_acme", "usr_owner", "owner", now())
        .await
        .expect("the owner member");
    ee::add_org_project(client, "org_acme", "proj_a", "us", now())
        .await
        .expect("move the project in");
}

// ---- Organizations, members, roles, projects, audit pages ------------------------------------

#[tokio::test]
async fn organizations_members_roles_projects_and_audit_pages() {
    let client = database().await;
    seed_core(&client).await;
    seed_organization(&client).await;

    // Reads: the organization, the caller's membership and the caller's organization list.
    let organization = ee::organization_by_id(&client, "org_acme")
        .await
        .expect("read the organization")
        .expect("the organization exists");
    assert_eq!(organization.name, "Acme");
    assert_eq!(organization.region, "us");
    assert!(!organization.sso_enforced);
    let (organization, member) = ee::membership(&client, "org_acme", "usr_owner")
        .await
        .expect("read the membership")
        .expect("the owner is a member");
    assert_eq!(organization.id, "org_acme");
    assert_eq!((member.role.as_str(), member.active), ("owner", true));
    assert!(member.sso_groups.is_empty());
    let listed = ee::organizations_for_user(&client, "usr_owner")
        .await
        .expect("list organizations");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].1, "owner");
    assert_eq!(ee::organization_count(&client).await.expect("org count"), 1);
    assert_eq!(
        ee::user_by_email(&client, "owner@acme.test")
            .await
            .expect("find the account")
            .expect("the account exists")
            .id,
        "usr_owner"
    );
    assert_eq!(
        ee::owner_billing_plans(&client, "org_acme")
            .await
            .expect("owner plans"),
        ["pro"]
    );
    assert_eq!(
        ee::user_billing_plan(&client, "usr_owner")
            .await
            .expect("user plan")
            .as_deref(),
        Some("pro")
    );

    // Writes: every optional column, including clearing one.
    let updated = ee::update_organization(
        &client,
        "org_acme",
        &ee::OrganizationUpdate {
            name: Some("Acme Inc.".to_owned()),
            region: Some("eu".to_owned()),
            audit_retention_days: Some(Some(90)),
            sso_enforced: Some(true),
            seats: Some(Some(25)),
            billing_email: Some(Some("billing@acme.test".to_owned())),
        },
        later(1),
    )
    .await
    .expect("update the organization")
    .expect("the organization exists");
    assert_eq!(updated.name, "Acme Inc.");
    assert_eq!(updated.region, "eu");
    assert_eq!(updated.audit_retention_days, Some(90));
    assert!(updated.sso_enforced);
    assert_eq!(updated.seats, Some(25));
    assert_eq!(updated.billing_email.as_deref(), Some("billing@acme.test"));

    // Members: add (reactivating an inactive one), read, change role, list.
    ee::upsert_member(&client, "org_acme", "usr_alice", "member", now())
        .await
        .expect("add Alice");
    ee::insert_member_if_missing(
        &client,
        "org_acme",
        "usr_bob",
        "member",
        "project",
        Some(now()),
    )
    .await
    .expect("add Bob");
    // Bob has no membership in proj_a yet, so the project-access insert must not add him.
    ee::insert_member_from_project(&client, "org_acme", "usr_bob", "proj_a")
        .await
        .expect("project access insert");
    assert!(
        ee::member_row(&client, "org_acme", "usr_bob")
            .await
            .expect("read Bob's member row")
            .is_some()
    );
    let members = ee::org_members(&client, "org_acme")
        .await
        .expect("list members");
    assert_eq!(members.len(), 3);
    assert_eq!(
        ee::active_member_count(&client, "org_acme")
            .await
            .expect("active members"),
        3
    );
    // Seats count members and project collaborators (Bob is not a proj_a collaborator).
    assert_eq!(ee::seats_used(&client, "org_acme").await.expect("seats"), 3);
    ee::set_member_role(&client, "org_acme", "usr_alice", "admin")
        .await
        .expect("promote Alice");
    assert_eq!(
        ee::find_member(&client, "org_acme", "usr_alice")
            .await
            .expect("read Alice")
            .expect("Alice is a member")
            .0
            .role,
        "admin"
    );
    assert_eq!(
        ee::owner_ids(&client, "org_acme").await.expect("owners"),
        ["usr_owner"]
    );

    // Projects: the list, one project, the owner organization, the collaborator maps.
    let projects = ee::org_projects(&client, "org_acme")
        .await
        .expect("list projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "Alpha");
    assert_eq!(
        ee::org_project(&client, "org_acme", "proj_a")
            .await
            .expect("read the project")
            .expect("the project is in the organization")
            .project_id,
        "proj_a"
    );
    assert_eq!(
        ee::org_of_project(&client, "proj_a")
            .await
            .expect("the project's organization")
            .as_deref(),
        Some("org_acme")
    );
    assert_eq!(
        ee::project_organization(&client, "proj_a")
            .await
            .expect("project organization"),
        Some(("org_acme".to_owned(), true))
    );
    let counts = ee::project_member_counts(&client, &["proj_a".to_owned(), "proj_b".to_owned()])
        .await
        .expect("member counts");
    assert_eq!(counts.get("proj_a"), Some(&1));
    assert_eq!(counts.get("proj_b"), Some(&1));
    assert_eq!(
        ee::memberships_for_user(&client, "usr_owner")
            .await
            .expect("memberships")
            .get("proj_a")
            .map(String::as_str),
        Some("admin")
    );
    assert_eq!(
        ee::project_members(&client, "proj_a")
            .await
            .expect("project members")
            .len(),
        1
    );
    assert!(
        ee::project_admin_ids(&client, "proj_a")
            .await
            .expect("project admins")
            .contains(&"usr_owner".to_owned())
    );
    assert_eq!(
        ee::project_owner(&client, "proj_b")
            .await
            .expect("project owner")
            .as_deref(),
        Some("usr_bob")
    );
    assert_eq!(
        ee::project_name(&client, "proj_a")
            .await
            .expect("project name")
            .as_deref(),
        Some("Alpha")
    );
    ee::set_org_project_region(&client, "proj_a", "eu")
        .await
        .expect("change the region");
    assert_eq!(
        ee::org_project(&client, "org_acme", "proj_a")
            .await
            .expect("read the project")
            .expect("still there")
            .region,
        "eu"
    );

    // Custom roles: create, read, rename and re-scope, count their use, delete.
    let scopes = vec!["projects:read".to_owned(), "customers:read".to_owned()];
    let role = ee::insert_custom_role(
        &client,
        &ee::NewCustomRole {
            id: "rol_support",
            org_id: "org_acme",
            project_id: None,
            name: "Support",
            description: Some("Read-only support"),
            scopes: &scopes,
            now: now(),
        },
    )
    .await
    .expect("insert the custom role");
    assert_eq!(role.scopes, scopes);
    assert_eq!(
        ee::role_id_by_name(&client, "org_acme", "Support")
            .await
            .expect("role by name")
            .as_deref(),
        Some("rol_support")
    );
    assert_eq!(
        ee::custom_role_for(&client, "proj_a", "rol_support")
            .await
            .expect("role for the project")
            .expect("the role applies")
            .id,
        "rol_support"
    );
    let renamed = ee::update_custom_role(
        &client,
        "org_acme",
        "rol_support",
        &ee::CustomRoleUpdate {
            name: Some("Support team".to_owned()),
            description: None,
            scopes: Some(vec!["projects:read".to_owned()]),
            project_id: Some(Some("proj_a".to_owned())),
        },
        later(2),
    )
    .await
    .expect("update the custom role");
    assert_eq!(renamed.name, "Support team");
    assert_eq!(renamed.scopes, ["projects:read"]);
    assert_eq!(renamed.project_id.as_deref(), Some("proj_a"));
    assert_eq!(
        ee::custom_roles(&client, "org_acme")
            .await
            .expect("list roles")
            .len(),
        1
    );
    assert_eq!(
        ee::custom_role(&client, "org_acme", "rol_support")
            .await
            .expect("read the role")
            .expect("the role exists")
            .name,
        "Support team"
    );
    // Put a project membership on the custom role so the use count and the demotion see it.
    client
        .execute(
            "insert into memberships (user_id, project_id, role) \
             values ('usr_bob', 'proj_a', 'rol_support')",
            &[],
        )
        .await
        .expect("assign the custom role");
    let use_counts = ee::role_use(&client, &["rol_support".to_owned()])
        .await
        .expect("role use");
    assert_eq!(use_counts.get("rol_support"), Some(&1));
    // A membership outside the named projects is untouched.
    assert_eq!(
        ee::demote_roles(&client, &["proj_b".to_owned()], None)
            .await
            .expect("demote outside"),
        0
    );
    // A role id that is no longer usable becomes viewer.
    assert_eq!(
        ee::demote_roles(
            &client,
            &["proj_a".to_owned()],
            Some(&["rol_support".to_owned()])
        )
        .await
        .expect("demote the custom role"),
        1
    );
    let bob_role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_bob' and project_id = 'proj_a'",
            &[],
        )
        .await
        .expect("Bob's project role")
        .get(0);
    assert_eq!(bob_role, "viewer");

    // Group role mappings: the IdP group "eng" gives a developer role in proj_a.
    let (mapping, existed) = ee::upsert_role_mapping(
        &client,
        &ee::RoleMappingWrite {
            id: "map_eng",
            org_id: "org_acme",
            group_name: "Engineering",
            group_key: "eng",
            project_id: "proj_a",
            role: "developer",
            created_at: now(),
        },
    )
    .await
    .expect("insert the mapping");
    assert!(!existed);
    assert_eq!(mapping.project_name, "Alpha");
    let (mapping, existed) = ee::upsert_role_mapping(
        &client,
        &ee::RoleMappingWrite {
            id: "map_ignored",
            org_id: "org_acme",
            group_name: "Engineers",
            group_key: "eng",
            project_id: "proj_a",
            role: "viewer",
            created_at: later(3),
        },
    )
    .await
    .expect("replace the mapping");
    assert!(existed);
    assert_eq!(mapping.id, "map_eng");
    assert_eq!(mapping.role, "viewer");
    assert_eq!(
        ee::role_mappings(&client, "org_acme")
            .await
            .expect("list mappings")
            .len(),
        1
    );

    // The SCIM group "Eng" matches the same key, and reconciliation provisions Alice.
    ee_scim::insert_scim_user(
        &client,
        &ee_scim::NewScimUser {
            id: "scu_alice",
            org_id: "org_acme",
            user_id: "usr_alice",
            user_name: "alice@acme.test",
            user_name_key: "alice@acme.test",
            external_id: None,
            active: true,
            data: &Map::new(),
            now: now(),
        },
    )
    .await
    .expect("the SCIM user");
    ee_scim::insert_scim_group(
        &client,
        &ee_scim::NewScimGroup {
            id: "scg_eng",
            org_id: "org_acme",
            display_name: "Engineering",
            display_key: "eng",
            external_id: None,
            now: now(),
        },
    )
    .await
    .expect("the SCIM group");
    ee_scim::add_scim_group_members(&client, "scg_eng", &["scu_alice".to_owned()])
        .await
        .expect("add the member");
    assert_eq!(
        ee::groups_of(&client, "org_acme", "usr_alice")
            .await
            .expect("groups of Alice"),
        BTreeSet::from(["eng".to_owned()])
    );
    // The organization role decides first; put Alice back on the plain member role so the IdP
    // mapping is what provisions her project membership.
    ee::set_member_role(&client, "org_acme", "usr_alice", "member")
        .await
        .expect("demote Alice in the organization");
    let changed = ee::reconcile_member(&client, "org_acme", "usr_alice")
        .await
        .expect("reconcile Alice");
    assert_eq!(changed, 1);
    // Alice's project membership came from the IdP group: viewer, source idp.
    let alice_role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_alice' and project_id = 'proj_a'",
            &[],
        )
        .await
        .expect("Alice's project role")
        .get(0);
    assert_eq!(alice_role, "viewer");
    assert_eq!(
        ee::project_membership_sources(&client, "proj_a")
            .await
            .expect("membership sources")
            .get("usr_alice")
            .map(String::as_str),
        Some("idp")
    );
    // Organization admins are admins of every organization project; promoting Alice and
    // reconciling again replaces the IdP role, and the org source outranks the mapping.
    ee::set_member_role(&client, "org_acme", "usr_alice", "admin")
        .await
        .expect("promote Alice");
    assert_eq!(
        ee::reconcile_org(&client, "org_acme")
            .await
            .expect("reconcile the organization"),
        1
    );
    assert_eq!(
        ee::project_membership_sources(&client, "proj_a")
            .await
            .expect("membership sources")
            .get("usr_alice")
            .map(String::as_str),
        Some("org")
    );
    let alice_role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_alice' and project_id = 'proj_a'",
            &[],
        )
        .await
        .expect("Alice's project role")
        .get(0);
    assert_eq!(alice_role, "admin");
    assert_eq!(
        ee::reconcile_org(&client, "org_acme")
            .await
            .expect("reconcile the organization again"),
        0
    );

    // Deleting the mapping removes it and returns the joined row for the audit log.
    let deleted = ee::delete_role_mapping(&client, "org_acme", "map_eng")
        .await
        .expect("delete the mapping")
        .expect("the mapping existed");
    assert_eq!(deleted.project_name, "Alpha");
    assert!(
        ee::delete_role_mapping(&client, "org_acme", "map_eng")
            .await
            .expect("delete it again")
            .is_none()
    );
    ee::delete_role_mappings_for(&client, "org_acme", "rol_support")
        .await
        .expect("delete the role's mappings");

    // A member removed from the organization loses the organization's project memberships.
    let removed = ee::remove_from_org_projects(&client, "org_acme", "usr_alice")
        .await
        .expect("remove Alice from the projects");
    assert_eq!(removed, 1);
    assert_eq!(
        ee::demote_roles(
            &client,
            &["proj_a".to_owned()],
            Some(&["rol_support".to_owned()])
        )
        .await
        .expect("demote the custom role"),
        0
    );
    ee::delete_member(&client, "org_acme", "usr_bob")
        .await
        .expect("delete the member");
    assert!(
        ee::member_row(&client, "org_acme", "usr_bob")
            .await
            .expect("read Bob")
            .is_none()
    );

    // Audit pages: organization rows inside a range, project rows inside a range.
    let data = json!({ "name": "Acme Inc." });
    for (id, occurred) in [("oal_1", now() - Duration::days(2)), ("oal_2", now())] {
        ee::insert_org_audit(
            &client,
            &ee::OrgAudit {
                id,
                org_id: "org_acme",
                action: "organization_updated",
                actor_type: "user",
                actor_id: Some("usr_owner"),
                target_type: "organization",
                target_id: Some("org_acme"),
                data: &data,
                occurred_at: occurred,
            },
        )
        .await
        .expect("insert the audit row");
    }
    let page = settings::org_audit_rows(&client, "org_acme", None, None)
        .await
        .expect("the organization audit page");
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].id, "oal_2");
    assert_eq!(page[0].data["name"], "Acme Inc.");
    let recent =
        settings::org_audit_rows(&client, "org_acme", Some(now() - Duration::hours(1)), None)
            .await
            .expect("the recent organization audit page");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].id, "oal_2");
    client
        .execute(
            "insert into audit_logs \
             (id, project_id, action_type, target_type, target_identifier, actor_type, \
              actor_identifier, additional_data, occurred_at) \
             values ('log_1', 'proj_a', 'project.updated', 'project', 'proj_a', 'user', \
                     'usr_owner', '{}', $1)",
            &[&now()],
        )
        .await
        .expect("insert the project audit row");
    let project_page = settings::project_audit_rows(&client, "proj_a", None, None)
        .await
        .expect("the project audit page");
    assert_eq!(project_page.len(), 1);
    assert_eq!(project_page[0].action_type, "project.updated");
    assert_eq!(
        settings::audits_for_projects(&client, &["proj_a".to_owned()], None, None)
            .await
            .expect("the compliance page")
            .len(),
        1
    );

    // Removing the project deletes its organization link and membership sources; the organization
    // itself can then be deleted.
    ee::remove_org_project(&client, "proj_a")
        .await
        .expect("move the project out");
    assert!(
        ee::org_of_project(&client, "proj_a")
            .await
            .expect("read the project")
            .is_none()
    );
    ee::delete_custom_role(&client, "org_acme", "rol_support")
        .await
        .expect("delete the custom role");
    ee::delete_organization(&client, "org_acme")
        .await
        .expect("delete the organization");
    assert!(
        ee::organization_by_id(&client, "org_acme")
            .await
            .expect("read the organization")
            .is_none()
    );
    assert_eq!(ee::organization_count(&client).await.expect("org count"), 0);

    // The unused counters still answer on an empty organization.
    assert_eq!(
        ee::sso_connection_counts(&client, "org_acme")
            .await
            .expect("sso counts"),
        (0, 0)
    );
    assert_eq!(
        ee::active_scim_token_count(&client, "org_acme")
            .await
            .expect("scim token count"),
        0
    );
    assert!(
        !ee::has_enabled_sso_connection(&client, "org_acme")
            .await
            .expect("sso connection check")
    );
    assert!(
        !ee::has_verified_domain(&client, "org_acme")
            .await
            .expect("domain check")
    );
    assert!(
        ee::verified_domains(&client, "org_acme")
            .await
            .expect("domains")
            .is_empty()
    );
    assert!(
        !ee::sso_session_exists(&client, "sess_owner", "org_acme")
            .await
            .expect("sso session check")
    );
    let _: BTreeMap<String, String> = ee::memberships_for_user(&client, "usr_owner")
        .await
        .expect("memberships after removal");
}

// ---- SCIM pages, filters, users and groups ----------------------------------------------------

#[tokio::test]
async fn scim_tokens_users_groups_and_filters() {
    let client = database().await;
    seed_core(&client).await;
    seed_organization(&client).await;

    // Tokens: only the hash is stored, revocation keeps the row, last use moves.
    let token = ee_scim::insert_scim_token(
        &client,
        &ee_scim::NewScimToken {
            id: "tok_1",
            org_id: "org_acme",
            name: "Okta",
            token_hash: "hash_1",
            prefix: "rdscim_",
            created_by: Some("usr_owner"),
            now: now(),
        },
    )
    .await
    .expect("insert the token");
    assert_eq!(token.token_hash, "hash_1");
    assert_eq!(
        ee_scim::scim_token_by_hash(&client, "hash_1")
            .await
            .expect("find by hash")
            .expect("the token exists")
            .id,
        "tok_1"
    );
    assert_eq!(
        ee_scim::scim_tokens(&client, "org_acme")
            .await
            .expect("list tokens")
            .len(),
        1
    );
    assert_eq!(
        ee::active_scim_token_count(&client, "org_acme")
            .await
            .expect("active tokens"),
        1
    );
    ee_scim::touch_scim_token(&client, "tok_1", later(1))
        .await
        .expect("touch the token");
    assert_eq!(
        ee_scim::scim_token(&client, "org_acme", "tok_1")
            .await
            .expect("read the token")
            .expect("the token exists")
            .last_used_at,
        Some(later(1))
    );
    assert!(
        ee_scim::revoke_scim_token(&client, "tok_1", later(2))
            .await
            .expect("revoke the token")
            .expect("the token exists")
            .revoked_at
            .is_some()
    );

    // Users: two rows, then the equality filters Okta and Entra send before a create.
    let data = Map::from_iter([(
        "displayName".to_owned(),
        Value::String("Alice A.".to_owned()),
    )]);
    ee_scim::insert_scim_user(
        &client,
        &ee_scim::NewScimUser {
            id: "scu_alice",
            org_id: "org_acme",
            user_id: "usr_alice",
            user_name: "alice@acme.test",
            user_name_key: "alice@acme.test",
            external_id: Some("ext_alice"),
            active: true,
            data: &data,
            now: now(),
        },
    )
    .await
    .expect("insert Alice");
    ee_scim::insert_scim_user(
        &client,
        &ee_scim::NewScimUser {
            id: "scu_bob",
            org_id: "org_acme",
            user_id: "usr_bob",
            user_name: "bob@acme.test",
            user_name_key: "bob@acme.test",
            external_id: None,
            active: false,
            data: &Map::new(),
            now: later(1),
        },
    )
    .await
    .expect("insert Bob");
    assert_eq!(
        ee_scim::scim_users(&client, "org_acme")
            .await
            .expect("list users")
            .len(),
        2
    );
    let by_name = ee_scim::scim_users_narrowed(
        &client,
        "org_acme",
        &ee_scim::ScimUserNarrow {
            user_name_key: Some("alice@acme.test"),
            ..Default::default()
        },
    )
    .await
    .expect("filter by userName");
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].id, "scu_alice");
    assert_eq!(by_name[0].data["displayName"], "Alice A.");
    let by_external = ee_scim::scim_users_narrowed(
        &client,
        "org_acme",
        &ee_scim::ScimUserNarrow {
            external_id: Some("ext_alice"),
            ..Default::default()
        },
    )
    .await
    .expect("filter by externalId");
    assert_eq!(by_external.len(), 1);
    let by_id = ee_scim::scim_users_narrowed(
        &client,
        "org_acme",
        &ee_scim::ScimUserNarrow {
            id: Some("scu_bob"),
            ..Default::default()
        },
    )
    .await
    .expect("filter by id");
    assert_eq!(by_id.len(), 1);
    assert!(!by_id[0].active);
    assert!(
        ee_scim::scim_user_name_taken(&client, "org_acme", "bob@acme.test", Some("scu_alice"))
            .await
            .expect("name taken")
    );
    assert_eq!(
        ee_scim::scim_user_for_account(&client, "org_acme", "usr_alice")
            .await
            .expect("account's SCIM user")
            .as_deref(),
        Some("scu_alice")
    );

    // A versioned update: the stale version changes nothing, the current one wins.
    let update = ee_scim::ScimUserUpdate {
        user_name: "alice@acme.test",
        user_name_key: "alice@acme.test",
        external_id: Some("ext_alice"),
        active: false,
        data: &data,
        from_version: 1,
    };
    let changed = ee_scim::update_scim_user(&client, "scu_alice", &update, later(2))
        .await
        .expect("update Alice")
        .expect("the version matched");
    assert_eq!(changed.version, 2);
    assert!(!changed.active);
    let stale = ee_scim::ScimUserUpdate {
        from_version: 1,
        ..update
    };
    assert!(
        ee_scim::update_scim_user(&client, "scu_alice", &stale, later(3))
            .await
            .expect("stale update")
            .is_none()
    );

    // Groups: pages with counts, filters, membership add/remove and both cross views.
    for (id, name, key) in [
        ("scg_eng", "Engineering", "eng"),
        ("scg_ops", "Operations", "ops"),
    ] {
        ee_scim::insert_scim_group(
            &client,
            &ee_scim::NewScimGroup {
                id,
                org_id: "org_acme",
                display_name: name,
                display_key: key,
                external_id: None,
                now: now(),
            },
        )
        .await
        .expect("insert the group");
    }
    ee_scim::add_scim_group_members(&client, "scg_eng", &["scu_alice".to_owned()])
        .await
        .expect("add Alice to Engineering");
    // Adding the same member twice is a no-op, not an error.
    ee_scim::add_scim_group_members(&client, "scg_eng", &["scu_alice".to_owned()])
        .await
        .expect("idempotent member add");
    let counts = ee_scim::scim_groups_with_counts(&client, "org_acme")
        .await
        .expect("groups with counts");
    assert_eq!(counts.len(), 2);
    assert_eq!(
        counts
            .iter()
            .find(|(group, _)| group.id == "scg_eng")
            .map(|(_, count)| *count),
        Some(1)
    );
    assert_eq!(
        ee_scim::scim_groups(&client, "org_acme")
            .await
            .expect("list groups")
            .len(),
        2
    );
    let narrowed = ee_scim::scim_groups_narrowed(
        &client,
        "org_acme",
        &ee_scim::ScimGroupNarrow {
            display_key: Some("ops"),
            ..Default::default()
        },
    )
    .await
    .expect("filter groups");
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].id, "scg_ops");
    assert_eq!(
        ee_scim::scim_group(&client, "org_acme", "scg_eng")
            .await
            .expect("read the group")
            .expect("the group exists")
            .display_name,
        "Engineering"
    );
    assert_eq!(
        ee_scim::scim_group_by_display_key(&client, "org_acme", "eng")
            .await
            .expect("group by key")
            .as_deref(),
        Some("scg_eng")
    );
    assert_eq!(
        ee_scim::scim_group_member_ids(&client, "scg_eng")
            .await
            .expect("member ids"),
        ["scu_alice"]
    );
    assert_eq!(
        ee_scim::scim_users_by_ids(&client, "org_acme", &["scu_alice".to_owned()])
            .await
            .expect("users by ids"),
        [("scu_alice".to_owned(), "usr_alice".to_owned())]
    );
    let members = ee_scim::scim_group_members(&client, "org_acme", None)
        .await
        .expect("group members");
    assert_eq!(
        members.get("scg_eng"),
        Some(&vec![("scu_alice".to_owned(), "Alice A.".to_owned())])
    );
    let groups = ee_scim::scim_user_groups(&client, "org_acme", None)
        .await
        .expect("user groups");
    assert_eq!(
        groups.get("scu_alice"),
        Some(&vec![("scg_eng".to_owned(), "Engineering".to_owned())])
    );
    ee_scim::remove_scim_group_members(&client, "scg_eng", &["scu_alice".to_owned()])
        .await
        .expect("remove the member");
    assert!(
        ee_scim::scim_group_member_ids(&client, "scg_eng")
            .await
            .expect("member ids")
            .is_empty()
    );

    // A group rename bumps its version; a delete removes it and its memberships.
    let group = ee_scim::update_scim_group(
        &client,
        "scg_ops",
        &ee_scim::ScimGroupUpdate {
            display_name: "Ops",
            display_key: "ops",
            external_id: Some("ext_ops"),
            from_version: 1,
        },
        later(4),
    )
    .await
    .expect("rename the group")
    .expect("the version matched");
    assert_eq!(group.version, 2);
    assert_eq!(group.display_name, "Ops");
    assert_eq!(
        ee_scim::delete_scim_group(&client, "scg_ops")
            .await
            .expect("delete the group"),
        1
    );
    assert_eq!(
        ee_scim::delete_scim_user(&client, "scu_bob")
            .await
            .expect("delete the user"),
        1
    );
    assert_eq!(
        ee_scim::scim_users(&client, "org_acme")
            .await
            .expect("list users")
            .len(),
        1
    );
}

// ---- SSO connections, domains, state, sessions and provisioning ------------------------------

#[tokio::test]
async fn sso_connections_domains_sessions_and_provisioning() {
    let client = database().await;
    seed_core(&client).await;
    seed_organization(&client).await;

    // Connections: create, list, read, owned, first enabled, other enabled, update, delete.
    let config = json!({ "issuer": "https://idp.example.test", "client_id": "fr-client" });
    let connection = ee_sso::insert_sso_connection(
        &client,
        &ee_sso::NewSsoConnection {
            id: "conn_oidc",
            org_id: "org_acme",
            kind: "oidc",
            name: "Acme IdP",
            enabled: true,
            jit: true,
            config: &config,
            secret: Some("sealed:v1"),
            now: now(),
        },
    )
    .await
    .expect("insert the connection");
    assert_eq!(connection.config["issuer"], "https://idp.example.test");
    ee_sso::insert_sso_connection(
        &client,
        &ee_sso::NewSsoConnection {
            id: "conn_saml",
            org_id: "org_acme",
            kind: "saml",
            name: "Acme SAML",
            enabled: false,
            jit: false,
            config: &json!({ "entry_point": "https://idp.example.test/saml" }),
            secret: None,
            now: later(1),
        },
    )
    .await
    .expect("insert the second connection");
    assert_eq!(
        ee_sso::sso_connections(&client, "org_acme")
            .await
            .expect("list connections")
            .len(),
        2
    );
    assert_eq!(
        ee_sso::sso_connection(&client, "conn_oidc")
            .await
            .expect("read the connection")
            .expect("the connection exists")
            .kind,
        "oidc"
    );
    assert!(
        ee_sso::sso_connection_owned(&client, "org_other", "conn_oidc")
            .await
            .expect("another organization")
            .is_none()
    );
    assert_eq!(
        ee_sso::first_enabled_sso_connection(&client, "org_acme")
            .await
            .expect("first enabled")
            .expect("one is enabled")
            .id,
        "conn_oidc"
    );
    assert!(
        !ee_sso::other_enabled_sso_connection(&client, "org_acme", "conn_oidc")
            .await
            .expect("other enabled")
    );
    assert_eq!(
        ee::sso_connection_counts(&client, "org_acme")
            .await
            .expect("connection counts"),
        (2, 1)
    );
    assert!(
        ee::has_enabled_sso_connection(&client, "org_acme")
            .await
            .expect("enabled check")
    );
    let updated = ee_sso::update_sso_connection(
        &client,
        "org_acme",
        "conn_oidc",
        &ee_sso::SsoConnectionUpdate {
            name: Some("Acme login".to_owned()),
            enabled: None,
            jit: Some(false),
            config: Some(
                json!({ "issuer": "https://idp.example.test", "client_id": "fr-client-2" }),
            ),
            secret: Some(None),
        },
        later(2),
    )
    .await
    .expect("update the connection")
    .expect("the connection exists");
    assert_eq!(updated.name, "Acme login");
    assert!(!updated.jit);
    assert!(updated.secret.is_none());
    assert_eq!(updated.config["client_id"], "fr-client-2");

    // Domains: claim, read, verify, resolve the organization, delete.
    let claimed = ee_sso::insert_sso_domain(&client, "acme.test", "org_acme", "tok_1", now())
        .await
        .expect("claim the domain")
        .expect("the claim was free");
    assert!(claimed.verified_at.is_none());
    assert!(
        ee_sso::insert_sso_domain(&client, "acme.test", "org_other", "tok_2", later(1))
            .await
            .expect("a taken claim")
            .is_none()
    );
    assert!(
        !ee::has_verified_domain(&client, "org_acme")
            .await
            .expect("verified check")
    );
    let verified =
        ee_sso::update_sso_domain_check(&client, "acme.test", "org_acme", Some(now()), now(), None)
            .await
            .expect("verify the domain")
            .expect("the domain exists");
    assert_eq!(verified.verified_at, Some(now()));
    assert_eq!(
        ee_sso::org_for_verified_domain(&client, "acme.test")
            .await
            .expect("organization by domain")
            .as_deref(),
        Some("org_acme")
    );
    assert_eq!(
        ee_sso::org_for_email(&client, "Alice@Acme.Test")
            .await
            .expect("organization by email")
            .as_deref(),
        Some("org_acme")
    );
    assert!(
        ee_sso::domain_verified_for(&client, "org_acme", "alice@acme.test")
            .await
            .expect("domain verified for")
    );
    assert_eq!(
        ee_sso::enforced_org_for_domain(&client, "acme.test")
            .await
            .expect("enforced organization"),
        Some(("org_acme".to_owned(), "Acme".to_owned(), false))
    );
    assert_eq!(
        ee_sso::sso_domains(&client, "org_acme")
            .await
            .expect("list domains")
            .len(),
        1
    );
    assert_eq!(
        ee_sso::sso_domain(&client, "acme.test")
            .await
            .expect("read the domain")
            .expect("the domain exists")
            .token,
        "tok_1"
    );
    assert!(
        ee_sso::sso_domain_owned(&client, "org_other", "acme.test")
            .await
            .expect("another organization")
            .is_none()
    );
    assert!(
        ee::has_verified_domain(&client, "org_acme")
            .await
            .expect("verified check")
    );
    assert_eq!(
        ee::verified_domains(&client, "org_acme")
            .await
            .expect("verified domains"),
        ["acme.test"]
    );

    // Sign-in state: single use, bound to its connection, and gone after the take.
    let request = ee_sso::insert_sso_request(
        &client,
        "req_1",
        "conn_oidc",
        "state-value",
        Some("/v2/organizations"),
        later(10),
        now(),
    )
    .await
    .expect("store the state")
    .expect("the state row");
    assert_eq!(request.value, "state-value");
    assert!(
        ee_sso::insert_sso_request(
            &client,
            "req_1",
            "conn_oidc",
            "state-value",
            None,
            later(10),
            now()
        )
        .await
        .expect("a duplicate state")
        .is_none()
    );
    assert!(
        ee_sso::take_sso_request(&client, "req_1", "conn_saml")
            .await
            .expect("take with the wrong connection")
            .is_none()
    );
    assert_eq!(
        ee_sso::take_sso_request(&client, "req_1", "conn_oidc")
            .await
            .expect("take the state")
            .expect("the state existed")
            .return_to
            .as_deref(),
        Some("/v2/organizations")
    );
    assert!(
        ee_sso::take_sso_request(&client, "req_1", "conn_oidc")
            .await
            .expect("take it again")
            .is_none()
    );

    // An SSO session is recorded once and answers the session check.
    ee_sso::insert_sso_session(
        &client,
        "sess_owner",
        "org_acme",
        "conn_oidc",
        "usr_owner",
        now(),
    )
    .await
    .expect("record the SSO session");
    ee_sso::insert_sso_session(
        &client,
        "sess_owner",
        "org_acme",
        "conn_oidc",
        "usr_owner",
        now(),
    )
    .await
    .expect("record it twice");
    assert!(
        ee::sso_session_exists(&client, "sess_owner", "org_acme")
            .await
            .expect("sso session check")
    );
    assert_eq!(
        settings::last_sso_by_user(&client, "org_acme")
            .await
            .expect("last SSO per user"),
        [("usr_owner".to_owned(), now())]
    );

    // JIT provisioning: the account, the organization membership and the IdP groups.
    let ensured = ee_sso::ensure_user(
        &client,
        "usr_cara",
        "Cara@Acme.Test",
        Some("Cara"),
        now(),
        "org_acme",
    )
    .await
    .expect("ensure the account");
    assert!(ensured.created);
    assert_eq!(ensured.id, "usr_cara");
    assert_eq!(
        ee_sso::account_by_email(&client, "cara@acme.test")
            .await
            .expect("read the account")
            .expect("the account exists")
            .email,
        "cara@acme.test"
    );
    // The same address again finds the account instead of creating a second one.
    let again = ee_sso::ensure_user(
        &client,
        "usr_ignored",
        "cara@acme.test",
        None,
        now(),
        "org_acme",
    )
    .await
    .expect("ensure the same account");
    assert!(!again.created);
    assert_eq!(again.id, "usr_cara");
    ee_sso::ensure_org_member(
        &client,
        "org_acme",
        "usr_cara",
        "sso",
        Some(&["eng".to_owned()]),
        Some(now()),
    )
    .await
    .expect("add the member");
    assert_eq!(
        ee_sso::member_role(&client, "org_acme", "usr_cara")
            .await
            .expect("member role"),
        Some(("member".to_owned(), true))
    );
    assert_eq!(
        ee_sso::active_owner_count(&client, "org_acme")
            .await
            .expect("owner count"),
        1
    );
    assert!(
        ee_sso::is_active_owner(&client, "org_acme", "owner@acme.test")
            .await
            .expect("owner check")
    );
    // Cara is not a SCIM user, so only the Identity Provider groups stored on the member apply.
    assert!(
        ee_sso::groups_by_user(&client, "org_acme", &["usr_cara".to_owned()])
            .await
            .expect("groups by user")
            .is_empty()
    );
    assert_eq!(
        ee::groups_of(&client, "org_acme", "usr_cara")
            .await
            .expect("groups of Cara"),
        BTreeSet::from(["eng".to_owned()])
    );
    ee_sso::deprovision(&client, "org_acme", "usr_cara")
        .await
        .expect("deprovision the member");
    assert_eq!(
        ee_sso::member_role(&client, "org_acme", "usr_cara")
            .await
            .expect("member role"),
        Some(("member".to_owned(), false))
    );
    assert!(
        client
            .query("select id from sessions where user_id = 'usr_cara'", &[])
            .await
            .expect("read the sessions")
            .is_empty()
    );
    // The owner's session is not Cara's: it survives her deprovisioning.
    assert!(
        ee::sso_session_exists(&client, "sess_owner", "org_acme")
            .await
            .expect("session check")
    );
    ee_sso::end_sessions(&client, "usr_owner")
        .await
        .expect("end the owner's sessions");
    assert!(
        !ee::sso_session_exists(&client, "sess_owner", "org_acme")
            .await
            .expect("session check")
    );
    assert!(
        client
            .query("select id from sessions where user_id = 'usr_owner'", &[])
            .await
            .expect("read the sessions")
            .is_empty()
    );

    // Deleting a connection and a domain leaves the organization readable.
    assert_eq!(
        ee_sso::delete_sso_connection(&client, "org_acme", "conn_saml")
            .await
            .expect("delete the connection"),
        1
    );
    assert_eq!(
        ee_sso::delete_sso_domain(&client, "acme.test", "org_acme")
            .await
            .expect("delete the domain"),
        1
    );
    assert!(
        ee_sso::sso_domain(&client, "acme.test")
            .await
            .expect("read the domain")
            .is_none()
    );
}

// ---- Assistant conversations, transcript, streams, usage caps --------------------------------

#[tokio::test]
async fn assistant_conversations_messages_streams_and_usage_caps() {
    let client = database().await;
    seed_core(&client).await;

    // Conversations: create, list (newest first), search, find, rename.
    let first = assistant::create_conversation(
        &client,
        "cnv_1",
        "proj_a",
        "usr_owner",
        Some("Churn review"),
        "postgres",
        now(),
    )
    .await
    .expect("create the conversation");
    assert_eq!(first.title, "Churn review");
    assistant::create_conversation(
        &client,
        "cnv_2",
        "proj_a",
        "usr_owner",
        None,
        "durable_object",
        later(1),
    )
    .await
    .expect("create the second conversation");
    assistant::create_conversation(
        &client,
        "cnv_other",
        "proj_b",
        "usr_bob",
        Some("Other"),
        "postgres",
        later(2),
    )
    .await
    .expect("create another project's conversation");
    let listed = assistant::list_conversations(&client, "proj_a", "usr_owner", None, 25)
        .await
        .expect("list conversations");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "cnv_2");
    assert_eq!(listed[0].title, "New conversation");
    let searched = assistant::list_conversations(&client, "proj_a", "usr_owner", Some("churn"), 25)
        .await
        .expect("search conversations");
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0].id, "cnv_1");
    assert_eq!(
        assistant::list_conversations(&client, "proj_a", "usr_owner", Some("nothing"), 25)
            .await
            .expect("empty search")
            .len(),
        0
    );
    assert!(
        assistant::find_conversation(&client, "cnv_1", "proj_a", "usr_bob")
            .await
            .expect("another member's conversation")
            .is_none()
    );
    assistant::touch_conversation(&client, "cnv_1", later(3), Some("Churn review v2"))
        .await
        .expect("rename the conversation");
    assert_eq!(
        assistant::find_conversation(&client, "cnv_1", "proj_a", "usr_owner")
            .await
            .expect("read the conversation")
            .expect("the conversation exists")
            .title,
        "Churn review v2"
    );

    // The owner join the Durable Object route trusts.
    let access = assistant::conversation_access(&client, "cnv_2", "usr_owner")
        .await
        .expect("conversation access")
        .expect("the conversation runs in a Durable Object");
    assert_eq!(access.project_name, "Alpha");
    assert_eq!(access.role, "admin");
    assert!(
        assistant::conversation_access(&client, "cnv_1", "usr_owner")
            .await
            .expect("postgres runtime")
            .is_none()
    );

    // The transcript: insert, upsert by message id, drop the tail, reload in order.
    let messages = vec![
        json!({ "id": "m1", "role": "user", "parts": [{ "type": "text", "text": "hi" }] }),
        json!({ "id": "m2", "role": "assistant", "parts": [{ "type": "text", "text": "hello" }] }),
    ];
    assistant::save_messages(&client, "cnv_1", &messages, now())
        .await
        .expect("save the transcript");
    let stored = assistant::load_messages(&client, "cnv_1")
        .await
        .expect("load the transcript");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0]["id"], "m1");
    // A second save keeps the ids and reorders them; a shorter one drops the tail.
    let reordered = vec![messages[1].clone(), messages[0].clone()];
    assistant::save_messages(&client, "cnv_1", &reordered, later(1))
        .await
        .expect("save the transcript again");
    let stored = assistant::load_messages(&client, "cnv_1")
        .await
        .expect("load the transcript");
    assert_eq!(
        stored
            .iter()
            .map(|message| message["id"].as_str().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["m2", "m1"]
    );
    assistant::save_messages(&client, "cnv_1", &reordered[..1], later(2))
        .await
        .expect("drop the tail");
    assert_eq!(
        assistant::load_messages(&client, "cnv_1")
            .await
            .expect("load the transcript")
            .len(),
        1
    );

    // A running stream: one at a time, chunks by sequence, a guarded finish, then a stale one.
    let stream = assistant::start_stream(&client, "str_1", "cnv_1", now())
        .await
        .expect("start the stream");
    assert_eq!(stream.as_deref(), Some("str_1"));
    assert!(
        assistant::start_stream(&client, "str_2", "cnv_1", later(1))
            .await
            .expect("a second stream")
            .is_none()
    );
    assert_eq!(
        assistant::stream_status(&client, "str_1")
            .await
            .expect("stream status")
            .as_deref(),
        Some("streaming")
    );
    assert_eq!(
        assistant::active_stream(&client, "cnv_1", later(1))
            .await
            .expect("active stream")
            .expect("the stream is active")
            .id,
        "str_1"
    );
    let chunks = vec![
        json!({ "type": "text-delta", "delta": "he" }),
        json!({ "type": "text-delta", "delta": "llo" }),
    ];
    assistant::append_chunks(&client, "str_1", 0, &chunks, later(1))
        .await
        .expect("append chunks");
    // The cursor is exclusive: -1 sees both, 0 sees the second only.
    let read = assistant::read_chunks(&client, "str_1", -1)
        .await
        .expect("read chunks");
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].0, 0);
    assert_eq!(read[1].1["delta"], "llo");
    let after = assistant::read_chunks(&client, "str_1", 0)
        .await
        .expect("read chunks after zero");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].0, 1);
    assistant::finish_stream(&client, "str_1", "done", later(2), None)
        .await
        .expect("finish the stream");
    // A late write cannot undo the finish.
    assistant::finish_stream(&client, "str_1", "stopped", later(3), None)
        .await
        .expect("finish it again");
    assert_eq!(
        assistant::stream_status(&client, "str_1")
            .await
            .expect("stream status")
            .as_deref(),
        Some("done")
    );
    assert_eq!(
        assistant::last_stream(&client, "cnv_1")
            .await
            .expect("last stream"),
        Some(("done".to_owned(), None))
    );
    // A stream that stopped moving is marked interrupted and not returned.
    assistant::start_stream(&client, "str_3", "cnv_1", later(3))
        .await
        .expect("start the second stream");
    assert!(
        assistant::active_stream(&client, "cnv_1", later(10))
            .await
            .expect("stale stream")
            .is_none()
    );
    assert_eq!(
        assistant::stream_status(&client, "str_3")
            .await
            .expect("stream status")
            .as_deref(),
        Some("interrupted")
    );
    assistant::drop_stream(&client, "str_3")
        .await
        .expect("drop the stream");
    assert!(
        assistant::stream_status(&client, "str_3")
            .await
            .expect("stream status")
            .is_none()
    );

    // The tool-run claim: the first write wins, a replay never runs twice.
    assert!(
        assistant::claim_tool_run(
            &client,
            "cnv_1",
            "call_1",
            "proj_a",
            "create_offering",
            now()
        )
        .await
        .expect("claim the tool run")
    );
    assert!(
        !assistant::claim_tool_run(
            &client,
            "cnv_1",
            "call_1",
            "proj_a",
            "create_offering",
            later(1)
        )
        .await
        .expect("replay the tool run")
    );

    // Files: kept for the project and only readable inside it.
    assistant::insert_file(
        &client,
        "file_1",
        "proj_a",
        "usr_owner",
        "chart.png",
        "image/png",
        3,
        "YWJj",
        now(),
    )
    .await
    .expect("insert the file");
    let file = assistant::find_file(&client, "proj_a", "file_1")
        .await
        .expect("read the file")
        .expect("the file exists");
    assert_eq!(file.size, 3);
    assert!(
        assistant::find_file(&client, "proj_b", "file_1")
            .await
            .expect("another project's file")
            .is_none()
    );

    // Usage: the three rows, the atomic bump and the caps with their rollback.
    let day = "2026-09-01";
    assert_eq!(
        assistant::usage_today(&client, "usr_owner", "proj_a", day)
            .await
            .expect("empty usage"),
        assistant::UsageToday::default()
    );
    let caps = assistant::TurnCaps {
        user_per_minute: 60,
        user_turns_per_day: 1,
        user_tokens_per_day: 1_000_000,
        project_turns_per_day: 1_000,
        project_tokens_per_day: 1_000_000,
        server_turns_per_day: 100_000,
        server_tokens_per_day: 10_000_000,
    };
    assert!(
        assistant::start_turn(&client, &caps, "usr_owner", "proj_a", day, now())
            .await
            .expect("the first turn")
            .is_none()
    );
    let usage = assistant::usage_today(&client, "usr_owner", "proj_a", day)
        .await
        .expect("usage after one turn");
    assert_eq!(usage.user.turns, 1);
    assert_eq!(usage.project.turns, 1);
    assert_eq!(usage.server.turns, 1);
    // The second turn is over the per-user cap and is rolled back.
    let refusal = assistant::start_turn(&client, &caps, "usr_owner", "proj_a", day, later(60))
        .await
        .expect("the second turn");
    assert!(
        refusal
            .as_deref()
            .is_some_and(|sentence| sentence.contains("today's 1 questions")),
        "unexpected refusal: {refusal:?}"
    );
    assert_eq!(
        assistant::usage_today(&client, "usr_owner", "proj_a", day)
            .await
            .expect("usage after the refusal")
            .user
            .turns,
        1
    );
    assistant::add_usage(&client, "usr_owner", "proj_a", day, 120, 80)
        .await
        .expect("add token usage");
    let usage = assistant::usage_today(&client, "usr_owner", "proj_a", day)
        .await
        .expect("usage with tokens");
    assert_eq!(usage.user.tokens, 200);
    assert_eq!(usage.project.tokens, 200);
    assert_eq!(usage.server.tokens, 200);

    // Mentions and the assistant's project context.
    let customers = assistant::mention_customers(&client, "proj_a", "app_user_a")
        .await
        .expect("customer mentions");
    assert_eq!(customers.len(), 2);
    assert!(customers.iter().all(|mention| mention.kind == "customer"));
    let offerings = assistant::mention_offerings(&client, "proj_a", "mrr")
        .await
        .expect("offering mentions");
    assert_eq!(offerings.len(), 1);
    assert_eq!(offerings[0].label, "mrr");
    let owner = assistant::assistant_owner(&client, "proj_a", "usr_owner")
        .await
        .expect("assistant owner")
        .expect("the caller is a member");
    assert_eq!(owner.role, "admin");
    assert_eq!(owner.project_name, "Alpha");
    assert_eq!(owner.ai_access, "read_write");
    assert_eq!(
        assistant::user_profile(&client, "usr_owner")
            .await
            .expect("user profile"),
        Some((Some("Ona Owner".to_owned()), "owner@acme.test".to_owned()))
    );
    assistant::set_project_ai_access(&client, "proj_a", "read_only")
        .await
        .expect("change the AI access");
    assert_eq!(
        assistant::project_ai_access(&client, "proj_a")
            .await
            .expect("read the AI access")
            .as_deref(),
        Some("read_only")
    );

    // Deleting a conversation takes its transcript and streams with it.
    assert!(
        assistant::find_conversation(&client, "cnv_2", "proj_a", "usr_owner")
            .await
            .expect("read the conversation")
            .is_some()
    );
    assistant::delete_conversation(&client, "cnv_1")
        .await
        .expect("delete the conversation");
    assert!(
        assistant::find_conversation(&client, "cnv_1", "proj_a", "usr_owner")
            .await
            .expect("read the deleted conversation")
            .is_none()
    );
    assert!(
        assistant::load_messages(&client, "cnv_1")
            .await
            .expect("the deleted transcript")
            .is_empty()
    );
    assert!(
        client
            .query(
                "select id from ai_streams where conversation_id = 'cnv_1'",
                &[]
            )
            .await
            .expect("read the streams")
            .is_empty()
    );
}
