//! Compiles a [`PaywallDesign`] into the components JSON the SDKs render (`designer/compile.ts`).
//! The model picks sections, copy, icons and colours; this file owns the layout, the price on every
//! plan card, the free-trial switches (`intro_offer` overrides) and readable colours: every text
//! colour is moved until it reaches 4.5:1 against what is behind it, in light and in dark mode.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::color::{
    clean_hex, is_dark, js_round, luminance, mix, readable, with_alpha, worst_contrast,
};
use super::normalize::icon_ok;
use super::schema::{DesignPlanItem, PaywallDesign};
use crate::build::{
    CarouselOptions, DocBuilder, IconOptions, Json, PurchaseMethod, StackOptions, TextOptions,
    color_bg, fill, fit, fixed, pad, pad2, pad3, pill, rounded, scheme, sz, zero,
};

pub struct CompileOptions<'a> {
    /// `{origin}/assets/icons`.
    pub icon_base_url: &'a str,
    /// Countdown end dates are counted from this time (ms since the epoch).
    pub now_ms: i64,
    /// Free trial length for the preview of plans marked `trial` (days). Default 7.
    pub trial_days: i64,
    /// One-time purchase packages: no period wording and no trial.
    pub lifetime: &'a BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub doc: Value,
    pub name: String,
    /// What the compiler changed, for the developer.
    pub fixes: Vec<String>,
    /// Plans with a free trial and its length (ISO 8601).
    pub preview_trials: BTreeMap<String, String>,
}

/// One colour scheme of the paywall (light or dark), already made readable.
#[derive(Debug, Clone)]
struct Pal {
    bg: Vec<String>,
    base: String,
    fg: String,
    muted: String,
    accent: String,
    on_accent: String,
    accent_text: String,
    icon: String,
    card: String,
    border: String,
    sel_bg: String,
    tint: String,
    tint_icon: String,
    line: String,
    star: String,
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Base,
    Fg,
    Muted,
    Accent,
    OnAccent,
    AccentText,
    Icon,
    Card,
    Border,
    SelBg,
    Tint,
    TintIcon,
    Line,
    Star,
}

impl Pal {
    fn get(&self, role: Role) -> &str {
        match role {
            Role::Base => &self.base,
            Role::Fg => &self.fg,
            Role::Muted => &self.muted,
            Role::Accent => &self.accent,
            Role::OnAccent => &self.on_accent,
            Role::AccentText => &self.accent_text,
            Role::Icon => &self.icon,
            Role::Card => &self.card,
            Role::Border => &self.border,
            Role::SelBg => &self.sel_bg,
            Role::Tint => &self.tint,
            Role::TintIcon => &self.tint_icon,
            Role::Line => &self.line,
            Role::Star => &self.star,
        }
    }
}

fn icon_or(name: &str, fallback: &str) -> String {
    if icon_ok(name) {
        name.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn radius(corners: &str) -> f64 {
    match corners {
        "square" => 6.0,
        "round" => 18.0,
        _ => 12.0,
    }
}

fn add_fix(fixes: &mut Vec<String>, fix: String) {
    if !fixes.contains(&fix) {
        fixes.push(fix);
    }
}

fn palette(d: &PaywallDesign, dark: bool, fixes: &mut Vec<String>) -> Pal {
    let t = &d.theme;
    let same = t.dark_mode == "same" || t.appearance == "dark";
    let stops: Vec<String> = t
        .background
        .colors
        .iter()
        .map(|c| clean_hex(c, ""))
        .filter(|c| !c.is_empty())
        .take(3)
        .collect();
    let dark_look = t.appearance == "dark";
    let mut bg = if stops.is_empty() {
        vec![if dark_look { "#0b0b0f" } else { "#ffffff" }.to_owned()]
    } else if t.background.style == "solid" {
        vec![stops[0].clone()]
    } else {
        stops
    };
    let mut accent = clean_hex(&t.accent, if dark_look { "#ffffff" } else { "#111111" });
    let mut fg = clean_hex(&t.text, if dark_look { "#ffffff" } else { "#111111" });
    let mut muted = clean_hex(&t.secondary_text, &mix(&fg, &bg[0], 0.4));
    let mut card = clean_hex(&t.card, &mix(&fg, &bg[0], 0.94));
    let mut border = clean_hex(&t.card_border, &mix(&fg, &bg[0], 0.82));
    let mut on_accent = clean_hex(
        &t.on_accent,
        if is_dark(&accent) {
            "#ffffff"
        } else {
            "#111111"
        },
    );
    if dark && !same {
        // A dark version of a light design: near-black ground tinted with the accent, light text.
        let ground = mix("#0b0b0f", &accent, 0.06);
        bg = if bg.len() > 1 {
            (0..bg.len())
                .map(|i| mix(&ground, &accent, 0.04 * i as f64))
                .collect()
        } else {
            vec![ground]
        };
        fg = "#f5f5f7".to_owned();
        muted = "#a1a1aa".to_owned();
        card = mix("#1a1a1f", &accent, 0.05);
        border = "#2e2e35".to_owned();
        if luminance(&accent) < 0.06 {
            accent = "#f5f5f7".to_owned();
            on_accent = "#111111".to_owned();
        }
    }
    let base = bg[(bg.len() - 1) / 2].clone();
    let mut grounds = bg.clone();
    grounds.push(card.clone());
    let mut fix = |what: &str, from: &str, to: String| {
        if from != to {
            add_fix(
                fixes,
                format!(
                    "Adjusted the {what} colour{} so it reads at 4.5:1.",
                    if dark && !same { " in dark mode" } else { "" }
                ),
            );
        }
        to
    };
    fg = fix("text", &fg.clone(), readable(&fg, &grounds, 4.5));
    muted = fix(
        "secondary text",
        &muted.clone(),
        readable(&muted, &grounds, 4.5),
    );
    on_accent = fix(
        "button text",
        &on_accent.clone(),
        readable(&on_accent, std::slice::from_ref(&accent), 4.5),
    );
    // The selected plan: a tint of the accent on the card, kept light (or dark) enough for both texts.
    let mut sel_bg = mix(&accent, &card, if is_dark(&card) { 0.82 } else { 0.9 });
    let sel = std::slice::from_ref(&sel_bg).to_vec();
    if worst_contrast(&fg, &sel) < 4.5 || worst_contrast(&muted, &sel) < 4.5 {
        sel_bg = card.clone();
    }
    let tint = mix(&accent, &base, if is_dark(&base) { 0.8 } else { 0.86 });
    Pal {
        // Accent as text (eyebrows): only when it reads; icons need 3:1 (non-text contrast).
        accent_text: if worst_contrast(&accent, &bg) >= 4.5 {
            accent.clone()
        } else {
            fg.clone()
        },
        icon: if worst_contrast(&accent, &grounds) >= 3.0 {
            accent.clone()
        } else {
            fg.clone()
        },
        tint_icon: readable(&accent, std::slice::from_ref(&tint), 3.0),
        line: mix(&accent, &base, if is_dark(&base) { 0.55 } else { 0.6 }),
        star: readable(
            &if is_dark(&base) {
                mix("#fde68a", &accent, 0.3)
            } else {
                "#f59e0b".to_owned()
            },
            &bg,
            3.0,
        ),
        bg,
        base,
        fg,
        muted,
        accent,
        on_accent,
        card,
        border,
        sel_bg,
        tint,
    }
}

/// `new Date(ms).toISOString()` without milliseconds.
pub(crate) fn iso_seconds(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[derive(Default)]
struct TextO {
    size: f64,
    weight: Option<&'static str>,
    align: Option<&'static str>,
    width: Option<Json>,
}

fn t(size: f64) -> TextO {
    TextO {
        size,
        ..TextO::default()
    }
}

impl TextO {
    fn weight(mut self, weight: &'static str) -> Self {
        self.weight = Some(weight);
        self
    }
    fn align(mut self, align: &'static str) -> Self {
        self.align = Some(align);
        self
    }
    fn width(mut self, width: Json) -> Self {
        self.width = Some(width);
        self
    }
}

#[derive(Default)]
struct IcO {
    size: Option<f64>,
    bg: Option<Role>,
    rectangle: bool,
    padding: Option<Json>,
    margin: Option<Json>,
}

struct Compiler<'a> {
    b: DocBuilder,
    icons: String,
    fixes: Vec<String>,
    l: Pal,
    dk: Pal,
    r: f64,
    d: &'a PaywallDesign,
    o: &'a CompileOptions<'a>,
}

fn opt_dark(light: &str, dark: &str) -> Option<String> {
    (dark != light).then(|| dark.to_owned())
}

impl<'a> Compiler<'a> {
    fn new(d: &'a PaywallDesign, o: &'a CompileOptions<'a>) -> Self {
        let mut fixes = Vec::new();
        let l = palette(d, false, &mut fixes);
        let dk = palette(d, true, &mut fixes);
        Self {
            b: DocBuilder::with_seed(
                if d.locale.is_empty() {
                    "en_US"
                } else {
                    &d.locale
                },
                "a",
            ),
            icons: o.icon_base_url.trim_end_matches('/').to_owned(),
            fixes,
            l,
            dk,
            r: radius(&d.theme.corners),
            d,
            o,
        }
    }

    fn two(&self, role: Role) -> (String, String) {
        (self.l.get(role).to_owned(), self.dk.get(role).to_owned())
    }

    fn text_options(&self, role: Role, o: TextO) -> TextOptions {
        let (l, dk) = self.two(role);
        TextOptions {
            size: Some(o.size),
            weight: o.weight,
            align: o.align,
            width: o.width,
            color_dark: opt_dark(&l, &dk),
            color: Some(l),
            ..TextOptions::default()
        }
    }

    fn text(&mut self, v: &str, role: Role, o: TextO) -> Json {
        let options = self.text_options(role, o);
        self.b.text(v, options)
    }

    fn intro(&mut self, v: &str, trial: &str, role: Role, o: TextO) -> Json {
        if trial.trim().is_empty() || trial.trim() == v.trim() {
            return self.text(v, role, o);
        }
        let options = self.text_options(role, o);
        self.b.text_intro(v, trial, options)
    }

    fn ic(&mut self, name: &str, role: Role, o: IcO) -> Json {
        let (l, dk) = self.two(role);
        let mut c = self.b.icon(
            &self.icons.clone(),
            &icon_or(name, "check"),
            IconOptions {
                size: Some(o.size.unwrap_or(20.0)),
                color_dark: opt_dark(&l, &dk),
                color: Some(l),
                padding: o.padding,
                margin: o.margin,
                ..IconOptions::default()
            },
        );
        if let Some(bg) = o.bg {
            let (bl, bd) = self.two(bg);
            let corner = js_round(self.r * 0.7);
            let shape = if o.rectangle {
                json!({"type": "rectangle", "corners": {"top_leading": corner, "top_trailing": corner, "bottom_leading": corner, "bottom_trailing": corner}})
            } else {
                json!({"type": "circle"})
            };
            c["icon_background"] =
                json!({"color": scheme(&bl, opt_dark(&bl, &bd).as_deref()), "shape": shape});
        }
        c
    }

    fn bg_of(&self, role: Role) -> Json {
        let (l, dk) = self.two(role);
        color_bg(&l, opt_dark(&l, &dk).as_deref())
    }

    fn border(&self, role: Role, width: f64) -> Json {
        let (l, dk) = self.two(role);
        json!({"color": scheme(&l, opt_dark(&l, &dk).as_deref()), "width": width})
    }

    fn align(&self) -> &'static str {
        if self.d.hero.as_ref().is_some_and(|h| h.align == "leading") {
            "leading"
        } else {
            "center"
        }
    }

    fn stack(&mut self, components: Vec<Json>, o: StackOptions) -> Json {
        self.b.stack(components, o)
    }

    fn background(&self) -> Json {
        let t = &self.d.theme;
        let one = |p: &Pal| -> Json {
            if p.bg.len() == 1 {
                return json!({"type": "hex", "value": format!("{}ff", p.bg[0])});
            }
            let n = (p.bg.len() - 1) as f64;
            let points: Vec<Json> = p
                .bg
                .iter()
                .enumerate()
                .map(|(i, c)| json!({"color": format!("{c}ff"), "percent": js_round(i as f64 / n * 100.0) as i64}))
                .collect();
            if t.background.style == "radial_gradient" {
                json!({"type": "radial", "points": points})
            } else {
                let degrees = if t.background.angle.is_finite() {
                    js_round(t.background.angle)
                } else {
                    180.0
                };
                json!({"type": "linear", "degrees": degrees as i64, "points": points})
            }
        };
        let (l, dk) = (one(&self.l), one(&self.dk));
        let mut value = Map::new();
        value.insert("light".to_owned(), l.clone());
        if l != dk {
            value.insert("dark".to_owned(), dk);
        }
        json!({"type": "color", "value": value})
    }

    fn top_bar(&mut self) -> Option<Json> {
        if self.d.close_button == "none" {
            return None;
        }
        let icon = self.ic(
            "x",
            Role::Muted,
            IcO {
                size: Some(16.0),
                ..IcO::default()
            },
        );
        let inner = self.stack(
            vec![icon],
            StackOptions {
                size: Some(sz(fit(), fit())),
                padding: Some(pad(6.0)),
                ..StackOptions::default()
            },
        );
        let close = self
            .b
            .button(json!({"type": "navigate_back"}), inner, Some("Close"));
        Some(self.stack(
            vec![close],
            StackOptions {
                dir: "horizontal",
                distribution: Some(if self.d.close_button == "trailing" {
                    "end"
                } else {
                    "start"
                }),
                size: Some(sz(fill(), fit())),
                name: Some("Top bar".to_owned()),
                ..StackOptions::default()
            },
        ))
    }

    fn hero(&mut self) -> Vec<Json> {
        let Some(h) = self.d.hero.clone() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let al = self.align();
        if h.art == "icon_glow" {
            let (la, da) = self.two(Role::Accent);
            let radial = |c: &str| json!({"type": "radial", "points": [{"color": with_alpha(c, 0.42), "percent": 0}, {"color": with_alpha(c, 0.0), "percent": 70}]});
            let mut value = Map::new();
            value.insert("light".to_owned(), radial(&la));
            if la != da {
                value.insert("dark".to_owned(), radial(&da));
            }
            let glow = self.stack(
                Vec::new(),
                StackOptions {
                    size: Some(sz(fixed(156.0), fixed(156.0))),
                    shape: Some(pill()),
                    background: Some(json!({"type": "color", "value": value})),
                    ..StackOptions::default()
                },
            );
            let core = self.ic(
                &h.icon,
                Role::OnAccent,
                IcO {
                    size: Some(34.0),
                    bg: Some(Role::Accent),
                    padding: Some(pad(21.0)),
                    ..IcO::default()
                },
            );
            let mut layers = vec![glow, core];
            if h.decoration != "none" {
                let glyph = if h.decoration == "stars" {
                    "star"
                } else {
                    "sparkles"
                };
                let spots: [(&'static str, Json, f64); 6] = [
                    (
                        "top_leading",
                        json!({"top": 16, "leading": 34, "bottom": 0, "trailing": 0}),
                        13.0,
                    ),
                    (
                        "top_trailing",
                        json!({"top": 34, "trailing": 30, "bottom": 0, "leading": 0}),
                        10.0,
                    ),
                    (
                        "bottom_leading",
                        json!({"bottom": 24, "leading": 58, "top": 0, "trailing": 0}),
                        9.0,
                    ),
                    (
                        "top_trailing",
                        json!({"top": 6, "trailing": 84, "bottom": 0, "leading": 0}),
                        8.0,
                    ),
                    (
                        "bottom_trailing",
                        json!({"bottom": 14, "trailing": 52, "top": 0, "leading": 0}),
                        12.0,
                    ),
                    (
                        "top_leading",
                        json!({"top": 70, "leading": 12, "bottom": 0, "trailing": 0}),
                        7.0,
                    ),
                ];
                for (align, margin, size) in spots {
                    let star = self.ic(
                        glyph,
                        Role::Star,
                        IcO {
                            size: Some(size),
                            margin: Some(margin),
                            ..IcO::default()
                        },
                    );
                    let layer = self.stack(
                        vec![star],
                        StackOptions {
                            dir: "zlayer",
                            align: Some(align),
                            size: Some(sz(fill(), fill())),
                            ..StackOptions::default()
                        },
                    );
                    layers.push(layer);
                }
            }
            let art = self.stack(
                layers,
                StackOptions {
                    dir: "zlayer",
                    align: Some("center"),
                    size: Some(sz(fill(), fixed(156.0))),
                    name: Some("Hero art".to_owned()),
                    ..StackOptions::default()
                },
            );
            out.push(art);
        } else if h.art == "icon_tile" || h.art == "icon_plain" {
            let glyph = if h.art == "icon_tile" {
                self.ic(
                    &h.icon,
                    Role::OnAccent,
                    IcO {
                        size: Some(32.0),
                        bg: Some(Role::Accent),
                        rectangle: true,
                        padding: Some(pad(16.0)),
                        ..IcO::default()
                    },
                )
            } else {
                self.ic(
                    &h.icon,
                    Role::Icon,
                    IcO {
                        size: Some(44.0),
                        ..IcO::default()
                    },
                )
            };
            let wrapped = if al == "center" {
                self.stack(
                    vec![glyph],
                    StackOptions {
                        size: Some(sz(fill(), fit())),
                        ..StackOptions::default()
                    },
                )
            } else {
                self.stack(
                    vec![glyph],
                    StackOptions {
                        dir: "horizontal",
                        distribution: Some("start"),
                        size: Some(sz(fill(), fit())),
                        ..StackOptions::default()
                    },
                )
            };
            out.push(wrapped);
        }
        let mut words = Vec::new();
        if !h.eyebrow.trim().is_empty() {
            words.push(self.text(
                h.eyebrow.trim(),
                Role::AccentText,
                t(13.0).weight("bold").align(al),
            ));
        }
        let title = if h.title.trim().is_empty() {
            self.d.name.clone()
        } else {
            h.title.trim().to_owned()
        };
        let size = if h.title.encode_utf16().count() > 32 {
            26.0
        } else {
            30.0
        };
        words.push(self.text(&title, Role::Fg, t(size).weight("bold").align(al)));
        if !h.subtitle.trim().is_empty() {
            words.push(self.text(h.subtitle.trim(), Role::Muted, t(16.0).align(al)));
        }
        let headline = self.stack(
            words,
            StackOptions {
                spacing: Some(8.0),
                align: Some(al),
                size: Some(sz(fill(), fit())),
                name: Some("Headline".to_owned()),
                ..StackOptions::default()
            },
        );
        out.push(headline);
        out
    }

    fn heading(&mut self, v: &str) -> Vec<Json> {
        if v.trim().is_empty() {
            return Vec::new();
        }
        let al = self.align();
        vec![self.text(v.trim(), Role::Fg, t(19.0).weight("bold").align(al))]
    }

    fn badge_icon(&mut self, name: &str) -> Json {
        let rectangle = self.d.theme.corners != "round";
        self.ic(
            name,
            Role::TintIcon,
            IcO {
                size: Some(18.0),
                bg: Some(Role::Tint),
                rectangle,
                padding: Some(pad(8.0)),
                ..IcO::default()
            },
        )
    }

    fn benefit_words(&mut self, title: &str, description: &str, size: f64) -> Json {
        let mut parts = vec![self.text(
            title.trim(),
            Role::Fg,
            t(size).weight("semibold").align("leading"),
        )];
        if !description.trim().is_empty() {
            parts.push(self.text(
                description.trim(),
                Role::Muted,
                t(size - 2.0).align("leading"),
            ));
        }
        self.stack(
            parts,
            StackOptions {
                spacing: Some(2.0),
                align: Some("leading"),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        )
    }

    fn benefits(&mut self) -> Vec<Json> {
        let Some(x) = self.d.benefits.clone() else {
            return Vec::new();
        };
        if x.items.is_empty() {
            return Vec::new();
        }
        let body = if x.style == "grid" && x.items.len() >= 2 {
            let mut rows = Vec::new();
            for chunk in x.items.chunks(2) {
                let mut cells = Vec::new();
                for it in chunk {
                    let badge = self.badge_icon(&it.icon);
                    let words = self.benefit_words(&it.title, &it.description, 15.0);
                    let background = self.bg_of(Role::Card);
                    let r = self.r;
                    cells.push(self.stack(
                        vec![badge, words],
                        StackOptions {
                            spacing: Some(10.0),
                            align: Some("leading"),
                            padding: Some(pad(14.0)),
                            size: Some(sz(fill(), fill())),
                            background: Some(background),
                            shape: Some(rounded(r)),
                            ..StackOptions::default()
                        },
                    ));
                }
                rows.push(self.stack(
                    cells,
                    StackOptions {
                        dir: "horizontal",
                        spacing: Some(10.0),
                        align: Some("top"),
                        size: Some(sz(fill(), fit())),
                        ..StackOptions::default()
                    },
                ));
            }
            self.stack(
                rows,
                StackOptions {
                    spacing: Some(10.0),
                    size: Some(sz(fill(), fit())),
                    name: Some("Benefits".to_owned()),
                    ..StackOptions::default()
                },
            )
        } else {
            let cards = x.style == "cards";
            let mut items = Vec::new();
            for it in &x.items {
                let badge = self.badge_icon(&it.icon);
                let words = self.benefit_words(&it.title, &it.description, 16.0);
                let options = if cards {
                    StackOptions {
                        dir: "horizontal",
                        spacing: Some(12.0),
                        align: Some("center"),
                        padding: Some(pad(14.0)),
                        size: Some(sz(fill(), fit())),
                        background: Some(self.bg_of(Role::Card)),
                        shape: Some(rounded(self.r)),
                        ..StackOptions::default()
                    }
                } else {
                    StackOptions {
                        dir: "horizontal",
                        spacing: Some(14.0),
                        align: Some("center"),
                        size: Some(sz(fill(), fit())),
                        ..StackOptions::default()
                    }
                };
                items.push(self.stack(vec![badge, words], options));
            }
            let options = if cards {
                StackOptions {
                    spacing: Some(10.0),
                    size: Some(sz(fill(), fit())),
                    name: Some("Benefits".to_owned()),
                    ..StackOptions::default()
                }
            } else {
                StackOptions {
                    spacing: Some(14.0),
                    align: Some("leading"),
                    padding: Some(pad2(2.0, 4.0)),
                    size: Some(sz(fill(), fit())),
                    name: Some("Benefits".to_owned()),
                    ..StackOptions::default()
                }
            };
            self.stack(items, options)
        };
        if x.title.trim().is_empty() {
            return vec![body];
        }
        let mut parts = self.heading(&x.title);
        parts.push(body);
        vec![self.stack(
            parts,
            StackOptions {
                spacing: Some(12.0),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        )]
    }

    fn timeline(&mut self) -> Vec<Json> {
        let Some(x) = self.d.trial_timeline.clone() else {
            return Vec::new();
        };
        if x.items.is_empty() {
            return Vec::new();
        }
        let (ll, dl) = self.two(Role::Line);
        let id = self.b.id("l");
        let mut items = Vec::new();
        for it in &x.items {
            let title = self.text(
                it.title.trim(),
                Role::Fg,
                t(16.0).weight("semibold").align("leading"),
            );
            let description = if it.description.trim().is_empty() {
                None
            } else {
                Some(self.text(it.description.trim(), Role::Muted, t(14.0).align("leading")))
            };
            let icon = self.ic(
                &it.icon,
                Role::OnAccent,
                IcO {
                    size: Some(16.0),
                    bg: Some(Role::Accent),
                    padding: Some(pad(6.0)),
                    ..IcO::default()
                },
            );
            let mut item = Map::new();
            item.insert("title".to_owned(), title);
            if let Some(description) = description {
                item.insert("description".to_owned(), description);
            }
            item.insert("icon".to_owned(), icon);
            item.insert(
                "connector".to_owned(),
                json!({"width": 2, "color": scheme(&ll, opt_dark(&ll, &dl).as_deref()), "margin": pad2(4.0, 0.0)}),
            );
            items.push(Value::Object(item));
        }
        let tl = json!({
            "id": id, "type": "timeline", "icon_alignment": "title", "item_spacing": 18, "text_spacing": 3,
            "column_gutter": 14, "size": sz(fill(), fit()), "padding": zero(), "margin": zero(), "items": items,
        });
        // Only while the selected plan has a free trial: hidden otherwise.
        let mut parts = self.heading(&x.title);
        parts.push(tl);
        let mut stack = self.stack(
            parts,
            StackOptions {
                spacing: Some(14.0),
                size: Some(sz(fill(), fit())),
                name: Some("Trial timeline".to_owned()),
                overrides: Some(
                    json!([{"conditions": [{"type": "intro_offer"}], "properties": {"visible": true}}]),
                ),
                ..StackOptions::default()
            },
        );
        stack["visible"] = json!(false);
        vec![stack]
    }

    fn social_proof(&mut self) -> Vec<Json> {
        let Some(x) = self.d.social_proof.clone() else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        if x.rating > 0.0 {
            let full = js_round(x.rating).clamp(0.0, 5.0) as usize;
            let mut stars = Vec::new();
            for i in 0..5 {
                stars.push(self.ic(
                    "star",
                    if i < full { Role::Star } else { Role::Muted },
                    IcO {
                        size: Some(18.0),
                        ..IcO::default()
                    },
                ));
            }
            parts.push(self.stack(
                stars,
                StackOptions {
                    dir: "horizontal",
                    spacing: Some(4.0),
                    distribution: Some("center"),
                    size: Some(sz(fill(), fit())),
                    ..StackOptions::default()
                },
            ));
        }
        if !x.rating_label.trim().is_empty() {
            parts.push(self.text(x.rating_label.trim(), Role::Muted, t(13.0)));
        }
        if !x.quote.trim().is_empty() {
            let quote = x.quote.trim();
            let quote = quote
                .strip_prefix('"')
                .or_else(|| quote.strip_prefix('“'))
                .unwrap_or(quote);
            let quote = quote
                .strip_suffix('"')
                .or_else(|| quote.strip_suffix('”'))
                .unwrap_or(quote);
            let mut inner =
                vec![self.text(&format!("“{quote}”"), Role::Fg, t(15.0).weight("medium"))];
            if !x.author.trim().is_empty() {
                inner.push(self.text(x.author.trim(), Role::Muted, t(13.0)));
            }
            let background = self.bg_of(Role::Card);
            let r = self.r;
            parts.push(self.stack(
                inner,
                StackOptions {
                    spacing: Some(6.0),
                    padding: Some(pad2(14.0, 16.0)),
                    background: Some(background),
                    shape: Some(rounded(r)),
                    size: Some(sz(fill(), fit())),
                    ..StackOptions::default()
                },
            ));
        }
        if parts.is_empty() {
            return Vec::new();
        }
        vec![self.stack(
            parts,
            StackOptions {
                spacing: Some(8.0),
                size: Some(sz(fill(), fit())),
                name: Some("Social proof".to_owned()),
                ..StackOptions::default()
            },
        )]
    }

    fn countdown(&mut self) -> Vec<Json> {
        let Some(x) = self.d.countdown.clone() else {
            return Vec::new();
        };
        let hours = if x.hours == 0 { 48 } else { x.hours }.clamp(1, 24 * 30);
        let end = iso_seconds(self.o.now_ms + hours * 3_600_000);
        let mut boxes = Vec::new();
        for (n, v) in [
            "{{ count_hours_with_zero }}",
            "{{ count_minutes_with_zero }}",
            "{{ count_seconds_with_zero }}",
        ]
        .iter()
        .enumerate()
        {
            if n > 0 {
                boxes.push(self.text(":", Role::Muted, t(22.0).weight("bold").width(fit())));
            }
            let value = self.text(v, Role::Fg, t(24.0).weight("bold"));
            let background = self.bg_of(Role::Card);
            let r = self.r.min(12.0);
            boxes.push(self.stack(
                vec![value],
                StackOptions {
                    padding: Some(pad2(8.0, 4.0)),
                    size: Some(sz(fixed(58.0), fit())),
                    background: Some(background),
                    shape: Some(rounded(r)),
                    ..StackOptions::default()
                },
            ));
        }
        let clock = self.stack(
            boxes,
            StackOptions {
                dir: "horizontal",
                spacing: Some(6.0),
                distribution: Some("center"),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let counting = self.stack(
            vec![clock],
            StackOptions {
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let ended_text = if x.ended_text.trim().is_empty() {
            "This offer has ended".to_owned()
        } else {
            x.ended_text.trim().to_owned()
        };
        let ended_label = self.text(&ended_text, Role::Muted, t(15.0).weight("semibold"));
        let ended = self.stack(
            vec![ended_label],
            StackOptions {
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let cd = self.b.countdown(&end, counting, Some(ended), "hours");
        let mut parts = Vec::new();
        if !x.label.trim().is_empty() {
            parts.push(self.text(x.label.trim(), Role::AccentText, t(13.0).weight("bold")));
        }
        parts.push(cd);
        vec![self.stack(
            parts,
            StackOptions {
                spacing: Some(8.0),
                size: Some(sz(fill(), fit())),
                name: Some("Countdown".to_owned()),
                ..StackOptions::default()
            },
        )]
    }

    fn comparison_cell(&mut self, v: bool) -> Json {
        let icon = self.ic(
            if v { "check" } else { "x" },
            if v { Role::Icon } else { Role::Muted },
            IcO {
                size: Some(18.0),
                ..IcO::default()
            },
        );
        self.stack(
            vec![icon],
            StackOptions {
                size: Some(sz(fixed(56.0), fit())),
                ..StackOptions::default()
            },
        )
    }

    fn comparison(&mut self) -> Vec<Json> {
        let Some(x) = self.d.comparison.clone() else {
            return Vec::new();
        };
        if x.rows.is_empty() {
            return Vec::new();
        }
        let head_parts = vec![
            self.text("", Role::Muted, t(12.0)),
            self.text(
                x.free_label.trim(),
                Role::Muted,
                t(12.0).weight("semibold").width(fixed(56.0)),
            ),
            self.text(
                x.pro_label.trim(),
                Role::Fg,
                t(12.0).weight("bold").width(fixed(56.0)),
            ),
        ];
        let head = self.stack(
            head_parts,
            StackOptions {
                dir: "horizontal",
                spacing: Some(6.0),
                padding: Some(pad3(10.0, 14.0, 4.0)),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let mut all = vec![head];
        for r in &x.rows {
            let feature = self.text(r.feature.trim(), Role::Fg, t(15.0).align("leading"));
            let free = self.comparison_cell(r.free);
            let pro = self.comparison_cell(r.pro);
            all.push(self.stack(
                vec![feature, free, pro],
                StackOptions {
                    dir: "horizontal",
                    spacing: Some(6.0),
                    padding: Some(pad2(9.0, 14.0)),
                    size: Some(sz(fill(), fit())),
                    ..StackOptions::default()
                },
            ));
        }
        let background = self.bg_of(Role::Card);
        let r = self.r;
        vec![self.stack(
            all,
            StackOptions {
                size: Some(sz(fill(), fit())),
                padding: Some(pad3(0.0, 0.0, 6.0)),
                background: Some(background),
                shape: Some(rounded(r)),
                name: Some("Comparison".to_owned()),
                ..StackOptions::default()
            },
        )]
    }

    fn pages(&mut self) -> Vec<Json> {
        let Some(x) = self.d.pages.clone() else {
            return Vec::new();
        };
        if x.pages.is_empty() {
            return Vec::new();
        }
        let mut pages = Vec::new();
        for p in x.pages.iter().take(4) {
            let icon = self.ic(
                &p.icon,
                Role::OnAccent,
                IcO {
                    size: Some(32.0),
                    bg: Some(Role::Accent),
                    rectangle: true,
                    padding: Some(pad(16.0)),
                    ..IcO::default()
                },
            );
            let title = self.text(p.title.trim(), Role::Fg, t(22.0).weight("bold"));
            let body = self.text(p.body.trim(), Role::Muted, t(15.0));
            let background = self.bg_of(Role::Card);
            let r = self.r + 4.0;
            pages.push(self.stack(
                vec![icon, title, body],
                StackOptions {
                    spacing: Some(12.0),
                    padding: Some(pad2(24.0, 20.0)),
                    distribution: Some("center"),
                    size: Some(sz(fill(), fixed(260.0))),
                    background: Some(background),
                    shape: Some(rounded(r)),
                    ..StackOptions::default()
                },
            ));
        }
        let (ll, ld) = self.two(Role::Line);
        let (al, ad) = self.two(Role::Accent);
        let mut car = self.b.carousel(
            pages,
            CarouselOptions {
                spacing: Some(12.0),
                dot: Some(ll.clone()),
                dot_active: Some(al.clone()),
                ..CarouselOptions::default()
            },
        );
        if ld != ll || ad != al {
            car["page_control"]["default"]["color"] = scheme(&ll, Some(&ld));
            car["page_control"]["active"]["color"] = scheme(&al, Some(&ad));
        }
        vec![car]
    }

    fn note(&mut self) -> Vec<Json> {
        let text = self
            .d
            .note
            .as_ref()
            .map(|n| n.text.trim().to_owned())
            .unwrap_or_default();
        if text.is_empty() {
            return Vec::new();
        }
        let al = self.align();
        vec![self.text(&text, Role::Muted, t(14.0).align(al))]
    }

    fn plan(&mut self, p: &DesignPlanItem, selected: bool, cards: bool) -> Json {
        let life = self.o.lifetime.contains(&p.package_id);
        let price = if life {
            "{{ product.price }}"
        } else {
            "{{ product.price_per_period_abbreviated }}"
        };
        let badge = if p.badge.trim().is_empty() {
            None
        } else {
            let label = self.text(
                p.badge.trim(),
                Role::OnAccent,
                t(11.0).weight("bold").width(fit()),
            );
            let background = self.bg_of(Role::Accent);
            let stack = self.stack(
                vec![label],
                StackOptions {
                    size: Some(sz(fit(), fit())),
                    padding: Some(pad2(3.0, 9.0)),
                    background: Some(background),
                    shape: Some(pill()),
                    margin: Some(if cards {
                        zero()
                    } else {
                        json!({"top": 0, "bottom": 0, "leading": 0, "trailing": 14})
                    }),
                    ..StackOptions::default()
                },
            );
            Some(
                json!({"style": "overlay", "alignment": if cards { "top" } else { "top_trailing" }, "stack": stack}),
            )
        };
        let (la, da) = self.two(Role::Accent);
        let (ls, ds) = self.two(Role::SelBg);
        let selected_override = json!([{
            "conditions": [{"type": "selected"}],
            "properties": {
                "border": {"color": scheme(&la, opt_dark(&la, &da).as_deref()), "width": 2},
                "background": color_bg(&ls, opt_dark(&ls, &ds).as_deref()),
            },
        }]);
        let sub = p.subtitle.trim().to_owned();
        let has_sub = !sub.is_empty() || !p.trial_subtitle.trim().is_empty();
        if cards {
            let mut parts = vec![
                self.text(p.title.trim(), Role::Fg, t(15.0).weight("semibold")),
                self.text(price, Role::Fg, t(17.0).weight("bold")),
            ];
            if has_sub {
                parts.push(self.intro(&sub, &p.trial_subtitle, Role::Muted, t(12.0)));
            }
            let options = StackOptions {
                spacing: Some(4.0),
                padding: Some(pad3(
                    if p.badge.trim().is_empty() {
                        16.0
                    } else {
                        20.0
                    },
                    8.0,
                    14.0,
                )),
                distribution: Some("center"),
                size: Some(sz(fill(), fit())),
                background: Some(self.bg_of(Role::Card)),
                shape: Some(rounded(self.r)),
                border: Some(self.border(Role::Border, 1.5)),
                badge,
                overrides: Some(selected_override),
                ..StackOptions::default()
            };
            let stack = self.stack(parts, options);
            return self
                .b
                .pkg(&p.package_id, selected, stack, Some(p.title.trim()));
        }
        // The radio: an empty ring, filled with a check when the plan is selected.
        let mut check = self.ic(
            "check",
            Role::OnAccent,
            IcO {
                size: Some(14.0),
                ..IcO::default()
            },
        );
        check["visible"] = json!(false);
        check["overrides"] =
            json!([{"conditions": [{"type": "selected"}], "properties": {"visible": true}}]);
        let (lb, db) = self.two(Role::Border);
        let accent_border =
            json!({"color": scheme(&la, opt_dark(&la, &da).as_deref()), "width": 2});
        let radio = self.stack(
            vec![check],
            StackOptions {
                size: Some(sz(fixed(22.0), fixed(22.0))),
                shape: Some(pill()),
                border: Some(json!({"color": scheme(&lb, opt_dark(&lb, &db).as_deref()), "width": 2})),
                overrides: Some(json!([{
                    "conditions": [{"type": "selected"}],
                    "properties": {"background": color_bg(&la, opt_dark(&la, &da).as_deref()), "border": accent_border},
                }])),
                ..StackOptions::default()
            },
        );
        let mut left_parts = vec![self.text(
            p.title.trim(),
            Role::Fg,
            t(17.0).weight("semibold").align("leading"),
        )];
        if has_sub {
            left_parts.push(self.intro(
                &sub,
                &p.trial_subtitle,
                Role::Muted,
                t(13.0).align("leading"),
            ));
        }
        let left = self.stack(
            left_parts,
            StackOptions {
                spacing: Some(2.0),
                align: Some("leading"),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let price_text = self.text(
            price,
            Role::Fg,
            t(17.0).weight("bold").align("trailing").width(fit()),
        );
        let options = StackOptions {
            dir: "horizontal",
            spacing: Some(12.0),
            align: Some("center"),
            padding: Some(pad2(16.0, 14.0)),
            size: Some(sz(fill(), fit())),
            background: Some(self.bg_of(Role::Card)),
            shape: Some(rounded(self.r)),
            border: Some(self.border(Role::Border, 1.5)),
            badge,
            overrides: Some(selected_override),
            ..StackOptions::default()
        };
        let stack = self.stack(vec![radio, left, price_text], options);
        self.b
            .pkg(&p.package_id, selected, stack, Some(p.title.trim()))
    }

    fn plans(&mut self) -> Vec<Json> {
        let x = self.d.plans.clone();
        let mut seen = BTreeSet::new();
        let items: Vec<DesignPlanItem> = x
            .items
            .iter()
            .filter(|p| seen.insert(p.package_id.clone()))
            .cloned()
            .collect();
        if items.is_empty() {
            return Vec::new();
        }
        let sel = if items.iter().any(|p| p.package_id == x.selected) {
            x.selected.clone()
        } else {
            items[0].package_id.clone()
        };
        let cards = x.layout == "cards" && (2..=3).contains(&items.len());
        let mut packages = Vec::new();
        for p in &items {
            packages.push(self.plan(p, p.package_id == sel, cards));
        }
        let any_badge = items.iter().any(|p| !p.badge.trim().is_empty());
        let list = self.stack(
            packages,
            StackOptions {
                dir: if cards { "horizontal" } else { "vertical" },
                spacing: Some(if cards { 10.0 } else { 12.0 }),
                align: Some(if cards { "top" } else { "center" }),
                size: Some(sz(fill(), fit())),
                padding: Some(pad3(if any_badge { 8.0 } else { 0.0 }, 0.0, 0.0)),
                name: Some("Plans".to_owned()),
                ..StackOptions::default()
            },
        );
        if x.title.trim().is_empty() {
            return vec![list];
        }
        let mut parts = self.heading(&x.title);
        parts.push(list);
        vec![self.stack(
            parts,
            StackOptions {
                spacing: Some(12.0),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        )]
    }

    fn footer(&mut self) -> Json {
        let f = self.d.footer.clone();
        let cta_text = if f.cta.trim().is_empty() {
            "Continue".to_owned()
        } else {
            f.cta.trim().to_owned()
        };
        let label = self.intro(
            &cta_text,
            &f.cta_trial,
            Role::OnAccent,
            t(17.0).weight("semibold"),
        );
        let shape = if self.d.theme.corners == "round" {
            pill()
        } else {
            rounded(if self.d.theme.corners == "square" {
                8.0
            } else {
                14.0
            })
        };
        let background = self.bg_of(Role::Accent);
        let button_stack = self.stack(
            vec![label],
            StackOptions {
                padding: Some(pad2(16.0, 16.0)),
                background: Some(background),
                shape: Some(shape),
                size: Some(sz(fill(), fit())),
                ..StackOptions::default()
            },
        );
        let cta = self.b.purchase(button_stack, PurchaseMethod::InAppCheckout);
        let mut parts = vec![cta];
        if !f.reassurance.trim().is_empty() {
            parts.push(self.text(f.reassurance.trim(), Role::Muted, t(13.0)));
        }
        if !f.disclosure.trim().is_empty() || !f.disclosure_trial.trim().is_empty() {
            let main = if f.disclosure.trim().is_empty() {
                f.disclosure_trial.trim().to_owned()
            } else {
                f.disclosure.trim().to_owned()
            };
            parts.push(self.intro(&main, &f.disclosure_trial, Role::Muted, t(11.0)));
        }
        let restore_label = if f.restore.trim().is_empty() {
            "Restore purchases".to_owned()
        } else {
            f.restore.trim().to_owned()
        };
        let restore_text = self.text(&restore_label, Role::Muted, t(12.0).width(fit()));
        let restore_stack = self.stack(
            vec![restore_text],
            StackOptions {
                size: Some(sz(fit(), fit())),
                ..StackOptions::default()
            },
        );
        let restore = self.b.button(
            json!({"type": "restore_purchases"}),
            restore_stack,
            Some("Restore"),
        );
        parts.push(self.stack(
            vec![restore],
            StackOptions {
                dir: "horizontal",
                distribution: Some("center"),
                size: Some(sz(fill(), fit())),
                name: Some("Links".to_owned()),
                ..StackOptions::default()
            },
        ));
        let solid = self.l.bg.len() == 1;
        let background = solid.then(|| self.bg_of(Role::Base));
        let stack = self.stack(
            parts,
            StackOptions {
                spacing: Some(9.0),
                padding: Some(pad3(12.0, 20.0, 10.0)),
                background,
                name: Some("Footer".to_owned()),
                ..StackOptions::default()
            },
        );
        self.b.footer(stack)
    }

    fn section(&mut self, name: &str) -> Vec<Json> {
        match name {
            "hero" => self.hero(),
            "benefits" => self.benefits(),
            "trial_timeline" => self.timeline(),
            "social_proof" => self.social_proof(),
            "countdown" => self.countdown(),
            "comparison" => self.comparison(),
            "pages" => self.pages(),
            "note" => self.note(),
            "plans" => self.plans(),
            _ => Vec::new(),
        }
    }

    fn build(mut self) -> Compiled {
        let known = super::schema::SECTION_NAMES;
        let mut order: Vec<String> = Vec::new();
        for s in &self.d.order {
            if known.contains(&s.as_str()) && !order.contains(s) {
                order.push(s.clone());
            }
        }
        // Sections the design filled but left out of `order` go before the plans.
        for s in &known[..8] {
            if !order.iter().any(|o| o == s) && self.d.has_section(s) {
                let at = order
                    .iter()
                    .position(|o| o == "plans")
                    .unwrap_or(order.len());
                order.insert(at, (*s).to_owned());
                add_fix(
                    &mut self.fixes,
                    "Placed sections missing from the order above the plans.".to_owned(),
                );
            }
        }
        if !order.iter().any(|o| o == "plans") {
            order.push("plans".to_owned());
        }
        let top = self.top_bar();
        let has_top = top.is_some();
        let mut body: Vec<Json> = top.into_iter().collect();
        for s in &order {
            let parts = self.section(s);
            body.extend(parts);
        }
        let main = self.stack(
            body,
            StackOptions {
                spacing: Some(20.0),
                padding: Some(pad3(if has_top { 8.0 } else { 28.0 }, 20.0, 24.0)),
                size: Some(sz(fill(), fill())),
                distribution: Some("start"),
                scroll: true,
                name: Some("Content".to_owned()),
                ..StackOptions::default()
            },
        );
        let footer = self.footer();
        let background = self.background();
        let doc = self.b.doc(main, Some(footer), background);
        let trial = format!("P{}D", self.o.trial_days.max(1));
        let preview_trials = self
            .d
            .plans
            .items
            .iter()
            .filter(|p| p.trial && !self.o.lifetime.contains(&p.package_id))
            .map(|p| (p.package_id.clone(), trial.clone()))
            .collect();
        Compiled {
            doc,
            name: if self.d.name.trim().is_empty() {
                "AI paywall".to_owned()
            } else {
                self.d.name.trim().to_owned()
            },
            fixes: self.fixes,
            preview_trials,
        }
    }
}

pub fn compile_design(design: &PaywallDesign, o: &CompileOptions<'_>) -> Compiled {
    Compiler::new(design, o).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_seconds_formats_like_to_iso_string() {
        assert_eq!(iso_seconds(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_seconds(1_790_000_000_999), "2026-09-21T14:13:20Z");
    }
}
