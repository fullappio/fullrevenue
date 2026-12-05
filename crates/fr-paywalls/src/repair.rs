//! `repairPaywall`, ported from `packages/core/src/paywalls/repair.ts`.
//!
//! Repairs paywall components JSON into something the SDK decodes: a model's output, JSON pasted
//! into the editor, or an old draft. It accepts a lenient form of the schema (inline `text` instead
//! of `text_lid`, plain hex colours, `"fill"` sizes, numbers for padding, `direction` for stacks, a
//! short `{ components, footer }` document) and fills every required field with a default. The
//! result passes [`crate::validate_paywall`] when the input had at least one recognisable
//! component; `fixes` lists what was changed, for the user.
//!
//! Differences with the TypeScript that come from the runtime, not the logic:
//! - `serde_json` maps are sorted, so "the first package" of a document is found in sorted key
//!   order inside each component (the TypeScript walks insertion order). Packages sit in `stack` /
//!   `components`, so the order only differs for packages placed inside a stack's badge.
//! - A countdown date is read with the ISO 8601 forms of [`crate::validate`]; a date-time without an
//!   offset is UTC (the server's zone). The default end ("three days from now") uses
//!   [`RepairOptions::now`], since this crate has no clock.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use crate::build::{
    DocBuilder, Json, color_bg, fill, fit, fixed, hex8, image_urls, number, pad, pad2, pill,
    rounded, scheme, sz, zero,
};
use crate::icons::icon_name;
use crate::json::{js_in, js_trim};
use crate::validate::COMPONENT_TYPES;

type Obj = Map<String, Value>;

/// The colours a repair starts from (`RepairOptions.colors`).
#[derive(Debug, Clone, Default)]
pub struct RepairColors {
    pub background: Option<String>,
    pub text: Option<String>,
    pub accent: Option<String>,
}

/// `RepairOptions`.
#[derive(Debug, Clone, Default)]
pub struct RepairOptions {
    /// Package identifiers of the offering, in display order. Package components are bound to these.
    pub packages: Option<Vec<String>>,
    /// Base URL of the built-in icons (`{origin}/assets/icons`).
    pub icon_base_url: String,
    pub locale: Option<String>,
    pub colors: RepairColors,
    /// Milliseconds since the epoch: a countdown without a valid end date ends three days later.
    pub now: i64,
}

/// `Repaired`.
#[derive(Debug, Clone)]
pub struct Repaired {
    pub doc: Json,
    pub fixes: Vec<String>,
    pub name: Option<String>,
}

/// The component types the repair understands beyond the SDK's own (short forms for prompts and
/// pasted JSON): [`COMPONENT_TYPES`] plus these.
pub const LENIENT_TYPES: [&str; 3] = ["features", "packages", "spacer"];

// ---- JavaScript value helpers ----------------------------------------------------------------

fn obj(value: Option<&Value>) -> Option<&Obj> {
    value.and_then(Value::as_object)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// `a ?? b ?? …`: the first value that is neither absent nor null.
fn nn<'a>(x: &'a Obj, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .filter_map(|key| x.get(*key))
        .find(|value| !value.is_null())
}

/// JavaScript truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `Number(text)` for a trimmed, non-empty string.
fn js_number(text: &str) -> Option<f64> {
    let lower = text.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = lower.strip_prefix(prefix) {
            return i64::from_str_radix(digits, radix).ok().map(|n| n as f64);
        }
    }
    if lower.contains("inf") || lower.contains("nan") || lower.contains('_') {
        return None;
    }
    text.parse::<f64>().ok()
}

/// `num(x, d)`: a finite number, or a numeric string, else `d`.
fn num(value: Option<&Value>, default: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|n| n.is_finite()).unwrap_or(default),
        Some(Value::String(s)) => {
            let trimmed = js_trim(s);
            if trimmed.is_empty() {
                return default;
            }
            js_number(trimmed)
                .filter(|n| n.is_finite())
                .unwrap_or(default)
        }
        _ => default,
    }
}

/// `Math.round`.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `int(x, d)`.
fn int(value: Option<&Value>, default: f64) -> f64 {
    js_round(num(value, default))
}

/// `String(value)`.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn is_http(text: &str) -> bool {
    text.starts_with("http://") || text.starts_with("https://")
}

/// `/annual|year/i`, `/month/i`, …: a case-insensitive substring test.
fn has(text: &str, words: &[&str]) -> bool {
    let lower = text.to_lowercase();
    words.iter().any(|word| lower.contains(word))
}

fn into_obj(value: Value) -> Obj {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

// ---- Colours -----------------------------------------------------------------------------------

fn rgb(color: &str) -> [f64; 3] {
    let hex = hex8(color).unwrap_or_else(|| "#000000ff".to_owned());
    let body = &hex[1..7];
    [0, 2, 4].map(|i| f64::from(u8::from_str_radix(&body[i..i + 2], 16).unwrap_or(0)))
}

fn luminance(color: &str) -> f64 {
    let [r, g, b] = rgb(color);
    (0.299 * r + 0.587 * g + 0.114 * b) / 255.0
}

fn mix(a: &str, b: &str, t: f64) -> String {
    let (x, y) = (rgb(a), rgb(b));
    let parts: Vec<String> = (0..3)
        .map(|i| format!("{:02x}", js_round(x[i] + (y[i] - x[i]) * t) as i64))
        .collect();
    format!("#{}", parts.join(""))
}

fn valid_hex(value: Option<&str>) -> Option<&str> {
    value.filter(|value| hex8(value).is_some())
}

fn hex_or_black(color: &str) -> String {
    hex8(color).unwrap_or_else(|| "#000000ff".to_owned())
}

// ---- The repair state ----------------------------------------------------------------------------

struct R<'o> {
    o: &'o RepairOptions,
    b: DocBuilder,
    fixes: Vec<String>,
    seen: HashSet<String>,
    strings: Obj,
    fg: String,
    bg: String,
    accent: String,
    muted: String,
    packages_used: Vec<String>,
}

impl<'o> R<'o> {
    fn new(
        o: &'o RepairOptions,
        locale: &str,
        colors: &RepairColors,
        strings: Option<&Obj>,
    ) -> Self {
        let strings: Obj = strings
            .map(|strings| {
                strings
                    .iter()
                    .filter(|(_, value)| value.is_string())
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let bg = valid_hex(colors.background.as_deref())
            .unwrap_or("#ffffff")
            .to_owned();
        let light = luminance(&bg) > 0.5;
        let fg = valid_hex(colors.text.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| if light { "#111111" } else { "#ffffff" }.to_owned());
        // An accent that disappears on the background (black on navy) becomes the text colour.
        let accent = valid_hex(colors.accent.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| if light { "#111111" } else { "#ffffff" }.to_owned());
        let accent = if (luminance(&accent) - luminance(&bg)).abs() < 0.25 {
            fg.clone()
        } else {
            accent
        };
        let muted = mix(&fg, &bg, 0.4);
        Self {
            o,
            b: DocBuilder::with_seed(locale, "r"),
            fixes: Vec::new(),
            seen: HashSet::new(),
            strings,
            fg,
            bg,
            accent,
            muted,
            packages_used: Vec::new(),
        }
    }

    fn fix(&mut self, message: &str) {
        if !self.fixes.iter().any(|fix| fix == message) {
            self.fixes.push(message.to_owned());
        }
    }

    fn id(&mut self, x: &Obj, prefix: &str) -> String {
        let mut id = text(x.get("id"))
            .map(|id| js_trim(id).to_owned())
            .unwrap_or_default();
        if id.is_empty() || self.seen.contains(&id) {
            if !id.is_empty() {
                self.fix("Gave duplicate component ids new ids.");
            }
            id = self.b.id(prefix);
            while self.seen.contains(&id) {
                id = self.b.id(prefix);
            }
        }
        self.seen.insert(id.clone());
        id
    }

    /// A text value or key: an existing key stays, inline text becomes a new key.
    fn key(&mut self, x: &Obj, fallback: &str) -> String {
        let lid = text(x.get("text_lid"));
        if let Some(lid) = lid
            && js_in(&self.strings, lid)
        {
            return lid.to_owned();
        }
        let inline = ["text", "value", "label", "title", "string", "text_lid"]
            .iter()
            .filter_map(|key| text(x.get(*key)))
            .find(|value| !js_trim(value).is_empty());
        let k = self.b.str(inline.unwrap_or(fallback));
        let stored = self.b.strings().get(&k).cloned().unwrap_or(Value::Null);
        self.strings.insert(k.clone(), stored);
        if let Some(lid) = lid
            && !js_in(&self.strings, lid)
        {
            self.fix("Turned text ids without a string into texts.");
        }
        k
    }

    fn url_key(&mut self, value: Option<&Value>) -> String {
        if let Some(lid) = obj(value).and_then(|v| text(v.get("url_lid")))
            && js_in(&self.strings, lid)
        {
            return lid.to_owned();
        }
        let raw = match value {
            Some(Value::String(s)) => Some(s.as_str()),
            Some(Value::Object(v)) => text(nn(v, &["url", "url_lid"])),
            _ => None,
        };
        let url = raw
            .filter(|raw| is_http(raw))
            .unwrap_or("https://example.com")
            .to_owned();
        let k = self.b.str(&url);
        self.strings.insert(k.clone(), Value::String(url));
        k
    }
}

// ---- Properties --------------------------------------------------------------------------------

fn color_of(r: &mut R, value: Option<&Value>, fallback: &str) -> Json {
    match value {
        Some(Value::String(s)) => {
            if hex8(s).is_none() {
                r.fix("Replaced colours that are not hex values.");
            }
            scheme(if hex8(s).is_some() { s } else { fallback }, None)
        }
        Some(Value::Object(v)) => {
            let light = v.get("light");
            if matches!(light, Some(Value::Object(_)) | Some(Value::String(_))) {
                let mut out = Map::new();
                out.insert("light".to_owned(), color_one(r, light, fallback));
                if let Some(dark) = v.get("dark").filter(|dark| !dark.is_null()) {
                    out.insert("dark".to_owned(), color_one(r, Some(dark), fallback));
                }
                return Value::Object(out);
            }
            if v.get("type").and_then(Value::as_str) == Some("hex")
                || text(v.get("value")).is_some()
            {
                let inner = text(v.get("value")).filter(|value| hex8(value).is_some());
                return scheme(inner.unwrap_or(fallback), None);
            }
            scheme(fallback, None)
        }
        _ => scheme(fallback, None),
    }
}

fn color_one(r: &mut R, value: Option<&Value>, fallback: &str) -> Json {
    if let Some(s) = text(value) {
        return json!({"type": "hex", "value": hex8(s).unwrap_or_else(|| hex_or_black(fallback))});
    }
    if let Some(x) = obj(value) {
        let kind = text(x.get("type"));
        if kind == Some("hex")
            && let Some(hex) = text(x.get("value")).and_then(hex8)
        {
            return json!({"type": "hex", "value": hex});
        }
        if let (Some(kind @ ("linear" | "radial")), Some(points)) =
            (kind, x.get("points").and_then(Value::as_array))
            && !points.is_empty()
        {
            let mut out = Map::new();
            out.insert("type".to_owned(), json!(kind));
            if kind == "linear" {
                out.insert("degrees".to_owned(), number(int(x.get("degrees"), 180.0)));
            }
            let points: Vec<Json> = points
                .iter()
                .enumerate()
                .map(|(i, point)| {
                    let point = point.as_object();
                    let color = point
                        .and_then(|p| text(p.get("color")))
                        .and_then(hex8)
                        .unwrap_or_else(|| hex_or_black(fallback));
                    let percent = int(point.and_then(|p| p.get("percent")), (i * 100) as f64)
                        .clamp(0.0, 100.0);
                    json!({"color": color, "percent": number(percent)})
                })
                .collect();
            out.insert("points".to_owned(), Value::Array(points));
            return Value::Object(out);
        }
        if kind == Some("alias")
            && let Some(alias) = text(x.get("value"))
        {
            return json!({"type": "alias", "value": alias});
        }
    }
    r.fix("Replaced colours that are not hex values.");
    json!({"type": "hex", "value": hex_or_black(fallback)})
}

fn size_one(value: Option<&Value>, default: &Json) -> Json {
    match value {
        Some(Value::Number(n)) => fixed(n.as_f64().unwrap_or(0.0)),
        Some(Value::String(s)) => {
            if s == "fill" || s == "fit" {
                return json!({"type": s, "value": null});
            }
            if is_decimal(s) {
                return fixed(s.parse().unwrap_or(0.0));
            }
            if let Some(digits) = s.strip_suffix('%')
                && !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
            {
                return json!({"type": "relative", "value": number(digits.parse::<f64>().unwrap_or(0.0) / 100.0)});
            }
            default.clone()
        }
        Some(Value::Object(v)) => match text(v.get("type")) {
            Some("fixed") => fixed(num(v.get("value"), 0.0)),
            Some("relative") => {
                json!({"type": "relative", "value": number(num(v.get("value"), 1.0))})
            }
            Some(kind @ ("fit" | "fill")) => json!({"type": kind, "value": null}),
            _ => default.clone(),
        },
        _ => default.clone(),
    }
}

/// `/^\d+(\.\d+)?$/`.
fn is_decimal(s: &str) -> bool {
    let (whole, fraction) = match s.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (s, None),
    };
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

fn size_of(x: &Obj, w: &Json, h: &Json) -> Json {
    let size = x.get("size");
    if let Some(s) = obj(size) {
        return json!({"width": size_one(s.get("width"), w), "height": size_one(s.get("height"), h)});
    }
    let width_default = if size.is_some_and(Value::is_string) {
        size_one(size, w)
    } else {
        w.clone()
    };
    json!({"width": size_one(x.get("width"), &width_default), "height": size_one(x.get("height"), h)})
}

fn pad_of(value: Option<&Value>, default: Json) -> Json {
    match value {
        Some(Value::Number(n)) => pad(n.as_f64().unwrap_or(0.0)),
        Some(Value::Array(items)) => {
            let values: Vec<f64> = items.iter().map(|n| num(Some(n), 0.0)).collect();
            let t = values.first().copied().unwrap_or(0.0);
            let r = values.get(1).copied().unwrap_or(t);
            let b = values.get(2).copied().unwrap_or(t);
            let l = values.get(3).copied().unwrap_or(r);
            json!({"top": number(t), "trailing": number(r), "bottom": number(b), "leading": number(l)})
        }
        Some(Value::Object(v)) => {
            let h = num(v.get("horizontal"), f64::NAN);
            let vv = num(v.get("vertical"), f64::NAN);
            let or0 = |n: f64| if n.is_nan() { 0.0 } else { n };
            json!({
                "top": number(num(v.get("top"), or0(vv))),
                "bottom": number(num(v.get("bottom"), or0(vv))),
                "leading": number(num(nn(v, &["leading", "left"]), or0(h))),
                "trailing": number(num(nn(v, &["trailing", "right"]), or0(h))),
            })
        }
        _ => default,
    }
}

fn shape_of(x: &Obj) -> Option<Json> {
    let shape = x.get("shape");
    if text(shape) == Some("pill") || obj(shape).and_then(|s| text(s.get("type"))) == Some("pill") {
        return Some(pill());
    }
    if let Some(s) = obj(shape)
        && text(s.get("type")) == Some("rectangle")
    {
        return Some(match obj(s.get("corners")) {
            Some(c) => json!({"type": "rectangle", "corners": {
                "top_leading": number(num(c.get("top_leading"), 0.0)),
                "top_trailing": number(num(c.get("top_trailing"), 0.0)),
                "bottom_leading": number(num(c.get("bottom_leading"), 0.0)),
                "bottom_trailing": number(num(c.get("bottom_trailing"), 0.0)),
            }}),
            None => json!({"type": "rectangle"}),
        });
    }
    // `corner_radius ?? radius ?? border_radius ?? cornerRadius`, then `!== undefined`: a null
    // `cornerRadius` still rounds by 0.
    let radius =
        nn(x, &["corner_radius", "radius", "border_radius"]).or_else(|| x.get("cornerRadius"));
    radius.map(|radius| rounded(num(Some(radius), 0.0)))
}

fn background_of(r: &mut R, value: Option<&Value>, fallback: Option<&str>) -> Json {
    let fallback_bg =
        |fallback: Option<&str>| fallback.map(|f| color_bg(f, None)).unwrap_or(Value::Null);
    match value {
        None | Some(Value::Null) => return fallback_bg(fallback),
        Some(Value::String(_)) => {
            let fb = fallback.map(str::to_owned).unwrap_or_else(|| r.bg.clone());
            return json!({"type": "color", "value": color_of(r, value, &fb)});
        }
        Some(Value::Object(v)) => {
            let fb = fallback.map(str::to_owned).unwrap_or_else(|| r.bg.clone());
            match text(v.get("type")) {
                Some("color") => {
                    return json!({"type": "color", "value": color_of(r, v.get("value"), &fb)});
                }
                Some("image") if obj(v.get("value")).is_some() => {
                    if let Some(image) = image_source_of(v.get("value")) {
                        let mut out = Map::new();
                        out.insert("type".to_owned(), json!("image"));
                        out.insert("value".to_owned(), image);
                        out.insert(
                            "fit_mode".to_owned(),
                            json!(if text(v.get("fit_mode")) == Some("fit") {
                                "fit"
                            } else {
                                "fill"
                            }),
                        );
                        if truthy(v.get("color_overlay")) {
                            out.insert(
                                "color_overlay".to_owned(),
                                color_of(r, v.get("color_overlay"), "#00000066"),
                            );
                        }
                        return Value::Object(out);
                    }
                }
                Some("video") => return Value::Object(v.clone()),
                _ => {}
            }
            if matches!(
                v.get("light"),
                Some(Value::Object(_)) | Some(Value::String(_))
            ) {
                return json!({"type": "color", "value": color_of(r, value, &fb)});
            }
        }
        _ => {}
    }
    r.fix("Replaced a background that is not a colour.");
    fallback_bg(fallback)
}

fn image_source_of(value: Option<&Value>) -> Option<Json> {
    fn one(x: Option<&Value>) -> Option<Json> {
        match x {
            Some(Value::String(s)) if is_http(s) => Some(image_urls(s, 1200.0, 800.0)),
            Some(Value::Object(x)) => {
                let url = ["original", "url", "heic", "webp"]
                    .iter()
                    .filter_map(|key| text(x.get(*key)))
                    .find(|url| is_http(url))?;
                let mut out = into_obj(image_urls(
                    url,
                    int(x.get("width"), 1200.0),
                    int(x.get("height"), 800.0),
                ));
                for key in ["original", "heic", "heic_low_res"] {
                    if let Some(value) = text(x.get(key)) {
                        out.insert(key.to_owned(), json!(value));
                    }
                }
                Some(Value::Object(out))
            }
            _ => None,
        }
    }
    if let Some(v) = obj(value)
        && v.contains_key("light")
    {
        let light = one(v.get("light"))?;
        let mut out = Map::new();
        out.insert("light".to_owned(), light);
        if truthy(v.get("dark"))
            && let Some(dark) = one(v.get("dark"))
        {
            out.insert("dark".to_owned(), dark);
        }
        return Some(Value::Object(out));
    }
    one(value).map(|light| json!({"light": light}))
}

fn dimension_of(x: &Obj) -> Json {
    let empty = Map::new();
    let d = obj(x.get("dimension")).unwrap_or(&empty);
    let dir_raw = match text(x.get("dimension")) {
        Some(dimension) => Some(dimension),
        None => text(nn(d, &["type"]).or_else(|| nn(x, &["direction", "axis", "layout"]))),
    };
    let dir = match dir_raw {
        Some("horizontal" | "row") => "horizontal",
        Some("zlayer" | "overlay" | "z") => "zlayer",
        _ => "vertical",
    };
    let align_raw = text(nn(d, &["alignment"]).or_else(|| nn(x, &["alignment", "align"])));
    let dist_raw = text(nn(d, &["distribution"]).or_else(|| nn(x, &["distribution", "justify"])));
    let dist = dist_raw
        .filter(|d| {
            [
                "start",
                "center",
                "end",
                "space_between",
                "space_around",
                "space_evenly",
            ]
            .contains(d)
        })
        .unwrap_or("start");
    if dir == "zlayer" {
        let alignment = align_raw
            .filter(|a| {
                [
                    "center",
                    "leading",
                    "trailing",
                    "top",
                    "bottom",
                    "top_leading",
                    "top_trailing",
                    "bottom_leading",
                    "bottom_trailing",
                ]
                .contains(a)
            })
            .unwrap_or("center");
        return json!({"type": "zlayer", "alignment": alignment});
    }
    let allowed: &[&str] = if dir == "vertical" {
        &["leading", "center", "trailing"]
    } else {
        &["top", "center", "bottom"]
    };
    let mapped = |a: &str| -> Option<&'static str> {
        if dir == "vertical" {
            match a {
                "left" | "start" => Some("leading"),
                "right" | "end" => Some("trailing"),
                "top" | "bottom" => Some("center"),
                _ => None,
            }
        } else {
            match a {
                "start" => Some("top"),
                "end" => Some("bottom"),
                "leading" | "trailing" => Some("center"),
                _ => None,
            }
        }
    };
    let align = match align_raw {
        Some(a) if allowed.contains(&a) => a,
        Some(a) => mapped(a).unwrap_or("center"),
        None => "center",
    };
    json!({"type": dir, "alignment": align, "distribution": dist})
}

fn border_of(r: &mut R, value: Option<&Value>) -> Option<Json> {
    let v = obj(value)?;
    let muted = r.muted.clone();
    Some(
        json!({"color": color_of(r, v.get("color"), &muted), "width": number(num(v.get("width"), 1.0))}),
    )
}

fn shadow_of(r: &mut R, value: Option<&Value>) -> Option<Json> {
    let v = obj(value)?;
    Some(json!({
        "color": color_of(r, v.get("color"), "#00000022"),
        "radius": number(num(v.get("radius"), 8.0)),
        "x": number(num(v.get("x"), 0.0)),
        "y": number(num(v.get("y"), 2.0)),
    }))
}

const WEIGHTS: [(i64, &str); 9] = [
    (100, "thin"),
    (200, "extra_light"),
    (300, "light"),
    (400, "regular"),
    (500, "medium"),
    (600, "semibold"),
    (700, "bold"),
    (800, "extra_bold"),
    (900, "black"),
];

fn weight_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::Number(n)) => {
            let n = n.as_f64().unwrap_or(400.0);
            let rounded = (js_round(n / 100.0) * 100.0).clamp(100.0, 900.0) as i64;
            WEIGHTS
                .iter()
                .find(|(w, _)| *w == rounded)
                .map(|(_, name)| (*name).to_owned())
                .unwrap_or_else(|| "regular".to_owned())
        }
        Some(Value::String(s)) => {
            let s: String = s
                .to_lowercase()
                .chars()
                .map(|c| {
                    if crate::json::is_js_space(c) || c == '-' {
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            if WEIGHTS.iter().any(|(_, name)| *name == s) {
                return s;
            }
            match s.as_str() {
                "semi_bold" | "demibold" => return "semibold".to_owned(),
                "heavy" => return "black".to_owned(),
                "normal" => return "regular".to_owned(),
                _ => {}
            }
            if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
                return weight_of(Some(&json!(s.parse::<f64>().unwrap_or(400.0))));
            }
            "regular".to_owned()
        }
        _ => "regular".to_owned(),
    }
}

fn font_size_of(value: Option<&Value>, default: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => match n.as_f64() {
            Some(n) if n > 0.0 => n,
            _ => default,
        },
        Some(Value::String(s)) => {
            if is_decimal(s) {
                return s.parse().unwrap_or(default);
            }
            let named = match s.to_lowercase().as_str() {
                "heading_xxl" => 40.0,
                "heading_xl" => 34.0,
                "heading_l" | "title" | "headline" => 28.0,
                "heading_m" => 24.0,
                "heading_s" | "large" => 20.0,
                "heading_xs" => 16.0,
                "body_xl" => 18.0,
                "body_l" | "subtitle" => 17.0,
                "body_m" | "body" => 15.0,
                "body_s" | "caption" => 13.0,
                "small" => 12.0,
                _ => 0.0,
            };
            if named > 0.0 { named } else { default }
        }
        _ => default,
    }
}

fn overrides_of(r: &mut R, value: Option<&Value>, kind: &str) -> Option<Json> {
    let items = value.and_then(Value::as_array)?;
    let mut out = Vec::new();
    for o in items {
        let Some(o) = o.as_object() else { continue };
        let Some(properties) = obj(o.get("properties")) else {
            continue;
        };
        let raw: Vec<Value> = match (o.get("conditions"), text(o.get("condition"))) {
            (Some(Value::Array(list)), _) => list.clone(),
            (_, Some(condition)) => vec![json!(condition)],
            _ => Vec::new(),
        };
        let conditions: Vec<Value> = raw
            .into_iter()
            .map(|c| match c {
                Value::String(s) => json!({"type": s}),
                other => other,
            })
            .filter(|c| obj(Some(c)).is_some_and(|c| text(c.get("type")).is_some()))
            .collect();
        if conditions.is_empty() {
            continue;
        }
        let mut p = properties.clone();
        if kind == "text" {
            let lid_unknown = text(p.get("text_lid")).is_some_and(|lid| !js_in(&r.strings, lid));
            if text(p.get("text")).is_some() || lid_unknown {
                let key = r.key(&p, "");
                p.insert("text_lid".to_owned(), json!(key));
                p.remove("text");
            }
            if p.contains_key("font_size") {
                let size = font_size_of(p.get("font_size"), 16.0);
                p.insert("font_size".to_owned(), number(size));
            }
            if p.contains_key("font_weight") {
                let weight = weight_of(p.get("font_weight"));
                p.insert("font_weight".to_owned(), json!(weight));
            }
        }
        for key in ["color", "background_color"] {
            if p.contains_key(key) {
                let fg = r.fg.clone();
                let color = color_of(r, p.get(key), &fg);
                p.insert(key.to_owned(), color);
            }
        }
        if p.contains_key("background") {
            let background = background_of(r, p.get("background"), None);
            p.insert("background".to_owned(), background);
        }
        if p.contains_key("border") {
            match border_of(r, p.get("border")) {
                Some(border) => {
                    p.insert("border".to_owned(), border);
                }
                None => {
                    p.remove("border");
                }
            }
        }
        for key in ["padding", "margin"] {
            if p.contains_key(key) {
                let padding = pad_of(p.get(key), zero());
                p.insert(key.to_owned(), padding);
            }
        }
        if p.contains_key("size") {
            let size = size_of(&p, &fill(), &fit());
            p.insert("size".to_owned(), size);
        }
        out.push(json!({"conditions": conditions, "properties": p}));
    }
    (!out.is_empty()).then_some(Value::Array(out))
}

// ---- Components ----------------------------------------------------------------------------------

#[derive(Default)]
struct TextDefaults {
    size: Option<f64>,
    weight: Option<&'static str>,
    align: Option<&'static str>,
    color: Option<String>,
}

fn text_c(r: &mut R, x: &Obj, d: TextDefaults) -> Json {
    let mut t = Map::new();
    t.insert("id".to_owned(), json!(r.id(x, "t")));
    t.insert("type".to_owned(), json!("text"));
    if let Some(name) = text(x.get("name")) {
        t.insert("name".to_owned(), json!(name));
    }
    t.insert("text_lid".to_owned(), json!(r.key(x, "")));
    let color_default = d.color.clone().unwrap_or_else(|| r.fg.clone());
    t.insert(
        "color".to_owned(),
        color_of(r, nn(x, &["color", "text_color"]), &color_default),
    );
    t.insert(
        "font_size".to_owned(),
        number(font_size_of(
            nn(x, &["font_size", "fontSize", "size_pt"]),
            d.size.unwrap_or(16.0),
        )),
    );
    let weight_default = d.weight.map(|w| json!(w));
    t.insert(
        "font_weight".to_owned(),
        json!(weight_of(
            nn(x, &["font_weight", "weight"]).or(weight_default.as_ref())
        )),
    );
    let align = text(x.get("align"));
    let alignment = match text(nn(x, &["horizontal_alignment", "align"])) {
        Some(a @ ("leading" | "center" | "trailing")) => a,
        _ if align == Some("left") => "leading",
        _ if align == Some("right") => "trailing",
        _ => d.align.unwrap_or("center"),
    };
    t.insert("horizontal_alignment".to_owned(), json!(alignment));
    t.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    t.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    t.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    if let Some(font) = text(x.get("font_name")) {
        t.insert("font_name".to_owned(), json!(font));
    }
    if x.contains_key("background_color") {
        let bg = r.bg.clone();
        t.insert(
            "background_color".to_owned(),
            color_of(r, x.get("background_color"), &bg),
        );
    }
    if let Some(visible) = x.get("visible").and_then(Value::as_bool) {
        t.insert("visible".to_owned(), json!(visible));
    }
    if let Some(overrides) = overrides_of(r, x.get("overrides"), "text") {
        t.insert("overrides".to_owned(), overrides);
    }
    Value::Object(t)
}

fn icon_c(r: &mut R, x: &Obj, size: f64, color: Option<String>) -> Json {
    let name = icon_name(nn(x, &["icon_name", "icon", "name"]).unwrap_or(&Value::Null));
    if x.contains_key("icon_name") && text(x.get("icon_name")) != Some(name.as_str()) {
        r.fix("Mapped icons to the built-in icon set.");
    }
    let size_value = match x.get("size_pt").filter(|v| !v.is_null()) {
        Some(v) => Some(v),
        None => x.get("size").filter(|v| v.is_number()),
    };
    let s = num(size_value, size);
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "n")));
    out.insert("type".to_owned(), json!("icon"));
    out.insert("base_url".to_owned(), json!(r.o.icon_base_url));
    out.insert("icon_name".to_owned(), json!(name));
    out.insert(
        "formats".to_owned(),
        json!({"svg": format!("{name}.svg"), "png": format!("{name}.png"), "heic": format!("{name}.png"), "webp": format!("{name}.png")}),
    );
    let size_json = if obj(x.get("size")).is_some() {
        size_of(x, &fixed(s), &fixed(s))
    } else {
        sz(fixed(s), fixed(s))
    };
    out.insert("size".to_owned(), size_json);
    out.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    out.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    let color_default = color.unwrap_or_else(|| r.fg.clone());
    out.insert(
        "color".to_owned(),
        color_of(r, x.get("color"), &color_default),
    );
    out.insert("icon_background".to_owned(), Value::Null);
    let ib = match x.get("icon_background").filter(|v| !v.is_null()) {
        Some(ib) => Some(ib.clone()),
        None if truthy(x.get("background_color")) => {
            Some(json!({"color": x.get("background_color").cloned().unwrap_or(Value::Null)}))
        }
        None => None,
    };
    if let Some(Value::Object(ib)) = ib {
        let accent = r.accent.clone();
        let color = color_of(r, ib.get("color"), &accent);
        let shape = match obj(ib.get("shape")) {
            Some(shape) if text(shape.get("type")) == Some("rectangle") => {
                match shape.get("corners").filter(|c| !c.is_null()) {
                    Some(corners) => json!({"type": "rectangle", "corners": corners}),
                    None => json!({"type": "rectangle"}),
                }
            }
            _ => json!({"type": "circle"}),
        };
        out.insert(
            "icon_background".to_owned(),
            json!({"color": color, "shape": shape}),
        );
    }
    Value::Object(out)
}

fn stack_c(r: &mut R, x: &Obj, spacing: f64) -> Json {
    let kids: Vec<Value> = match (x.get("components"), x.get("children"), x.get("items")) {
        (Some(Value::Array(kids)), _, _) => kids.clone(),
        (_, Some(Value::Array(kids)), _) => kids.clone(),
        (_, _, Some(Value::Array(kids))) if text(x.get("type")) == Some("stack") => kids.clone(),
        _ => Vec::new(),
    };
    let mut s = Map::new();
    s.insert("id".to_owned(), json!(r.id(x, "s")));
    s.insert("type".to_owned(), json!("stack"));
    if let Some(name) = text(x.get("name")) {
        s.insert("name".to_owned(), json!(name));
    }
    let components: Vec<Json> = kids.iter().filter_map(|kid| comp(r, kid)).collect();
    s.insert("components".to_owned(), Value::Array(components));
    s.insert("dimension".to_owned(), dimension_of(x));
    s.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    s.insert(
        "spacing".to_owned(),
        number(num(nn(x, &["spacing", "gap"]), spacing)),
    );
    s.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    s.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    let background = background_of(r, nn(x, &["background", "background_color", "bg"]), None);
    s.insert("background".to_owned(), background);
    if let Some(shape) = shape_of(x) {
        s.insert("shape".to_owned(), shape);
    }
    if let Some(border) = border_of(r, x.get("border")) {
        s.insert("border".to_owned(), border);
    }
    if let Some(shadow) = shadow_of(r, x.get("shadow")) {
        s.insert("shadow".to_owned(), shadow);
    }
    if let Some(badge) = obj(x.get("badge")) {
        let bs = match obj(badge.get("stack")) {
            Some(stack) => stack.clone(),
            None => into_obj(json!({
                "components": [{
                    "type": "text",
                    "text": nn(badge, &["text", "label"]).cloned().unwrap_or(json!("Best value")),
                    "font_size": 11,
                    "font_weight": "bold",
                    "color": nn(badge, &["color"]).cloned().unwrap_or(json!("#ffffff")),
                }],
                "padding": {"top": 3, "bottom": 3, "leading": 8, "trailing": 8},
                "background": nn(badge, &["background"]).cloned().unwrap_or(json!(r.accent)),
                "shape": "pill",
                "size": {"width": "fit", "height": "fit"},
            })),
        };
        let style = text(badge.get("style"))
            .filter(|s| ["edge_to_edge", "overlay", "nested"].contains(s))
            .unwrap_or("overlay");
        let alignment = text(badge.get("alignment")).unwrap_or("top").to_owned();
        let stack = stack_c(r, &bs, 0.0);
        s.insert(
            "badge".to_owned(),
            json!({"style": style, "alignment": alignment, "stack": stack}),
        );
    }
    if text(x.get("overflow")) == Some("scroll") {
        s.insert("overflow".to_owned(), json!("scroll"));
    }
    if let Some(visible) = x.get("visible").and_then(Value::as_bool) {
        s.insert("visible".to_owned(), json!(visible));
    }
    if let Some(overrides) = overrides_of(r, x.get("overrides"), "stack") {
        s.insert("overrides".to_owned(), overrides);
    }
    Value::Object(s)
}

/// A component's inner stack: `stack`, else `components`, else a text from `text`/`label`.
fn inner_stack(r: &mut R, x: &Obj, d: &dyn Fn(&R, &str) -> Json) -> Json {
    if let Some(stack) = obj(x.get("stack")) {
        return stack_c(r, stack, 0.0);
    }
    if x.get("components").is_some_and(Value::is_array) {
        let mut inner = x.clone();
        inner.insert("type".to_owned(), json!("stack"));
        inner.remove("id");
        return stack_c(r, &inner, 0.0);
    }
    let label = ["text", "label", "title"]
        .iter()
        .find_map(|key| text(x.get(*key)))
        .unwrap_or("");
    let lenient = into_obj(d(r, label));
    stack_c(r, &lenient, 0.0)
}

fn package_card(r: &R, label: &str) -> Json {
    json!({
        "direction": "horizontal", "distribution": "space_between",
        "padding": {"top": 14, "bottom": 14, "leading": 16, "trailing": 16}, "spacing": 12, "corner_radius": 12,
        "border": {"color": mix(&r.fg, &r.bg, 0.75), "width": 1},
        "components": [
            {"type": "text", "text": if label.is_empty() { "{{ product.store_product_name }}" } else { label }, "font_size": 16, "font_weight": "semibold", "align": "leading", "size": {"width": "fill", "height": "fit"}},
            {"type": "text", "text": "{{ product.price_per_period_abbreviated }}", "font_size": 15, "align": "trailing", "size": {"width": "fit", "height": "fit"}},
        ],
        "overrides": [{"conditions": [{"type": "selected"}], "properties": {"border": {"color": r.accent, "width": 2}}}],
    })
}

fn package_c(r: &mut R, x: &Obj) -> Json {
    let avail = r.o.packages.clone().unwrap_or_default();
    let mut id = ["package_id", "package", "package_identifier"]
        .iter()
        .find_map(|key| text(x.get(*key)))
        .unwrap_or("")
        .to_owned();
    if !avail.is_empty() && !avail.contains(&id) {
        let find = |words: &[&str]| avail.iter().find(|p| has(p, words)).cloned();
        let alias = if has(&id, &["year", "annual"]) {
            find(&["annual", "year"])
        } else if has(&id, &["month"]) {
            find(&["month"])
        } else if has(&id, &["week"]) {
            find(&["week"])
        } else if has(&id, &["life"]) {
            find(&["life"])
        } else {
            None
        };
        let next = match alias {
            Some(alias) if !r.packages_used.contains(&alias) => alias,
            _ => avail
                .iter()
                .find(|p| !r.packages_used.contains(p))
                .cloned()
                .unwrap_or_else(|| avail[0].clone()),
        };
        if !id.is_empty() {
            r.fix(&format!(
                "Bound package components to the offering's packages ({id} → {next})."
            ));
        }
        id = next;
    }
    if id.is_empty() {
        id = "$rc_monthly".to_owned();
    }
    r.packages_used.push(id.clone());
    let label = ["label", "text", "title"]
        .iter()
        .find_map(|key| text(x.get(*key)))
        .unwrap_or("")
        .to_owned();
    let mut p = Map::new();
    p.insert("id".to_owned(), json!(r.id(x, "p")));
    p.insert("type".to_owned(), json!("package"));
    p.insert("package_id".to_owned(), json!(id));
    p.insert(
        "is_selected_by_default".to_owned(),
        json!(
            x.get("is_selected_by_default") == Some(&json!(true))
                || x.get("selected") == Some(&json!(true))
        ),
    );
    let stack = if obj(x.get("stack")).is_some() || x.get("components").is_some_and(Value::is_array)
    {
        inner_stack(r, x, &|_, _| json!({}))
    } else {
        let card = into_obj(package_card(r, &label));
        stack_c(r, &card, 0.0)
    };
    p.insert("stack".to_owned(), stack);
    if let Some(name) = text(x.get("name")) {
        p.insert("name".to_owned(), json!(name));
    }
    Value::Object(p)
}

fn purchase_c(r: &mut R, x: &Obj) -> Json {
    let m = match x.get("method") {
        Some(Value::Object(method)) => text(method.get("type")),
        Some(Value::String(method)) => Some(method.as_str()),
        _ => text(x.get("action")).or(Some("in_app_checkout")),
    };
    let method = m
        .filter(|m| ["in_app_checkout", "web_checkout", "web_product_selection"].contains(m))
        .unwrap_or("in_app_checkout")
        .to_owned();
    let id = r.id(x, "u");
    let method_json = if method == "in_app_checkout" {
        json!({"type": method})
    } else {
        json!({"type": method, "auto_dismiss": true, "open_method": "in_app_browser"})
    };
    let stack = inner_stack(r, x, &|r, label| {
        let accent_text = if luminance(&r.accent) > 0.6 {
            "#111111"
        } else {
            "#ffffff"
        };
        json!({
            "padding": {"top": 15, "bottom": 15, "leading": 16, "trailing": 16},
            "background": r.accent, "shape": "pill",
            "components": [{"type": "text", "text": if label.is_empty() { "Continue" } else { label }, "font_size": 17, "font_weight": "semibold", "color": accent_text}],
        })
    });
    json!({"id": id, "type": "purchase_button", "action": method, "method": method_json, "stack": stack})
}

fn action_of(r: &mut R, a: Option<&Value>, x: &Obj) -> Json {
    let t = match a {
        Some(Value::Object(a)) => text(a.get("type")),
        other => text(other),
    };
    match t {
        Some("restore_purchases" | "restore") => return json!({"type": "restore_purchases"}),
        Some("navigate_back" | "close" | "dismiss" | "back") => {
            return json!({"type": "navigate_back"});
        }
        Some(t @ ("navigate_to" | "open_url" | "url" | "terms" | "privacy" | "privacy_policy")) => {
            let dest0 = match obj(a).and_then(|a| text(a.get("destination"))) {
                Some(destination) => destination,
                None if t == "terms" => "terms",
                None if t == "privacy" || t == "privacy_policy" => "privacy_policy",
                None => "url",
            };
            let dest = if dest0 == "privacy" {
                "privacy_policy"
            } else {
                dest0
            };
            if dest == "customer_center" || dest == "offer_code" {
                return json!({"type": "navigate_to", "destination": dest});
            }
            if !["terms", "privacy_policy", "url", "web_paywall_link"].contains(&dest) {
                return json!({"type": "navigate_back"});
            }
            let url_src = match obj(a) {
                Some(a) => nn(a, &["url"]).or_else(|| x.get("url")),
                None => x.get("url"),
            };
            let url_lid = r.url_key(url_src);
            let method = obj(url_src)
                .and_then(|u| text(u.get("method")))
                .filter(|m| ["in_app_browser", "external_browser", "deep_link"].contains(m))
                .unwrap_or("in_app_browser");
            return json!({"type": "navigate_to", "destination": dest, "url": {"url_lid": url_lid, "method": method}});
        }
        _ => {}
    }
    r.fix("Turned buttons with an unknown action into restore buttons.");
    json!({"type": "restore_purchases"})
}

fn button_c(r: &mut R, x: &Obj) -> Json {
    let action = action_of(r, x.get("action"), x);
    let default_label = match (
        action["type"].as_str(),
        action.get("destination").and_then(Value::as_str),
    ) {
        (Some("restore_purchases"), _) => "Restore purchases",
        (Some("navigate_back"), _) => "Close",
        (_, Some("terms")) => "Terms",
        (_, Some("privacy_policy")) => "Privacy",
        _ => "Learn more",
    };
    let mut b = Map::new();
    b.insert("id".to_owned(), json!(r.id(x, "b")));
    b.insert("type".to_owned(), json!("button"));
    if let Some(name) = text(x.get("name")) {
        b.insert("name".to_owned(), json!(name));
    }
    b.insert("action".to_owned(), action);
    let stack = inner_stack(r, x, &|r, label| {
        json!({
            "size": {"width": "fit", "height": "fit"},
            "components": [{"type": "text", "text": if label.is_empty() { default_label } else { label }, "font_size": 13, "color": r.muted, "size": {"width": "fit", "height": "fit"}}],
        })
    });
    b.insert("stack".to_owned(), stack);
    Value::Object(b)
}

fn image_c(r: &mut R, x: &Obj) -> Option<Json> {
    let Some(source) = image_source_of(nn(x, &["source", "url", "src", "image"])) else {
        r.fix("Removed images without a URL.");
        return None;
    };
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "i")));
    out.insert("type".to_owned(), json!("image"));
    out.insert("source".to_owned(), source);
    out.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    out.insert(
        "fit_mode".to_owned(),
        json!(if text(x.get("fit_mode")) == Some("fit") {
            "fit"
        } else {
            "fill"
        }),
    );
    out.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    out.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    match obj(x.get("mask_shape")) {
        Some(mask)
            if text(mask.get("type"))
                .is_some_and(|t| ["rectangle", "circle", "concave", "convex"].contains(&t)) =>
        {
            out.insert("mask_shape".to_owned(), Value::Object(mask.clone()));
        }
        _ => {
            if x.contains_key("corner_radius") {
                out.insert(
                    "mask_shape".to_owned(),
                    rounded(num(x.get("corner_radius"), 0.0)),
                );
            }
        }
    }
    if x.contains_key("color_overlay") {
        let overlay = color_of(r, x.get("color_overlay"), "#00000044");
        out.insert("color_overlay".to_owned(), overlay);
    }
    Some(Value::Object(out))
}

fn timeline_c(r: &mut R, x: &Obj) -> Option<Json> {
    let items = x
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        r.fix("Removed an empty timeline.");
        return None;
    }
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "l")));
    out.insert("type".to_owned(), json!("timeline"));
    out.insert(
        "icon_alignment".to_owned(),
        json!(
            if text(x.get("icon_alignment")) == Some("title_and_description") {
                "title_and_description"
            } else {
                "title"
            }
        ),
    );
    out.insert(
        "item_spacing".to_owned(),
        number(num(x.get("item_spacing"), 18.0)),
    );
    out.insert(
        "text_spacing".to_owned(),
        number(num(x.get("text_spacing"), 4.0)),
    );
    out.insert(
        "column_gutter".to_owned(),
        number(num(x.get("column_gutter"), 14.0)),
    );
    out.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    out.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    out.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    let mut rows = Vec::new();
    for item in &items {
        let i = match item {
            Value::Object(i) => i.clone(),
            other => into_obj(json!({"title": js_string(other)})),
        };
        let title_defaults = || TextDefaults {
            size: Some(16.0),
            weight: Some("semibold"),
            align: Some("leading"),
            color: None,
        };
        let title = match obj(i.get("title")) {
            Some(title) => text_c(r, title, title_defaults()),
            None => {
                let text_value = nn(&i, &["title", "text"]).cloned().unwrap_or(json!(""));
                text_c(r, &into_obj(json!({"text": text_value})), title_defaults())
            }
        };
        let muted = r.muted.clone();
        let description_defaults = || TextDefaults {
            size: Some(14.0),
            weight: None,
            align: Some("leading"),
            color: Some(muted.clone()),
        };
        let description = match i.get("description") {
            None | Some(Value::Null) => None,
            Some(Value::Object(description)) => {
                Some(text_c(r, description, description_defaults()))
            }
            Some(other) => Some(text_c(
                r,
                &into_obj(json!({"text": js_string(other)})),
                description_defaults(),
            )),
        };
        // The size includes the padding (the SDK pads inside the frame): a 16pt glyph in a 28pt circle.
        let icon = match obj(i.get("icon")) {
            Some(icon) => icon_c(r, icon, 28.0, Some("#ffffff".to_owned())),
            None => {
                let name = nn(&i, &["icon"]).cloned().unwrap_or(json!("check"));
                let glyph = if luminance(&r.accent) > 0.6 {
                    "#111111"
                } else {
                    "#ffffff"
                };
                let lenient = into_obj(
                    json!({"icon_name": name, "icon_background": {"color": r.accent}, "padding": 6}),
                );
                let mut icon = icon_c(r, &lenient, 28.0, Some(glyph.to_owned()));
                icon["icon_background"] =
                    json!({"color": scheme(&r.accent, None), "shape": {"type": "circle"}});
                icon
            }
        };
        let connector = match obj(i.get("connector")) {
            Some(c) => {
                let accent = r.accent.clone();
                let color = color_of(r, c.get("color"), &accent);
                json!({"width": number(num(c.get("width"), 6.0)), "color": color, "margin": pad_of(c.get("margin"), pad2(2.0, 0.0))})
            }
            None => {
                json!({"width": 2, "color": scheme(&mix(&r.accent, &r.bg, 0.6), None), "margin": pad2(4.0, 0.0)})
            }
        };
        let mut row = Map::new();
        row.insert("title".to_owned(), title);
        if let Some(description) = description {
            row.insert("description".to_owned(), description);
        }
        row.insert("icon".to_owned(), icon);
        row.insert("connector".to_owned(), connector);
        rows.push(Value::Object(row));
    }
    out.insert("items".to_owned(), Value::Array(rows));
    Some(Value::Object(out))
}

fn carousel_c(r: &mut R, x: &Obj) -> Option<Json> {
    let raw_pages = x
        .get("pages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut pages = Vec::new();
    for page in &raw_pages {
        let Some(p) = page.as_object() else { continue };
        let is_stack = text(p.get("type")) == Some("stack") || truthy(p.get("components"));
        let lenient = if is_stack {
            p.clone()
        } else {
            into_obj(json!({"components": [page]}))
        };
        pages.push(stack_c(r, &lenient, 0.0));
    }
    if pages.is_empty() {
        r.fix("Removed an empty carousel.");
        return None;
    }
    let empty = Map::new();
    let pc = obj(x.get("page_control")).unwrap_or(&empty);
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "r")));
    out.insert("type".to_owned(), json!("carousel"));
    out.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    out.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    out.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    let background = background_of(r, x.get("background"), None);
    out.insert("background".to_owned(), background);
    let count = pages.len() as f64;
    out.insert("pages".to_owned(), Value::Array(pages));
    out.insert(
        "page_alignment".to_owned(),
        json!(
            text(x.get("page_alignment"))
                .filter(|a| ["top", "center", "bottom"].contains(a))
                .unwrap_or("center")
        ),
    );
    out.insert(
        "page_spacing".to_owned(),
        number(int(x.get("page_spacing"), 12.0)),
    );
    out.insert("page_peek".to_owned(), number(int(x.get("page_peek"), 0.0)));
    out.insert(
        "initial_page_index".to_owned(),
        number(
            int(x.get("initial_page_index"), 0.0)
                .min(count - 1.0)
                .max(0.0),
        ),
    );
    out.insert(
        "loop".to_owned(),
        json!(x.get("loop") == Some(&json!(true))),
    );
    if let Some(auto) = obj(x.get("auto_advance")) {
        out.insert(
            "auto_advance".to_owned(),
            json!({
                "ms_time_per_page": number(int(auto.get("ms_time_per_page"), 4000.0)),
                "ms_transition_time": number(int(auto.get("ms_transition_time"), 400.0)),
                "transition_type": if text(auto.get("transition_type")) == Some("fade") { "fade" } else { "slide" },
            }),
        );
    }
    let default = obj(pc.get("default"));
    let active = obj(pc.get("active"));
    let default_color = mix(&r.fg, &r.bg, 0.75);
    let default_color = color_of(r, default.and_then(|d| d.get("color")), &default_color);
    let fg = r.fg.clone();
    let active_color = color_of(r, active.and_then(|a| a.get("color")), &fg);
    out.insert(
        "page_control".to_owned(),
        json!({
            "position": if text(pc.get("position")) == Some("top") { "top" } else { "bottom" },
            "spacing": number(int(pc.get("spacing"), 6.0)),
            "padding": pad_of(pc.get("padding"), pad2(10.0, 0.0)),
            "margin": pad_of(pc.get("margin"), zero()),
            "default": {
                "width": number(int(default.and_then(|d| d.get("width")), 6.0)),
                "height": number(int(default.and_then(|d| d.get("height")), 6.0)),
                "color": default_color,
            },
            "active": {
                "width": number(int(active.and_then(|a| a.get("width")), 18.0)),
                "height": number(int(active.and_then(|a| a.get("height")), 6.0)),
                "color": active_color,
            },
        }),
    );
    Some(Value::Object(out))
}

fn tabs_c(r: &mut R, x: &Obj) -> Option<Json> {
    let tabs: Vec<Obj> = x
        .get("tabs")
        .and_then(Value::as_array)
        .map(|tabs| tabs.iter().filter_map(Value::as_object).cloned().collect())
        .unwrap_or_default();
    if tabs.is_empty() {
        r.fix("Removed tabs without any tab.");
        return None;
    }
    let mut out = Vec::new();
    for (i, t) in tabs.iter().enumerate() {
        let id = text(t.get("id"))
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("tab{}", i + 1));
        let st = match obj(t.get("stack")) {
            Some(stack) => stack.clone(),
            None => into_obj(json!({
                "components": t.get("components").filter(|c| c.is_array()).cloned().unwrap_or(json!([])),
            })),
        };
        let mut fixed_stack = stack_c(r, &st, 14.0);
        let has_control = fixed_stack["components"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c["type"] == "tab_control"));
        if !has_control {
            let control_id = r.b.id("c");
            if let Some(components) = fixed_stack["components"].as_array_mut() {
                components.insert(0, json!({"id": control_id, "type": "tab_control"}));
            }
        }
        let name = text(t.get("name"))
            .or_else(|| text(t.get("label")))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Tab {}", i + 1));
        out.push(json!({"id": id, "name": name, "stack": fixed_stack}));
    }
    let ids: Vec<String> = out
        .iter()
        .map(|t| t["id"].as_str().unwrap_or_default().to_owned())
        .collect();
    let control = obj(x.get("control"));
    let ctl = match control.and_then(|c| obj(c.get("stack"))) {
        Some(stack) => stack_c(r, stack, 0.0),
        None => {
            let buttons: Vec<Json> = out
                .iter()
                .map(|t| {
                    json!({
                        "type": "tab_control_button", "tab_id": t["id"],
                        "stack": {
                            "padding": {"top": 8, "bottom": 8, "leading": 8, "trailing": 8}, "corner_radius": 8,
                            "components": [{"type": "text", "text": t["name"], "font_size": 14, "font_weight": "semibold", "size": {"width": "fit", "height": "fit"}}],
                            "overrides": [{"conditions": [{"type": "selected"}], "properties": {"background": {"type": "color", "value": scheme(&r.bg, None)}}}],
                        },
                    })
                })
                .collect();
            let lenient = into_obj(json!({
                "direction": "horizontal", "spacing": 4, "padding": 4, "background": mix(&r.fg, &r.bg, 0.9), "corner_radius": 10,
                "components": buttons,
            }));
            stack_c(r, &lenient, 0.0)
        }
    };
    let default_tab = text(x.get("default_tab_id"))
        .filter(|id| ids.iter().any(|known| known == id))
        .map(str::to_owned)
        .unwrap_or_else(|| ids[0].clone());
    let control_type = if control.and_then(|c| text(c.get("type"))) == Some("toggle") {
        "toggle"
    } else {
        "buttons"
    };
    Some(json!({
        "id": r.id(x, "a"), "type": "tabs", "size": size_of(x, &fill(), &fit()),
        "padding": pad_of(x.get("padding"), zero()), "margin": pad_of(x.get("margin"), zero()),
        "control": {"type": control_type, "stack": ctl}, "tabs": out, "default_tab_id": default_tab,
    }))
}

fn countdown_c(r: &mut R, x: &Obj) -> Json {
    let raw = match obj(x.get("style")) {
        Some(style) => style.get("date"),
        None => nn(x, &["date", "end", "ends_at"]),
    };
    let parsed = text(raw).and_then(iso_millis);
    let date = iso_seconds(parsed.unwrap_or(r.o.now + 3 * 86_400_000));
    if parsed.is_none() {
        r.fix("Gave a countdown without a valid end date one three days from now.");
    }
    let cs = match obj(x.get("countdown_stack")) {
        Some(stack) => stack_c(r, stack, 0.0),
        None => {
            let label = nn(x, &["text"]).cloned().unwrap_or(json!(
                "Ends in {{ count_days_without_zero }}d {{ count_hours_with_zero }}:{{ count_minutes_with_zero }}:{{ count_seconds_with_zero }}"
            ));
            let lenient = into_obj(
                json!({"components": [{"type": "text", "text": label, "font_size": 15, "font_weight": "semibold"}]}),
            );
            stack_c(r, &lenient, 0.0)
        }
    };
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "d")));
    out.insert("type".to_owned(), json!("countdown"));
    out.insert("style".to_owned(), json!({"type": "date", "date": date}));
    out.insert(
        "count_from".to_owned(),
        json!(
            text(x.get("count_from"))
                .filter(|c| ["days", "hours", "minutes"].contains(c))
                .unwrap_or("days")
        ),
    );
    out.insert("countdown_stack".to_owned(), cs);
    if let Some(end) = obj(x.get("end_stack")) {
        let end = stack_c(r, end, 0.0);
        out.insert("end_stack".to_owned(), end);
    }
    if let Some(fallback) = obj(x.get("fallback")) {
        let fallback = stack_c(r, fallback, 0.0);
        out.insert("fallback".to_owned(), fallback);
    }
    Value::Object(out)
}

fn video_c(r: &mut R, x: &Obj) -> Option<Json> {
    let src = obj(x.get("source"))
        .and_then(|s| obj(s.get("light")))
        .unwrap_or(x);
    let url = [src.get("url"), x.get("url"), x.get("src")]
        .into_iter()
        .filter_map(text)
        .find(|url| is_http(url))
        .map(str::to_owned);
    let Some(url) = url else {
        r.fix("Removed videos without a URL.");
        return None;
    };
    let fallback = image_source_of(nn(x, &["fallback_source", "poster"]));
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(r.id(x, "v")));
    out.insert("type".to_owned(), json!("video"));
    out.insert(
        "source".to_owned(),
        json!({"light": {"width": number(int(src.get("width"), 1080.0)), "height": number(int(src.get("height"), 1920.0)), "url": url}}),
    );
    if let Some(fallback) = fallback {
        out.insert("fallback_source".to_owned(), fallback);
    }
    out.insert(
        "show_controls".to_owned(),
        json!(x.get("show_controls") == Some(&json!(true))),
    );
    out.insert(
        "auto_play".to_owned(),
        json!(x.get("auto_play") != Some(&json!(false))),
    );
    out.insert(
        "loop".to_owned(),
        json!(x.get("loop") != Some(&json!(false))),
    );
    out.insert(
        "mute_audio".to_owned(),
        json!(x.get("mute_audio") != Some(&json!(false))),
    );
    out.insert("size".to_owned(), size_of(x, &fill(), &fit()));
    out.insert(
        "fit_mode".to_owned(),
        json!(if text(x.get("fit_mode")) == Some("fit") {
            "fit"
        } else {
            "fill"
        }),
    );
    out.insert("padding".to_owned(), pad_of(x.get("padding"), zero()));
    out.insert("margin".to_owned(), pad_of(x.get("margin"), zero()));
    Some(Value::Object(out))
}

/// `/^https:\/\/[^/\s{}]+/`.
fn is_https_host(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c != '/' && c != '{' && c != '}' && !crate::json::is_js_space(c))
}

fn web_view_c(r: &mut R, x: &Obj) -> Option<Json> {
    let Some(url) = text(x.get("url")).filter(|url| is_https_host(url)) else {
        r.fix("Removed web views without an https URL.");
        return None;
    };
    Some(json!({
        "id": r.id(x, "w"), "type": "web_view", "protocol_version": 1, "url": url,
        "size": size_of(x, &fill(), &fixed(240.0)),
    }))
}

/// "features": a list of rows with an icon and a text, the most common paywall block.
fn features_c(r: &mut R, x: &Obj) -> Json {
    let items: Vec<Obj> = match (x.get("items"), x.get("features")) {
        (Some(Value::Array(items)), _) | (_, Some(Value::Array(items))) => items
            .iter()
            .map(|it| match it {
                Value::Object(it) => it.clone(),
                other => into_obj(json!({"text": js_string(other)})),
            })
            .collect(),
        _ => Vec::new(),
    };
    let rows: Vec<Json> = items
        .iter()
        .map(|it| {
            json!({
                "direction": "horizontal", "spacing": 12, "align": "center",
                "components": [
                    {"type": "icon", "icon_name": nn(it, &["icon"]).cloned().unwrap_or(json!("check_circle")), "color": r.accent, "size_pt": 20},
                    {"type": "text", "text": nn(it, &["text", "title"]).cloned().unwrap_or(json!("")), "align": "leading", "font_size": 16},
                ],
            })
        })
        .collect();
    let lenient = into_obj(json!({
        "spacing": 12, "align": "leading", "padding": {"top": 4, "bottom": 4, "leading": 8, "trailing": 8},
        "components": rows,
    }));
    stack_c(r, &lenient, 0.0)
}

fn plan_list(r: &mut R, selected: Option<&str>) -> Json {
    let list = match &r.o.packages {
        Some(packages) if !packages.is_empty() => packages.clone(),
        _ => vec!["$rc_annual".to_owned(), "$rc_monthly".to_owned()],
    };
    let sel = selected
        .map(str::to_owned)
        .or_else(|| list.iter().find(|p| has(p, &["annual", "year"])).cloned())
        .unwrap_or_else(|| list[0].clone());
    let lenient = into_obj(json!({
        "spacing": 10,
        "components": list.iter().map(|p| json!({"type": "package", "package_id": p, "is_selected_by_default": *p == sel})).collect::<Vec<_>>(),
    }));
    stack_c(r, &lenient, 0.0)
}

fn comp(r: &mut R, raw: &Value) -> Option<Json> {
    if let Value::String(s) = raw {
        return Some(text_c(
            r,
            &into_obj(json!({"text": s})),
            TextDefaults::default(),
        ));
    }
    let mut raw = raw.as_object()?.clone();
    let mut t: Option<String> = match text(raw.get("type")) {
        Some(t) => Some(t.to_owned()),
        None => {
            if truthy(raw.get("components")) {
                Some("stack".to_owned())
            } else if raw.contains_key("text") {
                Some("text".to_owned())
            } else if truthy(raw.get("package_id")) {
                Some("package".to_owned())
            } else {
                None
            }
        }
    };
    if let Some(was) = t.as_ref().map(|t| t.to_lowercase()) {
        let alias = match was.as_str() {
            "footer" => Some("sticky_footer"),
            "purchase" | "cta" | "purchasebutton" | "purchase-button" => Some("purchase_button"),
            "vstack" | "hstack" | "zstack" | "row" | "column" | "container" => Some("stack"),
            "label" | "title" | "heading" | "paragraph" => Some("text"),
            "img" | "picture" => Some("image"),
            "tab" => Some("tabs"),
            "slider" | "pages" => Some("carousel"),
            "timer" => Some("countdown"),
            "webview" => Some("web_view"),
            _ => None,
        };
        if let Some(alias) = alias {
            t = Some(alias.to_owned());
            let mut default = |key: &str, value: Value| {
                if raw.get(key).is_none_or(Value::is_null) {
                    raw.insert(key.to_owned(), value);
                }
            };
            match was.as_str() {
                "hstack" | "row" => default("direction", json!("horizontal")),
                "zstack" => default("direction", json!("zlayer")),
                "title" | "heading" => {
                    default("font_size", json!(28));
                    default("font_weight", json!("bold"));
                }
                _ => {}
            }
        }
    }
    let x = &raw;
    match t.as_deref() {
        Some("text") => Some(text_c(r, x, TextDefaults::default())),
        Some("image") => image_c(r, x),
        Some("icon") => Some(icon_c(r, x, 20.0, None)),
        Some("stack") => Some(stack_c(r, x, 0.0)),
        Some("button") => Some(button_c(r, x)),
        Some("package") => Some(package_c(r, x)),
        Some("purchase_button") => Some(purchase_c(r, x)),
        Some("sticky_footer") => {
            let id = r.id(x, "f");
            let stack = inner_stack(r, x, &|_, _| json!({}));
            Some(json!({"id": id, "type": "sticky_footer", "stack": stack}))
        }
        Some("timeline") => timeline_c(r, x),
        Some("tabs") => tabs_c(r, x),
        Some("tab_control") => Some(json!({"id": r.id(x, "c"), "type": "tab_control"})),
        Some("tab_control_button") => {
            let tab_id = text(x.get("tab_id"))?.to_owned();
            let id = r.id(x, "k");
            let stack = inner_stack(
                r,
                x,
                &|_, label| json!({"components": [{"type": "text", "text": if label.is_empty() { tab_id.as_str() } else { label }}]}),
            );
            Some(json!({"id": id, "type": "tab_control_button", "tab_id": tab_id, "stack": stack}))
        }
        Some("tab_control_toggle") => {
            let id = r.id(x, "g");
            let accent = r.accent.clone();
            let off = mix(&r.fg, &r.bg, 0.8);
            Some(json!({
                "id": id, "type": "tab_control_toggle",
                "thumb_color_on": color_of(r, x.get("thumb_color_on"), "#ffffff"),
                "thumb_color_off": color_of(r, x.get("thumb_color_off"), "#ffffff"),
                "track_color_on": color_of(r, x.get("track_color_on"), &accent),
                "track_color_off": color_of(r, x.get("track_color_off"), &off),
            }))
        }
        Some("carousel") => carousel_c(r, x),
        Some("video") => video_c(r, x),
        Some("countdown") => Some(countdown_c(r, x)),
        Some("web_view") => web_view_c(r, x),
        Some("features" | "feature_list" | "benefits") => Some(features_c(r, x)),
        Some("packages" | "plans" | "package_list") => Some(plan_list(r, text(x.get("selected")))),
        Some("spacer") => {
            let height = num(nn(x, &["height", "size"]), 16.0);
            let lenient = into_obj(json!({"size": {"width": "fill", "height": number(height)}}));
            Some(stack_c(r, &lenient, 0.0))
        }
        _ => {
            if let Some(fallback) = x.get("fallback").filter(|f| f.is_object()) {
                return comp(r, fallback);
            }
            let message = match &t {
                Some(t) => format!("Removed components of unknown type \"{t}\"."),
                None => "Removed components of unknown type.".to_owned(),
            };
            r.fix(&message);
            None
        }
    }
}

// ---- Walking the document ------------------------------------------------------------------------

/// `findAll(x, type)`: every object whose `type` is `kind`, outside `overrides`.
fn find_all<'a>(x: &'a Value, kind: &str, out: &mut Vec<&'a Obj>) {
    match x {
        Value::Array(items) => items.iter().for_each(|item| find_all(item, kind, out)),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(kind) {
                out.push(map);
            }
            for (key, value) in map {
                if key != "overrides" {
                    find_all(value, kind, out);
                }
            }
        }
        _ => {}
    }
}

/// The same walk as [`find_all`], mutable: `f` gets each match with its position.
fn for_each_mut(x: &mut Value, kind: &str, index: &mut usize, f: &mut dyn FnMut(usize, &mut Obj)) {
    match x {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| for_each_mut(item, kind, index, f)),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(kind) {
                f(*index, map);
                *index += 1;
            }
            for (key, value) in map.iter_mut() {
                if key != "overrides" {
                    for_each_mut(value, kind, index, f);
                }
            }
        }
        _ => {}
    }
}

fn count_in(stack: &Value, footer: Option<&Value>, kind: &str) -> Vec<Obj> {
    let mut out = Vec::new();
    find_all(stack, kind, &mut out);
    if let Some(footer) = footer {
        find_all(footer, kind, &mut out);
    }
    out.into_iter().cloned().collect()
}

// ---- Dates ---------------------------------------------------------------------------------------

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `Date.parse(text)` for the ISO 8601 forms [`crate::validate`] accepts, in milliseconds.
fn iso_millis(text: &str) -> Option<i64> {
    if !crate::validate::is_iso_date_time(text) {
        return None;
    }
    let b = text.as_bytes();
    let n = |range: std::ops::Range<usize>| -> i64 {
        b[range]
            .iter()
            .fold(0, |value, byte| value * 10 + i64::from(byte - b'0'))
    };
    let days = days_from_civil(n(0..4), n(5..7), n(8..10));
    if b.len() == 10 {
        return Some(days * 86_400_000);
    }
    let (hour, minute) = (n(11..13), n(14..16));
    let mut index = 16;
    let (mut second, mut millis) = (0, 0);
    if index < b.len() && b[index] == b':' {
        second = n(index + 1..index + 3);
        index += 3;
        if index < b.len() && b[index] == b'.' {
            index += 1;
            let start = index;
            while index < b.len() && b[index].is_ascii_digit() {
                index += 1;
            }
            let digits = &text[start..index];
            let padded = format!("{:0<3}", &digits[..digits.len().min(3)]);
            millis = padded.parse::<i64>().unwrap_or(0);
        }
    }
    let mut offset_minutes = 0;
    if index < b.len() && (b[index] == b'+' || b[index] == b'-') {
        let rest: Vec<u8> = b[index + 1..]
            .iter()
            .copied()
            .filter(|c| *c != b':')
            .collect();
        let value = |r: &[u8]| r.iter().fold(0, |v, c| v * 10 + i64::from(c - b'0'));
        offset_minutes = value(&rest[0..2]) * 60 + value(&rest[2..4]);
        if b[index] == b'-' {
            offset_minutes = -offset_minutes;
        }
    }
    Some(
        days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1000 + millis
            - offset_minutes * 60_000,
    )
}

/// `new Date(ms).toISOString()` without the milliseconds.
fn iso_seconds(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000) / 1000;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

// ---- The entry point -----------------------------------------------------------------------------

/// `repairPaywall`: repairs a lenient paywall document into a valid one.
pub fn repair_paywall(input: &Value, opts: &RepairOptions) -> Repaired {
    let empty = Map::new();
    let doc = input.as_object().unwrap_or(&empty);
    let locale = text(doc.get("default_locale"))
        .map(str::to_owned)
        .or_else(|| opts.locale.clone())
        .unwrap_or_else(|| "en_US".to_owned());
    let locs = obj(doc.get("components_localizations")).unwrap_or(&empty);
    let base = obj(doc.get("components_config"))
        .and_then(|config| obj(config.get("base")))
        .unwrap_or(&empty);
    let bg_raw = nn(base, &["background"])
        .or_else(|| nn(doc, &["background", "background_color"]))
        .cloned()
        .or_else(|| opts.colors.background.clone().map(Value::String));
    let bg_hex = match &bg_raw {
        Some(Value::String(s)) if hex8(s).is_some() => Some(s.clone()),
        Some(Value::Object(v)) if text(v.get("type")) == Some("color") => v
            .get("value")
            .and_then(|value| value.get("light"))
            .and_then(|light| text(light.get("value")))
            .and_then(hex8)
            .map(|hex| format!("#{}", &hex[1..7])),
        _ => None,
    };
    let mut colors = opts.colors.clone();
    if let Some(bg) = bg_hex {
        colors.background = Some(bg);
    }
    let local_strings = obj(locs.get(&locale));
    let mut r = R::new(opts, &locale, &colors, local_strings);

    // The main stack: components_config.base.stack, or the short form's `components`.
    let mut raw_stack = match obj(base.get("stack")) {
        Some(stack) => stack.clone(),
        None => {
            let components = match (doc.get("components"), doc.get("stack")) {
                (Some(Value::Array(c)), _) | (_, Some(Value::Array(c))) => Value::Array(c.clone()),
                _ => json!([]),
            };
            into_obj(json!({
                "components": components, "spacing": 18,
                "padding": {"top": 24, "bottom": 24, "leading": 20, "trailing": 20},
            }))
        }
    };
    if raw_stack.get("size").is_none_or(Value::is_null) {
        raw_stack.insert(
            "size".to_owned(),
            json!({"width": "fill", "height": "fill"}),
        );
    }
    let mut stack = stack_c(&mut r, &raw_stack, 16.0);
    // A sticky footer given inside the main components moves to base.sticky_footer.
    let mut footer: Option<Value> = None;
    if let Some(components) = stack["components"].as_array_mut()
        && let Some(index) = components.iter().position(|c| c["type"] == "sticky_footer")
    {
        footer = Some(components.remove(index));
        r.fix("Moved the sticky footer out of the main stack.");
    }
    let raw_footer = match (obj(base.get("sticky_footer")), doc.get("footer")) {
        (Some(f), _) => Some(f.clone()),
        (None, Some(Value::Array(c))) => Some(into_obj(json!({"components": c}))),
        (None, Some(Value::Object(f))) => Some(f.clone()),
        _ => None,
    };
    if let Some(raw_footer) = raw_footer {
        let id = r.id(&raw_footer, "f");
        let footer_stack = match obj(raw_footer.get("stack")) {
            Some(stack) => stack_c(&mut r, stack, 0.0),
            None => {
                let mut lenient = raw_footer.clone();
                lenient.remove("id");
                lenient.insert("type".to_owned(), json!("stack"));
                if lenient.get("spacing").is_none_or(Value::is_null) {
                    lenient.insert("spacing".to_owned(), json!(12));
                }
                if lenient.get("padding").is_none_or(Value::is_null) {
                    lenient.insert(
                        "padding".to_owned(),
                        json!({"top": 16, "bottom": 16, "leading": 20, "trailing": 20}),
                    );
                }
                stack_c(&mut r, &lenient, 0.0)
            }
        };
        footer = Some(json!({"id": id, "type": "sticky_footer", "stack": footer_stack}));
    }

    // Packages: when there are none, add the offering's packages as a plan list at the end of the
    // main stack.
    let packages = count_in(&stack, footer.as_ref(), "package");
    if packages.is_empty() {
        let list = plan_list(&mut r, None);
        if let Some(components) = stack["components"].as_array_mut() {
            components.push(list);
        }
        r.fix("Added the offering's packages as a plan list.");
    } else if !packages
        .iter()
        .any(|p| truthy(p.get("is_selected_by_default")))
    {
        // Exactly one package selected by default.
        let target = packages
            .iter()
            .position(|p| text(p.get("package_id")).is_some_and(|id| has(id, &["annual", "year"])))
            .unwrap_or(0);
        let mut index = 0;
        let mut select = |i: usize, p: &mut Obj| {
            if i == target {
                p.insert("is_selected_by_default".to_owned(), json!(true));
            }
        };
        for_each_mut(&mut stack, "package", &mut index, &mut select);
        if let Some(footer) = footer.as_mut() {
            for_each_mut(footer, "package", &mut index, &mut select);
        }
        r.fix("Selected a package by default.");
    }
    // A purchase button: when there is none, a sticky footer with one and a restore button.
    if count_in(&stack, footer.as_ref(), "purchase_button").is_empty() {
        let mut fs = match footer.as_mut() {
            Some(footer) => footer["stack"].take(),
            None => {
                let bg = r.bg.clone();
                let lenient = into_obj(json!({
                    "spacing": 12, "padding": {"top": 16, "bottom": 16, "leading": 20, "trailing": 20}, "background": bg,
                }));
                stack_c(&mut r, &lenient, 0.0)
            }
        };
        let purchase = purchase_c(&mut r, &into_obj(json!({"text": "Continue"})));
        if let Some(components) = fs["components"].as_array_mut() {
            components.insert(0, purchase);
        }
        let mut buttons = Vec::new();
        find_all(&fs, "button", &mut buttons);
        if buttons.is_empty() {
            let restore = button_c(&mut r, &into_obj(json!({"action": "restore"})));
            if let Some(components) = fs["components"].as_array_mut() {
                components.push(restore);
            }
        }
        match footer.as_mut() {
            Some(footer) => footer["stack"] = fs,
            None => {
                let id = r.b.id("f");
                footer = Some(json!({"id": id, "type": "sticky_footer", "stack": fs}));
            }
        }
        r.fix("Added a purchase button.");
    }

    let mut strings = local_strings.cloned().unwrap_or_default();
    for (key, value) in r.b.strings() {
        strings.insert(key.clone(), value.clone());
    }
    let mut localizations = Map::new();
    localizations.insert(locale.clone(), Value::Object(strings));
    for (l, t) in locs {
        if *l != locale && t.is_object() {
            localizations.insert(l.clone(), t.clone());
        }
    }
    let bg = r.bg.clone();
    let background = background_of(
        &mut r,
        nn(base, &["background"]).or_else(|| nn(doc, &["background", "background_color"])),
        Some(&bg),
    );
    let name = text(doc.get("name")).map(str::to_owned);
    let mut base_out = Map::new();
    base_out.insert("stack".to_owned(), stack);
    if let Some(footer) = footer {
        base_out.insert("sticky_footer".to_owned(), footer);
    }
    base_out.insert("background".to_owned(), background);
    Repaired {
        doc: json!({
            "components_config": {"base": base_out},
            "components_localizations": localizations,
            "default_locale": locale,
        }),
        fixes: r.fixes,
        name,
    }
}

/// Every type [`repair_paywall`] reads: the SDK's own and the short forms.
pub fn lenient_types() -> Vec<&'static str> {
    COMPONENT_TYPES
        .iter()
        .copied()
        .chain(LENIENT_TYPES)
        .collect()
}

#[cfg(test)]
mod tests {
    //! The repair cases of `packages/core/test/paywalls.test.ts`.
    use super::*;
    use crate::{ValidateOptions, validate_paywall};

    const ICONS: &str = "https://api.example.com/assets/icons";

    fn options(packages: Option<&[&str]>) -> RepairOptions {
        RepairOptions {
            packages: packages.map(|p| p.iter().map(|id| (*id).to_owned()).collect()),
            icon_base_url: ICONS.to_owned(),
            now: 1_767_225_600_000,
            ..RepairOptions::default()
        }
    }

    fn all_components(doc: &Value) -> Vec<Obj> {
        let mut out = Vec::new();
        fn walk(x: &Value, out: &mut Vec<Obj>) {
            match x {
                Value::Array(items) => items.iter().for_each(|item| walk(item, out)),
                Value::Object(map) => {
                    if map
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|t| COMPONENT_TYPES.contains(&t))
                    {
                        out.push(map.clone());
                    }
                    for (key, value) in map {
                        if key != "overrides" {
                            walk(value, out);
                        }
                    }
                }
                _ => {}
            }
        }
        walk(&doc["components_config"], &mut out);
        out
    }

    fn package_pairs(doc: &Value) -> Vec<(String, bool)> {
        all_components(doc)
            .iter()
            .filter(|c| c["type"] == "package")
            .map(|p| {
                (
                    p["package_id"].as_str().unwrap().to_owned(),
                    p["is_selected_by_default"] == true,
                )
            })
            .collect()
    }

    #[test]
    fn adds_packages_and_a_purchase_button_when_the_model_left_them_out() {
        let r = repair_paywall(
            &json!({"components": [{"type": "text", "text": "Hi"}]}),
            &options(Some(&["$rc_weekly", "$rc_annual"])),
        );
        assert_eq!(
            validate_paywall(&r.doc, &ValidateOptions::default()).errors,
            vec![]
        );
        assert_eq!(
            package_pairs(&r.doc),
            vec![
                ("$rc_weekly".to_owned(), false),
                ("$rc_annual".to_owned(), true)
            ]
        );
        assert!(r.doc["components_config"]["base"]["sticky_footer"].is_object());
        for fix in [
            "Added the offering's packages as a plan list.",
            "Added a purchase button.",
        ] {
            assert!(r.fixes.contains(&fix.to_owned()), "{:?}", r.fixes);
        }
    }

    #[test]
    fn keeps_a_valid_paywall_valid_and_its_texts() {
        let doc = crate::gallery::build(
            "tiers_tabs",
            &crate::TemplateInput {
                icon_base_url: Some(ICONS.to_owned()),
                ..crate::TemplateInput::default()
            },
        )
        .expect("tiers_tabs");
        let r = repair_paywall(&doc, &options(None));
        assert_eq!(
            validate_paywall(&r.doc, &ValidateOptions::default()).errors,
            vec![]
        );
        let before = doc["components_localizations"]["en_US"]
            .as_object()
            .unwrap();
        let after = &r.doc["components_localizations"]["en_US"];
        let mut keys = Vec::new();
        fn lids(x: &Value, out: &mut Vec<String>) {
            match x {
                Value::Array(items) => items.iter().for_each(|item| lids(item, out)),
                Value::Object(map) => {
                    for (key, value) in map {
                        if (key == "text_lid" || key == "url_lid") && value.is_string() {
                            out.push(value.as_str().unwrap().to_owned());
                        } else {
                            lids(value, out);
                        }
                    }
                }
                _ => {}
            }
        }
        lids(&doc["components_config"], &mut keys);
        assert!(!keys.is_empty());
        for key in keys {
            assert_eq!(after[&key], before[&key], "{key}");
        }
    }

    #[test]
    fn turns_a_sloppy_model_answer_into_a_valid_paywall_bound_to_the_offering() {
        let sloppy = json!({
            "name": "Calm",
            "background": "#F7F3EE",
            "components": [
                {"type": "title", "text": "Breathe easier with Calm"},
                {"type": "text", "text": "Sleep better in 7 days", "font_size": "subtitle", "color": "teal", "font_weight": 600},
                {"type": "features", "items": [{"icon": "sleep", "text": "Sleep stories"}, {"icon": "meditation", "text": "Guided meditations"}, "Offline listening"]},
                {"type": "timeline", "items": [{"icon": "lock-open", "title": "Today", "description": "Full access"}, {"title": "Day 5", "icon": "notification"}]},
                {"type": "hstack", "components": [{"type": "icon", "icon_name": "star", "color": "#f5a524"}], "padding": [4, 8], "corner_radius": "12"},
                {"type": "confetti", "amount": 99},
                {"type": "image"},
                {"type": "package", "package_id": "yearly_plan", "label": "Yearly"},
                {"type": "package", "package_id": "monthly", "label": "Monthly"},
            ],
            "footer": [{"type": "cta", "text": "Start free trial"}, {"type": "button", "action": "restore"}],
        });
        let packages = ["$rc_annual", "$rc_monthly"];
        let r = repair_paywall(&sloppy, &options(Some(&packages)));
        let validation = validate_paywall(
            &r.doc,
            &ValidateOptions {
                packages: Some(packages.iter().map(|p| (*p).to_owned()).collect()),
            },
        );
        assert_eq!(validation.errors, vec![]);
        assert_eq!(r.name.as_deref(), Some("Calm"));
        assert_eq!(
            package_pairs(&r.doc),
            vec![
                ("$rc_annual".to_owned(), true),
                ("$rc_monthly".to_owned(), false)
            ]
        );
        let all = all_components(&r.doc);
        assert_eq!(
            all.iter()
                .filter(|c| c["type"] == "purchase_button")
                .count(),
            1
        );
        assert!(all.iter().any(|c| c["type"] == "timeline"));
        let icons: Vec<&str> = all
            .iter()
            .filter(|c| c["type"] == "icon")
            .filter_map(|c| c["icon_name"].as_str())
            .collect();
        for icon in ["moon", "leaf", "unlock", "bell", "star"] {
            assert!(icons.contains(&icon), "{icon} in {icons:?}");
        }
        let strings: Vec<&Value> = r.doc["components_localizations"]["en_US"]
            .as_object()
            .unwrap()
            .values()
            .collect();
        for text in [
            "Breathe easier with Calm",
            "Start free trial",
            "Offline listening",
        ] {
            assert!(strings.contains(&&json!(text)), "{text}");
        }
        let fixes = r.fixes.join("\n");
        let confetti = fixes.find("unknown type \"confetti\"").expect("confetti");
        let images = fixes.find("images without a URL").expect("images");
        assert!(confetti < images, "{fixes}");
        assert_eq!(
            r.doc["components_config"]["base"]["background"],
            json!({"type": "color", "value": {"light": {"type": "hex", "value": "#f7f3eeff"}}})
        );
        let ids: Vec<&str> = all
            .iter()
            .filter_map(|c| c.get("id").and_then(Value::as_str))
            .collect();
        let unique: HashSet<&&str> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn countdown_dates_round_trip() {
        assert_eq!(
            iso_millis("2026-12-31T10:00:00Z")
                .map(iso_seconds)
                .as_deref(),
            Some("2026-12-31T10:00:00Z")
        );
        assert_eq!(
            iso_millis("2026-12-31T10:00:00.5+01:00")
                .map(iso_seconds)
                .as_deref(),
            Some("2026-12-31T09:00:00Z")
        );
        assert_eq!(iso_seconds(0), "1970-01-01T00:00:00Z");
    }
}
