//! Single sign-on tables (`ee_sso_connections`, `ee_sso_domains`, `ee_sso_requests`,
//! `ee_sso_sessions`) and the provisioning rules of `ee/server/provision.ts`.
//!
//! Sources: `ee/server/sso/{routes,domains,oidc}.ts`, `ee/server/provision.ts` and
//! `ee/server/access.ts` (`endSessions`). Rows are the database shape; the JSON documents live in
//! `fr-api::sso`, and the pure decisions (domain validation, config merging, OIDC) in `fr-ee::sso`.
//!
//! Every function takes a [`Client`]; the caller owns the connection (one per request, exactly like
//! the TypeScript `deps.db`).

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

// ---- Rows -------------------------------------------------------------------------------------

/// One row of `ee_sso_connections`.
#[derive(Debug, Clone, PartialEq)]
pub struct SsoConnectionRow {
    pub id: String,
    pub org_id: String,
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub jit: bool,
    /// The stored `saml` or `oidc` object.
    pub config: Value,
    /// The sealed OpenID Connect client secret, never returned.
    pub secret: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One row of `ee_sso_domains`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoDomainRow {
    pub domain: String,
    pub org_id: String,
    pub token: String,
    pub verified_at: Option<DateTime<Utc>>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// One row of `ee_sso_requests`: a SAML AuthnRequest id or an OIDC state in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoRequestRow {
    pub id: String,
    pub connection_id: String,
    pub value: String,
    pub return_to: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// An account (`users`), with the columns provisioning reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub password_hash: Option<String>,
    pub email_verified_at: Option<DateTime<Utc>>,
}

const CONNECTION_COLUMNS: &str =
    "id, org_id, kind, name, enabled, jit, config, secret, created_at, updated_at";

fn connection(row: &Row) -> SsoConnectionRow {
    SsoConnectionRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        kind: row.get("kind"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        jit: row.get("jit"),
        config: row.get("config"),
        secret: row.get("secret"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

fn domain(row: &Row) -> SsoDomainRow {
    SsoDomainRow {
        domain: row.get("domain"),
        org_id: row.get("org_id"),
        token: row.get("token"),
        verified_at: row.get("verified_at"),
        last_checked_at: row.get("last_checked_at"),
        last_error: row.get("last_error"),
        created_at: row.get("created_at"),
    }
}

fn request(row: &Row) -> SsoRequestRow {
    SsoRequestRow {
        id: row.get("id"),
        connection_id: row.get("connection_id"),
        value: row.get("value"),
        return_to: row.get("return_to"),
        expires_at: row.get("expires_at"),
    }
}

fn account(row: &Row) -> AccountRow {
    AccountRow {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        password_hash: row.get("password_hash"),
        email_verified_at: row.get("email_verified_at"),
    }
}

// ---- Connections ------------------------------------------------------------------------------

/// The organization's connections, oldest first (`GET …/sso/connections`).
pub async fn sso_connections(
    client: &Client,
    org_id: &str,
) -> Result<Vec<SsoConnectionRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {CONNECTION_COLUMNS} from ee_sso_connections where org_id = $1 \
                 order by created_at"
            ),
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(connection).collect())
}

/// One connection by id, whatever its organization (the public sign-in routes).
pub async fn sso_connection(
    client: &Client,
    id: &str,
) -> Result<Option<SsoConnectionRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {CONNECTION_COLUMNS} from ee_sso_connections where id = $1 limit 1"),
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(connection))
}

/// One connection of this organization (`owned`, whose absence is a 404).
pub async fn sso_connection_owned(
    client: &Client,
    org_id: &str,
    id: &str,
) -> Result<Option<SsoConnectionRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {CONNECTION_COLUMNS} from ee_sso_connections \
                 where id = $1 and org_id = $2 limit 1"
            ),
            &[&id, &org_id],
        )
        .await?;
    Ok(row.as_ref().map(connection))
}

/// The organization's first enabled connection (`firstEnabled`), oldest first.
pub async fn first_enabled_sso_connection(
    client: &Client,
    org_id: &str,
) -> Result<Option<SsoConnectionRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {CONNECTION_COLUMNS} from ee_sso_connections \
                 where org_id = $1 and enabled = true order by created_at limit 1"
            ),
            &[&org_id],
        )
        .await?;
    Ok(row.as_ref().map(connection))
}

/// Whether another connection is enabled, so turning this one off keeps enforcement working.
pub async fn other_enabled_sso_connection(
    client: &Client,
    org_id: &str,
    except_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from ee_sso_connections \
             where org_id = $1 and enabled = true and id <> $2 limit 1",
            &[&org_id, &except_id],
        )
        .await?;
    Ok(row.is_some())
}

pub struct NewSsoConnection<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub enabled: bool,
    pub jit: bool,
    pub config: &'a Value,
    pub secret: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_sso_connection(
    client: &Client,
    new: &NewSsoConnection<'_>,
) -> Result<SsoConnectionRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into ee_sso_connections \
                 (id, org_id, kind, name, enabled, jit, config, secret, created_at, updated_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) returning {CONNECTION_COLUMNS}"
            ),
            &[
                &new.id,
                &new.org_id,
                &new.kind,
                &new.name,
                &new.enabled,
                &new.jit,
                &new.config,
                &new.secret,
                &new.now,
            ],
        )
        .await?;
    Ok(connection(&row))
}

/// The columns `POST …/sso/connections/{id}` may change. `None` leaves a column alone;
/// `Some(None)` clears the sealed secret.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SsoConnectionUpdate {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub jit: Option<bool>,
    pub config: Option<Value>,
    pub secret: Option<Option<String>>,
}

pub async fn update_sso_connection(
    client: &Client,
    org_id: &str,
    id: &str,
    update: &SsoConnectionUpdate,
    now: DateTime<Utc>,
) -> Result<Option<SsoConnectionRow>, QueryError> {
    let set_secret = update.secret.is_some();
    let secret = update.secret.clone().flatten();
    let row = client
        .query_opt(
            &format!(
                "update ee_sso_connections set \
                 name = coalesce($3, name), \
                 enabled = coalesce($4, enabled), \
                 jit = coalesce($5, jit), \
                 config = coalesce($6, config), \
                 secret = case when $7 then $8 else secret end, \
                 updated_at = $9 \
                 where id = $1 and org_id = $2 returning {CONNECTION_COLUMNS}"
            ),
            &[
                &id,
                &org_id,
                &update.name,
                &update.enabled,
                &update.jit,
                &update.config,
                &set_secret,
                &secret,
                &now,
            ],
        )
        .await?;
    Ok(row.as_ref().map(connection))
}

pub async fn delete_sso_connection(
    client: &Client,
    org_id: &str,
    id: &str,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from ee_sso_connections where id = $1 and org_id = $2",
            &[&id, &org_id],
        )
        .await?)
}

// ---- Domains ----------------------------------------------------------------------------------

/// The organization's domains, oldest first (`GET …/sso/domains`).
pub async fn sso_domains(client: &Client, org_id: &str) -> Result<Vec<SsoDomainRow>, QueryError> {
    let rows = client
        .query(
            "select domain, org_id, token, verified_at, last_checked_at, last_error, created_at \
             from ee_sso_domains where org_id = $1 order by created_at",
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(domain).collect())
}

/// One domain, whatever its organization (`POST …/sso/domains` looks the claim up this way).
pub async fn sso_domain(client: &Client, name: &str) -> Result<Option<SsoDomainRow>, QueryError> {
    let row = client
        .query_opt(
            "select domain, org_id, token, verified_at, last_checked_at, last_error, created_at \
             from ee_sso_domains where domain = $1 limit 1",
            &[&name],
        )
        .await?;
    Ok(row.as_ref().map(domain))
}

/// One domain of this organization (`own`, whose absence is a 404).
pub async fn sso_domain_owned(
    client: &Client,
    org_id: &str,
    name: &str,
) -> Result<Option<SsoDomainRow>, QueryError> {
    let row = client
        .query_opt(
            "select domain, org_id, token, verified_at, last_checked_at, last_error, created_at \
             from ee_sso_domains where domain = $1 and org_id = $2 limit 1",
            &[&name, &org_id],
        )
        .await?;
    Ok(row.as_ref().map(domain))
}

/// Inserts a claim, doing nothing when another organization added the same domain first
/// (`onConflictDoNothing`, whose empty result is the 409).
pub async fn insert_sso_domain(
    client: &Client,
    name: &str,
    org_id: &str,
    token: &str,
    now: DateTime<Utc>,
) -> Result<Option<SsoDomainRow>, QueryError> {
    let row = client
        .query_opt(
            "insert into ee_sso_domains (domain, org_id, token, created_at) \
             values ($1, $2, $3, $4) on conflict (domain) do nothing \
             returning domain, org_id, token, verified_at, last_checked_at, last_error, created_at",
            &[&name, &org_id, &token, &now],
        )
        .await?;
    Ok(row.as_ref().map(domain))
}

pub async fn delete_sso_domain(
    client: &Client,
    name: &str,
    org_id: &str,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from ee_sso_domains where domain = $1 and org_id = $2",
            &[&name, &org_id],
        )
        .await?)
}

/// Writes one domain check's result (`verifiedAt`, `lastCheckedAt`, `lastError`).
pub async fn update_sso_domain_check(
    client: &Client,
    name: &str,
    org_id: &str,
    verified_at: Option<DateTime<Utc>>,
    last_checked_at: DateTime<Utc>,
    last_error: Option<&str>,
) -> Result<Option<SsoDomainRow>, QueryError> {
    let row = client
        .query_opt(
            "update ee_sso_domains set verified_at = $3, last_checked_at = $4, last_error = $5 \
             where domain = $1 and org_id = $2 \
             returning domain, org_id, token, verified_at, last_checked_at, last_error, created_at",
            &[&name, &org_id, &verified_at, &last_checked_at, &last_error],
        )
        .await?;
    Ok(row.as_ref().map(domain))
}

/// The organization that verified this domain (`orgForEmail`).
pub async fn org_for_verified_domain(
    client: &Client,
    name: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select org_id from ee_sso_domains \
             where domain = $1 and verified_at is not null limit 1",
            &[&name],
        )
        .await?;
    Ok(row.map(|row| row.get("org_id")))
}

// ---- Sign-in state (`ee_sso_requests`) --------------------------------------------------------

/// Stores a state row; an id already in flight is left alone (`onConflictDoNothing`).
pub async fn insert_sso_request(
    client: &Client,
    id: &str,
    connection_id: &str,
    value: &str,
    return_to: Option<&str>,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<SsoRequestRow>, QueryError> {
    let row = client
        .query_opt(
            "insert into ee_sso_requests (id, connection_id, value, return_to, expires_at, created_at) \
             values ($1, $2, $3, $4, $5, $6) on conflict (id) do nothing \
             returning id, connection_id, value, return_to, expires_at",
            &[&id, &connection_id, &value, &return_to, &expires_at, &now],
        )
        .await?;
    Ok(row.as_ref().map(request))
}

/// Consumes a state row: single use, even when the sign-in then fails (`takeState`).
pub async fn take_sso_request(
    client: &Client,
    id: &str,
    connection_id: &str,
) -> Result<Option<SsoRequestRow>, QueryError> {
    let row = client
        .query_opt(
            "delete from ee_sso_requests where id = $1 and connection_id = $2 \
             returning id, connection_id, value, return_to, expires_at",
            &[&id, &connection_id],
        )
        .await?;
    Ok(row.as_ref().map(request))
}

/// Records a consumed SAML assertion id; `false` when this connection already saw it (a replay).
/// The row may be pruned after `expires_at` (the assertion's last `NotOnOrAfter` + skew).
pub async fn insert_saml_assertion(
    client: &Client,
    connection_id: &str,
    assertion_id: &str,
    expires_at: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "insert into ee_saml_assertions (connection_id, assertion_id, expires_at) \
             values ($1, $2, $3) on conflict (connection_id, assertion_id) do nothing \
             returning assertion_id",
            &[&connection_id, &assertion_id, &expires_at],
        )
        .await?;
    Ok(row.is_some())
}

// ---- SSO sessions -----------------------------------------------------------------------------

/// Records that a dashboard session began with this organization's single sign-on.
pub async fn insert_sso_session(
    client: &Client,
    session_id: &str,
    org_id: &str,
    connection_id: &str,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into ee_sso_sessions (session_id, org_id, connection_id, user_id, created_at) \
             values ($1, $2, $3, $4, $5) on conflict (session_id) do nothing",
            &[&session_id, &org_id, &connection_id, &user_id, &now],
        )
        .await?;
    Ok(())
}

// ---- Accounts and memberships (`ee/server/provision.ts`) --------------------------------------

/// The organization that verified this address's domain, if any (`orgForEmail`).
pub async fn org_for_email(client: &Client, email: &str) -> Result<Option<String>, QueryError> {
    let email = email.trim().to_lowercase();
    let Some((_, domain)) = email.split_once('@') else {
        return Ok(None);
    };
    if domain.is_empty() {
        return Ok(None);
    }
    org_for_verified_domain(client, domain).await
}

/// Whether the organization verified this address's domain (`domainVerifiedFor`).
pub async fn domain_verified_for(
    client: &Client,
    org_id: &str,
    email: &str,
) -> Result<bool, QueryError> {
    Ok(org_for_email(client, email).await?.as_deref() == Some(org_id))
}

/// An account by address, with the provisioning columns.
pub async fn account_by_email(
    client: &Client,
    email: &str,
) -> Result<Option<AccountRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, email, name, password_hash, email_verified_at from users \
             where email = $1 limit 1",
            &[&email],
        )
        .await?;
    Ok(row.as_ref().map(account))
}

/// The account and whether this call created it (`ensureUser`).
pub struct EnsuredUser {
    pub id: String,
    pub created: bool,
}

/// The account for an address, created without a password when there is none (`ensureUser`).
///
/// An existing account whose address was never verified may have been registered in advance by
/// someone else: that person never proved they read the inbox, so its password and sessions end
/// before the real owner signs in, unless they are an active owner or admin of `org_id` (the
/// organization's own admins put them there, and a self-hosted server's first account is never
/// verified).
pub async fn ensure_user(
    client: &Client,
    new_id: &str,
    email: &str,
    name: Option<&str>,
    now: DateTime<Utc>,
    org_id: &str,
) -> Result<EnsuredUser, QueryError> {
    let email = email.trim().to_lowercase();
    if let Some(found) = account_by_email(client, &email).await? {
        if found.email_verified_at.is_none() {
            let trusted = client
                .query_opt(
                    "select role, active from ee_org_members where org_id = $1 and user_id = $2 \
                     limit 1",
                    &[&org_id, &found.id],
                )
                .await?
                .is_some_and(|row| {
                    let active: bool = row.get("active");
                    let role: String = row.get("role");
                    active && (role == "owner" || role == "admin")
                });
            if trusted {
                client
                    .execute(
                        "update users set email_verified_at = $2 where id = $1",
                        &[&found.id, &now],
                    )
                    .await?;
            } else {
                client
                    .execute(
                        "update users set email_verified_at = $2, password_hash = null where id = $1",
                        &[&found.id, &now],
                    )
                    .await?;
                client
                    .execute("delete from sessions where user_id = $1", &[&found.id])
                    .await?;
            }
        }
        if found.name.is_none()
            && let Some(name) = name
        {
            client
                .execute(
                    "update users set name = $2 where id = $1",
                    &[&found.id, &name],
                )
                .await?;
        }
        return Ok(EnsuredUser {
            id: found.id,
            created: false,
        });
    }
    let inserted = client
        .query_opt(
            "insert into users (id, email, name, password_hash, email_verified_at) \
             values ($1, $2, $3, null, $4) on conflict do nothing returning id",
            &[&new_id, &email, &name, &now],
        )
        .await?;
    if let Some(row) = inserted {
        return Ok(EnsuredUser {
            id: row.get("id"),
            created: true,
        });
    }
    // Another request created it first.
    let again =
        account_by_email(client, &email)
            .await?
            .ok_or_else(|| QueryError::Unrepresentable {
                table: "users",
                column: "email",
                value: email.clone(),
            })?;
    Ok(EnsuredUser {
        id: again.id,
        created: false,
    })
}

/// Makes the account an active organization member, records the identity provider's groups, and
/// re-applies the role mappings (`ensureOrgMember`).
pub async fn ensure_org_member(
    client: &Client,
    org_id: &str,
    user_id: &str,
    source: &str,
    sso_groups: Option<&[String]>,
    now: Option<DateTime<Utc>>,
) -> Result<(), QueryError> {
    let groups: Option<Vec<String>> = sso_groups.map(|groups| {
        groups
            .iter()
            .map(|group| group.trim().to_owned())
            .filter(|group| !group.is_empty())
            .take(200)
            .collect()
    });
    let existing = client
        .query_opt(
            "select active from ee_org_members where org_id = $1 and user_id = $2 limit 1",
            &[&org_id, &user_id],
        )
        .await?;
    match existing {
        None => {
            let groups = groups.unwrap_or_default();
            client
                .execute(
                    "insert into ee_org_members \
                     (org_id, user_id, role, source, active, sso_groups, last_sso_at) \
                     values ($1, $2, 'member', $3, true, $4, $5) \
                     on conflict (org_id, user_id) do nothing",
                    &[&org_id, &user_id, &source, &groups, &now],
                )
                .await?;
        }
        Some(row) => {
            let active: bool = row.get("active");
            let reactivate = source == "scim" && !active;
            let has_groups = groups.is_some();
            if reactivate || has_groups {
                let groups = groups.unwrap_or_default();
                client
                    .execute(
                        "update ee_org_members set \
                         active = case when $3 then true else active end, \
                         sso_groups = case when $4 then $5 else sso_groups end, \
                         last_sso_at = case when $4 then $6 else last_sso_at end \
                         where org_id = $1 and user_id = $2",
                        &[&org_id, &user_id, &reactivate, &has_groups, &groups, &now],
                    )
                    .await?;
            }
        }
    }
    crate::ee::reconcile_member(client, org_id, user_id).await?;
    Ok(())
}

/// Deprovisioning (`active: false` or DELETE): the person loses every membership in the
/// organization's projects and every session at once. The account and the audit history stay.
pub async fn deprovision(client: &Client, org_id: &str, user_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update ee_org_members set active = false where org_id = $1 and user_id = $2",
            &[&org_id, &user_id],
        )
        .await?;
    crate::ee::reconcile_member(client, org_id, user_id).await?;
    end_sessions(client, user_id).await?;
    Ok(())
}

/// `endSessions`: every dashboard session of the account, SSO bookkeeping included.
pub async fn end_sessions(client: &Client, user_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "delete from ee_sso_sessions where user_id = $1",
            &[&user_id],
        )
        .await?;
    client
        .execute("delete from sessions where user_id = $1", &[&user_id])
        .await?;
    Ok(())
}

/// The person's organization role and whether they are active (`guardLastOwner` reads it).
pub async fn member_role(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<Option<(String, bool)>, QueryError> {
    let row = client
        .query_opt(
            "select role, active from ee_org_members where org_id = $1 and user_id = $2 limit 1",
            &[&org_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("role"), row.get("active"))))
}

/// How many active owners the organization has (`guardLastOwner`).
pub async fn active_owner_count(client: &Client, org_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from ee_org_members \
             where org_id = $1 and role = 'owner' and active = true",
            &[&org_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// An address's account on a verified domain, for the sign-in checks: the account and its
/// membership rows are read separately by the routes.
pub async fn account_and_member(
    client: &Client,
    org_id: &str,
    email: &str,
) -> Result<(Option<AccountRow>, Option<crate::ee::OrgMemberRow>), QueryError> {
    let account = account_by_email(client, email).await?;
    let member = match &account {
        Some(account) => crate::ee::member_row(client, org_id, &account.id).await?,
        None => None,
    };
    Ok((account, member))
}

/// The organization's members whose groups changed, by account id (`reconcileScimUsers` collects
/// SCIM user ids; the SCIM module resolves them before calling this).
pub async fn reconcile_accounts(
    client: &Client,
    org_id: &str,
    user_ids: &[String],
) -> Result<usize, QueryError> {
    let mut changed = 0usize;
    for user_id in user_ids {
        changed += crate::ee::reconcile_member(client, org_id, user_id).await?;
    }
    Ok(changed)
}

/// Groups a person is in, as role mappings match them (the `ee::groups_of` port is shared by SCIM).
pub async fn groups_by_user(
    client: &Client,
    org_id: &str,
    user_ids: &[String],
) -> Result<BTreeMap<String, Vec<String>>, QueryError> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if user_ids.is_empty() {
        return Ok(out);
    }
    let rows = client
        .query(
            "select u.user_id, g.display_key from ee_scim_group_members m \
             join ee_scim_groups g on g.id = m.group_id \
             join ee_scim_users u on u.id = m.scim_user_id \
             where u.org_id = $1 and u.user_id = any($2) and u.active = true \
             order by g.display_key",
            &[&org_id, &user_ids],
        )
        .await?;
    for row in &rows {
        out.entry(row.get("user_id"))
            .or_default()
            .push(row.get("display_key"));
    }
    Ok(out)
}
/// The organization whose verified domain this is, with its name and enforced-SSO flag
/// (`ssoPasswordPolicy`).
pub async fn enforced_org_for_domain(
    client: &Client,
    domain: &str,
) -> Result<Option<(String, String, bool)>, QueryError> {
    let row = client
        .query_opt(
            "select o.id, o.name, o.sso_enforced from ee_sso_domains d \
             join ee_organizations o on o.id = d.org_id \
             where d.domain = $1 and d.verified_at is not null limit 1",
            &[&domain],
        )
        .await?;
    Ok(row.map(|row| (row.get("id"), row.get("name"), row.get("sso_enforced"))))
}

/// Whether this address is an active owner of the organization (break-glass for required SSO).
pub async fn is_active_owner(
    client: &Client,
    org_id: &str,
    email: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select 1 from users u join ee_org_members m on m.user_id = u.id \
             where u.email = $1 and m.org_id = $2 and m.role = 'owner' and m.active = true limit 1",
            &[&email, &org_id],
        )
        .await?;
    Ok(row.is_some())
}
