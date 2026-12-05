//! The built-in icon set for paywall `icon` and `timeline` components: our own drawings on a
//! 24 × 24 grid, stroked 2px with round caps, ported from `packages/core/src/paywalls/icons.ts`.
//!
//! `icon_name` is the lenient name mapping the repair step uses (`packages/core/src/paywalls/repair.ts`):
//! the validator tests cover it, so it lives with the icon set. It resolves own icon names and the
//! alias table only — a model's `"constructor"` or `"__proto__"` can never reach an object prototype.

use std::sync::OnceLock;

use serde_json::Value;

use crate::json::{collapse_space_and_dashes, js_trim};

/// One built-in icon: its stable name, its human label and the SVG path data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaywallIcon {
    pub name: &'static str,
    pub label: &'static str,
    pub d: String,
}

/// `circle(cx, cy, r)`: a full circle as two arcs, the way the TypeScript set draws them.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    format!(
        "M{} {}a{} {} 0 1 0 {} 0a{} {} 0 1 0 {} 0",
        cx - r,
        cy,
        r,
        r,
        2.0 * r,
        r,
        r,
        -2.0 * r
    )
}

fn icon(name: &'static str, label: &'static str, d: String) -> PaywallIcon {
    PaywallIcon { name, label, d }
}

fn build() -> Vec<PaywallIcon> {
    vec![
        icon("check", "Check", "M5 12.5l4.5 4.5L19 7.5".to_owned()),
        icon(
            "check_circle",
            "Check in circle",
            format!("{}M8 12.5l3 3 5-6", circle(12.0, 12.0, 9.0)),
        ),
        icon("x", "Close", "M6 6l12 12M18 6L6 18".to_owned()),
        icon(
            "star",
            "Star",
            "M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z".to_owned(),
        ),
        icon(
            "sparkles",
            "Sparkles",
            "M11 3l1.8 4.7 4.7 1.8-4.7 1.8L11 16l-1.8-4.7L4.5 9.5l4.7-1.8zM18.5 14.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z".to_owned(),
        ),
        icon(
            "lock",
            "Lock",
            "M5.5 11h13v9.5h-13zM8.5 11V8a3.5 3.5 0 0 1 7 0v3".to_owned(),
        ),
        icon(
            "unlock",
            "Unlock",
            "M5.5 11h13v9.5h-13zM8.5 11V8a3.5 3.5 0 0 1 6.8-1.2".to_owned(),
        ),
        icon(
            "bell",
            "Bell",
            "M6 16v-5a6 6 0 0 1 12 0v5l1.5 2h-15zM10 21h4".to_owned(),
        ),
        icon(
            "crown",
            "Crown",
            "M4 18h16M4 18L3 7.5l5 4 4-6.5 4 6.5 5-4L20 18".to_owned(),
        ),
        icon(
            "shield",
            "Shield",
            "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6z".to_owned(),
        ),
        icon(
            "shield_check",
            "Shield with check",
            "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6zM9 12l2 2 4-4.5".to_owned(),
        ),
        icon(
            "zap",
            "Lightning",
            "M13 2.5L4.5 14H11l-1 7.5L18.5 10H12z".to_owned(),
        ),
        icon(
            "heart",
            "Heart",
            "M12 20s-7.5-4.6-7.5-10.2A4.2 4.2 0 0 1 12 7.2a4.2 4.2 0 0 1 7.5 2.6C19.5 15.4 12 20 12 20z".to_owned(),
        ),
        icon(
            "gift",
            "Gift",
            "M3.5 9.5h17v4h-17zM5 13.5h14v7H5zM12 9.5v11M12 9.5C10 5.5 6.5 5.5 6.5 7.8S9.5 9.5 12 9.5zM12 9.5c2-4 5.5-4 5.5-1.7S14.5 9.5 12 9.5z".to_owned(),
        ),
        icon(
            "clock",
            "Clock",
            format!("{}M12 7v5l3.5 2", circle(12.0, 12.0, 9.0)),
        ),
        icon("calendar", "Calendar", "M4 5.5h16v15H4zM4 10h16M8 3v4M16 3v4".to_owned()),
        icon(
            "calendar_check",
            "Calendar with check",
            "M4 5.5h16v15H4zM4 10h16M8 3v4M16 3v4M9 15l2 2 4-4".to_owned(),
        ),
        icon(
            "cloud",
            "Cloud",
            "M7 18.5a4.5 4.5 0 0 1-.6-9A6 6 0 0 1 17.8 9a4.8 4.8 0 0 1-.3 9.5z".to_owned(),
        ),
        icon(
            "infinity",
            "Infinity",
            "M12 12c-2-2.7-3.6-4-5.5-4a4 4 0 0 0 0 8c1.9 0 3.5-1.3 5.5-4zm0 0c2 2.7 3.6 4 5.5 4a4 4 0 0 0 0-8c-1.9 0-3.5 1.3-5.5 4z".to_owned(),
        ),
        icon("chart", "Bar chart", "M4 20h16M7 16v-4M12 16V7.5M17 16v-6.5".to_owned()),
        icon("trending_up", "Trending up", "M3 17l6-6 4 4 8-8M15 7h6v6".to_owned()),
        icon(
            "users",
            "People",
            format!(
                "{}M2.5 20c.8-3.5 3.4-5.5 6.5-5.5s5.7 2 6.5 5.5M16 4.6a3.5 3.5 0 0 1 0 6.8M18 14.8c1.8.8 3 2.6 3.5 5.2",
                circle(9.0, 8.0, 3.5)
            ),
        ),
        icon(
            "user",
            "Person",
            format!(
                "{}M4 21c1-4 4.2-6.5 8-6.5s7 2.5 8 6.5",
                circle(12.0, 8.0, 4.0)
            ),
        ),
        icon("download", "Download", "M12 4v11M7 10l5 5 5-5M5 20h14".to_owned()),
        icon(
            "camera",
            "Camera",
            format!(
                "M3.5 8h4l2-3h5l2 3h4v12h-17z{}",
                circle(12.0, 13.5, 3.5)
            ),
        ),
        icon(
            "music",
            "Music",
            format!(
                "M9 18V5.5l11-2V16{}{}",
                circle(6.5, 18.0, 2.5),
                circle(17.5, 16.0, 2.5)
            ),
        ),
        icon(
            "book",
            "Book",
            "M4 19.5V5a2 2 0 0 1 2-2h14v15H6a2 2 0 0 0-2 2 2 2 0 0 0 2 2h14".to_owned(),
        ),
        icon(
            "globe",
            "Globe",
            format!(
                "{}M3 12h18M12 3c2.6 2.5 2.6 15.5 0 18M12 3c-2.6 2.5-2.6 15.5 0 18",
                circle(12.0, 12.0, 9.0)
            ),
        ),
        icon(
            "moon",
            "Moon",
            "M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z".to_owned(),
        ),
        icon(
            "sun",
            "Sun",
            format!(
                "{}M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4",
                circle(12.0, 12.0, 4.0)
            ),
        ),
        icon(
            "flame",
            "Flame",
            "M12 21c-3.9 0-7-2.7-7-6.5 0-4 3.5-6 4-10 2.5 1.5 4 4 4 6.5 1-1 1.5-2 1.5-3.5 2 1.5 3.5 4 3.5 7 0 3.8-2.6 6.5-6 6.5z".to_owned(),
        ),
        icon(
            "target",
            "Target",
            format!(
                "{}{}{}",
                circle(12.0, 12.0, 9.0),
                circle(12.0, 12.0, 5.0),
                circle(12.0, 12.0, 1.0)
            ),
        ),
        icon("leaf", "Leaf", "M5 19C5 10 10 5 20 4c-1 10-6 15-15 15zM5 19l7.5-7.5".to_owned()),
        icon(
            "dumbbell",
            "Dumbbell",
            "M2.5 12h19M5.5 8.5v7M8.5 6.5v11M15.5 6.5v11M18.5 8.5v7".to_owned(),
        ),
        icon(
            "mic",
            "Microphone",
            "M9 5.5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zM5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3".to_owned(),
        ),
        icon(
            "image",
            "Image",
            format!(
                "M3.5 5h17v14h-17zM3.5 16l5-5 4 4 3-3 5 5{}",
                circle(15.5, 9.0, 1.5)
            ),
        ),
        icon(
            "wand",
            "Magic wand",
            "M4 20L15 9M13 7l4 4M18 2.5v3.5M16.25 4.25h3.5M21 8.5v2M20 9.5h2".to_owned(),
        ),
        icon(
            "percent",
            "Percent",
            format!(
                "M19 5L5 19{}{}",
                circle(7.0, 7.0, 2.5),
                circle(17.0, 17.0, 2.5)
            ),
        ),
        icon(
            "tag",
            "Tag",
            format!("M3 12V3.5h8.5L21 13l-8 8z{}", circle(7.5, 8.0, 1.5)),
        ),
        icon(
            "no_ads",
            "No ads",
            format!("{}M5.6 5.6l12.8 12.8", circle(12.0, 12.0, 9.0)),
        ),
        icon(
            "sync",
            "Sync",
            "M20 12a8 8 0 0 1-14 5.3M4 12a8 8 0 0 1 14-5.3M18 3v4h-4M6 21v-4h4".to_owned(),
        ),
        icon("devices", "Devices", "M7 3h10v18H7zM11 18h2".to_owned()),
        icon(
            "headphones",
            "Headphones",
            "M4 18v-5a8 8 0 0 1 16 0v5M4 15h3v6H4zM17 15h3v6h-3z".to_owned(),
        ),
        icon(
            "trophy",
            "Trophy",
            "M8 4h8v5a4 4 0 0 1-8 0zM8 6H4.5a3.5 3.5 0 0 0 4 4M16 6h3.5a3.5 3.5 0 0 1-4 4M12 13v4M9 21h6M9.5 17h5v4h-5z".to_owned(),
        ),
        icon(
            "credit_card",
            "Credit card",
            "M3 6h18v12.5H3zM3 10.5h18M6.5 15h4".to_owned(),
        ),
        icon(
            "chat",
            "Chat bubble",
            "M4 5h16v11H10.5L6 19.5V16H4z".to_owned(),
        ),
        icon(
            "pencil",
            "Pencil",
            "M4 20l1.2-4.6L15.6 5a2.1 2.1 0 0 1 3 3L8.2 18.8zM13.6 7l3 3".to_owned(),
        ),
        icon(
            "search",
            "Search",
            format!("{}M15.3 15.3L20 20", circle(10.5, 10.5, 6.5)),
        ),
        icon(
            "wind",
            "Wind",
            "M3 8.5h10a2.5 2.5 0 1 0-2.5-2.5M3 12.5h15.5a2.5 2.5 0 1 1-2.5 2.5M3 16.5h7".to_owned(),
        ),
        icon(
            "sliders",
            "Sliders",
            format!(
                "M4 7h9M17 7h3M4 17h3M11 17h9{}{}",
                circle(15.0, 7.0, 2.0),
                circle(9.0, 17.0, 2.0)
            ),
        ),
        icon(
            "layers",
            "Layers",
            "M12 3.5l8.5 4.5-8.5 4.5L3.5 8zM3.5 12.5L12 17l8.5-4.5M3.5 16.5L12 21l8.5-4.5".to_owned(),
        ),
        icon(
            "smile",
            "Smile",
            format!("{}M8.5 14.5a4.5 4.5 0 0 0 7 0M9 9.5v.5M15 9.5v.5", circle(12.0, 12.0, 9.0)),
        ),
        icon(
            "file_text",
            "Document",
            "M6 3h8.5L18 6.5V21H6zM14 3v4h4M9 12h6M9 16h6".to_owned(),
        ),
        icon(
            "palette",
            "Palette",
            format!(
                "M12 3a9 9 0 0 0 0 18c1.1 0 1.8-.8 1.8-1.7 0-1.2-1-1.5-1-2.6 0-1 .8-1.7 1.8-1.7H17a4 4 0 0 0 4-4C21 6.6 17 3 12 3z{}{}{}",
                circle(7.5, 11.0, 1.0),
                circle(10.0, 7.0, 1.0),
                circle(15.0, 7.5, 1.0)
            ),
        ),
        icon(
            "rocket",
            "Rocket",
            "M9 15l-2.5-2.5C8 7.5 12 4 19.5 4 19.5 11.5 16 15.5 11.5 17zM6.5 12.5H3.5l2.5-3.5h4M11.5 17v3l3.5-2.5V14M6 18l-2 2".to_owned(),
        ),
    ]
}

static ICONS: OnceLock<Vec<PaywallIcon>> = OnceLock::new();

/// Every built-in icon, in the order the set was drawn (partial name matching keeps that order).
pub fn paywall_icons() -> &'static [PaywallIcon] {
    ICONS.get_or_init(build)
}

/// Look an icon up by its exact name.
pub fn paywall_icon(name: &str) -> Option<&'static PaywallIcon> {
    paywall_icons().iter().find(|icon| icon.name == name)
}

/// The SVG for an icon, `color` stroke on a transparent ground, or `None` for an unknown name.
pub fn paywall_icon_svg(name: &str, color: &str, px: u32) -> Option<String> {
    let icon = paywall_icon(name)?;
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{px}\" height=\"{px}\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{}\"/></svg>",
        icon.d
    ))
}

/// Name aliases a model answer may use (`lock-open`, `sleep`, `no-ads`…).
const ICON_ALIASES: &[(&str, &str)] = &[
    ("checkmark", "check"),
    ("tick", "check"),
    ("check-circle", "check_circle"),
    ("checkcircle", "check_circle"),
    ("close", "x"),
    ("cross", "x"),
    ("x-mark", "x"),
    ("sparkle", "sparkles"),
    ("magic", "wand"),
    ("lock-open", "unlock"),
    ("notification", "bell"),
    ("premium", "crown"),
    ("pro", "crown"),
    ("security", "shield"),
    ("privacy", "shield"),
    ("bolt", "zap"),
    ("lightning", "zap"),
    ("fast", "zap"),
    ("love", "heart"),
    ("present", "gift"),
    ("time", "clock"),
    ("timer", "clock"),
    ("date", "calendar"),
    ("backup", "cloud"),
    ("unlimited", "infinity"),
    ("stats", "chart"),
    ("analytics", "chart"),
    ("growth", "trending_up"),
    ("people", "users"),
    ("team", "users"),
    ("community", "users"),
    ("person", "user"),
    ("offline", "download"),
    ("photo", "camera"),
    ("photos", "camera"),
    ("audio", "music"),
    ("sound", "music"),
    ("learn", "book"),
    ("language", "globe"),
    ("world", "globe"),
    ("night", "moon"),
    ("sleep", "moon"),
    ("day", "sun"),
    ("streak", "flame"),
    ("fire", "flame"),
    ("goal", "target"),
    ("focus", "target"),
    ("nature", "leaf"),
    ("calm", "leaf"),
    ("meditation", "leaf"),
    ("workout", "dumbbell"),
    ("fitness", "dumbbell"),
    ("gym", "dumbbell"),
    ("voice", "mic"),
    ("picture", "image"),
    ("discount", "percent"),
    ("sale", "tag"),
    ("price", "tag"),
    ("ads", "no_ads"),
    ("no-ads", "no_ads"),
    ("noads", "no_ads"),
    ("ad-free", "no_ads"),
    ("sync", "sync"),
    ("devices", "devices"),
    ("phone", "devices"),
    ("listen", "headphones"),
    ("award", "trophy"),
    ("achievement", "trophy"),
];

fn alias(name: &str) -> Option<&'static str> {
    ICON_ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, icon)| *icon)
}

fn strip_extension(name: &str) -> &str {
    for extension in [".png", ".svg", ".heic", ".webp"] {
        if let Some(stem) = name.strip_suffix(extension) {
            return stem;
        }
    }
    name
}

/// The closest built-in icon name: exact, then an alias, then a partial match, else `check`.
/// Own names only: `constructor` and `__proto__` never resolve to a prototype member.
pub fn icon_name(value: &Value) -> String {
    let name = match value.as_str() {
        Some(text) => {
            let lower = js_trim(text).to_lowercase();
            let stem = strip_extension(&lower);
            collapse_space_and_dashes(stem)
        }
        None => String::new(),
    };
    if paywall_icons().iter().any(|icon| icon.name == name) {
        return name;
    }
    let dashed = name.replace('_', "-");
    let joined = name.replace('_', "");
    if let Some(found) = alias(&name)
        .or_else(|| alias(&dashed))
        .or_else(|| alias(&joined))
    {
        return found.to_owned();
    }
    if let Some(icon) = paywall_icons().iter().find(|icon| {
        !name.is_empty() && (name.contains(icon.name) || icon.name.contains(name.as_str()))
    }) {
        return icon.name.to_owned();
    }
    "check".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_every_icon_as_svg() {
        assert!(paywall_icons().len() >= 40);
        for icon in paywall_icons() {
            let svg = paywall_icon_svg(icon.name, "#ffffff", 96).expect("icon exists");
            assert!(svg.starts_with("<svg"));
            assert!(svg.contains("<path d=\"M"), "{}", icon.name);
        }
        assert!(paywall_icon_svg("nope", "#ffffff", 96).is_none());
    }

    #[test]
    fn circle_arcs_match_the_typescript_drawings() {
        assert_eq!(
            circle(12.0, 12.0, 9.0),
            "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0"
        );
        assert_eq!(
            circle(9.0, 8.0, 3.5),
            "M5.5 8a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0 -7 0"
        );
    }
}
