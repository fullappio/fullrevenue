//! Rows and queries behind the account endpoints of `apps/server/src/routes/auth.ts` and
//! `routes/account.ts`.
//!
//! Sources, ported literally:
//! - `services/account-email.ts` (`issueToken`, `checkToken`, `consumeToken`, `retireTokens`);
//! - `services/account.ts` (`checkSecondFactor`'s step write, `replaceRecoveryCodes`);
//! - `services/sessions.ts` (`publicSessionId`, `createSession`, `sessionUser`);
//! - `services/members.ts` (`inviteByToken`, `acceptInvite`, `createInvite`);
//! - `services/account-notifications.ts` (the unsubscribe column map);
//! - `routes/account.ts` (sessions, notification prefs, Stripe accounts, the account list).
//!
//! Every function takes a [`Client`]: the handler owns the connection and drops it before answering.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::auth::{UserRow, user_from_row};
use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Param;
use crate::db::{Statement, Value as DbValue};
/// One row of `auth_tokens`, with the columns a link check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRow {
    pub hash: String,
    pub kind: String,
    pub user_id: String,
    pub email: String,
    pub new_email: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
}

fn token_from_row(row: &Row) -> TokenRow {
    TokenRow {
        hash: row.get("hash"),
        kind: row.get("kind"),
        user_id: row.get("user_id"),
        email: row.get("email"),
        new_email: row.get("new_email"),
        expires_at: row.get("expires_at"),
        used_at: row.get("used_at"),
    }
}

/// Why a link does not work, in `checkToken`'s order: unknown, used, another address, expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenProblem {
    Invalid,
    Expired,
    Used,
}

#[derive(Debug)]
pub struct TokenChecked {
    pub row: TokenRow,
    pub user: UserRow,
}

/// `issueToken`: only the SHA-256 of the browser's token is stored.
#[allow(clippy::too_many_arguments)]
pub async fn insert_token(
    client: &Client,
    hash: &str,
    kind: &str,
    user_id: &str,
    email: &str,
    new_email: Option<&str>,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into auth_tokens (hash, kind, user_id, email, new_email, expires_at, used_at, \
             created_at) values ($1, $2, $3, $4, $5, $6, null, $7)",
            &[
                &hash,
                &kind,
                &user_id,
                &email,
                &new_email,
                &expires_at,
                &now,
            ],
        )
        .await?;
    Ok(())
}

/// `checkToken`: the token must match the kind, be unused and unexpired, and still name the
/// account's email.
pub async fn check_token(
    client: &Client,
    kind: &str,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Result<TokenChecked, TokenProblem>, QueryError> {
    let row = client
        .query_opt(
            "select t.hash, t.kind, t.user_id, t.email, t.new_email, t.expires_at, t.used_at, \
             u.* from auth_tokens t inner join users u on u.id = t.user_id \
             where t.hash = $1 and t.kind = $2 limit 1",
            &[&hash, &kind],
        )
        .await?;
    let Some(row) = row else {
        return Ok(Err(TokenProblem::Invalid));
    };
    let token = token_from_row(&row);
    if token.used_at.is_some() {
        return Ok(Err(TokenProblem::Used));
    }
    let user = user_from_row(&row);
    if token.email != user.email {
        return Ok(Err(TokenProblem::Invalid));
    }
    if token.expires_at <= now {
        return Ok(Err(TokenProblem::Expired));
    }
    Ok(Ok(TokenChecked { row: token, user }))
}

/// `consumeToken`: marks the link used only if nobody used it first.
pub async fn consume_token(
    client: &Client,
    kind: &str,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Result<TokenChecked, TokenProblem>, QueryError> {
    let checked = check_token(client, kind, hash, now).await?;
    let Ok(checked) = checked else {
        return Ok(checked);
    };
    let updated = client
        .execute(
            "update auth_tokens set used_at = $1 where hash = $2 and used_at is null \
             and expires_at > $3",
            &[&now, &hash, &now],
        )
        .await?;
    if updated == 0 {
        return Ok(Err(TokenProblem::Used));
    }
    Ok(Ok(checked))
}

/// `retireTokens`: every other open link of the same kind stops working.
pub async fn retire_tokens(
    client: &Client,
    kind: &str,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "update auth_tokens set used_at = $1 where user_id = $2 and kind = $3 \
             and used_at is null",
            &[&now, &user_id, &kind],
        )
        .await?)
}

/// A session row as `GET /auth/sessions` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub method: String,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

/// The unexpired sessions of a user, newest activity first.
pub async fn sessions_for_user(
    client: &Client,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<SessionRow>, QueryError> {
    let rows = client
        .query(
            "select id, method, user_agent, ip, created_at, last_seen_at, expires_at \
             from sessions where user_id = $1 and expires_at > $2 \
             order by last_seen_at desc nulls last",
            &[&user_id, &now],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SessionRow {
            id: row.get("id"),
            method: row.get("method"),
            user_agent: row.get("user_agent"),
            ip: row.get("ip"),
            created_at: row.get("created_at"),
            last_seen_at: row.get("last_seen_at"),
            expires_at: row.get("expires_at"),
        })
        .collect())
}

/// Deletes one session of the user, returning whether it existed.
pub async fn delete_session_of_user(
    client: &Client,
    user_id: &str,
    session_id: &str,
) -> Result<bool, QueryError> {
    Ok(client
        .execute(
            "delete from sessions where id = $1 and user_id = $2",
            &[&session_id, &user_id],
        )
        .await?
        > 0)
}

/// `revoke_others`: every session of the user but the one making the request.
pub async fn delete_other_sessions(
    client: &Client,
    user_id: &str,
    keep: &str,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from sessions where user_id = $1 and id <> $2",
            &[&user_id, &keep],
        )
        .await?)
}

// ---- Two-factor ---------------------------------------------------------------------------

/// Writes a sealed pending secret and turns the second factor off until its first code.
pub async fn set_pending_totp(
    client: &Client,
    user_id: &str,
    sealed: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update users set totp_secret = $1, totp_enabled_at = null, totp_last_step = null \
             where id = $2",
            &[&sealed, &user_id],
        )
        .await?;
    Ok(())
}

/// Turns two-factor on (`totpEnabledAt = now`).
pub async fn enable_totp(
    client: &Client,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update users set totp_enabled_at = $1 where id = $2",
            &[&now, &user_id],
        )
        .await?;
    Ok(())
}

/// Turns two-factor off: the secret, its timestamp and the last accepted step are cleared.
pub async fn clear_totp(client: &Client, user_id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update users set totp_secret = null, totp_enabled_at = null, totp_last_step = null \
             where id = $1",
            &[&user_id],
        )
        .await?;
    Ok(())
}

/// The conditional step write of `checkSecondFactor`: it only succeeds for a later step, so two
/// racing requests get one success.
pub async fn set_totp_step(client: &Client, user_id: &str, step: i64) -> Result<bool, QueryError> {
    Ok(client
        .execute(
            "update users set totp_last_step = $1 where id = $2 \
             and (totp_last_step is null or totp_last_step < $1)",
            &[&step, &user_id],
        )
        .await?
        > 0)
}

/// Marks one unused recovery code used; `false` when it was not one of the user's.
pub async fn use_recovery_code(
    client: &Client,
    user_id: &str,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    Ok(client
        .execute(
            "update two_factor_recovery_codes set used_at = $1 \
             where user_id = $2 and hash = $3 and used_at is null",
            &[&now, &user_id, &hash],
        )
        .await?
        > 0)
}

/// `replaceRecoveryCodes`: every earlier code stops working, then the new hashes are stored.
///
/// One [`Executor::batch`]: the deletes and inserts belong to one change, and an interrupted
/// loop would leave the account with fewer codes than it was shown.
pub async fn replace_recovery_codes(
    client: &Client,
    user_id: &str,
    hashes: &[String],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let mut statements: Vec<Statement> = Vec::with_capacity(hashes.len() + 1);
    statements.push(Statement::new(
        "delete from two_factor_recovery_codes where user_id = $1",
        [DbValue::Text(user_id.to_owned())],
    ));
    for hash in hashes {
        statements.push(Statement::new(
            "insert into two_factor_recovery_codes (user_id, hash, used_at, created_at) \
             values ($1, $2, null, $3)",
            [
                DbValue::Text(user_id.to_owned()),
                DbValue::Text(hash.clone()),
                DbValue::Timestamp(now),
            ],
        ));
    }
    client.batch(&statements).await?;
    Ok(())
}

/// Deletes every recovery code of the user (two-factor turned off).
pub async fn delete_recovery_codes(client: &Client, user_id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from two_factor_recovery_codes where user_id = $1",
            &[&user_id],
        )
        .await?)
}

// ---- Users ---------------------------------------------------------------------------------

/// One value of a `users` patch. `Text(None)` writes SQL NULL; a missing field is absent from the
/// slice instead.
#[derive(Debug, Clone, PartialEq)]
pub enum UserField {
    Text(Option<String>),
    Boolean(bool),
    Integer(i32),
    Timestamp(Option<DateTime<Utc>>),
    BigInt(Option<i64>),
}

/// The columns `update_user_fields` may write. Never caller-supplied: the handler only names these.
pub const USER_FIELD_COLUMNS: &[&str] = &[
    "email",
    "name",
    "password_hash",
    "email_verified_at",
    "alert_emails",
    "integration_alert_emails",
    "insights_emails",
    "product_emails",
    "theme",
    "tint",
    "week_start",
    "display_currency",
    "time_zone",
    "journey_path",
    "password_changed_at",
    "totp_secret",
    "totp_enabled_at",
    "totp_last_step",
];

/// A partial `users` update, returning the updated row (`returning()` in the TypeScript).
pub async fn update_user_fields(
    client: &Client,
    user_id: &str,
    fields: &[(&str, UserField)],
) -> Result<Option<UserRow>, QueryError> {
    if fields.is_empty() {
        let row = client
            .query_opt(
                "select id, email, name, password_hash, plan, email_verified_at, \
                 alert_emails, integration_alert_emails, insights_emails, product_emails, theme, \
                 tint, week_start, display_currency, totp_secret, totp_enabled_at, \
                 totp_last_step, password_changed_at, created_at, time_zone, journey_path \
                 from users where id = $1",
                &[&user_id],
            )
            .await?;
        return Ok(row.as_ref().map(user_from_row));
    }
    let mut sets = Vec::with_capacity(fields.len());
    let mut values: Vec<Box<dyn Param>> = Vec::new();
    for (offset, (column, value)) in fields.iter().enumerate() {
        assert!(
            USER_FIELD_COLUMNS.contains(column),
            "unknown users column {column}"
        );
        let index = offset + 2;
        sets.push(format!("{column} = ${index}"));
        match value {
            UserField::Text(text) => values.push(Box::new(text.clone())),
            UserField::Boolean(boolean) => values.push(Box::new(*boolean)),
            UserField::Integer(integer) => values.push(Box::new(*integer)),
            UserField::Timestamp(timestamp) => values.push(Box::new(*timestamp)),
            UserField::BigInt(integer) => values.push(Box::new(*integer)),
        }
    }
    let sql = format!(
        "update users set {} where id = $1 returning id, email, name, password_hash, plan, \
         email_verified_at, alert_emails, integration_alert_emails, insights_emails, \
         product_emails, theme, tint, week_start, display_currency, totp_secret, \
         totp_enabled_at, totp_last_step, password_changed_at, created_at, time_zone, journey_path",
        sets.join(", ")
    );
    let mut params: Vec<&dyn Param> = Vec::with_capacity(values.len() + 1);
    params.push(&user_id);
    for value in &values {
        params.push(&**value);
    }
    let row = client.query_opt(&sql, &params).await?;
    Ok(row.as_ref().map(user_from_row))
}

// ---- Sign-up and invites -------------------------------------------------------------------

/// One project created with a new account.
pub struct NewProject<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

/// `signup`: the user row, then the first project and its admin membership. Returns `false` when
/// the address already has an account (the TypeScript's `{error}`).
///
/// The three inserts are one [`Executor::batch`]: an account without its project and membership
/// could not be recovered, and D1 has no interactive transaction. A concurrent signup of the same
/// address makes the batch fail with the unique violation the caller already handles.
#[allow(clippy::too_many_arguments)]
pub async fn signup(
    client: &Client,
    user_id: &str,
    email: &str,
    password_hash: &str,
    name: Option<&str>,
    email_verified_at: Option<DateTime<Utc>>,
    time_zone: Option<&str>,
    referred_by: Option<&str>,
    project: Option<NewProject<'_>>,
) -> Result<bool, QueryError> {
    let taken = client
        .query_opt("select 1 from users where email = $1 limit 1", &[&email])
        .await?;
    if taken.is_some() {
        return Ok(false);
    }
    let mut statements = vec![Statement::new(
        "insert into users (id, email, name, password_hash, email_verified_at, time_zone, \
         referred_by) values ($1, $2, $3, $4, $5, $6, $7)",
        [
            DbValue::Text(user_id.to_owned()),
            DbValue::Text(email.to_owned()),
            name.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned())),
            DbValue::Text(password_hash.to_owned()),
            email_verified_at.map_or(DbValue::Null, DbValue::Timestamp),
            time_zone.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned())),
            referred_by.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned())),
        ],
    )];
    if let Some(project) = project {
        statements.push(Statement::new(
            "insert into projects (id, name, owner_user_id) values ($1, $2, $3)",
            [
                DbValue::Text(project.id.to_owned()),
                DbValue::Text(project.name.to_owned()),
                DbValue::Text(user_id.to_owned()),
            ],
        ));
        statements.push(Statement::new(
            "insert into memberships (user_id, project_id, role) values ($1, $2, 'admin')",
            [
                DbValue::Text(user_id.to_owned()),
                DbValue::Text(project.id.to_owned()),
            ],
        ));
    }
    client.batch(&statements).await?;
    Ok(true)
}

/// An invite with the project and inviter `inviteByToken` joins.
#[derive(Debug, Clone)]
pub struct InviteLookup {
    pub invite: InviteRow,
    pub project_id: String,
    pub project_name: String,
    pub inviter_name: Option<String>,
    pub inviter_email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteRow {
    pub id: String,
    pub project_id: String,
    pub email: String,
    pub role: String,
    pub invited_by: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub last_sent_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

fn invite_from_row(row: &Row) -> InviteRow {
    InviteRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        email: row.get("email"),
        role: row.get("role"),
        invited_by: row.get("invited_by"),
        expires_at: row.get("expires_at"),
        last_sent_at: row.get("last_sent_at"),
        accepted_at: row.get("accepted_at"),
        revoked_at: row.get("revoked_at"),
        created_at: row.get("created_at"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteProblem {
    Invalid,
    Expired,
    Accepted,
    Revoked,
}

/// `inviteByToken`: the invite, its project and its inviter, or why the link is dead.
pub async fn invite_by_token(
    client: &Client,
    token_hash: &str,
    now: DateTime<Utc>,
) -> Result<Result<InviteLookup, InviteProblem>, QueryError> {
    let row = client
        .query_opt(
            "select i.id, i.project_id, i.email, i.role, i.invited_by, i.expires_at, \
             i.last_sent_at, i.accepted_at, i.revoked_at, i.created_at, \
             p.id as p_id, p.name as p_name \
             from invites i inner join projects p on p.id = i.project_id \
             where i.token_hash = $1 limit 1",
            &[&token_hash],
        )
        .await?;
    let Some(row) = row else {
        return Ok(Err(InviteProblem::Invalid));
    };
    let invite = invite_from_row(&row);
    if invite.accepted_at.is_some() {
        return Ok(Err(InviteProblem::Accepted));
    }
    if invite.revoked_at.is_some() {
        return Ok(Err(InviteProblem::Revoked));
    }
    if invite.expires_at <= now {
        return Ok(Err(InviteProblem::Expired));
    }
    let inviter = match invite.invited_by.as_deref() {
        Some(id) => {
            client
                .query_opt("select name, email from users where id = $1", &[&id])
                .await?
        }
        None => None,
    };
    Ok(Ok(InviteLookup {
        project_id: row.get("p_id"),
        project_name: row.get("p_name"),
        inviter_name: inviter.as_ref().and_then(|row| row.get("name")),
        inviter_email: inviter.as_ref().and_then(|row| row.get("email")),
        invite,
    }))
}

/// `acceptInvite`: marks the invite accepted once and adds the membership with the invite's role
/// (`on conflict do nothing`: an invite never demotes an existing member).
pub async fn accept_invite(
    client: &Client,
    invite: &InviteRow,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let accepted = client
        .execute(
            "update invites set accepted_at = $1, accepted_by = $2 where id = $3 \
             and accepted_at is null and revoked_at is null and expires_at > $4",
            &[&now, &user_id, &invite.id, &now],
        )
        .await?
        > 0;
    if !accepted {
        return Ok(false);
    }
    client
        .execute(
            "insert into memberships (user_id, project_id, role) values ($1, $2, $3) \
             on conflict do nothing",
            &[&user_id, &invite.project_id, &invite.role],
        )
        .await?;
    Ok(true)
}

/// Creates an invite, or refreshes the open one for the same address (`createInvite`).
#[allow(clippy::too_many_arguments)]
pub async fn upsert_invite(
    client: &Client,
    new_id: &str,
    project_id: &str,
    email: &str,
    role: &str,
    token_hash: &str,
    invited_by: &str,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<InviteRow, QueryError> {
    let open = client
        .query_opt(
            "select id from invites where project_id = $1 and email = $2 \
             and accepted_at is null and revoked_at is null order by created_at asc limit 1",
            &[&project_id, &email],
        )
        .await?;
    let row = match open {
        Some(row) => {
            let id: String = row.get("id");
            client
                .query_one(
                    "update invites set role = $1, token_hash = $2, expires_at = $3, \
                     last_sent_at = $4, invited_by = $5 where id = $6 \
                     returning id, project_id, email, role, invited_by, expires_at, last_sent_at, \
                     accepted_at, revoked_at, created_at",
                    &[&role, &token_hash, &expires_at, &now, &invited_by, &id],
                )
                .await?
        }
        None => {
            client
                .query_one(
                    "insert into invites (id, project_id, email, role, token_hash, invited_by, \
                     expires_at, last_sent_at, created_at) values ($1, $2, $3, $4, $5, $6, $7, \
                     $8, $8) returning id, project_id, email, role, invited_by, expires_at, \
                     last_sent_at, accepted_at, revoked_at, created_at",
                    &[
                        &new_id,
                        &project_id,
                        &email,
                        &role,
                        &token_hash,
                        &invited_by,
                        &expires_at,
                        &now,
                    ],
                )
                .await?
        }
    };
    Ok(invite_from_row(&row))
}

/// Whether any other account in the project uses the address.
pub async fn project_member_with_email(
    client: &Client,
    project_id: &str,
    email: &str,
) -> Result<bool, QueryError> {
    Ok(client
        .query_opt(
            "select 1 from memberships m inner join users u on u.id = m.user_id \
             where m.project_id = $1 and u.email = $2 limit 1",
            &[&project_id, &email],
        )
        .await?
        .is_some())
}

// ---- Notifications -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationProjectRow {
    pub id: String,
    pub name: String,
    pub role: String,
    pub weekly_summary: Option<bool>,
    pub experiment_results: Option<bool>,
    pub anomaly_alerts: Option<bool>,
    pub anomaly_sensitivity: Option<String>,
}

/// `GET /auth/notifications`: the person's projects with their preference row, if any.
pub async fn notification_projects(
    client: &Client,
    user_id: &str,
) -> Result<Vec<NotificationProjectRow>, QueryError> {
    let rows = client
        .query(
            "select p.id, p.name, m.role, n.weekly_summary, n.experiment_results, \
             n.anomaly_alerts, n.anomaly_sensitivity from memberships m \
             inner join projects p on p.id = m.project_id \
             left join notification_prefs n on n.project_id = p.id and n.user_id = m.user_id \
             where m.user_id = $1",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| NotificationProjectRow {
            id: row.get("id"),
            name: row.get("name"),
            role: row.get("role"),
            weekly_summary: row.get("weekly_summary"),
            experiment_results: row.get("experiment_results"),
            anomaly_alerts: row.get("anomaly_alerts"),
            anomaly_sensitivity: row.get("anomaly_sensitivity"),
        })
        .collect())
}

/// The four stored preference columns of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationPref {
    pub weekly_summary: bool,
    pub experiment_results: bool,
    pub anomaly_alerts: bool,
    pub anomaly_sensitivity: String,
}

/// Reads the row, using the schema defaults when there is none.
pub async fn notification_pref(
    client: &Client,
    user_id: &str,
    project_id: &str,
) -> Result<NotificationPref, QueryError> {
    let row = client
        .query_opt(
            "select weekly_summary, experiment_results, anomaly_alerts, anomaly_sensitivity \
             from notification_prefs where user_id = $1 and project_id = $2",
            &[&user_id, &project_id],
        )
        .await?;
    Ok(row.map_or(
        NotificationPref {
            weekly_summary: false,
            experiment_results: false,
            anomaly_alerts: false,
            anomaly_sensitivity: "medium".to_owned(),
        },
        |row| NotificationPref {
            weekly_summary: row.get("weekly_summary"),
            experiment_results: row.get("experiment_results"),
            anomaly_alerts: row.get("anomaly_alerts"),
            anomaly_sensitivity: row.get("anomaly_sensitivity"),
        },
    ))
}

/// The `onConflictDoUpdate` upsert of `PUT /auth/notifications/:project_id`.
pub async fn save_notification_pref(
    client: &Client,
    user_id: &str,
    project_id: &str,
    pref: &NotificationPref,
    now: DateTime<Utc>,
) -> Result<NotificationPref, QueryError> {
    let row = client
        .query_one(
            "insert into notification_prefs (user_id, project_id, weekly_summary, \
             experiment_results, anomaly_alerts, anomaly_sensitivity, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7) \
             on conflict (user_id, project_id) do update set weekly_summary = excluded.weekly_summary, \
             experiment_results = excluded.experiment_results, \
             anomaly_alerts = excluded.anomaly_alerts, \
             anomaly_sensitivity = excluded.anomaly_sensitivity, updated_at = excluded.updated_at \
             returning weekly_summary, experiment_results, anomaly_alerts, anomaly_sensitivity",
            &[
                &user_id,
                &project_id,
                &pref.weekly_summary,
                &pref.experiment_results,
                &pref.anomaly_alerts,
                &pref.anomaly_sensitivity,
                &now,
            ],
        )
        .await?;
    Ok(NotificationPref {
        weekly_summary: row.get("weekly_summary"),
        experiment_results: row.get("experiment_results"),
        anomaly_alerts: row.get("anomaly_alerts"),
        anomaly_sensitivity: row.get("anomaly_sensitivity"),
    })
}

/// The `notification_sends` row behind a one-click unsubscribe link.
#[derive(Debug, Clone)]
pub struct NotificationSend {
    pub user_id: String,
    pub project_id: String,
    pub kind: String,
    pub email: String,
    pub project_name: String,
}

pub async fn notification_send_by_token(
    client: &Client,
    token_hash: &str,
) -> Result<Option<NotificationSend>, QueryError> {
    let row = client
        .query_opt(
            "select s.user_id, s.project_id, s.kind, u.email, p.name \
             from notification_sends s inner join users u on u.id = s.user_id \
             inner join projects p on p.id = s.project_id where s.token_hash = $1 limit 1",
            &[&token_hash],
        )
        .await?;
    Ok(row.map(|row| NotificationSend {
        user_id: row.get("user_id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        email: row.get("email"),
        project_name: row.get("name"),
    }))
}

/// Turns one notification kind off (`{ [UNSUBSCRIBE_COLUMN[kind]]: false }`).
pub async fn unsubscribe_notification(
    client: &Client,
    user_id: &str,
    project_id: &str,
    column: &str,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    let sql = format!(
        "update notification_prefs set {column} = false, updated_at = $1 \
         where user_id = $2 and project_id = $3"
    );
    Ok(client.execute(&sql, &[&now, &user_id, &project_id]).await?)
}

/// The `journey_sends` row behind an onboarding email's unsubscribe or path link.
#[derive(Debug, Clone)]
pub struct JourneySend {
    pub user_id: String,
    pub email: String,
}

pub async fn journey_send_by_token(
    client: &Client,
    token_hash: &str,
) -> Result<Option<JourneySend>, QueryError> {
    let row = client
        .query_opt(
            "select s.user_id, u.email from journey_sends s \
             inner join users u on u.id = s.user_id where s.token_hash = $1 limit 1",
            &[&token_hash],
        )
        .await?;
    Ok(row.map(|row| JourneySend {
        user_id: row.get("user_id"),
        email: row.get("email"),
    }))
}

/// `journey_feedback`'s upsert (the latest answer per kind wins).
pub async fn save_journey_feedback(
    client: &Client,
    user_id: &str,
    kind: &str,
    value: &str,
    comment: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into journey_feedback (user_id, kind, value, comment, created_at) \
             values ($1, $2, $3, $4, $5) on conflict (user_id, kind) do update set \
             value = excluded.value, comment = excluded.comment, created_at = excluded.created_at",
            &[&user_id, &kind, &value, &comment, &now],
        )
        .await?;
    Ok(())
}

// ---- Account list, Stripe accounts and deletion --------------------------------------------

/// One membership with its project, owner plan and member count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountProject {
    pub id: String,
    pub name: String,
    pub role: String,
    pub owner_user_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub members: i64,
    pub owner_name: Option<String>,
    pub owner_email: Option<String>,
    pub plan: Option<String>,
    pub billing_status: Option<String>,
}

/// `GET /auth/account/projects`: the projects the person belongs to, with owner and plan.
pub async fn account_projects(
    client: &Client,
    user_id: &str,
) -> Result<Vec<AccountProject>, QueryError> {
    let rows = client
        .query(
            "select p.id, p.name, m.role, p.owner_user_id, p.created_at, \
             (select count(*)::bigint from memberships mm where mm.project_id = p.id) as members, \
             u.name as owner_name, u.email as owner_email, b.plan, b.status \
             from memberships m inner join projects p on p.id = m.project_id \
             left join users u on u.id = p.owner_user_id \
             left join billing_accounts b on b.user_id = p.owner_user_id \
             where m.user_id = $1",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| AccountProject {
            id: row.get("id"),
            name: row.get("name"),
            role: row.get("role"),
            owner_user_id: row.get("owner_user_id"),
            created_at: row.get("created_at"),
            members: row.get("members"),
            owner_name: row.get("owner_name"),
            owner_email: row.get("owner_email"),
            plan: row.get("plan"),
            billing_status: row.get("status"),
        })
        .collect())
}

/// One Stripe app in the person's projects (`GET /auth/stripe_accounts`).
#[derive(Debug, Clone)]
pub struct StripeAccountRow {
    pub app_id: String,
    pub app_name: String,
    pub project_id: String,
    pub project_name: String,
    pub role: String,
    pub credentials: Value,
    pub secret_hints: Value,
    pub method: Option<String>,
    pub charges_enabled: Option<bool>,
    pub details_submitted: Option<bool>,
    pub connected_at: Option<DateTime<Utc>>,
}

pub async fn stripe_account_rows(
    client: &Client,
    user_id: &str,
) -> Result<Vec<StripeAccountRow>, QueryError> {
    let rows = client
        .query(
            "select a.id as app_id, a.name as app_name, p.id as project_id, \
             p.name as project_name, m.role, a.credentials, a.secret_hints, \
             s.method, s.charges_enabled, s.details_submitted, s.connected_at \
             from memberships m inner join projects p on p.id = m.project_id \
             inner join apps a on a.project_id = p.id \
             left join stripe_connections s on s.app_id = a.id \
             where m.user_id = $1 and a.type = 'stripe'",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| StripeAccountRow {
            app_id: row.get("app_id"),
            app_name: row.get("app_name"),
            project_id: row.get("project_id"),
            project_name: row.get("project_name"),
            role: row.get("role"),
            credentials: row.get("credentials"),
            secret_hints: row.get("secret_hints"),
            method: row.get("method"),
            charges_enabled: row.get("charges_enabled"),
            details_submitted: row.get("details_submitted"),
            connected_at: row.get("connected_at"),
        })
        .collect())
}

/// A project membership with the owner, for the deletion blockers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipProject {
    pub id: String,
    pub name: String,
    pub owner_user_id: Option<String>,
    pub role: String,
    pub members: Vec<(String, String)>,
}

pub async fn memberships_with_people(
    client: &Client,
    user_id: &str,
) -> Result<Vec<MembershipProject>, QueryError> {
    let projects = client
        .query(
            "select p.id, p.name, p.owner_user_id, m.role from memberships m \
             inner join projects p on p.id = m.project_id where m.user_id = $1",
            &[&user_id],
        )
        .await?;
    let mut out = Vec::with_capacity(projects.len());
    for row in &projects {
        let id: String = row.get("id");
        let people = client
            .query(
                "select user_id, role from memberships where project_id = $1",
                &[&id],
            )
            .await?;
        out.push(MembershipProject {
            id,
            name: row.get("name"),
            owner_user_id: row.get("owner_user_id"),
            role: row.get("role"),
            members: people
                .iter()
                .map(|row| (row.get("user_id"), row.get("role")))
                .collect(),
        });
    }
    Ok(out)
}

/// The account's billing row, for Cloud's deletion and plan checks.
#[derive(Debug, Clone)]
pub struct BillingRow {
    pub plan: String,
    pub status: String,
    pub cancel_at: Option<DateTime<Utc>>,
}

pub async fn billing_row(client: &Client, user_id: &str) -> Result<Option<BillingRow>, QueryError> {
    let row = client
        .query_opt(
            "select plan, status, cancel_at from billing_accounts where user_id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.map(|row| BillingRow {
        plan: row.get("plan"),
        status: row.get("status"),
        cancel_at: row.get("cancel_at"),
    }))
}

/// Deletes the account and everything that must go with it, in one [`Executor::batch`]: D1 has no
/// interactive transaction, and a delete that stopped halfway would leave an account without its
/// projects. The person's OAuth keys, their solo projects, an audit entry in every project they
/// leave, and the user row (memberships, sessions, links, codes and preferences cascade).
///
/// The OAuth keys are read first because each audit row reports how many of them belonged to that
/// project; the batch then deletes them, so the numbers and the deletes are the same set.
#[allow(clippy::too_many_arguments)]
pub async fn delete_account(
    client: &Client,
    user_id: &str,
    email: &str,
    name: Option<&str>,
    solo: &[String],
    left: &[String],
    log_ids: &[String],
    now: DateTime<Utc>,
) -> Result<Vec<String>, QueryError> {
    let keys = client
        .query(
            "select project_id from api_keys where created_by_user_id = $1 \
             and oauth_client_id is not null",
            &[&user_id],
        )
        .await?;
    let mut statements: Vec<Statement> = Vec::with_capacity(solo.len() + left.len() + 2);
    // One delete per project, each with a scalar parameter (the list is the account's own projects,
    // a handful at most).
    for project_id in solo {
        statements.push(Statement::new(
            "delete from projects where id = $1",
            [DbValue::Text(project_id.clone())],
        ));
    }
    for (index, project_id) in left.iter().enumerate() {
        let revoked = keys
            .iter()
            .filter(|row| row.get::<_, String>("project_id") == *project_id)
            .count();
        statements.push(Statement::new(
            "insert into audit_logs (id, project_id, action_type, target_type, \
             target_identifier, actor_type, actor_identifier, additional_data, occurred_at) \
             values ($1, $2, 'collaborator_account_deleted', 'collaborator', $3, 'user', $3, \
             $4, $5)",
            [
                DbValue::Text(log_ids[index].clone()),
                DbValue::Text(project_id.clone()),
                DbValue::Text(user_id.to_owned()),
                DbValue::Json(serde_json::json!({
                    "email": email,
                    "name": name,
                    "via": "account_settings",
                    "oauth_keys_revoked": revoked,
                })),
                DbValue::Timestamp(now),
            ],
        ));
    }
    statements.push(Statement::new(
        "delete from api_keys where created_by_user_id = $1 and oauth_client_id is not null",
        [DbValue::Text(user_id.to_owned())],
    ));
    statements.push(Statement::new(
        "delete from users where id = $1",
        [DbValue::Text(user_id.to_owned())],
    ));
    client.batch(&statements).await?;
    Ok(solo.to_vec())
}

/// Counts the members of a project (`count(*)`).
pub async fn member_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint from memberships where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get(0))
}

// ---- OAuth tokens --------------------------------------------------------------------------

/// One `GET /auth/oauth_tokens` row: the key, its client and its project.
#[derive(Debug, Clone)]
pub struct OAuthTokenRow {
    pub id: String,
    pub name: String,
    pub oauth_client_id: Option<String>,
    pub client_name: Option<String>,
    pub redirect_uris: Option<Vec<String>>,
    pub project_id: String,
    pub project_name: String,
    pub permissions: Vec<String>,
    pub prefix: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

pub async fn oauth_tokens_for_user(
    client: &Client,
    user_id: &str,
) -> Result<Vec<OAuthTokenRow>, QueryError> {
    let rows = client
        .query(
            "select k.id, k.name, k.oauth_client_id, c.name as client_name, \
             c.redirect_uris, p.id as project_id, p.name as project_name, k.permissions, \
             k.prefix, k.created_at, k.last_used_at from api_keys k \
             left join oauth_clients c on c.id = k.oauth_client_id \
             inner join projects p on p.id = k.project_id \
             where k.created_by_user_id = $1 and k.oauth_client_id is not null \
             order by k.created_at desc",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OAuthTokenRow {
            id: row.get("id"),
            name: row.get("name"),
            oauth_client_id: row.get("oauth_client_id"),
            client_name: row.get("client_name"),
            redirect_uris: row
                .get::<_, Option<Value>>("redirect_uris")
                .and_then(|value| serde_json::from_value(value).ok()),
            project_id: row.get("project_id"),
            project_name: row.get("project_name"),
            permissions: row
                .get::<_, Value>("permissions")
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            prefix: row.get("prefix"),
            created_at: row.get("created_at"),
            last_used_at: row.get("last_used_at"),
        })
        .collect())
}

/// Deletes one OAuth key of the person, returning its project and name.
pub async fn delete_oauth_token(
    client: &Client,
    user_id: &str,
    key_id: &str,
) -> Result<Option<(String, String, String)>, QueryError> {
    let row = client
        .query_opt(
            "delete from api_keys where id = $1 and created_by_user_id = $2 \
             and oauth_client_id is not null returning id, project_id, name",
            &[&key_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("id"), row.get("project_id"), row.get("name"))))
}

/// The project audit entry for a revoked OAuth key.
pub async fn audit_api_key_deleted(
    client: &Client,
    log_id: &str,
    project_id: &str,
    key_id: &str,
    name: &str,
    actor: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into audit_logs (id, project_id, action_type, target_type, \
             target_identifier, actor_type, actor_identifier, additional_data, occurred_at) \
             values ($1, $2, 'api_key_deleted', 'api_key', $3, 'user', $4, $5, $6)",
            &[
                &log_id,
                &project_id,
                &key_id,
                &actor,
                &serde_json::json!({
                    "method": "DELETE",
                    "status": 200,
                    "name": name,
                    "via": "account_settings",
                }),
                &now,
            ],
        )
        .await?;
    Ok(())
}
