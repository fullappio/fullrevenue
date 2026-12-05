//! Targeting rules (the FullRevenue extension of `apps/server/src/routes/v2/targeting.ts`) and the
//! targeting half of `resolveOfferings` (`apps/server/src/services/targeting.ts`).
//!
//! A rule matches one audience (or every customer when `audience_id` is null), carries the offering
//! to serve and an overlay of placements, and applies when its `state` is `active` and the request
//! time is inside `[starts_at, ends_at)`. Rules are tried in `position` order and the first match
//! wins; without a match the project's current offering is served.
//!
//! Sources, ported literally:
//! - `routes/v2/targeting.ts`: `RuleIn`, `RuleUpdate`, `Order`, `checkRefs`, `ruleShape`, the
//!   `position` allocation, the `revision + 1` on every update and the reorder transaction;
//! - `services/targeting.ts`: `resolveOfferings` without its experiment branch (see below);
//! - `routes/sdk.ts`'s `offerings` handler for the order of the override, the rule and the
//!   `targeting` field (the handler itself is in `fr_api::offerings`).
//!
//! This module is the rule half only. `resolveOfferings` then lets a running or paused experiment's
//! variant overlay the rule's offering and placements; that half (enrolments, deterministic
//! assignment, the enrollment event) is [`crate::experiments::resolve_offerings`], which calls this
//! one first.

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use crate::audiences::{parse_rules, rules_match};
use crate::client::Client;
use crate::customers::ScanContext;
use crate::db::{Executor, Statement, Value as DbValue};
use crate::models::QueryError;
use crate::zod::{Issue, child, expected, string_field, unknown_keys, utf16_len, zod_type};

// ---- Rows and CRUD --------------------------------------------------------------------------

/// One `targeting_rules` row.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetingRuleRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    /// Null targets every customer.
    pub audience_id: Option<String>,
    pub offering_id: String,
    /// Placement identifier → offering id (null shows no paywall for that placement), as stored.
    pub placements: Value,
    pub position: i32,
    pub state: String,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub revision: i32,
    pub created_at: DateTime<Utc>,
}

const RULE_COLUMNS: &str = "id, project_id, name, audience_id, offering_id, placements, position, \
                            state, starts_at, ends_at, revision, created_at";

fn rule_from_row(row: &Row) -> TargetingRuleRow {
    TargetingRuleRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        audience_id: row.get("audience_id"),
        offering_id: row.get("offering_id"),
        placements: row.get("placements"),
        position: row.get("position"),
        state: row.get("state"),
        starts_at: row.get("starts_at"),
        ends_at: row.get("ends_at"),
        revision: row.get("revision"),
        created_at: row.get("created_at"),
    }
}

/// `GET /v2/projects/{id}/targeting_rules`: every rule of the project, in position order.
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<TargetingRuleRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {RULE_COLUMNS} from targeting_rules where project_id = $1 \
                 order by position, id"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(rule_from_row).collect())
}

/// `findRule`: the rule of this project with this id.
pub async fn find(
    client: &Client,
    project_id: &str,
    rule_id: &str,
) -> Result<Option<TargetingRuleRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {RULE_COLUMNS} from targeting_rules \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &rule_id],
        )
        .await?;
    Ok(row.as_ref().map(rule_from_row))
}

/// `coalesce(max(position), -1) + 1`: the position a new rule takes, after every existing one.
pub async fn next_position(client: &Client, project_id: &str) -> Result<i32, QueryError> {
    let row = client
        .query_one(
            "select (coalesce(max(position), -1)::int + 1) as position \
             from targeting_rules where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get("position"))
}

/// `POST /v2/projects/{id}/targeting_rules`: everything the row needs, `revision` left to its
/// default of 1 like the TypeScript insert.
pub struct NewRule<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub audience_id: Option<&'a str>,
    pub offering_id: &'a str,
    pub placements: &'a Value,
    pub position: i32,
    pub state: &'a str,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub async fn insert(client: &Client, rule: &NewRule<'_>) -> Result<TargetingRuleRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into targeting_rules \
                 (id, project_id, name, audience_id, offering_id, placements, position, state, \
                  starts_at, ends_at, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) returning {RULE_COLUMNS}"
            ),
            &[
                &rule.id,
                &rule.project_id,
                &rule.name,
                &rule.audience_id,
                &rule.offering_id,
                &rule.placements,
                &rule.position,
                &rule.state,
                &rule.starts_at,
                &rule.ends_at,
                &rule.created_at,
            ],
        )
        .await?;
    Ok(rule_from_row(&row))
}

/// The members a `POST …/targeting_rules/{id}` may change: absent leaves the column alone, the
/// inner `None` writes null (`RuleUpdate`'s optional-and-nullable members).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RulePatch {
    pub name: Option<String>,
    pub audience_id: Option<Option<String>>,
    pub offering_id: Option<String>,
    pub placements: Option<Value>,
    pub state: Option<String>,
    pub starts_at: Option<Option<f64>>,
    pub ends_at: Option<Option<f64>>,
}

/// `POST …/{rule_id}`: `revision` becomes the value the handler read plus one, exactly like
/// `revision: x.revision + 1`.
pub async fn update(
    client: &Client,
    rule_id: &str,
    patch: &RulePatch,
    starts_at: Option<DateTime<Utc>>,
    ends_at: Option<DateTime<Utc>>,
    revision: i32,
) -> Result<Option<TargetingRuleRow>, QueryError> {
    let placements = patch.placements.as_ref();
    let audience_set = patch.audience_id.is_some();
    let audience_id = patch
        .audience_id
        .as_ref()
        .and_then(|value| value.as_deref());
    let starts_set = patch.starts_at.is_some();
    let ends_set = patch.ends_at.is_some();
    let row = client
        .query_opt(
            &format!(
                "update targeting_rules set \
                   name = coalesce($2::text, name), \
                   audience_id = case when $3 then $4::text else audience_id end, \
                   offering_id = coalesce($5::text, offering_id), \
                   placements = coalesce($6::jsonb, placements), \
                   state = coalesce($7::text, state), \
                   starts_at = case when $8 then $9::timestamptz else starts_at end, \
                   ends_at = case when $10 then $11::timestamptz else ends_at end, \
                   revision = $12 \
                 where id = $1 returning {RULE_COLUMNS}"
            ),
            &[
                &rule_id,
                &patch.name,
                &audience_set,
                &audience_id,
                &patch.offering_id,
                &placements,
                &patch.state,
                &starts_set,
                &starts_at,
                &ends_set,
                &ends_at,
                &revision,
            ],
        )
        .await?;
    Ok(row.as_ref().map(rule_from_row))
}

/// `DELETE …/{rule_id}`.
pub async fn delete(client: &Client, rule_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from targeting_rules where id = $1", &[&rule_id])
        .await?;
    Ok(())
}

/// `POST …/targeting_rules/actions/reorder`: one `batch`, because the TypeScript wraps its
/// per-rule updates in a transaction (an order half written would match customers by a mix of the
/// old and the new positions). The route has already checked that `rule_ids` lists every rule of
/// the project once, so every row matches.
pub async fn reorder(
    client: &Client,
    project_id: &str,
    rule_ids: &[String],
) -> Result<(), QueryError> {
    if rule_ids.is_empty() {
        return Ok(());
    }
    let statements: Vec<Statement> = rule_ids
        .iter()
        .enumerate()
        .map(|(position, id)| {
            Statement::new(
                "update targeting_rules set position = $2 where project_id = $1 and id = $3",
                [
                    DbValue::Text(project_id.to_owned()),
                    // `position` is `integer` in the schema: bound as a 32-bit value.
                    DbValue::Int32(position as i32),
                    DbValue::Text(id.clone()),
                ],
            )
        })
        .collect();
    client.batch(&statements).await?;
    Ok(())
}

// ---- Parsing the API's bodies ----------------------------------------------------------------

/// `RuleIn` (`POST /targeting_rules`).
#[derive(Debug, Clone, PartialEq)]
pub struct NewRuleBody {
    pub name: String,
    pub audience_id: Option<String>,
    pub offering_id: String,
    /// `placements ?? {}`, an object of identifier → offering id or null.
    pub placements: Value,
    /// `state ?? "inactive"`.
    pub state: String,
    pub starts_at: Option<f64>,
    pub ends_at: Option<f64>,
}

/// `RuleIn.safeParse`, in zod's member order (`name`, `audience_id`, `offering_id`, `placements`,
/// `state`, `starts_at`, `ends_at`, then the strict object's unknown keys).
pub fn parse_rule_create(value: &Value) -> Result<NewRuleBody, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let name = string_field(object, "name", "", Some(256), Some(1), true)?.unwrap_or_default();
    let audience_id = nullable_string(object, "audience_id")?.flatten();
    let offering_id = string_field(object, "offering_id", "", None, Some(1), true)?
        .expect("offering_id is required");
    let placements = parse_placements(object)?.unwrap_or_else(|| json!({}));
    let state = parse_state(object)?.unwrap_or_else(|| "inactive".to_owned());
    let starts_at = integer_field(object, "starts_at")?.flatten();
    let ends_at = integer_field(object, "ends_at")?.flatten();
    if let Some(issue) = unknown_keys(
        object,
        &[
            "name",
            "audience_id",
            "offering_id",
            "placements",
            "state",
            "starts_at",
            "ends_at",
        ],
        "",
    ) {
        return Err(issue);
    }
    Ok(NewRuleBody {
        name,
        audience_id,
        offering_id,
        placements,
        state,
        starts_at,
        ends_at,
    })
}

/// `RuleUpdate.safeParse`: `RuleIn.partial()`, same member order.
pub fn parse_rule_update(value: &Value) -> Result<RulePatch, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let name = string_field(object, "name", "", Some(256), Some(1), false)?;
    let audience_id = nullable_string(object, "audience_id")?;
    let offering_id = string_field(object, "offering_id", "", None, Some(1), false)?;
    let placements = parse_placements(object)?;
    let state = parse_state(object)?;
    let starts_at = integer_field(object, "starts_at")?;
    let ends_at = integer_field(object, "ends_at")?;
    if let Some(issue) = unknown_keys(
        object,
        &[
            "name",
            "audience_id",
            "offering_id",
            "placements",
            "state",
            "starts_at",
            "ends_at",
        ],
        "",
    ) {
        return Err(issue);
    }
    Ok(RulePatch {
        name,
        audience_id,
        offering_id,
        placements,
        state,
        starts_at,
        ends_at,
    })
}

/// `Order` (`POST …/actions/reorder`).
pub fn parse_order(value: &Value) -> Result<Vec<String>, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let Some(rule_ids) = object.get("rule_ids") else {
        return Err(Issue::new("rule_ids", "Required"));
    };
    let Value::Array(rule_ids) = rule_ids else {
        return Err(expected(rule_ids, "array", "rule_ids"));
    };
    if rule_ids.is_empty() {
        return Err(Issue::dirty(
            "rule_ids",
            "Array must contain at least 1 element(s)",
        ));
    }
    let mut out = Vec::with_capacity(rule_ids.len());
    for (index, value) in rule_ids.iter().enumerate() {
        let Value::String(id) = value else {
            return Err(expected(
                value,
                "string",
                &crate::zod::index("rule_ids", index),
            ));
        };
        out.push(id.clone());
    }
    if let Some(issue) = unknown_keys(object, &["rule_ids"], "") {
        return Err(issue);
    }
    Ok(out)
}

/// `z.string().nullable().optional()`: absent is `None`, `null` is `Some(None)`.
fn nullable_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::String(text) => Ok(Some(Some(text.clone()))),
        other => Err(expected(other, "string", key)),
    }
}

/// `z.enum(["active", "inactive"]).optional()`.
fn parse_state(object: &Map<String, Value>) -> Result<Option<String>, Issue> {
    let Some(value) = object.get("state") else {
        return Ok(None);
    };
    match value {
        Value::String(text) if text == "active" || text == "inactive" => Ok(Some(text.clone())),
        Value::String(text) => Err(Issue::dirty(
            "state",
            format!("Invalid enum value. Expected 'active' | 'inactive', received '{text}'"),
        )),
        other => Err(Issue::new(
            "state",
            format!(
                "Expected 'active' | 'inactive', received {}",
                zod_type(other)
            ),
        )),
    }
}

/// `z.number().int().nullable().optional()`: epoch milliseconds, as a number for the caller to
/// turn into a `Date` (a value outside the representable range is the TypeScript's 500).
fn integer_field(object: &Map<String, Value>, key: &str) -> Result<Option<Option<f64>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Some(number) = value.as_f64() else {
        return Err(expected(value, "number", key));
    };
    if number.fract() != 0.0 {
        return Err(Issue::new(
            key,
            format!("Expected integer, received {}", float_type()),
        ));
    }
    Ok(Some(Some(number)))
}

/// zod's `parsedType` for a non-integral JSON number: `float` (JSON has no NaN or infinity).
fn float_type() -> &'static str {
    "float"
}

/// `z.record(z.string().min(1).max(100), z.string().nullable()).optional()`: absent is `None`, an
/// object is `Some` (a member that is not an object is the zod error).
fn parse_placements(object: &Map<String, Value>) -> Result<Option<Value>, Issue> {
    const AT: &str = "placements";
    let Some(value) = object.get("placements") else {
        return Ok(None);
    };
    let Value::Object(entries) = value else {
        return Err(expected(value, "object", AT));
    };
    let mut out = Map::new();
    for (key, value) in entries {
        let at = child(AT, key);
        if utf16_len(key) < 1 {
            return Err(Issue::dirty(
                &at,
                "String must contain at least 1 character(s)",
            ));
        }
        if utf16_len(key) > 100 {
            return Err(Issue::dirty(
                &at,
                "String must contain at most 100 character(s)",
            ));
        }
        match value {
            Value::Null | Value::String(_) => {
                out.insert(key.clone(), value.clone());
            }
            other => return Err(expected(other, "string", &at)),
        }
    }
    Ok(Some(Value::Object(out)))
}

// ---- `resolveOfferings` ---------------------------------------------------------------------

/// The rule that answered, for the SDK's `targeting` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRef {
    pub id: String,
    pub revision: i32,
}

/// What targeting decides for one request (`Resolution` without its experiment).
#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    /// The offering id to serve, before the SDK handler drops one it does not list.
    pub current_offering_id: Option<String>,
    /// Placement identifier → offering id (null shows no paywall), in the rule's stored order.
    pub placements: BTreeMap<String, Value>,
    pub rule: Option<RuleRef>,
}

/// The live rules of the project, position order, inside their window.
async fn live_rules(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<TargetingRuleRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {RULE_COLUMNS} from targeting_rules \
                 where project_id = $1 and state = 'active' \
                   and (starts_at is null or starts_at <= $2) \
                   and (ends_at is null or ends_at > $2) \
                 order by position, id"
            ),
            &[&project_id, &now],
        )
        .await?;
    Ok(rows.iter().map(rule_from_row).collect())
}

/// `resolveOfferings`'s targeting half: the first live rule whose audience matches, else
/// `default_offering_id` (`offs.find(o => o.current)?.id`), with no placements.
///
/// `inAudience`: no audience matches everyone; otherwise the audience's stored rules must be in
/// the project (`!!a && rulesMatch(...)`), so a missing row does not match.
pub async fn resolve_offerings(
    client: &Client,
    project_id: &str,
    context: &ScanContext,
    now: DateTime<Utc>,
    default_offering_id: Option<String>,
) -> Result<Resolution, QueryError> {
    let rules = live_rules(client, project_id, now).await?;
    let audience_ids: Vec<String> = {
        let mut ids: Vec<String> = Vec::new();
        for rule in &rules {
            if let Some(id) = &rule.audience_id
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        ids
    };
    let audiences = crate::audiences::rules_by_ids(client, &audience_ids).await?;
    let now_ms = now.timestamp_millis();

    let mut out = Resolution {
        current_offering_id: default_offering_id,
        placements: BTreeMap::new(),
        rule: None,
    };
    for rule in &rules {
        let matches = match &rule.audience_id {
            None => true,
            Some(id) => match audiences.get(id) {
                None => false,
                Some(stored) => {
                    let parsed =
                        parse_rules(stored).map_err(|issue| QueryError::Unrepresentable {
                            table: "audiences",
                            column: "rules",
                            value: format!("{}: {}", id, issue.message),
                        })?;
                    rules_match(context, &parsed, now_ms)
                }
            },
        };
        if !matches {
            continue;
        }
        out.current_offering_id = Some(rule.offering_id.clone());
        out.placements = placements_of(rule)?;
        out.rule = Some(RuleRef {
            id: rule.id.clone(),
            revision: rule.revision,
        });
        break;
    }
    Ok(out)
}

/// `out.placements = r.placements` as JavaScript's `Object.entries` reads it. The column is a
/// validated object written by the API; anything else is a 500 here (the TypeScript would throw on
/// `null`, and silently reinterpret an array or a scalar).
fn placements_of(rule: &TargetingRuleRow) -> Result<BTreeMap<String, Value>, QueryError> {
    match &rule.placements {
        Value::Object(entries) => Ok(entries
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()),
        other => Err(QueryError::Unrepresentable {
            table: "targeting_rules",
            column: "placements",
            value: other.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(value: Value) -> (String, String) {
        let error = parse_rule_create(&value).expect_err("invalid rule");
        (error.path, error.message)
    }

    #[test]
    fn parses_the_rule_bodies_like_zod() {
        let body = parse_rule_create(&json!({
            "name": "US first",
            "audience_id": "aud_us",
            "offering_id": "ofr_trial",
            "placements": { "gate": "ofr_premium", "none": null },
            "state": "active",
            "starts_at": 1_788_264_000_000i64,
            "ends_at": null,
        }))
        .expect("valid rule");
        assert_eq!(body.name, "US first");
        assert_eq!(body.audience_id.as_deref(), Some("aud_us"));
        assert_eq!(
            body.placements,
            json!({ "gate": "ofr_premium", "none": null })
        );
        assert_eq!(body.state, "active");
        assert_eq!(body.starts_at, Some(1_788_264_000_000.0));
        assert_eq!(body.ends_at, None);
        // Defaults: every customer, no placement, inactive, no window.
        let body = parse_rule_create(&json!({ "name": "x", "offering_id": "o" })).expect("minimal");
        assert_eq!(body.audience_id, None);
        assert_eq!(body.placements, json!({}));
        assert_eq!(body.state, "inactive");
        assert_eq!(body.starts_at, None);

        let update = parse_rule_update(&json!({ "audience_id": null, "starts_at": null }))
            .expect("clears both");
        assert_eq!(update.audience_id, Some(None));
        assert_eq!(update.starts_at, Some(None));
        assert_eq!(update.name, None);
        assert_eq!(
            parse_rule_update(&json!({})).expect("empty"),
            RulePatch::default()
        );
    }

    #[test]
    fn rejects_what_zod_rejects_with_the_zod_message() {
        assert_eq!(
            issue(json!([])),
            ("".to_owned(), "Expected object, received array".to_owned())
        );
        assert_eq!(issue(json!({})), ("name".to_owned(), "Required".to_owned()));
        assert_eq!(
            issue(json!({ "name": "x" })),
            ("offering_id".to_owned(), "Required".to_owned())
        );
        assert_eq!(
            issue(json!({ "name": "", "offering_id": "o" })),
            (
                "name".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "", "audience_id": 3 })),
            (
                "audience_id".to_owned(),
                "Expected string, received number".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "state": "paused" })),
            (
                "state".to_owned(),
                "Invalid enum value. Expected 'active' | 'inactive', received 'paused'".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "state": null })),
            (
                "state".to_owned(),
                "Expected 'active' | 'inactive', received null".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "starts_at": 1.5 })),
            (
                "starts_at".to_owned(),
                "Expected integer, received float".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "starts_at": "1" })),
            (
                "starts_at".to_owned(),
                "Expected number, received string".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "placements": [] })),
            (
                "placements".to_owned(),
                "Expected object, received array".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "placements": { "gate": 3 } })),
            (
                "placements.gate".to_owned(),
                "Expected string, received number".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "placements": { "": "o" } })),
            (
                "placements.".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "offering_id": "o", "extra": 1 })),
            (
                "".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
    }

    #[test]
    fn parses_the_reorder_body() {
        assert_eq!(
            parse_order(&json!({ "rule_ids": ["a", "b"] })).expect("valid"),
            vec!["a".to_owned(), "b".to_owned()]
        );
        let error = parse_order(&json!({})).expect_err("required");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            ("rule_ids", "Required")
        );
        let error = parse_order(&json!({ "rule_ids": [] })).expect_err("empty");
        assert_eq!(error.message, "Array must contain at least 1 element(s)");
        let error = parse_order(&json!({ "rule_ids": [1] })).expect_err("number");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            ("rule_ids.0", "Expected string, received number")
        );
        let error = parse_order(&json!({ "rule_ids": ["a"], "extra": true })).expect_err("extra");
        assert_eq!(error.message, "Unrecognized key(s) in object: 'extra'");
    }
}
