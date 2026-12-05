//! Enterprise tables: organizations, members, projects, custom roles and the provisioning rules
//! of `ee/server/{orgs,access,plans}.ts`.
//!
//! Every function takes a [`Client`]; the caller owns the connection (one per request, exactly like
//! the TypeScript `deps.db`). Rows are the database shape: the JSON shapes and the plan mapping live
//! in `fr-api::organizations`, and the scope catalogue in `fr-ee::access`.
//!
//! Provisioning is ported literally from `ee/server/access.ts`:
//! - [`reconcile_member`] brings one person's project memberships in line with their organization
//!   role and groups: inactive people lose every membership, owners and admins are Admins of every
//!   organization project (source `org`), group mappings give the highest mapped role (source
//!   `idp`), and memberships added by hand (no `ee_membership_sources` row) are never touched;
//! - [`reconcile_org`] does that for every member;
//! - [`remove_from_org_projects`] removes every membership a person has in the organization's
//!   projects, and [`demote_roles`] turns roles that can no longer apply into `viewer`.

use std::collections::{BTreeMap, BTreeSet};

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `ee_organizations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizationRow {
    pub id: String,
    pub name: String,
    pub region: String,
    pub audit_retention_days: Option<i32>,
    pub sso_enforced: bool,
    pub seats: Option<i32>,
    pub billing_email: Option<String>,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// One row of `ee_org_members`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgMemberRow {
    pub org_id: String,
    pub user_id: String,
    pub role: String,
    pub source: String,
    pub sso_groups: Vec<String>,
    pub active: bool,
    pub last_sso_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// The user columns the member list and the sign-in check read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub password_hash: Option<String>,
}

/// One organization project, with the project's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgProjectRow {
    pub project_id: String,
    pub org_id: String,
    pub region: String,
    pub added_at: DateTime<Utc>,
    pub name: String,
}

/// One row of `ee_custom_roles`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomRoleRow {
    pub id: String,
    pub org_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub scopes: Vec<String>,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// One row of `ee_membership_sources`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipSourceRow {
    pub project_id: String,
    pub user_id: String,
    pub source: String,
    pub role: Option<String>,
}

/// One row of `ee_role_mappings` (the group's display name matters for the audit log only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleMappingRow {
    pub id: String,
    pub group_name: String,
    pub group_key: String,
    pub project_id: String,
    pub project_name: String,
    pub role: String,
    pub created_at: DateTime<Utc>,
}

// ---- Row mapping ------------------------------------------------------------------------------

const ORGANIZATION_COLUMNS: &str = "id, name, region, audit_retention_days, sso_enforced, seats, \
     billing_email, updated_at, created_at";

const ORGANIZATION_COLUMNS_QUALIFIED: &str = "o.id, o.name, o.region, \
     o.audit_retention_days, o.sso_enforced, o.seats, o.billing_email, o.updated_at, o.created_at";

fn organization_row(row: &Row) -> OrganizationRow {
    OrganizationRow {
        id: row.get("id"),
        name: row.get("name"),
        region: row.get("region"),
        audit_retention_days: row.get("audit_retention_days"),
        sso_enforced: row.get("sso_enforced"),
        seats: row.get("seats"),
        billing_email: row.get("billing_email"),
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    }
}

fn member(row: &Row) -> OrgMemberRow {
    OrgMemberRow {
        org_id: row.get("org_id"),
        user_id: row.get("user_id"),
        role: row.get("role"),
        source: row.get("source"),
        sso_groups: array_column(row, "sso_groups").unwrap_or_default(),
        active: row.get("active"),
        last_sso_at: row.get("last_sso_at"),
        created_at: row.get("created_at"),
    }
}

/// Reads an array column. Since D1 (`array type` → JSON text) a list is `["a","b"]`; a database
/// copied from Postgres may still hold the array literal form (`{}` for empty, `{a,b}` for two
/// elements), so both spellings decode to the same list and a row written before or after the
/// migration reads identically.
fn array_column(row: &Row, name: &str) -> Result<Vec<String>, QueryError> {
    let value: crate::db::Value = row.try_get(name)?;
    <Vec<String> as crate::db::FromValue>::from_value(&match value {
        crate::db::Value::Text(text) => match serde_json::from_str::<Value>(&text) {
            Ok(json) => crate::db::Value::Json(json),
            Err(_) => crate::db::Value::Json(Value::Array(
                postgres_array(&text)
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            )),
        },
        other => other,
    })
    .map_err(Into::into)
}

/// The `{a,b}` array literal Postgres prints: empty is `{}`, an element may be quoted.
fn postgres_array(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    let Some(inner) = trimmed
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return Vec::new();
    };
    if inner.is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|item| item.trim().trim_matches('"').to_owned())
        .collect()
}

fn user(row: &Row) -> UserRow {
    UserRow {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        password_hash: row.get("password_hash"),
    }
}

fn role(row: &Row) -> Result<CustomRoleRow, QueryError> {
    let scopes = array_column(row, "scopes")?;
    Ok(CustomRoleRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        description: row.get("description"),
        scopes,
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    })
}

// ---- Sessions ---------------------------------------------------------------------------------

/// `sessionUser`: the signed-in user, and `sessions.last_seen_at` moved at most every five minutes.
pub async fn session_user(
    client: &Client,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<UserRow>, QueryError> {
    let row = client
        .query_opt(
            "select u.id, u.email, u.name, u.password_hash, s.last_seen_at \
             from sessions s join users u on u.id = s.user_id \
             where s.id = $1 and s.expires_at > $2 limit 1",
            &[&session_id, &now],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    // `sessionUser`: written at most every five minutes, and only for a session that is due.
    let seen: Option<DateTime<Utc>> = row.get("last_seen_at");
    let due =
        seen.is_none_or(|seen| now.signed_duration_since(seen) >= chrono::Duration::minutes(5));
    if due {
        client
            .execute(
                "update sessions set last_seen_at = $2 \
                 where id = $1 and (last_seen_at is null or last_seen_at < $3)",
                &[&session_id, &now, &(now - chrono::Duration::seconds(299))],
            )
            .await?;
    }
    Ok(Some(user(&row)))
}

/// Whether a session began with this organization's single sign-on (`ee_sso_sessions`).
pub async fn sso_session_exists(
    client: &Client,
    session_id: &str,
    org_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from ee_sso_sessions where session_id = $1 and org_id = $2 limit 1",
            &[&session_id, &org_id],
        )
        .await?;
    Ok(row.is_some())
}

/// A membership source row stops applying when the role is set by hand.
pub async fn delete_membership_source(
    client: &Client,
    user_id: &str,
    project_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_membership_sources where user_id = $1 and project_id = $2",
            &[&user_id, &project_id],
        )
        .await?;
    Ok(())
}

/// The organization's verified email domains (`ee_sso_domains.verified_at is not null`).
pub async fn verified_domains(client: &Client, org_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select domain from ee_sso_domains where org_id = $1 and verified_at is not null",
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("domain")).collect())
}

/// Whether the organization has an enabled single sign-on connection (`orgs.ts` update check).
pub async fn has_enabled_sso_connection(client: &Client, org_id: &str) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from ee_sso_connections where org_id = $1 and enabled = true limit 1",
            &[&org_id],
        )
        .await?;
    Ok(row.is_some())
}

/// Whether the organization has at least one verified email domain.
pub async fn has_verified_domain(client: &Client, org_id: &str) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from ee_sso_domains where org_id = $1 and verified_at is not null limit 1",
            &[&org_id],
        )
        .await?;
    Ok(row.is_some())
}

/// The organization's single sign-on connections: total and enabled (`overview`).
pub async fn sso_connection_counts(
    client: &Client,
    org_id: &str,
) -> Result<(i64, i64), QueryError> {
    let row = client
        .query_one(
            "select count(*) as total, count(*) filter (where enabled) as enabled \
             from ee_sso_connections where org_id = $1",
            &[&org_id],
        )
        .await?;
    Ok((row.get("total"), row.get("enabled")))
}

/// SCIM tokens that are neither revoked nor expired (`overview`).
pub async fn active_scim_token_count(client: &Client, org_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from ee_scim_tokens where org_id = $1 and revoked_at is null",
            &[&org_id],
        )
        .await?;
    Ok(row.get("n"))
}

// ---- Organizations ----------------------------------------------------------------------------

/// Every active organization the person belongs to, with their role, oldest organization first.
pub async fn organizations_for_user(
    client: &Client,
    user_id: &str,
) -> Result<Vec<(OrganizationRow, String)>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {ORGANIZATION_COLUMNS_QUALIFIED}, m.role as member_role \
                 from ee_org_members m join ee_organizations o on o.id = m.org_id \
                 where m.user_id = $1 and m.active = true order by o.created_at"
            ),
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (organization_row(row), row.get("member_role")))
        .collect())
}

/// One organization.
pub async fn organization_by_id(
    client: &Client,
    org_id: &str,
) -> Result<Option<OrganizationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {ORGANIZATION_COLUMNS} from ee_organizations where id = $1"),
            &[&org_id],
        )
        .await?;
    Ok(row.map(|row| organization_row(&row)))
}

/// The caller's membership row and the organization (`orgMembership`): includes inactive members.
pub async fn membership(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<Option<(OrganizationRow, OrgMemberRow)>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {ORGANIZATION_COLUMNS_QUALIFIED}, m.org_id as member_org_id, m.user_id, \
                 m.role, m.source, m.sso_groups, m.active, m.last_sso_at, \
                 m.created_at as member_created_at \
                 from ee_org_members m join ee_organizations o on o.id = m.org_id \
                 where m.org_id = $1 and m.user_id = $2 limit 1"
            ),
            &[&org_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| {
        let member = OrgMemberRow {
            org_id: row.get("member_org_id"),
            user_id: row.get("user_id"),
            role: row.get("role"),
            source: row.get("source"),
            sso_groups: array_column(&row, "sso_groups").unwrap_or_default(),
            active: row.get("active"),
            last_sso_at: row.get("last_sso_at"),
            created_at: row.get("member_created_at"),
        };
        (organization_row(&row), member)
    }))
}

/// A new organization (`OrgCreate`).
pub struct NewOrganization<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub region: &'a str,
    pub created_by: &'a str,
    pub now: DateTime<Utc>,
}

pub async fn insert_organization(
    client: &Client,
    new: &NewOrganization<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_organizations (id, name, region, created_by, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $5)",
            &[&new.id, &new.name, &new.region, &new.created_by, &new.now],
        )
        .await?;
    Ok(())
}

/// The columns `OrgUpdate` may change. `None` leaves a column alone; `Some(None)` writes NULL.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OrganizationUpdate {
    pub name: Option<String>,
    pub region: Option<String>,
    pub audit_retention_days: Option<Option<i32>>,
    pub sso_enforced: Option<bool>,
    pub seats: Option<Option<i32>>,
    pub billing_email: Option<Option<String>>,
}

pub async fn update_organization(
    client: &Client,
    org_id: &str,
    update: &OrganizationUpdate,
    now: DateTime<Utc>,
) -> Result<Option<OrganizationRow>, QueryError> {
    let set_retention = update.audit_retention_days.is_some();
    let retention = update.audit_retention_days.flatten();
    let set_seats = update.seats.is_some();
    let seats = update.seats.flatten();
    let set_billing = update.billing_email.is_some();
    let billing = update.billing_email.clone().flatten();
    let row = client
        .query_opt(
            &format!(
                "update ee_organizations set \
                 name = coalesce($2, name), \
                 region = coalesce($3, region), \
                 audit_retention_days = case when $4 then $5 else audit_retention_days end, \
                 sso_enforced = coalesce($6, sso_enforced), \
                 seats = case when $7 then $8 else seats end, \
                 billing_email = case when $9 then $10 else billing_email end, \
                 updated_at = $11 \
                 where id = $1 returning {ORGANIZATION_COLUMNS}"
            ),
            &[
                &org_id,
                &update.name,
                &update.region,
                &set_retention,
                &retention,
                &update.sso_enforced,
                &set_seats,
                &seats,
                &set_billing,
                &billing,
                &now,
            ],
        )
        .await?;
    Ok(row.map(|row| organization_row(&row)))
}

pub async fn delete_organization(client: &Client, org_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from ee_organizations where id = $1", &[&org_id])
        .await?;
    Ok(())
}

/// Organizations on this server (the licence's `max_orgs`).
pub async fn organization_count(client: &Client) -> Result<i64, QueryError> {
    let row = client
        .query_one("select count(*) as n from ee_organizations", &[])
        .await?;
    Ok(row.get("n"))
}

/// Active organization members.
pub async fn active_member_count(client: &Client, org_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from ee_org_members where org_id = $1 and active = true",
            &[&org_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// `seatsUsed`: everyone with access to the organization, as a member or through a project.
pub async fn seats_used(client: &Client, org_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from ( \
               select user_id from ee_org_members where org_id = $1 and active = true \
               union \
               select m.user_id from memberships m \
                 join ee_org_projects p on p.project_id = m.project_id where p.org_id = $1 \
             ) people",
            &[&org_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// Every active owner of the organization, with their billing plan (`plans.ts` `orgPlan`).
pub async fn owner_billing_plans(client: &Client, org_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select b.plan from ee_org_members m \
             join billing_accounts b on b.user_id = m.user_id \
             where m.org_id = $1 and m.role = 'owner' and m.active = true",
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("plan")).collect())
}

/// An account's billing plan (`plans.ts` `userPlan`); no row means no plan.
pub async fn user_billing_plan(
    client: &Client,
    user_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select plan from billing_accounts where user_id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.map(|row| row.get("plan")))
}

// ---- Members ----------------------------------------------------------------------------------

/// Every member of the organization with their account, oldest membership first.
pub async fn org_members(
    client: &Client,
    org_id: &str,
) -> Result<Vec<(OrgMemberRow, UserRow)>, QueryError> {
    let rows = client
        .query(
            "select m.org_id, m.user_id, m.role, m.source, m.sso_groups, m.active, m.last_sso_at, \
             m.created_at, u.id as user_id_2, u.email, u.name, u.password_hash \
             from ee_org_members m join users u on u.id = m.user_id \
             where m.org_id = $1 order by m.created_at",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let member = member(row);
            let account = UserRow {
                id: row.get("user_id_2"),
                email: row.get("email"),
                name: row.get("name"),
                password_hash: row.get("password_hash"),
            };
            (member, account)
        })
        .collect())
}

/// One member with their account, or `None` (the route answers 404 "Member not found.").
pub async fn find_member(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<Option<(OrgMemberRow, UserRow)>, QueryError> {
    let row = client
        .query_opt(
            "select m.org_id, m.user_id, m.role, m.source, m.sso_groups, m.active, m.last_sso_at, \
             m.created_at, u.id as user_id_2, u.email, u.name, u.password_hash \
             from ee_org_members m join users u on u.id = m.user_id \
             where m.org_id = $1 and m.user_id = $2 limit 1",
            &[&org_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| {
        let member = member(&row);
        let account = UserRow {
            id: row.get("user_id_2"),
            email: row.get("email"),
            name: row.get("name"),
            password_hash: row.get("password_hash"),
        };
        (member, account)
    }))
}

/// A membership row, active or not (`orgs.ts` add-member conflict check).
pub async fn member_row(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<Option<OrgMemberRow>, QueryError> {
    let row = client
        .query_opt(
            "select org_id, user_id, role, source, sso_groups, active, last_sso_at, created_at \
             from ee_org_members where org_id = $1 and user_id = $2 limit 1",
            &[&org_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| member(&row)))
}

/// An account by address (`normEmail` is applied by the caller).
pub async fn user_by_email(client: &Client, email: &str) -> Result<Option<UserRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, email, name, password_hash from users where email = $1 limit 1",
            &[&email],
        )
        .await?;
    Ok(row.map(|row| user(&row)))
}

/// Adds an active member, or reactivates an inactive one with the new role (`POST members`).
pub async fn upsert_member(
    client: &Client,
    org_id: &str,
    user_id: &str,
    role: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_org_members (org_id, user_id, role, source, created_at) \
             values ($1, $2, $3, 'manual', $4) \
             on conflict (org_id, user_id) do update set active = true, role = excluded.role",
            &[&org_id, &user_id, &role, &now],
        )
        .await?;
    Ok(())
}

/// Adds a member when the organization has no row for them (moving a project in, project access).
pub async fn insert_member_if_missing(
    client: &Client,
    org_id: &str,
    user_id: &str,
    role: &str,
    source: &str,
    now: Option<DateTime<Utc>>,
) -> Result<(), QueryError> {
    match now {
        Some(now) => {
            client
                .execute(
                    "insert into ee_org_members (org_id, user_id, role, source, created_at) \
                     values ($1, $2, $3, $4, $5) on conflict (org_id, user_id) do nothing",
                    &[&org_id, &user_id, &role, &source, &now],
                )
                .await?;
        }
        None => {
            client
                .execute(
                    "insert into ee_org_members (org_id, user_id, role, source) \
                     values ($1, $2, $3, $4) on conflict (org_id, user_id) do nothing",
                    &[&org_id, &user_id, &role, &source],
                )
                .await?;
        }
    }
    Ok(())
}

/// The `projectAccess` insert: only while the project membership still exists, so a request that
/// raced the person's removal cannot add them back.
pub async fn insert_member_from_project(
    client: &Client,
    org_id: &str,
    user_id: &str,
    project_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_org_members (org_id, user_id, role, source) \
             select $1, $2, 'member', 'project' \
             where exists (select 1 from memberships where user_id = $2 and project_id = $3) \
             on conflict (org_id, user_id) do nothing",
            &[&org_id, &user_id, &project_id],
        )
        .await?;
    Ok(())
}

pub async fn set_member_role(
    client: &Client,
    org_id: &str,
    user_id: &str,
    role: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update ee_org_members set role = $3 where org_id = $1 and user_id = $2",
            &[&org_id, &user_id, &role],
        )
        .await?;
    Ok(())
}

pub async fn delete_member(client: &Client, org_id: &str, user_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_org_members where org_id = $1 and user_id = $2",
            &[&org_id, &user_id],
        )
        .await?;
    Ok(())
}

/// Active owners of the organization.
pub async fn owner_ids(client: &Client, org_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select user_id from ee_org_members where org_id = $1 and role = 'owner' and active = true",
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("user_id")).collect())
}

// ---- Organization projects --------------------------------------------------------------------

/// `orgProjects`: the organization's projects with their names.
pub async fn org_projects(client: &Client, org_id: &str) -> Result<Vec<OrgProjectRow>, QueryError> {
    let rows = client
        .query(
            "select p.project_id, p.org_id, p.region, p.added_at, pr.name \
             from ee_org_projects p join projects pr on pr.id = p.project_id \
             where p.org_id = $1 order by p.added_at, p.project_id",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OrgProjectRow {
            project_id: row.get("project_id"),
            org_id: row.get("org_id"),
            region: row.get("region"),
            added_at: row.get("added_at"),
            name: row.get("name"),
        })
        .collect())
}

/// One organization project (`orgProject`, 404 when it is not in this organization).
pub async fn org_project(
    client: &Client,
    org_id: &str,
    project_id: &str,
) -> Result<Option<OrgProjectRow>, QueryError> {
    let row = client
        .query_opt(
            "select p.project_id, p.org_id, p.region, p.added_at, pr.name \
             from ee_org_projects p join projects pr on pr.id = p.project_id \
             where p.org_id = $1 and p.project_id = $2 limit 1",
            &[&org_id, &project_id],
        )
        .await?;
    Ok(row.map(|row| OrgProjectRow {
        project_id: row.get("project_id"),
        org_id: row.get("org_id"),
        region: row.get("region"),
        added_at: row.get("added_at"),
        name: row.get("name"),
    }))
}

/// The organization that owns a project, and whether it enforces single sign-on (`projectAccess`).
pub async fn project_organization(
    client: &Client,
    project_id: &str,
) -> Result<Option<(String, bool)>, QueryError> {
    let row = client
        .query_opt(
            "select p.org_id, o.sso_enforced from ee_org_projects p \
             join ee_organizations o on o.id = p.org_id where p.project_id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("org_id"), row.get("sso_enforced"))))
}

/// Member counts of several projects, for the organization's project list.
pub async fn project_member_counts(
    client: &Client,
    project_ids: &[String],
) -> Result<BTreeMap<String, i64>, QueryError> {
    if project_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = client
        .query(
            "select project_id, count(*) as n from memberships \
             where project_id = any($1) group by project_id",
            &[&project_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("project_id"), row.get("n")))
        .collect())
}

/// The person's project memberships (project id → role), for `your_role` on the project list.
pub async fn memberships_for_user(
    client: &Client,
    user_id: &str,
) -> Result<BTreeMap<String, String>, QueryError> {
    let rows = client
        .query(
            "select project_id, role from memberships where user_id = $1",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("project_id"), row.get("role")))
        .collect())
}

/// The project's collaborators with their accounts.
pub async fn project_members(
    client: &Client,
    project_id: &str,
) -> Result<Vec<(String, String, UserRow)>, QueryError> {
    let rows = client
        .query(
            "select m.user_id, m.role, u.id as user_id_2, u.email, u.name, u.password_hash \
             from memberships m join users u on u.id = m.user_id \
             where m.project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            (
                row.get::<_, String>("role"),
                row.get::<_, String>("user_id"),
                UserRow {
                    id: row.get("user_id_2"),
                    email: row.get("email"),
                    name: row.get("name"),
                    password_hash: row.get("password_hash"),
                },
            )
        })
        .collect())
}

/// The membership source of each collaborator of a project (`manual` when there is no row).
pub async fn project_membership_sources(
    client: &Client,
    project_id: &str,
) -> Result<BTreeMap<String, String>, QueryError> {
    let rows = client
        .query(
            "select user_id, source from ee_membership_sources where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("user_id"), row.get("source")))
        .collect())
}

pub async fn project_owner(
    client: &Client,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select owner_user_id from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get("owner_user_id")))
}

pub async fn project_admin_ids(
    client: &Client,
    project_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select user_id from memberships where project_id = $1 and role = 'admin'",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("user_id")).collect())
}

pub async fn project_name(client: &Client, project_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt("select name from projects where id = $1", &[&project_id])
        .await?;
    Ok(row.map(|row| row.get("name")))
}

/// Adds an organization project (`POST projects`).
pub async fn add_org_project(
    client: &Client,
    org_id: &str,
    project_id: &str,
    region: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_org_projects (project_id, org_id, region, added_at) \
             values ($1, $2, $3, $4)",
            &[&project_id, &org_id, &region, &now],
        )
        .await?;
    Ok(())
}

/// The organization that already owns a project, if any (409 on `POST projects`).
pub async fn org_of_project(
    client: &Client,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select org_id from ee_org_projects where project_id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| row.get("org_id")))
}

/// Moves a project out: the membership sources and custom roles of the organization stop applying.
pub async fn remove_org_project(client: &Client, project_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_org_projects where project_id = $1",
            &[&project_id],
        )
        .await?;
    client
        .execute(
            "delete from ee_membership_sources where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(())
}

pub async fn set_org_project_region(
    client: &Client,
    project_id: &str,
    region: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update ee_org_projects set region = $2 where project_id = $1",
            &[&project_id, &region],
        )
        .await?;
    Ok(())
}

// ---- Custom roles -----------------------------------------------------------------------------

/// The organization's custom roles, oldest first.
pub async fn custom_roles(client: &Client, org_id: &str) -> Result<Vec<CustomRoleRow>, QueryError> {
    let rows = client
        .query(
            "select id, org_id, project_id, name, description, scopes, updated_at, created_at \
             from ee_custom_roles where org_id = $1 order by created_at",
            &[&org_id],
        )
        .await?;
    rows.iter().map(role).collect()
}

pub async fn custom_role(
    client: &Client,
    org_id: &str,
    role_id: &str,
) -> Result<Option<CustomRoleRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, org_id, project_id, name, description, scopes, updated_at, created_at \
             from ee_custom_roles where org_id = $1 and id = $2 limit 1",
            &[&org_id, &role_id],
        )
        .await?;
    row.as_ref().map(role).transpose()
}

/// `customRoleFor`: a role usable in this project (one of the organization's, for every project or
/// for this one).
pub async fn custom_role_for(
    client: &Client,
    project_id: &str,
    role_id: &str,
) -> Result<Option<CustomRoleRow>, QueryError> {
    let row = client
        .query_opt(
            "select r.id, r.org_id, r.project_id, r.name, r.description, r.scopes, r.updated_at, r.created_at \
             from ee_custom_roles r join ee_org_projects p on p.org_id = r.org_id \
             where r.id = $1 and p.project_id = $2 \
               and (r.project_id is null or r.project_id = $2) limit 1",
            &[&role_id, &project_id],
        )
        .await?;
    row.as_ref().map(role).transpose()
}

/// A role with this name in the organization (409 on create and rename).
pub async fn role_id_by_name(
    client: &Client,
    org_id: &str,
    name: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from ee_custom_roles where org_id = $1 and name = $2 limit 1",
            &[&org_id, &name],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// How many project memberships use each role id (`roleUse`).
pub async fn role_use(
    client: &Client,
    role_ids: &[String],
) -> Result<BTreeMap<String, i64>, QueryError> {
    if role_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = client
        .query(
            "select role, count(*) as n from memberships where role = any($1) group by role",
            &[&role_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("role"), row.get("n")))
        .collect())
}

pub struct NewCustomRole<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub project_id: Option<&'a str>,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub scopes: &'a [String],
    pub now: DateTime<Utc>,
}

pub async fn insert_custom_role(
    client: &Client,
    new: &NewCustomRole<'_>,
) -> Result<CustomRoleRow, QueryError> {
    let scopes = serde_json::to_value(new.scopes).expect("a list of strings serializes");
    let row = client
        .query_one(
            "insert into ee_custom_roles \
             (id, org_id, project_id, name, description, scopes, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $7) \
             returning id, org_id, project_id, name, description, scopes, updated_at, created_at",
            &[
                &new.id,
                &new.org_id,
                &new.project_id,
                &new.name,
                &new.description,
                &scopes,
                &new.now,
            ],
        )
        .await?;
    role(&row)
}

/// The columns `RoleUpdate` may change.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CustomRoleUpdate {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub scopes: Option<Vec<String>>,
    pub project_id: Option<Option<String>>,
}

pub async fn update_custom_role(
    client: &Client,
    org_id: &str,
    role_id: &str,
    update: &CustomRoleUpdate,
    now: DateTime<Utc>,
) -> Result<CustomRoleRow, QueryError> {
    let scopes = update
        .scopes
        .as_ref()
        .map(|scopes| serde_json::to_value(scopes).expect("a list of strings serializes"));
    let set_project = update.project_id.is_some();
    let project = update.project_id.clone().flatten();
    let set_description = update.description.is_some();
    let description = update.description.clone().flatten();
    let row = client
        .query_one(
            "update ee_custom_roles set \
             name = coalesce($3, name), \
             description = case when $4 then $5 else description end, \
             scopes = coalesce($6, scopes), \
             project_id = case when $7 then $8 else project_id end, \
             updated_at = $9 \
             where org_id = $1 and id = $2 \
             returning id, org_id, project_id, name, description, scopes, updated_at, created_at",
            &[
                &org_id,
                &role_id,
                &update.name,
                &set_description,
                &description,
                &scopes,
                &set_project,
                &project,
                &now,
            ],
        )
        .await?;
    role(&row)
}

pub async fn delete_custom_role(
    client: &Client,
    org_id: &str,
    role_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_custom_roles where org_id = $1 and id = $2",
            &[&org_id, &role_id],
        )
        .await?;
    Ok(())
}

pub async fn delete_role_mappings_for(
    client: &Client,
    org_id: &str,
    role_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_role_mappings where org_id = $1 and role = $2",
            &[&org_id, &role_id],
        )
        .await?;
    Ok(())
}

// ---- Group role mappings ----------------------------------------------------------------------

pub async fn role_mappings(
    client: &Client,
    org_id: &str,
) -> Result<Vec<RoleMappingRow>, QueryError> {
    let rows = client
        .query(
            "select m.id, m.group_name, m.group_key, m.project_id, p.name as project_name, m.role, m.created_at \
             from ee_role_mappings m join projects p on p.id = m.project_id \
             where m.org_id = $1 order by m.group_key, m.created_at",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| RoleMappingRow {
            id: row.get("id"),
            group_name: row.get("group_name"),
            group_key: row.get("group_key"),
            project_id: row.get("project_id"),
            project_name: row.get("project_name"),
            role: row.get("role"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// The groups a person is in: SCIM group memberships plus the groups their identity provider sent
/// at the last single sign-on.
pub async fn groups_of(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<BTreeSet<String>, QueryError> {
    let mut out = BTreeSet::new();
    let rows = client
        .query(
            "select g.display_key from ee_scim_group_members m \
             join ee_scim_groups g on g.id = m.group_id \
             join ee_scim_users u on u.id = m.scim_user_id \
             where u.org_id = $1 and u.user_id = $2 and u.active = true",
            &[&org_id, &user_id],
        )
        .await?;
    for row in &rows {
        out.insert(row.get::<_, String>("display_key"));
    }
    let row = client
        .query_opt(
            "select sso_groups from ee_org_members where org_id = $1 and user_id = $2",
            &[&org_id, &user_id],
        )
        .await?;
    if let Some(row) = row {
        let groups = array_column(&row, "sso_groups").unwrap_or_default();
        for group in groups {
            out.insert(group.trim().to_lowercase());
        }
    }
    Ok(out)
}

/// `isBuiltin` lives in `fr-ee::access`; this crate only needs the list for its SQL updates.
fn builtin_roles() -> Vec<String> {
    ["admin", "developer", "viewer"]
        .iter()
        .map(|role| (*role).to_owned())
        .collect()
}

// ---- Provisioning (`ee/server/access.ts`) -----------------------------------------------------

/// `reconcileMember`: brings one person's memberships in the organization's projects in line with
/// their organization role and groups. Returns how many memberships changed.
pub async fn reconcile_member(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<usize, QueryError> {
    let projects: Vec<String> = client
        .query(
            "select project_id from ee_org_projects where org_id = $1",
            &[&org_id],
        )
        .await?
        .iter()
        .map(|row| row.get("project_id"))
        .collect();
    if projects.is_empty() {
        return Ok(0);
    }
    let member = member_row(client, org_id, user_id).await?;
    let existing: BTreeMap<String, String> = client
        .query(
            "select project_id, role from memberships where user_id = $1 and project_id = any($2)",
            &[&user_id, &projects],
        )
        .await?
        .iter()
        .map(|row| (row.get("project_id"), row.get("role")))
        .collect();
    let source_rows = client
        .query(
            "select project_id, user_id, source, role from ee_membership_sources \
             where user_id = $1 and project_id = any($2)",
            &[&user_id, &projects],
        )
        .await?;
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    for row in &source_rows {
        let project: String = row.get("project_id");
        let source_role: Option<String> = row.get("role");
        let source: String = row.get("source");
        match (existing.get(&project), source_role) {
            // A role changed elsewhere since provisioning set it is a hand-set role now.
            (Some(have), Some(expected)) if have != &expected => {
                client
                    .execute(
                        "delete from ee_membership_sources where user_id = $1 and project_id = $2",
                        &[&user_id, &project],
                    )
                    .await?;
            }
            _ => {
                sources.insert(project, source);
            }
        }
    }
    let mut changed = 0usize;
    let active = member.as_ref().is_some_and(|member| member.active);
    if !active {
        if !existing.is_empty() {
            client
                .execute(
                    "delete from memberships where user_id = $1 and project_id = any($2)",
                    &[&user_id, &projects],
                )
                .await?;
            client
                .execute(
                    "delete from ee_membership_sources where user_id = $1 and project_id = any($2)",
                    &[&user_id, &projects],
                )
                .await?;
            changed = existing.len();
        }
        return Ok(changed);
    }
    let mut desired: BTreeMap<String, (String, &'static str)> = BTreeMap::new();
    let org_admin = member
        .as_ref()
        .is_some_and(|member| member.role == "owner" || member.role == "admin");
    if org_admin {
        for project in &projects {
            desired.insert(project.clone(), ("admin".to_owned(), "org"));
        }
    }
    let groups = groups_of(client, org_id, user_id).await?;
    if !groups.is_empty() {
        let maps = client
            .query(
                "select id, group_name, group_key, project_id, role from ee_role_mappings \
                 where org_id = $1 and group_key = any($2)",
                &[&org_id, &groups.into_iter().collect::<Vec<_>>()],
            )
            .await?;
        let customs = client
            .query(
                "select id, scopes from ee_custom_roles where org_id = $1",
                &[&org_id],
            )
            .await?;
        let mut sizes: BTreeMap<String, usize> = BTreeMap::new();
        for row in &customs {
            let scopes = array_column(row, "scopes").unwrap_or_default();
            sizes.insert(row.get("id"), scopes.len());
        }
        let mut ranked: Vec<(String, String)> = maps
            .iter()
            .filter(|row| projects.contains(&row.get::<_, String>("project_id")))
            .filter(|row| {
                let role: String = row.get("role");
                builtin_roles().contains(&role) || sizes.contains_key(&role)
            })
            .map(|row| (row.get("project_id"), row.get("role")))
            .collect();
        // Highest rank wins; on a tie the first mapping keeps it (the TypeScript only replaces a
        // strictly higher idp role).
        ranked.sort_by_key(|(_, role)| std::cmp::Reverse(rank_of(role, &sizes)));
        for (project, role) in ranked {
            let current = desired.get(&project);
            if let Some((current_role, _)) = current {
                let current_rank = rank_of(current_role, &sizes);
                if rank_of(&role, &sizes) <= current_rank {
                    continue;
                }
                // Only an idp role can be replaced by a higher idp role.
                if desired
                    .get(&project)
                    .is_some_and(|(_, source)| *source == "org")
                {
                    continue;
                }
            }
            desired.insert(project, (role, "idp"));
        }
    }
    for project in &projects {
        let have = existing.get(project);
        let src = sources.get(project);
        let want = desired.get(project);
        // Added by hand: provisioning leaves it alone.
        if have.is_some() && src.is_none() {
            continue;
        }
        match want {
            Some((role, source)) => {
                match have {
                    None => {
                        client
                            .execute(
                                "insert into memberships (user_id, project_id, role) \
                                 values ($1, $2, $3) on conflict do nothing",
                                &[&user_id, &project, &role],
                            )
                            .await?;
                        changed += 1;
                    }
                    Some(have) if have != role => {
                        client
                            .execute(
                                "update memberships set role = $3 \
                                 where user_id = $1 and project_id = $2",
                                &[&user_id, &project, &role],
                            )
                            .await?;
                        changed += 1;
                    }
                    Some(_) => {}
                }
                client
                    .execute(
                        "insert into ee_membership_sources (project_id, user_id, source, role) \
                         values ($1, $2, $3, $4) \
                         on conflict (project_id, user_id) do update \
                         set source = excluded.source, role = excluded.role",
                        &[&project, &user_id, &source, &role],
                    )
                    .await?;
            }
            None => {
                if have.is_some() && src.is_some() {
                    client
                        .execute(
                            "delete from memberships where user_id = $1 and project_id = $2",
                            &[&user_id, &project],
                        )
                        .await?;
                    client
                        .execute(
                            "delete from ee_membership_sources where user_id = $1 and project_id = $2",
                            &[&user_id, &project],
                        )
                        .await?;
                    changed += 1;
                }
            }
        }
    }
    Ok(changed)
}

/// `rank(role, customScopes)` from `ee/server/access.ts`, with the role sizes read above.
fn rank_of(role: &str, custom_scopes: &BTreeMap<String, usize>) -> usize {
    match role {
        "admin" => 4000,
        "developer" => 3000,
        "viewer" => 1000,
        _ => 2000 + custom_scopes.get(role).copied().unwrap_or(0).min(999),
    }
}

/// `reconcileOrg`: every member of an organization (after a role mapping, group or project change).
pub async fn reconcile_org(client: &Client, org_id: &str) -> Result<usize, QueryError> {
    let members = client
        .query(
            "select user_id from ee_org_members where org_id = $1",
            &[&org_id],
        )
        .await?;
    let mut changed = 0usize;
    for row in &members {
        changed += reconcile_member(client, org_id, &row.get::<_, String>("user_id")).await?;
    }
    Ok(changed)
}

/// `removeFromOrgProjects`: every membership a person has in the organization's projects.
pub async fn remove_from_org_projects(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<usize, QueryError> {
    let projects: Vec<String> = client
        .query(
            "select project_id from ee_org_projects where org_id = $1",
            &[&org_id],
        )
        .await?
        .iter()
        .map(|row| row.get("project_id"))
        .collect();
    if projects.is_empty() {
        return Ok(0);
    }
    let gone = client
        .execute(
            "delete from memberships where user_id = $1 and project_id = any($2)",
            &[&user_id, &projects],
        )
        .await?;
    client
        .execute(
            "delete from ee_membership_sources where user_id = $1 and project_id = any($2)",
            &[&user_id, &projects],
        )
        .await?;
    Ok(gone as usize)
}

/// `demoteRoles`: custom roles that can no longer apply become Viewer, so nobody keeps a role id the
/// core reads as "no access".
pub async fn demote_roles(
    client: &Client,
    project_ids: &[String],
    role_ids: Option<&[String]>,
) -> Result<usize, QueryError> {
    if project_ids.is_empty() {
        return Ok(0);
    }
    let builtins = builtin_roles();
    let changed = match role_ids {
        Some(role_ids) => {
            client
                .execute(
                    "update memberships set role = 'viewer' \
                     where project_id = any($1) and role = any($2) and role <> all($3)",
                    &[&project_ids, &role_ids, &builtins],
                )
                .await?
        }
        None => {
            client
                .execute(
                    "update memberships set role = 'viewer' \
                     where project_id = any($1) and role <> all($2)",
                    &[&project_ids, &builtins],
                )
                .await?
        }
    };
    Ok(changed as usize)
}

// ---- Organization audit log -------------------------------------------------------------------

/// One row of `ee_org_audit_logs` (the write side; the read route is not ported yet).
pub struct OrgAudit<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub action: &'a str,
    pub actor_type: &'a str,
    pub actor_id: Option<&'a str>,
    pub target_type: &'a str,
    pub target_id: Option<&'a str>,
    pub data: &'a Value,
    pub occurred_at: DateTime<Utc>,
}

pub async fn insert_org_audit(client: &Client, audit: &OrgAudit<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_org_audit_logs \
             (id, org_id, action, actor_type, actor_id, target_type, target_id, data, occurred_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &audit.id,
                &audit.org_id,
                &audit.action,
                &audit.actor_type,
                &audit.actor_id,
                &audit.target_type,
                &audit.target_id,
                &audit.data,
                &audit.occurred_at,
            ],
        )
        .await?;
    Ok(())
}

// ---- Role mapping writes ----------------------------------------------------------------------

/// `POST role_mappings`: the mapping of one group to one project, replaced when it already exists.
pub struct RoleMappingWrite<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub group_name: &'a str,
    pub group_key: &'a str,
    pub project_id: &'a str,
    pub role: &'a str,
    pub created_at: DateTime<Utc>,
}

pub async fn upsert_role_mapping(
    client: &Client,
    mapping: &RoleMappingWrite<'_>,
) -> Result<(RoleMappingRow, bool), QueryError> {
    let existing = client
        .query_opt(
            "select id, created_at from ee_role_mappings where org_id = $1 and group_key = $2 \
             and project_id = $3 limit 1",
            &[&mapping.org_id, &mapping.group_key, &mapping.project_id],
        )
        .await?;
    let project_name: String = client
        .query_one(
            "select name from projects where id = $1",
            &[&mapping.project_id],
        )
        .await?
        .get("name");
    if let Some(row) = existing {
        let id: String = row.get("id");
        let created_at: DateTime<Utc> = row.get("created_at");
        client
            .execute(
                "update ee_role_mappings set role = $2, group_name = $3 where id = $1",
                &[&id, &mapping.role, &mapping.group_name],
            )
            .await?;
        return Ok((
            RoleMappingRow {
                id,
                group_name: mapping.group_name.to_owned(),
                group_key: mapping.group_key.to_owned(),
                project_id: mapping.project_id.to_owned(),
                project_name: project_name.clone(),
                role: mapping.role.to_owned(),
                created_at,
            },
            true,
        ));
    }
    client
        .execute(
            "insert into ee_role_mappings \
             (id, org_id, group_name, group_key, project_id, role, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &mapping.id,
                &mapping.org_id,
                &mapping.group_name,
                &mapping.group_key,
                &mapping.project_id,
                &mapping.role,
                &mapping.created_at,
            ],
        )
        .await?;
    Ok((
        RoleMappingRow {
            id: mapping.id.to_owned(),
            group_name: mapping.group_name.to_owned(),
            group_key: mapping.group_key.to_owned(),
            project_id: mapping.project_id.to_owned(),
            project_name,
            role: mapping.role.to_owned(),
            created_at: mapping.created_at,
        },
        false,
    ))
}

pub async fn delete_role_mapping(
    client: &Client,
    org_id: &str,
    mapping_id: &str,
) -> Result<Option<RoleMappingRow>, QueryError> {
    // `delete … using projects` is Postgres-only: read the joined row first, then delete it.
    let row = client
        .query_opt(
            "select m.id, m.group_name, m.group_key, m.project_id, p.name as project_name, m.role, m.created_at \
             from ee_role_mappings m join projects p on p.id = m.project_id \
             where m.org_id = $1 and m.id = $2 limit 1",
            &[&org_id, &mapping_id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    client
        .execute(
            "delete from ee_role_mappings where org_id = $1 and id = $2",
            &[&org_id, &mapping_id],
        )
        .await?;
    Ok(Some(RoleMappingRow {
        id: row.get("id"),
        group_name: row.get("group_name"),
        group_key: row.get("group_key"),
        project_id: row.get("project_id"),
        project_name: row.get("project_name"),
        role: row.get("role"),
        created_at: row.get("created_at"),
    }))
}
