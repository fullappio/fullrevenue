//! The API v2 paywall writes the dashboard's Paywalls page and editor call: create, update (revision
//! guarded), delete, attach/detach an offering, publish/unpublish, duplicate, named snapshots,
//! the template form, and the AI generation preflight.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/paywalls.ts` (`CreateEmpty`, `CreateDraft`, `Update`, `Duplicate`,
//!   `Attach`, `NewVersion`, `GenerateIn`, `sizeCheck`, `newContent`, the handlers and their body
//!   quirks);
//! - `apps/server/src/services/paywalls.ts` (`emptyComponentsConfig`, `newContent`);
//! - `apps/server/src/services/rate-limit.ts` (`hit`) through [`fr_db::rate_limit`];
//! - `packages/core/src/paywalls/validate.ts` through [`fr_paywalls::validate_paywall`];
//! - `apps/server/src/services/paywall-ai.ts` (`paywallModelFromEnv` picking, already in
//!   [`crate::AppState::paywall_ai`]).
//!
//! Wire rules kept exactly:
//! - the revision guard: a body whose `revision` is not the row's answers 409
//!   `resource_already_exists` naming `revision`, checked after the 1 MB size check, exactly like the
//!   TypeScript;
//! - every update bumps the draft's and the row's revision; the draft starts from the published
//!   version (or a fresh empty document) when there are no unpublished changes;
//! - an offering has at most one paywall: a taken offering is a 409 naming `offering_id`;
//! - validation failures are the first zod issue (`param: message`), and the create route's
//!   `.catch(() => ({}))` quirk is kept: malformed JSON is an empty body there, while every other
//!   write answers 400 `invalid_request`;
//! - publish validates the draft against the offering's packages and answers 422 naming the first
//!   problem (with `and N more; POST /paywalls/validate lists them`); unpublish keeps the content as
//!   the draft unless a newer draft exists;
//! - the AI route answers the TypeScript's exact 503 when no model is configured, and performs the
//!   same body validation, offering/package checks and four rate limits (project per 5 s, project
//!   per day, user per day, server per day) before the model call;
//! - `deleted_at`, `created_at` and `published_at` are the request time in milliseconds.
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - `POST /paywalls/validate` with `repair: true` runs [`fr_paywalls::repair_paywall`] first and
//!   answers its fixes and the repaired document beside the validation;
//! - the AI call itself is not wired: with a model configured the route passes every check
//!   (including the rate limits) and then answers the TypeScript's generic 502
//!   "The language model did not finish the paywall. Try again." so no call is attempted;
//! - the media assets and fonts endpoints (`media_assets`, `fonts`) are separate blocks;
//! - the audit log middleware and the Cloud go-live gate (402) are v2-wide gaps already recorded in
//!   [`crate::v2`].
//!
//! Key order note: `serde_json` sorts object keys, so a body with several unknown keys lists them
//! alphabetically where zod lists them in input order; a single unknown key (what the dashboard
//! sends) is identical.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fr_db::paywalls::{NewPaywall, PaywallRow, PaywallVersionRow, PaywallWrite};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::paywalls::{PAYWALL_AI_MAX_PROMPT, paywall_json};
use crate::v2::{
    self, V2Error, authorize, authorize_principal, database, not_found, paginate, read_json,
    request_now, utf16_len, zod_issue, zod_type,
};

/// The routes this module owns (merged by [`crate::router_with_state`]). `axum` merges new methods
/// into the read paths registered by [`crate::paywalls`].
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/paywalls", post(create))
        .route(
            "/v2/projects/{project_id}/paywalls/validate",
            post(validate),
        )
        // The TypeScript is PATCH-only; POST is accepted as an alias for the same body.
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}",
            patch(update).post(update).delete(delete),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/generate",
            post(generate),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/actions/publish",
            post(publish),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/actions/unpublish",
            post(unpublish),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/actions/attach_offering",
            post(attach_offering),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/actions/detach_offering",
            post(detach_offering),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/actions/duplicate",
            post(duplicate),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/versions",
            post(save_version).get(list_versions),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/versions/{version_id}",
            get(get_version),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/versions/{version_id}/actions/restore",
            post(restore_version),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}/template",
            get(get_template).put(put_template),
        )
}

const READ_WRITE: &str = "project_configuration:offerings:read_write";
const READ: &str = "project_configuration:offerings:read";

/// Every SDK downloads a published paywall with the offerings and remote config; real ones are
/// 10-200 KB (`MAX_CONTENT`).
const MAX_CONTENT: usize = 1_000_000;

/// `z.string().min(2).max(20)` territory for locale ids; the AI body's limit.
const LOCALE_MAX: usize = 20;

// ---- Error helpers --------------------------------------------------------------------------

/// `conflict(message, param)` (`routes/v2/common.ts`): 409 `resource_already_exists`.
fn conflict(message: impl Into<String>, param: &str) -> V2Error {
    V2Error {
        status: StatusCode::CONFLICT,
        kind: "resource_already_exists",
        message: message.into(),
        param: Some(param.to_owned()),
        retryable: false,
    }
}

/// `new V2Error(422, "unprocessable_entity_error", …)`.
fn unprocessable(message: impl Into<String>, param: Option<&str>) -> V2Error {
    V2Error {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        kind: "unprocessable_entity_error",
        message: message.into(),
        param: param.map(str::to_owned),
        retryable: false,
    }
}

/// `new V2Error(429, "rate_limit_error", …, undefined, true)`.
fn rate_limited(message: &str) -> V2Error {
    V2Error {
        status: StatusCode::TOO_MANY_REQUESTS,
        kind: "rate_limit_error",
        message: message.to_owned(),
        param: None,
        retryable: true,
    }
}

/// `new V2Error(status, "server_error", message, undefined, retryable)`.
fn server_error(status: StatusCode, message: impl Into<String>, retryable: bool) -> V2Error {
    V2Error {
        status,
        kind: "server_error",
        message: message.into(),
        param: None,
        retryable,
    }
}

/// One zod issue while a body is parsed: the parameter path and the message (no status yet, because
/// the create route prefixes them differently from `body(c, schema)`).
#[derive(Debug)]
struct FieldIssue {
    param: String,
    message: String,
}

impl FieldIssue {
    fn at(param: &str, message: impl Into<String>) -> Self {
        Self {
            param: param.to_owned(),
            message: message.into(),
        }
    }

    /// `Expected <type>, received <actual>`.
    fn kind(param: &str, expected: &str, value: &Value) -> Self {
        Self::at(
            param,
            format!("Expected {expected}, received {}", zod_type(value)),
        )
    }
}

/// `body(c, schema)`: the issue as `param: message` with the parameter (or the bare message when the
/// issue is on the root object).
fn body_issue(issue: FieldIssue) -> V2Error {
    zod_issue(&issue.param, issue.message)
}

/// The create route's `paramError(`${path}: ${message}`, path || fallback)`.
fn create_issue(issue: FieldIssue, fallback: Option<&str>) -> V2Error {
    let param = if issue.param.is_empty() {
        fallback.map(str::to_owned)
    } else {
        Some(issue.param.clone())
    };
    V2Error {
        status: StatusCode::BAD_REQUEST,
        kind: "parameter_error",
        message: format!("{}: {}", issue.param, issue.message),
        param,
        retryable: false,
    }
}

// ---- Field parsers (the zod shapes) ---------------------------------------------------------

/// The root object (`z.object(...)` at the top level): a non-object is one issue on the empty path.
fn root_object(value: &Value) -> Result<&Map<String, Value>, FieldIssue> {
    value
        .as_object()
        .ok_or_else(|| FieldIssue::kind("", "object", value))
}

/// `z.record(z.unknown())`: an object.
fn record_field(value: &Value, param: &str) -> Result<Value, FieldIssue> {
    if value.is_object() {
        Ok(value.clone())
    } else {
        Err(FieldIssue::kind(param, "object", value))
    }
}

/// `z.record(z.record(z.unknown()))`: every locale is an object.
fn localizations_field(value: &Value, param: &str) -> Result<Value, FieldIssue> {
    let locales = value
        .as_object()
        .ok_or_else(|| FieldIssue::kind(param, "object", value))?;
    for (locale, table) in locales {
        if !table.is_object() {
            return Err(FieldIssue::kind(
                &format!("{param}.{locale}"),
                "object",
                table,
            ));
        }
    }
    Ok(value.clone())
}

/// `z.string().min(min).max(max)`, optional, nullable when asked.
fn string_field(
    value: Option<&Value>,
    param: &str,
    min: usize,
    max: usize,
    nullable: bool,
) -> Result<Option<Option<String>>, FieldIssue> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return if nullable {
            Ok(Some(None))
        } else {
            Err(FieldIssue::kind(param, "string", value))
        };
    }
    let Value::String(text) = value else {
        return Err(FieldIssue::kind(param, "string", value));
    };
    string_length(param, text, min, max)?;
    Ok(Some(Some(text.clone())))
}

/// `z.string().min(min).max(max)` without an option: missing is `Required`.
fn required_string(
    value: Option<&Value>,
    param: &str,
    min: usize,
    max: usize,
) -> Result<String, FieldIssue> {
    match value {
        None => Err(FieldIssue::at(param, "Required")),
        Some(value) => match string_field(Some(value), param, min, max, false)? {
            Some(Some(text)) => Ok(text),
            _ => unreachable!("a non-nullable string field answers Some(Some)"),
        },
    }
}

fn string_length(param: &str, text: &str, min: usize, max: usize) -> Result<(), FieldIssue> {
    let length = utf16_len(text);
    if length < min {
        return Err(FieldIssue::at(
            param,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if length > max {
        return Err(FieldIssue::at(
            param,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(())
}

/// `z.boolean().optional()`.
fn bool_field(value: Option<&Value>, param: &str) -> Result<Option<bool>, FieldIssue> {
    match value {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(other) => Err(FieldIssue::kind(param, "boolean", other)),
    }
}

/// `z.record(z.unknown()).nullable().optional()`: absent, `null`, or an object.
fn nullable_record_field(
    value: Option<&Value>,
    param: &str,
) -> Result<Option<Option<Value>>, FieldIssue> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(other) => Ok(Some(Some(record_field(other, param)?))),
    }
}

/// The keys a strict object does not know, as zod reports them.
fn reject_unknown_keys(
    object: &Map<String, Value>,
    known: &[&str],
    param: &str,
) -> Result<(), FieldIssue> {
    let unknown: Vec<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| !known.contains(key))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let quoted = unknown
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(FieldIssue::at(
        param,
        format!("Unrecognized key(s) in object: {quoted}"),
    ))
}

/// `z.number().int()`: the JavaScript number that must be an integer (a revision).
fn integer_field(value: Option<&Value>, param: &str) -> Result<f64, FieldIssue> {
    let Some(value) = value else {
        return Err(FieldIssue::at(param, "Required"));
    };
    let Value::Number(number) = value else {
        return Err(FieldIssue::kind(param, "number", value));
    };
    let number = number
        .as_f64()
        .expect("a JSON number is an f64 the schema accepts");
    if number.fract() != 0.0 {
        return Err(FieldIssue::at(param, "Expected integer, received float"));
    }
    Ok(number)
}

/// `z.enum(values).optional()`.
fn enum_field(
    value: Option<&Value>,
    param: &str,
    values: &[&str],
) -> Result<Option<String>, FieldIssue> {
    let Some(value) = value else {
        return Ok(None);
    };
    let expected = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    match value {
        Value::String(text) if values.contains(&text.as_str()) => Ok(Some(text.clone())),
        Value::String(text) => Err(FieldIssue::at(
            param,
            format!("Invalid enum value. Expected {expected}, received '{text}'"),
        )),
        other => Err(FieldIssue::at(
            param,
            format!("Expected {expected}, received {}", zod_type(other)),
        )),
    }
}

/// `sizeCheck`: the two content members, serialized as `[components_config, localizations]`, must
/// stay under 1 MB (`JSON.stringify([...]).length`).
fn size_check(
    components_config: Option<&Value>,
    localizations: Option<&Value>,
) -> Result<(), V2Error> {
    let pair = json!([
        components_config.cloned().unwrap_or(Value::Null),
        localizations.cloned().unwrap_or(Value::Null),
    ]);
    let length = utf16_len(&serde_json::to_string(&pair).unwrap_or_default());
    if length > MAX_CONTENT {
        return Err(V2Error::param(
            "components_config and components_localizations together are larger than 1 MB.",
            "components_config",
        ));
    }
    Ok(())
}

// ---- The paywall content document -----------------------------------------------------------

/// `emptyComponentsConfig()`: an empty vertical stack on a white background.
fn empty_components_config() -> Value {
    json!({
        "base": {
            "background": {"type": "color", "value": {"light": {"type": "hex", "value": "#ffffffff"}}},
            "stack": {
                "id": "root", "type": "stack", "components": [],
                "dimension": {"type": "vertical", "alignment": "center", "distribution": "center"},
                "size": {"width": {"type": "fill"}, "height": {"type": "fill"}},
                "spacing": 16, "margin": {}, "padding": {},
            },
        },
    })
}

/// `newContent(over)`: the defaults every new draft carries, then the overrides.
fn new_content(over: &[(&str, Value)]) -> Value {
    let mut content = Map::new();
    content.insert("components_config".to_owned(), empty_components_config());
    content.insert("components_localizations".to_owned(), json!({"en_US": {}}));
    content.insert("default_locale".to_owned(), json!("en_US"));
    content.insert("automatically_scale_font_size".to_owned(), json!(true));
    content.insert("exit_offers".to_owned(), Value::Null);
    content.insert("state_declarations".to_owned(), Value::Null);
    content.insert("play_store_product_change_mode".to_owned(), Value::Null);
    content.insert("revision".to_owned(), json!(1));
    for (key, value) in over {
        content.insert((*key).to_owned(), value.clone());
    }
    Value::Object(content)
}

/// The content a draft starts from when the paywall has neither a draft nor a published version.
fn base_content(paywall: &PaywallRow) -> Value {
    paywall
        .draft
        .clone()
        .or_else(|| paywall.published.clone())
        .unwrap_or_else(|| new_content(&[]))
}

// ---- The offering lookup --------------------------------------------------------------------

/// `offeringOf(projectId, ref)`: the offering, then the paywall that already holds it.
async fn offering_of(
    client: &fr_db::Client,
    project_id: &str,
    reference: &str,
) -> Result<fr_db::paywalls::OfferingRefRow, V2Error> {
    let offering = fr_db::paywalls::offering(client, project_id, reference)
        .await?
        .ok_or_else(|| not_found("Offering"))?;
    Ok(offering)
}

/// The paywall already attached to the offering, if any (`taken`).
async fn taken_by(client: &fr_db::Client, offering_id: &str) -> Result<Option<String>, V2Error> {
    Ok(fr_db::paywalls::paywall_for_offering(client, offering_id).await?)
}

// ---- Create ---------------------------------------------------------------------------------

/// The parsed `CreateDraft` body.
#[derive(Debug)]
struct CreateDraft {
    offering_id: Option<Option<String>>,
    name: Option<Option<String>>,
    components_config: Value,
    components_localizations: Value,
    default_locale: Option<String>,
    automatically_scale_font_size: Option<bool>,
}

/// `CreateDraft.safeParse`.
fn parse_create_draft(value: &Value) -> Result<CreateDraft, FieldIssue> {
    let object = root_object(value)?;
    let offering_id = string_field(object.get("offering_id"), "offering_id", 1, 200, true)?;
    let name = string_field(object.get("name"), "name", 1, 255, true)?;
    let components_config = match object.get("components_config") {
        None => return Err(FieldIssue::at("components_config", "Required")),
        Some(value) => record_field(value, "components_config")?,
    };
    let components_localizations = match object.get("components_localizations") {
        None => return Err(FieldIssue::at("components_localizations", "Required")),
        Some(value) => localizations_field(value, "components_localizations")?,
    };
    let default_locale = string_field(
        object.get("default_locale"),
        "default_locale",
        1,
        255,
        false,
    )?
    .flatten();
    let automatically_scale_font_size = bool_field(
        object.get("automatically_scale_font_size"),
        "automatically_scale_font_size",
    )?;
    reject_unknown_keys(
        object,
        &[
            "offering_id",
            "name",
            "components_config",
            "components_localizations",
            "default_locale",
            "automatically_scale_font_size",
        ],
        "",
    )?;
    Ok(CreateDraft {
        offering_id,
        name,
        components_config,
        components_localizations,
        default_locale,
        automatically_scale_font_size,
    })
}

/// The parsed `CreateEmpty` body.
#[derive(Debug)]
struct CreateEmpty {
    offering_id: String,
    automatically_scale_font_size: Option<bool>,
}

/// `CreateEmpty.safeParse`.
fn parse_create_empty(value: &Value) -> Result<CreateEmpty, FieldIssue> {
    let object = root_object(value)?;
    let offering_id = required_string(object.get("offering_id"), "offering_id", 1, 200)?;
    let automatically_scale_font_size = bool_field(
        object.get("automatically_scale_font_size"),
        "automatically_scale_font_size",
    )?;
    reject_unknown_keys(
        object,
        &["offering_id", "automatically_scale_font_size"],
        "",
    )?;
    Ok(CreateEmpty {
        offering_id,
        automatically_scale_font_size,
    })
}

/// The parsed `CreateFromTemplate` body (the gallery extension).
#[derive(Debug, Default)]
struct TemplateOptionsBody {
    app_name: Option<String>,
    accent_color: Option<String>,
    background_color: Option<String>,
    text_color: Option<String>,
    terms_url: Option<String>,
    privacy_url: Option<String>,
    image_url: Option<String>,
    image_width: Option<f64>,
    image_height: Option<f64>,
    locale: Option<String>,
}

#[derive(Debug)]
struct CreateFromTemplate {
    offering_id: Option<Option<String>>,
    template_id: String,
    name: Option<Option<String>>,
    template_options: Option<TemplateOptionsBody>,
}

/// `Hex`: `#rrggbb` or `#rrggbbaa`, the `#` optional.
fn hex_field(value: Option<&Value>, param: &str) -> Result<Option<String>, FieldIssue> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Value::String(text) = value else {
        return Err(FieldIssue::kind(param, "string", value));
    };
    let body = text.strip_prefix('#').unwrap_or(text);
    let valid = (body.len() == 6 || body.len() == 8) && body.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid {
        return Err(FieldIssue::at(
            param,
            "must be a hex colour such as #112233",
        ));
    }
    Ok(Some(text.clone()))
}

/// `HttpsUrl`: `z.string().url().max(2000).refine(http(s))`, in the checks' order.
fn https_url_field(value: Option<&Value>, param: &str) -> Result<Option<String>, FieldIssue> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Value::String(text) = value else {
        return Err(FieldIssue::kind(param, "string", value));
    };
    if url::Url::parse(text).is_err() {
        return Err(FieldIssue::at(param, "Invalid url"));
    }
    if utf16_len(text) > 2000 {
        return Err(FieldIssue::at(
            param,
            "String must contain at most 2000 character(s)",
        ));
    }
    if !(text.starts_with("http://") || text.starts_with("https://")) {
        return Err(FieldIssue::at(param, "must be an http or https URL"));
    }
    Ok(Some(text.clone()))
}

/// `z.number().int().positive().max(10000)`.
fn positive_int_field(
    value: Option<&Value>,
    param: &str,
    max: f64,
) -> Result<Option<f64>, FieldIssue> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Value::Number(number) = value else {
        return Err(FieldIssue::kind(param, "number", value));
    };
    let number = number
        .as_f64()
        .expect("a JSON number is an f64 the schema accepts");
    if number.fract() != 0.0 {
        return Err(FieldIssue::at(param, "Expected integer, received float"));
    }
    if number <= 0.0 {
        return Err(FieldIssue::at(param, "Number must be greater than 0"));
    }
    if number > max {
        return Err(FieldIssue::at(
            param,
            format!("Number must be less than or equal to {}", number_text(max)),
        ));
    }
    Ok(Some(number))
}

fn number_text(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// `TemplateOptions.safeParse`, in the schema's member order.
fn parse_template_options(value: &Value) -> Result<TemplateOptionsBody, FieldIssue> {
    let object = value
        .as_object()
        .ok_or_else(|| FieldIssue::kind("template_options", "object", value))?;
    let app_name = string_field(
        object.get("app_name"),
        "template_options.app_name",
        0,
        80,
        false,
    )?
    .flatten();
    let accent_color = hex_field(object.get("accent_color"), "template_options.accent_color")?;
    let background_color = hex_field(
        object.get("background_color"),
        "template_options.background_color",
    )?;
    let text_color = hex_field(object.get("text_color"), "template_options.text_color")?;
    let terms_url = https_url_field(object.get("terms_url"), "template_options.terms_url")?;
    let privacy_url = https_url_field(object.get("privacy_url"), "template_options.privacy_url")?;
    let image_url = https_url_field(object.get("image_url"), "template_options.image_url")?;
    let image_width = positive_int_field(
        object.get("image_width"),
        "template_options.image_width",
        10_000.0,
    )?;
    let image_height = positive_int_field(
        object.get("image_height"),
        "template_options.image_height",
        10_000.0,
    )?;
    let locale = string_field(
        object.get("locale"),
        "template_options.locale",
        2,
        20,
        false,
    )?
    .flatten();
    reject_unknown_keys(
        object,
        &[
            "app_name",
            "accent_color",
            "background_color",
            "text_color",
            "terms_url",
            "privacy_url",
            "image_url",
            "image_width",
            "image_height",
            "locale",
        ],
        "template_options",
    )?;
    Ok(TemplateOptionsBody {
        app_name,
        accent_color,
        background_color,
        text_color,
        terms_url,
        privacy_url,
        image_url,
        image_width,
        image_height,
        locale,
    })
}

/// `CreateFromTemplate.safeParse`, in the schema's member order.
fn parse_create_from_template(value: &Value) -> Result<CreateFromTemplate, FieldIssue> {
    let object = root_object(value)?;
    let offering_id = string_field(object.get("offering_id"), "offering_id", 1, 200, true)?;
    let template_id = required_string(object.get("template_id"), "template_id", 1, 60)?;
    let name = string_field(object.get("name"), "name", 1, 255, true)?;
    let template_options = match object.get("template_options") {
        None => None,
        Some(value) => Some(parse_template_options(value)?),
    };
    reject_unknown_keys(
        object,
        &["offering_id", "template_id", "name", "template_options"],
        "",
    )?;
    Ok(CreateFromTemplate {
        offering_id,
        template_id,
        name,
        template_options,
    })
}

/// The parsed `ValidateIn` body.
struct ValidateIn {
    components_config: Value,
    components_localizations: Value,
    default_locale: Option<String>,
    offering_id: Option<Option<String>>,
    repair: bool,
}

fn parse_validate(value: &Value) -> Result<ValidateIn, FieldIssue> {
    let object = root_object(value)?;
    let components_config = match object.get("components_config") {
        None => return Err(FieldIssue::at("components_config", "Required")),
        Some(value) => record_field(value, "components_config")?,
    };
    let components_localizations = match object.get("components_localizations") {
        None => return Err(FieldIssue::at("components_localizations", "Required")),
        Some(value) => localizations_field(value, "components_localizations")?,
    };
    let default_locale = string_field(
        object.get("default_locale"),
        "default_locale",
        1,
        255,
        false,
    )?
    .flatten();
    let offering_id = string_field(object.get("offering_id"), "offering_id", 1, 200, true)?;
    let repair = bool_field(object.get("repair"), "repair")?.unwrap_or(false);
    reject_unknown_keys(
        object,
        &[
            "components_config",
            "components_localizations",
            "default_locale",
            "offering_id",
            "repair",
        ],
        "",
    )?;
    Ok(ValidateIn {
        components_config,
        components_localizations,
        default_locale,
        offering_id,
        repair,
    })
}

async fn validate(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match validate_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn validate_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let parsed = parse_validate(&read_json(body)?).map_err(|issue| create_issue(issue, None))?;
    size_check(
        Some(&parsed.components_config),
        Some(&parsed.components_localizations),
    )?;
    let packages = match &parsed.offering_id {
        Some(Some(reference)) => {
            let offering = offering_of(&client, project_id, reference).await?;
            Some(fr_db::paywalls::package_keys(&client, &offering.id).await?)
        }
        _ => None,
    };
    let mut doc = json!({
        "components_config": parsed.components_config,
        "components_localizations": parsed.components_localizations,
        "default_locale": parsed.default_locale.clone().unwrap_or_else(|| "en_US".to_owned()),
    });
    let mut fixes = None;
    if parsed.repair {
        let origin = state
            .api_url()
            .map(str::to_owned)
            .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
        let repaired = fr_paywalls::repair_paywall(
            &doc,
            &fr_paywalls::RepairOptions {
                packages: packages.clone(),
                icon_base_url: format!("{}/assets/icons", origin.trim_end_matches('/')),
                locale: parsed.default_locale.clone(),
                colors: fr_paywalls::RepairColors::default(),
                now: request_now(state).timestamp_millis(),
            },
        );
        doc = repaired.doc;
        fixes = Some(repaired.fixes);
    }
    let validation = fr_paywalls::validate_paywall(
        &doc,
        &fr_paywalls::ValidateOptions {
            packages: packages.clone(),
        },
    );
    drop(client);
    let mut answer = json!({
        "object": "paywall_validation",
        "valid": validation.valid,
        "errors": validation.errors,
        "warnings": validation.warnings,
    });
    if let (Some(fixes), Some(object), Some(repaired)) =
        (fixes, answer.as_object_mut(), doc.as_object())
    {
        object.insert("fixes".to_owned(), json!(fixes));
        for (key, value) in repaired {
            object.insert(key.clone(), value.clone());
        }
    }
    Ok(answer)
}

async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match create_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    // `(await c.req.json().catch(() => ({}))) as Record<string, unknown>`: a body that is not JSON
    // (including an empty one) is `{}`; JSON `null`, strings, numbers and booleans throw at the
    // `in` test and become the generic 500, exactly like the TypeScript.
    let raw: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => json!({}),
    };
    let now = request_now(state);

    // `"template_id" in raw`, `"components_config" in raw`: `in` works on arrays too.
    let is_template = match &raw {
        Value::Object(object) => object.contains_key("template_id"),
        Value::Array(_) => false,
        _ => {
            return Err(V2Error::internal(
                "the create body is not an object (`in` throws in JavaScript)",
            ));
        }
    };
    let has_draft =
        matches!(&raw, Value::Object(object) if object.contains_key("components_config"));

    let (name, offering_id, scale, content) = if is_template {
        // FullRevenue extension: a paywall from a gallery template with the offering's packages
        // (`packages/core/src/paywalls/gallery.ts`, ported in `fr_paywalls::gallery`).
        let parsed = parse_create_from_template(&raw).map_err(|issue| create_issue(issue, None))?;
        let template = fr_paywalls::gallery::template(&parsed.template_id).ok_or_else(|| {
            let ids = fr_paywalls::gallery::TEMPLATES
                .iter()
                .map(|template| template.id)
                .collect::<Vec<_>>()
                .join(", ");
            V2Error::param(
                format!("Unknown template_id. Templates: {ids}."),
                "template_id",
            )
        })?;
        let offering_id = match &parsed.offering_id {
            Some(Some(reference)) => {
                let offering = offering_of(&client, project_id, reference).await?;
                if taken_by(&client, &offering.id).await?.is_some() {
                    return Err(conflict(
                        "That offering already has a paywall.",
                        "offering_id",
                    ));
                }
                Some(offering.id)
            }
            _ => None,
        };
        let packages = match &offering_id {
            Some(offering_id) => fr_db::paywalls::package_refs(&client, offering_id).await?,
            None => Vec::new(),
        };
        let options = parsed.template_options.unwrap_or_default();
        let origin = state
            .api_url()
            .map(str::to_owned)
            .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
        let doc = fr_paywalls::gallery::build(
            &parsed.template_id,
            &fr_paywalls::gallery::TemplateInput {
                app_name: options.app_name,
                packages: if packages.is_empty() {
                    None
                } else {
                    Some(
                        packages
                            .into_iter()
                            .map(|(id, label)| fr_paywalls::gallery::TemplatePackage {
                                id,
                                label: Some(label),
                            })
                            .collect(),
                    )
                },
                colors: fr_paywalls::gallery::TemplateColors {
                    accent: options.accent_color,
                    background: options.background_color,
                    text: options.text_color,
                },
                image_url: options.image_url,
                image_width: options.image_width,
                image_height: options.image_height,
                icon_base_url: Some(format!("{origin}/assets/icons")),
                terms_url: options.terms_url,
                privacy_url: options.privacy_url,
                locale: options.locale,
                now: now.timestamp_millis(),
            },
        )
        .expect("the template id exists");
        let name = parsed
            .name
            .flatten()
            .unwrap_or_else(|| template.name.to_owned());
        let content = new_content(&[
            ("components_config", doc["components_config"].clone()),
            (
                "components_localizations",
                doc["components_localizations"].clone(),
            ),
            ("default_locale", doc["default_locale"].clone()),
        ]);
        (Some(name), offering_id, true, content)
    } else if has_draft {
        let parsed = parse_create_draft(&raw).map_err(|issue| create_issue(issue, None))?;
        size_check(
            Some(&parsed.components_config),
            Some(&parsed.components_localizations),
        )?;
        let offering_id = match &parsed.offering_id {
            Some(Some(reference)) => {
                let offering = offering_of(&client, project_id, reference).await?;
                if taken_by(&client, &offering.id).await?.is_some() {
                    return Err(conflict(
                        "That offering already has a paywall.",
                        "offering_id",
                    ));
                }
                Some(offering.id)
            }
            _ => None,
        };
        let scale = parsed.automatically_scale_font_size.unwrap_or(true);
        let content = new_content(&[
            ("components_config", parsed.components_config),
            ("components_localizations", parsed.components_localizations),
            (
                "default_locale",
                json!(parsed.default_locale.unwrap_or_else(|| "en_US".to_owned())),
            ),
            ("automatically_scale_font_size", json!(scale)),
        ]);
        (parsed.name.flatten(), offering_id, scale, content)
    } else {
        let parsed =
            parse_create_empty(&raw).map_err(|issue| create_issue(issue, Some("offering_id")))?;
        let offering = offering_of(&client, project_id, &parsed.offering_id).await?;
        if taken_by(&client, &offering.id).await?.is_some() {
            return Err(conflict(
                "That offering already has a paywall.",
                "offering_id",
            ));
        }
        let scale = parsed.automatically_scale_font_size.unwrap_or(true);
        let content = new_content(&[("automatically_scale_font_size", json!(scale))]);
        (
            Some(offering.display_name),
            Some(offering.id),
            scale,
            content,
        )
    };

    let id = fr_core::ids::new_id("pw", 14, &crate::apps::random_bytes()?);
    let row = fr_db::paywalls::insert(
        &client,
        &NewPaywall {
            id: &id,
            project_id,
            name: name.as_deref(),
            offering_id: offering_id.as_deref(),
            automatically_scale_font_size: scale,
            revision: 1,
            draft: Some(&content),
            published: None,
            published_at: None,
            created_at: now,
        },
    )
    .await?;
    drop(client);
    Ok(base_shape(&row))
}

/// `shape(c, row, new Set())`: the base object, no expands.
fn base_shape(paywall: &PaywallRow) -> Value {
    paywall_json(paywall, &std::collections::HashMap::new(), false, false)
}

// ---- Update ---------------------------------------------------------------------------------

/// The parsed `Update` body.
#[derive(Debug)]
struct UpdateBody {
    revision: f64,
    components_config: Option<Value>,
    components_localizations: Option<Value>,
    default_locale: Option<String>,
    offering_id: Option<Option<String>>,
    name: Option<Option<String>>,
    automatically_scale_font_size: Option<bool>,
    exit_offers: Option<Option<Value>>,
    state_declarations: Option<Option<Value>>,
    play_store_product_change_mode: Option<Option<Value>>,
}

/// `Update.safeParse`, in the schema's member order (the first issue is the one `body` reports).
fn parse_update(value: &Value) -> Result<UpdateBody, FieldIssue> {
    let object = root_object(value)?;
    let revision = integer_field(object.get("revision"), "revision")?;
    let components_config = match object.get("components_config") {
        None => None,
        Some(value) => Some(record_field(value, "components_config")?),
    };
    let components_localizations = match object.get("components_localizations") {
        None => None,
        Some(value) => Some(localizations_field(value, "components_localizations")?),
    };
    let default_locale = string_field(
        object.get("default_locale"),
        "default_locale",
        1,
        255,
        false,
    )?
    .flatten();
    let offering_id = string_field(object.get("offering_id"), "offering_id", 1, 200, true)?;
    let name = string_field(object.get("name"), "name", 1, 255, true)?;
    let automatically_scale_font_size = bool_field(
        object.get("automatically_scale_font_size"),
        "automatically_scale_font_size",
    )?;
    let exit_offers = nullable_record_field(object.get("exit_offers"), "exit_offers")?;
    let state_declarations =
        nullable_record_field(object.get("state_declarations"), "state_declarations")?;
    let play_store_product_change_mode = nullable_record_field(
        object.get("play_store_product_change_mode"),
        "play_store_product_change_mode",
    )?;
    reject_unknown_keys(
        object,
        &[
            "revision",
            "components_config",
            "components_localizations",
            "default_locale",
            "offering_id",
            "name",
            "automatically_scale_font_size",
            "exit_offers",
            "state_declarations",
            "play_store_product_change_mode",
        ],
        "",
    )?;
    Ok(UpdateBody {
        revision,
        components_config,
        components_localizations,
        default_locale,
        offering_id,
        name,
        automatically_scale_font_size,
        exit_offers,
        state_declarations,
        play_store_product_change_mode,
    })
}

async fn update(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_answer(&state, &project_id, &paywall_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let parsed = parse_update(&read_json(body)?).map_err(body_issue)?;

    // The 1 MB check runs on the body's members, else the version the draft starts from, before the
    // revision guard.
    let base = paywall.draft.clone().or_else(|| paywall.published.clone());
    size_check(
        parsed.components_config.as_ref().or_else(|| {
            base.as_ref()
                .and_then(|content| content.get("components_config"))
        }),
        parsed.components_localizations.as_ref().or_else(|| {
            base.as_ref()
                .and_then(|content| content.get("components_localizations"))
        }),
    )?;
    if parsed.revision != f64::from(paywall.revision) {
        return Err(conflict(
            format!(
                "The paywall is at revision {}, not {}. Fetch it again and retry.",
                paywall.revision,
                js_number_text(parsed.revision)
            ),
            "revision",
        ));
    }

    let mut next = base_content(&paywall)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let revision = paywall.revision + 1;
    next.insert("revision".to_owned(), json!(revision));
    if let Some(value) = parsed.components_config {
        next.insert("components_config".to_owned(), value);
    }
    if let Some(value) = parsed.components_localizations {
        next.insert("components_localizations".to_owned(), value);
    }
    if let Some(value) = parsed.default_locale {
        next.insert("default_locale".to_owned(), json!(value));
    }
    if let Some(value) = parsed.automatically_scale_font_size {
        next.insert("automatically_scale_font_size".to_owned(), json!(value));
    }
    if let Some(value) = parsed.exit_offers {
        next.insert("exit_offers".to_owned(), value.unwrap_or(Value::Null));
    }
    if let Some(value) = parsed.state_declarations {
        next.insert(
            "state_declarations".to_owned(),
            value.unwrap_or(Value::Null),
        );
    }
    if let Some(value) = parsed.play_store_product_change_mode {
        next.insert(
            "play_store_product_change_mode".to_owned(),
            value.unwrap_or(Value::Null),
        );
    }

    let mut offering_id = paywall.offering_id.clone();
    if let Some(reference) = &parsed.offering_id {
        match reference {
            None => offering_id = None,
            Some(reference) => {
                let offering = offering_of(&client, project_id, reference).await?;
                let taken = taken_by(&client, &offering.id).await?;
                if taken.as_deref().is_some_and(|id| id != paywall.id.as_str()) {
                    return Err(conflict(
                        "That offering already has a paywall.",
                        "offering_id",
                    ));
                }
                offering_id = Some(offering.id);
            }
        }
    }
    let name = match &parsed.name {
        Some(value) => value.as_deref(),
        None => paywall.name.as_deref(),
    };
    let scale = parsed
        .automatically_scale_font_size
        .unwrap_or(paywall.automatically_scale_font_size);
    let content = Value::Object(next);
    let row = fr_db::paywalls::save(
        &client,
        &paywall.id,
        &PaywallWrite {
            name,
            offering_id: offering_id.as_deref(),
            automatically_scale_font_size: scale,
            revision,
            draft: Some(&content),
            published: paywall.published.as_ref(),
            template: paywall.template.as_ref(),
            published_at: paywall.published_at,
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the paywall updated a moment ago is gone"))?;
    drop(client);
    Ok(base_shape(&row))
}

/// The `revision` in the conflict message, formatted like JavaScript's number.
fn js_number_text(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e21 {
        format!("{number:.0}")
    } else {
        format!("{number}")
    }
}

// ---- Delete ---------------------------------------------------------------------------------

async fn delete(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_answer(&state, &project_id, &paywall_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let now = request_now(state);
    fr_db::paywalls::delete(&client, &paywall.id).await?;
    drop(client);
    Ok(json!({
        "object": "paywall",
        "id": paywall.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

// ---- Offering actions -----------------------------------------------------------------------

/// The parsed `Attach` body.
fn parse_attach(value: &Value) -> Result<String, FieldIssue> {
    let object = root_object(value)?;
    let offering_id = required_string(object.get("offering_id"), "offering_id", 1, 255)?;
    reject_unknown_keys(object, &["offering_id"], "")?;
    Ok(offering_id)
}

async fn attach_offering(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match attach_offering_answer(&state, &project_id, &paywall_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn attach_offering_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let reference = parse_attach(&read_json(body)?).map_err(body_issue)?;
    let offering = offering_of(&client, &paywall.project_id, &reference).await?;
    let taken = taken_by(&client, &offering.id).await?;
    if taken.as_deref().is_some_and(|id| id != paywall.id.as_str()) {
        return Err(conflict(
            "That offering already has a paywall.",
            "offering_id",
        ));
    }
    let row = save_loaded(
        &client,
        &paywall,
        Offering::Set(&offering.id),
        None,
        None,
        None,
    )
    .await?;
    drop(client);
    Ok(base_shape(&row))
}

async fn detach_offering(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match detach_offering_answer(&state, &project_id, &paywall_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn detach_offering_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let row = save_loaded(&client, &paywall, Offering::Clear, None, None, None).await?;
    drop(client);
    Ok(base_shape(&row))
}

/// What a partial save keeps or changes about the loaded row.
enum Offering<'a> {
    Keep,
    Set(&'a str),
    Clear,
}

/// Write the loaded row back with the named changes (the TypeScript's partial `.set` calls).
async fn save_loaded(
    client: &fr_db::Client,
    paywall: &PaywallRow,
    offering: Offering<'_>,
    content: Option<&Value>,
    revision: Option<i32>,
    template: Option<Option<&Value>>,
) -> Result<PaywallRow, V2Error> {
    let offering_id = match offering {
        Offering::Keep => paywall.offering_id.as_deref(),
        Offering::Set(id) => Some(id),
        Offering::Clear => None,
    };
    let template = match template {
        Some(value) => value,
        None => paywall.template.as_ref(),
    };
    let row = fr_db::paywalls::save(
        client,
        &paywall.id,
        &PaywallWrite {
            name: paywall.name.as_deref(),
            offering_id,
            automatically_scale_font_size: paywall.automatically_scale_font_size,
            revision: revision.unwrap_or(paywall.revision),
            draft: content.or(paywall.draft.as_ref()),
            published: paywall.published.as_ref(),
            template,
            published_at: paywall.published_at,
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the paywall updated a moment ago is gone"))?;
    Ok(row)
}

// ---- Publish and unpublish ------------------------------------------------------------------

async fn publish(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match publish_answer(&state, &project_id, &paywall_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn publish_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let Some(draft) = paywall.draft.clone() else {
        return Err(unprocessable(
            "There are no unpublished changes to publish.",
            None,
        ));
    };
    let Some(offering_id) = paywall.offering_id.clone() else {
        return Err(unprocessable(
            "Attach the paywall to an offering before publishing it.",
            Some("offering_id"),
        ));
    };
    let packages = fr_db::paywalls::package_keys(&client, &offering_id).await?;
    let validation = fr_paywalls::validate_paywall(
        &draft,
        &fr_paywalls::ValidateOptions {
            packages: Some(packages),
        },
    );
    if !validation.valid {
        return Err(invalid(
            &validation,
            "The paywall would not render in the SDK",
        ));
    }
    let now = request_now(state);
    let row = fr_db::paywalls::save(
        &client,
        &paywall.id,
        &PaywallWrite {
            name: paywall.name.as_deref(),
            offering_id: Some(&offering_id),
            automatically_scale_font_size: paywall.automatically_scale_font_size,
            revision: paywall.revision,
            draft: None,
            published: Some(&draft),
            template: paywall.template.as_ref(),
            published_at: Some(now),
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the paywall published a moment ago is gone"))?;
    drop(client);
    Ok(base_shape(&row))
}

/// `invalid(c, v, what)`: RevenueCat's error body has no room for a list, so the message names the
/// first problem and the count; `POST /paywalls/validate` lists them all.
fn invalid(validation: &fr_paywalls::PaywallValidation, what: &str) -> V2Error {
    let Some(first) = validation.errors.first() else {
        return unprocessable(what, None);
    };
    let more = if validation.errors.len() > 1 {
        format!(
            " (and {} more; POST /paywalls/validate lists them)",
            validation.errors.len() - 1
        )
    } else {
        String::new()
    };
    unprocessable(
        format!("{what}: {}: {}{more}", first.path, first.message),
        if first.path.is_empty() {
            None
        } else {
            Some(first.path.as_str())
        },
    )
}

async fn unpublish(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match unpublish_answer(&state, &project_id, &paywall_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn unpublish_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let Some(published) = paywall.published.clone() else {
        return Err(unprocessable("The paywall is not published.", None));
    };
    // The unpublished content is kept as the draft unless there is a newer one.
    let draft = paywall.draft.clone().unwrap_or(published);
    let row = fr_db::paywalls::save(
        &client,
        &paywall.id,
        &PaywallWrite {
            name: paywall.name.as_deref(),
            offering_id: paywall.offering_id.as_deref(),
            automatically_scale_font_size: paywall.automatically_scale_font_size,
            revision: paywall.revision,
            draft: Some(&draft),
            published: None,
            template: paywall.template.as_ref(),
            published_at: None,
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the paywall unpublished a moment ago is gone"))?;
    drop(client);
    Ok(base_shape(&row))
}

// ---- Duplicate ------------------------------------------------------------------------------

/// The parsed `Duplicate` body.
#[derive(Debug)]
struct DuplicateBody {
    name: Option<String>,
    source_version: Option<String>,
    offering: Option<(String, String)>,
}

/// `Duplicate.safeParse`.
fn parse_duplicate(value: &Value) -> Result<DuplicateBody, FieldIssue> {
    let object = root_object(value)?;
    let name = string_field(object.get("name"), "name", 1, 255, false)?.flatten();
    let source_version = enum_field(
        object.get("source_version"),
        "source_version",
        &["draft", "published"],
    )?;
    let offering = match object.get("offering") {
        None => None,
        Some(value) => {
            let nested = value
                .as_object()
                .ok_or_else(|| FieldIssue::kind("offering", "object", value))?;
            let lookup_key =
                required_string(nested.get("lookup_key"), "offering.lookup_key", 1, 200)?;
            let display_name =
                required_string(nested.get("display_name"), "offering.display_name", 1, 1500)?;
            reject_unknown_keys(nested, &["lookup_key", "display_name"], "offering")?;
            Some((lookup_key, display_name))
        }
    };
    reject_unknown_keys(object, &["name", "source_version", "offering"], "")?;
    Ok(DuplicateBody {
        name,
        source_version,
        offering,
    })
}

async fn duplicate(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match duplicate_answer(&state, &project_id, &paywall_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn duplicate_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let parsed = parse_duplicate(&read_json(body)?).map_err(body_issue)?;
    let source = if parsed.source_version.as_deref() == Some("published") {
        paywall.published.clone()
    } else {
        paywall.draft.clone().or_else(|| paywall.published.clone())
    };
    let Some(source) = source else {
        return Err(conflict(
            "The paywall is not published, so there is no published version to duplicate.",
            "source_version",
        ));
    };
    let now = request_now(state);
    let mut offering_id = None;
    if let Some((lookup_key, display_name)) = &parsed.offering {
        if fr_db::paywalls::offering_by_lookup_key(&client, &paywall.project_id, lookup_key)
            .await?
            .is_some()
        {
            return Err(conflict(
                format!("An offering with lookup key {lookup_key} already exists."),
                "offering.lookup_key",
            ));
        }
        let id = fr_core::ids::new_id("ofrng", 10, &crate::apps::random_bytes()?);
        fr_db::paywalls::insert_offering(
            &client,
            &id,
            &paywall.project_id,
            lookup_key,
            display_name,
            now,
        )
        .await?;
        offering_id = Some(id);
    }
    let name = parsed
        .name
        .unwrap_or_else(|| format!("{} Copy", paywall.name.as_deref().unwrap_or("Paywall")));
    let mut draft = source.as_object().cloned().unwrap_or_default();
    draft.insert("revision".to_owned(), json!(1));
    let draft = Value::Object(draft);
    let id = fr_core::ids::new_id("pw", 14, &crate::apps::random_bytes()?);
    let row = fr_db::paywalls::insert(
        &client,
        &NewPaywall {
            id: &id,
            project_id: &paywall.project_id,
            name: Some(&name),
            offering_id: offering_id.as_deref(),
            automatically_scale_font_size: paywall.automatically_scale_font_size,
            revision: 1,
            draft: Some(&draft),
            published: None,
            published_at: None,
            created_at: now,
        },
    )
    .await?;
    drop(client);
    Ok(base_shape(&row))
}

// ---- Named snapshots ------------------------------------------------------------------------

/// `versionOut(v)`: the snapshot with its content members (`?? null` for the optional ones).
fn version_out(version: &PaywallVersionRow) -> Value {
    let member = |name: &str| version.content.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "object": "paywall_version",
        "id": version.id,
        "name": version.name,
        "revision": version.revision,
        "created_at": version.created_at.timestamp_millis(),
        "components_config": member("components_config"),
        "components_localizations": member("components_localizations"),
        "default_locale": member("default_locale"),
        "automatically_scale_font_size": member("automatically_scale_font_size"),
        "exit_offers": member("exit_offers"),
        "state_declarations": member("state_declarations"),
        "play_store_product_change_mode": member("play_store_product_change_mode"),
    })
}

/// The parsed `NewVersion` body.
fn parse_new_version(value: &Value) -> Result<String, FieldIssue> {
    let object = root_object(value)?;
    let name = required_string(object.get("name"), "name", 1, 255)?;
    reject_unknown_keys(object, &["name"], "")?;
    Ok(name)
}

async fn save_version(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match save_version_answer(&state, &project_id, &paywall_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn save_version_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let name = parse_new_version(&read_json(body)?).map_err(body_issue)?;
    let Some(content) = paywall.draft.clone().or_else(|| paywall.published.clone()) else {
        return Err(unprocessable(
            "The paywall has no content to snapshot.",
            None,
        ));
    };
    let id = fr_core::ids::new_id("pwv", 14, &crate::apps::random_bytes()?);
    let version = fr_db::paywalls::insert_version(
        &client,
        &id,
        &paywall.id,
        &name,
        paywall.revision,
        &content,
        request_now(state),
    )
    .await?;
    drop(client);
    Ok(version_out(&version))
}

async fn list_versions(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    query: axum::extract::Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match list_versions_answer(&state, &project_id, &paywall_id, &headers, &query.0, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_versions_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let rows = fr_db::paywalls::list_versions(&client, &paywall.id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| {
            json!({
                "object": "paywall_version",
                "id": row.id,
                "name": row.name,
                "revision": row.revision,
                "created_at": row.created_at.timestamp_millis(),
            })
        },
    )?;
    drop(client);
    Ok(body)
}

async fn get_version(
    State(state): State<AppState>,
    Path((project_id, paywall_id, version_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match get_version_answer(&state, &project_id, &paywall_id, &version_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn get_version_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    version_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let version = fr_db::paywalls::find_version(&client, &paywall.id, version_id)
        .await?
        .ok_or_else(|| not_found("Paywall version"))?;
    drop(client);
    Ok(version_out(&version))
}

async fn restore_version(
    State(state): State<AppState>,
    Path((project_id, paywall_id, version_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match restore_version_answer(&state, &project_id, &paywall_id, &version_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn restore_version_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    version_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let version = fr_db::paywalls::find_version(&client, &paywall.id, version_id)
        .await?
        .ok_or_else(|| not_found("Paywall version"))?;
    let revision = paywall.revision + 1;
    let mut content = version.content.as_object().cloned().unwrap_or_default();
    content.insert("revision".to_owned(), json!(revision));
    let content = Value::Object(content);
    let row = save_loaded(
        &client,
        &paywall,
        Offering::Keep,
        Some(&content),
        Some(revision),
        None,
    )
    .await?;
    drop(client);
    // The TypeScript answers `shape(..., new Set(["components"]))`.
    Ok(paywall_json(
        &row,
        &std::collections::HashMap::new(),
        false,
        true,
    ))
}

// ---- The template form ----------------------------------------------------------------------

async fn get_template(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match get_template_answer(&state, &project_id, &paywall_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn get_template_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    drop(client);
    Ok(json!({
        "object": "paywall_template",
        "paywall_id": paywall.id,
        "template": paywall.template.unwrap_or(Value::Null),
    }))
}

/// `z.object({ template: z.record(z.unknown()).nullable() }).strict()`.
fn parse_template_body(value: &Value) -> Result<Option<Value>, FieldIssue> {
    let object = root_object(value)?;
    let template = match object.get("template") {
        None => return Err(FieldIssue::at("template", "Required")),
        Some(Value::Null) => None,
        Some(other) => Some(record_field(other, "template")?),
    };
    reject_unknown_keys(object, &["template"], "")?;
    Ok(template)
}

async fn put_template(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match put_template_answer(&state, &project_id, &paywall_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn put_template_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_WRITE).await?;
    let paywall = crate::paywalls::find_paywall_or_404(&client, project_id, paywall_id).await?;
    let template = parse_template_body(&read_json(body)?).map_err(body_issue)?;
    if let Some(template) = &template {
        let length = utf16_len(&serde_json::to_string(template).unwrap_or_default());
        if length > 50_000 {
            return Err(V2Error::param("template is larger than 50 KB.", "template"));
        }
    }
    let template_ref = template.as_ref();
    let row = save_loaded(
        &client,
        &paywall,
        Offering::Keep,
        None,
        None,
        Some(template_ref),
    )
    .await?;
    drop(client);
    Ok(json!({
        "object": "paywall_template",
        "paywall_id": row.id,
        "template": template.unwrap_or(Value::Null),
    }))
}

// ---- AI generation --------------------------------------------------------------------------

/// The parsed `GenerateIn` body.
#[derive(Debug)]
struct GenerateBody {
    offering_id: Option<Option<String>>,
    prompt: String,
    app_name: Option<String>,
    brand_colors: Vec<String>,
    locale: Option<String>,
}

/// `GenerateIn.safeParse` up to the members the route reads before the model call.
fn parse_generate(value: &Value) -> Result<GenerateBody, FieldIssue> {
    let object = root_object(value)?;
    // `z.string().trim().min(3).max(2000)`.
    let prompt = match object.get("prompt") {
        None => return Err(FieldIssue::at("prompt", "Required")),
        Some(Value::String(text)) => crate::webhooks_write::js_trim(text),
        Some(other) => return Err(FieldIssue::kind("prompt", "string", other)),
    };
    string_length("prompt", &prompt, 3, PAYWALL_AI_MAX_PROMPT as usize)?;
    let mut app_name_value = None;
    if let Some(app_name) = object.get("app_name") {
        let Value::String(app_name) = app_name else {
            return Err(FieldIssue::kind("app_name", "string", app_name));
        };
        string_length("app_name", app_name, 0, 80)?;
        app_name_value = Some(app_name.clone());
    }
    let mut brand_colors_value = Vec::new();
    if let Some(brand_colors) = object.get("brand_colors") {
        let Value::Array(colors) = brand_colors else {
            return Err(FieldIssue::kind("brand_colors", "array", brand_colors));
        };
        if colors.len() > 3 {
            return Err(FieldIssue::at(
                "brand_colors",
                "Array must contain at most 3 element(s)",
            ));
        }
        for (index, color) in colors.iter().enumerate() {
            let Value::String(color) = color else {
                return Err(FieldIssue::kind(
                    &format!("brand_colors.{index}"),
                    "string",
                    color,
                ));
            };
            if !is_hex_colour(color) {
                return Err(FieldIssue::at(
                    &format!("brand_colors.{index}"),
                    "must be a hex colour such as #112233",
                ));
            }
            brand_colors_value.push(color.clone());
        }
    }
    let mut locale_value = None;
    let offering_id = string_field(object.get("offering_id"), "offering_id", 1, 200, true)?;
    if let Some(locale) = object.get("locale") {
        let Value::String(locale) = locale else {
            return Err(FieldIssue::kind("locale", "string", locale));
        };
        string_length("locale", locale, 0, LOCALE_MAX)?;
        let normalized = crate::webhooks_write::js_trim(locale).replace('-', "_");
        if !is_locale_id(&normalized) {
            return Err(FieldIssue::at(
                "locale",
                "must be a locale id such as en_US or pt_BR",
            ));
        }
        locale_value = Some(normalized);
    }
    reject_unknown_keys(
        object,
        &[
            "prompt",
            "app_name",
            "brand_colors",
            "offering_id",
            "locale",
        ],
        "",
    )?;
    Ok(GenerateBody {
        offering_id,
        prompt,
        app_name: app_name_value,
        brand_colors: brand_colors_value,
        locale: locale_value,
    })
}

/// `Hex`: `#rrggbb` or `#rrggbbaa`, optional `#`.
fn is_hex_colour(value: &str) -> bool {
    let body = value.strip_prefix('#').unwrap_or(value);
    (body.len() == 6 || body.len() == 8) && body.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `/^[a-z]{2,3}(_[A-Za-z]{2,4})?(_[A-Z]{2})?$/`.
fn is_locale_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    let language = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_lowercase())
        .count();
    if !(2..=3).contains(&language) {
        return false;
    }
    index += language;
    if bytes.get(index) == Some(&b'_') {
        let script = bytes[index + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count();
        if (2..=4).contains(&script) {
            index += 1 + script;
        }
    }
    if bytes.get(index) == Some(&b'_') {
        let region = bytes[index + 1..].len();
        if region == 2 && bytes[index + 1..].iter().all(u8::is_ascii_uppercase) {
            index += 3;
        }
    }
    index == bytes.len()
}

async fn generate(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match generate_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn generate_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(&client, state, headers, project_id, READ_WRITE).await?;
    // Before the body is read: a server with no model says so whatever was sent.
    let Some(ai) = state.paywall_ai() else {
        return Err(server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "No language model is configured. On a self-hosted server set AI_GATEWAY_API_KEY, \
             OPENAI_API_KEY or ANTHROPIC_API_KEY.",
            false,
        ));
    };
    let parsed = parse_generate(&read_json(body)?).map_err(body_issue)?;
    let offering = match &parsed.offering_id {
        Some(Some(reference)) => Some(offering_of(&client, project_id, reference).await?),
        _ => None,
    };
    let facts = match &offering {
        Some(offering) => fr_db::paywalls::package_facts(&client, &offering.id).await?,
        None => Vec::new(),
    };
    if offering.is_some() && facts.is_empty() {
        // Requests that cannot run are refused before they count against the limits.
        return Err(V2Error::param(
            "This offering has no packages. Add packages to it, or generate without an offering.",
            "offering_id",
        ));
    }
    let now = request_now(state);
    if !fr_db::rate_limit::hit(&client, &format!("paywall-ai:{project_id}"), 1, 5_000, now).await? {
        return Err(rate_limited(
            "One paywall generation every 5 seconds. Try again in a moment.",
        ));
    }
    if !fr_db::rate_limit::hit(
        &client,
        &format!("paywall-ai-day:{project_id}"),
        60,
        86_400_000,
        now,
    )
    .await?
    {
        return Err(rate_limited(
            "This project has used its 60 paywall generations for today.",
        ));
    }
    // Projects are free to create, so a person (and the whole server) has a daily cap too.
    if let v2::Principal::User { user_id, .. } = &principal
        && !fr_db::rate_limit::hit(
            &client,
            &format!("paywall-ai-user:{user_id}"),
            100,
            86_400_000,
            now,
        )
        .await?
    {
        return Err(rate_limited(
            "You have used your 100 paywall generations for today.",
        ));
    }
    if !fr_db::rate_limit::hit(&client, "paywall-ai-server", 5_000, 86_400_000, now).await? {
        return Err(rate_limited(
            "Paywall generation is busy today. Try again tomorrow.",
        ));
    }
    drop(client);
    let Some(model) = state.paywall_model() else {
        eprintln!(
            "paywall AI: {} · {} has no transport in this deployment",
            ai.provider, ai.model
        );
        return Err(server_error(
            StatusCode::BAD_GATEWAY,
            "The language model did not finish the paywall. Try again.",
            true,
        ));
    };
    use fr_paywalls::designer;
    let input = designer::DesignerInput {
        prompt: parsed.prompt.clone(),
        app_name: parsed.app_name.clone(),
        brand_colors: parsed.brand_colors.clone(),
        locale: parsed.locale.clone(),
        locales: Vec::new(),
        offering: designer::OfferingFacts {
            offering: offering.as_ref().map(|o| designer::OfferingRef {
                id: o.id.clone(),
                lookup_key: o.lookup_key.clone(),
                display_name: o.display_name.clone(),
            }),
            packages: facts
                .iter()
                .map(|p| designer::PackageFacts {
                    id: p.key.clone(),
                    label: p.name.clone(),
                    product: p.product.as_ref().map(|product| designer::ProductFacts {
                        store_identifier: product.store_identifier.clone(),
                        name: product.display_name.clone(),
                        r#type: product.kind.clone(),
                        duration: product.duration.clone(),
                        price: match (product.price_micros, &product.price_currency) {
                            (Some(micros), Some(currency)) if !currency.is_empty() => {
                                Some(designer::PriceFacts {
                                    amount: micros as f64 / 1_000_000.0,
                                    currency: currency.clone(),
                                })
                            }
                            _ => None,
                        },
                    }),
                })
                .collect(),
        },
        variation: 0,
        refine: None,
    };
    // Paywall images and icons are served from the host apps talk to (the API host on Cloud).
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
    let icon_base = format!("{}/assets/icons", origin.trim_end_matches('/'));
    let result = designer::run_designer(
        &input,
        model.as_ref(),
        &designer::RunOptions {
            icon_base_url: &icon_base,
            now_ms: now.timestamp_millis(),
            max_fix_rounds: 2,
        },
    )
    .await;
    let out = match result {
        Ok(out) => out,
        Err(error) => {
            eprintln!("paywall AI {} {}", error.step, error.message);
            if error.step == "check" {
                return Err(server_error(StatusCode::BAD_GATEWAY, error.message, true));
            }
            return Err(server_error(
                StatusCode::BAD_GATEWAY,
                "The language model did not finish the paywall. Try again.",
                true,
            ));
        }
    };
    let steps: Vec<Value> = out
        .steps
        .iter()
        .filter(|e| e.status != "running")
        .map(|e| json!({"id": e.id, "status": e.status, "detail": e.detail}))
        .collect();
    Ok(json!({
        "object": "paywall_generation",
        "name": out.name,
        "components_config": out.doc["components_config"],
        "components_localizations": out.doc["components_localizations"],
        "default_locale": out.doc["default_locale"],
        "fixes": out.fixes,
        "warnings": out.warnings.iter().map(|w| json!({"code": w.code, "severity": w.severity, "message": w.message})).collect::<Vec<_>>(),
        "notes": out.notes,
        "preview_trials": out.preview_trials,
        "steps": steps,
        "provider": model.provider(),
        "model": model.model(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_failure(value: Value) -> (String, Option<String>) {
        match parse_create_empty(&value) {
            Ok(_) => panic!("expected an issue for {value}"),
            Err(issue) => {
                let error = create_issue(issue, Some("offering_id"));
                (error.message, error.param)
            }
        }
    }

    fn update_failure(value: Value) -> (String, Option<String>) {
        match parse_update(&value) {
            Ok(_) => panic!("expected an issue for {value}"),
            Err(issue) => {
                let error = body_issue(issue);
                (error.message, error.param)
            }
        }
    }

    #[test]
    fn create_empty_issues_match_zod() {
        assert_eq!(
            create_failure(json!({})),
            (
                "offering_id: Required".to_owned(),
                Some("offering_id".to_owned())
            )
        );
        assert_eq!(
            create_failure(json!({"offering_id": null})),
            (
                "offering_id: Expected string, received null".to_owned(),
                Some("offering_id".to_owned())
            )
        );
        assert_eq!(
            create_failure(json!({"offering_id": "a".repeat(201)})),
            (
                "offering_id: String must contain at most 200 character(s)".to_owned(),
                Some("offering_id".to_owned())
            )
        );
        // The create route's own message form: `${path}: ${message}`, with `offering_id` as the
        // parameter when the issue is on the root object.
        assert_eq!(
            create_failure(json!({"offering_id": "ofr", "extra": true})),
            (
                ": Unrecognized key(s) in object: 'extra'".to_owned(),
                Some("offering_id".to_owned())
            )
        );
        // An array body reaches CreateEmpty: `in` works on arrays, the shape does not.
        assert_eq!(
            create_failure(json!([])),
            (
                ": Expected object, received array".to_owned(),
                Some("offering_id".to_owned())
            )
        );
    }

    #[test]
    fn create_draft_issues_match_zod() {
        let issue = parse_create_draft(&json!({})).expect_err("components_config is required");
        let error = create_issue(issue, None);
        assert_eq!(error.message, "components_config: Required");
        assert_eq!(error.param.as_deref(), Some("components_config"));

        let issue = parse_create_draft(&json!({
            "components_config": {},
            "components_localizations": {"en_US": "x"},
        }))
        .expect_err("a locale's strings are an object");
        let error = create_issue(issue, None);
        assert_eq!(
            error.message,
            "components_localizations.en_US: Expected object, received string"
        );
        assert_eq!(
            error.param.as_deref(),
            Some("components_localizations.en_US")
        );

        // `name` may be null; absent and null both store null.
        let parsed = parse_create_draft(&json!({
            "name": null,
            "components_config": {},
            "components_localizations": {},
        }))
        .expect("a nullable name");
        assert_eq!(parsed.name, Some(None));
    }

    #[test]
    fn update_issues_match_zod_in_schema_order() {
        assert_eq!(
            update_failure(json!({})),
            ("revision: Required".to_owned(), Some("revision".to_owned()))
        );
        assert_eq!(
            update_failure(json!({"revision": 3.5})),
            (
                "revision: Expected integer, received float".to_owned(),
                Some("revision".to_owned())
            )
        );
        assert_eq!(
            update_failure(json!({"revision": 3, "components_localizations": {"en_US": 1}})),
            (
                "components_localizations.en_US: Expected object, received number".to_owned(),
                Some("components_localizations.en_US".to_owned())
            )
        );
        // A known member is checked before the unknown keys, like ZodObject._parse.
        assert_eq!(
            update_failure(json!({"revision": "3", "bogus": 1})),
            (
                "revision: Expected number, received string".to_owned(),
                Some("revision".to_owned())
            )
        );
        assert_eq!(
            update_failure(json!({"revision": 3, "bogus": 1})),
            ("Unrecognized key(s) in object: 'bogus'".to_owned(), None)
        );
        // `exit_offers: null` is allowed, a string is not.
        let parsed = parse_update(&json!({"revision": 3, "exit_offers": null})).expect("nullable");
        assert_eq!(parsed.exit_offers, Some(None));
        assert_eq!(
            update_failure(json!({"revision": 3, "exit_offers": "x"})),
            (
                "exit_offers: Expected object, received string".to_owned(),
                Some("exit_offers".to_owned())
            )
        );
    }

    #[test]
    fn duplicate_issues_match_zod() {
        let issue =
            parse_duplicate(&json!({"offering": {"lookup_key": "x"}})).expect_err("display_name");
        assert_eq!(body_issue(issue).message, "offering.display_name: Required");
        let issue = parse_duplicate(&json!({"source_version": "live"})).expect_err("enum");
        assert_eq!(
            body_issue(issue).message,
            "source_version: Invalid enum value. Expected 'draft' | 'published', received 'live'"
        );
        let parsed = parse_duplicate(&json!({})).expect("an empty body");
        assert_eq!(parsed.name, None);
        assert_eq!(parsed.source_version, None);
        assert_eq!(parsed.offering, None);
    }

    #[test]
    fn generate_issues_match_zod() {
        let issue = parse_generate(&json!({"prompt": "  ab  "})).expect_err("trimmed length");
        assert_eq!(
            body_issue(issue).message,
            "prompt: String must contain at least 3 character(s)"
        );
        // JavaScript's trim removes the byte-order mark too, so this prompt is "ab".
        let issue =
            parse_generate(&json!({"prompt": "\u{feff}ab\u{feff}"})).expect_err("BOM trimmed");
        assert_eq!(
            body_issue(issue).message,
            "prompt: String must contain at least 3 character(s)"
        );
        // The trim is a transform: a padded prompt of three characters passes.
        parse_generate(&json!({"prompt": "  abc  "})).expect("three characters after trim");
        let issue = parse_generate(&json!({
            "prompt": "make it",
            "brand_colors": ["#112233", "#11223", "#112233", "#112233"],
        }))
        .expect_err("more than three colours");
        assert_eq!(
            body_issue(issue).message,
            "brand_colors: Array must contain at most 3 element(s)"
        );
        let issue = parse_generate(&json!({"prompt": "make it", "locale": "english"}))
            .expect_err("a bad locale");
        assert_eq!(
            body_issue(issue).message,
            "locale: must be a locale id such as en_US or pt_BR"
        );
        parse_generate(&json!({"prompt": "make it", "locale": "pt-BR"}))
            .expect("dashes become underscores");
        parse_generate(&json!({"prompt": "make it", "locale": "zh_Hans"})).expect("a script id");
    }

    #[test]
    fn locale_ids_follow_the_typescript_regex() {
        // The script slot accepts lower case too (`en_us`), and a three-letter script matches
        // (`en_USA`): the TypeScript regex is `^[a-z]{2,3}(_[A-Za-z]{2,4})?(_[A-Z]{2})?$`.
        for good in [
            "en_US", "pt_BR", "zh_Hans", "en", "fil_PH", "en_us", "en_USA",
        ] {
            assert!(is_locale_id(good), "{good}");
        }
        for bad in ["english", "EN_US", "en_US_POSIX", "e", "en_", ""] {
            assert!(!is_locale_id(bad), "{bad}");
        }
    }

    #[test]
    fn hex_colours_accept_the_optional_hash_and_alpha() {
        for good in ["#112233", "112233", "#11223344", "11223344", "#aBcDeF"] {
            assert!(is_hex_colour(good), "{good}");
        }
        for bad in ["#11223", "1122334", "#11223g", "", "#", "112233445"] {
            assert!(!is_hex_colour(bad), "{bad}");
        }
    }

    #[test]
    fn new_content_carries_every_default() {
        assert_eq!(
            new_content(&[]),
            json!({
                "components_config": empty_components_config(),
                "components_localizations": {"en_US": {}},
                "default_locale": "en_US",
                "automatically_scale_font_size": true,
                "exit_offers": null,
                "state_declarations": null,
                "play_store_product_change_mode": null,
                "revision": 1,
            })
        );
        assert_eq!(new_content(&[("revision", json!(7))])["revision"], json!(7));
    }

    #[test]
    fn size_check_limits_the_two_content_members() {
        let small = json!({"a": 1});
        assert!(size_check(Some(&small), Some(&small)).is_ok());
        let huge = json!({"a": "x".repeat(MAX_CONTENT)});
        let error = size_check(Some(&huge), None).expect_err("over 1 MB");
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert_eq!(error.param.as_deref(), Some("components_config"));
        assert_eq!(
            error.message,
            "components_config and components_localizations together are larger than 1 MB."
        );
    }

    #[test]
    fn revision_texts_look_like_javascript_numbers() {
        assert_eq!(js_number_text(3.0), "3");
        assert_eq!(js_number_text(-2.0), "-2");
    }
}
