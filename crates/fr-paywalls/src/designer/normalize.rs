//! Deterministic fixes applied to every design before it is checked (`designer/normalize.ts`): what
//! the brief or the form decides exactly does not need a model round. Plans follow the brief's
//! order, selection and trial plans (plans the model left out are added); the form's brand colours
//! are used as given; social proof without facts from the developer is removed; sections are
//! listed once.

use std::collections::{BTreeMap, BTreeSet};

use super::color::{clean_hex, luminance, mix};
use super::schema::{
    DesignBackground, DesignFooter, DesignPlanItem, PaywallBrief, PaywallDesign, SECTION_NAMES,
};
use crate::gallery::plan_label;

pub struct NormalizeInput<'a> {
    pub brief: Option<&'a PaywallBrief>,
    pub packages: &'a [String],
    pub brand_colors: &'a [String],
    pub locale: Option<&'a str>,
    /// One-time purchase packages: never a trial.
    pub lifetime: &'a BTreeSet<String>,
}

pub(crate) fn icon_ok(name: &str) -> bool {
    crate::icons::paywall_icon(name).is_some()
}

/// `[...new Set(list)]`.
pub(crate) fn unique(list: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    list.into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

pub fn default_footer() -> DesignFooter {
    DesignFooter {
        cta: "Continue".to_owned(),
        cta_trial: String::new(),
        reassurance: String::new(),
        disclosure: "{{ product.price_per_period }}. Renews automatically. Cancel anytime."
            .to_owned(),
        disclosure_trial: String::new(),
        restore: "Restore purchases".to_owned(),
    }
}

pub fn normalize_design(
    raw: &PaywallDesign,
    i: &NormalizeInput<'_>,
) -> (PaywallDesign, Vec<String>) {
    let mut d = raw.clone();
    let mut fixes: Vec<String> = Vec::new();
    d.plans.items.retain(|p| i.packages.contains(&p.package_id));
    d.notes = d
        .notes
        .into_iter()
        .filter(|n| !n.trim().is_empty())
        .take(3)
        .collect();
    if let Some(hero) = &mut d.hero
        && !icon_ok(&hero.icon)
    {
        hero.icon = "sparkles".to_owned();
    }
    if let Some(benefits) = &mut d.benefits {
        for item in &mut benefits.items {
            if !icon_ok(&item.icon) {
                item.icon = "check_circle".to_owned();
            }
        }
    }
    if let Some(timeline) = &mut d.trial_timeline {
        for item in &mut timeline.items {
            if !icon_ok(&item.icon) {
                item.icon = match item.moment.as_str() {
                    "reminder" => "bell",
                    "trial_end" => "credit_card",
                    _ => "unlock",
                }
                .to_owned();
            }
        }
    }
    if let Some(pages) = &mut d.pages {
        for page in &mut pages.pages {
            if !icon_ok(&page.icon) {
                page.icon = "sparkles".to_owned();
            }
        }
    }

    if let Some(b) = i.brief {
        let want: Vec<String> = b
            .plans
            .order
            .iter()
            .filter(|p| i.packages.contains(p))
            .cloned()
            .collect();
        if !want.is_empty() {
            let mut have: BTreeMap<String, DesignPlanItem> = d
                .plans
                .items
                .iter()
                .map(|p| (p.package_id.clone(), p.clone()))
                .collect();
            let missing: Vec<String> = want
                .iter()
                .filter(|p| !have.contains_key(*p))
                .cloned()
                .collect();
            // A plan the brief asks for always shows, even when the model left it out.
            for p in &missing {
                have.insert(
                    p.clone(),
                    DesignPlanItem {
                        package_id: p.clone(),
                        title: plan_label(p),
                        subtitle: if i.lifetime.contains(p) {
                            "Pay once, yours forever".to_owned()
                        } else {
                            "{{ product.price_per_period }}".to_owned()
                        },
                        trial_subtitle: String::new(),
                        badge: String::new(),
                        trial: false,
                    },
                );
            }
            if !missing.is_empty() {
                fixes.push("Added the plans the brief asks for.".to_owned());
            }
            let ordered: Vec<DesignPlanItem> =
                want.iter().filter_map(|p| have.get(p).cloned()).collect();
            let ids = |items: &[DesignPlanItem]| {
                items
                    .iter()
                    .map(|p| p.package_id.clone())
                    .collect::<Vec<_>>()
            };
            if ids(&ordered) != ids(&d.plans.items) {
                if d.plans.items.iter().any(|p| !want.contains(&p.package_id)) {
                    fixes.push("Removed plans the brief does not ask for.".to_owned());
                }
                if missing.is_empty() && (ordered.len() > 1 || d.plans.items.len() > 1) {
                    fixes.push("Put the plans in the brief's order.".to_owned());
                }
                d.plans.items = ordered;
            }
        }
        if !b.plans.selected.is_empty()
            && d.plans
                .items
                .iter()
                .any(|p| p.package_id == b.plans.selected)
            && d.plans.selected != b.plans.selected
        {
            d.plans.selected = b.plans.selected.clone();
            fixes.push("Selected the plan the brief highlights.".to_owned());
        }
        for p in &mut d.plans.items {
            let t = b.plans.trial_packages.contains(&p.package_id)
                && !i.lifetime.contains(&p.package_id);
            if p.trial != t {
                p.trial = t;
                fixes.push("Marked the free trial on the plans the brief names.".to_owned());
            }
            if !t && !p.trial_subtitle.trim().is_empty() {
                p.trial_subtitle = String::new();
            }
        }
        if d.social_proof.is_some() && b.facts.is_empty() {
            d.social_proof = None;
            fixes.push(
                "Removed social proof: the brief gives no ratings or reviews to quote.".to_owned(),
            );
        }
        if b.benefits.count > 0
            && let Some(benefits) = &mut d.benefits
            && benefits.items.len() as i64 > b.benefits.count
        {
            benefits.items.truncate(b.benefits.count as usize);
            fixes.push(format!(
                "Kept the {} benefits the brief asks for.",
                b.benefits.count
            ));
        }
        let locale = i
            .locale
            .filter(|l| !l.is_empty())
            .unwrap_or(b.locale.as_str());
        if !locale.is_empty() {
            d.locale = locale.to_owned();
        }
    }
    if !d
        .plans
        .items
        .iter()
        .any(|p| p.package_id == d.plans.selected)
        && let Some(first) = d.plans.items.first()
    {
        d.plans.selected = first.package_id.clone();
    }

    // The form's brand colours are not a suggestion.
    let brand: Vec<String> = i
        .brand_colors
        .iter()
        .map(|c| clean_hex(c, ""))
        .filter(|c| !c.is_empty())
        .collect();
    if !brand.is_empty() {
        let t = &mut d.theme;
        if let Some(accent) = brand.first()
            && t.accent.to_lowercase() != *accent
        {
            t.accent = accent.clone();
            t.on_accent = if luminance(accent) > 0.45 {
                "#111111"
            } else {
                "#ffffff"
            }
            .to_owned();
            fixes.push("Used your brand accent colour.".to_owned());
        }
        if let Some(background) = brand.get(1)
            && t.background
                .colors
                .first()
                .map(|c| c.to_lowercase())
                .unwrap_or_default()
                != *background
        {
            t.background = DesignBackground {
                style: "solid".to_owned(),
                colors: vec![background.clone()],
                angle: 180.0,
            };
            t.appearance = if luminance(background) < 0.2 {
                "dark"
            } else {
                "light"
            }
            .to_owned();
            let toward = if t.appearance == "dark" {
                "#ffffff"
            } else {
                "#000000"
            };
            t.card = mix(background, toward, 0.06);
            t.card_border = mix(background, toward, 0.16);
            fixes.push("Used your brand background colour.".to_owned());
        }
        if let Some(text) = brand.get(2)
            && t.text.to_lowercase() != *text
        {
            t.text = text.clone();
            fixes.push("Used your brand text colour.".to_owned());
        }
    }

    // Sections: listed once, only filled ones, plans always.
    let mut order: Vec<String> = Vec::new();
    for s in &d.order {
        if SECTION_NAMES.contains(&s.as_str()) && !order.contains(s) && d.has_section(s) {
            order.push(s.clone());
        }
    }
    if !order.iter().any(|s| s == "plans") {
        order.push("plans".to_owned());
    }
    d.order = order;
    (d, unique(fixes))
}
