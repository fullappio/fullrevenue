//! Funnels the dashboard's Funnels page and builder call: list, create, read, update, delete, the
//! AI availability answer and the AI generation preflight.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/web.ts` (`FunnelIn`, `FunnelPatch`, `GenerateIn`, `funnelShape`,
//!   `checkDoc`, the list's 30-day stats, `funnels/ai` and `funnels/generate`);
//! - `packages/core/src/funnels/validate.ts` (`validateFunnel`, `normalizeFunnel`);
//! - `packages/core/src/funnels/types.ts` (`DEFAULT_THEME`, `starterFunnel`);
//! - `packages/core/src/funnels/ai.ts` (`FUNNEL_AI_MAX_PROMPT`, `funnelAiMessages`).
//!
//! The funnel document validator and normalizer live here because this block may not touch
//! `fr-core`; a later block can move them to `fr-core::funnels` unchanged.
//!
//! Known gaps (recorded in the block report): `actions/publish`, `actions/unpublish`, `analytics`
//! and `preview_data` are later blocks; `POST …/funnels/generate` answers the TypeScript's generic
//! 502 for a model that did not answer, because no model transport is ported here (the four rate
//! limits and every validation run first).

use std::sync::LazyLock;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use serde_json::{Map, Value, json};

use fr_db::web::FunnelRow;

use crate::AppState;
use crate::v2::{
    self, Principal, V2Error, authorize, authorize_principal, database, paginate, read_json,
    request_now, utf16_len,
};
use crate::web::{
    check_unknown, default_stripe_app, domain_of, member, page_url, pay_base_of, string_member,
    theme_presets, type_error, web_config_of,
};
use crate::web_pages::{PagePackage, look_of, price_labels};

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/funnels",
            get(funnels_list).post(funnel_create),
        )
        .route("/v2/projects/{project_id}/funnels/ai", get(funnel_ai))
        .route(
            "/v2/projects/{project_id}/funnels/generate",
            axum::routing::post(funnel_generate),
        )
        .route(
            "/v2/projects/{project_id}/funnels/{funnel_id}/actions/publish",
            axum::routing::post(funnel_publish),
        )
        .route(
            "/v2/projects/{project_id}/funnels/{funnel_id}/actions/unpublish",
            axum::routing::post(funnel_unpublish),
        )
        .route(
            "/v2/projects/{project_id}/funnels/{funnel_id}/analytics",
            get(funnel_analytics),
        )
        .route(
            "/v2/projects/{project_id}/funnels/{funnel_id}/preview_data",
            get(funnel_preview_data),
        )
        .route(
            "/v2/projects/{project_id}/funnels/{funnel_id}",
            get(funnel_get).patch(funnel_patch).delete(funnel_delete),
        )
}

/// `FUNNEL_AI_MAX_PROMPT`.
pub(crate) const FUNNEL_AI_MAX_PROMPT: usize = 1000;

static STEP_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9_-]{1,40}$").unwrap());
static ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_$.-]{1,64}$").unwrap());
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#[0-9a-fA-F]{6}$").unwrap());
static HTTPS_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^https://[^\s"'<>]+$"#).unwrap());

const STEP_TYPES: [&str; 5] = ["question", "info", "email", "paywall", "success"];
const FUNNEL_MAX_STEPS: usize = 30;
const FUNNEL_MAX_OPTIONS: usize = 8;
const FUNNEL_MAX_TITLE: usize = 120;
const FUNNEL_MAX_TEXT: usize = 600;
const FUNNEL_MAX_FEATURES: usize = 8;

/// One `validateFunnel` problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FunnelProblem {
    pub(crate) path: String,
    pub(crate) message: String,
}

fn problem(path: &str, message: impl Into<String>) -> FunnelProblem {
    FunnelProblem {
        path: path.to_owned(),
        message: message.into(),
    }
}

/// `typeof value === "string" && value.length <= max`.
fn js_str(value: Option<&Value>, max: usize) -> bool {
    matches!(value, Some(Value::String(text)) if utf16_len(text) <= max)
}

fn js_opt_str(value: Option<&Value>, max: usize) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => utf16_len(text) <= max,
        Some(_) => false,
    }
}

fn js_https_url(value: &Value) -> bool {
    match value {
        Value::String(text) => HTTPS_URL.is_match(text) && utf16_len(text) <= 2048,
        _ => false,
    }
}

/// `validateFunnel`: every problem, with a JSON-ish path.
pub(crate) fn validate_funnel(doc: &Value, for_publish: bool) -> Vec<FunnelProblem> {
    let mut out = Vec::new();
    let Value::Object(document) = doc else {
        if doc.is_array() {
            return vec![
                problem("theme", "is required"),
                problem("steps", "must be a list"),
            ];
        }
        return vec![problem("", "must be an object with theme and steps")];
    };
    let empty_theme = Map::new();
    let theme = match document.get("theme") {
        Some(Value::Object(theme)) => Some(theme),
        // `typeof [] === "object"`: an array has no theme fields, so each one is reported.
        Some(Value::Array(_)) => Some(&empty_theme),
        _ => None,
    };
    match theme {
        Some(theme) => {
            for key in ["background", "text", "accent", "button_text"] {
                let ok = matches!(theme.get(key), Some(Value::String(text)) if HEX.is_match(text));
                if !ok {
                    out.push(problem(
                        &format!("theme.{key}"),
                        "must be a colour like #0A0A0A",
                    ));
                }
            }
            let radius_ok = matches!(
                theme.get("corner_radius"),
                Some(Value::Number(number))
                    if number.as_f64().is_some_and(|value| (0.0..=24.0).contains(&value))
            );
            if !radius_ok {
                out.push(problem(
                    "theme.corner_radius",
                    "must be a number from 0 to 24",
                ));
            }
        }
        None => out.push(problem("theme", "is required")),
    }
    let steps = match document.get("steps") {
        Some(Value::Array(steps)) => steps,
        _ => {
            out.push(problem("steps", "must be a list"));
            return out;
        }
    };
    if steps.is_empty() {
        out.push(problem("steps", "needs at least one step"));
    }
    if steps.len() > FUNNEL_MAX_STEPS {
        out.push(problem(
            "steps",
            format!("can have at most {FUNNEL_MAX_STEPS} steps"),
        ));
    }
    let mut ids: Vec<String> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let at = format!("steps[{index}]");
        let Value::Object(step) = step else {
            out.push(problem(&at, "must be an object"));
            continue;
        };
        match step.get("id") {
            Some(Value::String(id)) if STEP_ID.is_match(id) => {
                if ids.contains(id) {
                    out.push(problem(
                        &format!("{at}.id"),
                        format!("\"{id}\" is used twice"),
                    ));
                } else {
                    ids.push(id.clone());
                }
            }
            _ => out.push(problem(
                &format!("{at}.id"),
                "must be 1-40 lower-case letters, digits, - or _",
            )),
        }
        let step_type = match step.get("type") {
            Some(Value::String(step_type)) if STEP_TYPES.contains(&step_type.as_str()) => {
                step_type.clone()
            }
            _ => {
                out.push(problem(
                    &format!("{at}.type"),
                    "must be question, info, email, paywall or success",
                ));
                continue;
            }
        };
        let title_ok = js_str(step.get("title"), FUNNEL_MAX_TITLE)
            && matches!(step.get("title"), Some(Value::String(title)) if !title.trim().is_empty());
        if !title_ok {
            out.push(problem(
                &format!("{at}.title"),
                format!("is required (at most {FUNNEL_MAX_TITLE} characters)"),
            ));
        }
        if !js_opt_str(step.get("subtitle"), FUNNEL_MAX_TEXT) {
            out.push(problem(
                &format!("{at}.subtitle"),
                format!("must be text of at most {FUNNEL_MAX_TEXT} characters"),
            ));
        }
        if !js_opt_str(step.get("button_label"), 40) {
            out.push(problem(
                &format!("{at}.button_label"),
                "must be text of at most 40 characters",
            ));
        }
        match step_type.as_str() {
            "question" => {
                match step.get("options") {
                    Some(Value::Array(options))
                        if !options.is_empty() && options.len() <= FUNNEL_MAX_OPTIONS =>
                    {
                        let mut option_ids: Vec<String> = Vec::new();
                        for (option_index, option) in options.iter().enumerate() {
                            let option_at = format!("{at}.options[{option_index}]");
                            let id = option.get("id");
                            let id_ok = match id {
                                Some(Value::String(id))
                                    if STEP_ID.is_match(id) && !option_ids.contains(id) =>
                                {
                                    option_ids.push(id.clone());
                                    true
                                }
                                _ => false,
                            };
                            if !id_ok {
                                out.push(problem(
                                    &format!("{option_at}.id"),
                                    "must be a unique id",
                                ));
                            }
                            let label_ok = js_str(option.get("label"), 80)
                                && matches!(
                                    option.get("label"),
                                    Some(Value::String(label)) if !label.trim().is_empty()
                                );
                            if !label_ok {
                                out.push(problem(
                                    &format!("{option_at}.label"),
                                    "is required (at most 80 characters)",
                                ));
                            }
                        }
                    }
                    _ => out.push(problem(
                        &format!("{at}.options"),
                        format!("needs 1 to {FUNNEL_MAX_OPTIONS} options"),
                    )),
                }
                match step.get("attribute") {
                    None | Some(Value::Null) => {}
                    Some(Value::String(attribute)) if ATTRIBUTE.is_match(attribute) => {}
                    Some(_) => out.push(problem(
                        &format!("{at}.attribute"),
                        "must be an attribute name (letters, digits, _ . - $)",
                    )),
                }
            }
            "info" => {
                if !js_opt_str(step.get("body"), FUNNEL_MAX_TEXT) {
                    out.push(problem(
                        &format!("{at}.body"),
                        format!("must be text of at most {FUNNEL_MAX_TEXT} characters"),
                    ));
                }
                match step.get("image_url") {
                    None | Some(Value::Null) => {}
                    Some(Value::String(text)) if text.is_empty() => {}
                    Some(value) if js_https_url(value) => {}
                    Some(_) => {
                        out.push(problem(&format!("{at}.image_url"), "must be an https URL"))
                    }
                }
            }
            "email" if !js_opt_str(step.get("placeholder"), 80) => out.push(problem(
                &format!("{at}.placeholder"),
                "must be text of at most 80 characters",
            )),
            "paywall" => {
                if let Some(features) = step.get("features") {
                    let ok = matches!(features, Value::Array(values)
                        if values.len() <= FUNNEL_MAX_FEATURES
                            && values.iter().all(|value| js_str(Some(value), FUNNEL_MAX_TITLE)));
                    if !ok {
                        out.push(problem(
                            &format!("{at}.features"),
                            format!("must be at most {FUNNEL_MAX_FEATURES} short lines"),
                        ));
                    }
                }
                if !js_opt_str(step.get("offering"), 200) {
                    out.push(problem(
                        &format!("{at}.offering"),
                        "must be an offering identifier",
                    ));
                }
            }
            "success" if !js_opt_str(step.get("body"), FUNNEL_MAX_TEXT) => out.push(problem(
                &format!("{at}.body"),
                format!("must be text of at most {FUNNEL_MAX_TEXT} characters"),
            )),
            _ => {}
        }
    }
    for (index, step) in steps.iter().enumerate() {
        let Value::Object(step) = step else {
            continue;
        };
        if step.get("type") != Some(&Value::String("question".to_owned())) {
            continue;
        }
        let Some(Value::Array(options)) = step.get("options") else {
            continue;
        };
        for (option_index, option) in options.iter().enumerate() {
            let Some(next) = option.get("next") else {
                continue;
            };
            let allowed = matches!(next, Value::Null)
                || matches!(next, Value::String(text) if text.is_empty())
                || matches!(next, Value::String(text) if ids.contains(text));
            if !allowed {
                let target = match next {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                out.push(problem(
                    &format!("steps[{index}].options[{option_index}].next"),
                    format!("goes to \"{target}\", which is not a step"),
                ));
            }
        }
    }
    if for_publish && !steps.is_empty() {
        let pay = steps
            .iter()
            .position(|step| step.get("type") == Some(&Value::String("paywall".to_owned())));
        let success = steps
            .iter()
            .position(|step| step.get("type") == Some(&Value::String("success".to_owned())));
        if pay.is_none() {
            out.push(problem("steps", "needs a paywall step to sell anything"));
        }
        match success {
            None => out.push(problem("steps", "needs a success step")),
            Some(success) if Some(success) != steps.len().checked_sub(1) => {
                out.push(problem(
                    &format!("steps[{success}]"),
                    "the success step must be the last step",
                ));
            }
            _ => {}
        }
        if let (Some(pay), Some(success)) = (pay, success)
            && pay > success
        {
            out.push(problem(
                &format!("steps[{pay}]"),
                "the paywall must come before the success step",
            ));
        }
        if steps
            .iter()
            .filter(|step| step.get("type") == Some(&Value::String("paywall".to_owned())))
            .count()
            > 1
        {
            out.push(problem("steps", "can have only one paywall step"));
        }
        if steps
            .iter()
            .filter(|step| step.get("type") == Some(&Value::String("success".to_owned())))
            .count()
            > 1
        {
            out.push(problem("steps", "can have only one success step"));
        }
    }
    out
}

/// `normalizeFunnel`: missing theme fields filled, unknown keys dropped.
pub(crate) fn normalize_funnel(document: &Value) -> Result<Value, V2Error> {
    let Value::Object(doc) = document else {
        return Err(V2Error::internal(
            "normalizeFunnel called with a non-object",
        ));
    };
    let mut theme = crate::web::default_theme();
    if let Some(Value::Object(stored)) = doc.get("theme") {
        for (key, value) in stored {
            theme.insert(key.clone(), value.clone());
        }
    }
    let steps = match doc.get("steps") {
        Some(Value::Array(steps)) => steps.clone(),
        _ => Vec::new(),
    };
    let mut normalized = Vec::with_capacity(steps.len());
    for step in &steps {
        let Value::Object(step) = step else {
            return Err(V2Error::internal(
                "normalizeFunnel called with a non-object step",
            ));
        };
        let mut base = Map::new();
        base.insert(
            "id".to_owned(),
            step.get("id").cloned().unwrap_or(Value::Null),
        );
        base.insert(
            "type".to_owned(),
            step.get("type").cloned().unwrap_or(Value::Null),
        );
        base.insert(
            "title".to_owned(),
            step.get("title").cloned().unwrap_or(Value::Null),
        );
        base.insert(
            "subtitle".to_owned(),
            match step.get("subtitle") {
                None | Some(Value::Null) => Value::Null,
                Some(value) => value.clone(),
            },
        );
        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        let keep: &[&str] = match step_type {
            "question" => &["options", "multiple", "attribute", "button_label"],
            "info" => &["body", "image_url", "button_label"],
            "email" => &["placeholder", "required", "button_label"],
            "paywall" => &[
                "offering",
                "features",
                "highlight_package",
                "discount_id",
                "allow_codes",
                "button_label",
            ],
            "success" => &["body", "show_redemption"],
            _ => &[],
        };
        for key in keep {
            if let Some(value) = step.get(*key) {
                base.insert((*key).to_owned(), value.clone());
            }
        }
        if step_type == "question" {
            let empty: Vec<Value> = Vec::new();
            let options = match step.get("options") {
                Some(Value::Array(options)) => options,
                _ => &empty,
            };
            let mut normalized_options = Vec::with_capacity(options.len());
            for option in options {
                let mut out = Map::new();
                out.insert(
                    "id".to_owned(),
                    option.get("id").cloned().unwrap_or(Value::Null),
                );
                out.insert(
                    "label".to_owned(),
                    option.get("label").cloned().unwrap_or(Value::Null),
                );
                if let Some(Value::String(next)) = option.get("next")
                    && !next.is_empty()
                {
                    out.insert("next".to_owned(), json!(next));
                }
                normalized_options.push(Value::Object(out));
            }
            base.insert("options".to_owned(), Value::Array(normalized_options));
        }
        normalized.push(Value::Object(base));
    }
    let mut theme_out = Map::new();
    for key in [
        "background",
        "text",
        "accent",
        "button_text",
        "corner_radius",
    ] {
        if let Some(value) = theme.get(key) {
            theme_out.insert(key.to_owned(), value.clone());
        }
    }
    Ok(json!({ "theme": theme_out, "steps": normalized }))
}

/// `starterFunnel()`: the five-step starting funnel.
pub(crate) fn starter_funnel() -> Value {
    json!({
        "theme": crate::web::default_theme(),
        "steps": [
            {"id": "goal", "type": "question", "title": "What do you want to get done?", "subtitle": "Pick one. We will set up your plan around it.", "attribute": "goal",
             "options": [{"id": "focus", "label": "Focus on deep work"}, {"id": "habits", "label": "Build better habits"}, {"id": "sleep", "label": "Sleep better"}]},
            {"id": "plan", "type": "info", "title": "Your plan is ready", "body": "People with the same goal kept going 3 times longer with a daily plan.", "button_label": "Continue"},
            {"id": "email", "type": "email", "title": "Where should we send your plan?", "subtitle": "We will email your plan and your receipt.", "placeholder": "you@example.com", "required": true},
            {"id": "paywall", "type": "paywall", "title": "Unlock your full plan", "subtitle": "Cancel anytime.", "features": ["Your personal daily plan", "Reminders that adapt to you", "Progress on every device"], "allow_codes": true, "button_label": "Continue"},
            {"id": "success", "type": "success", "title": "You are in", "body": "Open the app to start your plan. Your purchase is waiting there.", "show_redemption": true}
        ]
    })
}

/// The `template: "blank"` funnel, normalized.
fn blank_funnel() -> Value {
    normalize_funnel(&json!({
        "theme": crate::web::default_theme(),
        "steps": [
            {"id": "paywall", "type": "paywall", "title": "Unlock everything", "allow_codes": true},
            {"id": "success", "type": "success", "title": "You are in", "show_redemption": true}
        ]
    }))
    .unwrap_or(Value::Null)
}

// ---- Bodies ----------------------------------------------------------------------------------

/// One validated `FunnelIn` body.
#[derive(Debug)]
pub(crate) struct FunnelInput {
    name: String,
    slug: Option<String>,
    app_id: Option<Option<String>>,
    template: Option<String>,
    draft: Option<Value>,
}

const FUNNEL_KEYS: [&str; 5] = ["name", "slug", "app_id", "template", "draft"];

fn slug_member(object: &Map<String, Value>) -> Result<Option<String>, V2Error> {
    let Some(text) = string_member(object, "slug", "")? else {
        return Ok(None);
    };
    crate::web::parse_slug_value(&text, "slug").map(Some)
}

/// `body(c, FunnelIn)`.
pub(crate) fn parse_funnel(body: &Value) -> Result<FunnelInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let name = crate::web::trim_bounds(
        &crate::web::required_string(object, "name", "")?,
        Some(1),
        Some(120),
        "name",
    )?;
    let slug = slug_member(object)?;
    let app_id = crate::web::nullable_nonempty_string(object, "app_id")?;
    let template = crate::web::enum_member(object, "template", "", &["starter", "blank"])?;
    let draft = match member(object, "draft") {
        None => None,
        Some(Value::Object(map)) => Some(Value::Object(map.clone())),
        Some(other) => return Err(type_error(other, "object", "draft")),
    };
    check_unknown(object, &FUNNEL_KEYS, "")?;
    Ok(FunnelInput {
        name,
        slug,
        app_id,
        template,
        draft,
    })
}

/// One validated `FunnelPatch` body.
#[derive(Debug, Default)]
pub(crate) struct FunnelPatch {
    name: Option<String>,
    slug: Option<String>,
    app_id: Option<Option<String>>,
    draft: Option<Value>,
}

const FUNNEL_PATCH_KEYS: [&str; 4] = ["name", "slug", "app_id", "draft"];

pub(crate) fn parse_funnel_patch(body: &Value) -> Result<FunnelPatch, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let mut patch = FunnelPatch::default();
    if member(object, "name").is_some() {
        patch.name = Some(crate::web::trim_bounds(
            &crate::web::required_string(object, "name", "")?,
            Some(1),
            Some(120),
            "name",
        )?);
    }
    patch.slug = slug_member(object)?;
    patch.app_id = crate::web::nullable_nonempty_string(object, "app_id")?;
    patch.draft = match member(object, "draft") {
        None => None,
        Some(Value::Object(map)) => Some(Value::Object(map.clone())),
        Some(other) => return Err(type_error(other, "object", "draft")),
    };
    check_unknown(object, &FUNNEL_PATCH_KEYS, "")?;
    Ok(patch)
}

/// One validated `GenerateIn` body.
#[derive(Debug)]
pub(crate) struct GenerateInput {
    prompt: String,
    app_name: Option<String>,
}

const GENERATE_KEYS: [&str; 2] = ["prompt", "app_name"];

pub(crate) fn parse_generate(body: &Value) -> Result<GenerateInput, V2Error> {
    let Value::Object(object) = body else {
        return Err(type_error(body, "object", ""));
    };
    let prompt = crate::web::trim_bounds(
        &crate::web::required_string(object, "prompt", "")?,
        Some(3),
        Some(FUNNEL_AI_MAX_PROMPT),
        "prompt",
    )?;
    let app_name = match string_member(object, "app_name", "")? {
        None => None,
        Some(name) => Some(crate::web::trim_bounds(&name, None, Some(80), "app_name")?),
    };
    check_unknown(object, &GENERATE_KEYS, "")?;
    Ok(GenerateInput { prompt, app_name })
}

/// `checkDoc`: the first problem, the size limit, then the normalized document.
pub(crate) fn check_doc(doc: &Value) -> Result<Value, V2Error> {
    let problems = validate_funnel(doc, false);
    if let Some(first) = problems.first() {
        let param = format!("draft.{}", first.path);
        return Err(V2Error {
            status: StatusCode::BAD_REQUEST,
            kind: "parameter_error",
            message: format!("draft.{}: {}", first.path, first.message),
            param: Some(param),
            retryable: false,
        });
    }
    let text = serde_json::to_string(doc).unwrap_or_default();
    if utf16_len(&text) > 200_000 {
        return Err(V2Error::param("The funnel is too large.", "draft"));
    }
    normalize_funnel(doc)
}

// ---- Shapes ----------------------------------------------------------------------------------

/// `funnelShape`'s context: where the page lives.
struct FunnelContext {
    pay_base: String,
    domain: fr_db::web::WebDomainRow,
}

impl FunnelContext {
    fn shape(&self, funnel: &FunnelRow, with_doc: bool) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("object".to_owned(), json!("funnel"));
        out.insert("id".to_owned(), json!(funnel.id));
        out.insert("name".to_owned(), json!(funnel.name));
        out.insert("slug".to_owned(), json!(funnel.slug));
        out.insert("app_id".to_owned(), json!(funnel.app_id));
        out.insert(
            "status".to_owned(),
            json!(if funnel.published.is_some() {
                "published"
            } else {
                "draft"
            }),
        );
        let changed = match &funnel.published {
            None => true,
            Some(published) => *published != funnel.draft,
        };
        out.insert(
            "has_unpublished_changes".to_owned(),
            json!(funnel.published.is_some() && changed),
        );
        out.insert(
            "url".to_owned(),
            json!(page_url(&self.pay_base, &self.domain, &funnel.slug)),
        );
        out.insert(
            "published_at".to_owned(),
            match funnel.published_at {
                Some(value) => json!(value.timestamp_millis()),
                None => Value::Null,
            },
        );
        out.insert(
            "created_at".to_owned(),
            json!(funnel.created_at.timestamp_millis()),
        );
        out.insert(
            "updated_at".to_owned(),
            json!(funnel.updated_at.timestamp_millis()),
        );
        match funnel.draft.get("steps") {
            Some(Value::Array(steps)) => {
                out.insert("steps".to_owned(), json!(steps.len()));
            }
            Some(Value::String(steps)) => {
                out.insert("steps".to_owned(), json!(utf16_len(steps)));
            }
            _ => {}
        }
        if with_doc {
            out.insert("draft".to_owned(), funnel.draft.clone());
            let problems: Vec<Value> = validate_funnel(&funnel.draft, true)
                .into_iter()
                .map(|problem| json!({"path": problem.path, "message": problem.message}))
                .collect();
            out.insert("problems".to_owned(), Value::Array(problems));
        }
        out
    }
}

async fn funnel_context(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<FunnelContext, V2Error> {
    let pay_base = pay_base_of(
        state.pay_url(),
        &crate::offerings::request_origin(headers, uri),
    );
    let domain = domain_of(client, project_id, request_now(state)).await?;
    Ok(FunnelContext { pay_base, domain })
}

// ---- Routes ----------------------------------------------------------------------------------

async fn funnels_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match funnels_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnels_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let rows = fr_db::web::funnels(&client, project_id).await?;
    let now = request_now(state);
    let since = now - chrono::Duration::days(30);
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let stats = fr_db::web::funnel_stats(&client, &ids, since).await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    let shapes: Vec<(String, Value)> = rows
        .iter()
        .map(|funnel| {
            let views = stats
                .iter()
                .find(|stat| stat.funnel_id == funnel.id && stat.event_type == "funnel_viewed")
                .map(|stat| stat.n)
                .unwrap_or(0);
            let purchases = stats
                .iter()
                .find(|stat| stat.funnel_id == funnel.id && stat.event_type == "purchase")
                .map(|stat| stat.n)
                .unwrap_or(0);
            let mut shape = context.shape(funnel, false);
            shape.insert("views_30d".to_owned(), json!(views));
            shape.insert("purchases_30d".to_owned(), json!(purchases));
            (funnel.id.clone(), Value::Object(shape))
        })
        .collect();
    let by_id: std::collections::HashMap<String, Value> = shapes.into_iter().collect();
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| by_id.get(&row.id).cloned().unwrap_or(Value::Null),
    )?;
    drop(client);
    Ok(body)
}

async fn funnel_get(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match funnel_get_answer(&state, &project_id, &funnel_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn find_funnel(
    client: &fr_db::Client,
    project_id: &str,
    funnel_id: &str,
) -> Result<FunnelRow, V2Error> {
    fr_db::web::funnel(client, project_id, funnel_id)
        .await?
        .ok_or_else(|| v2::not_found("Funnel"))
}

async fn funnel_get_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    drop(client);
    Ok(Value::Object(context.shape(&funnel, true)))
}

async fn funnel_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match funnel_create_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let input = parse_funnel(&read_json(body)?)?;
    let app = default_stripe_app(
        &client,
        project_id,
        input.app_id.as_ref().and_then(|value| value.as_deref()),
    )
    .await?;
    let mut doc = match &input.draft {
        Some(draft) => check_doc(draft)?,
        None if input.template.as_deref() == Some("blank") => blank_funnel(),
        None => starter_funnel(),
    };
    if let Some(app) = &app
        && input.draft.is_none()
    {
        let config = web_config_of(&client, app).await?;
        if let Some(theme) = config.config.get("theme") {
            doc["theme"] = theme.clone();
        }
    }
    let slug = match input.slug.clone() {
        Some(slug) => slug,
        None => crate::web::unique_slug(&client, project_id, &input.name).await?,
    };
    if !crate::web::slug_free(&client, project_id, &slug, None, None).await? {
        return Err(crate::web::conflict_slug());
    }
    let now = request_now(state);
    let id = format!("fnl_{}", crate::web::random_suffix(12)?);
    let funnel = fr_db::web::insert_funnel(
        &client,
        &fr_db::web::NewFunnel {
            id: &id,
            project_id,
            app_id: app.as_ref().map(|app| app.id.as_str()),
            name: &input.name,
            slug: &slug,
            draft: &doc,
            created_at: now,
        },
    )
    .await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    drop(client);
    Ok(Value::Object(context.shape(&funnel, true)))
}

async fn funnel_patch(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match funnel_patch_answer(&state, &project_id, &funnel_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_patch_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let patch = parse_funnel_patch(&read_json(body)?)?;
    if let Some(slug) = &patch.slug
        && slug != &funnel.slug
        && !crate::web::slug_free(&client, project_id, slug, None, Some(&funnel.id)).await?
    {
        return Err(crate::web::conflict_slug());
    }
    let app = match &patch.app_id {
        Some(app_id) => default_stripe_app(&client, project_id, app_id.as_deref()).await?,
        None => None,
    };
    let app_id: Option<&str> = match &patch.app_id {
        Some(_) => app.as_ref().map(|app| app.id.as_str()),
        None => funnel.app_id.as_deref(),
    };
    let draft = match &patch.draft {
        Some(draft) => check_doc(draft)?,
        None => funnel.draft.clone(),
    };
    let now = request_now(state);
    let row = fr_db::web::update_funnel(
        &client,
        &funnel.id,
        app_id,
        patch.name.as_deref().unwrap_or(&funnel.name),
        patch.slug.as_deref().unwrap_or(&funnel.slug),
        &draft,
        now,
    )
    .await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    drop(client);
    Ok(Value::Object(context.shape(&row, true)))
}

async fn funnel_delete(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match funnel_delete_answer(&state, &project_id, &funnel_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_delete_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    fr_db::web::delete_funnel(&client, &funnel.id).await?;
    let now = request_now(state);
    drop(client);
    Ok(json!({
        "object": "funnel",
        "id": funnel.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn funnel_publish(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match funnel_publish_answer(&state, &project_id, &funnel_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_publish_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let problems = validate_funnel(&funnel.draft, true);
    if let Some(first) = problems.first() {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "unprocessable_entity_error",
            message: format!(
                "The funnel cannot be published: {} {}.",
                first.path, first.message
            ),
            param: Some(format!("draft.{}", first.path)),
            retryable: false,
        });
    }
    let app = default_stripe_app(&client, project_id, funnel.app_id.as_deref()).await?;
    let Some(app) = app else {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "unprocessable_entity_error",
            message: "Connect Stripe on the Web page before publishing a funnel.".to_owned(),
            param: None,
            retryable: false,
        });
    };
    let now = request_now(state);
    let row = fr_db::web::publish_funnel(&client, &funnel.id, &app.id, now).await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    drop(client);
    Ok(Value::Object(context.shape(&row, true)))
}

async fn funnel_unpublish(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match funnel_unpublish_answer(&state, &project_id, &funnel_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_unpublish_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let now = request_now(state);
    let row = fr_db::web::unpublish_funnel(&client, &funnel.id, now).await?;
    let context = funnel_context(state, &client, project_id, headers, uri).await?;
    drop(client);
    Ok(Value::Object(context.shape(&row, true)))
}

async fn funnel_analytics(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match funnel_analytics_answer(&state, &project_id, &funnel_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `Math.min(365, Math.max(1, Math.trunc(Number(value ?? 30)) || 30))`.
fn analytics_days(query: &[(String, String)]) -> i64 {
    let raw = crate::v2::first(query, "days").unwrap_or("30");
    let number = crate::v2::js_number(raw).unwrap_or(0.0);
    let value = if number.is_finite() {
        number.trunc() as i64
    } else {
        0
    };
    let value = if value == 0 { 30 } else { value };
    value.clamp(1, 365)
}

async fn funnel_analytics_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let days = analytics_days(query);
    let now = request_now(state);
    let since = now - chrono::Duration::days(days);
    let groups = fr_db::web::funnel_event_groups(&client, &funnel.id, since).await?;
    let daily = fr_db::web::funnel_daily(&client, &funnel.id, since).await?;
    let count = |event_type: &str, step: Option<&str>| -> i64 {
        groups
            .iter()
            .filter(|row| {
                row.event_type == event_type
                    && step.is_none_or(|step| row.step_id.as_deref() == Some(step))
            })
            .map(|row| row.sessions)
            .sum()
    };
    let views = count("funnel_viewed", None);
    let purchases: i64 = groups
        .iter()
        .filter(|row| row.event_type == "purchase")
        .map(|row| row.total)
        .sum();
    let revenue: f64 = groups
        .iter()
        .filter(|row| row.event_type == "purchase")
        .map(|row| row.revenue)
        .sum();
    let doc = funnel.published.as_ref().unwrap_or(&funnel.draft).clone();
    let steps: Vec<Value> = doc
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter_map(|step| {
                    let id = step.get("id")?.as_str()?;
                    let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
                    let title = step.get("title").and_then(Value::as_str).unwrap_or("");
                    let viewed = if step_type == "success" {
                        purchases.max(count("step_viewed", Some(id)))
                    } else {
                        count("step_viewed", Some(id))
                    };
                    let completed = if step_type == "success" {
                        purchases
                    } else {
                        count("step_completed", Some(id))
                    };
                    let drop_off = if viewed > 0 {
                        js_round((1.0 - completed as f64 / viewed as f64) * 1000.0) / 1000.0
                    } else {
                        0.0
                    };
                    Some(json!({
                        "id": id,
                        "type": step_type,
                        "title": title,
                        "viewed": viewed,
                        "completed": completed,
                        "drop_off": drop_off,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut by_day: Vec<(String, i64, i64)> = Vec::new();
    for i in (0..days).rev() {
        let day = now - chrono::Duration::days(i);
        by_day.push((day.format("%Y-%m-%d").to_string(), 0, 0));
    }
    for row in &daily {
        if let Some(entry) = by_day.iter_mut().find(|(day, _, _)| *day == row.day) {
            if row.event_type == "funnel_viewed" {
                entry.1 = row.sessions;
            } else {
                entry.2 = row.sessions;
            }
        }
    }
    let conversion = if views > 0 {
        js_round((purchases as f64 / views as f64) * 10_000.0) / 10_000.0
    } else {
        0.0
    };
    let body = json!({
        "object": "funnel_analytics",
        "funnel_id": funnel.id,
        "days": days,
        "views": views,
        "checkouts": count("checkout_started", None),
        "purchases": purchases,
        "conversion": conversion,
        "revenue_usd": js_round(revenue * 100.0) / 100.0,
        "steps": steps,
        "daily": by_day.iter().map(|(date, views, purchases)| json!({"date": date, "views": views, "purchases": purchases})).collect::<Vec<_>>(),
    });
    drop(client);
    Ok(body)
}

async fn funnel_preview_data(
    State(state): State<AppState>,
    Path((project_id, funnel_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match funnel_preview_data_answer(&state, &project_id, &funnel_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `webPackages`' page packages: name, price labels and the "Save N%" badge of the cheapest plan.
async fn page_packages(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
    offering_id: &str,
) -> Result<Vec<PagePackage>, V2Error> {
    let rows = fr_db::web_checkout::web_packages(client, project_id, app_id, offering_id).await?;
    let mut out: Vec<PagePackage> = Vec::new();
    for row in &rows {
        let name = Some(row.package.display_name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| row.product.display_name.clone())
            .unwrap_or_else(|| row.package.lookup_key.clone());
        let (price, period, detail) = price_labels(
            row.web.amount_minor,
            &row.web.currency,
            row.web.interval.as_deref(),
            row.web.interval_count,
            row.web.trial_days,
        );
        out.push(PagePackage {
            id: row.package.lookup_key.clone(),
            name,
            price,
            period,
            detail,
            badge: None,
        });
    }
    let monthly: Vec<(usize, f64)> = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            per_month(
                row.web.amount_minor,
                row.web.interval.as_deref(),
                row.web.interval_count,
            )
            .map(|months| (index, months))
        })
        .collect();
    if monthly.len() > 1 {
        let best = monthly
            .iter()
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .copied()
            .expect("non-empty");
        let worst = monthly
            .iter()
            .filter(|(index, _)| rows[*index].web.currency == rows[best.0].web.currency)
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .copied()
            .expect("best is in the list");
        let save = js_round((1.0 - best.1 / worst.1) * 100.0);
        if save >= 5.0 {
            out[best.0].badge = Some(format!("Save {save}%"));
        }
    }
    Ok(out)
}

/// `perMonth` (services/web/catalog.ts): minor units per month, or `None` without an interval.
fn per_month(
    amount_minor: i64,
    interval: Option<&str>,
    interval_count: Option<i32>,
) -> Option<f64> {
    let interval = interval?;
    let n = f64::from(interval_count.unwrap_or(1));
    let months = match interval {
        "year" => 12.0 * n,
        "month" => n,
        "week" => 7.0 * n / 30.4,
        _ => n / 30.4,
    };
    Some(amount_minor as f64 / months)
}

fn look_json(look: &crate::web_pages::PageLook) -> Value {
    json!({
        "app_name": look.app_name,
        "logo_url": look.logo_url,
        "terms_url": look.terms_url,
        "privacy_url": look.privacy_url,
        "support_email": look.support_email,
    })
}

async fn funnel_preview_data_answer(
    state: &AppState,
    project_id: &str,
    funnel_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let funnel = find_funnel(&client, project_id, funnel_id).await?;
    let app = default_stripe_app(&client, project_id, funnel.app_id.as_deref())
        .await
        .ok()
        .flatten();
    let offerings = fr_db::catalog_v2::offerings(&client, project_id).await?;
    let mut packages: Map<String, Value> = Map::new();
    if let Some(app) = &app {
        for offering in &offerings {
            let list = page_packages(&client, project_id, &app.id, &offering.id).await?;
            let value = Value::Array(
                list.iter()
                    .map(|package| {
                        json!({
                            "id": package.id,
                            "name": package.name,
                            "price": package.price,
                            "period": package.period,
                            "detail": package.detail,
                            "badge": package.badge,
                        })
                    })
                    .collect(),
            );
            packages.insert(offering.lookup_key.clone(), value.clone());
            if offering.is_current {
                packages.insert(String::new(), value);
            }
        }
    }
    let look = match &app {
        Some(app) => {
            let config = web_config_of(&client, app).await?;
            look_json(&look_of(&config.config))
        }
        None => json!({"app_name": "Your app"}),
    };
    let discounts: Vec<Value> = fr_db::web::discounts(&client, project_id)
        .await?
        .iter()
        .map(|discount| {
            json!({
                "id": discount.id,
                "name": discount.customer_facing_name,
                "identifier": discount.identifier,
            })
        })
        .collect();
    let body = json!({
        "object": "funnel_preview_data",
        "app_id": app.as_ref().map(|app| app.id.clone()),
        "look": look,
        "packages": packages,
        "presets": theme_presets(),
        "offerings": offerings.iter().map(|offering| json!({
            "id": offering.id,
            "lookup_key": offering.lookup_key,
            "display_name": offering.display_name,
            "is_current": offering.is_current,
            "web_packages": packages.get(&offering.lookup_key).and_then(Value::as_array).map(Vec::len).unwrap_or(0),
        })).collect::<Vec<_>>(),
        "discounts": discounts,
    });
    drop(client);
    Ok(body)
}

/// `Math.round` (half towards +∞) for a finite value.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

async fn funnel_ai(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match funnel_ai_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn funnel_ai_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    drop(client);
    let ai = state.paywall_ai();
    Ok(json!({
        "object": "funnel_ai",
        "available": ai.is_some(),
        "provider": ai.map(|ai| ai.provider),
        "model": ai.map(|ai| ai.model.clone()),
        "max_prompt_length": FUNNEL_AI_MAX_PROMPT,
    }))
}

async fn funnel_generate(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match funnel_generate_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

fn server_error(status: StatusCode, message: impl Into<String>, retryable: bool) -> V2Error {
    V2Error {
        status,
        kind: "server_error",
        message: message.into(),
        param: None,
        retryable,
    }
}

fn rate_limited(message: &str) -> V2Error {
    V2Error {
        status: StatusCode::TOO_MANY_REQUESTS,
        kind: "rate_limit_error",
        message: message.to_owned(),
        param: None,
        retryable: true,
    }
}

async fn funnel_generate_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    // Before the body is read: a server with no model says so whatever was sent.
    let Some(ai) = state.paywall_ai() else {
        return Err(server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "No language model is configured. On a self-hosted server set AI_GATEWAY_API_KEY, \
             OPENAI_API_KEY or ANTHROPIC_API_KEY.",
            false,
        ));
    };
    let input = parse_generate(&read_json(body)?)?;
    let now = request_now(state);
    if !fr_db::rate_limit::hit(&client, &format!("paywall-ai:{project_id}"), 1, 5_000, now).await? {
        return Err(rate_limited(
            "One generation every 5 seconds. Try again in a moment.",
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
            "This project has used its 60 AI generations for today.",
        ));
    }
    if let Principal::User { user_id, .. } = &principal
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
            "You have used your 100 AI generations for today.",
        ));
    }
    if !fr_db::rate_limit::hit(&client, "paywall-ai-server", 5_000, 86_400_000, now).await? {
        return Err(rate_limited(
            "AI generation is busy today. Try again tomorrow.",
        ));
    }
    drop(client);
    let Some(model) = state.paywall_model() else {
        eprintln!(
            "funnel AI: {} · {} has no transport in this deployment",
            ai.provider, ai.model
        );
        return Err(server_error(
            StatusCode::BAD_GATEWAY,
            "The language model did not answer. Try again.",
            true,
        ));
    };
    let m = crate::funnel_ai::funnel_ai_messages(&input.prompt, input.app_name.as_deref());
    let answer = match model.complete(&m.system, &m.user).await {
        Ok(answer) => answer,
        Err(error) => {
            eprintln!("funnel AI {error}");
            return Err(server_error(
                StatusCode::BAD_GATEWAY,
                "The language model did not answer. Try again.",
                true,
            ));
        }
    };
    let not_a_funnel = || {
        server_error(
            StatusCode::BAD_GATEWAY,
            "The language model's answer was not a funnel. Try again or reword the request.",
            true,
        )
    };
    let raw = crate::funnel_ai::extract_funnel_json(&answer).map_err(|_| not_a_funnel())?;
    let out = crate::funnel_ai::repair_funnel(&raw).map_err(|_| not_a_funnel())?;
    if let Some(first) = out.problems.first() {
        return Err(server_error(
            StatusCode::BAD_GATEWAY,
            format!(
                "The generated funnel is not valid ({}: {}). Try again.",
                first.path, first.message
            ),
            true,
        ));
    }
    Ok(json!({
        "object": "funnel_generation",
        "draft": out.funnel,
        "fixes": out.fixes,
        "provider": model.provider(),
        "model": model.model(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_problem(doc: Value) -> (String, String) {
        let problems = validate_funnel(&doc, false);
        let first = problems.first().expect("a problem");
        (first.path.clone(), first.message.clone())
    }

    fn publish_problems(doc: Value) -> Vec<(String, String)> {
        validate_funnel(&doc, true)
            .into_iter()
            .map(|problem| (problem.path, problem.message))
            .collect()
    }

    fn valid_theme() -> Value {
        json!({"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0})
    }

    fn issue(error: V2Error) -> (String, Option<String>) {
        (error.message, error.param)
    }

    #[test]
    fn validation_matches_the_typescript_problems() {
        assert_eq!(
            first_problem(Value::Null),
            (
                "".to_owned(),
                "must be an object with theme and steps".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!("x")),
            (
                "".to_owned(),
                "must be an object with theme and steps".to_owned()
            )
        );
        assert_eq!(
            validate_funnel(&json!([]), false),
            vec![
                FunnelProblem {
                    path: "theme".to_owned(),
                    message: "is required".to_owned()
                },
                FunnelProblem {
                    path: "steps".to_owned(),
                    message: "must be a list".to_owned()
                },
            ]
        );
        assert_eq!(
            first_problem(json!({})),
            ("theme".to_owned(), "is required".to_owned())
        );
        assert_eq!(
            first_problem(json!({"theme": "x"})),
            ("theme".to_owned(), "is required".to_owned())
        );
        let array_theme = validate_funnel(&json!({"theme": []}), false);
        assert_eq!(array_theme.len(), 6);
        assert_eq!(array_theme[0].path, "theme.background");
        assert_eq!(array_theme[4].path, "theme.corner_radius");
        assert_eq!(array_theme[5].message, "must be a list");
        assert_eq!(
            first_problem(json!({"theme": {}, "steps": []})),
            (
                "theme.background".to_owned(),
                "must be a colour like #0A0A0A".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": []})),
            ("steps".to_owned(), "needs at least one step".to_owned())
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": [{}]})),
            (
                "steps[0].id".to_owned(),
                "must be 1-40 lower-case letters, digits, - or _".to_owned()
            )
        );
        // A step with a bad type stops there: its title is not checked.
        let bad_type = validate_funnel(
            &json!({"theme": valid_theme(), "steps": [{"id": "a", "type": "nope"}]}),
            false,
        );
        assert_eq!(bad_type.len(), 1);
        assert_eq!(bad_type[0].path, "steps[0].type");
        assert_eq!(
            first_problem(
                json!({"theme": valid_theme(), "steps": [{"id": "a", "type": "question", "title": "T", "options": []}]})
            ),
            (
                "steps[0].options".to_owned(),
                "needs 1 to 8 options".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": [
                {"id": "a", "type": "question", "title": "T", "options": [{"id": "x", "label": "X"}, {"id": "x", "label": "Y"}], "attribute": "bad attr"}
            ]})),
            (
                "steps[0].options[1].id".to_owned(),
                "must be a unique id".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": [
                {"id": "a", "type": "info", "title": "T", "image_url": "http://x"},
                {"id": "a", "type": "email", "title": "  ", "placeholder": "x".repeat(81)}
            ]})),
            (
                "steps[0].image_url".to_owned(),
                "must be an https URL".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": [
                {"id": "pay", "type": "paywall", "title": "T", "features": (0..9).map(|_| json!("f")).collect::<Vec<_>>(), "offering": "o".repeat(201)}
            ]})),
            (
                "steps[0].features".to_owned(),
                "must be at most 8 short lines".to_owned()
            )
        );
        assert_eq!(
            first_problem(json!({"theme": valid_theme(), "steps": [
                {"id": "a", "type": "question", "title": "T", "options": [{"id": "x", "label": "X", "next": "nope"}, {"id": "y", "label": "Y", "next": ""}]},
                {"id": "b", "type": "success", "title": "S"}
            ]})),
            (
                "steps[0].options[0].next".to_owned(),
                "goes to \"nope\", which is not a step".to_owned()
            )
        );
        assert_eq!(
            publish_problems(json!({"theme": valid_theme(), "steps": [
                {"id": "a", "type": "success", "title": "S"},
                {"id": "b", "type": "paywall", "title": "P"},
                {"id": "c", "type": "paywall", "title": "P2"},
                {"id": "d", "type": "success", "title": "S2"}
            ]})),
            vec![
                (
                    "steps[0]".to_owned(),
                    "the success step must be the last step".to_owned()
                ),
                (
                    "steps[1]".to_owned(),
                    "the paywall must come before the success step".to_owned()
                ),
                (
                    "steps".to_owned(),
                    "can have only one paywall step".to_owned()
                ),
                (
                    "steps".to_owned(),
                    "can have only one success step".to_owned()
                ),
            ]
        );
        // The starter funnel is publishable.
        assert!(validate_funnel(&starter_funnel(), true).is_empty());
        assert!(validate_funnel(&blank_funnel(), true).is_empty());
    }

    #[test]
    fn normalization_matches_the_typescript() {
        let normalized = normalize_funnel(&json!({
            "theme": {},
            "steps": [
                {"id": "a", "type": "question", "title": "T", "extra": 1,
                 "options": [{"id": "x", "label": "X", "next": "b", "color": "red"}, {"id": "y", "label": "Y", "next": ""}]},
                {"id": "b", "type": "info", "title": "I", "image_url": null, "body": "b"}
            ]
        }))
        .unwrap();
        assert_eq!(
            normalized,
            json!({
                "theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0},
                "steps": [
                    {"id": "a", "type": "question", "title": "T", "subtitle": null,
                     "options": [{"id": "x", "label": "X", "next": "b"}, {"id": "y", "label": "Y"}]},
                    {"id": "b", "type": "info", "title": "I", "subtitle": null, "body": "b", "image_url": null}
                ]
            })
        );
        let normalized = normalize_funnel(&json!({
            "theme": {"background": "#000000", "extra": true},
            "steps": [{"id": "a", "type": "unknown", "title": "T", "body": "dropped"}]
        }))
        .unwrap();
        assert_eq!(
            normalized,
            json!({
                "theme": {"background": "#000000", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0},
                "steps": [{"id": "a", "type": "unknown", "title": "T", "subtitle": null}]
            })
        );
    }

    #[test]
    fn check_doc_prefixes_the_first_problem() {
        let error = check_doc(&json!({})).expect_err("invalid draft");
        assert_eq!(error.message, "draft.theme: is required");
        assert_eq!(error.param.as_deref(), Some("draft.theme"));
        let error = check_doc(&json!("x")).expect_err("not an object");
        assert_eq!(
            error.message,
            "draft.: must be an object with theme and steps"
        );
        assert_eq!(error.param.as_deref(), Some("draft."));
        let normalized = check_doc(&json!({
            "theme": valid_theme(),
            "steps": [{"id": "paywall", "type": "paywall", "title": "P"}, {"id": "success", "type": "success", "title": "S"}]
        }))
        .unwrap();
        assert_eq!(normalized["steps"][0]["subtitle"], Value::Null);
    }

    #[test]
    fn funnel_bodies_match_zod() {
        let body_issue = |value: Value| issue(parse_funnel(&value).expect_err("invalid body"));
        assert_eq!(body_issue(json!({})).0, "name: Required");
        assert_eq!(
            body_issue(json!({"name": "x", "template": "nope"})).0,
            "template: Invalid enum value. Expected 'starter' | 'blank', received 'nope'"
        );
        assert_eq!(
            body_issue(json!({"name": "x", "draft": []})).0,
            "draft: Expected object, received array"
        );
        assert!(parse_funnel(&json!({"name": "x", "app_id": null})).is_ok());
        assert_eq!(
            body_issue(json!({"name": "x", "nope": 1})).0,
            "Unrecognized key(s) in object: 'nope'"
        );
        let patch_issue = |value: Value| issue(parse_funnel_patch(&value).expect_err("invalid"));
        assert!(parse_funnel_patch(&json!({})).is_ok());
        assert_eq!(
            patch_issue(json!({"name": null})).0,
            "name: Expected string, received null"
        );
        assert_eq!(
            patch_issue(json!({"draft": []})).0,
            "draft: Expected object, received array"
        );
        let generate_issue = |value: Value| issue(parse_generate(&value).expect_err("invalid"));
        assert_eq!(generate_issue(json!({})).0, "prompt: Required");
        assert_eq!(
            generate_issue(json!({"prompt": "ab"})).0,
            "prompt: String must contain at least 3 character(s)"
        );
        assert!(parse_generate(&json!({"prompt": "  abc  "})).is_ok());
        assert_eq!(
            generate_issue(json!({"prompt": 5})).0,
            "prompt: Expected string, received number"
        );
        assert_eq!(
            generate_issue(json!({"prompt": "abc", "app_name": "x".repeat(81)})).0,
            "app_name: String must contain at most 80 character(s)"
        );
        assert_eq!(
            generate_issue(json!({"prompt": "abc", "nope": 1})).0,
            "Unrecognized key(s) in object: 'nope'"
        );
    }
}
