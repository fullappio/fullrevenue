//! SCIM resource shapes (`ee/server/scim/resources.ts`): errors, discovery documents
//! (RFC 7643 §5-§7), User and Group input validation, and attribute projection.
//!
//! Spec: `prd/enterprise/PRD.md` §6.

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::filter::{AttrPath, ScimFilterError, parse_attr_path};
use super::patch::{canonical_name, is_obj};
use crate::sso::is_email;

pub const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
pub const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
pub const ENTERPRISE_SCHEMA: &str = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";
pub const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
pub const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
pub const SPC_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
pub const RT_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
pub const SCHEMA_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Schema";
pub const DOCS: &str =
    "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/scim.md";

/// The largest page `count` can ask for.
pub const MAX_RESULTS: usize = 200;
/// The largest serialized attribute set a User may carry.
pub const MAX_DATA: usize = 64 * 1024;

/// The RFC 7644 `scimType` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScimType {
    Uniqueness,
    InvalidFilter,
    InvalidValue,
    InvalidSyntax,
    InvalidPath,
    NoTarget,
    Mutability,
    TooMany,
}

impl ScimType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uniqueness => "uniqueness",
            Self::InvalidFilter => "invalidFilter",
            Self::InvalidValue => "invalidValue",
            Self::InvalidSyntax => "invalidSyntax",
            Self::InvalidPath => "invalidPath",
            Self::NoTarget => "noTarget",
            Self::Mutability => "mutability",
            Self::TooMany => "tooMany",
        }
    }
}

/// A refused SCIM request. The route turns it into an RFC 7644 error body with this status.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ScimError {
    pub status: u16,
    pub message: String,
    pub scim_type: Option<ScimType>,
}

impl ScimError {
    pub fn new(status: u16, message: impl Into<String>, scim_type: Option<ScimType>) -> Self {
        Self {
            status,
            message: message.into(),
            scim_type,
        }
    }

    pub fn invalid_value(message: impl Into<String>) -> Self {
        Self::new(400, message, Some(ScimType::InvalidValue))
    }

    /// The 400 an unparseable `filter` query parameter becomes.
    pub fn invalid_filter(error: &ScimFilterError) -> Self {
        Self::new(400, error.message.clone(), Some(ScimType::InvalidFilter))
    }

    /// The RFC 7644 error body: `schemas`, `status` as a string, optional `scimType`, `detail`.
    pub fn body(&self) -> Value {
        error_body(
            self.status,
            &self.message,
            self.scim_type.map(ScimType::as_str),
        )
    }
}

pub fn error_body(status: u16, detail: &str, scim_type: Option<&str>) -> Value {
    let mut body = json!({
        "schemas": [ERROR_SCHEMA],
        "status": status.to_string(),
    });
    if let Some(scim_type) = scim_type {
        body["scimType"] = Value::String(scim_type.to_owned());
    }
    body["detail"] = Value::String(detail.to_owned());
    body
}

// ---- Discovery ----

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AttrDoc {
    pub name: String,
    #[serde(rename = "type")]
    pub attr_type: String,
    #[serde(rename = "multiValued")]
    pub multi_valued: bool,
    pub description: String,
    pub required: bool,
    #[serde(rename = "caseExact", skip_serializing_if = "Option::is_none")]
    pub case_exact: Option<bool>,
    #[serde(rename = "subAttributes", skip_serializing_if = "Option::is_none")]
    pub sub_attributes: Option<Vec<AttrDoc>>,
    #[serde(rename = "canonicalValues", skip_serializing_if = "Option::is_none")]
    pub canonical_values: Option<Vec<String>>,
    pub mutability: String,
    pub returned: String,
    pub uniqueness: String,
}

#[derive(Debug, Clone, Default)]
struct AttrOpts {
    name: &'static str,
    attr_type: Option<&'static str>,
    multi: bool,
    required: bool,
    case_exact: bool,
    mutability: Option<&'static str>,
    returned: Option<&'static str>,
    uniqueness: Option<&'static str>,
    sub: Option<Vec<AttrDoc>>,
    canonical: Option<Vec<String>>,
    description: Option<String>,
}

fn a(name: &'static str) -> AttrOpts {
    AttrOpts {
        name,
        ..AttrOpts::default()
    }
}

impl AttrOpts {
    fn type_(mut self, attr_type: &'static str) -> Self {
        self.attr_type = Some(attr_type);
        self
    }

    fn multi(mut self) -> Self {
        self.multi = true;
        self
    }

    fn required(mut self) -> Self {
        self.required = true;
        self
    }

    fn case_exact(mut self) -> Self {
        self.case_exact = true;
        self
    }

    fn mutability(mut self, mutability: &'static str) -> Self {
        self.mutability = Some(mutability);
        self
    }

    fn returned(mut self, returned: &'static str) -> Self {
        self.returned = Some(returned);
        self
    }

    fn uniqueness(mut self, uniqueness: &'static str) -> Self {
        self.uniqueness = Some(uniqueness);
        self
    }

    fn sub(mut self, sub: Vec<AttrDoc>) -> Self {
        self.sub = Some(sub);
        self
    }

    fn canonical(mut self, values: &[&str]) -> Self {
        self.canonical = Some(values.iter().map(|value| (*value).to_owned()).collect());
        self
    }

    fn desc(mut self, description: &str) -> Self {
        self.description = Some(description.to_owned());
        self
    }

    fn build(self) -> AttrDoc {
        AttrDoc {
            name: self.name.to_owned(),
            attr_type: self
                .attr_type
                .unwrap_or(if self.sub.is_some() {
                    "complex"
                } else {
                    "string"
                })
                .to_owned(),
            multi_valued: self.multi,
            description: self.description.unwrap_or_else(|| self.name.to_owned()),
            required: self.required,
            case_exact: self.sub.is_none().then_some(self.case_exact),
            sub_attributes: self.sub,
            canonical_values: self.canonical,
            mutability: self.mutability.unwrap_or("readWrite").to_owned(),
            returned: self.returned.unwrap_or("default").to_owned(),
            uniqueness: self.uniqueness.unwrap_or("none").to_owned(),
        }
    }
}

fn multi_sub(types: &[&str]) -> Vec<AttrDoc> {
    vec![
        a("value").build(),
        a("display").build(),
        a("type").canonical(types).build(),
        a("primary").type_("boolean").build(),
    ]
}

/// `GET /Schemas/{id}`, compared case-insensitively; `None` is the route's 404.
pub fn schema_doc(base: &str, id: &str) -> Option<Value> {
    schema_docs(base).into_iter().find(|schema| {
        schema["id"]
            .as_str()
            .is_some_and(|schema_id| schema_id.eq_ignore_ascii_case(id))
    })
}

fn user_attrs() -> Vec<AttrDoc> {
    vec![
        a("userName")
            .required()
            .uniqueness("server")
            .desc("Unique identifier for the user; usually the work email address.")
            .build(),
        a("name")
            .sub(vec![
                a("formatted").build(),
                a("familyName").build(),
                a("givenName").build(),
                a("middleName").build(),
                a("honorificPrefix").build(),
                a("honorificSuffix").build(),
            ])
            .build(),
        a("displayName").build(),
        a("nickName").build(),
        a("profileUrl").type_("reference").build(),
        a("title").build(),
        a("userType").build(),
        a("preferredLanguage").build(),
        a("locale").build(),
        a("timezone").build(),
        a("active")
            .type_("boolean")
            .desc("False removes the person's access to the organization's projects and ends their sessions.")
            .build(),
        a("password")
            .mutability("writeOnly")
            .returned("never")
            .desc("Ignored: FullRevenue accounts provisioned by SCIM sign in with single sign-on.")
            .build(),
        a("emails")
            .multi()
            .sub(multi_sub(&["work", "home", "other"]))
            .desc("The primary (or work, or first) address is the FullRevenue account's email.")
            .build(),
        a("phoneNumbers")
            .multi()
            .sub(multi_sub(&["work", "home", "mobile", "fax", "pager", "other"]))
            .build(),
        a("addresses")
            .multi()
            .sub(vec![
                a("formatted").build(),
                a("streetAddress").build(),
                a("locality").build(),
                a("region").build(),
                a("postalCode").build(),
                a("country").build(),
                a("type").canonical(&["work", "home", "other"]).build(),
                a("primary").type_("boolean").build(),
            ])
            .build(),
        a("groups")
            .multi()
            .mutability("readOnly")
            .sub(vec![
                a("value").mutability("readOnly").build(),
                a("$ref").type_("reference").mutability("readOnly").build(),
                a("display").mutability("readOnly").build(),
            ])
            .build(),
        a("roles").multi().sub(multi_sub(&[])).build(),
        a("entitlements").multi().sub(multi_sub(&[])).build(),
    ]
}

fn group_attrs() -> Vec<AttrDoc> {
    vec![
        a("displayName")
            .required()
            .uniqueness("server")
            .desc("Role mappings match groups by this name (case-insensitive).")
            .build(),
        a("members")
            .multi()
            .sub(vec![
                a("value").case_exact().mutability("immutable").build(),
                a("$ref").type_("reference").mutability("immutable").build(),
                a("display").mutability("readOnly").build(),
                a("type")
                    .canonical(&["User"])
                    .mutability("immutable")
                    .build(),
            ])
            .build(),
    ]
}

fn enterprise_attrs() -> Vec<AttrDoc> {
    vec![
        a("employeeNumber").build(),
        a("costCenter").build(),
        a("organization").build(),
        a("division").build(),
        a("department").build(),
        a("manager")
            .sub(vec![
                a("value").build(),
                a("$ref").type_("reference").build(),
                a("displayName").mutability("readOnly").build(),
            ])
            .build(),
    ]
}

/// `GET /Schemas`: the User, Group and Enterprise User schemas.
pub fn schema_docs(base: &str) -> Vec<Value> {
    let doc = |id: &str, name: &str, description: &str, attributes: Vec<AttrDoc>| {
        json!({
            "schemas": [SCHEMA_SCHEMA],
            "id": id,
            "name": name,
            "description": description,
            "attributes": attributes,
            "meta": { "resourceType": "Schema", "location": format!("{base}/Schemas/{id}") },
        })
    };
    vec![
        doc(USER_SCHEMA, "User", "User Account", user_attrs()),
        doc(GROUP_SCHEMA, "Group", "Group", group_attrs()),
        doc(
            ENTERPRISE_SCHEMA,
            "EnterpriseUser",
            "Enterprise User",
            enterprise_attrs(),
        ),
    ]
}

/// `GET /ResourceTypes`: User (with the Enterprise User extension) and Group.
pub fn resource_types(base: &str) -> Vec<Value> {
    vec![
        json!({
            "schemas": [RT_SCHEMA],
            "id": "User",
            "name": "User",
            "endpoint": "/Users",
            "description": "User Account",
            "schema": USER_SCHEMA,
            "schemaExtensions": [{ "schema": ENTERPRISE_SCHEMA, "required": false }],
            "meta": { "resourceType": "ResourceType", "location": format!("{base}/ResourceTypes/User") },
        }),
        json!({
            "schemas": [RT_SCHEMA],
            "id": "Group",
            "name": "Group",
            "endpoint": "/Groups",
            "description": "Group",
            "schema": GROUP_SCHEMA,
            "schemaExtensions": [],
            "meta": { "resourceType": "ResourceType", "location": format!("{base}/ResourceTypes/Group") },
        }),
    ]
}

/// `GET /ResourceTypes/{name}`, compared case-insensitively; `None` is the route's 404.
pub fn resource_type(base: &str, name: &str) -> Option<Value> {
    resource_types(base).into_iter().find(|resource_type| {
        resource_type["id"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(name))
    })
}

/// `GET /ServiceProviderConfig`: PATCH, filters and ETags; no bulk, sorting or password changes.
pub fn service_provider_config(base: &str) -> Value {
    json!({
        "schemas": [SPC_SCHEMA],
        "documentationUri": DOCS,
        "patch": { "supported": true },
        "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
        "filter": { "supported": true, "maxResults": MAX_RESULTS },
        "changePassword": { "supported": false },
        "sort": { "supported": false },
        "etag": { "supported": true },
        "authenticationSchemes": [{
            "type": "oauthbearertoken",
            "name": "OAuth Bearer Token",
            "description": "A SCIM token created in the FullRevenue dashboard (Organization settings, SCIM).",
            "specUri": "https://www.rfc-editor.org/info/rfc6750",
            "documentationUri": DOCS,
            "primary": true,
        }],
        "meta": { "resourceType": "ServiceProviderConfig", "location": format!("{base}/ServiceProviderConfig") },
    })
}

// ---- Input ----

/// Attributes the server owns or never keeps.
const DROP: &[&str] = &["id", "meta", "schemas", "password", "groups"];
const MULTI_INPUT: &[&str] = &[
    "emails",
    "phoneNumbers",
    "addresses",
    "roles",
    "entitlements",
];

fn js_number(value: &serde_json::Number) -> String {
    if let Some(value) = value.as_i64() {
        return value.to_string();
    }
    if let Some(value) = value.as_u64() {
        return value.to_string();
    }
    value
        .as_f64()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

pub fn to_bool(value: &Value, attr: &str) -> Result<bool, ScimError> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::String(value) if value.trim().eq_ignore_ascii_case("true") => Ok(true),
        Value::String(value) if value.trim().eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(ScimError::invalid_value(format!(
            "{attr} must be true or false."
        ))),
    }
}

/// Copies a value with known attribute names in their canonical spelling; drops nulls
/// (unassigned).
fn canon(value: &Value, depth: usize) -> Result<Value, ScimError> {
    if depth > 6 {
        return Err(ScimError::invalid_value(
            "The resource is nested too deeply.",
        ));
    }
    match value {
        Value::Array(items) => Ok(Value::Array(
            items
                .iter()
                .filter(|item| !item.is_null())
                .map(|item| canon(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Value::Object(object) => {
            let mut out = Map::new();
            for (key, value) in object {
                if value.is_null() {
                    continue;
                }
                let name = if key.eq_ignore_ascii_case(ENTERPRISE_SCHEMA) {
                    ENTERPRISE_SCHEMA.to_owned()
                } else {
                    canonical_name(key)
                        .map(str::to_owned)
                        .unwrap_or_else(|| key.clone())
                };
                out.insert(name, canon(value, depth + 1)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

pub fn canonicalize(value: &Value) -> Result<Value, ScimError> {
    canon(value, 0)
}

fn opt_string(value: Option<&Value>, attr: &str) -> Result<Option<String>, ScimError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) => {
            if value.chars().count() > 512 {
                return Err(ScimError::invalid_value(format!(
                    "{attr} is longer than 512 characters."
                )));
            }
            Ok(Some(value.clone()))
        }
        Some(Value::Number(value)) => Ok(Some(js_number(value))),
        Some(_) => Err(ScimError::invalid_value(format!(
            "{attr} must be a string."
        ))),
    }
}

/// A validated User resource from POST, PUT or the result of a PATCH.
#[derive(Debug, Clone, PartialEq)]
pub struct UserInput {
    pub user_name: String,
    pub external_id: Option<String>,
    pub active: bool,
    /// Every attribute the server keeps, canonical spelling, without `id`, `meta`, `schemas`,
    /// `password`, `groups`, `userName`, `externalId` or `active`.
    pub data: Map<String, Value>,
}

impl UserInput {
    /// `userName.toLowerCase()`, the uniqueness key.
    pub fn user_name_key(&self) -> String {
        self.user_name.to_lowercase()
    }
}

pub fn user_input(body: &Value) -> Result<UserInput, ScimError> {
    if !is_obj(body) {
        return Err(ScimError::new(
            400,
            "The request body must be a User object.",
            Some(ScimType::InvalidSyntax),
        ));
    }
    let canonical = canonicalize(body)?;
    let object = canonical.as_object().expect("canonicalized object");
    let user_name = opt_string(object.get("userName"), "userName")?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ScimError::invalid_value("userName is required."))?;
    let external_id = opt_string(object.get("externalId"), "externalId")?;
    let active = match object.get("active") {
        None => true,
        Some(value) => to_bool(value, "active")?,
    };
    let mut data = Map::new();
    for (key, value) in object {
        if DROP.contains(&key.as_str())
            || key == "userName"
            || key == "externalId"
            || key == "active"
        {
            continue;
        }
        data.insert(key.clone(), value.clone());
    }
    for key in MULTI_INPUT {
        let Some(value) = data.get(*key) else {
            continue;
        };
        let mut elements = match value {
            Value::Array(items) => items.clone(),
            other => vec![other.clone()],
        };
        if !elements.iter().all(Value::is_object) {
            return Err(ScimError::invalid_value(format!(
                "{key} must be an array of objects."
            )));
        }
        for element in &mut elements {
            if let Some(primary) = element
                .as_object_mut()
                .and_then(|object| object.get_mut("primary"))
            {
                let parsed = to_bool(primary, &format!("{key}.primary"))?;
                *primary = Value::Bool(parsed);
            }
        }
        data.insert((*key).to_owned(), Value::Array(elements));
    }
    if data.get("name").is_some_and(|name| !name.is_object()) {
        return Err(ScimError::invalid_value("name must be an object."));
    }
    if data
        .get(ENTERPRISE_SCHEMA)
        .is_some_and(|extension| !extension.is_object())
    {
        return Err(ScimError::invalid_value(format!(
            "{ENTERPRISE_SCHEMA} must be an object."
        )));
    }
    let serialized = serde_json::to_string(&Value::Object(data.clone())).unwrap_or_default();
    if serialized.chars().count() > MAX_DATA {
        return Err(ScimError::invalid_value(
            "The user's attributes are larger than 64 KB.",
        ));
    }
    Ok(UserInput {
        user_name,
        external_id,
        active,
        data,
    })
}

/// The account's email: the primary address, else the work address, else the first one, else
/// `userName` when it is an address.
pub fn email_of(user: &UserInput) -> Option<String> {
    let emails: Vec<&Map<String, Value>> = user
        .data
        .get("emails")
        .and_then(Value::as_array)
        .map(|emails| {
            emails
                .iter()
                .filter_map(Value::as_object)
                .filter(|email| {
                    email
                        .get("value")
                        .and_then(Value::as_str)
                        .is_some_and(|value| is_email(value.trim()))
                })
                .collect()
        })
        .unwrap_or_default();
    let pick = emails
        .iter()
        .find(|email| email.get("primary") == Some(&Value::Bool(true)))
        .or_else(|| {
            emails.iter().find(|email| {
                email
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|value| value.eq_ignore_ascii_case("work"))
            })
        })
        .or_else(|| emails.first());
    if let Some(email) = pick {
        return email
            .get("value")
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned());
    }
    if is_email(&user.user_name) {
        return Some(user.user_name.clone());
    }
    None
}

fn slice_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

pub fn display_name_of(user: &UserInput) -> Option<String> {
    if let Some(display_name) = user.data.get("displayName").and_then(Value::as_str)
        && !display_name.trim().is_empty()
    {
        return Some(slice_chars(display_name.trim(), 100));
    }
    let name = user.data.get("name").and_then(Value::as_object);
    if let Some(formatted) = name
        .and_then(|name| name.get("formatted"))
        .and_then(Value::as_str)
        && !formatted.trim().is_empty()
    {
        return Some(slice_chars(formatted.trim(), 100));
    }
    let parts: Vec<&str> = ["givenName", "familyName"]
        .iter()
        .filter_map(|key| name.and_then(|name| name.get(*key)).and_then(Value::as_str))
        .filter(|part| !part.trim().is_empty())
        .collect();
    let joined = parts.join(" ").trim().to_owned();
    (!joined.is_empty()).then(|| slice_chars(&joined, 100))
}

/// A validated Group resource.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupInput {
    pub display_name: String,
    pub external_id: Option<String>,
    /// SCIM User ids, deduplicated, in the order the client sent them.
    pub members: Vec<String>,
}

impl GroupInput {
    /// `displayName.toLowerCase()`, the uniqueness key and the role-mapping key.
    pub fn display_name_key(&self) -> String {
        self.display_name.to_lowercase()
    }
}

pub fn group_input(body: &Value) -> Result<GroupInput, ScimError> {
    if !is_obj(body) {
        return Err(ScimError::new(
            400,
            "The request body must be a Group object.",
            Some(ScimType::InvalidSyntax),
        ));
    }
    let canonical = canonicalize(body)?;
    let object = canonical.as_object().expect("canonicalized object");
    let display_name = opt_string(object.get("displayName"), "displayName")?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ScimError::invalid_value("displayName is required."))?;
    if display_name.chars().count() > 256 {
        return Err(ScimError::invalid_value(
            "displayName is longer than 256 characters.",
        ));
    }
    let raw = match object.get("members") {
        None => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(value) => vec![value.clone()],
    };
    if raw.len() > 50_000 {
        return Err(ScimError::invalid_value(
            "A group can have at most 50000 members.",
        ));
    }
    let mut members = Vec::new();
    for member in &raw {
        let value = if member.is_object() {
            member.get("value")
        } else {
            Some(member)
        };
        let Some(Value::String(value)) = value.filter(|value| !value.is_null()) else {
            return Err(ScimError::invalid_value(
                "Each member needs a value: the id of a SCIM User.",
            ));
        };
        if value.is_empty() {
            return Err(ScimError::invalid_value(
                "Each member needs a value: the id of a SCIM User.",
            ));
        }
        if member
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("group"))
        {
            return Err(ScimError::invalid_value(
                "Nested groups are not supported; add the group's users instead.",
            ));
        }
        if !members.contains(value) {
            members.push(value.clone());
        }
    }
    Ok(GroupInput {
        display_name,
        external_id: opt_string(object.get("externalId"), "externalId")?,
        members,
    })
}

// ---- Output ----

const ALWAYS: &[&str] = &["id", "schemas"];

fn attr_list(raw: Option<&str>) -> Result<Option<Vec<AttrPath>>, ScimError> {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            parse_attr_path(part).map_err(|error| {
                ScimError::invalid_value(if error.message.is_empty() {
                    "attributes is not a list of attribute names.".to_owned()
                } else {
                    error.message
                })
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// The actual spelling of `key` in `object`, case-insensitively.
fn key_ci(object: &Map<String, Value>, key: &str) -> Option<String> {
    object
        .keys()
        .find(|name| name.eq_ignore_ascii_case(key))
        .cloned()
}

/// `{ sk: e[sk] }` for a sub-attribute, when the element has it.
fn pick_sub(element: &Map<String, Value>, sub: &str) -> Option<Value> {
    let key = key_ci(element, sub)?;
    let mut out = Map::new();
    out.insert(key.clone(), element[&key].clone());
    Some(Value::Object(out))
}

fn merge_object(base: &mut Map<String, Value>, extra: Option<Value>) {
    if let Some(Value::Object(extra)) = extra {
        for (key, value) in extra {
            base.insert(key, value);
        }
    }
}

/// Applies the `attributes` and `excludedAttributes` query parameters (RFC 7644 §3.4.2.5).
pub fn project(
    resource: &Value,
    core_schema: &str,
    attributes: Option<&str>,
    excluded: Option<&str>,
) -> Result<Value, ScimError> {
    let only = attr_list(attributes)?;
    let skip = attr_list(excluded)?;
    let source = resource.as_object().cloned().unwrap_or_default();
    let extension_key = |path: &AttrPath| -> Option<String> {
        match &path.schema {
            Some(schema) if !schema.eq_ignore_ascii_case(core_schema) => key_ci(&source, schema),
            _ => Some(String::new()),
        }
    };
    if let Some(only) = only {
        let mut out = Map::new();
        if let Some(schemas) = source.get("schemas") {
            out.insert("schemas".to_owned(), schemas.clone());
        }
        if let Some(id) = source.get("id") {
            out.insert("id".to_owned(), id.clone());
        }
        for path in only {
            let Some(holder_key) = extension_key(&path) else {
                continue;
            };
            let holder = if holder_key.is_empty() {
                &source
            } else {
                let Some(holder) = source.get(&holder_key).and_then(Value::as_object) else {
                    continue;
                };
                holder
            };
            let Some(key) = key_ci(holder, &path.attr) else {
                continue;
            };
            if ALWAYS.contains(&key.as_str()) {
                continue;
            }
            let value = &holder[&key];
            let sub = path.sub.as_deref();
            let dst = if holder_key.is_empty() {
                &mut out
            } else {
                if !out.contains_key(&holder_key) {
                    out.insert(holder_key.clone(), Value::Object(Map::new()));
                }
                out.get_mut(&holder_key)
                    .and_then(Value::as_object_mut)
                    .expect("inserted object")
            };
            let Some(sub) = sub else {
                dst.insert(key, value.clone());
                continue;
            };
            match value {
                Value::Array(elements) => {
                    let previous: Vec<Value> = dst
                        .get(&key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_else(|| {
                            elements.iter().map(|_| Value::Object(Map::new())).collect()
                        });
                    let projected = elements
                        .iter()
                        .enumerate()
                        .map(|(index, element)| {
                            let mut base = previous
                                .get(index)
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            if let Some(element) = element.as_object() {
                                merge_object(&mut base, pick_sub(element, sub));
                            }
                            Value::Object(base)
                        })
                        .collect();
                    dst.insert(key, Value::Array(projected));
                }
                Value::Object(element) => {
                    let mut base = dst
                        .get(&key)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    merge_object(&mut base, pick_sub(element, sub));
                    dst.insert(key, Value::Object(base));
                }
                _ => {
                    let base = dst
                        .get(&key)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    dst.insert(key, Value::Object(base));
                }
            }
        }
        return Ok(Value::Object(out));
    }
    if let Some(skip) = skip {
        let mut out = source;
        for path in skip {
            let Some(holder_key) = extension_key_with(&out, core_schema, &path) else {
                continue;
            };
            if holder_key.is_empty() {
                drop_attributes(&mut out, &path, true);
            } else if let Some(holder) = out.get_mut(&holder_key).and_then(Value::as_object_mut) {
                drop_attributes(holder, &path, false);
            }
        }
        return Ok(Value::Object(out));
    }
    Ok(Value::Object(source))
}

fn extension_key_with(
    source: &Map<String, Value>,
    core_schema: &str,
    path: &AttrPath,
) -> Option<String> {
    match &path.schema {
        Some(schema) if !schema.eq_ignore_ascii_case(core_schema) => key_ci(source, schema),
        _ => Some(String::new()),
    }
}

fn drop_attributes(object: &mut Map<String, Value>, path: &AttrPath, top: bool) {
    let Some(key) = key_ci(object, &path.attr) else {
        return;
    };
    if top && ALWAYS.contains(&key.as_str()) {
        return;
    }
    let Some(sub) = path.sub.as_deref() else {
        object.remove(&key);
        return;
    };
    if let Some(value) = object.get_mut(&key) {
        match value {
            Value::Array(elements) => {
                for element in elements {
                    if let Some(element) = element.as_object_mut()
                        && let Some(sub_key) = key_ci(element, sub)
                    {
                        element.remove(&sub_key);
                    }
                }
            }
            Value::Object(element) => {
                if let Some(sub_key) = key_ci(element, sub) {
                    element.remove(&sub_key);
                }
            }
            _ => {}
        }
    }
}
