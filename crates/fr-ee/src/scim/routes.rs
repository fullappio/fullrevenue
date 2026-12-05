//! The pure decisions of the SCIM routes (`ee/server/scim/routes.ts`).
//!
//! The database and HTTP glue stay in the TypeScript until `fr-db` and `fr-api` are ported; what
//! lives here is everything that decides a response without I/O:
//!
//! - what a `startIndex` / `count` / `filter` / `attributes` query means and the ListResponse shape;
//! - ETags, `If-Match` (412) and `If-None-Match` (304);
//! - the `User` and `Group` resource documents (`meta`, `groups`, `members`, `$ref`);
//! - applying a PATCH body to a stored resource and validating the result like a PUT;
//! - what a write does to access: an active user is an organization member, `active: false` and
//!   DELETE deprovision (every membership in the organization's projects and every session end at
//!   once), reactivation restores the group-mapped access.
//!
//! Status decisions the routes take: POST 201 with `Location` and `ETag`; GET 200, or 304 with
//! `If-None-Match`; PUT and PATCH 200; DELETE 204 with no body; 400 for invalid input or filters;
//! 401 for a missing, malformed or revoked token (with `WWW-Authenticate: Bearer`); 403 when the
//! organization's plan no longer includes SCIM; 404 for an unknown resource; 409 `uniqueness` for a
//! duplicate `userName` or group `displayName`; 412 for a stale `If-Match`; 413 for a body over
//! [`MAX_BODY`].

use serde_json::{Map, Value, json};

use super::filter::{EvalOptions, Filter, ScimFilterError, matches, mentions, parse_filter};
use super::patch::{
    PatchOperation, PatchOptions, ScimPatchError, ScimPatchType, apply_patch, parse_patch_body,
};
use super::resources::{
    GROUP_SCHEMA, GroupInput, LIST_SCHEMA, MAX_RESULTS, ScimError, ScimType, USER_SCHEMA,
    UserInput, display_name_of, email_of, group_input, project, user_input,
};
use crate::sso::norm_email;

pub const CONTENT_TYPE: &str = "application/scim+json";
/// A request body larger than this is refused with 413.
pub const MAX_BODY: usize = 1024 * 1024;
pub const TOKEN_PREFIX: &str = "rdscim_";

/// `rdscim_` followed by 64 lower-case hexadecimal characters.
pub fn is_scim_token(token: &str) -> bool {
    let Some(rest) = token.strip_prefix(TOKEN_PREFIX) else {
        return false;
    };
    rest.len() == 64
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `W/"<version>"`, the ETag every resource carries in `meta.version`.
pub fn etag(version: i64) -> String {
    format!("W/\"{version}\"")
}

/// If-Match: the client's copy must be the current version (412 otherwise).
pub fn check_if_match(header: Option<&str>, version: i64) -> Result<(), ScimError> {
    let Some(header) = header else {
        return Ok(());
    };
    let expected = format!("\"{version}\"");
    let fresh = header
        .split(',')
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == expected.as_str());
    if fresh {
        Ok(())
    } else {
        Err(ScimError::new(
            412,
            format!(
                "The resource changed: its current version is {}.",
                etag(version)
            ),
            None,
        ))
    }
}

/// If-None-Match: the client already has this version (304, no body).
pub fn not_modified(header: Option<&str>, version: i64) -> bool {
    let Some(header) = header else {
        return false;
    };
    let expected = format!("\"{version}\"");
    header
        .split(',')
        .map(|tag| tag.trim().strip_prefix("W/").unwrap_or(tag.trim()))
        .any(|tag| tag == expected.as_str())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListParams {
    /// 1-based, at least 1.
    pub start_index: usize,
    /// 0 to [`MAX_RESULTS`].
    pub count: usize,
    pub filter: Option<Filter>,
    pub attributes: Option<String>,
    pub excluded: Option<String>,
}

impl Default for ListParams {
    fn default() -> Self {
        Self {
            start_index: 1,
            count: 100,
            filter: None,
            attributes: None,
            excluded: None,
        }
    }
}

/// `Number.parseInt(value, 10)`: a leading sign, then digits, then anything is ignored.
fn parse_int_prefix(raw: &str) -> Option<i128> {
    let trimmed = raw.trim_start_matches(char::is_whitespace);
    let mut chars = trimmed.chars().peekable();
    let sign = match chars.peek() {
        Some('-') => {
            chars.next();
            -1
        }
        Some('+') => {
            chars.next();
            1
        }
        _ => 1,
    };
    let mut value: i128 = 0;
    let mut digits = 0;
    while let Some(ch) = chars.peek() {
        let Some(digit) = ch.to_digit(10) else {
            break;
        };
        value = value.saturating_mul(10).saturating_add(i128::from(digit));
        digits += 1;
        chars.next();
    }
    (digits > 0).then_some(sign * value)
}

/// `startIndex` (1-based, default 1), `count` (default 100, at most 200), `filter`, `attributes`
/// and `excludedAttributes`.
pub fn parse_list_params(
    start_index: Option<&str>,
    count: Option<&str>,
    filter: Option<&str>,
    attributes: Option<&str>,
    excluded: Option<&str>,
) -> Result<ListParams, ScimFilterError> {
    let start_index = start_index
        .and_then(parse_int_prefix)
        .filter(|value| *value > 1)
        .map_or(1, |value| usize::try_from(value).unwrap_or(usize::MAX));
    let count = count.and_then(parse_int_prefix).map_or(100, |value| {
        usize::try_from(value.clamp(0, MAX_RESULTS as i128)).unwrap_or(0)
    });
    let filter = match filter.map(str::trim).filter(|filter| !filter.is_empty()) {
        Some(filter) => Some(parse_filter(filter)?),
        None => None,
    };
    Ok(ListParams {
        start_index,
        count,
        filter,
        attributes: attributes
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        excluded: excluded
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    })
}

/// Filters the loaded resources the way `GET /Users` and `GET /Groups` do.
pub fn filter_all(all: Vec<Value>, filter: Option<&Filter>, core_schema: &str) -> Vec<Value> {
    let options = EvalOptions {
        case_exact: None,
        core_schema: Some(core_schema),
    };
    all.into_iter()
        .filter(|resource| filter.is_none_or(|filter| matches(resource, filter, options, None)))
        .collect()
}

/// Whether a group list must load members: when they are returned, or when the filter needs them.
pub fn wants_members(excluded: Option<&str>, filter: Option<&Filter>) -> bool {
    let excluded = excluded.unwrap_or_default().to_lowercase();
    let exclusions: Vec<&str> = excluded.split(',').map(str::trim).collect();
    !exclusions.contains(&"members") || filter.is_some_and(|filter| mentions(filter, "members"))
}

/// The RFC 7644 ListResponse for one page, with attribute projection.
pub fn list_response(
    all: &[Value],
    params: &ListParams,
    core_schema: &str,
) -> Result<Value, ScimError> {
    let start = params.start_index.saturating_sub(1).min(all.len());
    let end = start.saturating_add(params.count).min(all.len());
    let page = &all[start..end];
    let resources = page
        .iter()
        .map(|resource| {
            project(
                resource,
                core_schema,
                params.attributes.as_deref(),
                params.excluded.as_deref(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "schemas": [LIST_SCHEMA],
        "totalResults": all.len(),
        "startIndex": params.start_index,
        "itemsPerPage": page.len(),
        "Resources": resources,
    }))
}

// ---- Resource documents ----

/// A stored `ee_scim_users` row, with the fields the response needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserRecord {
    pub id: String,
    pub external_id: Option<String>,
    pub user_name: String,
    pub active: bool,
    pub data: Map<String, Value>,
    pub version: i64,
    /// RFC 3339, the `meta.created` the row returns.
    pub created_at: String,
    /// RFC 3339, the `meta.lastModified` the row returns.
    pub updated_at: String,
}

/// A stored `ee_scim_groups` row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupRecord {
    pub id: String,
    pub external_id: Option<String>,
    pub display_name: String,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// A group a user belongs to, or a user in a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRef {
    pub value: String,
    pub display: String,
}

fn meta(
    base: &str,
    resource_type: &str,
    collection: &str,
    id: &str,
    created_at: &str,
    updated_at: &str,
    version: i64,
) -> Value {
    json!({
        "resourceType": resource_type,
        "created": created_at,
        "lastModified": updated_at,
        "location": format!("{base}/{collection}/{id}"),
        "version": etag(version),
    })
}

/// The JSON document `GET /Users/{id}` returns.
pub fn user_resource(base: &str, user: &UserRecord, groups: &[ResourceRef]) -> Value {
    let mut out = Map::new();
    let mut schemas = vec![Value::String(USER_SCHEMA.to_owned())];
    for key in user.data.keys() {
        if key
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("urn:"))
        {
            schemas.push(Value::String(key.clone()));
        }
    }
    out.insert("schemas".to_owned(), Value::Array(schemas));
    out.insert("id".to_owned(), Value::String(user.id.clone()));
    if let Some(external_id) = &user.external_id {
        out.insert("externalId".to_owned(), Value::String(external_id.clone()));
    }
    out.insert("userName".to_owned(), Value::String(user.user_name.clone()));
    for (key, value) in &user.data {
        out.insert(key.clone(), value.clone());
    }
    out.insert("active".to_owned(), Value::Bool(user.active));
    if !groups.is_empty() {
        out.insert(
            "groups".to_owned(),
            Value::Array(
                groups
                    .iter()
                    .map(|group| {
                        json!({
                            "value": group.value,
                            "display": group.display,
                            "$ref": format!("{base}/Groups/{}", group.value),
                        })
                    })
                    .collect(),
            ),
        );
    }
    out.insert(
        "meta".to_owned(),
        meta(
            base,
            "User",
            "Users",
            &user.id,
            &user.created_at,
            &user.updated_at,
            user.version,
        ),
    );
    Value::Object(out)
}

/// The JSON document `GET /Groups/{id}` returns. `members: None` omits the attribute entirely
/// (`excludedAttributes=members`).
pub fn group_resource(base: &str, group: &GroupRecord, members: Option<&[ResourceRef]>) -> Value {
    let mut out = Map::new();
    out.insert(
        "schemas".to_owned(),
        Value::Array(vec![Value::String(GROUP_SCHEMA.to_owned())]),
    );
    out.insert("id".to_owned(), Value::String(group.id.clone()));
    if let Some(external_id) = &group.external_id {
        out.insert("externalId".to_owned(), Value::String(external_id.clone()));
    }
    out.insert(
        "displayName".to_owned(),
        Value::String(group.display_name.clone()),
    );
    if let Some(members) = members {
        out.insert(
            "members".to_owned(),
            Value::Array(
                members
                    .iter()
                    .map(|member| {
                        json!({
                            "value": member.value,
                            "display": member.display,
                            "type": "User",
                            "$ref": format!("{base}/Users/{}", member.value),
                        })
                    })
                    .collect(),
            ),
        );
    }
    out.insert(
        "meta".to_owned(),
        meta(
            base,
            "Group",
            "Groups",
            &group.id,
            &group.created_at,
            &group.updated_at,
            group.version,
        ),
    );
    Value::Object(out)
}

/// The resource a PATCH starts from: the stored columns plus the attributes, without `id` or
/// `meta` (read-only).
pub fn user_patch_base(user: &UserRecord) -> Value {
    let mut out = Map::new();
    out.insert(
        "schemas".to_owned(),
        Value::Array(vec![Value::String(USER_SCHEMA.to_owned())]),
    );
    out.insert("userName".to_owned(), Value::String(user.user_name.clone()));
    if let Some(external_id) = &user.external_id {
        out.insert("externalId".to_owned(), Value::String(external_id.clone()));
    }
    out.insert("active".to_owned(), Value::Bool(user.active));
    for (key, value) in &user.data {
        out.insert(key.clone(), value.clone());
    }
    Value::Object(out)
}

pub fn group_patch_base(group: &GroupRecord, member_ids: &[String]) -> Value {
    let mut out = Map::new();
    out.insert(
        "schemas".to_owned(),
        Value::Array(vec![Value::String(GROUP_SCHEMA.to_owned())]),
    );
    out.insert(
        "displayName".to_owned(),
        Value::String(group.display_name.clone()),
    );
    if let Some(external_id) = &group.external_id {
        out.insert("externalId".to_owned(), Value::String(external_id.clone()));
    }
    out.insert(
        "members".to_owned(),
        Value::Array(member_ids.iter().map(|id| json!({ "value": id })).collect()),
    );
    Value::Object(out)
}

fn scim_patch_type(scim_type: ScimPatchType) -> ScimType {
    match scim_type {
        ScimPatchType::InvalidSyntax => ScimType::InvalidSyntax,
        ScimPatchType::InvalidPath => ScimType::InvalidPath,
        ScimPatchType::NoTarget => ScimType::NoTarget,
        ScimPatchType::InvalidValue => ScimType::InvalidValue,
        ScimPatchType::Mutability => ScimType::Mutability,
    }
}

fn patch_error(error: ScimPatchError) -> ScimError {
    ScimError::new(400, error.message, Some(scim_patch_type(error.scim_type)))
}

/// Applies PATCH operations to a stored user and validates the result like a PUT.
pub fn apply_user_operations(
    user: &UserRecord,
    operations: &[PatchOperation],
) -> Result<UserInput, ScimError> {
    let next = apply_patch(
        &user_patch_base(user),
        operations,
        &PatchOptions::new(USER_SCHEMA, &["id", "meta", "groups"]),
    )
    .map_err(patch_error)?;
    user_input(&next)
}

/// Parses and applies a `PATCH /Users/{id}` body (Okta and Entra forms included).
pub fn patch_user(user: &UserRecord, body: &Value) -> Result<UserInput, ScimError> {
    let operations = parse_patch_body(body).map_err(patch_error)?;
    apply_user_operations(user, &operations)
}

pub fn apply_group_operations(
    group: &GroupRecord,
    member_ids: &[String],
    operations: &[PatchOperation],
) -> Result<super::resources::GroupInput, ScimError> {
    let next = apply_patch(
        &group_patch_base(group, member_ids),
        operations,
        &PatchOptions::new(GROUP_SCHEMA, &["id", "meta"]),
    )
    .map_err(patch_error)?;
    group_input(&next)
}

pub fn patch_group(
    group: &GroupRecord,
    member_ids: &[String],
    body: &Value,
) -> Result<super::resources::GroupInput, ScimError> {
    let operations = parse_patch_body(body).map_err(patch_error)?;
    apply_group_operations(group, member_ids, &operations)
}

// ---- Provisioning ----

/// What a write does to the person's access. The database layer turns `Deprovision` into "remove
/// every membership in the organization's projects and end every session"; `Ensure` adds the
/// organization membership and re-applies group role mappings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipEffect {
    Ensure,
    Deprovision,
}

pub fn membership_effect(active: bool) -> MembershipEffect {
    if active {
        MembershipEffect::Ensure
    } else {
        MembershipEffect::Deprovision
    }
}

/// The decisions `saveUser` takes before it writes: the uniqueness key, the version, and whether
/// the write deactivates or reactivates. DELETE deprovisions too, and is not a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserWritePlan {
    /// `userName.toLowerCase()`.
    pub user_name_key: String,
    pub deactivating: bool,
    pub reactivating: bool,
    /// `None` when the write leaves access as it was (an inactive user stays inactive).
    /// `Some(Deprovision)` ends every membership and session; `Some(Ensure)` adds the organization
    /// membership and re-applies group role mappings.
    pub effect: Option<MembershipEffect>,
    pub next_version: i64,
}

pub fn user_write_plan(current: &UserRecord, input: &UserInput) -> UserWritePlan {
    let deactivating = current.active && !input.active;
    let reactivating = !current.active && input.active;
    let effect = if deactivating {
        Some(MembershipEffect::Deprovision)
    } else if input.active {
        Some(MembershipEffect::Ensure)
    } else {
        None
    };
    UserWritePlan {
        user_name_key: input.user_name_key(),
        deactivating,
        reactivating,
        effect,
        next_version: current.version + 1,
    }
}

/// The decisions `saveGroup` takes before it writes. A rename changes which role mappings match,
/// so it affects every member, not only the ones added or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupWritePlan {
    /// `displayName.toLowerCase()`.
    pub display_name_key: String,
    pub renamed: bool,
    pub next_version: i64,
}

pub fn group_write_plan(current: &GroupRecord, input: &GroupInput) -> GroupWritePlan {
    let display_name_key = input.display_name_key();
    GroupWritePlan {
        renamed: current.display_name.to_lowercase() != display_name_key,
        display_name_key,
        next_version: current.version + 1,
    }
}

/// Whether changing to this email needs a verified domain again. An unchanged address does not
/// (except on reactivation), but a new address does: an identity provider must never claim an
/// address on a domain this organization did not prove.
pub fn needs_verified_domain(
    resolved_email: Option<&str>,
    account_email: Option<&str>,
    reactivating: bool,
) -> bool {
    let unchanged = resolved_email
        .zip(account_email)
        .is_some_and(|(resolved, account)| norm_email(resolved) == norm_email(account));
    !unchanged || reactivating
}

/// `emailOf` and `displayNameOf` as the route applies them, for a caller that has no `UserInput`
/// wrapper at hand.
pub fn user_email(user: &UserInput) -> Option<String> {
    email_of(user)
}

pub fn user_display_name(user: &UserInput) -> Option<String> {
    display_name_of(user)
}
