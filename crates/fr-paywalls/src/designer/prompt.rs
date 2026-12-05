//! Prompts for the AI paywall designer (`designer/prompt.ts`). Three calls, each answered in a
//! strict JSON schema: read the brief, design the paywall, and (when asked) translate it. A repair
//! call sends the checker's issues back with the previous design.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;

use super::check::DesignIssue;
use super::schema::{PaywallBrief, PaywallDesign};

pub const PAYWALL_AI_MAX_PROMPT: usize = 2000;

/// The Test Store price of a package's product.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceFacts {
    pub amount: f64,
    pub currency: String,
}

/// A package's first product, when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductFacts {
    pub store_identifier: String,
    pub name: Option<String>,
    pub r#type: String,
    /// ISO 8601 period, `None` for one-time products.
    pub duration: Option<String>,
    pub price: Option<PriceFacts>,
}

/// What the designer knows about one package of the offering.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageFacts {
    pub id: String,
    pub label: String,
    pub product: Option<ProductFacts>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfferingRef {
    pub id: String,
    pub lookup_key: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfferingFacts {
    /// `None`: the project has no offering (or none was picked).
    pub offering: Option<OfferingRef>,
    pub packages: Vec<PackageFacts>,
}

#[derive(Debug, Clone)]
pub struct RefineInput {
    pub design: PaywallDesign,
    pub instruction: String,
}

#[derive(Debug, Clone)]
pub struct DesignerInput {
    pub prompt: String,
    pub app_name: Option<String>,
    /// Up to three hex colours: accent, background, text.
    pub brand_colors: Vec<String>,
    /// The locale the request asks for (overrides the brief's language).
    pub locale: Option<String>,
    /// Extra locales asked for in the request.
    pub locales: Vec<String>,
    pub offering: OfferingFacts,
    /// "Try again": a different take on the same brief.
    pub variation: u32,
    pub refine: Option<RefineInput>,
}

/// `slice(0, n)` in UTF-16 units is close enough as characters here.
pub(crate) fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

static LIFETIME_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(^|[^a-z])lifetime([^a-z]|$)").expect("lifetime regex"));

/// Whether a package is a one-time (lifetime) purchase: from its product when it has one, else
/// from its id (`$rc_lifetime`, `pro_lifetime`; never `lifestyle_monthly`).
pub fn is_lifetime(p: &PackageFacts) -> bool {
    match &p.product {
        Some(product) => product.r#type != "subscription" || product.duration.is_none(),
        None => LIFETIME_ID.is_match(&p.id),
    }
}

/// The offering's lifetime packages.
pub fn lifetime_ids(o: &OfferingFacts) -> BTreeSet<String> {
    o.packages
        .iter()
        .filter(|p| is_lifetime(p))
        .map(|p| p.id.clone())
        .collect()
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(needle)
}

/// Sample prices for packages without a Test Store price.
pub fn sample_price(id: &str) -> (f64, &'static str, Option<&'static str>) {
    if LIFETIME_ID.is_match(id) {
        (99.99, "USD", None)
    } else if contains_ci(id, "annual") || contains_ci(id, "year") {
        (39.99, "USD", Some("P1Y"))
    } else if contains_ci(id, "week") {
        (2.99, "USD", Some("P1W"))
    } else if contains_ci(id, "six") {
        (24.99, "USD", Some("P6M"))
    } else if contains_ci(id, "three") {
        (14.99, "USD", Some("P3M"))
    } else if contains_ci(id, "two") {
        (11.99, "USD", Some("P2M"))
    } else {
        (6.99, "USD", Some("P1M"))
    }
}

/// Months in an ISO 8601 period of one unit (P1Y → 12); `None` when unknown.
pub fn period_months(iso: Option<&str>) -> Option<f64> {
    let iso = iso?;
    let body = iso.strip_prefix('P')?;
    let unit = body.chars().last()?;
    let digits = &body[..body.len() - unit.len_utf8()];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: f64 = digits.parse().ok()?;
    let per = match unit {
        'D' => 1.0 / 30.0,
        'W' => 7.0 / 30.0,
        'M' => 1.0,
        'Y' => 12.0,
        _ => return None,
    };
    Some(n * per)
}

fn period_words(duration: &str) -> Option<&'static str> {
    Some(match duration {
        "P1W" => "every week",
        "P1M" => "every month",
        "P2M" => "every 2 months",
        "P3M" => "every 3 months",
        "P6M" => "every 6 months",
        "P1Y" => "every year",
        _ => return None,
    })
}

/// Price, period and per-month price of one package.
#[derive(Debug, Clone, PartialEq)]
pub struct PackagePrice {
    pub id: String,
    pub amount: f64,
    pub currency: String,
    pub sample: bool,
    pub duration: Option<String>,
    pub per_month: Option<f64>,
}

/// Real where the Test Store has a price, sample otherwise.
pub fn package_prices(o: &OfferingFacts) -> Vec<PackagePrice> {
    o.packages
        .iter()
        .map(|p| {
            let (sample_amount, sample_currency, sample_duration) = sample_price(&p.id);
            let real = p.product.as_ref().and_then(|product| product.price.clone());
            let duration = match &p.product {
                Some(product) if product.r#type == "subscription" => product
                    .duration
                    .clone()
                    .or_else(|| sample_duration.map(str::to_owned)),
                Some(_) => None,
                None => sample_duration.map(str::to_owned),
            };
            let amount = real.as_ref().map_or(sample_amount, |price| price.amount);
            let months = period_months(duration.as_deref()).filter(|m| *m != 0.0);
            PackagePrice {
                id: p.id.clone(),
                amount,
                currency: real.as_ref().map_or_else(
                    || sample_currency.to_owned(),
                    |price| price.currency.clone(),
                ),
                sample: real.is_none(),
                duration,
                per_month: months.map(|m| amount / m),
            }
        })
        .collect()
}

fn group_thousands(integer: &str) -> String {
    let mut out = String::new();
    for (i, c) in integer.chars().enumerate() {
        if i > 0 && (integer.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `Intl.NumberFormat("en-US", {style: "currency", currency})` for the currencies apps use.
pub fn money(amount: f64, currency: &str) -> String {
    let code = currency.to_uppercase();
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        return format!("{currency} {amount:.2}");
    }
    let (symbol, decimals) = match code.as_str() {
        "USD" => ("$", 2),
        "EUR" => ("€", 2),
        "GBP" => ("£", 2),
        "JPY" => ("¥", 0),
        "KRW" => ("₩", 0),
        "INR" => ("₹", 2),
        "CAD" => ("CA$", 2),
        "AUD" => ("A$", 2),
        "NZD" => ("NZ$", 2),
        "MXN" => ("MX$", 2),
        "BRL" => ("R$", 2),
        "CNY" => ("CN¥", 2),
        "HKD" => ("HK$", 2),
        "ILS" => ("₪", 2),
        "VND" => ("₫", 0),
        "TWD" => ("NT$", 2),
        _ => ("", 2),
    };
    let negative = amount < 0.0;
    let fixed = format!("{:.*}", decimals, amount.abs());
    let (integer, fraction) = match fixed.split_once('.') {
        Some((integer, fraction)) => (integer.to_owned(), Some(fraction.to_owned())),
        None => (fixed.clone(), None),
    };
    let mut number = group_thousands(&integer);
    if let Some(fraction) = fraction {
        number.push('.');
        number.push_str(&fraction);
    }
    let sign = if negative { "-" } else { "" };
    if symbol.is_empty() {
        format!("{sign}{code}\u{a0}{number}")
    } else {
        format!("{sign}{symbol}{number}")
    }
}

/// The offering as the model reads it: packages, products, prices and savings per month.
pub fn offering_summary(o: &OfferingFacts) -> String {
    let prices = package_prices(o);
    let top = prices
        .iter()
        .map(|p| p.per_month.unwrap_or(0.0))
        .fold(f64::NEG_INFINITY, f64::max);
    let mut lines: Vec<String> = Vec::new();
    lines.push(match &o.offering {
        Some(offering) => format!(
            "The offering \"{}\" ({}) has these packages, in the developer's order:",
            offering.display_name, offering.lookup_key
        ),
        None => "The project has no offering yet, so the paywall uses standard package ids with sample prices (the developer binds real products later). Available packages:".to_owned(),
    });
    for (p, pr) in o.packages.iter().zip(prices.iter()) {
        let what = match &pr.duration {
            Some(duration) => format!(
                "subscription billed {}",
                period_words(duration).unwrap_or(duration)
            ),
            None => "one-time purchase (lifetime)".to_owned(),
        };
        let save = match pr.per_month {
            Some(per) if per != 0.0 && top > 0.0 && per < top => format!(
                ", {}% cheaper per month than the most expensive plan",
                super::color::js_round((1.0 - per / top) * 100.0)
            ),
            _ => String::new(),
        };
        let per = match pr.per_month {
            Some(per) if per != 0.0 && pr.duration.as_deref() != Some("P1M") => {
                format!(" ({} a month)", money(per, &pr.currency))
            }
            _ => String::new(),
        };
        let product = match &p.product {
            Some(product) => format!(
                "product {}{}, ",
                product.store_identifier,
                product
                    .name
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .map(|name| format!(" \"{name}\""))
                    .unwrap_or_default()
            ),
            None => String::new(),
        };
        lines.push(format!(
            "- {} \"{}\": {product}{what}, {}{}{per}{save}.",
            p.id,
            p.label,
            if pr.sample { "sample price " } else { "price " },
            money(pr.amount, &pr.currency)
        ));
    }
    lines.push("Trial lengths and intro offers are set in the stores, so they are not listed here: take them from the description.".to_owned());
    lines.join("\n")
}

// ---- 1. Reading the brief -------------------------------------------------------------------

pub struct Messages {
    pub system: String,
    pub user: String,
}

const BRIEF_SYSTEM: &str = "You read a developer's description of the paywall they want for their mobile app and write down exactly what they asked for, as JSON in the given schema. Do not design anything yet and do not add wishes they did not express.

Rules:
- plans.order: the packages to show, in the order the description gives (\"lead with yearly, monthly as the alternative\" = yearly then monthly). When it does not say, list the subscriptions from the longest period to the shortest, then lifetime; leave out packages that clearly do not fit the description (for \"a single plan\", only that plan).
- plans.selected: the plan the description leads with or highlights; otherwise the first of plans.order.
- plans.trial_packages and trial_days: only what the description says (\"7-day free trial on the yearly plan\" = the yearly package and 7). A trial mentioned without a plan applies to plans.selected.
- plans.missing: plans it asks for that no available package provides (e.g. \"lifetime\" when there is no lifetime package).
- benefits.count: the number it asks for (\"list 3 benefits\" = 3), else the number of benefits it names, else 0. benefits.named: the benefits it names, in its words.
- look: appearance dark for \"dark\", \"night\", \"black\", \"midnight\" looks; light for \"light\", \"white\", \"bright\", \"airy\"; gradient true for gradients, skies, sunsets, auroras, glows. colors: the colours named or clearly implied, as hex.
- locale: the language of the description (es_ES for Spanish, de_DE for German, fr_FR, it_IT, pt_BR, ja_JP, ko_KR, zh_Hans, nl_NL, ru_RU …) unless it asks for another language; en_US for English.
- extra_locales: further languages it asks for (\"also in German and Spanish\" = de_DE, es_ES).
- discount: only a discount the description itself states (\"50% off yearly\"); savings that follow from the prices are not a discount, so leave percent 0.
- facts: only numbers the developer states (ratings, user counts, awards).";

fn app_name_of(i: &DesignerInput) -> Option<String> {
    i.app_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| take_chars(name, 80))
}

pub fn brief_messages(i: &DesignerInput) -> Messages {
    let mut lines = vec![format!(
        "Description: {}",
        take_chars(i.prompt.trim(), PAYWALL_AI_MAX_PROMPT)
    )];
    if let Some(app) = app_name_of(i) {
        lines.push(format!("App name (from the form): {app}"));
    }
    if !i.brand_colors.is_empty() {
        lines.push(format!(
            "Brand colours (from the form): {}",
            i.brand_colors
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(locale) = i.locale.as_deref().filter(|l| !l.is_empty()) {
        lines.push(format!(
            "The paywall must be written in the locale {locale}."
        ));
    }
    if !i.locales.is_empty() {
        lines.push(format!("Also translate it into: {}.", i.locales.join(", ")));
    }
    // `filter((x) => x !== "")` also drops the blank separator line, as the TypeScript does.
    lines.push(offering_summary(&i.offering));
    Messages {
        system: BRIEF_SYSTEM.to_owned(),
        user: lines.join("\n"),
    }
}

// ---- 2. Designing ---------------------------------------------------------------------------

/// What each built-in icon shows, so the model picks by meaning (in the TypeScript's order).
pub const ICON_MEANINGS: &[(&str, &str)] = &[
    ("check", "done, included"),
    ("check_circle", "included, guaranteed"),
    ("x", "not included, close"),
    ("star", "favourite, premium, rating"),
    ("sparkles", "AI, magic, new, delight"),
    ("lock", "locked, privacy (never for access you get)"),
    ("unlock", "unlocked, full access today"),
    ("bell", "reminder, notification"),
    ("crown", "premium, pro, VIP"),
    ("shield", "safety, protection, parental control"),
    ("shield_check", "secure, private, verified"),
    ("zap", "fast, instant, energy"),
    ("heart", "love, health, care, support the team"),
    ("gift", "gift, bonus, free trial"),
    ("clock", "time, minutes a day, history"),
    ("calendar", "a day or date, billing day, plan"),
    ("calendar_check", "schedule done, streaks, trial end"),
    ("cloud", "cloud backup, storage"),
    ("infinity", "unlimited, lifetime, forever"),
    ("chart", "statistics, insights"),
    ("trending_up", "progress, growth, results"),
    ("users", "family, team, community, sharing"),
    ("user", "profile, personal"),
    ("download", "offline, downloads, export"),
    ("camera", "photos, camera"),
    ("music", "music, sounds, soundscapes"),
    ("book", "lessons, stories, reading, courses"),
    ("globe", "languages, travel, worldwide, web"),
    ("moon", "sleep, night, dark mode"),
    ("sun", "morning, energy, day"),
    ("flame", "streaks, burn, intensity, hot"),
    ("target", "goals, focus"),
    ("leaf", "calm, nature, mindfulness, healthy"),
    ("dumbbell", "workouts, strength, fitness"),
    ("mic", "voice, speaking, podcasts, recording"),
    ("image", "pictures, wallpapers, gallery"),
    ("wand", "magic edits, AI tools, presets"),
    ("percent", "discount, savings"),
    ("tag", "price, sale, deal"),
    ("no_ads", "no ads"),
    ("sync", "sync across devices"),
    ("devices", "phone, tablet and computer"),
    (
        "headphones",
        "audio, listening, sleep stories, guided sessions",
    ),
    ("trophy", "achievements, rewards, challenges"),
    ("credit_card", "payment, billing, the day you are charged"),
    ("chat", "conversation, speaking practice, chat, support"),
    ("pencil", "writing, notes, editing"),
    ("search", "search, find anything"),
    ("wind", "breathing, air, calm"),
    ("sliders", "adjustments, filters, settings, controls"),
    ("layers", "layers, templates, projects"),
    ("smile", "kids, fun, happiness"),
    ("file_text", "documents, notes, PDFs, export"),
    ("palette", "colours, themes, design, creativity"),
    ("rocket", "launch, boost, growth, speed"),
];

/// The icon list of the system prompt.
fn icon_meanings_line() -> String {
    ICON_MEANINGS
        .iter()
        .map(|(name, meaning)| format!("{name} ({meaning})"))
        .collect::<Vec<_>>()
        .join("; ")
}

const VARIABLES: &str = "Price variables (the device shows the customer's local price; never write prices or currency amounts as numbers):
- {{ product.price_per_period }} = the billed price with its period, \"$59.99/year\". The amount charged. {{ product.price_per_period_abbreviated }} = \"$59.99/yr\".
- {{ product.price }} = the billed price alone, \"$59.99\" (the lifetime price for a lifetime plan).
- {{ product.price_per_month }} / {{ product.price_per_week }} / {{ product.price_per_day }} = the price spread over a month/week/day, \"$4.99\". Only for \"just $4.99 a month\" lines, never as the amount charged.
- {{ product.period }} = \"year\", {{ product.periodly }} = \"yearly\", {{ product.period_with_unit }} = \"1 year\".
- {{ product.relative_discount }} = \"50%\": how much cheaper per month this plan is than the most expensive plan. Empty on the most expensive plan, so only use it on the cheaper plan (a yearly badge \"SAVE {{ product.relative_discount }}\").
- Free trial / intro offer: {{ product.offer_period_with_unit }} = \"7 days\", {{ product.offer_period_in_days }} = \"7\", {{ product.offer_price }} = the intro price, which is the word \"free\" for a free trial. They are empty when the selected plan has no trial, so they belong ONLY in trial wording: cta_trial, trial_subtitle, disclosure_trial and the trial timeline. Never use {{ product.offer_price }} for what is charged after the trial (\"starts at {{ product.offer_price }}\" is wrong; \"then {{ product.price_per_period }}\" is right).
- A text outside a plan card refers to the plan that is selected.";

pub fn design_system_prompt() -> String {
    format!(
        "You are a senior paywall designer for subscription apps. You design one mobile paywall that converts well and follows the developer's brief to the letter, and answer with JSON in the given schema. The JSON is compiled into a native paywall by FullRevenue: you choose the sections, their order, the copy, the icons and the theme; the layout, spacing and price formatting are done for you.

Follow the brief exactly: the plans in the brief's order, the brief's selected plan, the trial on the plans it names, its discount, exactly the number of benefits it asks for and the benefits it names (in that order), the app name in the copy (the title or subtitle), its look, and its language for every text.

Sections (each at most once; order lists them top to bottom and must include plans):
- hero: art icon_glow (a glowing icon, for calm, night, premium and dreamy looks), icon_tile (a coloured tile, for bold and productive looks), icon_plain or none; decoration stars for night, sleep and space looks, sparkles for magic and AI looks, else none. title: the main promise in 2 to 6 words, with the app name when known (\"Sleep deeper with Drift\"). subtitle: one short sentence or \"\". eyebrow: a 1 to 3 word label or \"\".
- benefits: 3 to 5 concrete benefits (or exactly the number asked), each with the icon that shows its meaning; title 2 to 5 words, description \"\" or up to 8 words. style list (default), cards (roomy, premium) or grid (2 columns, for 4 short benefits).
- trial_timeline: include it whenever a plan has a free trial. Three items: today (icon unlock or sparkles: \"Today\", what they get now), reminder (icon bell: e.g. \"Day 5\" or \"2 days before it ends\": we remind you), trial_end (icon credit_card or calendar: \"Day {{{{ product.offer_period_in_days }}}}\" or \"After {{{{ product.offer_period_with_unit }}}}\": \"You're charged {{{{ product.price_per_period }}}}. Cancel anytime before.\"). It shows only while the selected plan has a trial.
- social_proof: ONLY with ratings, user counts or reviews the developer gave (the brief's facts). Never invent them.
- countdown: only for limited-time offers.
- comparison: free versus paid, 3 to 5 short rows, only when asked or clearly useful.
- pages: 2 or 3 swipeable value pages, only when asked for an onboarding-style or multi-page paywall.
- note: one short extra line, rarely needed.
- plans: the brief's packages in order, selected = the brief's selected plan. title: the plan name in the paywall's language (Yearly, Monthly, Weekly, Lifetime …). subtitle: one short line, e.g. \"{{{{ product.price_per_month }}}}/month, billed yearly\" for yearly, \"Billed monthly, cancel anytime\" for monthly, \"Pay once, yours forever\" for lifetime. trial_subtitle: for a plan with the trial, \"{{{{ product.offer_period_with_unit }}}} free, then {{{{ product.price_per_period }}}}\"; else \"\". badge: on the plan that saves the most, \"SAVE {{{{ product.relative_discount }}}}\" (or the brief's discount, e.g. \"50% OFF\"); \"BEST VALUE\" or \"\" otherwise; never on the most expensive plan per month. layout list for 1 to 3 plans with subtitles; cards for 2 or 3 short plans side by side. The billed price is shown for you on every card.
- footer: cta \"Continue\" (or \"Subscribe\", \"Get Pro\" …), cta_trial when a plan has a trial (\"Start free trial\", \"Try 7 days free\"), reassurance \"No commitment, cancel anytime\" or \"\", disclosure \"{{{{ product.price_per_period }}}}. Renews automatically. Cancel anytime in Settings.\", disclosure_trial \"{{{{ product.offer_period_with_unit }}}} free, then {{{{ product.price_per_period }}}}. Cancel anytime in Settings.\", restore \"Restore purchases\". Translate them all when the paywall is not in English.

{VARIABLES}

Copy: short, concrete, warm; second person; no exclamation marks in a row; no claims about prices or savings the brief and the offering do not support; never invent ratings, user counts or awards. Titles at most about 40 characters, benefit titles about 30, descriptions about 60, buttons about 22.

Theme:
- One accent colour for buttons, selected plan and icons; everything else calm. Brand colours from the form win: the first is the accent, the second the background, the third the text.
- Every text must be readable: at least 4.5:1 contrast against what is behind it (text on background, on cards, and on_accent on the accent). Dark looks: appearance dark, near-black or deep coloured background, light text. Light looks: white or very light background, near-black text.
- Gradients: 2 or 3 colours of similar lightness (all dark or all light), angle 180 for top to bottom. A night sky: deep navy to indigo to violet (e.g. #070b1f, #141a3f, #2b1f55) with a soft lavender or gold accent and stars. A sunset: warm coral to peach. Use the look the brief asks for; plain white or near-black is a fine default.
- card: a surface slightly different from the background (on dark: a little lighter; on light: a light grey or tint). card_border: subtle.
- dark_mode: same for dark designs and strong brand looks; adapt for plain light designs.
- corners: round for friendly and calm apps, soft as the default, square for serious B2B tools.

Icons (use these names only): {icons}.

notes: up to two short notes for the developer about things only they can do, e.g. that the free trial must be set up on the yearly product in App Store Connect and Google Play for the timeline and trial wording to show, or that the offering has no lifetime package. Savings badges and prices fill in by themselves, so never write notes about them. [] when there is nothing to say.",
        icons = icon_meanings_line()
    )
}

pub fn design_user_message(i: &DesignerInput, brief: &PaywallBrief) -> String {
    let mut parts: Vec<String> = vec![format!(
        "Brief: {}",
        take_chars(i.prompt.trim(), PAYWALL_AI_MAX_PROMPT)
    )];
    parts.push(
        app_name_of(i)
            .map(|app| format!("App name: {app}"))
            .unwrap_or_default(),
    );
    parts.push(if i.brand_colors.is_empty() {
        String::new()
    } else {
        format!(
            "Brand colours (accent, background, text): {}",
            i.brand_colors
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    parts.push(String::new());
    parts.push(offering_summary(&i.offering));
    parts.push(String::new());
    parts.push(format!(
        "What the brief asks for (read from it, follow it): {}",
        serde_json::to_string(brief).unwrap_or_default()
    ));
    parts.push(format!("Write every text in {}.", brief.locale));
    if i.variation > 0 {
        parts.push(String::new());
        parts.push(format!("This is take {} on the same brief: keep everything the brief asks for, but choose a clearly different hero, headline, benefit wording, section order or theme than an obvious first take.", i.variation + 1));
    }
    if let Some(refine) = &i.refine {
        parts.push(String::new());
        parts.push(format!(
            "Start from this design and change only what the instruction asks; keep everything else the same:\n{}",
            serde_json::to_string(&refine.design).unwrap_or_default()
        ));
        parts.push(format!(
            "Instruction: {}",
            take_chars(&refine.instruction, 1000)
        ));
    }
    // Blank lines never repeat.
    let mut out: Vec<&str> = Vec::new();
    for (n, part) in parts.iter().enumerate() {
        if part.is_empty() && n > 0 && parts[n - 1].is_empty() {
            continue;
        }
        out.push(part);
    }
    out.join("\n")
}

/// The repair round: the previous design and what the checker found.
pub fn fix_user_message(base: &str, design: &PaywallDesign, issues: &[DesignIssue]) -> String {
    let list: Vec<String> = issues
        .iter()
        .enumerate()
        .map(|(n, issue)| format!("{}. {}", n + 1, issue.message))
        .collect();
    format!(
        "{base}\n\nYour previous design:\n{}\n\nThe checker found these problems. Fix every one of them, keep everything else as it was, and answer with the whole corrected design:\n{}",
        serde_json::to_string(design).unwrap_or_default(),
        list.join("\n")
    )
}

// ---- 3. Translating -------------------------------------------------------------------------

pub fn translate_messages(
    strings: &BTreeMap<String, String>,
    from: &str,
    to: &[String],
) -> Messages {
    let system = "You translate the texts of a mobile app paywall. Answer with JSON in the given schema: one entry per target locale, with every key translated. Keep each text short and natural for an app store audience in that language. Copy every {{ ... }} variable exactly as it is (never translate or change what is inside the braces) and keep Markdown such as **bold**.".to_owned();
    let texts: Vec<String> = strings
        .iter()
        .map(|(key, value)| {
            format!(
                "{key}: {}",
                serde_json::to_string(value).unwrap_or_default()
            )
        })
        .collect();
    let user = format!(
        "Source locale: {from}\nTarget locales: {}\nTexts (key: text):\n{}",
        to.join(", "),
        texts.join("\n")
    );
    Messages { system, user }
}
