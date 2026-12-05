//! Strict validation and localization normalization for onboarding JSON documents.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Map, Value, json};

use crate::model::{
    BLOCK_TYPES, CONDITION_OPS, EXIT_ACTION_KINDS, MAX_SCREENS, OnboardingIssue,
    OnboardingValidation, SCREEN_KINDS,
};

struct Ctx {
    errors: Vec<OnboardingIssue>,
    warnings: Vec<OnboardingIssue>,
}

impl Ctx {
    fn new() -> Self {
        Self {
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn err(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        screen_id: Option<&str>,
    ) {
        self.errors.push(OnboardingIssue {
            path: path.into(),
            message: message.into(),
            screen_id: screen_id.map(str::to_owned),
        });
    }

    fn warn(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        screen_id: Option<&str>,
    ) {
        self.warnings.push(OnboardingIssue {
            path: path.into(),
            message: message.into(),
            screen_id: screen_id.map(str::to_owned),
        });
    }
}

/// Completes every non-default locale table with fallback strings from `default_locale`.
pub fn fill_locales(localizations: Option<&Value>, default_locale: &str) -> Map<String, Value> {
    let Some(Value::Object(tables)) = localizations else {
        return Map::new();
    };
    let base = match tables.get(default_locale) {
        Some(Value::Object(base)) => base.clone(),
        _ => Map::new(),
    };
    let mut out = Map::new();
    for (locale, table) in tables {
        if locale == default_locale {
            out.insert(locale.clone(), table.clone());
            continue;
        }
        let mut merged = base.clone();
        if let Value::Object(own) = table {
            for (key, value) in own {
                let empty = value.as_str().map(str::trim) == Some("");
                if !empty || !base.contains_key(key) {
                    merged.insert(key.clone(), value.clone());
                }
            }
        }
        out.insert(locale.clone(), Value::Object(merged));
    }
    out
}

/// Validates an onboarding JSON document before save or publish.
pub fn validate_onboarding(doc: &Value) -> OnboardingValidation {
    let mut ctx = Ctx::new();
    let Some(root) = doc.as_object() else {
        ctx.err("", "Onboarding document must be a JSON object.", None);
        return OnboardingValidation {
            valid: false,
            errors: ctx.errors,
            warnings: ctx.warnings,
        };
    };

    let version = root.get("version").and_then(Value::as_i64).unwrap_or(1);
    if version != 1 {
        ctx.err(
            "version",
            format!("Unsupported onboarding schema version {version}; expected 1."),
            None,
        );
    }

    let default_locale = root
        .get("default_locale")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let default_locale_str = match default_locale {
        Some(loc) => loc,
        None => {
            ctx.err("default_locale", "default_locale is required.", None);
            "en_US"
        }
    };

    let default_strings: Option<&Map<String, Value>> = root
        .get("localizations")
        .and_then(Value::as_object)
        .and_then(|locs| locs.get(default_locale_str))
        .and_then(Value::as_object);
    if default_strings.is_none() {
        ctx.err(
            format!("localizations.{default_locale_str}"),
            format!("Missing localization table for default locale '{default_locale_str}'."),
            None,
        );
    }

    // Warn on empty overrides in non-default locales.
    if let Some(Value::Object(locs)) = root.get("localizations") {
        for (locale, table) in locs {
            if locale == default_locale_str {
                continue;
            }
            if let Some(map) = table.as_object() {
                for (k, v) in map {
                    if v.as_str().map(str::trim) == Some("") {
                        ctx.warn(
                            format!("localizations.{locale}.{k}"),
                            format!(
                                "Empty string in locale '{locale}' for key '{k}'; will fall back to '{default_locale_str}'."
                            ),
                            None,
                        );
                    }
                }
            }
        }
    }

    // Validate screens.
    let mut screen_ids = BTreeSet::new();
    let mut screen_order = Vec::new();
    match root.get("screens").and_then(Value::as_array) {
        None => ctx.err("screens", "screens must be a non-empty array.", None),
        Some(screens) if screens.is_empty() => {
            ctx.err("screens", "Onboarding must have at least one screen.", None);
        }
        Some(screens) => {
            if screens.len() > MAX_SCREENS {
                ctx.err(
                    "screens",
                    format!(
                        "Onboarding has {} screens; maximum allowed is {MAX_SCREENS}.",
                        screens.len()
                    ),
                    None,
                );
            }
            for (idx, screen) in screens.iter().enumerate() {
                let prefix = format!("screens[{idx}]");
                let Some(obj) = screen.as_object() else {
                    ctx.err(&prefix, "Each screen must be a JSON object.", None);
                    continue;
                };
                let sid = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if sid.is_empty() {
                    ctx.err(format!("{prefix}.id"), "Screen id must be non-empty.", None);
                } else if !screen_ids.insert(sid.to_owned()) {
                    ctx.err(
                        format!("{prefix}.id"),
                        format!("Duplicate screen id '{sid}'."),
                        Some(sid),
                    );
                } else {
                    screen_order.push(sid.to_owned());
                }
                let sid_opt = (!sid.is_empty()).then_some(sid);

                let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
                if !SCREEN_KINDS.contains(&kind) {
                    ctx.err(
                        format!("{prefix}.kind"),
                        format!("Unknown screen kind '{kind}'."),
                        sid_opt,
                    );
                }

                // Check localization keys referenced by screen fields.
                for field in ["title_key", "subtitle_key", "cta_label_key"] {
                    if let Some(key) = obj
                        .get(field)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        check_loc_key(
                            &mut ctx,
                            default_strings,
                            &format!("{prefix}.{field}"),
                            key,
                            sid_opt,
                        );
                    }
                }

                // Validate auto_advance_ms if present.
                if let Some(ms) = obj.get("auto_advance_ms")
                    && !ms.is_null()
                {
                    match ms.as_i64() {
                        Some(n) if (300..=30_000).contains(&n) => {}
                        _ => ctx.err(
                            format!("{prefix}.auto_advance_ms"),
                            "auto_advance_ms must be between 300 and 30000 ms.",
                            sid_opt,
                        ),
                    }
                }

                // Validate attribute_key if present.
                if let Some(attr) = obj
                    .get("attribute_key")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    && !is_valid_attr_key(attr)
                {
                    ctx.err(
                        format!("{prefix}.attribute_key"),
                        format!("Invalid subscriber attribute key '{attr}'."),
                        sid_opt,
                    );
                }

                // Validate blocks.
                if let Some(blocks) = obj.get("blocks").and_then(Value::as_array) {
                    for (bidx, block) in blocks.iter().enumerate() {
                        validate_block(
                            &mut ctx,
                            default_strings,
                            block,
                            &format!("{prefix}.blocks[{bidx}]"),
                            sid_opt,
                        );
                    }
                }
            }
        }
    }

    // Validate transitions and build adjacency for reachability / cycle checks.
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for i in 0..screen_order.len().saturating_sub(1) {
        adj.entry(screen_order[i].clone())
            .or_default()
            .push(screen_order[i + 1].clone());
    }
    if let Some(transitions) = root.get("transitions").and_then(Value::as_array) {
        for (idx, tr) in transitions.iter().enumerate() {
            let prefix = format!("transitions[{idx}]");
            let Some(obj) = tr.as_object() else {
                ctx.err(&prefix, "Transition must be a JSON object.", None);
                continue;
            };
            let from = obj
                .get("from_screen_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let to = obj
                .get("to_screen_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !screen_ids.contains(from) {
                ctx.err(
                    format!("{prefix}.from_screen_id"),
                    format!("Unknown from_screen_id '{from}'."),
                    None,
                );
            }
            if !screen_ids.contains(to) {
                ctx.err(
                    format!("{prefix}.to_screen_id"),
                    format!("Unknown to_screen_id '{to}'."),
                    None,
                );
            }
            if from == to && !from.is_empty() {
                ctx.warn(
                    &prefix,
                    format!("Self-loop transition on screen '{from}'."),
                    Some(from),
                );
            }
            if let Some(cond) = obj.get("condition").and_then(Value::as_object) {
                let op = cond.get("op").and_then(Value::as_str).unwrap_or("");
                if !CONDITION_OPS.contains(&op) {
                    ctx.err(
                        format!("{prefix}.condition.op"),
                        format!("Unknown transition condition op '{op}'."),
                        (!from.is_empty()).then_some(from),
                    );
                }
                if op != "always"
                    && cond
                        .get("answer_key")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                {
                    ctx.err(
                        format!("{prefix}.condition.answer_key"),
                        format!("Condition op '{op}' requires an answer_key."),
                        (!from.is_empty()).then_some(from),
                    );
                }
            }
            if screen_ids.contains(from) && screen_ids.contains(to) {
                adj.entry(from.to_owned()).or_default().push(to.to_owned());
            }
        }
    }

    // Reachability check from the first screen.
    if let Some(first) = screen_order.first() {
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        visited.insert(first.clone());
        queue.push_back(first.clone());
        while let Some(node) = queue.pop_front() {
            if let Some(nexts) = adj.get(&node) {
                for next in nexts {
                    if visited.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        for sid in &screen_order {
            if !visited.contains(sid) {
                ctx.warn(
                    "screens",
                    format!("Screen '{sid}' is unreachable from the start screen '{first}'."),
                    Some(sid),
                );
            }
        }
    }

    // Validate exit_action if present.
    if let Some(exit) = root.get("exit_action")
        && !exit.is_null()
    {
        match exit.as_object() {
            None => ctx.err("exit_action", "exit_action must be an object.", None),
            Some(obj) => {
                let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
                if !EXIT_ACTION_KINDS.contains(&kind) {
                    ctx.err(
                        "exit_action.kind",
                        format!("Unknown exit_action kind '{kind}'."),
                        None,
                    );
                }
                if kind == "url" {
                    let url = obj.get("url").and_then(Value::as_str).unwrap_or("");
                    if !url.starts_with("https://") && !url.starts_with("http://") {
                        ctx.err(
                            "exit_action.url",
                            "exit_action url must start with https:// or http://.",
                            None,
                        );
                    }
                }
            }
        }
    }

    OnboardingValidation {
        valid: ctx.errors.is_empty(),
        errors: ctx.errors,
        warnings: ctx.warnings,
    }
}

fn validate_block(
    ctx: &mut Ctx,
    default_strings: Option<&Map<String, Value>>,
    block: &Value,
    prefix: &str,
    screen_id: Option<&str>,
) {
    let Some(obj) = block.as_object() else {
        ctx.err(prefix, "Block must be a JSON object.", screen_id);
        return;
    };
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if !BLOCK_TYPES.contains(&kind) {
        ctx.err(
            format!("{prefix}.type"),
            format!("Unknown block type '{kind}'."),
            screen_id,
        );
        return;
    }
    for key_field in ["text_key", "label_key", "placeholder_key"] {
        if let Some(key) = obj
            .get(key_field)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            check_loc_key(
                ctx,
                default_strings,
                &format!("{prefix}.{key_field}"),
                key,
                screen_id,
            );
        }
    }
    if matches!(kind, "single_choice" | "multi_choice") {
        match obj.get("options").and_then(Value::as_array) {
            Some(opts) if !opts.is_empty() => {
                let mut opt_ids = BTreeSet::new();
                for (oidx, opt) in opts.iter().enumerate() {
                    let op = format!("{prefix}.options[{oidx}]");
                    let Some(oobj) = opt.as_object() else {
                        ctx.err(&op, "Option must be an object.", screen_id);
                        continue;
                    };
                    let oid = oobj.get("id").and_then(Value::as_str).unwrap_or("");
                    if oid.is_empty() {
                        ctx.err(format!("{op}.id"), "Option id is required.", screen_id);
                    } else if !opt_ids.insert(oid.to_owned()) {
                        ctx.err(
                            format!("{op}.id"),
                            format!("Duplicate option id '{oid}'."),
                            screen_id,
                        );
                    }
                    if let Some(lk) = oobj
                        .get("label_key")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        check_loc_key(
                            ctx,
                            default_strings,
                            &format!("{op}.label_key"),
                            lk,
                            screen_id,
                        );
                    } else if oobj
                        .get("label")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        ctx.err(
                            format!("{op}.label_key"),
                            "Option requires label_key or label.",
                            screen_id,
                        );
                    }
                }
            }
            _ => ctx.err(
                format!("{prefix}.options"),
                format!("Block type '{kind}' requires at least one option."),
                screen_id,
            ),
        }
    }
    if let Some(attr) = obj
        .get("attribute_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        && !is_valid_attr_key(attr)
    {
        ctx.err(
            format!("{prefix}.attribute_key"),
            format!("Invalid subscriber attribute key '{attr}'."),
            screen_id,
        );
    }
}

fn check_loc_key(
    ctx: &mut Ctx,
    default_strings: Option<&Map<String, Value>>,
    path: &str,
    key: &str,
    screen_id: Option<&str>,
) {
    if let Some(strings) = default_strings
        && !strings.contains_key(key)
    {
        ctx.err(
            path,
            format!("Localization key '{key}' is missing from the default locale."),
            screen_id,
        );
    }
}

fn is_valid_attr_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && !key.starts_with('$')
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Normalizes a published onboarding document for SDK delivery: completes every locale table
/// from `default_locale` and resolves the requested `preferred_locale` (falling back to default).
pub fn normalize_for_sdk(doc: &Value, preferred_locale: Option<&str>) -> Value {
    let mut out = doc.clone();
    let Some(obj) = out.as_object_mut() else {
        return out;
    };
    let default_locale = obj
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("en_US")
        .to_owned();
    let filled = fill_locales(obj.get("localizations"), &default_locale);
    let active_locale = preferred_locale
        .and_then(|pref| {
            if filled.contains_key(pref) {
                Some(pref.to_owned())
            } else {
                // Match language prefix (e.g. "fr" or "fr-FR" -> "fr_FR").
                let normalized = pref.replace('-', "_");
                if filled.contains_key(&normalized) {
                    return Some(normalized);
                }
                let lang = normalized.split('_').next().unwrap_or("");
                filled
                    .keys()
                    .find(|k| k.split('_').next() == Some(lang))
                    .cloned()
            }
        })
        .unwrap_or_else(|| default_locale.clone());
    let resolved_strings = filled
        .get(&active_locale)
        .or_else(|| filled.get(&default_locale))
        .cloned()
        .unwrap_or_else(|| json!({}));
    obj.insert("localizations".to_owned(), Value::Object(filled));
    obj.insert("resolved_locale".to_owned(), Value::String(active_locale));
    obj.insert("resolved_strings".to_owned(), resolved_strings);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::templates::build_template;

    #[test]
    fn all_built_in_templates_are_valid() {
        for meta in crate::templates::TEMPLATES {
            let doc = build_template(meta.id, None).expect("template builds");
            let res = validate_onboarding(&doc);
            assert!(res.valid, "template {} invalid: {:?}", meta.id, res.errors);
        }
    }

    #[test]
    fn catches_missing_localization_and_bad_transition() {
        let doc = json!({
            "version": 1,
            "default_locale": "en_US",
            "localizations": { "en_US": { "hello": "Hello" } },
            "screens": [
                {
                    "id": "s1",
                    "kind": "welcome",
                    "title_key": "missing_title",
                    "blocks": []
                }
            ],
            "transitions": [
                {
                    "from_screen_id": "s1",
                    "to_screen_id": "ghost",
                    "condition": { "op": "eq", "answer_key": "goal", "value": "sleep" }
                }
            ]
        });
        let res = validate_onboarding(&doc);
        assert!(!res.valid);
        assert!(res.errors.iter().any(|e| e.path.contains("title_key")));
        assert!(res.errors.iter().any(|e| e.path.contains("to_screen_id")));
    }

    #[test]
    fn fill_locales_inherits_missing_and_empty_keys() {
        let locs = json!({
            "en_US": { "a": "Hello", "b": "World" },
            "fr_FR": { "a": "Bonjour", "b": "" }
        });
        let filled = fill_locales(Some(&locs), "en_US");
        assert_eq!(filled["fr_FR"]["a"], "Bonjour");
        assert_eq!(filled["fr_FR"]["b"], "World");
    }
}
