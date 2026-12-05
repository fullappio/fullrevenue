//! The AI paywall designer's checker (`designer/check.ts`): what a reviewer would catch before
//! shipping a paywall. Errors go back to the model for a repair round; warnings are fixed when a
//! round runs anyway and are shown to the developer otherwise.
//!
//! One deviation: `words()` in the TypeScript strips accents with `normalize("NFKD")`; this port
//! lowercases and splits on letters and digits without decomposing, so "café" and "cafe" are two
//! words here. It only affects the "benefit named in the brief" match on accented words.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use super::color::{parse_hex, worst_contrast};
use super::prompt::{OfferingFacts, lifetime_ids, package_prices};
use super::schema::{PaywallBrief, PaywallDesign};
use crate::validate::{ValidateOptions, validate_paywall};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesignIssue {
    pub severity: &'static str,
    pub code: &'static str,
    pub message: String,
}

impl DesignIssue {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }
}

pub struct CheckInput<'a> {
    pub design: &'a PaywallDesign,
    pub doc: &'a Value,
    pub brief: Option<&'a PaywallBrief>,
    pub offering: &'a OfferingFacts,
    pub app_name: Option<&'a str>,
    pub brand_colors: &'a [String],
}

/// Every variable the SDKs replace (purchases-ios VariableHandlerV2).
pub const SDK_VARIABLES: [&str; 48] = [
    "product.currency_code",
    "product.currency_symbol",
    "product.periodly",
    "product.price",
    "product.price_per_period",
    "product.price_per_period_abbreviated",
    "product.price_per_day",
    "product.price_per_week",
    "product.price_per_month",
    "product.price_per_year",
    "product.period",
    "product.period_abbreviated",
    "product.period_in_days",
    "product.period_in_weeks",
    "product.period_in_months",
    "product.period_in_years",
    "product.period_with_unit",
    "product.offer_price",
    "product.offer_price_per_day",
    "product.offer_price_per_week",
    "product.offer_price_per_month",
    "product.offer_price_per_year",
    "product.offer_price_with_zero",
    "product.offer_price_with_zero_per_day",
    "product.offer_price_with_zero_per_week",
    "product.offer_price_with_zero_per_month",
    "product.offer_price_with_zero_per_year",
    "product.offer_period",
    "product.offer_period_abbreviated",
    "product.offer_period_in_days",
    "product.offer_period_in_weeks",
    "product.offer_period_in_months",
    "product.offer_period_in_years",
    "product.offer_period_with_unit",
    "product.offer_end_date",
    "product.secondary_offer_price",
    "product.secondary_offer_period",
    "product.secondary_offer_period_abbreviated",
    "product.relative_discount",
    "product.store_product_name",
    "count_days_with_zero",
    "count_days_without_zero",
    "count_hours_with_zero",
    "count_hours_without_zero",
    "count_minutes_with_zero",
    "count_minutes_without_zero",
    "count_seconds_with_zero",
    "count_seconds_without_zero",
];
const BILLED: [&str; 3] = [
    "product.price",
    "product.price_per_period",
    "product.price_per_period_abbreviated",
];

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("designer regex")
}

static VARS: LazyLock<Regex> = LazyLock::new(|| re(r"\{\{\s*([\w.]+)\s*(?:\|\s*\w+\s*)?\}\}"));
static BRACES: LazyLock<Regex> = LazyLock::new(|| re(r"\{\{[^}]*\}\}"));
static MONEY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:[$€£¥₹₩]\s?\d)|(?:\d+(?:[.,]\d{1,2})?\s?(?:USD|EUR|GBP|\$|€|£|zł|kr)\b)|(?:\d+[.,]\d{2}\b)",
    )
});
static NUMBERS_AS_PROOF: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b\d+(?:[.,]\d+)?\s*(?:k|K|M|million|millions|thousand|\+)?\s*(?:users|people|members|downloads|ratings|reviews|customers|subscribers|stars|★)",
    )
});
static OFFER_PRICE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\{\{\s*product\.offer_price(_with_zero)?\s*\}\}"));
static OFFER_PRICE_START: LazyLock<Regex> = LazyLock::new(|| re(r"\{\{\s*product\.offer_price"));
static CHARGE_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(start|begin|charg|bill|renew|then|after|cobr|factur|luego|después|danach|ensuite|puis)",
    )
});
static INDEX: LazyLock<Regex> = LazyLock::new(|| re(r"\[(\d+)\]"));
static RELATIVE_DISCOUNT: LazyLock<Regex> =
    LazyLock::new(|| re(r"\{\{\s*product\.relative_discount"));
static LIFETIME_PERIOD: LazyLock<Regex> =
    LazyLock::new(|| re(r"\{\{\s*product\.(period|periodly|price_per_period|price_per_month)"));
static TRIAL_DAY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(?:day|día|tag|jour|giorno|dia|dag)\s+(\d{1,3})\b"));
static TRANSLUCENT: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^#[0-9a-f]{6}([0-9a-e][0-9a-f]|f[0-9a-e])$"));
static UNLOCK_WORDS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)unlock|access|all "));

/// The variable names in a text.
pub fn vars_in(s: &str) -> Vec<String> {
    VARS.captures_iter(s).map(|c| c[1].to_owned()).collect()
}

fn is_offer(v: &str) -> bool {
    v.starts_with("product.offer_") || v.starts_with("product.secondary_offer")
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A string of a design with where it appears (`trial`: shown only while the selected plan has a
/// free trial).
#[derive(Debug, Clone)]
pub struct Copy {
    pub at: String,
    pub text: String,
    pub trial: bool,
    pub kind: &'static str,
}

pub fn design_copy(d: &PaywallDesign) -> Vec<Copy> {
    let mut out = Vec::new();
    let mut add = |at: String, text: &str, kind: &'static str, trial: bool| {
        if !text.trim().is_empty() {
            out.push(Copy {
                at,
                text: text.trim().to_owned(),
                trial,
                kind,
            });
        }
    };
    if let Some(h) = &d.hero {
        add("hero.eyebrow".into(), &h.eyebrow, "small", false);
        add("hero.title".into(), &h.title, "title", false);
        add("hero.subtitle".into(), &h.subtitle, "subtitle", false);
    }
    if let Some(b) = &d.benefits {
        for (i, x) in b.items.iter().enumerate() {
            add(
                format!("benefits.items[{i}].title"),
                &x.title,
                "benefit",
                false,
            );
            add(
                format!("benefits.items[{i}].description"),
                &x.description,
                "desc",
                false,
            );
        }
        add("benefits.title".into(), &b.title, "subtitle", false);
    }
    if let Some(t) = &d.trial_timeline {
        add("trial_timeline.title".into(), &t.title, "subtitle", true);
        for (i, x) in t.items.iter().enumerate() {
            add(
                format!("trial_timeline.items[{i}].title"),
                &x.title,
                "benefit",
                true,
            );
            add(
                format!("trial_timeline.items[{i}].description"),
                &x.description,
                "desc",
                true,
            );
        }
    }
    if let Some(s) = &d.social_proof {
        add(
            "social_proof.rating_label".into(),
            &s.rating_label,
            "small",
            false,
        );
        add("social_proof.quote".into(), &s.quote, "line", false);
        add("social_proof.author".into(), &s.author, "small", false);
    }
    if let Some(c) = &d.countdown {
        add("countdown.label".into(), &c.label, "small", false);
        add("countdown.ended_text".into(), &c.ended_text, "line", false);
    }
    if let Some(c) = &d.comparison {
        add(
            "comparison.free_label".into(),
            &c.free_label,
            "small",
            false,
        );
        add("comparison.pro_label".into(), &c.pro_label, "small", false);
        for (i, r) in c.rows.iter().enumerate() {
            add(
                format!("comparison.rows[{i}].feature"),
                &r.feature,
                "benefit",
                false,
            );
        }
    }
    if let Some(p) = &d.pages {
        for (i, x) in p.pages.iter().enumerate() {
            add(format!("pages.pages[{i}].title"), &x.title, "title", false);
            add(format!("pages.pages[{i}].body"), &x.body, "line", false);
        }
    }
    if let Some(n) = &d.note {
        add("note.text".into(), &n.text, "line", false);
    }
    add("plans.title".into(), &d.plans.title, "subtitle", false);
    for (i, p) in d.plans.items.iter().enumerate() {
        add(
            format!("plans.items[{i}].title"),
            &p.title,
            "benefit",
            false,
        );
        add(
            format!("plans.items[{i}].subtitle"),
            &p.subtitle,
            "small",
            false,
        );
        add(
            format!("plans.items[{i}].trial_subtitle"),
            &p.trial_subtitle,
            "small",
            true,
        );
        add(format!("plans.items[{i}].badge"), &p.badge, "badge", false);
    }
    let f = &d.footer;
    add("footer.cta".into(), &f.cta, "cta", false);
    add("footer.cta_trial".into(), &f.cta_trial, "cta", true);
    add("footer.reassurance".into(), &f.reassurance, "line", false);
    add("footer.disclosure".into(), &f.disclosure, "small", false);
    add(
        "footer.disclosure_trial".into(),
        &f.disclosure_trial,
        "small",
        true,
    );
    add("footer.restore".into(), &f.restore, "small", false);
    out
}

/// Longest comfortable length per kind of text (English; other languages get a third more).
fn max_len(kind: &str) -> f64 {
    match kind {
        "title" => 44.0,
        "subtitle" => 110.0,
        "benefit" => 40.0,
        "desc" => 80.0,
        "cta" => 26.0,
        "badge" => 18.0,
        "line" => 120.0,
        _ => 140.0,
    }
}

const STOP: [&str; 20] = [
    "the",
    "and",
    "for",
    "with",
    "your",
    "you",
    "all",
    "any",
    "our",
    "app",
    "unlimited",
    "access",
    "more",
    "get",
    "new",
    "full",
    "free",
    "pro",
    "premium",
    "plus",
];

fn words(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    let stripped = BRACES.replace_all(&lower, " ");
    stripped
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(str::to_owned)
        .collect()
}

fn stem(w: &str) -> String {
    for suffix in ["ings", "ing", "ies", "es", "s", "ed"] {
        if let Some(base) = w.strip_suffix(suffix) {
            return base.to_owned();
        }
    }
    w.to_owned()
}

/// Whether a benefit the brief names shows up among the design's benefits.
fn mentions(named: &str, texts: &[String]) -> bool {
    let want: Vec<String> = words(named)
        .into_iter()
        .filter(|w| !STOP.contains(&w.as_str()))
        .map(|w| stem(&w))
        .collect();
    if want.is_empty() {
        return true;
    }
    let have: BTreeSet<String> = texts
        .iter()
        .flat_map(|t| words(t))
        .map(|w| stem(&w))
        .collect();
    want.iter().any(|w| {
        have.contains(w)
            || have.iter().any(|h| {
                utf16_len(h) > 3 && (h.starts_with(w.as_str()) || w.starts_with(h.as_str()))
            })
    })
}

fn dist(a: &str, b: &str) -> f64 {
    match (parse_hex(a), parse_hex(b)) {
        (Some(x), Some(y)) => {
            ((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)).sqrt()
        }
        _ => 999.0,
    }
}

fn moment_icons(moment: &str) -> Option<&'static [&'static str]> {
    match moment {
        "today" => Some(&[
            "unlock",
            "sparkles",
            "check",
            "check_circle",
            "star",
            "gift",
            "zap",
            "crown",
            "rocket",
            "heart",
        ]),
        "reminder" => Some(&["bell"]),
        "trial_end" => Some(&[
            "credit_card",
            "calendar",
            "calendar_check",
            "tag",
            "star",
            "crown",
            "check_circle",
        ]),
        _ => None,
    }
}

/// Benefit words and the icons that show them; a generic icon on such a benefit is a warning.
static MEANINGS: LazyLock<Vec<(Regex, &'static [&'static str])>> = LazyLock::new(|| {
    vec![
        (re("offline|download"), &["download"][..]),
        (
            re("sleep|night|bedtime|dream"),
            &["moon", "headphones", "book"][..],
        ),
        (re("breath"), &["wind", "leaf"][..]),
        (re("stor(y|ies)"), &["book", "headphones", "moon"][..]),
        (re(r"\bads?\b|ad-free"), &["no_ads"][..]),
        (re("sync|devices"), &["sync", "devices", "cloud"][..]),
        (
            re("photo|camera|picture"),
            &["camera", "image", "wand", "sparkles"][..],
        ),
        (re("language|translat|speak"), &["globe", "chat", "mic"][..]),
        (re("family|team|share|collaborat"), &["users"][..]),
        (
            re("workout|exercise|training|strength"),
            &["dumbbell", "flame", "target", "trophy"][..],
        ),
        (
            re("progress|stats|insight|analytic"),
            &["chart", "trending_up"][..],
        ),
        (re("backup|cloud"), &["cloud"][..]),
        (re("remind"), &["bell"][..]),
        (re("music|sound"), &["music", "headphones"][..]),
        (re("note|write|writing"), &["pencil", "file_text"][..]),
        (re("search"), &["search"][..]),
    ]
});
const GENERIC: [&str; 3] = ["check", "check_circle", "star"];

fn rgb_sum(color: &str) -> f64 {
    parse_hex(color).map_or(0.0, |p| p[0] + p[1] + p[2])
}

pub fn check_design(i: &CheckInput<'_>) -> Vec<DesignIssue> {
    let d = i.design;
    let brief = i.brief;
    let offering = i.offering;
    let mut out: Vec<DesignIssue> = Vec::new();
    let err = |out: &mut Vec<DesignIssue>, code: &'static str, message: String| {
        out.push(DesignIssue {
            severity: "error",
            code,
            message,
        })
    };
    let warn = |out: &mut Vec<DesignIssue>, code: &'static str, message: String| {
        out.push(DesignIssue {
            severity: "warning",
            code,
            message,
        })
    };
    let pkg_ids: Vec<String> = offering.packages.iter().map(|p| p.id.clone()).collect();
    let lifetime = lifetime_ids(offering);
    let items = &d.plans.items;
    let copy = design_copy(d);
    let locale = brief.map_or(d.locale.as_str(), |b| b.locale.as_str());
    let lang: String = (if locale.is_empty() { "en_US" } else { locale })
        .chars()
        .take(2)
        .collect();
    let stretch = if lang == "en" { 1.0 } else { 1.35 };

    // ---- The SDK contract
    let v = validate_paywall(
        i.doc,
        &ValidateOptions {
            packages: (!pkg_ids.is_empty()).then(|| pkg_ids.clone()),
        },
    );
    for e in v.errors.iter().take(5) {
        err(
            &mut out,
            "invalid",
            format!(
                "The compiled paywall is invalid at {}: {}",
                e.path, e.message
            ),
        );
    }

    // ---- Plans
    let ids: Vec<String> = items.iter().map(|p| p.package_id.clone()).collect();
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        err(
            &mut out,
            "plans_duplicate",
            "plans.items lists a package twice; list each package once.".to_owned(),
        );
    }
    if ids.is_empty() {
        err(
            &mut out,
            "plans_empty",
            "plans.items is empty; list the brief's packages.".to_owned(),
        );
    }
    if !ids.contains(&d.plans.selected) {
        err(
            &mut out,
            "plans_selected",
            format!(
                "plans.selected ({}) is not one of plans.items.",
                d.plans.selected
            ),
        );
    }
    if let Some(b) = brief {
        let want: Vec<String> = b
            .plans
            .order
            .iter()
            .filter(|p| pkg_ids.contains(p))
            .cloned()
            .collect();
        if !want.is_empty() && want.join(",") != ids.join(",") {
            err(
                &mut out,
                "plans_order",
                format!(
                    "The plans must be exactly {} in this order (the brief's order); the design has {}.",
                    want.join(", "),
                    if ids.is_empty() {
                        "none".to_owned()
                    } else {
                        ids.join(", ")
                    }
                ),
            );
        }
        if !b.plans.selected.is_empty()
            && ids.contains(&b.plans.selected)
            && d.plans.selected != b.plans.selected
        {
            err(
                &mut out,
                "plans_selected",
                format!(
                    "plans.selected must be {}, the plan the brief highlights.",
                    b.plans.selected
                ),
            );
        }
        let trial_want: Vec<String> = b
            .plans
            .trial_packages
            .iter()
            .filter(|p| ids.contains(p))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // Insertion order of the brief, as the TypeScript's Set keeps it.
        let mut trial_list: Vec<String> = Vec::new();
        for p in &b.plans.trial_packages {
            if trial_want.contains(p) && !trial_list.contains(p) {
                trial_list.push(p.clone());
            }
        }
        for p in items {
            let want_trial = trial_list.contains(&p.package_id);
            if p.trial != want_trial {
                err(
                    &mut out,
                    "plans_trial",
                    format!(
                        "{} must have trial {}: the brief puts the free trial on {}.",
                        p.package_id,
                        want_trial,
                        if trial_list.is_empty() {
                            "no plan".to_owned()
                        } else {
                            trial_list.join(", ")
                        }
                    ),
                );
            }
        }
    }
    // relative_discount is empty on the plan that costs the most per month.
    let prices = package_prices(offering);
    let top = prices
        .iter()
        .filter(|p| ids.contains(&p.id))
        .map(|p| p.per_month.unwrap_or(0.0))
        .fold(f64::NEG_INFINITY, f64::max);
    for p in items {
        if let Some(pr) = prices.iter().find(|x| x.id == p.package_id)
            && let Some(per) = pr.per_month
            && per >= top
            && format!("{} {}", p.badge, p.subtitle).contains("relative_discount")
        {
            err(
                &mut out,
                "discount_empty",
                format!(
                    "{} is the most expensive plan per month, so {{{{ product.relative_discount }}}} is empty there; move the savings badge to a cheaper plan.",
                    p.package_id
                ),
            );
        }
        if lifetime.contains(&p.package_id)
            && LIFETIME_PERIOD.is_match(&format!("{} {}", p.subtitle, p.trial_subtitle))
        {
            err(
                &mut out,
                "lifetime_period",
                format!(
                    "{} is a one-time purchase: its texts cannot use period variables (they are empty). Say \"Pay once, yours forever\".",
                    p.package_id
                ),
            );
        }
    }
    if d.plans.layout == "cards" && items.len() > 3 {
        warn(
            &mut out,
            "plans_cards",
            "Side-by-side cards fit at most 3 plans; use layout list.".to_owned(),
        );
    }
    if d.plans.layout == "cards" && items.iter().any(|p| utf16_len(&p.title) > 12) {
        warn(&mut out, "plans_cards", "Plan titles in side-by-side cards must be short (at most 12 characters); shorten them or use layout list.".to_owned());
    }

    // ---- Prices and variables
    let any_trial = items.iter().any(|p| p.trial);
    for c in &copy {
        for name in vars_in(&c.text) {
            if !SDK_VARIABLES.contains(&name.as_str()) {
                err(
                    &mut out,
                    "variable_unknown",
                    format!(
                        "{} uses {{{{ {name} }}}}, which the SDK does not know. Use only the listed variables.",
                        c.at
                    ),
                );
                continue;
            }
            if is_offer(&name) && !c.trial {
                err(
                    &mut out,
                    "variable_trial",
                    format!(
                        "{} uses {{{{ {name} }}}}, which is empty when the selected plan has no free trial. Trial wording belongs in cta_trial, trial_subtitle, disclosure_trial or the trial timeline.",
                        c.at
                    ),
                );
            }
            if name.starts_with("count_") && !c.at.starts_with("countdown") {
                err(
                    &mut out,
                    "variable_countdown",
                    format!(
                        "{} uses {{{{ {name} }}}}, which only works inside the countdown.",
                        c.at
                    ),
                );
            }
        }
        if MONEY.is_match(&BRACES.replace_all(&c.text, "")) {
            err(
                &mut out,
                "price_literal",
                format!(
                    "{} has a typed price (\"{}\"). Use price variables such as {{{{ product.price_per_period }}}}; the device shows the local price.",
                    c.at, c.text
                ),
            );
        }
        if OFFER_PRICE.is_match(&c.text) {
            let before = OFFER_PRICE_START.split(&c.text).next().unwrap_or("");
            let before: Vec<char> = before.chars().collect();
            let tail: String = before[before.len().saturating_sub(40)..].iter().collect();
            let at_trial_end = c.at.contains("trial_timeline.items")
                && INDEX
                    .captures(&c.at)
                    .and_then(|m| m[1].parse::<usize>().ok())
                    .and_then(|n| d.trial_timeline.as_ref()?.items.get(n))
                    .is_some_and(|t| t.moment == "trial_end");
            if CHARGE_WORDS.is_match(&tail) || at_trial_end {
                err(
                    &mut out,
                    "offer_price_charge",
                    format!(
                        "{} says \"{}\": {{{{ product.offer_price }}}} is the trial price (the word \"free\"), not what is charged after the trial. Use {{{{ product.price_per_period }}}} for the amount charged.",
                        c.at, c.text
                    ),
                );
            }
        }
        // Measured as the customer sees it: a variable becomes about as long as its value.
        let shown = BRACES.replace_all(&c.text, "$$59.99");
        let limit = max_len(c.kind) * stretch;
        if utf16_len(&shown) as f64 > limit {
            let head: String = c.text.chars().take(60).collect();
            warn(
                &mut out,
                "copy_long",
                format!(
                    "{} is {} characters on screen (\"{head}\"); keep it under {} so it fits a phone.",
                    c.at,
                    utf16_len(&shown),
                    super::color::js_round(limit)
                ),
            );
        }
        if RELATIVE_DISCOUNT.is_match(&c.text) && !c.at.starts_with("plans.items") {
            warn(
                &mut out,
                "discount_outside",
                format!(
                    "{} uses {{{{ product.relative_discount }}}} outside a plan card, where it follows the selected plan and is empty on the most expensive one.",
                    c.at
                ),
            );
        }
    }
    if !vars_in(&d.footer.disclosure)
        .iter()
        .any(|x| BILLED.contains(&x.as_str()))
    {
        err(&mut out, "disclosure_price", "footer.disclosure must state the billed price with {{ product.price_per_period }} (Apple asks for the price and renewal terms).".to_owned());
    }
    if any_trial {
        if d.footer.cta_trial.trim().is_empty() {
            err(
                &mut out,
                "cta_trial",
                "A plan has a free trial: footer.cta_trial must say so (e.g. Start free trial)."
                    .to_owned(),
            );
        }
        let dt = vars_in(&d.footer.disclosure_trial);
        if !dt.iter().any(|x| x.starts_with("product.offer_period"))
            || !dt.iter().any(|x| BILLED.contains(&x.as_str()))
        {
            err(&mut out, "disclosure_trial", "footer.disclosure_trial must give the trial length ({{ product.offer_period_with_unit }}) and what is charged after it ({{ product.price_per_period }}).".to_owned());
        }
        if d.trial_timeline.as_ref().is_none_or(|t| t.items.is_empty()) {
            err(
                &mut out,
                "timeline_missing",
                "A plan has a free trial: add the trial_timeline (today, reminder, trial_end)."
                    .to_owned(),
            );
        }
    }
    if let Some(timeline) = &d.trial_timeline {
        match timeline.items.iter().find(|t| t.moment == "trial_end") {
            None => err(
                &mut out,
                "timeline_end",
                "The trial timeline needs a trial_end item saying what is charged and when."
                    .to_owned(),
            ),
            Some(end) => {
                if !vars_in(&format!("{} {}", end.title, end.description))
                    .iter()
                    .any(|x| BILLED.contains(&x.as_str()))
                {
                    err(
                        &mut out,
                        "timeline_charge",
                        format!(
                            "The trial_end item must say what is charged with {{{{ product.price_per_period }}}} (\"{}: {}\").",
                            end.title, end.description
                        ),
                    );
                }
            }
        }
        for (n, t) in timeline.items.iter().enumerate() {
            let fit = moment_icons(&t.moment);
            if t.moment == "today" && t.icon == "lock" {
                err(
                    &mut out,
                    "icon_meaning",
                    format!(
                        "trial_timeline.items[{n}] (today, full access) uses the lock icon; use unlock or sparkles."
                    ),
                );
            } else if let Some(fit) = fit
                && !fit.contains(&t.icon.as_str())
            {
                warn(
                    &mut out,
                    "icon_meaning",
                    format!(
                        "trial_timeline.items[{n}] ({}) uses the {} icon; use {}.",
                        t.moment,
                        t.icon,
                        fit.iter().take(3).copied().collect::<Vec<_>>().join(" or ")
                    ),
                );
            }
        }
        if let Some(b) = brief
            && b.plans.trial_days != 0
        {
            for t in &timeline.items {
                if let Some(m) = TRIAL_DAY.captures(&format!("{} {}", t.title, t.description))
                    && t.moment == "trial_end"
                    && m[1].parse::<i64>().ok() != Some(b.plans.trial_days)
                {
                    err(
                        &mut out,
                        "trial_days",
                        format!(
                            "The timeline says day {}, but the trial is {} days.",
                            &m[1], b.plans.trial_days
                        ),
                    );
                }
            }
        }
    }

    // ---- Icons on benefits
    if let Some(benefits) = &d.benefits {
        for (n, b) in benefits.items.iter().enumerate() {
            let text = format!("{} {}", b.title, b.description).to_lowercase();
            if let Some((_, icons)) = MEANINGS.iter().find(|(re, _)| re.is_match(&text))
                && GENERIC.contains(&b.icon.as_str())
                && !icons.contains(&b.icon.as_str())
            {
                warn(
                    &mut out,
                    "icon_meaning",
                    format!(
                        "benefits.items[{n}] (\"{}\") uses the generic {} icon; {} shows its meaning.",
                        b.title,
                        b.icon,
                        icons.join(" or ")
                    ),
                );
            }
            if b.icon == "lock" && UNLOCK_WORDS.is_match(&text) {
                warn(
                    &mut out,
                    "icon_meaning",
                    format!(
                        "benefits.items[{n}] (\"{}\") is about access; the lock icon reads as locked. Use unlock.",
                        b.title
                    ),
                );
            }
        }
    }

    // ---- The brief
    let all: Vec<&str> = copy
        .iter()
        .filter(|c| !c.at.starts_with("footer.restore"))
        .map(|c| c.text.as_str())
        .collect();
    let app = i
        .app_name
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .or_else(|| brief.map(|b| b.app_name.trim()))
        .unwrap_or("");
    if !app.is_empty()
        && !all
            .iter()
            .any(|t| t.to_lowercase().contains(&app.to_lowercase()))
    {
        err(
            &mut out,
            "app_name",
            format!(
                "Use the app name \"{app}\" in the copy, ideally in the hero title or subtitle."
            ),
        );
    }
    if let Some(b) = brief {
        let count = d.benefits.as_ref().map_or(0, |x| x.items.len()) as i64;
        if b.benefits.count > 0 && count != b.benefits.count {
            err(
                &mut out,
                "benefit_count",
                format!(
                    "The brief asks for {} benefits; the design has {count}.",
                    b.benefits.count
                ),
            );
        }
        let mut benefit_texts: Vec<String> = Vec::new();
        if let Some(x) = &d.benefits {
            for it in &x.items {
                benefit_texts.push(it.title.clone());
                benefit_texts.push(it.description.clone());
            }
        }
        if let Some(x) = &d.pages {
            for it in &x.pages {
                benefit_texts.push(it.title.clone());
                benefit_texts.push(it.body.clone());
            }
        }
        if let Some(x) = &d.comparison {
            for r in &x.rows {
                benefit_texts.push(r.feature.clone());
            }
        }
        for n in &b.benefits.named {
            if !mentions(n, &benefit_texts) {
                err(
                    &mut out,
                    "benefit_named",
                    format!("The brief names the benefit \"{n}\"; it is not among the benefits."),
                );
            }
        }
        if b.discount.percent > 0 {
            let percent = b.discount.percent.to_string();
            let has = all
                .iter()
                .any(|t| t.contains(&percent) || t.contains("relative_discount"));
            if !has {
                let on = if b.discount.package_id.is_empty() {
                    String::new()
                } else {
                    format!(" on {}", b.discount.package_id)
                };
                err(
                    &mut out,
                    "discount",
                    format!(
                        "The brief asks for {percent}% off{on}; show it (e.g. a \"{percent}% OFF\" badge on that plan)."
                    ),
                );
            }
        }
        for s in &b.sections {
            if !d.has_section(s) {
                err(
                    &mut out,
                    "section_missing",
                    format!("The brief asks for a {} section.", s.replace('_', " ")),
                );
            }
        }
        if b.look.appearance != "unspecified" && d.theme.appearance != b.look.appearance {
            err(
                &mut out,
                "look",
                format!(
                    "The brief asks for a {} look; theme.appearance is {}.",
                    b.look.appearance, d.theme.appearance
                ),
            );
        }
        if b.look.gradient && d.theme.background.style == "solid" {
            err(
                &mut out,
                "look",
                format!(
                    "The brief asks for \"{}\": use a gradient background.",
                    b.look.description
                ),
            );
        }
        let two = |s: &str| s.chars().take(2).collect::<String>();
        if two(&d.locale) != two(&b.locale) {
            err(
                &mut out,
                "locale",
                format!(
                    "Write the paywall in {} (design.locale is {}).",
                    b.locale, d.locale
                ),
            );
        }
        if let Some(sp) = &d.social_proof
            && b.facts.is_empty()
            && (sp.rating > 0.0
                || NUMBERS_AS_PROOF.is_match(&format!("{} {}", sp.rating_label, sp.quote)))
        {
            err(&mut out, "invented_proof", "The brief gives no ratings, reviews or user counts: remove social_proof (never invent them).".to_owned());
        }
    }
    if brief.is_none_or(|b| b.facts.is_empty()) {
        for c in &copy {
            if NUMBERS_AS_PROOF.is_match(&c.text) {
                err(
                    &mut out,
                    "invented_proof",
                    format!(
                        "{} claims \"{}\"; the brief gives no such numbers. Remove it.",
                        c.at, c.text
                    ),
                );
            }
        }
    }
    let bg0 = d
        .theme
        .background
        .colors
        .first()
        .cloned()
        .unwrap_or_else(|| "#ffffff".to_owned());
    if brief.is_some_and(|b| b.look.appearance == "dark") && rgb_sum(&bg0) > 3.0 * 110.0 {
        err(
            &mut out,
            "look",
            "The brief asks for a dark look; the background is too light.".to_owned(),
        );
    }
    let stops = &d.theme.background.colors;
    if d.theme.background.style != "solid" && stops.len() > 1 {
        let lum: Vec<f64> = stops.iter().map(|c| rgb_sum(c) / 765.0).collect();
        let max = lum.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min = lum.iter().copied().fold(f64::INFINITY, f64::min);
        if max - min > 0.45 {
            warn(&mut out, "gradient", "The gradient mixes light and dark colours, so no text colour reads on all of it; keep the stops of similar lightness.".to_owned());
        }
    }
    let brand: Vec<&String> = i
        .brand_colors
        .iter()
        .filter(|c| parse_hex(c).is_some())
        .collect();
    if let Some(accent) = brand.first()
        && dist(accent, &d.theme.accent) > 40.0
    {
        err(
            &mut out,
            "brand",
            format!(
                "Use the brand accent {accent} as theme.accent (it is {}).",
                d.theme.accent
            ),
        );
    }
    if let Some(background) = brand.get(1)
        && dist(background, &bg0) > 40.0
    {
        err(
            &mut out,
            "brand",
            format!("Use the brand background {background} as the first background colour."),
        );
    }
    if d.close_button == "none" {
        warn(&mut out, "close", "Add a close button: a paywall without a way out is rejected by reviewers and annoys people.".to_owned());
    }

    // ---- Contrast of the compiled paywall
    for c in contrast_problems(i.doc).into_iter().take(4) {
        err(&mut out, "contrast", c);
    }
    out
}

// ---- Contrast over the compiled components --------------------------------------------------

fn colors_of(s: Option<&Value>, dark: bool) -> Vec<String> {
    let Some(s) = s else {
        return Vec::new();
    };
    let info = if dark {
        s.get("dark")
            .filter(|v| !v.is_null())
            .or_else(|| s.get("light"))
    } else {
        s.get("light")
    };
    let Some(info) = info.filter(|v| !v.is_null()) else {
        return Vec::new();
    };
    match info.get("type").and_then(Value::as_str) {
        Some("hex") => info
            .get("value")
            .and_then(Value::as_str)
            .map(|v| vec![v.to_owned()])
            .unwrap_or_default(),
        Some("linear") | Some("radial") => info
            .get("points")
            .and_then(Value::as_array)
            .map(|points| {
                points
                    .iter()
                    .map(|p| {
                        p.get("color")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn bg_colors(bg: Option<&Value>, dark: bool) -> Vec<String> {
    match bg {
        Some(bg) if bg.get("type").and_then(Value::as_str) == Some("color") => {
            colors_of(bg.get("value"), dark)
        }
        _ => Vec::new(),
    }
}

fn first7(h: &str) -> String {
    h.chars().take(7).collect()
}

struct Walk<'a> {
    strings: &'a serde_json::Map<String, Value>,
    dark: bool,
    root: Vec<String>,
    out: Vec<String>,
}

impl Walk<'_> {
    fn walk(&mut self, node: &Value, behind: &[Vec<String>]) {
        match node {
            Value::Array(items) => {
                for item in items {
                    self.walk(item, behind);
                }
            }
            Value::Object(c) => {
                if !c.get("type").is_some_and(Value::is_string) {
                    for v in c.values() {
                        if v.is_object() || v.is_array() {
                            self.walk(v, behind);
                        }
                    }
                    return;
                }
                let dark = self.dark;
                let overrides: Vec<&Value> = c
                    .get("overrides")
                    .and_then(Value::as_array)
                    .map(|o| o.iter().collect())
                    .unwrap_or_default();
                let mut own: Vec<Vec<String>> = vec![bg_colors(c.get("background"), dark)];
                for o in &overrides {
                    own.push(bg_colors(
                        o.get("properties").and_then(|p| p.get("background")),
                        dark,
                    ));
                }
                let opaque: Vec<Vec<String>> = own
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .filter(|x| x.iter().all(|h| !TRANSLUCENT.is_match(h)))
                    .collect();
                let here: Vec<Vec<String>> = if opaque.is_empty() {
                    behind.to_vec()
                } else {
                    opaque
                        .iter()
                        .map(|x| x.iter().map(|h| first7(h)).collect())
                        .collect()
                };
                let kind = c.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "text" {
                    let mut fgs = colors_of(c.get("color"), dark);
                    for o in &overrides {
                        fgs.extend(colors_of(
                            o.get("properties").and_then(|p| p.get("color")),
                            dark,
                        ));
                    }
                    let value = c
                        .get("text_lid")
                        .and_then(Value::as_str)
                        .and_then(|key| self.strings.get(key))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let mut grounds: Vec<String> = here.iter().flatten().cloned().collect();
                    grounds.extend(colors_of(c.get("background_color"), dark));
                    let grounds = if grounds.is_empty() {
                        self.root.clone()
                    } else {
                        grounds
                    };
                    for fg in fgs {
                        let r = worst_contrast(&first7(&fg), &grounds);
                        if !value.trim().is_empty() && r < 4.5 - 1e-6 {
                            let head: String = value.chars().take(50).collect();
                            self.out.push(format!(
                                "The text \"{head}\" has {r:.1}:1 contrast in {} mode; it needs 4.5:1.",
                                if dark { "dark" } else { "light" }
                            ));
                        }
                    }
                }
                if kind == "icon" {
                    let ib = c
                        .get("icon_background")
                        .filter(|v| !v.is_null())
                        .map(|ib| colors_of(ib.get("color"), dark))
                        .unwrap_or_default();
                    let ground: Vec<String> = if ib.is_empty() {
                        here.iter().flatten().cloned().collect()
                    } else {
                        ib.iter().map(|h| first7(h)).collect()
                    };
                    let ground = if ground.is_empty() {
                        self.root.clone()
                    } else {
                        ground
                    };
                    for fg in colors_of(c.get("color"), dark) {
                        let r = worst_contrast(&first7(&fg), &ground);
                        if r < 3.0 - 1e-6 {
                            self.out.push(format!(
                                "The {} icon has {r:.1}:1 contrast in {} mode; icons need 3:1.",
                                c.get("icon_name").and_then(Value::as_str).unwrap_or(""),
                                if dark { "dark" } else { "light" }
                            ));
                        }
                    }
                }
                for (k, v) in c {
                    if k != "overrides" && (v.is_object() || v.is_array()) {
                        self.walk(v, &here);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Texts below 4.5:1 (and icons below 3:1) against what is behind them, in light and dark mode.
pub fn contrast_problems(doc: &Value) -> Vec<String> {
    let empty = serde_json::Map::new();
    let default_locale = doc
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("");
    let strings = doc
        .get("components_localizations")
        .and_then(|l| l.get(default_locale))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let base = doc.get("components_config").and_then(|c| c.get("base"));
    let mut out: Vec<String> = Vec::new();
    for dark in [false, true] {
        let root: Vec<String> = bg_colors(base.and_then(|b| b.get("background")), dark)
            .iter()
            .map(|c| first7(c))
            .collect();
        let mut walk = Walk {
            strings,
            dark,
            root: root.clone(),
            out: Vec::new(),
        };
        if let Some(stack) = base.and_then(|b| b.get("stack")) {
            walk.walk(stack, std::slice::from_ref(&root));
        }
        if let Some(footer) = base.and_then(|b| b.get("sticky_footer")) {
            walk.walk(footer, std::slice::from_ref(&root));
        }
        for line in walk.out {
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// Strings of the default locale, for translations.
pub(crate) fn default_strings(doc: &Value) -> BTreeMap<String, String> {
    let default_locale = doc
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("");
    doc.get("components_localizations")
        .and_then(|l| l.get(default_locale))
        .and_then(Value::as_object)
        .map(|table| {
            table
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}
