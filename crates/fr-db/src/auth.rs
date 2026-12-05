//! Rows and queries behind the dashboard sign-in endpoints.
//!
//! Sources, ported literally:
//! - `apps/server/src/services/sessions.ts` (`createSession`, `sessionUser`, `projectsForUser`, `logout`);
//! - `apps/server/src/services/account.ts` (`pendingEmailChange`, `recoveryCodesLeft`);
//! - `apps/server/src/services/account-email.ts` (`issueToken`, the two-factor challenge row);
//! - `apps/server/src/routes/auth.ts` (`GET /auth/config`, `POST /auth/login`, `POST /auth/logout`,
//!   `POST /auth/logout/all`, `GET /auth/me`).
//!
//! Everything takes a [`Client`]: the handler owns the client (one per request; on Workers it is
//! the D1 binding) and drops it before answering. No password is read here except the stored
//! hash, and no function ever writes it anywhere but `users.password_hash`.

use crate::db::Row;
use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `users`, with the columns `GET /auth/me` and `POST /auth/login` read.
///
/// The TypeScript loads the whole row (`db.select().from(schema.users)`); the extra columns (referral
/// codes, preferences this endpoint does not return) are only omitted, never changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub password_hash: Option<String>,
    pub plan: String,
    pub email_verified_at: Option<DateTime<Utc>>,
    pub alert_emails: bool,
    pub integration_alert_emails: bool,
    pub insights_emails: bool,
    pub product_emails: bool,
    pub theme: String,
    pub tint: Option<String>,
    pub week_start: i32,
    pub display_currency: String,
    /// Set while two-factor setup waits for its first code, too: `enabled` also needs the timestamp.
    pub totp_secret: Option<String>,
    pub totp_enabled_at: Option<DateTime<Utc>>,
    /// The last accepted TOTP time step (`users.totp_last_step`), so a code never works twice.
    pub totp_last_step: Option<i64>,
    pub password_changed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub time_zone: Option<String>,
    pub journey_path: Option<String>,
}

const USER_COLUMNS: &str = "id, email, name, password_hash, plan, email_verified_at, \
                            alert_emails, integration_alert_emails, insights_emails, \
                            product_emails, theme, tint, week_start, display_currency, \
                            totp_secret, totp_enabled_at, totp_last_step, password_changed_at, \
                            created_at, time_zone, journey_path";

pub(crate) fn user_from_row(row: &Row) -> UserRow {
    UserRow {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        password_hash: row.get("password_hash"),
        plan: row.get("plan"),
        email_verified_at: row.get("email_verified_at"),
        alert_emails: row.get("alert_emails"),
        integration_alert_emails: row.get("integration_alert_emails"),
        insights_emails: row.get("insights_emails"),
        product_emails: row.get("product_emails"),
        theme: row.get("theme"),
        tint: row.get("tint"),
        week_start: row.get("week_start"),
        display_currency: row.get("display_currency"),
        totp_secret: row.get("totp_secret"),
        totp_enabled_at: row.get("totp_enabled_at"),
        totp_last_step: row.get::<_, Option<i64>>("totp_last_step"),
        password_changed_at: row.get("password_changed_at"),
        created_at: row.get("created_at"),
        time_zone: row.get("time_zone"),
        journey_path: row.get("journey_path"),
    }
}

/// `login()` in `services/sessions.ts`: the user whose (already normalized) email matches.
pub async fn user_by_email(client: &Client, email: &str) -> Result<Option<UserRow>, QueryError> {
    let sql = format!("select {USER_COLUMNS} from users where email = $1 limit 1");
    let row = client.query_opt(&sql, &[&email]).await?;
    Ok(row.as_ref().map(user_from_row))
}

/// The signed-in user of an unexpired session (`sessionUser`): the session joined to its user.
pub async fn session_user(
    client: &Client,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<UserRow>, QueryError> {
    // `{ u: users, seen: sessions.lastSeenAt }` selects every user column; `u.*` is the same row.
    let row = client
        .query_opt(
            "select u.* from sessions s inner join users u on u.id = s.user_id \
             where s.id = $1 and s.expires_at > $2 limit 1",
            &[&session_id, &now],
        )
        .await?;
    Ok(row.as_ref().map(user_from_row))
}

/// The `last_seen_at` write of `sessionUser`, performed at most every five minutes per session.
///
/// The TypeScript reads `last_seen_at` with the session and writes only when it is null or older than
/// `now - 5 min`; the condition moved into the UPDATE keeps the same bound (`now - 299 s`, the
/// TypeScript's `SEEN_EVERY_MS - 1000` guard) with one statement.
pub async fn touch_session(
    client: &Client,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let cutoff = now - chrono::Duration::milliseconds(5 * 60_000 - 1_000);
    let updated = client
        .execute(
            "update sessions set last_seen_at = $1 where id = $2 \
             and (last_seen_at is null or last_seen_at < $3)",
            &[&now, &session_id, &cutoff],
        )
        .await?;
    Ok(updated > 0)
}

/// The values `createSession` inserts. The id is the cookie value itself: the TypeScript stores the
/// raw random id in `sessions.id` (only `publicSessionId`, its display hash, is derived from it), so a
/// cookie minted here must remain valid on the TypeScript server and the other way round.
pub struct NewSession<'a> {
    pub id: &'a str,
    pub user_id: &'a str,
    pub now: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub user_agent: Option<&'a str>,
    pub ip: Option<&'a str>,
    pub method: &'a str,
}

/// Inserts one `sessions` row (`createSession` in `services/sessions.ts`).
pub async fn create_session(client: &Client, session: NewSession<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into sessions (id, user_id, expires_at, created_at, last_seen_at, user_agent, \
             ip, method) values ($1, $2, $3, $4, $4, $5, $6, $7)",
            &[
                &session.id,
                &session.user_id,
                &session.expires_at,
                &session.now,
                &session.user_agent,
                &session.ip,
                &session.method,
            ],
        )
        .await?;
    Ok(())
}

/// `logout()`: deletes one session (the browser's own).
pub async fn delete_session(client: &Client, session_id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from sessions where id = $1", &[&session_id])
        .await?)
}

/// `POST /auth/logout/all`: every session of the user, this browser's included.
pub async fn delete_sessions_for_user(client: &Client, user_id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from sessions where user_id = $1", &[&user_id])
        .await?)
}

/// One project of the signed-in account, as `projectsForUser` selects it.
///
/// `created_at` is part of the answer (Drizzle's key is `createdAt`): the dashboard ignores it, but
/// `GET /auth/me` has always sent it and the differential compares the whole document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub role: String,
    pub created_at: DateTime<Utc>,
}

/// `projectsForUser`: the memberships joined to their projects, in the table's order (no ORDER BY in
/// the TypeScript).
pub async fn projects_for_user(
    client: &Client,
    user_id: &str,
) -> Result<Vec<ProjectRow>, QueryError> {
    let rows = client
        .query(
            "select p.id, p.name, m.role, p.created_at from memberships m \
             inner join projects p on p.id = m.project_id where m.user_id = $1",
            &[&user_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| ProjectRow {
            id: row.get("id"),
            name: row.get("name"),
            role: row.get("role"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// `pendingEmailChange`: the newest open email-change link for the account's current address.
pub async fn pending_email_change(
    client: &Client,
    user_id: &str,
    email: &str,
    now: DateTime<Utc>,
) -> Result<Option<(String, DateTime<Utc>)>, QueryError> {
    let row = client
        .query_opt(
            "select new_email, expires_at from auth_tokens where user_id = $1 and kind = 'email_change' \
             and email = $2 and used_at is null and expires_at > $3 \
             order by created_at desc limit 1",
            &[&user_id, &email, &now],
        )
        .await?;
    Ok(row.and_then(|row| {
        // `row?.to ? {...} : null`: a link without a target address is no pending change.
        row.get::<_, Option<String>>("new_email")
            .map(|to| (to, row.get("expires_at")))
    }))
}

/// `recoveryCodesLeft`: unused two-factor recovery codes of the user.
pub async fn recovery_codes_left(client: &Client, user_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint from two_factor_recovery_codes \
             where user_id = $1 and used_at is null",
            &[&user_id],
        )
        .await?;
    Ok(row.get(0))
}

/// `GET /auth/config`'s `signupOpen`: the number of accounts on the server (a self-hosted
/// `owner_only` server closes sign-up once this is not zero).
pub async fn users_count(client: &Client) -> Result<i64, QueryError> {
    let row = client
        .query_one("select count(*)::bigint from users", &[])
        .await?;
    Ok(row.get(0))
}

/// `billing_accounts.status` of the account, for Cloud's `account.billing_status`.
pub async fn billing_status(client: &Client, user_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select status from billing_accounts where user_id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.map(|row| row.get("status")))
}

/// `issueToken(db, "two_factor", …)` in `services/account-email.ts`: the row behind the challenge
/// a correct password returns when two-factor is on. Only the SHA-256 of the browser's token is kept.
pub async fn insert_auth_token(
    client: &Client,
    hash: &str,
    kind: &str,
    user_id: &str,
    email: &str,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into auth_tokens (hash, kind, user_id, email, new_email, expires_at, used_at, \
             created_at) values ($1, $2, $3, $4, null, $5, null, $6)",
            &[&hash, &kind, &user_id, &email, &expires_at, &now],
        )
        .await?;
    Ok(())
}
