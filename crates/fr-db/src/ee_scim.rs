//! SCIM 2.0 tables (`ee_scim_tokens`, `ee_scim_users`, `ee_scim_groups`,
//! `ee_scim_group_members`) and the queries of `ee/server/scim/routes.ts`.
//!
//! Rows are the database shape; the resource documents, filters, PATCH and error bodies live in
//! `fr-ee::scim`, and the JSON documents in `fr-api::scim`. Every function takes a [`Client`], one
//! connection per request like the TypeScript `deps.db`.

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// `23505`: a unique index refused the row. The routes turn it into the SCIM 409.
pub fn is_unique_violation(error: &QueryError) -> bool {
    crate::models::is_unique_violation(error)
}

// ---- Rows -------------------------------------------------------------------------------------

/// One row of `ee_scim_tokens` (only the hash of the token is stored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScimTokenRow {
    pub id: String,
    pub org_id: String,
    pub name: String,
    pub token_hash: String,
    pub prefix: String,
    pub created_by: Option<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// One row of `ee_scim_users`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScimUserRow {
    pub id: String,
    pub org_id: String,
    pub user_id: String,
    pub user_name: String,
    pub user_name_key: String,
    pub external_id: Option<String>,
    pub active: bool,
    pub data: Map<String, Value>,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// One row of `ee_scim_groups`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScimGroupRow {
    pub id: String,
    pub org_id: String,
    pub display_name: String,
    pub display_key: String,
    pub external_id: Option<String>,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const TOKEN_COLUMNS: &str = "id, org_id, name, token_hash, prefix, created_by, last_used_at, \
     revoked_at, created_at";
const USER_COLUMNS: &str = "id, org_id, user_id, user_name, user_name_key, external_id, active, \
     data, version, updated_at, created_at";
const GROUP_COLUMNS: &str =
    "id, org_id, display_name, display_key, external_id, version, updated_at, created_at";

fn token(row: &Row) -> ScimTokenRow {
    ScimTokenRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        name: row.get("name"),
        token_hash: row.get("token_hash"),
        prefix: row.get("prefix"),
        created_by: row.get("created_by"),
        last_used_at: row.get("last_used_at"),
        revoked_at: row.get("revoked_at"),
        created_at: row.get("created_at"),
    }
}

fn user(row: &Row) -> Result<ScimUserRow, QueryError> {
    let data: Value = row.get("data");
    let data =
        serde_json::from_value::<Map<String, Value>>(data).map_err(|source| QueryError::Json {
            table: "ee_scim_users",
            column: "data",
            source,
        })?;
    Ok(ScimUserRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        user_id: row.get("user_id"),
        user_name: row.get("user_name"),
        user_name_key: row.get("user_name_key"),
        external_id: row.get("external_id"),
        active: row.get("active"),
        data,
        version: i64::from(row.get::<_, i32>("version")),
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    })
}

fn group(row: &Row) -> ScimGroupRow {
    ScimGroupRow {
        id: row.get("id"),
        org_id: row.get("org_id"),
        display_name: row.get("display_name"),
        display_key: row.get("display_key"),
        external_id: row.get("external_id"),
        version: i64::from(row.get::<_, i32>("version")),
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    }
}

// ---- Tokens -----------------------------------------------------------------------------------

/// The organization's tokens, oldest first (`GET …/scim/tokens`).
pub async fn scim_tokens(client: &Client, org_id: &str) -> Result<Vec<ScimTokenRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {TOKEN_COLUMNS} from ee_scim_tokens where org_id = $1 order by created_at"
            ),
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(token).collect())
}

/// One token of the organization (`DELETE …/scim/tokens/{id}`).
pub async fn scim_token(
    client: &Client,
    org_id: &str,
    id: &str,
) -> Result<Option<ScimTokenRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {TOKEN_COLUMNS} from ee_scim_tokens where org_id = $1 and id = $2 limit 1"
            ),
            &[&org_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(token))
}

/// The token a bearer value hashes to (any organization; the row carries its organization).
pub async fn scim_token_by_hash(
    client: &Client,
    token_hash: &str,
) -> Result<Option<ScimTokenRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {TOKEN_COLUMNS} from ee_scim_tokens where token_hash = $1 limit 1"),
            &[&token_hash],
        )
        .await?;
    Ok(row.as_ref().map(token))
}

pub struct NewScimToken<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub name: &'a str,
    pub token_hash: &'a str,
    pub prefix: &'a str,
    pub created_by: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_scim_token(
    client: &Client,
    new: &NewScimToken<'_>,
) -> Result<ScimTokenRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into ee_scim_tokens \
                 (id, org_id, name, token_hash, prefix, created_by, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7) returning {TOKEN_COLUMNS}"
            ),
            &[
                &new.id,
                &new.org_id,
                &new.name,
                &new.token_hash,
                &new.prefix,
                &new.created_by,
                &new.now,
            ],
        )
        .await?;
    Ok(token(&row))
}

pub async fn revoke_scim_token(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Option<ScimTokenRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update ee_scim_tokens set revoked_at = $2 where id = $1 returning {TOKEN_COLUMNS}"
            ),
            &[&id, &now],
        )
        .await?;
    Ok(row.as_ref().map(token))
}

/// Records a use, at most once a minute per token (`if (!t.lastUsedAt || … >= 60_000)`).
pub async fn touch_scim_token(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update ee_scim_tokens set last_used_at = $2 \
             where id = $1 and (last_used_at is null or last_used_at <= $3)",
            &[&id, &now, &(now - chrono::Duration::seconds(60))],
        )
        .await?;
    Ok(())
}

// ---- Users ------------------------------------------------------------------------------------

/// The organization's SCIM Users, oldest first (`GET /scim/v2/Users` without a narrowing filter).
pub async fn scim_users(client: &Client, org_id: &str) -> Result<Vec<ScimUserRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {USER_COLUMNS} from ee_scim_users where org_id = $1 \
                 order by created_at, id"
            ),
            &[&org_id],
        )
        .await?;
    rows.iter().map(user).collect()
}

/// The equality filters `GET /scim/v2/Users` can push into its query (the lookups Okta and Entra
/// make before every create).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScimUserNarrow<'a> {
    pub user_name_key: Option<&'a str>,
    pub external_id: Option<&'a str>,
    pub id: Option<&'a str>,
}

/// The organization's SCIM Users, oldest first, narrowed by the simple equality filters.
pub async fn scim_users_narrowed(
    client: &Client,
    org_id: &str,
    narrow: &ScimUserNarrow<'_>,
) -> Result<Vec<ScimUserRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {USER_COLUMNS} from ee_scim_users where org_id = $1 \
                 and ($2::text is null or user_name_key = $2) \
                 and ($3::text is null or external_id = $3) \
                 and ($4::text is null or id = $4) order by created_at, id"
            ),
            &[
                &org_id,
                &narrow.user_name_key,
                &narrow.external_id,
                &narrow.id,
            ],
        )
        .await?;
    rows.iter().map(user).collect()
}

/// One SCIM User of the organization (404 when it is another organization's).
pub async fn scim_user(
    client: &Client,
    org_id: &str,
    id: &str,
) -> Result<Option<ScimUserRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {USER_COLUMNS} from ee_scim_users where org_id = $1 and id = $2 limit 1"
            ),
            &[&org_id, &id],
        )
        .await?;
    row.as_ref().map(user).transpose()
}

/// Whether another SCIM User holds this `userName` key (`userNameTaken`).
pub async fn scim_user_name_taken(
    client: &Client,
    org_id: &str,
    key: &str,
    except: Option<&str>,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select id from ee_scim_users \
             where org_id = $1 and user_name_key = $2 and ($3::text is null or id <> $3) limit 1",
            &[&org_id, &key, &except],
        )
        .await?;
    Ok(row.is_some())
}

/// The SCIM User a FullRevenue account is, in this organization (`already uses` check).
pub async fn scim_user_for_account(
    client: &Client,
    org_id: &str,
    user_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from ee_scim_users where org_id = $1 and user_id = $2 limit 1",
            &[&org_id, &user_id],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

pub struct NewScimUser<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub user_id: &'a str,
    pub user_name: &'a str,
    pub user_name_key: &'a str,
    pub external_id: Option<&'a str>,
    pub active: bool,
    pub data: &'a Map<String, Value>,
    pub now: DateTime<Utc>,
}

pub async fn insert_scim_user(
    client: &Client,
    new: &NewScimUser<'_>,
) -> Result<ScimUserRow, QueryError> {
    let data = Value::Object(new.data.clone());
    let row = client
        .query_one(
            &format!(
                "insert into ee_scim_users \
                 (id, org_id, user_id, user_name, user_name_key, external_id, active, data, \
                  version, created_at, updated_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, $9) returning {USER_COLUMNS}"
            ),
            &[
                &new.id,
                &new.org_id,
                &new.user_id,
                &new.user_name,
                &new.user_name_key,
                &new.external_id,
                &new.active,
                &data,
                &new.now,
            ],
        )
        .await?;
    user(&row)
}

/// The columns `PUT` and `PATCH` change, with the version guard. `from_version` is the version the
/// client read; the row becomes `from_version + 1`.
pub struct ScimUserUpdate<'a> {
    pub user_name: &'a str,
    pub user_name_key: &'a str,
    pub external_id: Option<&'a str>,
    pub active: bool,
    pub data: &'a Map<String, Value>,
    pub from_version: i64,
}

/// Saves a full User (`where id = … and version = …`; no row means the 412).
pub async fn update_scim_user(
    client: &Client,
    id: &str,
    update: &ScimUserUpdate<'_>,
    now: DateTime<Utc>,
) -> Result<Option<ScimUserRow>, QueryError> {
    let data = Value::Object(update.data.clone());
    let next = i32::try_from(update.from_version + 1).unwrap_or(i32::MAX);
    let from = i32::try_from(update.from_version).unwrap_or(i32::MAX);
    let row = client
        .query_opt(
            &format!(
                "update ee_scim_users set user_name = $2, user_name_key = $3, external_id = $4, \
                 active = $5, data = $6, version = $7, updated_at = $8 \
                 where id = $1 and version = $9 returning {USER_COLUMNS}"
            ),
            &[
                &id,
                &update.user_name,
                &update.user_name_key,
                &update.external_id,
                &update.active,
                &data,
                &next,
                &now,
                &from,
            ],
        )
        .await?;
    row.as_ref().map(user).transpose()
}

pub async fn delete_scim_user(client: &Client, id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from ee_scim_users where id = $1", &[&id])
        .await?)
}

// ---- Groups -----------------------------------------------------------------------------------

/// The organization's SCIM Groups with their member counts (`GET …/scim/groups`).
pub async fn scim_groups_with_counts(
    client: &Client,
    org_id: &str,
) -> Result<Vec<(ScimGroupRow, i64)>, QueryError> {
    let rows = client
        .query(
            "select g.id, g.org_id, g.display_name, g.display_key, g.external_id, g.version, \
             g.updated_at, g.created_at, count(m.scim_user_id) as members \
             from ee_scim_groups g left join ee_scim_group_members m on m.group_id = g.id \
             where g.org_id = $1 group by g.id order by g.display_key",
            &[&org_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (group(row), row.get("members")))
        .collect())
}

/// The organization's SCIM Groups, oldest first (`GET /scim/v2/Groups`).
pub async fn scim_groups(client: &Client, org_id: &str) -> Result<Vec<ScimGroupRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {GROUP_COLUMNS} from ee_scim_groups where org_id = $1 \
                 order by created_at, id"
            ),
            &[&org_id],
        )
        .await?;
    Ok(rows.iter().map(group).collect())
}

/// The equality filters `GET /scim/v2/Groups` can push into its query.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScimGroupNarrow<'a> {
    pub display_key: Option<&'a str>,
    pub external_id: Option<&'a str>,
    pub id: Option<&'a str>,
}

/// The organization's SCIM Groups, oldest first, narrowed by the simple equality filters.
pub async fn scim_groups_narrowed(
    client: &Client,
    org_id: &str,
    narrow: &ScimGroupNarrow<'_>,
) -> Result<Vec<ScimGroupRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {GROUP_COLUMNS} from ee_scim_groups where org_id = $1 \
                 and ($2::text is null or display_key = $2) \
                 and ($3::text is null or external_id = $3) \
                 and ($4::text is null or id = $4) order by created_at, id"
            ),
            &[
                &org_id,
                &narrow.display_key,
                &narrow.external_id,
                &narrow.id,
            ],
        )
        .await?;
    Ok(rows.iter().map(group).collect())
}

pub async fn scim_group(
    client: &Client,
    org_id: &str,
    id: &str,
) -> Result<Option<ScimGroupRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {GROUP_COLUMNS} from ee_scim_groups where org_id = $1 and id = $2 limit 1"
            ),
            &[&org_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(group))
}

/// A group with this `displayName` key (`saveGroup`'s 409).
pub async fn scim_group_by_display_key(
    client: &Client,
    org_id: &str,
    key: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from ee_scim_groups where org_id = $1 and display_key = $2 limit 1",
            &[&org_id, &key],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

pub struct NewScimGroup<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub display_name: &'a str,
    pub display_key: &'a str,
    pub external_id: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_scim_group(
    client: &Client,
    new: &NewScimGroup<'_>,
) -> Result<ScimGroupRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into ee_scim_groups \
                 (id, org_id, display_name, display_key, external_id, version, created_at, updated_at) \
                 values ($1, $2, $3, $4, $5, 1, $6, $6) returning {GROUP_COLUMNS}"
            ),
            &[
                &new.id,
                &new.org_id,
                &new.display_name,
                &new.display_key,
                &new.external_id,
                &new.now,
            ],
        )
        .await?;
    Ok(group(&row))
}

pub struct ScimGroupUpdate<'a> {
    pub display_name: &'a str,
    pub display_key: &'a str,
    pub external_id: Option<&'a str>,
    /// The version the client read; the row becomes `from_version + 1`.
    pub from_version: i64,
}

pub async fn update_scim_group(
    client: &Client,
    id: &str,
    update: &ScimGroupUpdate<'_>,
    now: DateTime<Utc>,
) -> Result<Option<ScimGroupRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update ee_scim_groups set display_name = $2, display_key = $3, external_id = $4, \
                 version = $5, updated_at = $6 \
                 where id = $1 and version = $7 returning {GROUP_COLUMNS}"
            ),
            &[
                &id,
                &update.display_name,
                &update.display_key,
                &update.external_id,
                &i32::try_from(update.from_version + 1).unwrap_or(i32::MAX),
                &now,
                &i32::try_from(update.from_version).unwrap_or(i32::MAX),
            ],
        )
        .await?;
    Ok(row.as_ref().map(group))
}

pub async fn delete_scim_group(client: &Client, id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from ee_scim_groups where id = $1", &[&id])
        .await?)
}

/// A group's member ids, in no particular order (`before` in `saveGroup`).
pub async fn scim_group_member_ids(
    client: &Client,
    group_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select scim_user_id from ee_scim_group_members where group_id = $1",
            &[&group_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("scim_user_id")).collect())
}

/// Adds members in batches of 500, ignoring ones already there (`onConflictDoNothing`).
pub async fn add_scim_group_members(
    client: &Client,
    group_id: &str,
    member_ids: &[String],
) -> Result<(), QueryError> {
    for batch in member_ids.chunks(500) {
        let ids: Vec<&str> = batch.iter().map(String::as_str).collect();
        // SQLite reads the array parameter as JSON text through `json_each` (the `where true` keeps
        // `on conflict` from being parsed as part of the select).
        let sql = "insert into ee_scim_group_members (group_id, scim_user_id) \
             select $1, value from json_each($2) where true on conflict do nothing";
        client.execute(sql, &[&group_id, &ids]).await?;
    }
    Ok(())
}

pub async fn remove_scim_group_members(
    client: &Client,
    group_id: &str,
    member_ids: &[String],
) -> Result<(), QueryError> {
    if member_ids.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = member_ids.iter().map(String::as_str).collect();
    client
        .execute(
            "delete from ee_scim_group_members where group_id = $1 and scim_user_id = any($2)",
            &[&group_id, &ids],
        )
        .await?;
    Ok(())
}

/// The SCIM Users of these ids, in this organization (`saveGroup`'s member check).
pub async fn scim_users_by_ids(
    client: &Client,
    org_id: &str,
    ids: &[String],
) -> Result<Vec<(String, String)>, QueryError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, user_id from ee_scim_users where org_id = $1 and id = any($2)",
            &[&org_id, &ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("user_id")))
        .collect())
}

/// A group's members with their display names (`membersOf`), ordered like the TypeScript.
pub async fn scim_group_members(
    client: &Client,
    org_id: &str,
    group_ids: Option<&[String]>,
) -> Result<BTreeMap<String, Vec<(String, String)>>, QueryError> {
    let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    if group_ids.is_some_and(<[String]>::is_empty) {
        return Ok(out);
    }
    let rows = match group_ids {
        Some(group_ids) => {
            let ids = group_ids.to_vec();
            client
                .query(
                    "select m.group_id, u.id, u.user_name, u.data from ee_scim_group_members m \
                     join ee_scim_users u on u.id = m.scim_user_id \
                     where u.org_id = $1 and m.group_id = any($2) order by u.user_name_key",
                    &[&org_id, &ids],
                )
                .await?
        }
        None => {
            client
                .query(
                    "select m.group_id, u.id, u.user_name, u.data from ee_scim_group_members m \
                     join ee_scim_users u on u.id = m.scim_user_id \
                     where u.org_id = $1 order by u.user_name_key",
                    &[&org_id],
                )
                .await?
        }
    };
    for row in &rows {
        let data: Value = row.get("data");
        let user_name: String = row.get("user_name");
        let display = data
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|display| !display.is_empty())
            .map(str::to_owned)
            .unwrap_or(user_name);
        out.entry(row.get("group_id"))
            .or_default()
            .push((row.get("id"), display));
    }
    Ok(out)
}

/// A user's groups with their names (`groupsOfUsers`), for the `groups` attribute of a User.
pub async fn scim_user_groups(
    client: &Client,
    org_id: &str,
    user_ids: Option<&[String]>,
) -> Result<BTreeMap<String, Vec<(String, String)>>, QueryError> {
    let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    if user_ids.is_some_and(<[String]>::is_empty) {
        return Ok(out);
    }
    let rows = match user_ids {
        Some(user_ids) => {
            let ids = user_ids.to_vec();
            client
                .query(
                    "select m.scim_user_id, g.id, g.display_name from ee_scim_group_members m \
                     join ee_scim_groups g on g.id = m.group_id \
                     where g.org_id = $1 and m.scim_user_id = any($2)",
                    &[&org_id, &ids],
                )
                .await?
        }
        None => {
            client
                .query(
                    "select m.scim_user_id, g.id, g.display_name from ee_scim_group_members m \
                     join ee_scim_groups g on g.id = m.group_id where g.org_id = $1",
                    &[&org_id],
                )
                .await?
        }
    };
    for row in &rows {
        out.entry(row.get("scim_user_id"))
            .or_default()
            .push((row.get("id"), row.get("display_name")));
    }
    Ok(out)
}
