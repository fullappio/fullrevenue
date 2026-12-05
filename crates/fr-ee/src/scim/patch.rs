//! SCIM PATCH (`ee/server/scim/patch.ts`, RFC 7644 §3.5.2) applied to a resource's plain JSON form.
//!
//! Covers what Okta and Microsoft Entra ID send: operation names in any case, path-less values with
//! dotted or schema-qualified keys, value filters (`emails[type eq "work"].value`,
//! `members[value eq "id"]`) and Entra's `remove members` with the members to remove in `value`.
//! Spec: `prd/enterprise/PRD.md` §6.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::filter::{
    CompareOp, EvalOptions, Filter, ScimFilterError, get_ci, matches, parse_attr_path,
    parse_patch_path,
};

pub const PATCH_OP: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

/// At most this many operations in one request.
pub const MAX_OPERATIONS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOp {
    Add,
    Replace,
    Remove,
}

impl PatchOp {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Replace => "replace",
            Self::Remove => "remove",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatchOperation {
    pub op: PatchOp,
    pub path: Option<String>,
    /// `None` when the request had no `value`; `Some(Value::Null)` when it had JSON `null`.
    pub value: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScimPatchType {
    InvalidSyntax,
    InvalidPath,
    NoTarget,
    InvalidValue,
    Mutability,
}

impl ScimPatchType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSyntax => "invalidSyntax",
            Self::InvalidPath => "invalidPath",
            Self::NoTarget => "noTarget",
            Self::InvalidValue => "invalidValue",
            Self::Mutability => "mutability",
        }
    }
}

/// A refused PATCH body or target. The API answers 400 with the SCIM `scimType`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ScimPatchError {
    pub scim_type: ScimPatchType,
    pub message: String,
}

impl ScimPatchError {
    pub fn new(scim_type: ScimPatchType, message: impl Into<String>) -> Self {
        Self {
            scim_type,
            message: message.into(),
        }
    }
}

/// Canonical spelling of the attribute names this API knows, so a resource keeps one key per
/// attribute whatever case a client used.
pub const KNOWN_ATTRS: &[&str] = &[
    "id",
    "externalId",
    "meta",
    "schemas",
    "userName",
    "active",
    "displayName",
    "name",
    "formatted",
    "givenName",
    "familyName",
    "middleName",
    "honorificPrefix",
    "honorificSuffix",
    "nickName",
    "profileUrl",
    "title",
    "userType",
    "preferredLanguage",
    "locale",
    "timezone",
    "password",
    "emails",
    "phoneNumbers",
    "addresses",
    "ims",
    "photos",
    "entitlements",
    "roles",
    "x509Certificates",
    "groups",
    "members",
    "value",
    "type",
    "primary",
    "display",
    "$ref",
    "streetAddress",
    "locality",
    "region",
    "postalCode",
    "country",
    "employeeNumber",
    "costCenter",
    "organization",
    "division",
    "department",
    "manager",
];

/// Multi-valued attributes of the User and Group schemas, lower case.
pub const MULTI_ATTRS: &[&str] = &[
    "emails",
    "phonenumbers",
    "addresses",
    "ims",
    "photos",
    "entitlements",
    "roles",
    "x509certificates",
    "groups",
    "members",
];

/// The canonical spelling of an attribute name, if it is one this API knows.
pub fn canonical_name(key: &str) -> Option<&'static str> {
    KNOWN_ATTRS
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(key))
}

pub fn is_multi_attr(attr: &str) -> bool {
    MULTI_ATTRS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(attr))
}

pub fn is_obj(value: &Value) -> bool {
    value.is_object()
}

/// Sets a key case-insensitively: keeps the existing spelling, else the canonical one.
pub fn set_ci(object: &mut Map<String, Value>, key: &str, value: Value) {
    let existing = object
        .keys()
        .find(|name| name.eq_ignore_ascii_case(key))
        .cloned();
    let name = existing
        .or_else(|| canonical_name(key).map(str::to_owned))
        .unwrap_or_else(|| key.to_owned());
    object.insert(name, value);
}

pub fn delete_ci(object: &mut Map<String, Value>, key: &str) {
    object.retain(|name, _| !name.eq_ignore_ascii_case(key));
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Bool(true)) => "true".to_owned(),
        Some(Value::Bool(false)) => "false".to_owned(),
        Some(Value::Number(value)) => {
            if let Some(value) = value.as_i64() {
                value.to_string()
            } else if let Some(value) = value.as_u64() {
                value.to_string()
            } else {
                value
                    .as_f64()
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            }
        }
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// The `op` as JavaScript `String(…)` would read it before lower-casing.
fn op_name(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(value)) => value.to_lowercase(),
        Some(other) => js_string(Some(other)).to_lowercase(),
        None => String::new(),
    }
}

/// Parses a PatchOp request body.
pub fn parse_patch_body(body: &Value) -> Result<Vec<PatchOperation>, ScimPatchError> {
    if !is_obj(body) {
        return Err(ScimPatchError::new(
            ScimPatchType::InvalidSyntax,
            "The request body must be a PatchOp object.",
        ));
    }
    if let Some(schemas) = get_ci(body, "schemas") {
        let has_patch_op = schemas.as_array().is_some_and(|schemas| {
            schemas.iter().any(|schema| {
                schema
                    .as_str()
                    .is_some_and(|schema| schema.eq_ignore_ascii_case(PATCH_OP))
            })
        });
        if !has_patch_op {
            return Err(ScimPatchError::new(
                ScimPatchType::InvalidSyntax,
                format!("schemas must contain \"{PATCH_OP}\"."),
            ));
        }
    }
    let Some(operations) = get_ci(body, "Operations").and_then(Value::as_array) else {
        return Err(ScimPatchError::new(
            ScimPatchType::InvalidSyntax,
            "Operations must be a non-empty array.",
        ));
    };
    if operations.is_empty() {
        return Err(ScimPatchError::new(
            ScimPatchType::InvalidSyntax,
            "Operations must be a non-empty array.",
        ));
    }
    if operations.len() > MAX_OPERATIONS {
        return Err(ScimPatchError::new(
            ScimPatchType::InvalidSyntax,
            format!("At most {MAX_OPERATIONS} operations per request."),
        ));
    }
    operations
        .iter()
        .enumerate()
        .map(|(index, operation)| {
            if !is_obj(operation) {
                return Err(ScimPatchError::new(
                    ScimPatchType::InvalidSyntax,
                    format!("Operations[{index}] must be an object."),
                ));
            }
            let op = match op_name(get_ci(operation, "op")).as_str() {
                "add" => PatchOp::Add,
                "replace" => PatchOp::Replace,
                "remove" => PatchOp::Remove,
                _ => {
                    return Err(ScimPatchError::new(
                        ScimPatchType::InvalidSyntax,
                        format!("Operations[{index}].op must be add, replace or remove."),
                    ));
                }
            };
            let path = get_ci(operation, "path");
            if path.is_some_and(|path| !path.is_null() && !path.is_string()) {
                return Err(ScimPatchError::new(
                    ScimPatchType::InvalidPath,
                    format!("Operations[{index}].path must be a string."),
                ));
            }
            let trimmed = path
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned);
            Ok(PatchOperation {
                op,
                path: trimmed,
                value: get_ci(operation, "value").cloned(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchOptions {
    /// The resource's core schema URN (`urn:ietf:params:scim:schemas:core:2.0:User`).
    pub core_schema: String,
    /// Top-level attributes a client may not change, lower case. A path naming one fails with
    /// `mutability`; path-less values skip them.
    pub read_only: Vec<String>,
}

impl PatchOptions {
    pub fn new(core_schema: &str, read_only: &[&str]) -> Self {
        Self {
            core_schema: core_schema.to_owned(),
            read_only: read_only.iter().map(|attr| attr.to_lowercase()).collect(),
        }
    }

    fn is_read_only(&self, attr: &str) -> bool {
        self.read_only.iter().any(|read_only| read_only == attr)
    }
}

/// Whether a key or path names a whole schema extension (`urn:…:enterprise:2.0:User`) rather than
/// an attribute in one.
fn is_schema_urn(value: &str) -> bool {
    if !value
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("urn:"))
    {
        return false;
    }
    let Some((before, name)) = value.rsplit_once(':') else {
        return false;
    };
    if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    let Some((_, version)) = before.rsplit_once(':') else {
        return false;
    };
    !version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Applies the operations to a copy of the resource and returns it. The caller validates and saves
/// the result like a PUT.
pub fn apply_patch(
    resource: &Value,
    operations: &[PatchOperation],
    options: &PatchOptions,
) -> Result<Value, ScimPatchError> {
    let Some(mut resource) = resource.as_object().cloned() else {
        return Err(ScimPatchError::new(
            ScimPatchType::InvalidSyntax,
            "The resource must be an object.",
        ));
    };
    for operation in operations {
        apply_one(&mut resource, operation, options)?;
    }
    Ok(Value::Object(resource))
}

fn attr_path(key: &str) -> Result<super::filter::AttrPath, ScimPatchError> {
    parse_attr_path(key).map_err(|error| {
        ScimPatchError::new(
            ScimPatchType::InvalidPath,
            format!("\"{key}\" is not a valid attribute name: {}", error.message),
        )
    })
}

fn apply_one(
    resource: &mut Map<String, Value>,
    operation: &PatchOperation,
    options: &PatchOptions,
) -> Result<(), ScimPatchError> {
    let Some(path) = &operation.path else {
        if operation.op == PatchOp::Remove {
            return Err(ScimPatchError::new(
                ScimPatchType::NoTarget,
                "A remove operation needs a path.",
            ));
        }
        let Some(value) = operation.value.as_ref().and_then(Value::as_object) else {
            return Err(ScimPatchError::new(
                ScimPatchType::InvalidValue,
                "An operation without a path needs an object value.",
            ));
        };
        for (key, value) in value {
            let lower = key.to_lowercase();
            // Okta sends the id along with the new values.
            if lower == "schemas" || options.is_read_only(&lower) {
                continue;
            }
            if is_schema_urn(key) && lower != options.core_schema.to_lowercase() {
                let Some(value) = value.as_object() else {
                    return Err(ScimPatchError::new(
                        ScimPatchType::InvalidValue,
                        format!("{key} must be an object."),
                    ));
                };
                for (sub_key, sub_value) in value {
                    apply_at(
                        resource,
                        operation.op,
                        &super::filter::PatchPath {
                            path: super::filter::AttrPath {
                                schema: Some(key.clone()),
                                ..attr_path(sub_key)?
                            },
                            filter: None,
                            sub: None,
                        },
                        Some(sub_value),
                        options,
                    )?;
                }
                continue;
            }
            if lower == options.core_schema.to_lowercase()
                && let Some(value) = value.as_object()
            {
                for (sub_key, sub_value) in value {
                    apply_at(
                        resource,
                        operation.op,
                        &super::filter::PatchPath {
                            path: attr_path(sub_key)?,
                            filter: None,
                            sub: None,
                        },
                        Some(sub_value),
                        options,
                    )?;
                }
                continue;
            }
            apply_at(
                resource,
                operation.op,
                &super::filter::PatchPath {
                    path: attr_path(key)?,
                    filter: None,
                    sub: None,
                },
                Some(value),
                options,
            )?;
        }
        return Ok(());
    };

    if is_schema_urn(path) && !path.eq_ignore_ascii_case(&options.core_schema) {
        if operation.op == PatchOp::Remove {
            delete_ci(resource, path);
            return Ok(());
        }
        let Some(value) = operation.value.as_ref().and_then(Value::as_object) else {
            return Err(ScimPatchError::new(
                ScimPatchType::InvalidValue,
                format!("{path} must be an object."),
            ));
        };
        for (sub_key, sub_value) in value {
            apply_at(
                resource,
                operation.op,
                &super::filter::PatchPath {
                    path: super::filter::AttrPath {
                        schema: Some(path.clone()),
                        ..attr_path(sub_key)?
                    },
                    filter: None,
                    sub: None,
                },
                Some(sub_value),
                options,
            )?;
        }
        return Ok(());
    }

    let parsed = parse_patch_path(path).map_err(|error: ScimFilterError| {
        ScimPatchError::new(ScimPatchType::InvalidPath, error.message)
    })?;
    if is_core(&parsed.path, options) && options.is_read_only(&parsed.path.attr) {
        return Err(ScimPatchError::new(
            ScimPatchType::Mutability,
            format!("{path} cannot be changed."),
        ));
    }
    apply_at(
        resource,
        operation.op,
        &parsed,
        operation.value.as_ref(),
        options,
    )
}

fn is_core(path: &super::filter::AttrPath, options: &PatchOptions) -> bool {
    path.schema
        .as_deref()
        .is_none_or(|schema| schema.eq_ignore_ascii_case(&options.core_schema))
}

#[derive(Debug, Clone)]
enum HolderKey {
    Top,
    Extension(String),
}

#[derive(Debug, Clone)]
struct Holder {
    key: HolderKey,
    object: Map<String, Value>,
}

/// The object that holds the path's attribute: the resource, or its extension object (created when
/// asked).
fn holder(
    resource: &Map<String, Value>,
    path: &super::filter::AttrPath,
    options: &PatchOptions,
    create: bool,
) -> Option<Holder> {
    if is_core(path, options) {
        return Some(Holder {
            key: HolderKey::Top,
            object: resource.clone(),
        });
    }
    let schema = path.schema.as_deref()?;
    let existing = resource
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(schema));
    if let Some((name, value)) = existing
        && let Some(object) = value.as_object()
    {
        return Some(Holder {
            key: HolderKey::Extension(name.clone()),
            object: object.clone(),
        });
    }
    if !create {
        return None;
    }
    Some(Holder {
        key: HolderKey::Extension(schema.to_owned()),
        object: Map::new(),
    })
}

fn write_holder(resource: &mut Map<String, Value>, holder: Holder) {
    match holder.key {
        HolderKey::Top => *resource = holder.object,
        HolderKey::Extension(key) => set_ci(resource, &key, Value::Object(holder.object)),
    }
}

fn flat(value: Option<&Value>) -> Vec<Value> {
    match value {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(value) => vec![value.clone()],
    }
}

fn value_of(element: &Value) -> Option<&Value> {
    if element.is_object() {
        get_ci(element, "value")
    } else {
        Some(element)
    }
}

/// `JSON.stringify(valueOf(element))`; `None` is `undefined`.
fn json_key(element: &Value) -> Option<String> {
    value_of(element).and_then(|value| serde_json::to_string(value).ok())
}

fn type_string(element: &Value) -> String {
    match get_ci(element, "type") {
        None | Some(Value::Null) => String::new(),
        other => js_string(other),
    }
}

fn is_true(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => value.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The attributes an `a eq x and b eq y` filter pins down, to create the element a replace on a
/// missing value targets.
fn seed_of(filter: &Filter) -> Option<Map<String, Value>> {
    match filter {
        Filter::Compare {
            path,
            op: CompareOp::Eq,
            value,
        } if path.sub.is_none() && path.schema.is_none() => {
            let mut seed = Map::new();
            set_ci(
                &mut seed,
                &canonical_name(&path.attr)
                    .map(str::to_owned)
                    .unwrap_or_else(|| path.attr.clone()),
                value.to_json(),
            );
            Some(seed)
        }
        Filter::And(left, right) => {
            let mut seed = seed_of(left)?;
            let right = seed_of(right)?;
            for (key, value) in right {
                set_ci(&mut seed, &key, value);
            }
            Some(seed)
        }
        _ => None,
    }
}

fn merge_into(target: &mut Map<String, Value>, value: &Map<String, Value>) {
    for (key, value) in value {
        set_ci(target, key, value.clone());
    }
}

/// Only one element of a multi-valued attribute may be primary: the last one marked wins.
fn one_primary(elements: &mut [Value]) {
    let marked: Vec<usize> = elements
        .iter()
        .enumerate()
        .filter(|(_, element)| is_true(get_ci(element, "primary")))
        .map(|(index, _)| index)
        .collect();
    for index in marked.iter().rev().skip(1) {
        if let Some(object) = elements[*index].as_object_mut() {
            set_ci(object, "primary", Value::Bool(false));
        }
    }
}

fn set_or_drop(holder: &mut Map<String, Value>, attr: &str, elements: Vec<Value>) {
    if elements.is_empty() {
        delete_ci(holder, attr);
    } else {
        set_ci(holder, attr, Value::Array(elements));
    }
}

fn apply_at(
    resource: &mut Map<String, Value>,
    op: PatchOp,
    path: &super::filter::PatchPath,
    value: Option<&Value>,
    options: &PatchOptions,
) -> Result<(), ScimPatchError> {
    let Some(mut holder) = holder(resource, &path.path, options, op != PatchOp::Remove) else {
        return Ok(());
    };
    let result = apply_in_holder(&mut holder.object, op, path, value);
    write_holder(resource, holder);
    result
}

fn get_ci_map<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    object
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn apply_in_holder(
    holder: &mut Map<String, Value>,
    op: PatchOp,
    path: &super::filter::PatchPath,
    value: Option<&Value>,
) -> Result<(), ScimPatchError> {
    let attr = &path.path.attr;
    let current = get_ci_map(holder, attr).cloned();

    if let Some(filter) = &path.filter {
        let mut elements = flat(current.as_ref());
        let hit = |element: &Value| {
            matches(
                element,
                filter,
                EvalOptions::default(),
                Some(path.path.attr.as_str()),
            )
        };
        if op == PatchOp::Remove {
            if path.sub.is_none() {
                elements.retain(|element| !hit(element));
                set_or_drop(holder, attr, elements);
            } else {
                let sub = path.sub.as_deref().unwrap_or_default();
                match current {
                    Some(Value::Object(mut object)) => {
                        let element = Value::Object(object.clone());
                        if hit(&element) {
                            delete_ci(&mut object, sub);
                        }
                        set_ci(holder, attr, Value::Object(object));
                    }
                    Some(Value::Array(mut elements)) => {
                        for element in &mut elements {
                            if hit(element)
                                && let Some(object) = element.as_object_mut()
                            {
                                delete_ci(object, sub);
                            }
                        }
                        set_ci(holder, attr, Value::Array(elements));
                    }
                    _ => {}
                }
            }
            return Ok(());
        }
        let mut hits: Vec<usize> = elements
            .iter()
            .enumerate()
            .filter(|(_, element)| hit(element))
            .map(|(index, _)| index)
            .collect();
        if hits.is_empty() {
            // Entra replaces emails[type eq "work"].value on users that have no work address yet:
            // add one.
            let Some(seed) = seed_of(filter) else {
                return Err(ScimPatchError::new(
                    ScimPatchType::NoTarget,
                    format!("No value of {attr} matches the filter."),
                ));
            };
            let seed = Value::Object(seed);
            elements.push(seed);
            hits.push(elements.len() - 1);
        }
        for index in hits {
            let Some(object) = elements[index].as_object_mut() else {
                return Err(ScimPatchError::new(
                    ScimPatchType::InvalidPath,
                    format!("{attr} has no sub-attributes."),
                ));
            };
            if let Some(sub) = &path.sub {
                match value {
                    Some(value) => set_ci(object, sub, value.clone()),
                    None => delete_ci(object, sub),
                }
            } else if let Some(value) = value.and_then(Value::as_object) {
                merge_into(object, value);
            } else {
                return Err(ScimPatchError::new(
                    ScimPatchType::InvalidValue,
                    format!("The value for {attr}[...] must be an object."),
                ));
            }
        }
        one_primary(&mut elements);
        set_ci(holder, attr, Value::Array(elements));
        return Ok(());
    }

    if let Some(sub) = &path.path.sub {
        if op == PatchOp::Remove {
            match current {
                Some(Value::Object(mut object)) => {
                    delete_ci(&mut object, sub);
                    set_ci(holder, attr, Value::Object(object));
                }
                Some(Value::Array(mut elements)) => {
                    for element in &mut elements {
                        if let Some(object) = element.as_object_mut() {
                            delete_ci(object, sub);
                        }
                    }
                    set_ci(holder, attr, Value::Array(elements));
                }
                _ => {}
            }
            return Ok(());
        }
        match current {
            Some(Value::Array(mut elements)) => {
                for element in &mut elements {
                    if let Some(object) = element.as_object_mut() {
                        match value {
                            Some(value) => set_ci(object, sub, value.clone()),
                            None => delete_ci(object, sub),
                        }
                    }
                }
                set_ci(holder, attr, Value::Array(elements));
            }
            other => {
                let mut object = match other {
                    Some(Value::Object(object)) => object,
                    _ => Map::new(),
                };
                match value {
                    Some(value) => set_ci(&mut object, sub, value.clone()),
                    None => delete_ci(&mut object, sub),
                }
                set_ci(holder, attr, Value::Object(object));
            }
        }
        return Ok(());
    }

    if op == PatchOp::Remove {
        // Entra removes group members with path "members" and the members to remove as the value.
        if let Some(value) = value.filter(|value| !value.is_null())
            && let Some(Value::Array(elements)) = &current
        {
            let drop: HashSet<String> = flat(Some(value))
                .iter()
                .map(|element| js_string(value_of(element)))
                .collect();
            let kept = elements
                .iter()
                .filter(|element| !drop.contains(&js_string(value_of(element))))
                .cloned()
                .collect();
            set_or_drop(holder, attr, kept);
        } else {
            delete_ci(holder, attr);
        }
        return Ok(());
    }

    let multi = matches!(current, Some(Value::Array(_)))
        || matches!(value, Some(Value::Array(_)))
        || is_multi_attr(attr);
    if multi {
        let incoming = flat(value);
        if op == PatchOp::Replace {
            let mut incoming = incoming;
            one_primary(&mut incoming);
            set_or_drop(holder, attr, incoming);
            return Ok(());
        }
        let mut elements = flat(current.as_ref());
        for item in incoming {
            let key = json_key(&item);
            let same = elements.iter().position(|element| {
                json_key(element) == key
                    && (!is_obj(&item)
                        || !is_obj(element)
                        || type_string(element) == type_string(&item))
            });
            match same {
                None => elements.push(item),
                Some(index) => {
                    if let (Some(target), Some(item)) =
                        (elements[index].as_object_mut(), item.as_object())
                    {
                        merge_into(target, item);
                    }
                }
            }
        }
        one_primary(&mut elements);
        set_or_drop(holder, attr, elements);
        return Ok(());
    }
    // A complex attribute takes the given sub-attributes and keeps the others
    // (RFC 7644 §3.5.2.1 and §3.5.2.3).
    match (value, current) {
        (Some(Value::Object(value)), Some(Value::Object(mut current))) => {
            merge_into(&mut current, value);
            set_ci(holder, attr, Value::Object(current));
        }
        (Some(value), _) => set_ci(holder, attr, value.clone()),
        (None, _) => delete_ci(holder, attr),
    }
    Ok(())
}
