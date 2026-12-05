//! The AI paywall designer's two structured answers (`designer/schema.ts`), as Rust types and as
//! strict JSON schemas (OpenAI structured outputs, Workers AI function parameters, Anthropic tool
//! input):
//!
//! 1. [`PaywallBrief`]: what the developer asked for, read out of their description.
//! 2. [`PaywallDesign`]: the paywall itself as typed sections and a theme, which
//!    [`super::compile::compile_design`] turns into the components JSON the SDK renders.
//!
//! Every object lists all its properties as required and allows no others (strict mode); "none" is
//! an empty string or 0. Field order follows the TypeScript, so `JSON.stringify` of a brief or a
//! design in a prompt reads the same.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const SECTION_NAMES: [&str; 9] = [
    "hero",
    "benefits",
    "trial_timeline",
    "social_proof",
    "countdown",
    "comparison",
    "pages",
    "note",
    "plans",
];

/// Standard package ids, for a paywall made before the offering exists.
pub const STANDARD_PACKAGES: [&str; 7] = [
    "$rc_weekly",
    "$rc_monthly",
    "$rc_two_month",
    "$rc_three_month",
    "$rc_six_month",
    "$rc_annual",
    "$rc_lifetime",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BriefPlans {
    pub order: Vec<String>,
    pub selected: String,
    pub trial_packages: Vec<String>,
    pub trial_days: i64,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BriefDiscount {
    pub percent: i64,
    pub package_id: String,
    pub limited_time: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BriefBenefits {
    pub count: i64,
    pub named: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BriefLook {
    pub appearance: String,
    pub gradient: bool,
    pub colors: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaywallBrief {
    pub app_name: String,
    pub locale: String,
    pub extra_locales: Vec<String>,
    pub tone: String,
    pub plans: BriefPlans,
    pub discount: BriefDiscount,
    pub benefits: BriefBenefits,
    pub look: BriefLook,
    pub sections: Vec<String>,
    pub facts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignBackground {
    pub style: String,
    pub colors: Vec<String>,
    pub angle: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignTheme {
    pub appearance: String,
    pub background: DesignBackground,
    pub accent: String,
    pub on_accent: String,
    pub text: String,
    pub secondary_text: String,
    pub card: String,
    pub card_border: String,
    pub corners: String,
    pub dark_mode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignHero {
    pub art: String,
    pub icon: String,
    pub decoration: String,
    pub eyebrow: String,
    pub title: String,
    pub subtitle: String,
    pub align: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignBenefit {
    pub icon: String,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignBenefits {
    pub style: String,
    pub title: String,
    pub items: Vec<DesignBenefit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignMoment {
    pub moment: String,
    pub icon: String,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignTimeline {
    pub title: String,
    pub items: Vec<DesignMoment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignSocialProof {
    pub rating: f64,
    pub rating_label: String,
    pub quote: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignCountdown {
    pub label: String,
    pub hours: i64,
    pub ended_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonRow {
    pub feature: String,
    pub free: bool,
    pub pro: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignComparison {
    pub free_label: String,
    pub pro_label: String,
    pub rows: Vec<ComparisonRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignPage {
    pub icon: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignPages {
    pub pages: Vec<DesignPage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignNote {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignPlanItem {
    pub package_id: String,
    pub title: String,
    pub subtitle: String,
    pub trial_subtitle: String,
    pub badge: String,
    pub trial: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignPlans {
    pub layout: String,
    pub title: String,
    pub items: Vec<DesignPlanItem>,
    pub selected: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignFooter {
    pub cta: String,
    pub cta_trial: String,
    pub reassurance: String,
    pub disclosure: String,
    pub disclosure_trial: String,
    pub restore: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaywallDesign {
    pub name: String,
    pub locale: String,
    pub theme: DesignTheme,
    pub close_button: String,
    pub order: Vec<String>,
    pub hero: Option<DesignHero>,
    pub benefits: Option<DesignBenefits>,
    pub trial_timeline: Option<DesignTimeline>,
    pub social_proof: Option<DesignSocialProof>,
    pub countdown: Option<DesignCountdown>,
    pub comparison: Option<DesignComparison>,
    pub pages: Option<DesignPages>,
    pub note: Option<DesignNote>,
    pub plans: DesignPlans,
    pub footer: DesignFooter,
    pub notes: Vec<String>,
}

impl PaywallDesign {
    /// `d[section]` is set (the plans always are).
    pub fn has_section(&self, section: &str) -> bool {
        match section {
            "hero" => self.hero.is_some(),
            "benefits" => self.benefits.is_some(),
            "trial_timeline" => self.trial_timeline.is_some(),
            "social_proof" => self.social_proof.is_some(),
            "countdown" => self.countdown.is_some(),
            "comparison" => self.comparison.is_some(),
            "pages" => self.pages.is_some(),
            "note" => self.note.is_some(),
            "plans" => true,
            _ => false,
        }
    }
}

// ---- JSON schema ----------------------------------------------------------------------------

fn with_description(mut schema: Map<String, Value>, description: Option<&str>) -> Value {
    if let Some(description) = description {
        schema.insert("description".to_owned(), json!(description));
    }
    Value::Object(schema)
}

fn typed(kind: &str, description: Option<&str>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!(kind));
    with_description(schema, description)
}

fn string(description: Option<&str>) -> Value {
    typed("string", description)
}

fn en(values: &[&str], description: Option<&str>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("string"));
    schema.insert("enum".to_owned(), json!(values));
    with_description(schema, description)
}

fn arr(items: Value, description: Option<&str>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("array"));
    schema.insert("items".to_owned(), items);
    with_description(schema, description)
}

fn hex(description: Option<&str>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("string"));
    schema.insert("pattern".to_owned(), json!("^#[0-9a-fA-F]{6}$"));
    with_description(schema, description)
}

/// A strict object: every property required, nothing else allowed.
pub fn obj(properties: Vec<(&str, Value)>, description: Option<&str>) -> Value {
    let mut props = Map::new();
    for (name, schema) in properties {
        props.insert(name.to_owned(), schema);
    }
    let required: Vec<Value> = props.keys().map(|key| json!(key)).collect();
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), Value::Object(props));
    schema.insert("required".to_owned(), Value::Array(required));
    schema.insert("additionalProperties".to_owned(), json!(false));
    with_description(schema, description)
}

fn nullable(schema: Value) -> Value {
    json!({"anyOf": [schema, {"type": "null"}]})
}

/// The packages a paywall may use (the offering's, or the standard ones when there is none).
pub struct SchemaOptions<'a> {
    pub packages: &'a [String],
}

pub fn brief_schema(o: &SchemaOptions<'_>) -> Value {
    let packages: Vec<&str> = o.packages.iter().map(String::as_str).collect();
    let mut with_none = vec![""];
    with_none.extend(packages.iter().copied());
    obj(
        vec![
            (
                "app_name",
                string(Some("The app's name, or \"\" when not given.")),
            ),
            (
                "locale",
                string(Some(
                    "Locale id of the language the paywall should be written in, e.g. en_US, es_ES, de_DE, fr_FR, pt_BR, ja_JP.",
                )),
            ),
            (
                "extra_locales",
                arr(
                    string(None),
                    Some("Additional languages explicitly asked for, as locale ids; [] when none."),
                ),
            ),
            ("tone", string(Some("Two to six words: audience and tone."))),
            (
                "plans",
                obj(
                    vec![
                        (
                            "order",
                            arr(
                                en(&packages, None),
                                Some(
                                    "The packages to show, in display order. Follow the description; when it is silent, the longest subscription first.",
                                ),
                            ),
                        ),
                        (
                            "selected",
                            en(
                                &with_none,
                                Some("The package highlighted and selected by default."),
                            ),
                        ),
                        (
                            "trial_packages",
                            arr(
                                en(&packages, None),
                                Some(
                                    "Packages that have the free trial according to the description; [] when no trial is mentioned.",
                                ),
                            ),
                        ),
                        (
                            "trial_days",
                            typed(
                                "integer",
                                Some(
                                    "Free trial length in days from the description; 0 when not mentioned.",
                                ),
                            ),
                        ),
                        (
                            "missing",
                            arr(
                                string(None),
                                Some(
                                    "Plans the description asks for that are not among the available packages.",
                                ),
                            ),
                        ),
                    ],
                    None,
                ),
            ),
            (
                "discount",
                obj(
                    vec![
                        (
                            "percent",
                            typed(
                                "integer",
                                Some("Discount percentage the description states; 0 when none."),
                            ),
                        ),
                        ("package_id", en(&with_none, None)),
                        ("limited_time", typed("boolean", None)),
                    ],
                    None,
                ),
            ),
            (
                "benefits",
                obj(
                    vec![
                        (
                            "count",
                            typed(
                                "integer",
                                Some(
                                    "How many benefits the description asks for; 0 when it does not say.",
                                ),
                            ),
                        ),
                        (
                            "named",
                            arr(
                                string(None),
                                Some("Benefits the description names, in its words."),
                            ),
                        ),
                    ],
                    None,
                ),
            ),
            (
                "look",
                obj(
                    vec![
                        ("appearance", en(&["light", "dark", "unspecified"], None)),
                        (
                            "gradient",
                            typed(
                                "boolean",
                                Some(
                                    "True when the description asks for a gradient or a look that needs one (sky, sunset, aurora …).",
                                ),
                            ),
                        ),
                        (
                            "colors",
                            arr(
                                hex(None),
                                Some("Colours the description names or implies, as #rrggbb."),
                            ),
                        ),
                        (
                            "description",
                            string(Some("The requested look in a few words.")),
                        ),
                    ],
                    None,
                ),
            ),
            (
                "sections",
                arr(
                    en(
                        &[
                            "trial_timeline",
                            "social_proof",
                            "countdown",
                            "comparison",
                            "pages",
                        ],
                        None,
                    ),
                    Some("Sections the description explicitly asks for."),
                ),
            ),
            (
                "facts",
                arr(
                    string(None),
                    Some("Ratings, user counts or awards the description states; [] when none."),
                ),
            ),
        ],
        None,
    )
}

pub fn design_schema(o: &SchemaOptions<'_>) -> Value {
    let icon_names: Vec<&str> = crate::icons::paywall_icons()
        .iter()
        .map(|icon| icon.name)
        .collect();
    let icon = || en(&icon_names, None);
    let packages: Vec<&str> = o.packages.iter().map(String::as_str).collect();
    let pkg = || en(&packages, None);
    let theme = obj(
        vec![
            ("appearance", en(&["light", "dark"], None)),
            (
                "background",
                obj(
                    vec![
                        (
                            "style",
                            en(&["solid", "linear_gradient", "radial_gradient"], None),
                        ),
                        (
                            "colors",
                            arr(
                                hex(None),
                                Some(
                                    "One colour for solid, two or three for a gradient (top to bottom).",
                                ),
                            ),
                        ),
                        (
                            "angle",
                            typed(
                                "integer",
                                Some("Gradient angle in degrees: 180 is top to bottom."),
                            ),
                        ),
                    ],
                    None,
                ),
            ),
            ("accent", hex(Some("Button and highlight colour."))),
            (
                "on_accent",
                hex(Some("Text colour on the accent (button label).")),
            ),
            ("text", hex(Some("Main text colour."))),
            ("secondary_text", hex(Some("Secondary text colour."))),
            (
                "card",
                hex(Some("Background of plan cards and benefit cards.")),
            ),
            ("card_border", hex(Some("Border of unselected plan cards."))),
            ("corners", en(&["square", "soft", "round"], None)),
            (
                "dark_mode",
                en(
                    &["same", "adapt"],
                    Some(
                        "same: keep this look in dark mode (dark designs, strong brand looks); adapt: derive a dark version.",
                    ),
                ),
            ),
        ],
        None,
    );
    obj(
        vec![
            (
                "name",
                string(Some("A short internal name for the paywall.")),
            ),
            ("locale", string(Some("Locale id of the copy, e.g. en_US."))),
            ("theme", theme),
            ("close_button", en(&["leading", "trailing", "none"], None)),
            (
                "order",
                arr(
                    en(&SECTION_NAMES, None),
                    Some(
                        "Sections top to bottom; must include plans; every non-null section appears once.",
                    ),
                ),
            ),
            (
                "hero",
                nullable(obj(
                    vec![
                        (
                            "art",
                            en(&["icon_glow", "icon_tile", "icon_plain", "none"], None),
                        ),
                        ("icon", icon()),
                        ("decoration", en(&["stars", "sparkles", "none"], None)),
                        (
                            "eyebrow",
                            string(Some("A short label above the title, or \"\".")),
                        ),
                        ("title", string(None)),
                        ("subtitle", string(Some("One sentence, or \"\"."))),
                        ("align", en(&["center", "leading"], None)),
                    ],
                    None,
                )),
            ),
            (
                "benefits",
                nullable(obj(
                    vec![
                        ("style", en(&["list", "cards", "grid"], None)),
                        (
                            "title",
                            string(Some("A heading above the benefits, or \"\".")),
                        ),
                        (
                            "items",
                            arr(
                                obj(
                                    vec![
                                        ("icon", icon()),
                                        ("title", string(None)),
                                        ("description", string(Some("A few words, or \"\"."))),
                                    ],
                                    None,
                                ),
                                None,
                            ),
                        ),
                    ],
                    None,
                )),
            ),
            (
                "trial_timeline",
                nullable(obj(
                    vec![
                        (
                            "title",
                            string(Some("e.g. \"How your free trial works\", or \"\".")),
                        ),
                        (
                            "items",
                            arr(
                                obj(
                                    vec![
                                        (
                                            "moment",
                                            en(&["today", "reminder", "trial_end", "custom"], None),
                                        ),
                                        ("icon", icon()),
                                        ("title", string(None)),
                                        ("description", string(None)),
                                    ],
                                    None,
                                ),
                                None,
                            ),
                        ),
                    ],
                    None,
                )),
            ),
            (
                "social_proof",
                nullable(obj(
                    vec![
                        (
                            "rating",
                            typed("number", Some("Star rating the developer gave, or 0.")),
                        ),
                        ("rating_label", string(None)),
                        ("quote", string(None)),
                        ("author", string(None)),
                    ],
                    None,
                )),
            ),
            (
                "countdown",
                nullable(obj(
                    vec![
                        ("label", string(None)),
                        (
                            "hours",
                            typed(
                                "integer",
                                Some("How long the offer runs from now, in hours."),
                            ),
                        ),
                        ("ended_text", string(None)),
                    ],
                    None,
                )),
            ),
            (
                "comparison",
                nullable(obj(
                    vec![
                        ("free_label", string(None)),
                        ("pro_label", string(None)),
                        (
                            "rows",
                            arr(
                                obj(
                                    vec![
                                        ("feature", string(None)),
                                        ("free", typed("boolean", None)),
                                        ("pro", typed("boolean", None)),
                                    ],
                                    None,
                                ),
                                None,
                            ),
                        ),
                    ],
                    None,
                )),
            ),
            (
                "pages",
                nullable(obj(
                    vec![(
                        "pages",
                        arr(
                            obj(
                                vec![
                                    ("icon", icon()),
                                    ("title", string(None)),
                                    ("body", string(None)),
                                ],
                                None,
                            ),
                            None,
                        ),
                    )],
                    None,
                )),
            ),
            ("note", nullable(obj(vec![("text", string(None))], None))),
            (
                "plans",
                obj(
                    vec![
                        (
                            "layout",
                            en(
                                &["list", "cards"],
                                Some(
                                    "list: full-width rows; cards: side by side (2 or 3 plans with short titles).",
                                ),
                            ),
                        ),
                        ("title", string(Some("A heading above the plans, or \"\"."))),
                        (
                            "items",
                            arr(
                                obj(
                                    vec![
                                        ("package_id", pkg()),
                                        ("title", string(Some("Plan name, e.g. Yearly."))),
                                        (
                                            "subtitle",
                                            string(Some(
                                                "One short line with price variables, e.g. {{ product.price_per_month }}/month, billed yearly.",
                                            )),
                                        ),
                                        (
                                            "trial_subtitle",
                                            string(Some(
                                                "The line when this plan has a free trial, e.g. {{ product.offer_period_with_unit }} free, then {{ product.price_per_period }}; or \"\".",
                                            )),
                                        ),
                                        (
                                            "badge",
                                            string(Some(
                                                "A short badge, e.g. SAVE {{ product.relative_discount }} or BEST VALUE; or \"\".",
                                            )),
                                        ),
                                        (
                                            "trial",
                                            typed(
                                                "boolean",
                                                Some("True when this plan has the free trial."),
                                            ),
                                        ),
                                    ],
                                    None,
                                ),
                                None,
                            ),
                        ),
                        ("selected", pkg()),
                    ],
                    None,
                ),
            ),
            (
                "footer",
                obj(
                    vec![
                        (
                            "cta",
                            string(Some("Button label without a trial, e.g. Continue.")),
                        ),
                        (
                            "cta_trial",
                            string(Some(
                                "Button label when the selected plan has a free trial, e.g. Start my free week.",
                            )),
                        ),
                        (
                            "reassurance",
                            string(Some("e.g. No commitment, cancel anytime. Or \"\".")),
                        ),
                        (
                            "disclosure",
                            string(Some(
                                "Renewal line with price variables, e.g. {{ product.price_per_period }}, renews automatically. Cancel anytime.",
                            )),
                        ),
                        (
                            "disclosure_trial",
                            string(Some(
                                "The renewal line when the selected plan has a free trial.",
                            )),
                        ),
                        (
                            "restore",
                            string(Some("Label of the restore purchases button.")),
                        ),
                    ],
                    None,
                ),
            ),
            (
                "notes",
                arr(
                    string(None),
                    Some("Zero to three short notes for the developer."),
                ),
            ),
        ],
        None,
    )
}

pub fn translation_schema() -> Value {
    obj(
        vec![(
            "locales",
            arr(
                obj(
                    vec![
                        ("locale", string(None)),
                        (
                            "strings",
                            arr(
                                obj(vec![("key", string(None)), ("text", string(None))], None),
                                None,
                            ),
                        ),
                    ],
                    None,
                ),
                None,
            ),
        )],
        None,
    )
}
