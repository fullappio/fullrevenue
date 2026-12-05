//! "Build with AI" for funnels (`packages/core/src/funnels/ai.ts`): the same model and caps as the
//! paywall generator. The model is asked for the funnel JSON; whatever it answers is repaired into
//! a funnel that validates for publishing (ids, a paywall step, the success step last) or refused.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::funnels::{FUNNEL_AI_MAX_PROMPT, FunnelProblem, normalize_funnel, validate_funnel};
use crate::v2::V2Error;

pub(crate) struct Messages {
    pub(crate) system: String,
    pub(crate) user: String,
}

/// `funnelAiMessages`.
pub(crate) fn funnel_ai_messages(prompt: &str, app_name: Option<&str>) -> Messages {
    let system = [
        "You design short web-to-app onboarding funnels that sell a mobile app subscription. Answer with one JSON object only, no prose.",
        r##"Shape: {"theme":{"background":"#RRGGBB","text":"#RRGGBB","accent":"#RRGGBB","button_text":"#RRGGBB","corner_radius":0-24},"steps":[...]}."##,
        "Step types (each has id: lower-case a-z0-9_-, type, title, optional subtitle):",
        r#"- question: {"options":[{"id","label","next"?}],"multiple"?:bool,"attribute"?:"snake_case_name"} 2-5 options, labels under 60 characters;"#,
        r#"- info: {"body","button_label"?} a short proof point or explanation;"#,
        r#"- email: {"placeholder","required":true};"#,
        r#"- paywall: {"features":["…"],"allow_codes":true,"button_label"} exactly one, after the questions;"#,
        r#"- success: {"body","show_redemption":true} exactly one, last."#,
        "Use 4 to 8 steps. Plain, specific, friendly copy. No emoji. High contrast colours.",
    ]
    .join("\n");
    let prompt: String = prompt.chars().take(FUNNEL_AI_MAX_PROMPT).collect();
    Messages {
        system,
        user: format!(
            "App: {}\nFunnel request: {prompt}",
            app_name.unwrap_or("the app")
        ),
    }
}

static FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```(?:json)?\s*(.*?)```").expect("fence"));
static NOT_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9_-]+").expect("slug"));
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#[0-9a-fA-F]{6}$").expect("hex"));

/// Pulls the first JSON object out of a model answer (`extractJson` in `funnels/ai.ts`).
pub(crate) fn extract_funnel_json(answer: &str) -> Result<Value, String> {
    let src = FENCE
        .captures(answer)
        .map(|c| c[1].to_owned())
        .unwrap_or_else(|| answer.to_owned());
    let (Some(start), Some(end)) = (src.find('{'), src.rfind('}')) else {
        return Err("no JSON object in the answer".to_owned());
    };
    if end <= start {
        return Err("no JSON object in the answer".to_owned());
    }
    serde_json::from_str(&src[start..=end]).map_err(|error| error.to_string())
}

/// `String(s ?? "")`.
fn js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| js_string(Some(item)))
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

fn slug(value: Option<&Value>, fallback: &str) -> String {
    let lower = js_string(value).to_lowercase();
    let replaced = NOT_SLUG.replace_all(&lower, "_");
    let trimmed = replaced.trim_matches('_');
    let cut: String = trimmed.chars().take(40).collect();
    if cut.is_empty() {
        fallback.to_owned()
    } else {
        cut
    }
}

fn text(value: Option<&Value>, max: usize) -> String {
    match value {
        Some(Value::String(s)) => s.trim().chars().take(max).collect(),
        _ => String::new(),
    }
}

fn opt_text(value: Option<&Value>, max: usize) -> Value {
    let t = text(value, max);
    if t.is_empty() { Value::Null } else { json!(t) }
}

fn hex(value: Option<&Value>, fallback: &Value) -> Value {
    match value {
        Some(Value::String(s)) if HEX.is_match(s) => json!(s),
        _ => fallback.clone(),
    }
}

pub(crate) struct Repaired {
    pub(crate) funnel: Value,
    pub(crate) fixes: Vec<String>,
    pub(crate) problems: Vec<FunnelProblem>,
}

struct Ids(BTreeSet<String>);

impl Ids {
    fn uid(&mut self, value: Option<&Value>, fallback: &str) -> String {
        let base = slug(value, fallback);
        let mut id = base.clone();
        let mut n = 2;
        while self.0.contains(&id) {
            let head: String = base.chars().take(36).collect();
            id = format!("{head}_{n}");
            n += 1;
        }
        self.0.insert(id.clone());
        id
    }
}

/// `repairFunnel`: the model's funnel made publishable, and what was fixed.
pub(crate) fn repair_funnel(raw: &Value) -> Result<Repaired, V2Error> {
    let mut fixes: Vec<String> = Vec::new();
    let empty = Map::new();
    let r = raw.as_object().unwrap_or(&empty);
    let t = r.get("theme").and_then(Value::as_object).unwrap_or(&empty);
    let defaults = crate::web::default_theme();
    let corner = match t.get("corner_radius").and_then(Value::as_f64) {
        Some(radius) => json!((radius.round() as i64).clamp(0, 24)),
        None => json!(0),
    };
    let theme = json!({
        "background": hex(t.get("background"), &defaults["background"]),
        "text": hex(t.get("text"), &defaults["text"]),
        "accent": hex(t.get("accent"), &defaults["accent"]),
        "button_text": hex(t.get("button_text"), &defaults["button_text"]),
        "corner_radius": corner,
    });
    let mut used = Ids(BTreeSet::new());
    let mut steps: Vec<Map<String, Value>> = Vec::new();
    let raw_steps: Vec<Value> = r
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (i, s) in raw_steps.iter().take(12).enumerate() {
        let Some(s) = s.as_object() else {
            continue;
        };
        let kind = match s.get("type").and_then(Value::as_str) {
            Some(kind @ ("question" | "info" | "email" | "paywall" | "success")) => kind,
            _ => {
                fixes.push(format!("dropped step {} (unknown type)", i + 1));
                continue;
            }
        };
        let mut title = text(s.get("title"), 120);
        if title.is_empty() {
            title = match kind {
                "question" => "A quick question",
                "info" => "Good to know",
                "email" => "Your email",
                "paywall" => "Unlock everything",
                _ => "You are in",
            }
            .to_owned();
        }
        let id = used.uid(s.get("id"), &format!("{kind}_{}", i + 1));
        let mut step = Map::new();
        step.insert("id".to_owned(), json!(id));
        step.insert("title".to_owned(), json!(title));
        step.insert("subtitle".to_owned(), opt_text(s.get("subtitle"), 600));
        step.insert("type".to_owned(), json!(kind));
        match kind {
            "question" => {
                let raw_options: Vec<Value> = s
                    .get("options")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut options: Vec<Map<String, Value>> = Vec::new();
                for (j, o) in raw_options.iter().take(8).enumerate() {
                    let id_source = o.get("id").filter(|v| !v.is_null()).or(o.get("label"));
                    let label = if o.is_string() {
                        text(Some(o), 80)
                    } else {
                        text(o.get("label"), 80)
                    };
                    if label.is_empty() {
                        continue;
                    }
                    let next = match o.get("next") {
                        Some(Value::String(next)) => json!(slug(Some(&json!(next)), "")),
                        _ => Value::Null,
                    };
                    let mut option = Map::new();
                    option.insert(
                        "id".to_owned(),
                        json!(slug(id_source, &format!("option_{}", j + 1))),
                    );
                    option.insert("label".to_owned(), json!(label));
                    option.insert("next".to_owned(), next);
                    options.push(option);
                }
                let mut seen = BTreeSet::new();
                for o in &mut options {
                    let base = o["id"].as_str().unwrap_or("").to_owned();
                    let mut id = base.clone();
                    let mut n = 2;
                    while seen.contains(&id) {
                        id = format!("{base}_{n}");
                        n += 1;
                    }
                    seen.insert(id.clone());
                    o.insert("id".to_owned(), json!(id));
                }
                if options.is_empty() {
                    fixes.push(format!("dropped question \"{title}\" (no options)"));
                    continue;
                }
                step.insert(
                    "options".to_owned(),
                    Value::Array(options.into_iter().map(Value::Object).collect()),
                );
                step.insert(
                    "multiple".to_owned(),
                    json!(s.get("multiple").is_some_and(|m| match m {
                        Value::Bool(b) => *b,
                        Value::Null => false,
                        Value::String(t) => !t.is_empty(),
                        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
                        _ => true,
                    })),
                );
                let attribute = match s.get("attribute") {
                    Some(Value::String(a)) => {
                        let a = slug(Some(&json!(a)), "");
                        if a.is_empty() { Value::Null } else { json!(a) }
                    }
                    _ => Value::Null,
                };
                step.insert("attribute".to_owned(), attribute);
            }
            "info" => {
                step.insert("body".to_owned(), opt_text(s.get("body"), 600));
                step.insert(
                    "button_label".to_owned(),
                    opt_text(s.get("button_label"), 40),
                );
            }
            "email" => {
                let placeholder = text(s.get("placeholder"), 80);
                step.insert(
                    "placeholder".to_owned(),
                    json!(if placeholder.is_empty() {
                        "you@example.com".to_owned()
                    } else {
                        placeholder
                    }),
                );
                step.insert(
                    "required".to_owned(),
                    json!(s.get("required") != Some(&Value::Bool(false))),
                );
            }
            "paywall" => {
                let features: Vec<String> = s
                    .get("features")
                    .and_then(Value::as_array)
                    .map(|f| {
                        f.iter()
                            .map(|f| text(Some(f), 120))
                            .filter(|f| !f.is_empty())
                            .take(8)
                            .collect()
                    })
                    .unwrap_or_default();
                let label = text(s.get("button_label"), 40);
                step.insert("features".to_owned(), json!(features));
                step.insert(
                    "allow_codes".to_owned(),
                    json!(s.get("allow_codes") != Some(&Value::Bool(false))),
                );
                step.insert(
                    "button_label".to_owned(),
                    json!(if label.is_empty() {
                        "Continue".to_owned()
                    } else {
                        label
                    }),
                );
                step.insert("offering".to_owned(), Value::Null);
            }
            _ => {
                step.insert("body".to_owned(), opt_text(s.get("body"), 600));
                step.insert("show_redemption".to_owned(), json!(true));
            }
        }
        steps.push(step);
    }
    // Exactly one paywall and one success step, in that order, the success step last.
    let kind_of = |s: &Map<String, Value>| s["type"].as_str().unwrap_or("").to_owned();
    let pays: Vec<Map<String, Value>> = steps
        .iter()
        .filter(|s| kind_of(s) == "paywall")
        .cloned()
        .collect();
    let succ: Vec<Map<String, Value>> = steps
        .iter()
        .filter(|s| kind_of(s) == "success")
        .cloned()
        .collect();
    let mut body: Vec<Map<String, Value>> = steps
        .iter()
        .filter(|s| kind_of(s) != "paywall" && kind_of(s) != "success")
        .cloned()
        .collect();
    if pays.len() != 1 {
        fixes.push(
            if pays.is_empty() {
                "added a paywall step"
            } else {
                "kept one paywall step"
            }
            .to_owned(),
        );
    }
    if succ.len() != 1 {
        fixes.push(
            if succ.is_empty() {
                "added a success step"
            } else {
                "kept one success step"
            }
            .to_owned(),
        );
    }
    let pay = match pays.into_iter().next() {
        Some(pay) => pay,
        None => {
            let id = used.uid(Some(&json!("paywall")), "paywall");
            json!({"id": id, "type": "paywall", "title": "Unlock everything", "subtitle": "Cancel anytime.", "features": [], "allow_codes": true, "button_label": "Continue", "offering": null})
                .as_object()
                .cloned()
                .unwrap_or_default()
        }
    };
    let done = match succ.into_iter().next() {
        Some(done) => done,
        None => {
            let id = used.uid(Some(&json!("success")), "success");
            json!({"id": id, "type": "success", "title": "You are in", "body": "Open the app to start. Your purchase is waiting there.", "show_redemption": true})
                .as_object()
                .cloned()
                .unwrap_or_default()
        }
    };
    body.truncate(28);
    let ids: BTreeSet<String> = body
        .iter()
        .chain([&pay, &done])
        .filter_map(|s| s["id"].as_str().map(str::to_owned))
        .collect();
    for s in &mut body {
        if kind_of(s) != "question" {
            continue;
        }
        let title = s["title"].as_str().unwrap_or("").to_owned();
        if let Some(Value::Array(options)) = s.get_mut("options") {
            for o in options {
                let next = o
                    .get("next")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if !next.is_empty() && !ids.contains(&next) {
                    o["next"] = Value::Null;
                    fixes.push(format!("removed a path to a missing step in \"{title}\""));
                }
            }
        }
    }
    let mut all: Vec<Value> = body.into_iter().map(Value::Object).collect();
    all.push(Value::Object(pay));
    all.push(Value::Object(done));
    let funnel = normalize_funnel(&json!({"theme": theme, "steps": all}))?;
    let problems = validate_funnel(&funnel, true);
    Ok(Repaired {
        funnel,
        fixes,
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_answer_becomes_a_publishable_funnel() {
        let raw = extract_funnel_json(
            "Here it is:\n```json\n{\"theme\":{\"accent\":\"#123456\"},\"steps\":[{\"type\":\"question\",\"title\":\"Goal?\",\"options\":[\"Sleep\",{\"label\":\"Focus\",\"next\":\"nowhere\"}]},{\"type\":\"bogus\"}]}\n```",
        )
        .unwrap();
        let out = repair_funnel(&raw).unwrap();
        assert!(out.problems.is_empty(), "{:?}", out.problems);
        let steps = out.funnel["steps"].as_array().unwrap();
        let kinds: Vec<&str> = steps.iter().map(|s| s["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["question", "paywall", "success"]);
        assert_eq!(out.funnel["theme"]["accent"], "#123456");
        assert!(
            out.fixes
                .contains(&"dropped step 2 (unknown type)".to_owned())
        );
        assert!(out.fixes.contains(&"added a paywall step".to_owned()));
        assert!(out.fixes.iter().any(|f| f.starts_with("removed a path")));
        assert!(extract_funnel_json("no json").is_err());
    }
}
