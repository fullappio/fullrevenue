//! Reads and writes behind the project Auth routes (`routes/v2/auth.ts`): `projects.auth_settings`,
//! `auth_providers`, their `identity_links` and the sign-in sessions a delete ends.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/auth.ts` (settings, providers, identities);
//! - `apps/server/src/services/identity/sessions.ts` (`revokeSessions`);
//! - `apps/server/src/services/auth.ts` (`issueSubscriberToken`, the subscriber token routes);
//! - `packages/db/src/schema.ts` (`projects.auth_settings`, `auth_providers`, `identity_links`,
//!   `identity_sessions`, `subscriber_tokens`).
//!
//! Rows are the database shape; `fr-api`'s `project_auth` module maps them onto the v2 JSON
//! (`auth_settings`, `auth_provider`, `auth_identity`, `authentication`).

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Param;
/// The `projects.auth_settings` document, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthSettings {
    pub enabled: bool,
    pub allow_anonymous: bool,
}

/// `projects.auth_settings` for one project (`GET …/auth/settings`).
pub async fn auth_settings(
    client: &Client,
    project_id: &str,
) -> Result<Option<AuthSettings>, QueryError> {
    let row = client
        .query_opt(
            "select auth_settings from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| {
        let settings: Option<Value> = row.get("auth_settings");
        let object = settings.as_ref().and_then(Value::as_object);
        AuthSettings {
            enabled: object
                .and_then(|object| object.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            allow_anonymous: object
                .and_then(|object| object.get("allow_anonymous"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }))
}

/// `db.update(schema.projects).set({ authSettings })`: the merged document is stored whole.
pub async fn update_auth_settings(
    client: &Client,
    project_id: &str,
    settings: &AuthSettings,
) -> Result<(), QueryError> {
    let document = serde_json::json!({
        "enabled": settings.enabled,
        "allow_anonymous": settings.allow_anonymous,
    });
    client
        .execute(
            "update projects set auth_settings = $1 where id = $2",
            &[&document, &project_id],
        )
        .await?;
    Ok(())
}

/// One row of `auth_providers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProviderRow {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub name: String,
    pub issuer: String,
    pub audiences: Vec<String>,
    pub jwks_url: Option<String>,
    pub firebase_project_id: Option<String>,
    pub app_user_id_claim: String,
    pub app_user_id_prefix: String,
    pub enabled: bool,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const PROVIDER_COLUMNS: &str = "id, project_id, kind, name, issuer, audiences, jwks_url, \
                                firebase_project_id, app_user_id_claim, app_user_id_prefix, \
                                enabled, updated_at, created_at";

fn provider_row(row: &Row) -> AuthProviderRow {
    AuthProviderRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        name: row.get("name"),
        issuer: row.get("issuer"),
        audiences: row.get("audiences"),
        jwks_url: row.get("jwks_url"),
        firebase_project_id: row.get("firebase_project_id"),
        app_user_id_claim: row.get("app_user_id_claim"),
        app_user_id_prefix: row.get("app_user_id_prefix"),
        enabled: row.get("enabled"),
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    }
}

/// `GET …/auth/providers`: every provider of the project, in creation order.
pub async fn providers(
    client: &Client,
    project_id: &str,
) -> Result<Vec<AuthProviderRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {PROVIDER_COLUMNS} from auth_providers where project_id = $1 \
                 order by created_at, id"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(provider_row).collect())
}

/// The provider count (`MAX_PROVIDERS` check on create).
pub async fn provider_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint as n from auth_providers where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// `findProvider`: one provider of the project, or `None`.
pub async fn provider(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<AuthProviderRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {PROVIDER_COLUMNS} from auth_providers \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(provider_row))
}

/// The columns `POST …/providers` writes (`columns(kind, body)` in the TypeScript).
#[derive(Debug, Clone)]
pub struct NewProvider<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub issuer: &'a str,
    pub audiences: &'a [String],
    pub jwks_url: Option<&'a str>,
    pub firebase_project_id: Option<&'a str>,
    pub app_user_id_claim: &'a str,
    pub app_user_id_prefix: &'a str,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `db.insert(schema.authProviders).values({…}).returning()`.
pub async fn insert_provider(
    client: &Client,
    provider: &NewProvider<'_>,
) -> Result<AuthProviderRow, QueryError> {
    let audiences: Vec<String> = provider.audiences.to_vec();
    let row = client
        .query_one(
            &format!(
                "insert into auth_providers (id, project_id, kind, name, issuer, audiences, \
                 jwks_url, firebase_project_id, app_user_id_claim, app_user_id_prefix, enabled, \
                 created_at, updated_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 returning {PROVIDER_COLUMNS}"
            ),
            &[
                &provider.id,
                &provider.project_id,
                &provider.kind,
                &provider.name,
                &provider.issuer,
                &audiences,
                &provider.jwks_url,
                &provider.firebase_project_id,
                &provider.app_user_id_claim,
                &provider.app_user_id_prefix,
                &provider.enabled,
                &provider.created_at,
                &provider.updated_at,
            ],
        )
        .await?;
    Ok(provider_row(&row))
}

/// The columns `POST …/providers/{id}` may touch; `None` keeps the stored value.
#[derive(Debug, Clone, Default)]
pub struct ProviderUpdate<'a> {
    pub name: Option<&'a str>,
    pub issuer: Option<&'a str>,
    pub audiences: Option<&'a [String]>,
    pub jwks_url: Option<Option<&'a str>>,
    pub firebase_project_id: Option<Option<&'a str>>,
    pub app_user_id_claim: Option<&'a str>,
    pub app_user_id_prefix: Option<&'a str>,
    pub enabled: Option<bool>,
    pub updated_at: DateTime<Utc>,
}

/// `db.update(schema.authProviders).set({…}).returning()`.
pub async fn update_provider(
    client: &Client,
    id: &str,
    update: &ProviderUpdate<'_>,
) -> Result<Option<AuthProviderRow>, QueryError> {
    let audiences: Option<Vec<String>> = update.audiences.map(<[String]>::to_vec);
    let audiences: Option<&Vec<String>> = audiences.as_ref();
    let name = update.name;
    let issuer = update.issuer;
    let jwks_url = update.jwks_url;
    let firebase_project_id = update.firebase_project_id;
    let app_user_id_claim = update.app_user_id_claim;
    let app_user_id_prefix = update.app_user_id_prefix;
    let enabled = update.enabled;
    let updated_at = update.updated_at;

    let mut sets: Vec<String> = Vec::new();
    let mut params: Vec<&dyn Param> = Vec::new();
    if name.is_some() {
        params.push(&name);
        sets.push(format!("name = ${}", params.len()));
    }
    if issuer.is_some() {
        params.push(&issuer);
        sets.push(format!("issuer = ${}", params.len()));
    }
    if audiences.is_some() {
        params.push(&audiences);
        sets.push(format!("audiences = ${}", params.len()));
    }
    if let Some(url) = jwks_url.as_ref() {
        params.push(url);
        sets.push(format!("jwks_url = ${}", params.len()));
    }
    if let Some(project) = firebase_project_id.as_ref() {
        params.push(project);
        sets.push(format!("firebase_project_id = ${}", params.len()));
    }
    if app_user_id_claim.is_some() {
        params.push(&app_user_id_claim);
        sets.push(format!("app_user_id_claim = ${}", params.len()));
    }
    if app_user_id_prefix.is_some() {
        params.push(&app_user_id_prefix);
        sets.push(format!("app_user_id_prefix = ${}", params.len()));
    }
    if enabled.is_some() {
        params.push(&enabled);
        sets.push(format!("enabled = ${}", params.len()));
    }
    params.push(&updated_at);
    sets.push(format!("updated_at = ${}", params.len()));
    params.push(&id);
    let id_param = params.len();
    let row = client
        .query_opt(
            &format!(
                "update auth_providers set {} where id = ${id_param} returning {PROVIDER_COLUMNS}",
                sets.join(", ")
            ),
            &params,
        )
        .await?;
    Ok(row.as_ref().map(provider_row))
}

/// `revokeSessions(db, projectId, { providerId })`: every sign-in session of the provider goes, and
/// the subscriber tokens they issued with it (the foreign key cascades).
pub async fn revoke_sessions_for_provider(
    client: &Client,
    project_id: &str,
    provider_id: &str,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from identity_sessions where project_id = $1 and provider_id = $2",
            &[&project_id, &provider_id],
        )
        .await?)
}

/// `DELETE …/providers/{id}`: its links and sessions go with it (the foreign keys cascade).
pub async fn delete_provider(client: &Client, id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from auth_providers where id = $1", &[&id])
        .await?)
}

// ---- Identities -----------------------------------------------------------------------------

/// One row of `identity_links`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityLinkRow {
    pub project_id: String,
    pub provider_id: String,
    pub subject: String,
    pub app_user_id: String,
    pub logins: i32,
    pub last_login_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const LINK_COLUMNS: &str =
    "project_id, provider_id, subject, app_user_id, logins, last_login_at, created_at";

fn link_row(row: &Row) -> IdentityLinkRow {
    IdentityLinkRow {
        project_id: row.get("project_id"),
        provider_id: row.get("provider_id"),
        subject: row.get("subject"),
        app_user_id: row.get("app_user_id"),
        logins: row.get("logins"),
        last_login_at: row.get("last_login_at"),
        created_at: row.get("created_at"),
    }
}

/// The identity list's validated filters (`?provider_id=&subject=&app_user_id=`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdentityFilter<'a> {
    pub provider_id: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub app_user_id: Option<&'a str>,
}

/// The `starting_after` row: the keyset is `(last_login_at, provider_id, subject)` descending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityCursor {
    pub last_login_at: DateTime<Utc>,
    pub provider_id: String,
    pub subject: String,
}

/// `GET …/auth/identities`, one page: newest sign-in first.
pub async fn identities(
    client: &Client,
    project_id: &str,
    filter: IdentityFilter<'_>,
    after: Option<&IdentityCursor>,
    limit: usize,
) -> Result<Vec<IdentityLinkRow>, QueryError> {
    let mut params: Vec<&dyn Param> = vec![&project_id];
    let mut conds = vec!["project_id = $1".to_owned()];
    if filter.provider_id.is_some() {
        params.push(&filter.provider_id);
        conds.push(format!("provider_id = ${}", params.len()));
    }
    if filter.subject.is_some() {
        params.push(&filter.subject);
        conds.push(format!("subject = ${}", params.len()));
    }
    if filter.app_user_id.is_some() {
        params.push(&filter.app_user_id);
        conds.push(format!("app_user_id = ${}", params.len()));
    }
    let after_at = after.map(|cursor| cursor.last_login_at);
    let after_provider = after.map(|cursor| cursor.provider_id.as_str());
    let after_subject = after.map(|cursor| cursor.subject.as_str());
    if after.is_some() {
        params.push(&after_at);
        let at = params.len();
        params.push(&after_provider);
        let provider = params.len();
        params.push(&after_subject);
        let subject = params.len();
        conds.push(format!(
            "(last_login_at, provider_id, subject) < (${at}, ${provider}, ${subject})"
        ));
    }
    let limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    params.push(&limit);
    let sql = format!(
        "select {LINK_COLUMNS} from identity_links where {} \
         order by last_login_at desc, provider_id desc, subject desc limit ${}",
        conds.join(" and "),
        params.len()
    );
    let rows = client.query(&sql, &params).await?;
    Ok(rows.iter().map(link_row).collect())
}

/// The identity cursor row, or `None` when it is not an identity of the project.
pub async fn identity_cursor(
    client: &Client,
    project_id: &str,
    provider_id: &str,
    subject: &str,
) -> Result<Option<IdentityCursor>, QueryError> {
    let row = client
        .query_opt(
            "select last_login_at, provider_id, subject from identity_links \
             where project_id = $1 and provider_id = $2 and subject = $3 limit 1",
            &[&project_id, &provider_id, &subject],
        )
        .await?;
    Ok(row.map(|row| IdentityCursor {
        last_login_at: row.get("last_login_at"),
        provider_id: row.get("provider_id"),
        subject: row.get("subject"),
    }))
}

/// One identity of the project, or `None`.
pub async fn identity(
    client: &Client,
    project_id: &str,
    provider_id: &str,
    subject: &str,
) -> Result<Option<IdentityLinkRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {LINK_COLUMNS} from identity_links \
                 where project_id = $1 and provider_id = $2 and subject = $3 limit 1"
            ),
            &[&project_id, &provider_id, &subject],
        )
        .await?;
    Ok(row.as_ref().map(link_row))
}

/// `revokeSessions(db, projectId, { providerId, subjects })`: the sign-in sessions of these
/// identities go.
pub async fn revoke_sessions_for_subjects(
    client: &Client,
    project_id: &str,
    provider_id: &str,
    subjects: &[String],
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from identity_sessions where project_id = $1 and provider_id = $2 \
             and subject = any($3)",
            &[&project_id, &provider_id, &subjects],
        )
        .await?)
}

/// `DELETE …/identities/{provider_id}/{subject}`: the link goes.
pub async fn delete_identity(
    client: &Client,
    provider_id: &str,
    subject: &str,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from identity_links where provider_id = $1 and subject = $2",
            &[&provider_id, &subject],
        )
        .await?)
}

/// `signIn`'s link insert: a new identity, or nothing when a concurrent sign-in added it first.
#[allow(clippy::too_many_arguments)]
pub async fn insert_link(
    client: &Client,
    project_id: &str,
    provider_id: &str,
    subject: &str,
    app_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into identity_links (project_id, provider_id, subject, app_user_id, \
             last_login_at, created_at) values ($1, $2, $3, $4, $5, $5) on conflict do nothing",
            &[&project_id, &provider_id, &subject, &app_user_id, &now],
        )
        .await?;
    Ok(())
}

/// `signIn`'s link update: `last_login_at` moves and `logins` counts one more.
pub async fn touch_link_login(
    client: &Client,
    provider_id: &str,
    subject: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update identity_links set last_login_at = $3, logins = logins + 1 \
             where provider_id = $1 and subject = $2",
            &[&provider_id, &subject, &now],
        )
        .await?;
    Ok(())
}

/// One identity by provider and subject, for the test-token route's `linked` answer.
pub async fn link_for_subject(
    client: &Client,
    provider_id: &str,
    subject: &str,
) -> Result<Option<IdentityLinkRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {LINK_COLUMNS} from identity_links \
                 where provider_id = $1 and subject = $2 limit 1"
            ),
            &[&provider_id, &subject],
        )
        .await?;
    Ok(row.as_ref().map(link_row))
}

// ---- Subscriber tokens ----------------------------------------------------------------------

/// `issueSubscriberToken`: a fresh `frat_` token, stored by hash with the hour it lives. Returns
/// the plaintext (answered once) and its expiry.
pub async fn issue_subscriber_token(
    client: &Client,
    project_id: &str,
    app_id: &str,
    app_user_id: &str,
    token: &str,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let hash = crate::models::sha256_hex(token);
    client
        .execute(
            "insert into subscriber_tokens (hash, project_id, app_id, app_user_id, expires_at, \
             created_at) values ($1, $2, $3, $4, $5, $6)",
            &[&hash, &project_id, &app_id, &app_user_id, &expires_at, &now],
        )
        .await?;
    // Expired tokens are only kept long enough to answer "expired" instead of "unknown".
    let cutoff = now - chrono::Duration::hours(24);
    client
        .execute(
            "delete from subscriber_tokens where expires_at < $1",
            &[&cutoff],
        )
        .await?;
    Ok(())
}
