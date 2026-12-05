//! The AI paywall designer as one pipeline (`designer/run.ts`), used by `POST /paywalls/generate`.
//! Steps, each recorded in [`DesignerResult::steps`] (or [`DesignerError::steps`]):
//!   brief      the model reads the description into a [`PaywallBrief`] (strict JSON schema)
//!   packages   the brief is matched to the offering's packages (no model call)
//!   draft      the model designs the paywall as a [`PaywallDesign`]
//!   check      deterministic fixes, compile to components, `validate_paywall` and the checker
//!   fix        up to `max_fix_rounds` repair rounds with the checker's issues
//!   translate  extra languages, when asked (a failed translation keeps the paywall untranslated)
//! The result always passes `validate_paywall`; if it would not, the run fails instead.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::check::{CheckInput, DesignIssue, check_design, default_strings, vars_in};
use super::compile::{CompileOptions, Compiled, compile_design};
use super::normalize::{NormalizeInput, normalize_design, unique};
use super::prompt::{
    DesignerInput, OfferingFacts, PackageFacts, brief_messages, design_system_prompt,
    design_user_message, fix_user_message, lifetime_ids, take_chars, translate_messages,
};
use super::schema::*;
use crate::gallery::plan_label;
use crate::validate::{ValidateOptions, validate_paywall};

/// One structured call: the schema's name, the prompts, the schema and the output cap.
#[derive(Debug, Clone)]
pub struct JsonRequest {
    pub name: String,
    pub system: String,
    pub user: String,
    pub schema: Value,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

#[derive(Debug, Clone)]
pub struct JsonAnswer {
    pub value: Value,
    pub usage: Option<Usage>,
}

pub type JsonFuture<'a> = Pin<Box<dyn Future<Output = Result<JsonAnswer, String>> + Send + 'a>>;

/// A model that answers in a JSON schema (the server's providers; a scripted fake in tests).
pub trait JsonModel: Sync {
    fn json(&self, request: JsonRequest) -> JsonFuture<'_>;
}

pub const STEP_IDS: [&str; 6] = ["brief", "packages", "draft", "check", "fix", "translate"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepEvent {
    pub id: &'static str,
    /// `running`, `done`, `skipped` or `error`.
    pub status: &'static str,
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DesignerResult {
    pub name: String,
    pub doc: Value,
    pub design: PaywallDesign,
    pub brief: PaywallBrief,
    pub fixes: Vec<String>,
    pub warnings: Vec<DesignIssue>,
    pub notes: Vec<String>,
    pub preview_trials: BTreeMap<String, String>,
    pub rounds: u32,
    pub first_draft_errors: Vec<DesignIssue>,
    pub calls: u32,
    pub usage: Usage,
    pub steps: Vec<StepEvent>,
}

#[derive(Debug, Clone)]
pub struct DesignerError {
    pub message: String,
    pub step: &'static str,
    pub retryable: bool,
    pub steps: Vec<StepEvent>,
}

impl std::fmt::Display for DesignerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub struct RunOptions<'a> {
    pub icon_base_url: &'a str,
    pub now_ms: i64,
    pub max_fix_rounds: u32,
}

static LOCALE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z]{2,3}(_[A-Za-z]{2,4})?(_[A-Z]{2})?$").expect("locale"));
static HEX6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^#[0-9a-f]{6}$").expect("hex"));
static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}").expect("letter"));
static BRACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{[^}]*\}\}").expect("braces"));

// ---- Lenient readers (`s`, `n`, `a`, `oneOf` in the TypeScript) ------------------------------

fn s(x: Option<&Value>, d: &str) -> String {
    x.and_then(Value::as_str).unwrap_or(d).to_owned()
}

fn st(x: Option<&Value>) -> String {
    s(x, "").trim().to_owned()
}

fn n(x: Option<&Value>, d: f64) -> f64 {
    x.and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(d)
}

fn a<T>(x: Option<&Value>, f: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    x.and_then(Value::as_array)
        .map(|items| items.iter().filter_map(f).collect())
        .unwrap_or_default()
}

fn one_of(x: Option<&Value>, all: &[&str], d: &str) -> String {
    match x.and_then(Value::as_str) {
        Some(v) if all.contains(&v) => v.to_owned(),
        _ => d.to_owned(),
    }
}

fn obj_of(x: Option<&Value>) -> Option<&Map<String, Value>> {
    x.and_then(Value::as_object)
}

fn round(v: f64) -> i64 {
    super::color::js_round(v) as i64
}

fn trimmed_str(x: &Value, max: usize) -> Option<String> {
    x.as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| take_chars(v, max))
}

/// The longest subscription first, then shorter ones, then lifetime.
fn default_order(packages: &[String], lifetime: &BTreeSet<String>) -> Vec<String> {
    let rank = |id: &str| {
        let lower = id.to_lowercase();
        if lifetime.contains(id) {
            100
        } else if lower.contains("annual") || lower.contains("year") {
            0
        } else if lower.contains("six") {
            1
        } else if lower.contains("three") {
            2
        } else if lower.contains("two") {
            3
        } else if lower.contains("month") {
            4
        } else if lower.contains("week") {
            5
        } else {
            50
        }
    };
    let mut sorted = packages.to_vec();
    sorted.sort_by_key(|id| rank(id));
    sorted
}

pub fn coerce_brief(raw: &Value, i: &DesignerInput, packages: &[String]) -> PaywallBrief {
    let empty = Map::new();
    let r = raw.as_object().unwrap_or(&empty);
    let pk = |x: &Value| {
        x.as_str()
            .filter(|x| packages.iter().any(|p| p == x))
            .map(str::to_owned)
    };
    let plans = obj_of(r.get("plans")).unwrap_or(&empty);
    let lifetime = lifetime_ids(&i.offering);
    let mut order = unique(a(plans.get("order"), pk));
    if order.is_empty() {
        // Subscriptions first; lifetime only when there is nothing else.
        let subs: Vec<String> = default_order(packages, &lifetime)
            .into_iter()
            .filter(|p| !lifetime.contains(p))
            .collect();
        let pool = if subs.is_empty() {
            default_order(packages, &lifetime)
        } else {
            subs
        };
        order = pool
            .into_iter()
            .take(if i.offering.offering.is_some() { 3 } else { 2 })
            .collect();
    }
    let selected = plans
        .get("selected")
        .and_then(pk)
        .filter(|p| order.contains(p))
        .or_else(|| order.first().cloned())
        .unwrap_or_default();
    let look = obj_of(r.get("look")).unwrap_or(&empty);
    let locale = match i.locale.as_deref().filter(|l| !l.is_empty()) {
        Some(locale) => locale.to_owned(),
        None => r
            .get("locale")
            .and_then(Value::as_str)
            .filter(|l| LOCALE.is_match(l))
            .unwrap_or("en_US")
            .to_owned(),
    };
    let mut extra: Vec<String> = a(r.get("extra_locales"), |x| {
        x.as_str().filter(|l| LOCALE.is_match(l)).map(str::to_owned)
    });
    extra.extend(i.locales.iter().cloned());
    let extra: Vec<String> = unique(extra)
        .into_iter()
        .filter(|l| *l != locale)
        .take(6)
        .collect();
    let disc = obj_of(r.get("discount")).unwrap_or(&empty);
    let ben = obj_of(r.get("benefits")).unwrap_or(&empty);
    let sections = unique(a(r.get("sections"), |x| {
        x.as_str()
            .filter(|s| {
                [
                    "trial_timeline",
                    "social_proof",
                    "countdown",
                    "comparison",
                    "pages",
                ]
                .contains(s)
            })
            .map(str::to_owned)
    }));
    let app_name = i
        .app_name
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| take_chars(s(r.get("app_name"), "").trim(), 80));
    PaywallBrief {
        app_name,
        locale,
        extra_locales: extra,
        tone: take_chars(&s(r.get("tone"), ""), 80),
        plans: BriefPlans {
            trial_packages: unique(a(plans.get("trial_packages"), pk))
                .into_iter()
                .filter(|p| order.contains(p) && !lifetime.contains(p))
                .collect(),
            trial_days: round(n(plans.get("trial_days"), 0.0)).clamp(0, 365),
            missing: a(plans.get("missing"), |x| trimmed_str(x, 60))
                .into_iter()
                .take(5)
                .collect(),
            order,
            selected,
        },
        discount: BriefDiscount {
            percent: round(n(disc.get("percent"), 0.0)).clamp(0, 95),
            package_id: disc.get("package_id").and_then(pk).unwrap_or_default(),
            limited_time: disc.get("limited_time") == Some(&Value::Bool(true)),
        },
        benefits: BriefBenefits {
            count: round(n(ben.get("count"), 0.0)).clamp(0, 8),
            named: a(ben.get("named"), |x| trimmed_str(x, 80))
                .into_iter()
                .take(8)
                .collect(),
        },
        look: BriefLook {
            appearance: one_of(
                look.get("appearance"),
                &["light", "dark", "unspecified"],
                "unspecified",
            ),
            gradient: look.get("gradient") == Some(&Value::Bool(true)),
            colors: a(look.get("colors"), |x| {
                x.as_str().filter(|c| HEX6.is_match(c)).map(str::to_owned)
            })
            .into_iter()
            .take(4)
            .collect(),
            description: take_chars(&s(look.get("description"), ""), 120),
        },
        sections,
        facts: a(r.get("facts"), |x| trimmed_str(x, 120))
            .into_iter()
            .take(5)
            .collect(),
    }
}

/// A design with every field present and of the right type.
pub fn coerce_design(raw: &Value, brief: &PaywallBrief, packages: &[String]) -> PaywallDesign {
    let empty = Map::new();
    let r = raw.as_object().unwrap_or(&empty);
    let t = obj_of(r.get("theme")).unwrap_or(&empty);
    let bg = obj_of(t.get("background")).unwrap_or(&empty);
    let icon = |x: Option<&Value>| s(x, "check");
    let plans = obj_of(r.get("plans")).unwrap_or(&empty);
    let footer = obj_of(r.get("footer")).unwrap_or(&empty);
    let or = |v: String, d: &str| if v.is_empty() { d.to_owned() } else { v };
    PaywallDesign {
        name: or(st(r.get("name")), "AI paywall"),
        locale: or(st(r.get("locale")), &brief.locale),
        theme: DesignTheme {
            appearance: one_of(t.get("appearance"), &["light", "dark"], "light"),
            background: DesignBackground {
                style: one_of(
                    bg.get("style"),
                    &["solid", "linear_gradient", "radial_gradient"],
                    "solid",
                ),
                colors: a(bg.get("colors"), |x| x.as_str().map(str::to_owned))
                    .into_iter()
                    .take(3)
                    .collect(),
                angle: n(bg.get("angle"), 180.0),
            },
            accent: s(t.get("accent"), "#111111"),
            on_accent: s(t.get("on_accent"), "#ffffff"),
            text: s(t.get("text"), "#111111"),
            secondary_text: s(t.get("secondary_text"), "#555555"),
            card: s(t.get("card"), "#f4f4f5"),
            card_border: s(t.get("card_border"), "#e4e4e7"),
            corners: one_of(t.get("corners"), &["square", "soft", "round"], "soft"),
            dark_mode: one_of(t.get("dark_mode"), &["same", "adapt"], "adapt"),
        },
        close_button: one_of(
            r.get("close_button"),
            &["leading", "trailing", "none"],
            "leading",
        ),
        order: a(r.get("order"), |x| x.as_str().map(str::to_owned)),
        hero: obj_of(r.get("hero")).map(|h| DesignHero {
            art: one_of(
                h.get("art"),
                &["icon_glow", "icon_tile", "icon_plain", "none"],
                "none",
            ),
            icon: icon(h.get("icon")),
            decoration: one_of(h.get("decoration"), &["stars", "sparkles", "none"], "none"),
            eyebrow: st(h.get("eyebrow")),
            title: st(h.get("title")),
            subtitle: st(h.get("subtitle")),
            align: one_of(h.get("align"), &["center", "leading"], "center"),
        }),
        benefits: obj_of(r.get("benefits")).map(|b| DesignBenefits {
            style: one_of(b.get("style"), &["list", "cards", "grid"], "list"),
            title: st(b.get("title")),
            items: a(b.get("items"), |x| {
                x.as_object().map(|x| DesignBenefit {
                    icon: icon(x.get("icon")),
                    title: st(x.get("title")),
                    description: st(x.get("description")),
                })
            })
            .into_iter()
            .filter(|x| !x.title.is_empty())
            .take(8)
            .collect(),
        }),
        trial_timeline: obj_of(r.get("trial_timeline")).map(|x| DesignTimeline {
            title: st(x.get("title")),
            items: a(x.get("items"), |y| {
                y.as_object().map(|y| DesignMoment {
                    moment: one_of(
                        y.get("moment"),
                        &["today", "reminder", "trial_end", "custom"],
                        "custom",
                    ),
                    icon: icon(y.get("icon")),
                    title: st(y.get("title")),
                    description: st(y.get("description")),
                })
            })
            .into_iter()
            .take(5)
            .collect(),
        }),
        social_proof: obj_of(r.get("social_proof")).map(|x| DesignSocialProof {
            rating: n(x.get("rating"), 0.0).clamp(0.0, 5.0),
            rating_label: st(x.get("rating_label")),
            quote: st(x.get("quote")),
            author: st(x.get("author")),
        }),
        countdown: obj_of(r.get("countdown")).map(|x| DesignCountdown {
            label: st(x.get("label")),
            hours: round(n(x.get("hours"), 48.0)).max(1),
            ended_text: st(x.get("ended_text")),
        }),
        comparison: obj_of(r.get("comparison")).map(|x| DesignComparison {
            free_label: or(st(x.get("free_label")), "Free"),
            pro_label: or(st(x.get("pro_label")), "Pro"),
            rows: a(x.get("rows"), |y| {
                y.as_object().map(|y| ComparisonRow {
                    feature: st(y.get("feature")),
                    free: y.get("free") == Some(&Value::Bool(true)),
                    pro: y.get("pro") != Some(&Value::Bool(false)),
                })
            })
            .into_iter()
            .take(8)
            .collect(),
        }),
        pages: obj_of(r.get("pages")).map(|x| DesignPages {
            pages: a(x.get("pages"), |y| {
                y.as_object().map(|y| DesignPage {
                    icon: icon(y.get("icon")),
                    title: st(y.get("title")),
                    body: st(y.get("body")),
                })
            })
            .into_iter()
            .take(4)
            .collect(),
        }),
        note: obj_of(r.get("note")).map(|x| DesignNote {
            text: st(x.get("text")),
        }),
        plans: DesignPlans {
            layout: one_of(plans.get("layout"), &["list", "cards"], "list"),
            title: st(plans.get("title")),
            items: a(plans.get("items"), |x| {
                let x = x.as_object()?;
                let id = x.get("package_id").and_then(Value::as_str)?;
                if !packages.iter().any(|p| p == id) {
                    return None;
                }
                Some(DesignPlanItem {
                    package_id: id.to_owned(),
                    title: or(st(x.get("title")), &plan_label(id)),
                    subtitle: st(x.get("subtitle")),
                    trial_subtitle: st(x.get("trial_subtitle")),
                    badge: st(x.get("badge")),
                    trial: x.get("trial") == Some(&Value::Bool(true)),
                })
            }),
            selected: s(plans.get("selected"), ""),
        },
        footer: DesignFooter {
            cta: or(st(footer.get("cta")), "Continue"),
            cta_trial: st(footer.get("cta_trial")),
            reassurance: st(footer.get("reassurance")),
            disclosure: st(footer.get("disclosure")),
            disclosure_trial: st(footer.get("disclosure_trial")),
            restore: or(st(footer.get("restore")), "Restore purchases"),
        },
        notes: a(r.get("notes"), |x| trimmed_str(x, 200))
            .into_iter()
            .take(3)
            .collect(),
    }
}

struct Attempt {
    design: PaywallDesign,
    compiled: Compiled,
    issues: Vec<DesignIssue>,
    fixes: Vec<String>,
}

fn errors(x: &Attempt) -> Vec<DesignIssue> {
    x.issues.iter().filter(|i| i.is_error()).cloned().collect()
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

struct Run<'a> {
    model: &'a dyn JsonModel,
    steps: Vec<StepEvent>,
    calls: u32,
    usage: Usage,
}

impl Run<'_> {
    fn step(&mut self, id: &'static str, status: &'static str, detail: Option<String>) {
        self.steps.push(StepEvent { id, status, detail });
    }

    fn fail(&self, message: String, step: &'static str, retryable: bool) -> DesignerError {
        DesignerError {
            message,
            step,
            retryable,
            steps: self.steps.clone(),
        }
    }

    async fn ask(
        &mut self,
        name: &str,
        system: String,
        user: String,
        schema: Value,
        max_tokens: u32,
        at: &'static str,
    ) -> Result<Value, DesignerError> {
        self.calls += 1;
        let answer = self
            .model
            .json(JsonRequest {
                name: name.to_owned(),
                system,
                user,
                schema,
                max_tokens,
            })
            .await
            .map_err(|message| self.fail(message, at, true))?;
        if let Some(usage) = answer.usage {
            self.usage.input += usage.input;
            self.usage.output += usage.output;
        }
        Ok(answer.value)
    }
}

pub async fn run_designer(
    input: &DesignerInput,
    model: &dyn JsonModel,
    o: &RunOptions<'_>,
) -> Result<DesignerResult, DesignerError> {
    let max_rounds = o.max_fix_rounds;
    let mut run = Run {
        model,
        steps: Vec::new(),
        calls: 0,
        usage: Usage::default(),
    };
    let packages: Vec<String> = if input.offering.packages.is_empty() {
        STANDARD_PACKAGES.iter().map(|p| (*p).to_owned()).collect()
    } else {
        input
            .offering
            .packages
            .iter()
            .map(|p| p.id.clone())
            .collect()
    };
    let offering = if input.offering.packages.is_empty() {
        OfferingFacts {
            offering: None,
            packages: STANDARD_PACKAGES
                .iter()
                .map(|id| PackageFacts {
                    id: (*id).to_owned(),
                    label: plan_label(id),
                    product: None,
                })
                .collect(),
        }
    } else {
        input.offering.clone()
    };
    let inp = DesignerInput {
        offering: offering.clone(),
        ..input.clone()
    };

    // 1. The brief.
    run.step("brief", "running", None);
    let brief = if input.refine.is_some() {
        coerce_brief(&json!({}), &inp, &packages)
    } else {
        let bm = brief_messages(&inp);
        let raw = run
            .ask(
                "paywall_brief",
                bm.system,
                bm.user,
                brief_schema(&SchemaOptions {
                    packages: &packages,
                }),
                1500,
                "brief",
            )
            .await?;
        coerce_brief(&raw, &inp, &packages)
    };
    let detail: String = [&brief.app_name, &brief.tone, &brief.look.description]
        .iter()
        .filter(|x| !x.is_empty())
        .map(|x| x.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    let detail = take_chars(&detail, 140);
    run.step("brief", "done", (!detail.is_empty()).then_some(detail));

    // 2. Packages.
    run.step("packages", "running", None);
    let label = |id: &str| {
        offering
            .packages
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| plan_label(id), |p| p.label.clone())
    };
    let pkg_detail: Vec<String> = brief
        .plans
        .order
        .iter()
        .map(|p| {
            let selected = *p == brief.plans.selected;
            let trial = brief.plans.trial_packages.contains(p);
            let mut s = label(p);
            if selected {
                s.push_str(" (selected");
            }
            if trial {
                s.push_str(if selected { ", " } else { " (" });
                if brief.plans.trial_days != 0 {
                    s.push_str(&format!("{}-day ", brief.plans.trial_days));
                }
                s.push_str("free trial)");
            } else if selected {
                s.push(')');
            }
            s
        })
        .collect();
    let mut notes: Vec<String> = Vec::new();
    if input.offering.packages.is_empty() {
        notes.push(match &input.offering.offering {
            Some(offering) => format!("The offering \"{}\" has no packages yet, so the paywall uses standard packages with sample prices. Add packages to the offering to bind real products.", offering.display_name),
            None => "This project has no offering with packages yet, so the preview uses sample prices. Create an offering and pick it here to see real prices.".to_owned(),
        });
    }
    if !brief.plans.missing.is_empty() {
        notes.push(format!("The brief asks for {}, but the offering has no such package. Add it in the product catalog, then try again.", brief.plans.missing.join(", ")));
    }
    run.step("packages", "done", Some(pkg_detail.join(" · ")));

    // 3. The draft.
    let system = design_system_prompt();
    let base = design_user_message(&inp, &brief);
    let lifetime = lifetime_ids(&offering);
    let trial_days = if brief.plans.trial_days != 0 {
        brief.plans.trial_days
    } else {
        7
    };
    let evaluate = |raw: &Value| -> Attempt {
        let coerced = coerce_design(raw, &brief, &packages);
        let (design, norm_fixes) = normalize_design(
            &coerced,
            &NormalizeInput {
                brief: Some(&brief),
                packages: &packages,
                brand_colors: &input.brand_colors,
                locale: input.locale.as_deref(),
                lifetime: &lifetime,
            },
        );
        let compiled = compile_design(
            &design,
            &CompileOptions {
                icon_base_url: o.icon_base_url,
                now_ms: o.now_ms,
                trial_days,
                lifetime: &lifetime,
            },
        );
        let issues = check_design(&CheckInput {
            design: &design,
            doc: &compiled.doc,
            brief: Some(&brief),
            offering: &offering,
            app_name: input.app_name.as_deref(),
            brand_colors: &input.brand_colors,
        });
        let mut fixes = norm_fixes;
        fixes.extend(compiled.fixes.iter().cloned());
        Attempt {
            design,
            compiled,
            issues,
            fixes,
        }
    };
    let design_schema_value = design_schema(&SchemaOptions {
        packages: &packages,
    });
    run.step("draft", "running", None);
    let raw = run
        .ask(
            "paywall_design",
            system.clone(),
            base.clone(),
            design_schema_value.clone(),
            6000,
            "draft",
        )
        .await?;
    let mut best = evaluate(&raw);
    let title = best
        .design
        .hero
        .as_ref()
        .map(|h| h.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| best.design.name.clone());
    run.step("draft", "done", Some(title));

    // 4. Check.
    run.step("check", "running", None);
    let first_draft_errors = errors(&best);
    let mut all_fixes: Vec<String> = unique(best.fixes.clone());
    let detail = if !first_draft_errors.is_empty() {
        format!("{} to fix", plural(first_draft_errors.len(), "problem"))
    } else if !best.issues.is_empty() {
        format!("Passed, {}", plural(best.issues.len(), "suggestion"))
    } else {
        "Passed".to_owned()
    };
    run.step("check", "done", Some(detail));

    // 5. Repair rounds: errors always; warnings once when there is nothing worse.
    let mut rounds = 0u32;
    let add = |list: &mut Vec<String>, fix: String| {
        if !list.contains(&fix) {
            list.push(fix);
        }
    };
    if !errors(&best).is_empty() || !best.issues.is_empty() {
        let detail: String = best
            .issues
            .iter()
            .take(3)
            .map(|i| i.message.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        run.step("fix", "running", Some(take_chars(&detail, 200)));
        while rounds < max_rounds
            && (!errors(&best).is_empty() || (rounds == 0 && !best.issues.is_empty()))
        {
            rounds += 1;
            let raw = run
                .ask(
                    "paywall_design",
                    system.clone(),
                    fix_user_message(&base, &best.design, &best.issues),
                    design_schema_value.clone(),
                    6000,
                    "fix",
                )
                .await?;
            let next = evaluate(&raw);
            let score = |x: &Attempt| errors(x).len() * 10 + x.issues.len();
            // Only an accepted round counts: what a rejected attempt changed is not in the result.
            if score(&next) <= score(&best) {
                for i in &best.issues {
                    if !next.issues.iter().any(|j| j.message == i.message) {
                        add(&mut all_fixes, fixed_label(i).to_owned());
                    }
                }
                for f in &next.fixes {
                    add(&mut all_fixes, f.clone());
                }
                best = next;
            }
        }
        let left = errors(&best).len();
        let detail = if left > 0 {
            format!(
                "{} left after {}",
                plural(left, "problem"),
                plural(rounds as usize, "round")
            )
        } else {
            format!("Fixed in {}", plural(rounds as usize, "round"))
        };
        run.step("fix", "done", Some(detail));
    } else {
        run.step("fix", "skipped", Some("Nothing to fix".to_owned()));
    }

    // 6. Translations.
    let mut doc = best.compiled.doc.clone();
    let default_locale = doc
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("en_US")
        .to_owned();
    if !brief.extra_locales.is_empty() {
        run.step("translate", "running", Some(brief.extra_locales.join(", ")));
        let source: BTreeMap<String, String> = default_strings(&doc)
            .into_iter()
            .filter(|(_, v)| translatable(v))
            .collect();
        let tm = translate_messages(&source, &default_locale, &brief.extra_locales);
        match run
            .ask(
                "paywall_translations",
                tm.system,
                tm.user,
                translation_schema(),
                8000,
                "translate",
            )
            .await
        {
            Ok(raw) => {
                let done = merge_translations(&mut doc, &raw, &brief.extra_locales);
                let detail: Vec<String> = done
                    .iter()
                    .map(|d| format!("{} ({}/{})", d.locale, d.translated, d.total))
                    .collect();
                run.step("translate", "done", Some(detail.join(", ")));
            }
            Err(error) => {
                // The paywall is finished; a failed translation leaves it in its own language.
                if !error.retryable {
                    return Err(error);
                }
                notes.push(format!("Translating into {} failed, so the paywall is only in {default_locale}. Add the languages in the Localizations tab.", brief.extra_locales.join(", ")));
                run.step("translate", "error", Some(take_chars(&error.message, 200)));
            }
        }
    } else {
        run.step("translate", "skipped", None);
    }

    let v = validate_paywall(
        &doc,
        &ValidateOptions {
            packages: Some(packages.clone()),
        },
    );
    if !v.valid {
        let first = &v.errors[0];
        return Err(run.fail(
            format!(
                "The generated paywall is not valid ({}: {}). Try again.",
                first.path, first.message
            ),
            "check",
            true,
        ));
    }
    let mut warnings = errors(&best);
    warnings.extend(best.issues.iter().filter(|i| !i.is_error()).cloned());
    notes.extend(best.design.notes.iter().cloned());
    notes.truncate(5);
    Ok(DesignerResult {
        name: best.compiled.name.clone(),
        doc,
        design: best.design.clone(),
        brief,
        fixes: all_fixes.into_iter().filter(|f| !f.is_empty()).collect(),
        warnings,
        notes,
        preview_trials: best.compiled.preview_trials.clone(),
        rounds,
        first_draft_errors,
        calls: run.calls,
        usage: run.usage,
        steps: run.steps,
    })
}

/// A past-tense line for an issue a repair round fixed.
fn fixed_label(i: &DesignIssue) -> &'static str {
    match i.code {
        "plans_order" => "Put the plans in the brief's order.",
        "plans_selected" => "Selected the plan the brief highlights.",
        "plans_trial" => "Marked the free trial on the right plans.",
        "variable_trial" => "Moved trial wording out of texts that show without a trial.",
        "offer_price_charge" => {
            "Fixed a price that said the trial price where the regular price is charged."
        }
        "price_literal" => "Replaced typed prices with price variables.",
        "disclosure_price" => "Added the billed price to the renewal line.",
        "disclosure_trial" => "Added the trial length and price to the trial renewal line.",
        "timeline_missing" => "Added the free trial timeline.",
        "timeline_charge" => "Said what is charged when the trial ends.",
        "app_name" => "Used the app name in the copy.",
        "benefit_count" => "Matched the number of benefits to the brief.",
        "benefit_named" => "Included the benefits the brief names.",
        "discount" => "Showed the brief's discount.",
        "look" => "Matched the look the brief asks for.",
        "locale" => "Wrote the paywall in the brief's language.",
        "icon_meaning" => "Chose icons that match their text.",
        "copy_long" => "Shortened copy that was too long for a phone.",
        "invented_proof" => "Removed numbers the brief did not give.",
        "discount_empty" => "Moved the savings badge to the plan that saves.",
        "section_missing" => "Added the sections the brief asks for.",
        "contrast" => "Fixed text contrast.",
        "cta_trial" => "Added the free trial button label.",
        "lifetime_period" => "Fixed the lifetime plan's wording.",
        "trial_days" => "Matched the trial days to the brief.",
        "variable_unknown" => "Replaced variables the SDK does not know.",
        _ => "Fixed a problem the check found.",
    }
}

/// Text worth translating: letters outside `{{ variables }}`, and not a URL.
fn translatable(v: &str) -> bool {
    !v.starts_with("http:")
        && !v.starts_with("https:")
        && LETTER.is_match(&BRACES.replace_all(v, ""))
}

/// zh_Hans and zh_Hans_CN match; zh_Hans and zh_Hant do not; es_ES and es_MX do.
fn same_language(a: &str, b: &str) -> bool {
    let parts = |l: &str| -> Vec<String> { l.split(['_', '-']).map(str::to_owned).collect() };
    let (pa, pb) = (parts(a), parts(b));
    if pa[0].to_lowercase() != pb[0].to_lowercase() {
        return false;
    }
    let script = |rest: &[String]| -> String {
        rest.iter()
            .find(|x| {
                let c: Vec<char> = x.chars().collect();
                c.len() == 4
                    && c[0].is_ascii_uppercase()
                    && c[1..].iter().all(char::is_ascii_lowercase)
            })
            .cloned()
            .unwrap_or_default()
    };
    script(&pa[1..]) == script(&pb[1..])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedLocale {
    pub locale: String,
    pub translated: usize,
    pub total: usize,
}

/// Adds the translated strings that kept their variables; others fall back to the default locale.
pub fn merge_translations(doc: &mut Value, raw: &Value, wanted: &[String]) -> Vec<MergedLocale> {
    let source = default_strings(doc);
    let keys: Vec<String> = source
        .iter()
        .filter(|(_, v)| translatable(v))
        .map(|(k, _)| k.clone())
        .collect();
    let same_vars = |x: &str, y: &str| {
        let mut a = vars_in(x);
        let mut b = vars_in(y);
        a.sort();
        b.sort();
        a == b
    };
    let locales: Vec<&Value> = raw
        .get("locales")
        .and_then(Value::as_array)
        .map(|l| l.iter().collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for locale in wanted {
        let locale_of = |l: &Value| l.get("locale").and_then(Value::as_str).map(str::to_owned);
        let entry = locales
            .iter()
            .find(|l| locale_of(l).as_deref() == Some(locale.as_str()))
            .or_else(|| {
                locales
                    .iter()
                    .find(|l| locale_of(l).is_some_and(|x| same_language(&x, locale)))
            });
        let mut table = Map::new();
        if let Some(strings) = entry
            .and_then(|e| e.get("strings"))
            .and_then(Value::as_array)
        {
            for st in strings {
                let (Some(key), Some(text)) = (
                    st.get("key").and_then(Value::as_str),
                    st.get("text").and_then(Value::as_str),
                ) else {
                    continue;
                };
                if !keys.iter().any(|k| k == key) || text.trim().is_empty() {
                    continue;
                }
                if !same_vars(&source[key], text) {
                    continue;
                }
                table.insert(key.to_owned(), json!(text.trim()));
            }
        }
        // Strings with no words outside their variables, and URLs, are copied as they are.
        for (k, v) in &source {
            if !keys.contains(k) {
                table.insert(k.clone(), json!(v));
            }
        }
        let translated = table.keys().filter(|k| keys.contains(k)).count();
        if let Some(localizations) = doc
            .get_mut("components_localizations")
            .and_then(Value::as_object_mut)
        {
            localizations.insert(locale.clone(), Value::Object(table));
        }
        out.push(MergedLocale {
            locale: locale.clone(),
            translated,
            total: keys.len(),
        });
    }
    out
}
