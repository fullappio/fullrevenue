//! Queries behind the project settings, audit log, compliance export and role-mapping routes
//! (`crates/fr-api/src/settings.rs`). Rows are the database shape; the handler maps them onto the
//! TypeScript documents.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

// ---- Projects ---------------------------------------------------------------------------------

/// One row of `projects` with the settings `GET /v2/projects/{id}` returns.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub transfer_behavior: String,
    pub sandbox_transfer_behavior: Option<String>,
    pub sandbox_testing_access: String,
    pub sandbox_testers: Vec<String>,
    pub owner_user_id: Option<String>,
    pub brand: Option<Value>,
}

const PROJECT_COLUMNS: &str = "id, name, created_at, transfer_behavior, sandbox_transfer_behavior, \
     sandbox_testing_access, sandbox_testers, owner_user_id, brand";

fn project_row(row: &Row) -> ProjectRow {
    ProjectRow {
        id: row.get("id"),
        name: row.get("name"),
        created_at: row.get("created_at"),
        transfer_behavior: row.get("transfer_behavior"),
        sandbox_transfer_behavior: row.get("sandbox_transfer_behavior"),
        sandbox_testing_access: row.get("sandbox_testing_access"),
        sandbox_testers: row.get("sandbox_testers"),
        owner_user_id: row.get("owner_user_id"),
        brand: row.get("brand"),
    }
}

pub async fn project(client: &Client, project_id: &str) -> Result<Option<ProjectRow>, QueryError> {
    let sql = format!("select {PROJECT_COLUMNS} from projects where id = $1 limit 1");
    let row = client.query_opt(&sql, &[&project_id]).await?;
    Ok(row.as_ref().map(project_row))
}

/// `delete(projects)`: every project-owned row cascades (apps, products, customers, catalog,
/// paywalls, web domains, verified pages, …).
pub async fn delete_project(client: &Client, project_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from projects where id = $1", &[&project_id])
        .await?;
    Ok(())
}

/// `PATCH`/`POST /v2/projects/{id}`: only the fields present in the body move.
pub struct ProjectUpdate<'a> {
    pub name: Option<&'a str>,
    pub transfer_behavior: Option<&'a str>,
    pub sandbox_transfer_behavior: Option<Option<&'a str>>,
    pub sandbox_testing_access: Option<&'a str>,
    pub sandbox_testers: Option<&'a [String]>,
}

pub async fn update_project(
    client: &Client,
    project_id: &str,
    update: &ProjectUpdate<'_>,
) -> Result<Option<ProjectRow>, QueryError> {
    let sql = format!(
        "update projects set \
           name = coalesce($2, name), \
           transfer_behavior = coalesce($3, transfer_behavior), \
           sandbox_transfer_behavior = case when $4 then $5 else sandbox_transfer_behavior end, \
           sandbox_testing_access = coalesce($6, sandbox_testing_access), \
           sandbox_testers = coalesce($7, sandbox_testers) \
         where id = $1 returning {PROJECT_COLUMNS}"
    );
    let row = client
        .query_opt(
            &sql,
            &[
                &project_id,
                &update.name,
                &update.transfer_behavior,
                &update.sandbox_transfer_behavior.is_some(),
                &update.sandbox_transfer_behavior.flatten(),
                &update.sandbox_testing_access,
                &update.sandbox_testers,
            ],
        )
        .await?;
    Ok(row.as_ref().map(project_row))
}

/// `brandOf(project.brand)`'s source column.
pub async fn project_brand(client: &Client, project_id: &str) -> Result<Option<Value>, QueryError> {
    let row = client
        .query_opt(
            "select brand from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get::<_, Option<Value>>("brand")))
}

pub async fn set_project_brand(
    client: &Client,
    project_id: &str,
    brand: &Value,
) -> Result<(), QueryError> {
    client
        .execute(
            "update projects set brand = $2 where id = $1",
            &[&project_id, brand],
        )
        .await?;
    Ok(())
}

// ---- Users, members and invites ---------------------------------------------------------------

/// One `users` row as the collaborator endpoints read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub totp_secret: Option<String>,
    pub totp_enabled_at: Option<DateTime<Utc>>,
    pub email_verified_at: Option<DateTime<Utc>>,
}

const USER_COLUMNS: &str =
    "id, email, name, created_at, totp_secret, totp_enabled_at, email_verified_at";

fn user_row(row: &Row) -> UserRow {
    UserRow {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        created_at: row.get("created_at"),
        totp_secret: row.get("totp_secret"),
        totp_enabled_at: row.get("totp_enabled_at"),
        email_verified_at: row.get("email_verified_at"),
    }
}

pub async fn user(client: &Client, user_id: &str) -> Result<Option<UserRow>, QueryError> {
    let sql = format!("select {USER_COLUMNS} from users where id = $1 limit 1");
    let row = client.query_opt(&sql, &[&user_id]).await?;
    Ok(row.as_ref().map(user_row))
}

pub async fn users_by_email(client: &Client, email: &str) -> Result<Option<UserRow>, QueryError> {
    let sql = format!("select {USER_COLUMNS} from users where email = $1 limit 1");
    let row = client.query_opt(&sql, &[&email]).await?;
    Ok(row.as_ref().map(user_row))
}

/// One collaborator: the membership joined to its account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollaboratorRow {
    pub user_id: String,
    pub role: String,
    pub email: String,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub totp_secret: Option<String>,
    pub totp_enabled_at: Option<DateTime<Utc>>,
}

pub async fn collaborators(
    client: &Client,
    project_id: &str,
) -> Result<Vec<CollaboratorRow>, QueryError> {
    let rows = client
        .query(
            "select m.user_id, m.role, u.email, u.name, u.created_at, u.totp_secret, u.totp_enabled_at \
             from memberships m join users u on u.id = m.user_id where m.project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CollaboratorRow {
            user_id: row.get("user_id"),
            role: row.get("role"),
            email: row.get("email"),
            name: row.get("name"),
            created_at: row.get("created_at"),
            totp_secret: row.get("totp_secret"),
            totp_enabled_at: row.get("totp_enabled_at"),
        })
        .collect())
}

pub async fn membership_role(
    client: &Client,
    project_id: &str,
    user_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select role from memberships where project_id = $1 and user_id = $2 limit 1",
            &[&project_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| row.get("role")))
}

pub async fn set_membership_role(
    client: &Client,
    project_id: &str,
    user_id: &str,
    role: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update memberships set role = $3 where project_id = $1 and user_id = $2",
            &[&project_id, &user_id, &role],
        )
        .await?;
    Ok(())
}

pub async fn delete_membership(
    client: &Client,
    project_id: &str,
    user_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from memberships where project_id = $1 and user_id = $2",
            &[&project_id, &user_id],
        )
        .await?;
    Ok(())
}

pub async fn admin_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from memberships where project_id = $1 and role = 'admin'",
            &[&project_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// Whether a user with this address is already a collaborator (409 on invite).
pub async fn member_by_email(
    client: &Client,
    project_id: &str,
    email: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select u.id from memberships m join users u on u.id = m.user_id \
             where m.project_id = $1 and u.email = $2 limit 1",
            &[&project_id, &email],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// One `invites` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteRow {
    pub id: String,
    pub project_id: String,
    pub email: String,
    pub role: String,
    pub token_hash: String,
    pub invited_by: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub last_sent_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const INVITE_COLUMNS: &str = "id, project_id, email, role, token_hash, invited_by, expires_at, \
     last_sent_at, accepted_at, revoked_at, created_at";

fn invite_row(row: &Row) -> InviteRow {
    InviteRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        email: row.get("email"),
        role: row.get("role"),
        token_hash: row.get("token_hash"),
        invited_by: row.get("invited_by"),
        expires_at: row.get("expires_at"),
        last_sent_at: row.get("last_sent_at"),
        accepted_at: row.get("accepted_at"),
        revoked_at: row.get("revoked_at"),
        created_at: row.get("created_at"),
    }
}

/// Invites not yet accepted or revoked (expired ones stay listed so they can be resent).
pub async fn open_invites(client: &Client, project_id: &str) -> Result<Vec<InviteRow>, QueryError> {
    let sql = format!(
        "select {INVITE_COLUMNS} from invites where project_id = $1 \
         and accepted_at is null and revoked_at is null"
    );
    let rows = client.query(&sql, &[&project_id]).await?;
    Ok(rows.iter().map(invite_row).collect())
}

pub async fn invite(
    client: &Client,
    project_id: &str,
    invite_id: &str,
) -> Result<Option<InviteRow>, QueryError> {
    let sql =
        format!("select {INVITE_COLUMNS} from invites where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &invite_id]).await?;
    Ok(row.as_ref().map(invite_row))
}

pub struct NewInvite<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub email: &'a str,
    pub role: &'a str,
    pub token_hash: &'a str,
    pub invited_by: Option<&'a str>,
    pub expires_at: DateTime<Utc>,
    pub last_sent_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_invite(
    client: &Client,
    invite: &NewInvite<'_>,
) -> Result<InviteRow, QueryError> {
    let sql = format!(
        "insert into invites (id, project_id, email, role, token_hash, invited_by, expires_at, \
         last_sent_at, created_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9) returning {INVITE_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &invite.id,
                &invite.project_id,
                &invite.email,
                &invite.role,
                &invite.token_hash,
                &invite.invited_by,
                &invite.expires_at,
                &invite.last_sent_at,
                &invite.created_at,
            ],
        )
        .await?;
    Ok(invite_row(&row))
}

pub async fn update_invite(
    client: &Client,
    invite_id: &str,
    role: Option<&str>,
    token_hash: &str,
    expires_at: DateTime<Utc>,
    last_sent_at: DateTime<Utc>,
    invited_by: Option<&str>,
) -> Result<InviteRow, QueryError> {
    let sql = format!(
        "update invites set role = coalesce($2, role), token_hash = $3, expires_at = $4, \
         last_sent_at = $5, invited_by = coalesce($6, invited_by) where id = $1 returning {INVITE_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &invite_id,
                &role,
                &token_hash,
                &expires_at,
                &last_sent_at,
                &invited_by,
            ],
        )
        .await?;
    Ok(invite_row(&row))
}

pub async fn revoke_invite(
    client: &Client,
    invite_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update invites set revoked_at = $2 where id = $1",
            &[&invite_id, &now],
        )
        .await?;
    Ok(())
}

// ---- Audit log --------------------------------------------------------------------------------

/// One `audit_logs` row.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    pub id: String,
    pub project_id: String,
    pub action_type: String,
    pub target_type: String,
    pub target_identifier: String,
    pub actor_type: String,
    pub actor_identifier: String,
    pub additional_data: Value,
    pub occurred_at: DateTime<Utc>,
}

const AUDIT_COLUMNS: &str = "id, project_id, action_type, target_type, target_identifier, \
     actor_type, actor_identifier, additional_data, occurred_at";

fn audit_row(row: &Row) -> AuditRow {
    AuditRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        action_type: row.get("action_type"),
        target_type: row.get("target_type"),
        target_identifier: row.get("target_identifier"),
        actor_type: row.get("actor_type"),
        actor_identifier: row.get("actor_identifier"),
        additional_data: row.get("additional_data"),
        occurred_at: row.get("occurred_at"),
    }
}

/// Every row of the project inside the optional `[from, to)` range, newest first.
pub async fn project_audit_rows(
    client: &Client,
    project_id: &str,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> Result<Vec<AuditRow>, QueryError> {
    let sql = format!(
        "select {AUDIT_COLUMNS} from audit_logs where project_id = $1 \
         and ($2::timestamptz is null or occurred_at >= $2) \
         and ($3::timestamptz is null or occurred_at < $3) \
         order by occurred_at desc, id desc"
    );
    let rows = client.query(&sql, &[&project_id, &from, &to]).await?;
    Ok(rows.iter().map(audit_row).collect())
}

/// One row of `ee_org_audit_logs`.
#[derive(Debug, Clone, PartialEq)]
pub struct OrgAuditRow {
    pub id: String,
    pub org_id: String,
    pub action: String,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub target_type: String,
    pub target_id: Option<String>,
    pub data: Value,
    pub occurred_at: DateTime<Utc>,
}

const ORG_AUDIT_COLUMNS: &str = "id, org_id, action, actor_type, actor_id, target_type, target_id, \
     data, occurred_at";

fn org_audit_row(row: &Row) -> OrgAuditRow {
    OrgAuditRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        action: row.get("action"),
        actor_type: row.get("actor_type"),
        actor_id: row.get("actor_id"),
        target_type: row.get("target_type"),
        target_id: row.get("target_id"),
        data: row.get("data"),
        occurred_at: row.get("occurred_at"),
    }
}

pub async fn org_audit_rows(
    client: &Client,
    org_id: &str,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> Result<Vec<OrgAuditRow>, QueryError> {
    let sql = format!(
        "select {ORG_AUDIT_COLUMNS} from ee_org_audit_logs where org_id = $1 \
         and ($2::timestamptz is null or occurred_at >= $2) \
         and ($3::timestamptz is null or occurred_at < $3) \
         order by occurred_at desc, id desc"
    );
    let rows = client.query(&sql, &[&org_id, &from, &to]).await?;
    Ok(rows.iter().map(org_audit_row).collect())
}

/// The project audit rows of several projects (compliance export), oldest first.
pub async fn audits_for_projects(
    client: &Client,
    project_ids: &[String],
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> Result<Vec<AuditRow>, QueryError> {
    if project_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "select {AUDIT_COLUMNS} from audit_logs where project_id = any($1) \
         and ($2::timestamptz is null or occurred_at >= $2) \
         and ($3::timestamptz is null or occurred_at < $3) \
         order by occurred_at asc, id asc"
    );
    let rows = client.query(&sql, &[&project_ids, &from, &to]).await?;
    Ok(rows.iter().map(audit_row).collect())
}

pub async fn emails_for(
    client: &Client,
    user_ids: &[String],
) -> Result<Vec<(String, String)>, QueryError> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, email from users where id = any($1)",
            &[&user_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("email")))
        .collect())
}

// ---- Blocked customers ------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedRow {
    pub app_user_id: String,
    pub note: Option<String>,
    pub blocked_by: Option<String>,
    pub blocked_at: DateTime<Utc>,
}

pub async fn blocked_customers(
    client: &Client,
    project_id: &str,
    search: Option<&str>,
) -> Result<Vec<BlockedRow>, QueryError> {
    // `ilike` with the same escaped pattern as the TypeScript.
    let escaped = search.map(|value| {
        value
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    });
    let rows = client
        .query(
            "select app_user_id, note, blocked_by, blocked_at from blocked_customers \
             where project_id = $1 and ($2::text is null or app_user_id ilike $2) \
             order by blocked_at desc, app_user_id desc",
            &[&project_id, &escaped.map(|value| format!("%{value}%"))],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| BlockedRow {
            app_user_id: row.get("app_user_id"),
            note: row.get("note"),
            blocked_by: row.get("blocked_by"),
            blocked_at: row.get("blocked_at"),
        })
        .collect())
}

pub async fn blocked_customer(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<Option<BlockedRow>, QueryError> {
    let row = client
        .query_opt(
            "select app_user_id, note, blocked_by, blocked_at from blocked_customers \
             where project_id = $1 and app_user_id = $2 limit 1",
            &[&project_id, &app_user_id],
        )
        .await?;
    Ok(row.map(|row| BlockedRow {
        app_user_id: row.get("app_user_id"),
        note: row.get("note"),
        blocked_by: row.get("blocked_by"),
        blocked_at: row.get("blocked_at"),
    }))
}

pub async fn insert_blocked(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
    note: Option<&str>,
    blocked_by: Option<&str>,
    blocked_at: DateTime<Utc>,
) -> Result<BlockedRow, QueryError> {
    let row = client
        .query_one(
            "insert into blocked_customers (project_id, app_user_id, note, blocked_by, blocked_at) \
             values ($1, $2, $3, $4, $5) \
             returning app_user_id, note, blocked_by, blocked_at",
            &[&project_id, &app_user_id, &note, &blocked_by, &blocked_at],
        )
        .await?;
    Ok(BlockedRow {
        app_user_id: row.get("app_user_id"),
        note: row.get("note"),
        blocked_by: row.get("blocked_by"),
        blocked_at: row.get("blocked_at"),
    })
}

pub async fn delete_blocked(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from blocked_customers where project_id = $1 and app_user_id = $2",
            &[&project_id, &app_user_id],
        )
        .await?;
    Ok(())
}

/// `blockedOut`'s two lookups: user emails (for the actors) and which app user ids are customers.
pub async fn blocked_extras(
    client: &Client,
    project_id: &str,
    rows: &[BlockedRow],
) -> Result<(Vec<(String, String)>, Vec<String>), QueryError> {
    let mut actor_ids: Vec<String> = rows
        .iter()
        .filter_map(|row| row.blocked_by.as_deref())
        .filter(|value| !value.starts_with("key:"))
        .map(str::to_owned)
        .collect();
    actor_ids.sort();
    actor_ids.dedup();
    let users = emails_for(client, &actor_ids).await?;
    let app_user_ids: Vec<String> = rows.iter().map(|row| row.app_user_id.clone()).collect();
    let known = if app_user_ids.is_empty() {
        Vec::new()
    } else {
        client
            .query(
                "select app_user_id from customer_aliases where project_id = $1 \
                 and app_user_id = any($2)",
                &[&project_id, &app_user_ids],
            )
            .await?
            .iter()
            .map(|row| row.get("app_user_id"))
            .collect()
    };
    Ok((users, known))
}

// ---- Verified Metrics -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedPageRow {
    pub project_id: String,
    pub slug: String,
    pub display_name: String,
    pub chart_type: String,
    pub metrics: Value,
    pub show_icon: bool,
    pub icon_asset_id: Option<String>,
    pub show_store_links: bool,
    pub app_store_url: Option<String>,
    pub play_store_url: Option<String>,
    pub status: String,
    pub published_at: Option<DateTime<Utc>>,
    pub custom_domain: Option<String>,
    pub domain_token: Option<String>,
    pub domain_status: String,
    pub domain_verified_at: Option<DateTime<Utc>>,
    pub domain_checked_at: Option<DateTime<Utc>>,
    pub domain_error: Option<String>,
    pub domain_hostname_id: Option<String>,
    pub domain_ssl_status: Option<String>,
    pub updated_at: DateTime<Utc>,
}

const VERIFIED_COLUMNS: &str = "project_id, slug, display_name, chart_type, metrics, show_icon, \
     icon_asset_id, show_store_links, app_store_url, play_store_url, status, published_at, \
     custom_domain, domain_token, domain_status, domain_verified_at, domain_checked_at, \
     domain_error, domain_hostname_id, domain_ssl_status, updated_at";

fn verified_row(row: &Row) -> VerifiedPageRow {
    VerifiedPageRow {
        project_id: row.get("project_id"),
        slug: row.get("slug"),
        display_name: row.get("display_name"),
        chart_type: row.get("chart_type"),
        metrics: row.get("metrics"),
        show_icon: row.get("show_icon"),
        icon_asset_id: row.get("icon_asset_id"),
        show_store_links: row.get("show_store_links"),
        app_store_url: row.get("app_store_url"),
        play_store_url: row.get("play_store_url"),
        status: row.get("status"),
        published_at: row.get("published_at"),
        custom_domain: row.get("custom_domain"),
        domain_token: row.get("domain_token"),
        domain_status: row.get("domain_status"),
        domain_verified_at: row.get("domain_verified_at"),
        domain_checked_at: row.get("domain_checked_at"),
        domain_error: row.get("domain_error"),
        domain_hostname_id: row.get("domain_hostname_id"),
        domain_ssl_status: row.get("domain_ssl_status"),
        updated_at: row.get("updated_at"),
    }
}

pub async fn verified_page(
    client: &Client,
    project_id: &str,
) -> Result<Option<VerifiedPageRow>, QueryError> {
    let sql =
        format!("select {VERIFIED_COLUMNS} from verified_pages where project_id = $1 limit 1");
    let row = client.query_opt(&sql, &[&project_id]).await?;
    Ok(row.as_ref().map(verified_row))
}

pub async fn verified_slug_taken(
    client: &Client,
    slug: &str,
    project_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select project_id from verified_pages where slug = $1 and project_id <> $2 limit 1",
            &[&slug, &project_id],
        )
        .await?;
    Ok(row.is_some())
}

pub async fn verified_domain_taken(
    client: &Client,
    domain: &str,
    project_id: &str,
) -> Result<bool, QueryError> {
    let page = client
        .query_opt(
            "select project_id from verified_pages where custom_domain = $1 \
             and domain_status = 'verified' and project_id <> $2 limit 1",
            &[&domain, &project_id],
        )
        .await?;
    if page.is_some() {
        return Ok(true);
    }
    let web = client
        .query_opt(
            "select project_id from web_domains where custom_domain = $1 and status = 'verified' limit 1",
            &[&domain],
        )
        .await?;
    Ok(web.is_some())
}

pub async fn web_domain_owns(client: &Client, domain: &str) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select project_id from web_domains where custom_domain = $1 and status = 'verified' limit 1",
            &[&domain],
        )
        .await?;
    Ok(row.is_some())
}

/// Also used for the domain conflict: the row may already exist (updated) or not (inserted).
pub struct VerifiedValues<'a> {
    pub slug: &'a str,
    pub display_name: &'a str,
    pub chart_type: &'a str,
    pub metrics: &'a Value,
    pub show_icon: bool,
    pub icon_asset_id: Option<&'a str>,
    pub show_store_links: bool,
    pub app_store_url: Option<&'a str>,
    pub play_store_url: Option<&'a str>,
    pub status: &'a str,
    pub published_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

pub async fn upsert_verified(
    client: &Client,
    project_id: &str,
    values: &VerifiedValues<'_>,
    exists: bool,
) -> Result<VerifiedPageRow, QueryError> {
    if exists {
        let sql = format!(
            "update verified_pages set slug = $2, display_name = $3, chart_type = $4, metrics = $5, \
             show_icon = $6, icon_asset_id = $7, show_store_links = $8, app_store_url = $9, \
             play_store_url = $10, status = $11, published_at = $12, updated_at = $13 \
             where project_id = $1 returning {VERIFIED_COLUMNS}"
        );
        let row = client
            .query_one(
                &sql,
                &[
                    &project_id,
                    &values.slug,
                    &values.display_name,
                    &values.chart_type,
                    &values.metrics,
                    &values.show_icon,
                    &values.icon_asset_id,
                    &values.show_store_links,
                    &values.app_store_url,
                    &values.play_store_url,
                    &values.status,
                    &values.published_at,
                    &values.updated_at,
                ],
            )
            .await?;
        Ok(verified_row(&row))
    } else {
        let sql = format!(
            "insert into verified_pages (project_id, slug, display_name, chart_type, metrics, \
             show_icon, icon_asset_id, show_store_links, app_store_url, play_store_url, status, \
             published_at, updated_at, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13) \
             returning {VERIFIED_COLUMNS}"
        );
        let row = client
            .query_one(
                &sql,
                &[
                    &project_id,
                    &values.slug,
                    &values.display_name,
                    &values.chart_type,
                    &values.metrics,
                    &values.show_icon,
                    &values.icon_asset_id,
                    &values.show_store_links,
                    &values.app_store_url,
                    &values.play_store_url,
                    &values.status,
                    &values.published_at,
                    &values.updated_at,
                ],
            )
            .await?;
        Ok(verified_row(&row))
    }
}

pub struct DomainUpdate<'a> {
    pub domain: Option<&'a str>,
    pub token: Option<&'a str>,
    pub status: &'a str,
    pub now: DateTime<Utc>,
}

pub async fn set_verified_domain(
    client: &Client,
    project_id: &str,
    update: &DomainUpdate<'_>,
) -> Result<VerifiedPageRow, QueryError> {
    let sql = format!(
        "update verified_pages set custom_domain = $2, domain_token = $3, domain_status = $4, \
         domain_verified_at = null, domain_checked_at = null, domain_error = null, \
         domain_hostname_id = null, domain_ssl_status = null, updated_at = $5 \
         where project_id = $1 returning {VERIFIED_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &project_id,
                &update.domain,
                &update.token,
                &update.status,
                &update.now,
            ],
        )
        .await?;
    Ok(verified_row(&row))
}

pub struct DomainCheck<'a> {
    pub ok: bool,
    pub error: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn finish_verified_domain(
    client: &Client,
    project_id: &str,
    check: &DomainCheck<'_>,
) -> Result<VerifiedPageRow, QueryError> {
    let sql = format!(
        "update verified_pages set domain_status = $2, \
         domain_verified_at = case when $2 = 'verified' then coalesce(domain_verified_at, $4) else null end, \
         domain_checked_at = $4, domain_error = $3, \
         domain_hostname_id = case when $2 = 'verified' then domain_hostname_id else null end, \
         domain_ssl_status = case when $2 = 'verified' then domain_ssl_status else null end, \
         updated_at = $4 where project_id = $1 returning {VERIFIED_COLUMNS}"
    );
    let status = if check.ok { "verified" } else { "failed" };
    let row = client
        .query_one(&sql, &[&project_id, &status, &check.error, &check.now])
        .await?;
    Ok(verified_row(&row))
}

/// The certificate state Cloudflare for SaaS reported for the verified page's domain.
pub async fn set_verified_hostname(
    client: &Client,
    project_id: &str,
    hostname_id: Option<&str>,
    ssl_status: Option<&str>,
    error: Option<&str>,
) -> Result<VerifiedPageRow, QueryError> {
    let sql = format!(
        "update verified_pages set domain_hostname_id = coalesce($2, domain_hostname_id), \
         domain_ssl_status = coalesce($3, domain_ssl_status), domain_error = $4 \
         where project_id = $1 returning {VERIFIED_COLUMNS}"
    );
    let row = client
        .query_one(&sql, &[&project_id, &hostname_id, &ssl_status, &error])
        .await?;
    Ok(verified_row(&row))
}

pub async fn verified_icon_exists(
    client: &Client,
    project_id: &str,
    asset_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select id from media_assets where project_id = $1 and id = $2 and kind = 'image' limit 1",
            &[&project_id, &asset_id],
        )
        .await?;
    Ok(row.is_some())
}

// ---- Media assets and fonts -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct MediaAssetRow {
    pub id: String,
    pub object_name: String,
    pub original_name: String,
    pub content_type: String,
    pub size: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub alt_text: Option<String>,
    pub meta: Value,
    pub created_at: DateTime<Utc>,
}

const MEDIA_COLUMNS: &str = "id, object_name, original_name, content_type, size, width, height, \
     alt_text, meta, created_at";

fn media_row(row: &Row) -> MediaAssetRow {
    MediaAssetRow {
        id: row.get("id"),
        object_name: row.get("object_name"),
        original_name: row.get("original_name"),
        content_type: row.get("content_type"),
        size: row.get("size"),
        width: row.get("width"),
        height: row.get("height"),
        alt_text: row.get("alt_text"),
        meta: row.get("meta"),
        created_at: row.get("created_at"),
    }
}

pub async fn media_assets(
    client: &Client,
    project_id: &str,
    kind: &str,
) -> Result<Vec<MediaAssetRow>, QueryError> {
    let sql =
        format!("select {MEDIA_COLUMNS} from media_assets where project_id = $1 and kind = $2");
    let rows = client.query(&sql, &[&project_id, &kind]).await?;
    Ok(rows.iter().map(media_row).collect())
}

pub async fn media_asset_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from media_assets where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get("n"))
}

pub struct NewMediaAsset<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub kind: &'a str,
    pub object_name: &'a str,
    pub original_name: &'a str,
    pub content_type: &'a str,
    pub size: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub meta: &'a Value,
    pub data_base64: &'a str,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_media_asset(
    client: &Client,
    asset: &NewMediaAsset<'_>,
) -> Result<MediaAssetRow, QueryError> {
    let sql = format!(
        "insert into media_assets (id, project_id, kind, object_name, original_name, content_type, \
         size, width, height, meta, data_base64, created_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) returning {MEDIA_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &asset.id,
                &asset.project_id,
                &asset.kind,
                &asset.object_name,
                &asset.original_name,
                &asset.content_type,
                &asset.size,
                &asset.width,
                &asset.height,
                &asset.meta,
                &asset.data_base64,
                &asset.created_at,
            ],
        )
        .await?;
    Ok(media_row(&row))
}

pub async fn delete_font(
    client: &Client,
    project_id: &str,
    font_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "delete from media_assets where project_id = $1 and id = $2 and kind = 'font' \
             returning id",
            &[&project_id, &font_id],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

// ---- Compliance export access review ----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgMemberRow {
    pub user_id: String,
    pub email: String,
    pub name: Option<String>,
    pub has_password: bool,
    pub role: String,
    pub source: String,
    pub active: bool,
    pub last_sso_at: Option<DateTime<Utc>>,
}

pub async fn org_members(client: &Client, org_id: &str) -> Result<Vec<OrgMemberRow>, QueryError> {
    let rows = client
        .query(
            "select om.user_id, u.email, u.name, u.password_hash is not null as has_password, \
             om.role, om.source, om.active, om.last_sso_at \
             from ee_org_members om join users u on u.id = om.user_id where om.org_id = $1",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OrgMemberRow {
            user_id: row.get("user_id"),
            email: row.get("email"),
            name: row.get("name"),
            has_password: row.get("has_password"),
            role: row.get("role"),
            source: row.get("source"),
            active: row.get("active"),
            last_sso_at: row.get("last_sso_at"),
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMembershipRow {
    pub project_id: String,
    pub project_name: String,
    pub user_id: String,
    pub email: String,
    pub name: Option<String>,
    pub has_password: bool,
    pub role: String,
}

pub async fn memberships_for_projects(
    client: &Client,
    project_ids: &[String],
) -> Result<Vec<ProjectMembershipRow>, QueryError> {
    if project_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select m.project_id, p.name as project_name, m.user_id, u.email, u.name, \
             u.password_hash is not null as has_password, m.role \
             from memberships m join users u on u.id = m.user_id \
             join projects p on p.id = m.project_id where m.project_id = any($1)",
            &[&project_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| ProjectMembershipRow {
            project_id: row.get("project_id"),
            project_name: row.get("project_name"),
            user_id: row.get("user_id"),
            email: row.get("email"),
            name: row.get("name"),
            has_password: row.get("has_password"),
            role: row.get("role"),
        })
        .collect())
}

pub async fn membership_sources(
    client: &Client,
    project_ids: &[String],
) -> Result<Vec<(String, String, String)>, QueryError> {
    if project_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select project_id, user_id, source from ee_membership_sources \
             where project_id = any($1)",
            &[&project_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("project_id"), row.get("user_id"), row.get("source")))
        .collect())
}

pub async fn scim_user_activity(
    client: &Client,
    org_id: &str,
) -> Result<Vec<(String, bool)>, QueryError> {
    let rows = client
        .query(
            "select user_id, active from ee_scim_users where org_id = $1",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("user_id"), row.get("active")))
        .collect())
}

pub async fn last_sso_by_user(
    client: &Client,
    org_id: &str,
) -> Result<Vec<(String, DateTime<Utc>)>, QueryError> {
    let rows = client
        .query(
            "select user_id, max(created_at) as at from ee_sso_sessions where org_id = $1 \
             group by user_id",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("user_id"), row.get("at")))
        .collect())
}

// ---- Retention purge --------------------------------------------------------------------------

/// `due`: true once per `every_ms` across every server process (the row update is the lock).
pub async fn due(
    client: &Client,
    name: &str,
    now: DateTime<Utc>,
    every_ms: i64,
) -> Result<bool, QueryError> {
    let before = now - chrono::Duration::milliseconds(every_ms);
    let rows = client
        .query(
            "insert into ee_job_runs (name, last_run_at) values ($1, $2) \
             on conflict (name) do update set last_run_at = $2 \
             where ee_job_runs.last_run_at < $3 returning name",
            &[&name, &now, &before],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// Rows one tick may delete, so a first purge of years of history never runs one huge delete.
pub const PURGE_BATCH: i64 = 5000;

/// `purgeAuditLogs`: deletes audit log rows older than each organization's retention.
pub async fn purge_audit_logs(
    client: &Client,
    now: DateTime<Utc>,
    budget: i64,
    only_orgs: Option<&[String]>,
) -> Result<(i64, bool), QueryError> {
    if only_orgs.is_some_and(|orgs| orgs.is_empty()) {
        return Ok((0, false));
    }
    let rows = match only_orgs {
        Some(orgs) => {
            client
                .query(
                    "select id, audit_retention_days from ee_organizations \
                     where audit_retention_days is not null and id = any($1)",
                    &[&orgs],
                )
                .await?
        }
        None => {
            client
                .query(
                    "select id, audit_retention_days from ee_organizations \
                     where audit_retention_days is not null",
                    &[],
                )
                .await?
        }
    };
    let mut total = 0i64;
    let mut more = false;
    for row in &rows {
        let left = budget - total;
        if left <= 0 {
            more = true;
            break;
        }
        let org_id: String = row.get("id");
        let days: i32 = row.get("audit_retention_days");
        let days = days.clamp(30, 3650);
        let cutoff = now - chrono::Duration::days(i64::from(days));
        let own = client
            .query(
                "delete from ee_org_audit_logs where id in (\
                   select id from ee_org_audit_logs where org_id = $1 and occurred_at < $2 limit $3\
                 ) returning id",
                &[&org_id, &cutoff, &left],
            )
            .await?;
        let proj_left = left - own.len() as i64;
        let projects: Vec<String> = client
            .query(
                "select project_id from ee_org_projects where org_id = $1",
                &[&org_id],
            )
            .await?
            .iter()
            .map(|row| row.get("project_id"))
            .collect();
        let proj = if projects.is_empty() || proj_left <= 0 {
            Vec::new()
        } else {
            client
                .query(
                    "delete from audit_logs where id in (\
                       select id from audit_logs where project_id = any($1) and occurred_at < $2 limit $3\
                     ) returning id",
                    &[&projects, &cutoff, &proj_left],
                )
                .await?
        };
        if own.len() as i64 == left || (!projects.is_empty() && proj.len() as i64 == proj_left) {
            more = true;
        }
        let n = own.len() as i64 + proj.len() as i64;
        if n > 0 {
            // One row per organization and purge: the org id makes it unique without random bytes.
            let id = format!("oal_purge_{}_{}", org_id, now.timestamp_millis());
            let data = serde_json::json!({
                "rows": n,
                "retention_days": days,
                "before": cutoff.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            });
            let _ = client
                .execute(
                    "insert into ee_org_audit_logs (id, org_id, action, actor_type, target_type, \
                     target_id, data, occurred_at) \
                     values ($1, $2, 'audit_logs_purged', 'system', 'organization', $2, $3, $4)",
                    &[&id, &org_id, &data, &now],
                )
                .await?;
        }
        total += n;
    }
    Ok((total, more))
}

/// `orgsWithPlans`: organizations with an active owner whose account is on one of `plan_ids`.
pub async fn orgs_with_plans(
    client: &Client,
    plan_ids: &[String],
) -> Result<Vec<String>, QueryError> {
    if plan_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select distinct m.org_id from ee_org_members m \
             join billing_accounts b on b.user_id = m.user_id \
             where m.role = 'owner' and m.active = true and b.plan = any($1)",
            &[&plan_ids],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("org_id")).collect())
}

/// Cloud kept every audit log entry until the plans shipped (2026-10-03); the plan's days count
/// from then.
pub fn cloud_retention_from() -> DateTime<Utc> {
    chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 10, 3, 0, 0, 0).unwrap()
}

/// An account whose plan changed in the last 30 days keeps its history while it sorts that out.
pub const DOWNGRADE_GRACE_DAYS: i64 = 30;

/// `purgeCloudAuditLogs`: accounts on a plan with `audit_log_days` (`days`, the largest of them)
/// lose older project and organization rows, at most `budget` a call, except projects owned by, or
/// in an organization of, an account on a `keep` plan (one whose organizations choose).
pub async fn purge_cloud_audit_logs(
    client: &Client,
    now: DateTime<Utc>,
    days: i64,
    keep: &[String],
    budget: i64,
) -> Result<(i64, bool), QueryError> {
    if now < cloud_retention_from() + chrono::Duration::days(days) {
        return Ok((0, false));
    }
    let grace_from = now - chrono::Duration::days(DOWNGRADE_GRACE_DAYS);
    let cutoff = now - chrono::Duration::days(days);
    let keep_orgs = orgs_with_plans(client, keep).await?;
    let project_rows = client
        .query(
            "delete from audit_logs where id in (\
               select a.id from audit_logs a \
               join projects p on p.id = a.project_id \
               left join billing_accounts b on b.user_id = p.owner_user_id \
               where a.occurred_at < $1 \
                 and coalesce(b.plan, 'none') <> all($2) \
                 and (b.updated_at is null or b.updated_at < $3) \
                 and not exists (select 1 from ee_org_projects op \
                   where op.project_id = a.project_id and op.org_id = any($4)) \
               limit $5\
             ) returning id",
            &[&cutoff, &keep, &grace_from, &keep_orgs, &budget],
        )
        .await?;
    let project_n = project_rows.len() as i64;
    let left = budget - project_n;
    let org_n = if left > 0 {
        client
            .query(
                "delete from ee_org_audit_logs where id in (\
                   select id from ee_org_audit_logs \
                   where occurred_at < $1 and org_id <> all($2) limit $3\
                 ) returning id",
                &[&cutoff, &keep_orgs, &left],
            )
            .await?
            .len() as i64
    } else {
        0
    };
    Ok((
        project_n + org_n,
        project_n == budget || (left > 0 && org_n == left),
    ))
}

/// The sign-ins that never came back and the SAML assertion ids past their validity.
pub async fn delete_expired_sign_ins(
    client: &Client,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute("delete from ee_sso_requests where expires_at < $1", &[&now])
        .await?;
    client
        .execute(
            "delete from ee_saml_assertions where expires_at < $1",
            &[&now],
        )
        .await?;
    Ok(())
}

/// Makes a job due on the next tick (older rows are left: the next tick continues).
pub async fn reset_job(client: &Client, name: &str) -> Result<(), QueryError> {
    let epoch = DateTime::<Utc>::UNIX_EPOCH;
    client
        .execute(
            "update ee_job_runs set last_run_at = $2 where name = $1",
            &[&name, &epoch],
        )
        .await?;
    Ok(())
}
