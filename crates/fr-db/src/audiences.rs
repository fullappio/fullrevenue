//! Saved audiences: the audience rows and their condition builder.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/targeting.ts` (the `/audiences` routes, `checkRules`, `RulesIn`,
//!   `AudienceIn`, `AudienceUpdate`, `filter_options`, `preview`);
//! - `apps/server/src/services/targeting.ts` (`SUPPORTED_FIELDS`, `OPERATORS`,
//!   `conditionMatches`, `rulesMatch`, `compareVersions`, `durationMs`, `toMs`);
//! - `apps/server/src/services/customer-context.ts` (`buildContext`, but the contexts themselves
//!   are built on the scan pages in [`crate::customers`] so a whole project is read in bounded
//!   pages, like `services/customer-scan.ts`).
//!
//! The rules are the TypeScript's: condition groups are OR-ed, the conditions inside a group are
//! AND-ed, and each condition compares one customer field with an operator and a string value
//! (multi-value operators take comma-separated values).
//!
//! Known gaps versus the TypeScript, recorded in the block report:
//! - `toMs` parses epoch milliseconds and ISO-8601 text; the other forms `Date.parse` accepts
//!   ("September 1, 2026", "2026/09/01") are not parsed and match nothing;
//! - a version part is read as a decimal number (JavaScript's `Number` also reads `0x10`).

use std::cmp::Ordering;

use crate::db::Row;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use crate::client::Client;
use crate::customers::ScanContext;
use crate::db::Executor;
use crate::models::QueryError;
use crate::zod::{child, expected, index, string_field, unknown_keys};

// ---- The rules model -------------------------------------------------------------------------

/// One condition of the builder (`Condition` in `services/targeting.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub field: String,
    pub operator: String,
    pub value: Option<String>,
    /// The display currency of a money condition; never read by the evaluator, kept so a saved
    /// audience echoes exactly what was sent (`Cond` in `routes/v2/targeting.ts`).
    pub currency: Option<String>,
}

/// A group of conditions: all of them must match (`{ conditions }` in `RulesIn`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub conditions: Vec<Condition>,
}

/// The condition builder's rules (`Rules` in `services/targeting.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rules {
    pub groups: Vec<Group>,
}

impl Rules {
    /// Whether the rules select every customer (`rulesMatch` starts `if (!rules.groups.length)`).
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The JSON stored in `audiences.rules` and echoed by the API. `toRules` on the dashboard never
    /// sends a `value` for `isEmpty`/`isNotEmpty`, and an absent one stays absent.
    pub fn to_json(&self) -> Value {
        json!({
            "groups": self
                .groups
                .iter()
                .map(|group| {
                    json!({
                        "conditions": group
                            .conditions
                            .iter()
                            .map(|condition| {
                                let mut out = Map::new();
                                out.insert("field".to_owned(), json!(condition.field));
                                out.insert("operator".to_owned(), json!(condition.operator));
                                if let Some(value) = &condition.value {
                                    out.insert("value".to_owned(), json!(value));
                                }
                                if let Some(currency) = &condition.currency {
                                    out.insert("currency".to_owned(), json!(currency));
                                }
                                Value::Object(out)
                            })
                            .collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>(),
        })
    }
}

/// The fields the evaluator reads (`SUPPORTED_FIELDS`).
const FIELDS: [&str; 39] = [
    "country",
    "customerId",
    "originalAppUserId",
    "status",
    "platform",
    "storefront",
    "locale",
    "appVersion",
    "sdkVersion",
    "sdkFlavor",
    "platformVersion",
    "lastSeenAt",
    "firstSeenAt",
    "firstPurchaseAt",
    "mostRecentPurchaseAt",
    "latestExpirationAt",
    "totalRenewals",
    "totalSpent",
    "latestProduct",
    "latestStore",
    "anyActiveStore",
    "hasActiveEntitlement",
    "activeEntitlements",
    "isCurrentlyTrialing",
    "hasMadeSandboxPurchase",
    "hasMadeNonSubscriptionPurchase",
    "allPurchasedProductIds",
    "lastRenewalAt",
    "email",
    "phoneNumber",
    "mediaSource",
    "campaign",
    "adGroup",
    "ad",
    "keyword",
    "creative",
    "idfa",
    "idfv",
    "gpsAdId",
];

/// `fieldSupported`: a known field, or a `customAttribute:` key.
pub fn field_supported(field: &str) -> bool {
    FIELDS.contains(&field) || custom_attribute_key(field).is_some()
}

/// The operators the evaluator reads (`OPERATORS`).
const OPERATORS: [&str; 23] = [
    "is",
    "isNot",
    "isAnyOf",
    "isNotAnyOf",
    "greaterThan",
    "greaterThanOrEqual",
    "lessThan",
    "lessThanOrEqual",
    "equal",
    "notEqual",
    "contains",
    "doesNotContain",
    "containsAnyOf",
    "before",
    "beforeOrOn",
    "on",
    "after",
    "afterOrOn",
    "within",
    "between",
    "notBetween",
    "isEmpty",
    "isNotEmpty",
];

pub fn operator_supported(operator: &str) -> bool {
    OPERATORS.contains(&operator)
}

/// `/^customAttribute:[a-zA-Z][a-zA-Z0-9_-]*$/`'s key (`field.slice(16)`).
fn custom_attribute_key(field: &str) -> Option<&str> {
    let key = field.strip_prefix("customAttribute:")?;
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return None,
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some(key)
    } else {
        None
    }
}

/// `checkRules`: every field and operator must be one this server evaluates. The message and the
/// `param` path are the route's (`${at}.field: …`).
pub fn validate_rules(rules: &Rules) -> Result<(), RuleError> {
    for (group_index, group) in rules.groups.iter().enumerate() {
        for (condition_index, condition) in group.conditions.iter().enumerate() {
            let at = format!("rules.groups.{group_index}.conditions.{condition_index}");
            if !field_supported(&condition.field) {
                return Err(RuleError {
                    param: format!("{at}.field"),
                    message: format!(
                        "{at}.field: {} is not supported by this server.",
                        condition.field
                    ),
                });
            }
            if !operator_supported(&condition.operator) {
                return Err(RuleError {
                    param: format!("{at}.operator"),
                    message: format!("{at}.operator: unknown operator {}.", condition.operator),
                });
            }
        }
    }
    Ok(())
}

/// A `checkRules` failure, already in the API's `param`/`message` form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    pub param: String,
    pub message: String,
}

// ---- Parsing the builder's JSON ---------------------------------------------------------------

/// One zod issue, re-exported for the routes (`fr_api::audiences` names it): the shape is
/// [`crate::zod::Issue`], shared with the targeting-rule bodies.
pub use crate::zod::Issue;

/// `RulesIn.safeParse`: the JSON to the rules, with zod's issue order and messages.
pub fn parse_rules(value: &Value) -> Result<Rules, Issue> {
    let Value::Object(root) = value else {
        return Err(expected(value, "object", ""));
    };
    let Some(groups) = root.get("groups") else {
        return Err(Issue::new("groups", "Required"));
    };
    let Value::Array(groups) = groups else {
        return Err(expected(groups, "array", "groups"));
    };
    if groups.len() > 20 {
        return Err(Issue::dirty(
            "groups",
            "Array must contain at most 20 element(s)",
        ));
    }
    let mut out = Vec::with_capacity(groups.len());
    for (group_index, group) in groups.iter().enumerate() {
        let at = index("groups", group_index);
        let Value::Object(group) = group else {
            return Err(expected(group, "object", &at));
        };
        let Some(conditions) = group.get("conditions") else {
            return Err(Issue::new(&child(&at, "conditions"), "Required"));
        };
        let Value::Array(conditions) = conditions else {
            return Err(expected(conditions, "array", &child(&at, "conditions")));
        };
        if conditions.len() > 50 {
            return Err(Issue::dirty(
                &child(&at, "conditions"),
                "Array must contain at most 50 element(s)",
            ));
        }
        let mut parsed = Vec::with_capacity(conditions.len());
        for (condition_index, condition) in conditions.iter().enumerate() {
            let at = index(&child(&at, "conditions"), condition_index);
            parsed.push(parse_condition(condition, &at)?);
        }
        if let Some(issue) = unknown_keys(group, &["conditions"], &at) {
            return Err(issue);
        }
        out.push(Group { conditions: parsed });
    }
    if let Some(issue) = unknown_keys(root, &["groups"], "") {
        return Err(issue);
    }
    Ok(Rules { groups: out })
}

/// `Cond`.
fn parse_condition(value: &Value, at: &str) -> Result<Condition, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", at));
    };
    let field = string_field(object, "field", at, Some(200), Some(1), true)?.unwrap_or_default();
    let operator = string_field(object, "operator", at, None, None, true)?.unwrap_or_default();
    let value = string_field(object, "value", at, Some(5_000), None, false)?;
    let currency = string_field(object, "currency", at, None, None, false)?;
    if let Some(issue) = unknown_keys(object, &["field", "operator", "value", "currency"], at) {
        return Err(issue);
    }
    Ok(Condition {
        field,
        operator,
        value,
        currency,
    })
}

/// `AudienceIn` (`POST /audiences`).
pub fn parse_audience_create(value: &Value) -> Result<(String, Rules), Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let name = string_field(object, "name", "", Some(256), Some(1), true)?.unwrap_or_default();
    let Some(rules) = object.get("rules") else {
        return Err(Issue::new("rules", "Required"));
    };
    let rules = parse_rules(rules).map_err(|issue| issue.nested("rules"))?;
    if let Some(issue) = unknown_keys(object, &["name", "rules"], "") {
        return Err(issue);
    }
    Ok((name, rules))
}

/// `AudienceUpdate` (`POST /audiences/:id`): at least one member, which the route checks.
pub fn parse_audience_update(value: &Value) -> Result<(Option<String>, Option<Rules>), Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let name = string_field(object, "name", "", Some(256), Some(1), false)?;
    let rules = match object.get("rules") {
        Some(rules) => Some(parse_rules(rules).map_err(|issue| issue.nested("rules"))?),
        None => None,
    };
    if let Some(issue) = unknown_keys(object, &["name", "rules"], "") {
        return Err(issue);
    }
    Ok((name, rules))
}

// ---- The evaluator ---------------------------------------------------------------------------

const ATTRIBUTION_FIELDS: [&str; 6] = [
    "mediaSource",
    "campaign",
    "adGroup",
    "ad",
    "keyword",
    "creative",
];

/// `ATTRIBUTE_FIELDS`: a builder field read from a `$`-prefixed customer attribute.
fn attribute_key(field: &str) -> Option<&'static str> {
    match field {
        "email" => Some("$email"),
        "phoneNumber" => Some("$phoneNumber"),
        "mediaSource" => Some("$mediaSource"),
        "campaign" => Some("$campaign"),
        "adGroup" => Some("$adGroup"),
        "ad" => Some("$ad"),
        "keyword" => Some("$keyword"),
        "creative" => Some("$creative"),
        "idfa" => Some("$idfa"),
        "idfv" => Some("$idfv"),
        "gpsAdId" => Some("$gpsAdId"),
        _ => None,
    }
}

const DATE_FIELDS: [&str; 6] = [
    "lastSeenAt",
    "firstSeenAt",
    "firstPurchaseAt",
    "mostRecentPurchaseAt",
    "latestExpirationAt",
    "lastRenewalAt",
];

const VERSION_FIELDS: [&str; 3] = ["appVersion", "sdkVersion", "platformVersion"];

enum FieldValue {
    Texts(Vec<String>),
    Bool(bool),
    Number(f64),
    Text(String),
    Null,
}

fn text(value: &Option<String>) -> FieldValue {
    match value {
        Some(value) => FieldValue::Text(value.clone()),
        None => FieldValue::Null,
    }
}

fn number(value: Option<i64>) -> FieldValue {
    match value {
        Some(value) => FieldValue::Number(value as f64),
        None => FieldValue::Null,
    }
}

fn attribute(
    attributes: &std::collections::BTreeMap<String, Option<String>>,
    key: &str,
) -> FieldValue {
    match attributes.get(key) {
        Some(Some(value)) => FieldValue::Text(value.clone()),
        _ => FieldValue::Null,
    }
}

/// `fieldValue`: what a condition reads. `storefront`, `locale`, `sdkFlavor` and
/// `platformVersion` are only filled from an SDK request's headers, so a stored customer's value is
/// null, exactly like `buildContext` without headers.
fn field_value(ctx: &ScanContext, field: &str) -> FieldValue {
    if let Some(key) = custom_attribute_key(field) {
        return attribute(&ctx.attributes, key);
    }
    if ATTRIBUTION_FIELDS.contains(&field) {
        // `buildContext` always fills the six with null or the row's value, so the row wins over the
        // `$mediaSource`-style attribute (as in `fieldValue`).
        return match ctx.attribution.get(field) {
            Some(value) => text(value),
            None => FieldValue::Null,
        };
    }
    if let Some(key) = attribute_key(field) {
        return attribute(&ctx.attributes, key);
    }
    match field {
        "customerId" => {
            if ctx.app_user_ids.is_empty() {
                FieldValue::Null
            } else {
                FieldValue::Texts(ctx.app_user_ids.clone())
            }
        }
        "hasActiveEntitlement" => FieldValue::Bool(!ctx.active_entitlements.is_empty()),
        "activeEntitlements" => FieldValue::Texts(ctx.active_entitlements.clone()),
        "anyActiveStore" => FieldValue::Texts(ctx.any_active_store.clone()),
        "allPurchasedProductIds" => FieldValue::Texts(ctx.all_purchased_product_ids.clone()),
        "totalSpent" => FieldValue::Number(ctx.total_spent),
        "totalRenewals" => FieldValue::Number(ctx.total_renewals as f64),
        "isCurrentlyTrialing" => FieldValue::Bool(ctx.is_currently_trialing),
        "hasMadeSandboxPurchase" => FieldValue::Bool(ctx.has_made_sandbox_purchase),
        "hasMadeNonSubscriptionPurchase" => {
            FieldValue::Bool(ctx.has_made_non_subscription_purchase)
        }
        "status" => FieldValue::Text(ctx.status.to_owned()),
        "country" => text(&ctx.country),
        "platform" => text(&ctx.platform),
        "appVersion" => text(&ctx.app_version),
        "sdkVersion" => text(&ctx.sdk_version),
        "sdkFlavor" => text(&ctx.sdk_flavor),
        "platformVersion" => text(&ctx.platform_version),
        "storefront" => text(&ctx.storefront),
        "locale" => text(&ctx.locale),
        "latestProduct" => text(&ctx.latest_product),
        "latestStore" => text(&ctx.latest_store),
        "originalAppUserId" => text(&ctx.original_app_user_id),
        "firstSeenAt" => number(ctx.first_seen_at),
        "lastSeenAt" => number(ctx.last_seen_at),
        "firstPurchaseAt" => number(ctx.first_purchase_at),
        "mostRecentPurchaseAt" => number(ctx.most_recent_purchase_at),
        "latestExpirationAt" => number(ctx.latest_expiration_at),
        "lastRenewalAt" => number(ctx.last_renewal_at),
        _ => FieldValue::Null,
    }
}

fn lower(value: &str) -> String {
    value.to_lowercase()
}

/// `list(v)`: comma-separated values, trimmed, empty parts dropped.
fn split_values(value: &str) -> Vec<&str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

/// `toMs`: epoch milliseconds (11 digits or more) or ISO-8601 text. See the module's gaps.
fn to_ms(value: &str) -> Option<i64> {
    if value.len() >= 11 && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse::<i64>().ok();
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.timestamp_millis());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(date) = NaiveDateTime::parse_from_str(value, format) {
            return Some(date.and_utc().timestamp_millis());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    None
}

/// `/^(\d+)\s*([hdwmy])$/i`: a duration in milliseconds.
fn duration_ms(value: &str) -> Option<i64> {
    let value = value.trim();
    let digits_len = value.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let digits = value.get(..digits_len)?;
    let rest = value.get(digits_len..)?.trim_start();
    let mut chars = rest.chars();
    let unit = chars.next()?.to_ascii_lowercase();
    if chars.next().is_some() {
        return None;
    }
    let factor: i64 = match unit {
        'h' => 3_600_000,
        'd' => 86_400_000,
        'w' => 604_800_000,
        'm' => 2_592_000_000,
        'y' => 31_536_000_000,
        _ => return None,
    };
    Some(digits.parse::<i64>().ok()? * factor)
}

/// `Number(x)` of a version part: empty is 0, anything not a finite number is `None` (`NaN`).
fn version_part(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.is_empty() {
        return Some(0.0);
    }
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return i64::from_str_radix(hex, 16).ok().map(|n| n as f64);
    }
    value
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

/// A version's parts, split on `.` and `-`.
fn version_parts(value: &str) -> Vec<&str> {
    value.split(['.', '-']).collect()
}

/// `compareVersions`: dotted versions compare part by part ("1.10.0" > "1.9.2"); other text
/// compares as text.
fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa = version_parts(a);
    let pb = version_parts(b);
    let na: Vec<Option<f64>> = pa.iter().map(|part| version_part(part)).collect();
    let nb: Vec<Option<f64>> = pb.iter().map(|part| version_part(part)).collect();
    if na.iter().any(Option::is_none) || nb.iter().any(Option::is_none) {
        return a.cmp(b);
    }
    for i in 0..na.len().max(nb.len()) {
        let left = na.get(i).copied().flatten().unwrap_or(0.0);
        let right = nb.get(i).copied().flatten().unwrap_or(0.0);
        let difference = left - right;
        if difference != 0.0 {
            return if difference > 0.0 {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
    }
    Ordering::Equal
}

/// `conditionMatches`.
pub fn condition_matches(ctx: &ScanContext, condition: &Condition, now: i64) -> bool {
    let value = field_value(ctx, &condition.field);
    let empty = match &value {
        FieldValue::Null => true,
        FieldValue::Text(text) => text.is_empty(),
        FieldValue::Texts(texts) => texts.is_empty(),
        FieldValue::Bool(_) | FieldValue::Number(_) => false,
    };
    if condition.operator == "isEmpty" {
        return empty;
    }
    if condition.operator == "isNotEmpty" {
        return !empty;
    }
    let want = condition.value.as_deref().unwrap_or("");
    let values = split_values(want);
    match value {
        FieldValue::Texts(have) => {
            let have: Vec<String> = have.iter().map(|text| lower(text)).collect();
            let contains = |value: &str| have.contains(&lower(value));
            match condition.operator.as_str() {
                "is" | "equal" | "contains" => contains(want),
                "isNot" | "notEqual" | "doesNotContain" => !contains(want),
                "isAnyOf" | "containsAnyOf" => values.iter().any(|value| contains(value)),
                "isNotAnyOf" => !values.iter().any(|value| contains(value)),
                _ => false,
            }
        }
        FieldValue::Bool(value) => {
            let wanted = lower(want) == "true";
            match condition.operator.as_str() {
                "is" | "equal" => value == wanted,
                "isNot" | "notEqual" => value != wanted,
                _ => false,
            }
        }
        FieldValue::Number(value) => {
            if DATE_FIELDS.contains(&condition.field.as_str()) {
                return date_matches(value, condition, &values, want, now);
            }
            match condition.operator.as_str() {
                "greaterThan" => value > js_number(want),
                "greaterThanOrEqual" => value >= js_number(want),
                "lessThan" => value < js_number(want),
                "lessThanOrEqual" => value <= js_number(want),
                "is" | "equal" => value == js_number(want),
                "isNot" | "notEqual" => value != js_number(want),
                "between" | "notBetween" => {
                    let bounds: Vec<f64> = values.iter().map(|value| js_number(value)).collect();
                    // A missing bound makes `v <= undefined` false, so `notBetween` is then true.
                    let inside = bounds.len() >= 2 && value >= bounds[0] && value <= bounds[1];
                    if condition.operator == "between" {
                        inside
                    } else {
                        !inside
                    }
                }
                _ => false,
            }
        }
        FieldValue::Text(value) => {
            if VERSION_FIELDS.contains(&condition.field.as_str())
                && matches!(
                    condition.operator.as_str(),
                    "greaterThan" | "greaterThanOrEqual" | "lessThan" | "lessThanOrEqual"
                )
            {
                let order = compare_versions(&value, want);
                return match condition.operator.as_str() {
                    "greaterThan" => order == Ordering::Greater,
                    "greaterThanOrEqual" => order != Ordering::Less,
                    "lessThan" => order == Ordering::Less,
                    _ => order != Ordering::Greater,
                };
            }
            // A storefront is a country: "DEU" (the iOS SDK's storefront) and "DE" (what is stored as
            // the customer's last country, and what Android reports) are the same, so a storefront
            // condition normalises both sides with `alpha2` (`n` in `conditionMatches`). `contains`
            // compares the plain lower-cased text there too.
            let n = |text: &str| {
                if condition.field == "storefront" {
                    lower(&crate::country::alpha2(Some(text)).unwrap_or_else(|| text.to_owned()))
                } else {
                    lower(text)
                }
            };
            match condition.operator.as_str() {
                "is" | "equal" => n(&value) == n(want),
                "isNot" | "notEqual" => n(&value) != n(want),
                "isAnyOf" => values.iter().any(|wanted| n(&value) == n(wanted)),
                "isNotAnyOf" => !values.iter().any(|wanted| n(&value) == n(wanted)),
                "contains" => lower(&value).contains(&lower(want)),
                "doesNotContain" => !lower(&value).contains(&lower(want)),
                "containsAnyOf" => values
                    .iter()
                    .any(|wanted| lower(&value).contains(&lower(wanted))),
                _ => false,
            }
        }
        FieldValue::Null => matches!(
            condition.operator.as_str(),
            "isNot" | "notEqual" | "isNotAnyOf" | "doesNotContain"
        ),
    }
}

/// `Number(value)` for the numeric comparisons: an unparseable value is `NaN`, and every comparison
/// with `NaN` is false, exactly like JavaScript.
fn js_number(value: &str) -> f64 {
    let value = value.trim();
    if value.is_empty() {
        return 0.0;
    }
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return i64::from_str_radix(hex, 16)
            .map(|n| n as f64)
            .unwrap_or(f64::NAN);
    }
    value.parse::<f64>().unwrap_or(f64::NAN)
}

/// The `DATE_FIELDS` branch of `conditionMatches`.
fn date_matches(value: f64, condition: &Condition, values: &[&str], want: &str, now: i64) -> bool {
    let time = value as i64;
    match condition.operator.as_str() {
        "within" => {
            let Some(duration) = duration_ms(want) else {
                return false;
            };
            time >= now - duration && time <= now
        }
        "between" | "notBetween" => {
            if values.len() < 2 {
                return false;
            }
            let (Some(start), Some(end)) = (to_ms(values[0]), to_ms(values[1])) else {
                return false;
            };
            let inside = time >= start && time <= end;
            if condition.operator == "between" {
                inside
            } else {
                !inside
            }
        }
        _ => {
            let Some(wanted) = to_ms(want) else {
                return false;
            };
            let day = |millis: i64| millis.div_euclid(86_400_000);
            match condition.operator.as_str() {
                "before" => time < wanted,
                "beforeOrOn" => day(time) <= day(wanted),
                "after" => time > wanted,
                "afterOrOn" => day(time) >= day(wanted),
                "on" => day(time) == day(wanted),
                _ => false,
            }
        }
    }
}

/// `rulesMatch`: no groups matches everyone; otherwise one group whose conditions all match.
pub fn rules_match(ctx: &ScanContext, rules: &Rules, now: i64) -> bool {
    if rules.groups.is_empty() {
        return true;
    }
    rules.groups.iter().any(|group| {
        group
            .conditions
            .iter()
            .all(|condition| condition_matches(ctx, condition, now))
    })
}

// ---- Audience rows ---------------------------------------------------------------------------

/// One `audiences` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudienceRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    /// The stored rules, echoed exactly like `audienceShape`'s `rules`.
    pub rules: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

const AUDIENCE_COLUMNS: &str = "id, project_id, name, rules, created_at, updated_at";

fn audience_from_row(row: &Row) -> AudienceRow {
    AudienceRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        rules: row.get("rules"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `findAudience`: the audience of this project with this id.
pub async fn find(
    client: &Client,
    project_id: &str,
    audience_id: &str,
) -> Result<Option<AudienceRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {AUDIENCE_COLUMNS} from audiences where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &audience_id],
        )
        .await?;
    Ok(row.as_ref().map(audience_from_row))
}

/// `GET /v2/projects/{id}/audiences`: every audience of the project, oldest first.
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<AudienceRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {AUDIENCE_COLUMNS} from audiences where project_id = $1 \
                 order by created_at, id"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(audience_from_row).collect())
}

/// The stored rules of these audiences, keyed by id (`resolveOfferings`'s `inArray(audiences.id)`).
/// A missing id is absent from the map, which `inAudience` reads as "does not match".
pub async fn rules_by_ids(
    client: &Client,
    ids: &[String],
) -> Result<std::collections::BTreeMap<String, Value>, QueryError> {
    if ids.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let rows = client
        .query(
            "select id, rules from audiences where id = any($1)",
            &[&ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("rules")))
        .collect())
}

/// `POST /v2/projects/{id}/audiences`.
pub struct NewAudience<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub rules: &'a Value,
    pub created_at: DateTime<Utc>,
}

pub async fn insert(
    client: &Client,
    audience: &NewAudience<'_>,
) -> Result<AudienceRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into audiences (id, project_id, name, rules, created_at) \
                 values ($1, $2, $3, $4, $5) returning {AUDIENCE_COLUMNS}"
            ),
            &[
                &audience.id,
                &audience.project_id,
                &audience.name,
                &audience.rules,
                &audience.created_at,
            ],
        )
        .await?;
    Ok(audience_from_row(&row))
}

/// `POST /v2/projects/{id}/audiences/:id`: only the members sent change, and `updated_at` is the
/// request time.
pub async fn update(
    client: &Client,
    audience_id: &str,
    name: Option<&str>,
    rules: Option<&Value>,
    now: DateTime<Utc>,
) -> Result<Option<AudienceRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update audiences set name = coalesce($2::text, name), \
                   rules = coalesce($3::jsonb, rules), updated_at = $4 \
                 where id = $1 returning {AUDIENCE_COLUMNS}"
            ),
            &[&audience_id, &name, &rules, &now],
        )
        .await?;
    Ok(row.as_ref().map(audience_from_row))
}

/// `DELETE /v2/projects/{id}/audiences/:id`.
pub async fn delete(client: &Client, audience_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from audiences where id = $1", &[&audience_id])
        .await?;
    Ok(())
}

/// One `targeting_rule_reference` or `experiment_reference` of `used_by`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub id: String,
    pub display_name: String,
    /// The rule's state or the experiment's status.
    pub state: String,
}

/// The rules and experiments that use an audience (`usedBy`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsedBy {
    pub targeting_rules: Vec<Reference>,
    pub experiments: Vec<Reference>,
}

pub async fn used_by(client: &Client, audience_id: &str) -> Result<UsedBy, QueryError> {
    let rules = client
        .query(
            "select id, name, state from targeting_rules where audience_id = $1 order by id",
            &[&audience_id],
        )
        .await?;
    let experiments = client
        .query(
            "select id, name, status from experiments where audience_id = $1 order by id",
            &[&audience_id],
        )
        .await?;
    Ok(UsedBy {
        targeting_rules: rules
            .iter()
            .map(|row| Reference {
                id: row.get("id"),
                display_name: row.get("name"),
                state: row.get("state"),
            })
            .collect(),
        experiments: experiments
            .iter()
            .map(|row| Reference {
                id: row.get("id"),
                display_name: row.get("name"),
                state: row.get("status"),
            })
            .collect(),
    })
}

/// The first win-back campaign of the project whose audience names this audience (`audience_id`).
pub async fn winback_campaign(
    client: &Client,
    project_id: &str,
    audience_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select name from winback_campaigns \
             where project_id = $1 and audience->>'audience_id' = $2 limit 1",
            &[&project_id, &audience_id],
        )
        .await?;
    Ok(row.map(|row| row.get("name")))
}

// ---- filter_options --------------------------------------------------------------------------

/// The options of one `audience_filter_field_options` item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Options {
    /// `latestProduct`: the project's products (stored again when the field is read).
    Products(Vec<(String, String)>),
    /// A distinct value list, capped at 200; `cardinality_exceeded` when more exist.
    Values {
        values: Vec<String>,
        cardinality_exceeded: bool,
    },
}

/// The six fields whose suggestions come from `customer_attribution` (`ATTR`).
fn attribution_column(field: &str) -> Option<&'static str> {
    match field {
        "mediaSource" => Some("media_source"),
        "campaign" => Some("campaign"),
        "adGroup" => Some("ad_group"),
        "ad" => Some("ad"),
        "keyword" => Some("keyword"),
        "creative" => Some("creative"),
        _ => None,
    }
}

/// `GET /v2/projects/{id}/audiences/filter_options` for one field; `Ok(None)` when the field has
/// no options (the route answers 400 `fields: <field> has no options.`).
pub async fn field_options(
    client: &Client,
    project_id: &str,
    field: &str,
) -> Result<Option<Options>, QueryError> {
    if field == "latestProduct" {
        let rows = client
            .query(
                "select id, coalesce(display_name, store_identifier) as display_name \
                 from products where project_id = $1 order by created_at, id",
                &[&project_id],
            )
            .await?;
        return Ok(Some(Options::Products(
            rows.iter()
                .map(|row| (row.get("id"), row.get("display_name")))
                .collect(),
        )));
    }
    if let Some(column) = attribution_column(field) {
        let rows = client
            .query(
                &format!(
                    "select distinct {column} as value from customer_attribution \
                     where project_id = $1 and {column} is not null order by 1 limit 201"
                ),
                &[&project_id],
            )
            .await?;
        let values: Vec<String> = rows.iter().map(|row| row.get("value")).collect();
        return Ok(Some(Options::Values {
            cardinality_exceeded: false,
            values: values.into_iter().take(200).collect(),
        }));
    }
    let Some(key) = custom_attribute_key(field) else {
        return Ok(None);
    };
    let rows = client
        .query(
            "select distinct a.value from customer_attributes a \
             join customers c on c.id = a.customer_id \
             where c.project_id = $1 and a.key = $2 and a.value is not null limit 201",
            &[&project_id, &key],
        )
        .await?;
    let values: Vec<String> = rows.iter().map(|row| row.get("value")).collect();
    Ok(Some(Options::Values {
        cardinality_exceeded: values.len() > 200,
        values: values.into_iter().take(200).collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(value: Value) -> (String, String) {
        let error = parse_rules(&value).expect_err("invalid rules");
        (error.path, error.message)
    }

    #[test]
    fn parses_the_builders_rules() {
        let rules = parse_rules(&json!({
            "groups": [
                { "conditions": [
                    { "field": "country", "operator": "is", "value": "DE" },
                    { "field": "email", "operator": "isNotEmpty" },
                ] },
                { "conditions": [] },
            ]
        }))
        .expect("valid rules");
        assert_eq!(rules.groups.len(), 2);
        assert_eq!(rules.groups[0].conditions.len(), 2);
        assert_eq!(rules.groups[0].conditions[0].value.as_deref(), Some("DE"));
        assert_eq!(rules.groups[0].conditions[1].value, None);
        assert_eq!(
            rules.to_json()["groups"][0]["conditions"][1],
            json!({ "field": "email", "operator": "isNotEmpty" })
        );
    }

    #[test]
    fn rejects_what_zod_rejects_with_the_zod_message() {
        assert_eq!(
            issue(json!([])),
            ("".to_owned(), "Expected object, received array".to_owned())
        );
        assert_eq!(
            issue(json!({})),
            ("groups".to_owned(), "Required".to_owned())
        );
        assert_eq!(
            issue(json!({ "groups": "all" })),
            (
                "groups".to_owned(),
                "Expected array, received string".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "groups": [{ "conditions": [{ "field": "", "operator": "is" }] }] })),
            (
                "groups.0.conditions.0.field".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "groups": [{ "conditions": [{ "field": "country" }] }] })),
            (
                "groups.0.conditions.0.operator".to_owned(),
                "Required".to_owned()
            )
        );
        assert_eq!(
            issue(
                json!({ "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": 3 }] }] })
            ),
            (
                "groups.0.conditions.0.value".to_owned(),
                "Expected string, received number".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "groups": [], "extra": 1 })),
            (
                "".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "groups": [{ "conditions": [], "extra": 1 }] })),
            (
                "groups.0".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
    }

    #[test]
    fn validates_fields_and_operators_like_check_rules() {
        let rules = Rules {
            groups: vec![Group {
                conditions: vec![Condition {
                    field: "shoeSize".to_owned(),
                    operator: "is".to_owned(),
                    value: Some("9".to_owned()),
                    currency: None,
                }],
            }],
        };
        let error = validate_rules(&rules).expect_err("unsupported field");
        assert_eq!(error.param, "rules.groups.0.conditions.0.field");
        assert_eq!(
            error.message,
            "rules.groups.0.conditions.0.field: shoeSize is not supported by this server."
        );
        let rules = Rules {
            groups: vec![Group {
                conditions: vec![Condition {
                    field: "country".to_owned(),
                    operator: "near".to_owned(),
                    value: None,
                    currency: None,
                }],
            }],
        };
        assert_eq!(
            validate_rules(&rules)
                .expect_err("unknown operator")
                .message,
            "rules.groups.0.conditions.0.operator: unknown operator near."
        );
        assert!(field_supported("customAttribute:plan"));
        assert!(!field_supported("customAttribute:1plan"));
        assert!(!field_supported("customAttribute:"));
    }

    #[test]
    fn durations_and_dates_follow_the_typescript() {
        assert_eq!(duration_ms("7d"), Some(7 * 86_400_000));
        assert_eq!(duration_ms(" 12 h "), Some(12 * 3_600_000));
        assert_eq!(duration_ms("2W"), Some(2 * 604_800_000));
        assert_eq!(duration_ms("3m"), Some(3 * 2_592_000_000));
        assert_eq!(duration_ms("1y"), Some(31_536_000_000));
        assert_eq!(duration_ms("7"), None);
        assert_eq!(duration_ms("7 d x"), None);
        assert_eq!(duration_ms("d7"), None);
        assert_eq!(to_ms("1782864000000"), Some(1_782_864_000_000));
        assert_eq!(to_ms("2026-09-01T12:00:00Z"), Some(1_788_264_000_000));
        assert_eq!(to_ms("2026-09-01T12:00:00.500Z"), Some(1_788_264_000_500));
        assert_eq!(to_ms("2026-09-01"), Some(1_788_220_800_000));
        assert_eq!(to_ms("nope"), None);
    }

    #[test]
    fn versions_compare_part_by_part() {
        assert_eq!(compare_versions("1.10.0", "1.9.2"), Ordering::Greater);
        assert_eq!(compare_versions("1.9", "1.9.0"), Ordering::Equal);
        assert_eq!(compare_versions("2.0.0", "10.0.0"), Ordering::Less);
        assert_eq!(compare_versions("beta", "alpha"), Ordering::Greater);
        assert_eq!(compare_versions("1.2.3", "1.2.3"), Ordering::Equal);
    }

    #[test]
    fn a_storefront_condition_normalises_alpha3_like_the_typescript() {
        // `contextFor` fills the storefront from the SDK header and its country with `alpha2`;
        // `conditionMatches` normalises a `storefront` condition the same way, so "USA" and "US"
        // are one storefront. Other fields keep the plain lower-case comparison.
        let mut context = crate::customers::header_context(&Default::default());
        context.storefront = Some("USA".to_owned());
        let condition = |field: &str, operator: &str, value: &str| Condition {
            field: field.to_owned(),
            operator: operator.to_owned(),
            value: Some(value.to_owned()),
            currency: None,
        };
        assert!(condition_matches(
            &context,
            &condition("storefront", "is", "US"),
            0
        ));
        assert!(condition_matches(
            &context,
            &condition("storefront", "isAnyOf", "DE,us"),
            0
        ));
        assert!(!condition_matches(
            &context,
            &condition("storefront", "is", "DE"),
            0
        ));
        assert!(condition_matches(
            &context,
            &condition("storefront", "contains", "usa"),
            0
        ));
        // `contains` compares the raw lower-cased text there: "US" is in "USA" without `alpha2`.
        assert!(condition_matches(
            &context,
            &condition("storefront", "contains", "US"),
            0
        ));
        assert!(!condition_matches(
            &context,
            &condition("storefront", "isEmpty", ""),
            0
        ));
        // A customer without a storefront (a dashboard scan) is null: `isNot` matches, `is` does
        // not, exactly like `v === null` in the TypeScript.
        let empty = crate::customers::header_context(&Default::default());
        assert!(!condition_matches(
            &empty,
            &condition("storefront", "is", "US"),
            0
        ));
        assert!(condition_matches(
            &empty,
            &condition("storefront", "isNot", "US"),
            0
        ));
    }
}
