//! Validation of paywall components JSON, ported line for line from
//! `packages/core/src/paywalls/validate.ts`.
//!
//! An error makes the SDK fail to decode the paywall (it then shows its fallback paywall) or
//! renders it wrong (an empty text, a link that cannot open); a warning is something worth fixing
//! that the SDK tolerates. Unknown fields are ignored, as the SDK's decoders ignore them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::json::{is_resolved_https_url, is_url, js_in, js_json_stringify, js_trim};

/// The component types the SDK renders.
pub const COMPONENT_TYPES: [&str; 17] = [
    "text",
    "image",
    "icon",
    "stack",
    "button",
    "package",
    "purchase_button",
    "sticky_footer",
    "timeline",
    "tabs",
    "tab_control",
    "tab_control_button",
    "tab_control_toggle",
    "carousel",
    "video",
    "countdown",
    "web_view",
];

/// Stacks nested deeper than this are refused: the SDKs decode and lay out recursively, and a
/// deep tree exhausts the stack.
pub const MAX_STACK_DEPTH: usize = 40;

/// One problem found in a paywall document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaywallIssue {
    pub path: String,
    pub message: String,
    /// The id of the component the issue belongs to, when it belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
}

/// The result of `validate_paywall`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaywallValidation {
    pub valid: bool,
    pub errors: Vec<PaywallIssue>,
    pub warnings: Vec<PaywallIssue>,
}

/// Options for `validate_paywall`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidateOptions {
    /// Package identifiers of the paywall's offering; when given, packages that are not in it are
    /// warnings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
struct PackageRef {
    id: String,
    selected: bool,
    path: String,
    group: String,
}

struct Ctx<'a> {
    errors: Vec<PaywallIssue>,
    warnings: Vec<PaywallIssue>,
    ids: BTreeMap<String, String>,
    texts: BTreeSet<String>,
    urls: BTreeSet<String>,
    packages: Vec<PackageRef>,
    purchase_buttons: usize,
    comp: Option<String>,
    depth: usize,
    strings: Option<&'a Map<String, Value>>,
}

impl Ctx<'_> {
    fn err(&mut self, path: &str, message: impl Into<String>) {
        self.errors.push(PaywallIssue {
            path: path.to_owned(),
            message: message.into(),
            component_id: self.comp.clone(),
        });
    }

    fn warn(&mut self, path: &str, message: impl Into<String>) {
        self.warnings.push(PaywallIssue {
            path: path.to_owned(),
            message: message.into(),
            component_id: self.comp.clone(),
        });
    }

    /// A required key: present and not null (Swift `decode`, not `decodeIfPresent`).
    fn req(&mut self, o: &Map<String, Value>, k: &str, path: &str) -> bool {
        if o.get(k).is_none_or(Value::is_null) {
            self.err(&format!("{path}.{k}"), format!("{k} is required."));
            return false;
        }
        true
    }
}

fn present(o: &Map<String, Value>, k: &str) -> bool {
    o.get(k).is_some_and(|v| !v.is_null())
}

fn is_num(v: &Value) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}

fn is_int(v: &Value) -> bool {
    v.as_f64().is_some_and(|f| f.fract() == 0.0)
}

fn color_info(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(path, "A colour is an object with type and value.");
    };
    let kind = o.get("type");
    let kind_str = kind.and_then(Value::as_str);
    if !matches!(kind_str, Some("hex" | "alias" | "linear" | "radial")) {
        return c.err(
            &format!("{path}.type"),
            format!(
                "Colour type must be hex, alias, linear or radial, not {}.",
                js_json_stringify(kind)
            ),
        );
    }
    if kind_str == Some("hex") {
        let Some(value) = o.get("value").and_then(Value::as_str) else {
            return c.err(
                &format!("{path}.value"),
                "A hex colour needs a string value.",
            );
        };
        if !is_hex_colour(value) {
            c.warn(
                &format!("{path}.value"),
                format!("{value} is not a #rrggbb or #rrggbbaa colour."),
            );
        }
    } else if kind_str == Some("alias") {
        if !o.get("value").is_some_and(Value::is_string) {
            c.err(
                &format!("{path}.value"),
                "An alias colour needs a string value.",
            );
        }
    } else {
        let Some(points) = o.get("points").and_then(Value::as_array) else {
            return c.err(&format!("{path}.points"), "A gradient needs points.");
        };
        if kind_str == Some("linear") && !o.get("degrees").is_some_and(is_int) {
            c.err(
                &format!("{path}.degrees"),
                "degrees must be a whole number.",
            );
        }
        for (i, point) in points.iter().enumerate() {
            let Some(point) = point.as_object() else {
                c.err(
                    &format!("{path}.points[{i}].color"),
                    "A gradient point needs a colour string.",
                );
                continue;
            };
            if !point.get("color").is_some_and(Value::is_string) {
                c.err(
                    &format!("{path}.points[{i}].color"),
                    "A gradient point needs a colour string.",
                );
            } else if !point.get("percent").is_some_and(is_int) {
                c.err(
                    &format!("{path}.points[{i}].percent"),
                    "percent must be a whole number.",
                );
            }
        }
    }
}

fn is_hex_colour(value: &str) -> bool {
    let bytes = value.as_bytes();
    if !(bytes.len() == 7 || bytes.len() == 9) || bytes[0] != b'#' {
        return false;
    }
    bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

fn scheme(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "A colour scheme is an object with light (and optionally dark).",
        );
    };
    if !c.req(o, "light", path) {
        return;
    }
    color_info(c, &o["light"], &format!("{path}.light"));
    if present(o, "dark") {
        color_info(c, &o["dark"], &format!("{path}.dark"));
    }
}

fn size(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(path, "size is an object with width and height.");
    };
    for k in ["width", "height"] {
        if !c.req(o, k, path) {
            continue;
        }
        let Some(s) = o[k].as_object() else {
            c.warn(&format!("{path}.{k}"), "Unknown size; the SDK uses fit.");
            continue;
        };
        let kind = s.get("type").and_then(Value::as_str);
        if !matches!(kind, Some("fit" | "fill" | "fixed" | "relative")) {
            c.warn(&format!("{path}.{k}"), "Unknown size; the SDK uses fit.");
            continue;
        }
        if kind == Some("fixed")
            && !s
                .get("value")
                .is_some_and(|v| is_int(v) && v.as_f64().is_some_and(|n| n >= 0.0))
        {
            c.warn(
                &format!("{path}.{k}.value"),
                "A fixed size needs a whole, positive value; the SDK uses fit.",
            );
        }
        if kind == Some("relative") && !s.get("value").is_some_and(is_num) {
            c.warn(
                &format!("{path}.{k}.value"),
                "A relative size needs a number; the SDK uses fit.",
            );
        }
    }
}

fn padding(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "Padding and margin are objects with top, bottom, leading and trailing.",
        );
    };
    for k in ["top", "bottom", "leading", "trailing"] {
        if o.get(k).is_some_and(|v| !v.is_null() && !is_num(v)) {
            c.err(&format!("{path}.{k}"), format!("{k} must be a number."));
        }
    }
}

fn opt_padding(c: &mut Ctx, o: &Map<String, Value>, k: &str, path: &str) {
    if present(o, k) {
        padding(c, &o[k], &format!("{path}.{k}"));
    }
}

fn str_field(c: &mut Ctx, o: &Map<String, Value>, k: &str, path: &str, required: bool) {
    match o.get(k) {
        None | Some(Value::Null) => {
            if required {
                c.err(&format!("{path}.{k}"), format!("{k} is required."));
            }
        }
        Some(v) if !v.is_string() => {
            c.err(&format!("{path}.{k}"), format!("{k} must be a string."));
        }
        Some(_) => {}
    }
}

fn num_field(c: &mut Ctx, o: &Map<String, Value>, k: &str, path: &str, required: bool, int: bool) {
    match o.get(k) {
        None | Some(Value::Null) => {
            if required {
                c.err(&format!("{path}.{k}"), format!("{k} is required."));
            }
        }
        Some(v) if int && !is_int(v) => {
            c.err(
                &format!("{path}.{k}"),
                format!("{k} must be a whole number."),
            );
        }
        Some(v) if !int && !is_num(v) => {
            c.err(&format!("{path}.{k}"), format!("{k} must be a number."));
        }
        Some(_) => {}
    }
}

fn bool_field(c: &mut Ctx, o: &Map<String, Value>, k: &str, path: &str, required: bool) {
    match o.get(k) {
        None | Some(Value::Null) => {
            if required {
                c.err(&format!("{path}.{k}"), format!("{k} is required."));
            }
        }
        Some(v) if !v.is_boolean() => {
            c.err(
                &format!("{path}.{k}"),
                format!("{k} must be true or false."),
            );
        }
        Some(_) => {}
    }
}

fn border(c: &mut Ctx, v: Option<&Value>, path: &str) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let Some(o) = v.as_object() else {
        return c.err(path, "border is an object with color and width.");
    };
    if c.req(o, "color", path) {
        scheme(c, &o["color"], &format!("{path}.color"));
    }
    num_field(c, o, "width", path, true, false);
}

fn shadow(c: &mut Ctx, v: Option<&Value>, path: &str) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let Some(o) = v.as_object() else {
        return c.err(path, "shadow is an object with color, radius, x and y.");
    };
    if c.req(o, "color", path) {
        scheme(c, &o["color"], &format!("{path}.color"));
    }
    for k in ["radius", "x", "y"] {
        num_field(c, o, k, path, true, false);
    }
}

fn shape(c: &mut Ctx, v: Option<&Value>, path: &str, kinds: &[&str]) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let known = v
        .as_object()
        .and_then(|o| o.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kinds.contains(&kind));
    if !known {
        c.warn(
            path,
            format!(
                "Unknown shape; the SDK uses a plain rectangle. Use {}.",
                kinds.join(" or ")
            ),
        );
    }
}

/// Image and video masks: unlike other shapes, the SDK fails to decode one that is not an object.
fn mask_shape(c: &mut Ctx, v: Option<&Value>, path: &str) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    if !v.is_object() {
        return c.err(
            path,
            "mask_shape is an object with a type (rectangle, circle, concave or convex).",
        );
    }
    shape(
        c,
        Some(v),
        path,
        &["rectangle", "circle", "concave", "convex"],
    );
}

/// An optional list (decodeIfPresent of an array): anything but a list fails to decode.
fn opt_list(c: &mut Ctx, o: &Map<String, Value>, k: &str, path: &str) {
    if present(o, k) && !o[k].is_array() {
        c.err(&format!("{path}.{k}"), format!("{k} must be a list."));
    }
}

fn transition(c: &mut Ctx, v: Option<&Value>, path: &str) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "transition is an object with type and displacement_strategy.",
        );
    };
    c.req(o, "type", path);
    if c.req(o, "displacement_strategy", path) {
        let strategy = o["displacement_strategy"].as_str();
        if !matches!(strategy, Some("greedy" | "lazy")) {
            c.err(
                &format!("{path}.displacement_strategy"),
                "displacement_strategy must be greedy or lazy.",
            );
        }
    }
    if present(o, "animation") {
        let animation = &o["animation"];
        let p = format!("{path}.animation");
        let Some(a) = animation.as_object() else {
            return c.err(
                &p,
                "animation is an object with type, ms_delay and ms_duration.",
            );
        };
        c.req(a, "type", &p);
        num_field(c, a, "ms_delay", &p, true, true);
        num_field(c, a, "ms_duration", &p, true, true);
    }
}

fn image_urls(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "Image sources are an object with width, height, original, heic and heic_low_res.",
        );
    };
    num_field(c, o, "width", path, true, true);
    num_field(c, o, "height", path, true, true);
    for k in ["original", "heic", "heic_low_res"] {
        if !c.req(o, k, path) {
            continue;
        }
        if !is_url(&o[k]) {
            c.err(&format!("{path}.{k}"), format!("{k} must be a URL."));
        }
    }
}

fn theme_image(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "An image source is an object with light (and optionally dark).",
        );
    };
    if c.req(o, "light", path) {
        image_urls(c, &o["light"], &format!("{path}.light"));
    }
    if present(o, "dark") {
        image_urls(c, &o["dark"], &format!("{path}.dark"));
    }
}

fn video_urls(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "Video sources are an object with width, height and url.",
        );
    };
    num_field(c, o, "width", path, true, true);
    num_field(c, o, "height", path, true, true);
    if c.req(o, "url", path) && !is_url(&o["url"]) {
        c.err(&format!("{path}.url"), "url must be a URL.");
    }
}

fn theme_video(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "A video source is an object with light (and optionally dark).",
        );
    };
    if c.req(o, "light", path) {
        video_urls(c, &o["light"], &format!("{path}.light"));
    }
    if present(o, "dark") {
        video_urls(c, &o["dark"], &format!("{path}.dark"));
    }
}

fn background(c: &mut Ctx, v: Option<&Value>, path: &str) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let Some(o) = v.as_object() else {
        return c.err(path, "background is an object with a type.");
    };
    match o.get("type").and_then(Value::as_str) {
        Some("color") => {
            if c.req(o, "value", path) {
                scheme(c, &o["value"], &format!("{path}.value"));
            }
        }
        Some("image") => {
            if c.req(o, "value", path) {
                theme_image(c, &o["value"], &format!("{path}.value"));
            }
            str_field(c, o, "fit_mode", path, true);
        }
        Some("video") => {
            if c.req(o, "value", path) {
                theme_video(c, &o["value"], &format!("{path}.value"));
            }
            if c.req(o, "fallback_image", path) {
                theme_image(c, &o["fallback_image"], &format!("{path}.fallback_image"));
            }
            str_field(c, o, "fit_mode", path, true);
            bool_field(c, o, "loop", path, true);
            bool_field(c, o, "mute_audio", path, true);
        }
        _ => c.err(
            &format!("{path}.type"),
            format!(
                "Background type must be color, image or video, not {}.",
                js_json_stringify(o.get("type"))
            ),
        ),
    }
}

fn dimension(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "dimension is an object with type, alignment and distribution.",
        );
    };
    let kind = o.get("type").and_then(Value::as_str);
    if !matches!(kind, Some("vertical" | "horizontal" | "zlayer")) {
        return c.err(
            &format!("{path}.type"),
            "dimension.type must be vertical, horizontal or zlayer.",
        );
    }
    str_field(c, o, "alignment", path, true);
    if kind != Some("zlayer") {
        str_field(c, o, "distribution", path, true);
    }
    let allowed: &[&str] = match kind {
        Some("vertical") => &["leading", "center", "trailing"],
        Some("horizontal") => &["top", "center", "bottom"],
        _ => &[
            "center",
            "leading",
            "trailing",
            "top",
            "bottom",
            "top_leading",
            "top_trailing",
            "bottom_leading",
            "bottom_trailing",
        ],
    };
    if let Some(alignment) = o.get("alignment").and_then(Value::as_str)
        && !allowed.contains(&alignment)
    {
        c.warn(
            &format!("{path}.alignment"),
            format!(
                "A {} stack aligns {}.",
                kind.unwrap_or_default(),
                allowed.join(", ")
            ),
        );
    }
}

fn text_key(c: &mut Ctx, key: &Value, path: &str) {
    let Some(key) = key.as_str() else {
        return c.err(path, "A localization key must be a string.");
    };
    c.texts.insert(key.to_owned());
    let missing = c.strings.is_some_and(|strings| !js_in(strings, key));
    if missing {
        c.err(
            path,
            format!(
                "The default locale has no string \"{key}\"; the SDK would show an empty text."
            ),
        );
    }
}

fn url_key(c: &mut Ctx, key: &Value, path: &str) {
    let Some(key) = key.as_str() else {
        return c.err(path, "url_lid must be a string.");
    };
    c.urls.insert(key.to_owned());
    let state = c.strings.map(|strings| match strings.get(key) {
        Some(v) if is_url(v) => 1,
        Some(_) => 2,
        // `key in strings` sees Object.prototype members; they are not URL strings.
        None if js_in(strings, key) => 2,
        None => 0,
    });
    match state {
        Some(0) => c.err(path, format!("The default locale has no URL \"{key}\".")),
        Some(2) => c.err(
            path,
            format!("The string \"{key}\" must be a URL for this link to open."),
        ),
        _ => {}
    }
}

#[derive(Clone, Copy)]
enum Partial {
    Text,
    Stack,
    Image,
    Icon,
    Visible,
}

/// Overrides: an array of `{ conditions: [...], properties: {...} }`; the partial properties are
/// checked like the full ones.
fn overrides(c: &mut Ctx, v: Option<&Value>, path: &str, kind: Partial) {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return;
    };
    let Some(items) = v.as_array() else {
        return c.err(path, "overrides must be a list.");
    };
    for (i, item) in items.iter().enumerate() {
        let p = format!("{path}[{i}]");
        let Some(o) = item.as_object() else {
            c.err(
                &p,
                "An override is an object with conditions and properties.",
            );
            continue;
        };
        match o.get("conditions") {
            Some(Value::Array(conditions)) => {
                for (j, condition) in conditions.iter().enumerate() {
                    let typed = condition
                        .as_object()
                        .and_then(|condition| condition.get("type"))
                        .is_some_and(Value::is_string);
                    if !typed {
                        c.warn(
                            &format!("{p}.conditions[{j}]"),
                            "A condition needs a type; the SDK ignores this override.",
                        );
                    }
                }
            }
            _ => c.err(&format!("{p}.conditions"), "conditions must be a list."),
        }
        let Some(properties) = o.get("properties").and_then(Value::as_object) else {
            c.err(&format!("{p}.properties"), "properties is required.");
            continue;
        };
        partial(c, kind, properties, &format!("{p}.properties"));
    }
}

fn partial_common(c: &mut Ctx, o: &Map<String, Value>, path: &str) {
    if present(o, "visible") && !o["visible"].is_boolean() {
        c.err(&format!("{path}.visible"), "visible must be true or false.");
    }
    if present(o, "size") {
        size(c, &o["size"], &format!("{path}.size"));
    }
    opt_padding(c, o, "padding", path);
    opt_padding(c, o, "margin", path);
}

fn partial(c: &mut Ctx, kind: Partial, o: &Map<String, Value>, path: &str) {
    partial_common(c, o, path);
    match kind {
        Partial::Visible => {}
        Partial::Text => {
            if present(o, "text_lid") {
                text_key(c, &o["text_lid"], &format!("{path}.text_lid"));
            }
            for k in ["color", "background_color"] {
                if present(o, k) {
                    scheme(c, &o[k], &format!("{path}.{k}"));
                }
            }
            // A partial text decodes font_size as a plain number (no named sizes).
            if present(o, "font_size") && !is_num(&o["font_size"]) {
                c.err(
                    &format!("{path}.font_size"),
                    "font_size in an override must be a number.",
                );
            }
            for k in ["font_weight", "horizontal_alignment", "font_name"] {
                str_field(c, o, k, path, false);
            }
        }
        Partial::Stack => {
            if present(o, "dimension") {
                dimension(c, &o["dimension"], &format!("{path}.dimension"));
            }
            if present(o, "spacing") && !is_num(&o["spacing"]) {
                c.err(&format!("{path}.spacing"), "spacing must be a number.");
            }
            if present(o, "background_color") {
                scheme(
                    c,
                    &o["background_color"],
                    &format!("{path}.background_color"),
                );
            }
            background(c, o.get("background"), &format!("{path}.background"));
            border(c, o.get("border"), &format!("{path}.border"));
            shadow(c, o.get("shadow"), &format!("{path}.shadow"));
            shape(
                c,
                o.get("shape"),
                &format!("{path}.shape"),
                &["rectangle", "pill"],
            );
            if present(o, "badge") {
                badge(c, &o["badge"], &format!("{path}.badge"));
            }
        }
        Partial::Image => {
            if present(o, "source") {
                theme_image(c, &o["source"], &format!("{path}.source"));
            }
            if present(o, "color_overlay") {
                scheme(c, &o["color_overlay"], &format!("{path}.color_overlay"));
            }
            border(c, o.get("border"), &format!("{path}.border"));
            shadow(c, o.get("shadow"), &format!("{path}.shadow"));
        }
        Partial::Icon => {
            if present(o, "color") {
                scheme(c, &o["color"], &format!("{path}.color"));
            }
        }
    }
}

fn badge(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(path, "badge is an object with style, alignment and stack.");
    };
    str_field(c, o, "style", path, true);
    str_field(c, o, "alignment", path, true);
    if c.req(o, "stack", path) {
        stack(
            c,
            &o["stack"],
            &format!("{path}.stack"),
            &format!("{path}.stack"),
        );
    }
}

fn base(c: &mut Ctx, o: &Map<String, Value>, path: &str, expected: &str) {
    if o.get("type").and_then(Value::as_str) != Some(expected) {
        c.err(
            &format!("{path}.type"),
            format!("type must be \"{expected}\"."),
        );
    }
    if present(o, "visible") && !o["visible"].is_boolean() {
        c.err(&format!("{path}.visible"), "visible must be true or false.");
    }
    if present(o, "name") && !o["name"].is_string() {
        c.err(&format!("{path}.name"), "name must be a string.");
    }
    if present(o, "id") {
        match o["id"].as_str() {
            None => c.err(&format!("{path}.id"), "id must be a string."),
            Some(id) => {
                if let Some(previous) = c.ids.get(id).cloned() {
                    c.warn(
                        &format!("{path}.id"),
                        format!("The id \"{id}\" is also used at {previous}."),
                    );
                } else {
                    c.ids.insert(id.to_owned(), path.to_owned());
                }
            }
        }
    }
}

fn text_component(c: &mut Ctx, o: &Map<String, Value>, path: &str) {
    base(c, o, path, "text");
    if c.req(o, "text_lid", path) {
        text_key(c, &o["text_lid"], &format!("{path}.text_lid"));
    }
    str_field(c, o, "font_weight", path, true);
    if c.req(o, "color", path) {
        scheme(c, &o["color"], &format!("{path}.color"));
    }
    if c.req(o, "font_size", path) && !is_num(&o["font_size"]) && !o["font_size"].is_string() {
        c.err(
            &format!("{path}.font_size"),
            "font_size must be a number or a named size such as heading_l.",
        );
    }
    str_field(c, o, "horizontal_alignment", path, true);
    if present(o, "background_color") {
        scheme(
            c,
            &o["background_color"],
            &format!("{path}.background_color"),
        );
    }
    if c.req(o, "size", path) {
        size(c, &o["size"], &format!("{path}.size"));
    }
    if c.req(o, "padding", path) {
        padding(c, &o["padding"], &format!("{path}.padding"));
    }
    if c.req(o, "margin", path) {
        padding(c, &o["margin"], &format!("{path}.margin"));
    }
    str_field(c, o, "font_name", path, false);
    num_field(c, o, "font_weight_int", path, false, true);
    overrides(
        c,
        o.get("overrides"),
        &format!("{path}.overrides"),
        Partial::Text,
    );
}

fn image_component(c: &mut Ctx, o: &Map<String, Value>, path: &str) {
    base(c, o, path, "image");
    if c.req(o, "source", path) {
        theme_image(c, &o["source"], &format!("{path}.source"));
    }
    if c.req(o, "size", path) {
        size(c, &o["size"], &format!("{path}.size"));
    }
    str_field(c, o, "fit_mode", path, true);
    str_field(c, o, "override_source_lid", path, false);
    mask_shape(c, o.get("mask_shape"), &format!("{path}.mask_shape"));
    if present(o, "color_overlay") {
        scheme(c, &o["color_overlay"], &format!("{path}.color_overlay"));
    }
    opt_padding(c, o, "padding", path);
    opt_padding(c, o, "margin", path);
    border(c, o.get("border"), &format!("{path}.border"));
    shadow(c, o.get("shadow"), &format!("{path}.shadow"));
    overrides(
        c,
        o.get("overrides"),
        &format!("{path}.overrides"),
        Partial::Image,
    );
}

fn icon_component(c: &mut Ctx, o: &Map<String, Value>, path: &str) {
    base(c, o, path, "icon");
    if c.req(o, "base_url", path) && !is_url(&o["base_url"]) {
        c.err(&format!("{path}.base_url"), "base_url must be a URL.");
    }
    str_field(c, o, "icon_name", path, true);
    if c.req(o, "formats", path) {
        match o["formats"].as_object() {
            None => c.err(
                &format!("{path}.formats"),
                "formats is an object with svg, png, heic and webp file names.",
            ),
            Some(formats) => {
                for k in ["svg", "png", "heic", "webp"] {
                    str_field(c, formats, k, &format!("{path}.formats"), true);
                }
            }
        }
    }
    if c.req(o, "size", path) {
        size(c, &o["size"], &format!("{path}.size"));
    }
    if c.req(o, "color", path) {
        scheme(c, &o["color"], &format!("{path}.color"));
    }
    opt_padding(c, o, "padding", path);
    opt_padding(c, o, "margin", path);
    if present(o, "icon_background") {
        let p = format!("{path}.icon_background");
        match o["icon_background"].as_object() {
            None => c.err(&p, "icon_background is an object with color and shape."),
            Some(b) => {
                if c.req(b, "color", &p) {
                    scheme(c, &b["color"], &format!("{p}.color"));
                }
                c.req(b, "shape", &p);
                shape(
                    c,
                    b.get("shape"),
                    &format!("{p}.shape"),
                    &["rectangle", "circle"],
                );
                border(c, b.get("border"), &format!("{p}.border"));
                shadow(c, b.get("shadow"), &format!("{p}.shadow"));
            }
        }
    }
    overrides(
        c,
        o.get("overrides"),
        &format!("{path}.overrides"),
        Partial::Icon,
    );
}

fn nested(c: &mut Ctx, path: &str, run: impl FnOnce(&mut Ctx)) {
    if c.depth >= MAX_STACK_DEPTH {
        return c.err(
            path,
            format!("Components are nested more than {MAX_STACK_DEPTH} deep."),
        );
    }
    c.depth += 1;
    run(c);
    c.depth -= 1;
}

fn stack(c: &mut Ctx, v: &Value, path: &str, group: &str) {
    let Some(o) = v.as_object() else {
        return c.err(path, "A stack is required here.");
    };
    nested(c, path, |c| stack_body(c, o, path, group));
}

fn stack_body(c: &mut Ctx, o: &Map<String, Value>, path: &str, group: &str) {
    let previous = c.comp.clone();
    if let Some(id) = o.get("id").and_then(Value::as_str) {
        c.comp = Some(id.to_owned());
    }
    base(c, o, path, "stack");
    match o.get("components") {
        Some(Value::Array(components)) => {
            for (i, component_value) in components.iter().enumerate() {
                component(
                    c,
                    component_value,
                    &format!("{path}.components[{i}]"),
                    group,
                );
            }
        }
        _ => c.err(&format!("{path}.components"), "components must be a list."),
    }
    if c.req(o, "dimension", path) {
        dimension(c, &o["dimension"], &format!("{path}.dimension"));
    }
    if c.req(o, "size", path) {
        size(c, &o["size"], &format!("{path}.size"));
    }
    if present(o, "spacing") && !is_num(&o["spacing"]) {
        c.err(&format!("{path}.spacing"), "spacing must be a number.");
    }
    if present(o, "background_color") {
        scheme(
            c,
            &o["background_color"],
            &format!("{path}.background_color"),
        );
    }
    background(c, o.get("background"), &format!("{path}.background"));
    if c.req(o, "padding", path) {
        padding(c, &o["padding"], &format!("{path}.padding"));
    }
    if c.req(o, "margin", path) {
        padding(c, &o["margin"], &format!("{path}.margin"));
    }
    shape(
        c,
        o.get("shape"),
        &format!("{path}.shape"),
        &["rectangle", "pill"],
    );
    border(c, o.get("border"), &format!("{path}.border"));
    shadow(c, o.get("shadow"), &format!("{path}.shadow"));
    if present(o, "badge") {
        badge(c, &o["badge"], &format!("{path}.badge"));
    }
    overrides(
        c,
        o.get("overrides"),
        &format!("{path}.overrides"),
        Partial::Stack,
    );
    c.comp = previous;
}

fn action(c: &mut Ctx, v: &Value, path: &str) {
    let Some(o) = v.as_object() else {
        return c.err(
            path,
            "action is an object with a type (restore_purchases, navigate_back or navigate_to).",
        );
    };
    let Some(kind) = o.get("type").and_then(Value::as_str) else {
        return c.err(
            path,
            "action is an object with a type (restore_purchases, navigate_back or navigate_to).",
        );
    };
    if ![
        "restore_purchases",
        "navigate_back",
        "navigate_to",
        "workflow",
        "close_workflow",
    ]
    .contains(&kind)
    {
        c.warn(
            &format!("{path}.type"),
            format!("Unknown action {kind}; the button does nothing."),
        );
    }
    if kind != "navigate_to" {
        return;
    }
    if !c.req(o, "destination", path) {
        return;
    }
    let Some(destination) = o["destination"].as_str() else {
        return c.err(
            &format!("{path}.destination"),
            "destination must be a string.",
        );
    };
    if ["terms", "privacy_policy", "url", "web_paywall_link"].contains(&destination) {
        if !c.req(o, "url", path) {
            return;
        }
        let Some(url) = o["url"].as_object() else {
            return c.err(
                &format!("{path}.url"),
                "url is an object with url_lid and method.",
            );
        };
        if c.req(url, "url_lid", &format!("{path}.url")) {
            url_key(c, &url["url_lid"], &format!("{path}.url.url_lid"));
        }
        str_field(c, url, "method", &format!("{path}.url"), true);
    } else if destination == "sheet" && present(o, "sheet") {
        let sheet_path = format!("{path}.sheet");
        let Some(sheet) = o["sheet"].as_object() else {
            return c.err(
                &sheet_path,
                "sheet is an object with id, stack and background_blur.",
            );
        };
        str_field(c, sheet, "id", &sheet_path, true);
        bool_field(c, sheet, "background_blur", &sheet_path, true);
        if c.req(sheet, "stack", &sheet_path) {
            stack(
                c,
                &sheet["stack"],
                &format!("{sheet_path}.stack"),
                &format!("{sheet_path}.stack"),
            );
        }
    } else if !["customer_center", "offer_code", "sheet"].contains(&destination) {
        c.warn(
            &format!("{path}.destination"),
            format!("Unknown destination {destination}."),
        );
    }
}

fn component(c: &mut Ctx, v: &Value, path: &str, group: &str) {
    let Some(o) = v.as_object() else {
        return c.err(path, "A component must be an object.");
    };
    let previous = c.comp.clone();
    if let Some(id) = o.get("id").and_then(Value::as_str) {
        c.comp = Some(id.to_owned());
    }
    let type_value = o.get("type");
    match type_value.and_then(Value::as_str) {
        Some("text") => text_component(c, o, path),
        Some("image") => image_component(c, o, path),
        Some("icon") => icon_component(c, o, path),
        Some("stack") => stack(c, v, path, group),
        Some("button") => {
            base(c, o, path, "button");
            action(
                c,
                o.get("action").unwrap_or(&Value::Null),
                &format!("{path}.action"),
            );
            if c.req(o, "stack", path) {
                stack(c, &o["stack"], &format!("{path}.stack"), group);
            }
            transition(c, o.get("transition"), &format!("{path}.transition"));
            opt_list(c, o, "state_updates", path);
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("package") => {
            base(c, o, path, "package");
            if c.req(o, "package_id", path) {
                match o["package_id"].as_str() {
                    None => c.err(
                        &format!("{path}.package_id"),
                        "package_id must be a string.",
                    ),
                    Some(id) => c.packages.push(PackageRef {
                        id: id.to_owned(),
                        selected: o
                            .get("is_selected_by_default")
                            .is_some_and(|v| v.as_bool() == Some(true)),
                        path: path.to_owned(),
                        group: group.to_owned(),
                    }),
                }
            }
            bool_field(c, o, "is_selected_by_default", path, true);
            str_field(c, o, "apple_promo_offer_product_code", path, false);
            bool_field(c, o, "haptic_feedback_enabled", path, false);
            if c.req(o, "stack", path) {
                stack(c, &o["stack"], &format!("{path}.stack"), group);
            }
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("purchase_button") => {
            base(c, o, path, "purchase_button");
            c.purchase_buttons += 1;
            if c.req(o, "stack", path) {
                stack(c, &o["stack"], &format!("{path}.stack"), group);
            }
            if present(o, "method") {
                let method = &o["method"];
                let method_object = method.as_object();
                let method_type = method_object
                    .and_then(|method| method.get("type"))
                    .and_then(Value::as_str);
                match (method_object, method_type) {
                    (Some(method), Some(kind)) => {
                        if [
                            "web_checkout",
                            "web_product_selection",
                            "custom_web_checkout",
                        ]
                        .contains(&kind)
                        {
                            bool_field(c, method, "auto_dismiss", &format!("{path}.method"), false);
                            str_field(c, method, "open_method", &format!("{path}.method"), false);
                        }
                    }
                    _ => c.err(
                        &format!("{path}.method"),
                        "method is an object with a type.",
                    ),
                }
                if method_type == Some("custom_web_checkout") {
                    match method_object
                        .and_then(|method| method.get("custom_url"))
                        .and_then(Value::as_object)
                    {
                        None => c.err(
                            &format!("{path}.method.custom_url"),
                            "custom_url is required for custom_web_checkout.",
                        ),
                        Some(custom_url) => {
                            if c.req(custom_url, "url_lid", &format!("{path}.method.custom_url")) {
                                url_key(
                                    c,
                                    &custom_url["url_lid"],
                                    &format!("{path}.method.custom_url.url_lid"),
                                );
                            }
                        }
                    }
                }
            }
            if present(o, "action") {
                let valid = o["action"].as_str().is_some_and(|action| {
                    ["in_app_checkout", "web_checkout", "web_product_selection"].contains(&action)
                });
                if !valid {
                    c.err(
                        &format!("{path}.action"),
                        "action must be in_app_checkout, web_checkout or web_product_selection.",
                    );
                }
            }
        }
        Some("sticky_footer") => {
            base(c, o, path, "sticky_footer");
            if c.req(o, "stack", path) {
                stack(c, &o["stack"], &format!("{path}.stack"), group);
            }
        }
        Some("timeline") => {
            base(c, o, path, "timeline");
            for k in ["item_spacing", "text_spacing", "column_gutter"] {
                num_field(c, o, k, path, false, false);
            }
            if c.req(o, "size", path) {
                size(c, &o["size"], &format!("{path}.size"));
            }
            if c.req(o, "padding", path) {
                padding(c, &o["padding"], &format!("{path}.padding"));
            }
            if c.req(o, "margin", path) {
                padding(c, &o["margin"], &format!("{path}.margin"));
            }
            match o.get("items") {
                Some(Value::Array(items)) => {
                    for (i, item) in items.iter().enumerate() {
                        let p = format!("{path}.items[{i}]");
                        let Some(item) = item.as_object() else {
                            c.err(&p, "A timeline item is an object with title and icon.");
                            continue;
                        };
                        if c.req(item, "title", &p) {
                            match item["title"].as_object() {
                                Some(title) => {
                                    text_component(c, title, &format!("{p}.title"));
                                }
                                None => {
                                    c.err(&format!("{p}.title"), "title must be a text component.")
                                }
                            }
                        }
                        if present(item, "description") {
                            match item["description"].as_object() {
                                Some(description) => {
                                    text_component(c, description, &format!("{p}.description"));
                                }
                                None => c.err(
                                    &format!("{p}.description"),
                                    "description must be a text component.",
                                ),
                            }
                        }
                        if c.req(item, "icon", &p) {
                            match item["icon"].as_object() {
                                Some(icon) => {
                                    icon_component(c, icon, &format!("{p}.icon"));
                                }
                                None => {
                                    c.err(&format!("{p}.icon"), "icon must be an icon component.")
                                }
                            }
                        }
                        if present(item, "connector") {
                            let connector_path = format!("{p}.connector");
                            let Some(connector) = item["connector"].as_object() else {
                                c.err(
                                    &connector_path,
                                    "connector is an object with width, color and margin.",
                                );
                                continue;
                            };
                            num_field(c, connector, "width", &connector_path, true, false);
                            if c.req(connector, "color", &connector_path) {
                                scheme(c, &connector["color"], &format!("{connector_path}.color"));
                            }
                            if c.req(connector, "margin", &connector_path) {
                                padding(
                                    c,
                                    &connector["margin"],
                                    &format!("{connector_path}.margin"),
                                );
                            }
                        }
                    }
                }
                _ => c.err(&format!("{path}.items"), "items must be a list."),
            }
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("tabs") => {
            base(c, o, path, "tabs");
            if c.req(o, "size", path) {
                size(c, &o["size"], &format!("{path}.size"));
            }
            if c.req(o, "padding", path) {
                padding(c, &o["padding"], &format!("{path}.padding"));
            }
            if c.req(o, "margin", path) {
                padding(c, &o["margin"], &format!("{path}.margin"));
            }
            background(c, o.get("background"), &format!("{path}.background"));
            shape(
                c,
                o.get("shape"),
                &format!("{path}.shape"),
                &["rectangle", "pill"],
            );
            border(c, o.get("border"), &format!("{path}.border"));
            shadow(c, o.get("shadow"), &format!("{path}.shadow"));
            if c.req(o, "control", path) {
                let control = o["control"].as_object();
                let control_type = control
                    .and_then(|control| control.get("type"))
                    .and_then(Value::as_str);
                if control.is_none()
                    || !["buttons", "toggle"].contains(&control_type.unwrap_or_default())
                {
                    c.err(
                        &format!("{path}.control.type"),
                        "control.type must be buttons or toggle.",
                    );
                }
                if let Some(control) = control {
                    let control_path = format!("{path}.control");
                    if c.req(control, "stack", &control_path) {
                        stack(
                            c,
                            &control["stack"],
                            &format!("{control_path}.stack"),
                            &format!("{control_path}.stack"),
                        );
                    }
                }
            }
            let mut ids = BTreeSet::new();
            match o.get("tabs") {
                Some(Value::Array(tabs)) if !tabs.is_empty() => {
                    for (i, tab) in tabs.iter().enumerate() {
                        let p = format!("{path}.tabs[{i}]");
                        let Some(tab) = tab.as_object() else {
                            c.err(&p, "A tab is an object with id and stack.");
                            continue;
                        };
                        str_field(c, tab, "id", &p, true);
                        if let Some(id) = tab.get("id").and_then(Value::as_str) {
                            ids.insert(id.to_owned());
                        }
                        str_field(c, tab, "name", &p, false);
                        // Packages in different tabs are separate selections.
                        if c.req(tab, "stack", &p) {
                            stack(c, &tab["stack"], &format!("{p}.stack"), &p);
                        }
                    }
                }
                _ => c.err(
                    &format!("{path}.tabs"),
                    "tabs must be a list with at least one tab.",
                ),
            }
            str_field(c, o, "default_tab_id", path, false);
            opt_list(c, o, "state_updates", path);
            if let Some(default_tab) = o.get("default_tab_id").and_then(Value::as_str)
                && !ids.contains(default_tab)
            {
                c.warn(
                    &format!("{path}.default_tab_id"),
                    format!("No tab has the id {default_tab}."),
                );
            }
            walk_tab_buttons(c, o.get("control").unwrap_or(&Value::Null), path, &ids);
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("tab_control") => base(c, o, path, "tab_control"),
        Some("tab_control_button") => {
            base(c, o, path, "tab_control_button");
            str_field(c, o, "tab_id", path, true);
            bool_field(c, o, "haptic_feedback_enabled", path, false);
            if c.req(o, "stack", path) {
                stack(c, &o["stack"], &format!("{path}.stack"), group);
            }
        }
        Some("tab_control_toggle") => {
            base(c, o, path, "tab_control_toggle");
            for k in [
                "thumb_color_on",
                "thumb_color_off",
                "track_color_on",
                "track_color_off",
            ] {
                if c.req(o, k, path) {
                    scheme(c, &o[k], &format!("{path}.{k}"));
                }
            }
            bool_field(c, o, "haptic_feedback_enabled", path, false);
        }
        Some("carousel") => {
            base(c, o, path, "carousel");
            if present(o, "size") {
                size(c, &o["size"], &format!("{path}.size"));
            }
            opt_padding(c, o, "padding", path);
            opt_padding(c, o, "margin", path);
            background(c, o.get("background"), &format!("{path}.background"));
            shape(
                c,
                o.get("shape"),
                &format!("{path}.shape"),
                &["rectangle", "pill"],
            );
            border(c, o.get("border"), &format!("{path}.border"));
            shadow(c, o.get("shadow"), &format!("{path}.shadow"));
            match o.get("pages") {
                Some(Value::Array(pages)) if !pages.is_empty() => {
                    for (i, page) in pages.iter().enumerate() {
                        stack(c, page, &format!("{path}.pages[{i}]"), group);
                    }
                }
                _ => c.err(
                    &format!("{path}.pages"),
                    "pages must be a list of stacks with at least one page.",
                ),
            }
            str_field(c, o, "page_alignment", path, true);
            for k in ["page_spacing", "page_peek", "initial_page_index"] {
                num_field(c, o, k, path, true, true);
            }
            bool_field(c, o, "loop", path, true);
            opt_list(c, o, "state_updates", path);
            if present(o, "auto_advance") {
                let p = format!("{path}.auto_advance");
                match o["auto_advance"].as_object() {
                    None => c.err(
                        &p,
                        "auto_advance is an object with ms_time_per_page and ms_transition_time.",
                    ),
                    Some(auto) => {
                        num_field(c, auto, "ms_time_per_page", &p, true, true);
                        num_field(c, auto, "ms_transition_time", &p, true, true);
                    }
                }
            }
            if present(o, "page_control") {
                let p = format!("{path}.page_control");
                match o["page_control"].as_object() {
                    None => c.err(&p, "page_control is an object."),
                    Some(control) => {
                        str_field(c, control, "position", &p, true);
                        num_field(c, control, "spacing", &p, true, true);
                        for k in ["default", "active"] {
                            if !c.req(control, k, &p) {
                                continue;
                            }
                            let indicator_path = format!("{p}.{k}");
                            let Some(indicator) = control[k].as_object() else {
                                c.err(
                                    &indicator_path,
                                    "An indicator is an object with width, height and color.",
                                );
                                continue;
                            };
                            num_field(c, indicator, "width", &indicator_path, true, true);
                            num_field(c, indicator, "height", &indicator_path, true, true);
                            if c.req(indicator, "color", &indicator_path) {
                                scheme(c, &indicator["color"], &format!("{indicator_path}.color"));
                            }
                        }
                        opt_padding(c, control, "padding", &p);
                        opt_padding(c, control, "margin", &p);
                        if present(control, "background_color") {
                            scheme(
                                c,
                                &control["background_color"],
                                &format!("{p}.background_color"),
                            );
                        }
                    }
                }
            }
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("video") => {
            base(c, o, path, "video");
            if c.req(o, "source", path) {
                theme_video(c, &o["source"], &format!("{path}.source"));
            }
            if present(o, "fallback_source") {
                theme_image(c, &o["fallback_source"], &format!("{path}.fallback_source"));
            }
            for k in ["show_controls", "auto_play", "loop", "mute_audio"] {
                bool_field(c, o, k, path, true);
            }
            if c.req(o, "size", path) {
                size(c, &o["size"], &format!("{path}.size"));
            }
            str_field(c, o, "fit_mode", path, true);
            opt_padding(c, o, "padding", path);
            opt_padding(c, o, "margin", path);
            mask_shape(c, o.get("mask_shape"), &format!("{path}.mask_shape"));
            if present(o, "color_overlay") {
                scheme(c, &o["color_overlay"], &format!("{path}.color_overlay"));
            }
            border(c, o.get("border"), &format!("{path}.border"));
            shadow(c, o.get("shadow"), &format!("{path}.shadow"));
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("countdown") => {
            base(c, o, path, "countdown");
            if c.req(o, "style", path) {
                match o["style"].as_object() {
                    Some(style) if style.get("type").and_then(Value::as_str) == Some("date") => {
                        let date = style.get("date").and_then(Value::as_str);
                        if !date.is_some_and(is_iso_date_time) {
                            c.err(
                                &format!("{path}.style.date"),
                                "date must be an ISO 8601 date and time, such as 2026-12-31T23:59:59Z.",
                            );
                        }
                    }
                    _ => c.err(
                        &format!("{path}.style"),
                        "style must be { \"type\": \"date\", \"date\": \"<ISO 8601>\" }.",
                    ),
                }
            }
            if c.req(o, "count_from", path) {
                let count_from = o["count_from"].as_str();
                if !matches!(count_from, Some("days" | "hours" | "minutes")) {
                    c.err(
                        &format!("{path}.count_from"),
                        "count_from must be days, hours or minutes.",
                    );
                }
            }
            if c.req(o, "countdown_stack", path) {
                stack(
                    c,
                    &o["countdown_stack"],
                    &format!("{path}.countdown_stack"),
                    group,
                );
            }
            if present(o, "end_stack") {
                stack(c, &o["end_stack"], &format!("{path}.end_stack"), group);
            }
            if present(o, "fallback") {
                stack(c, &o["fallback"], &format!("{path}.fallback"), group);
            }
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        Some("web_view") => {
            base(c, o, path, "web_view");
            if o.get("id")
                .and_then(Value::as_str)
                .is_none_or(|id| js_trim(id).is_empty())
            {
                c.err(&format!("{path}.id"), "A web view needs an id.");
            }
            num_field(c, o, "protocol_version", path, true, true);
            let has_fallback = o.get("fallback").is_some_and(Value::is_object);
            if o.get("protocol_version").is_some_and(is_int)
                && o["protocol_version"].as_f64() != Some(1.0)
                && !has_fallback
            {
                c.err(
                    &format!("{path}.protocol_version"),
                    "The SDKs support web view protocol_version 1; another version needs a fallback component.",
                );
            }
            if has_fallback {
                let fallback_path = format!("{path}.fallback");
                nested(c, &fallback_path, |c| {
                    component(c, &o["fallback"], &fallback_path, group)
                });
            } else {
                c.warn(
                    &format!("{path}.fallback"),
                    "Without a fallback component, the paywall fails to load on watchOS, tvOS and SDKs without web views.",
                );
            }
            if c.req(o, "url", path) {
                let ok = o["url"].as_str().is_some_and(is_resolved_https_url);
                if !ok {
                    c.err(
                        &format!("{path}.url"),
                        "A web view needs a resolved https URL.",
                    );
                }
            }
            if c.req(o, "size", path) {
                size(c, &o["size"], &format!("{path}.size"));
            }
            overrides(
                c,
                o.get("overrides"),
                &format!("{path}.overrides"),
                Partial::Visible,
            );
        }
        _ => {
            if o.get("fallback").is_some_and(Value::is_object) {
                c.warn(
                    &format!("{path}.type"),
                    format!(
                        "Unknown component type {}; the SDK shows its fallback.",
                        js_json_stringify(type_value)
                    ),
                );
                let fallback_path = format!("{path}.fallback");
                nested(c, &fallback_path, |c| {
                    component(c, &o["fallback"], &fallback_path, group)
                });
            } else {
                c.err(
                    &format!("{path}.type"),
                    format!(
                        "Unknown component type {}. Use one of: {}.",
                        js_json_stringify(type_value),
                        COMPONENT_TYPES.join(", ")
                    ),
                );
            }
        }
    }
    c.comp = previous;
}

fn walk_tab_buttons(c: &mut Ctx, value: &Value, path: &str, ids: &BTreeSet<String>) {
    if let Some(array) = value.as_array() {
        for item in array {
            walk_tab_buttons(c, item, path, ids);
        }
        return;
    }
    let Some(o) = value.as_object() else {
        return;
    };
    if o.get("type").and_then(Value::as_str) == Some("tab_control_button")
        && let Some(tab_id) = o.get("tab_id").and_then(Value::as_str)
        && !ids.contains(tab_id)
    {
        c.err(
            &format!("{path}.control"),
            format!("A tab button points to the tab {tab_id}, which does not exist."),
        );
    }
    for child in o.values() {
        walk_tab_buttons(c, child, path, ids);
    }
}

/// `Date.parse(text)` for the ISO 8601 forms a countdown date takes; `false` for anything else.
pub(crate) fn is_iso_date_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 10
        || !bytes[0..4].iter().all(u8::is_ascii_digit)
        || bytes[4] != b'-'
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != b'-'
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    fn digits(bytes: &[u8]) -> u32 {
        bytes
            .iter()
            .fold(0, |value, byte| value * 10 + u32::from(byte - b'0'))
    }
    let year = digits(&bytes[0..4]);
    let month = digits(&bytes[5..7]);
    let day = digits(&bytes[8..10]);
    if month == 0 || month > 12 || day == 0 || day > days_in_month(year, month) {
        return false;
    }
    if bytes.len() == 10 {
        return true;
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') || bytes.len() < 16 {
        return false;
    }
    if !bytes[11..13].iter().all(u8::is_ascii_digit)
        || !bytes[14..16].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let hour = digits(&bytes[11..13]);
    let minute = digits(&bytes[14..16]);
    if bytes[13] != b':' || hour > 23 || minute > 59 {
        return false;
    }
    let mut index = 16;
    if index + 3 <= bytes.len() && bytes[index] == b':' {
        if !bytes[index + 1..index + 3].iter().all(u8::is_ascii_digit) {
            return false;
        }
        let second = digits(&bytes[index + 1..index + 3]);
        if second > 59 {
            return false;
        }
        index += 3;
        if index < bytes.len() && bytes[index] == b'.' {
            index += 1;
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index == start {
                return false;
            }
        }
    }
    if index == bytes.len() {
        return true;
    }
    match bytes[index] {
        b'Z' | b'z' => index + 1 == bytes.len(),
        b'+' | b'-' => {
            let rest = &bytes[index + 1..];
            match rest.len() {
                5 => {
                    rest[2] == b':'
                        && rest[0..2].iter().all(u8::is_ascii_digit)
                        && rest[3..5].iter().all(u8::is_ascii_digit)
                }
                4 => rest.iter().all(u8::is_ascii_digit),
                _ => false,
            }
        }
        _ => false,
    }
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

/// Validate `{ components_config, components_localizations, default_locale }`. Errors make the SDK
/// fail or render a broken paywall; publishing is refused while there are any.
pub fn validate_paywall(doc: &Value, opts: &ValidateOptions) -> PaywallValidation {
    let document = doc.as_object();
    let locs = document
        .and_then(|d| d.get("components_localizations"))
        .and_then(Value::as_object);
    let locale = document
        .and_then(|d| d.get("default_locale"))
        .and_then(Value::as_str)
        .unwrap_or("en_US")
        .to_owned();
    let strings = locs
        .and_then(|locs| locs.get(&locale))
        .and_then(Value::as_object);
    let mut c = Ctx {
        errors: Vec::new(),
        warnings: Vec::new(),
        ids: BTreeMap::new(),
        texts: BTreeSet::new(),
        urls: BTreeSet::new(),
        packages: Vec::new(),
        purchase_buttons: 0,
        comp: None,
        depth: 0,
        strings,
    };
    if let Some(default_locale) = document.and_then(|d| d.get("default_locale"))
        && !default_locale.is_string()
    {
        c.err(
            "default_locale",
            "default_locale must be a locale id such as en_US.",
        );
    }
    match locs {
        None => c.err(
            "components_localizations",
            "components_localizations is required: { \"en_US\": { \"key\": \"text\" } }.",
        ),
        Some(locs) => {
            if strings.is_none() {
                c.err(
                    &format!("components_localizations.{locale}"),
                    format!("The default locale {locale} has no strings."),
                );
            }
            // The SDK decodes every locale: one bad value anywhere fails the whole paywall.
            for (loc, table) in locs {
                let Some(table) = table.as_object() else {
                    c.err(
                        &format!("components_localizations.{loc}"),
                        "A locale's strings are an object of key to text.",
                    );
                    continue;
                };
                for (key, value) in table {
                    if value.is_string() {
                        continue;
                    }
                    if value.is_object() {
                        theme_image(
                            &mut c,
                            value,
                            &format!("components_localizations.{loc}.{key}"),
                        );
                    } else {
                        c.err(
                            &format!("components_localizations.{loc}.{key}"),
                            "A localized value is a string or image sources.",
                        );
                    }
                }
            }
        }
    }
    if let Some(exit_offers) = document.and_then(|d| d.get("exit_offers"))
        && !exit_offers.is_null()
    {
        match exit_offers.as_object() {
            None => c.err("exit_offers", "exit_offers is an object with dismiss."),
            Some(exit_offers) => {
                if let Some(dismiss) = exit_offers.get("dismiss")
                    && !dismiss.is_null()
                {
                    match dismiss.as_object() {
                        None => c.err(
                            "exit_offers.dismiss",
                            "exit_offers.dismiss is an object with offering_id.",
                        ),
                        Some(dismiss) => {
                            str_field(&mut c, dismiss, "offering_id", "exit_offers.dismiss", true);
                        }
                    }
                }
            }
        }
    }
    let base_object = document
        .and_then(|d| d.get("components_config"))
        .and_then(Value::as_object)
        .and_then(|config| config.get("base"))
        .and_then(Value::as_object);
    let Some(base_object) = base_object else {
        c.err(
            "components_config.base",
            "components_config.base is required.",
        );
        return PaywallValidation {
            valid: false,
            errors: c.errors,
            warnings: c.warnings,
        };
    };
    if c.req(base_object, "stack", "components_config.base") {
        stack(
            &mut c,
            &base_object["stack"],
            "components_config.base.stack",
            "components_config.base.stack",
        );
    }
    if present(base_object, "sticky_footer") {
        let p = "components_config.base.sticky_footer";
        match base_object["sticky_footer"].as_object() {
            None => c.err(p, "sticky_footer is an object with a stack."),
            Some(footer) => {
                if c.req(footer, "stack", p) {
                    stack(
                        &mut c,
                        &footer["stack"],
                        &format!("{p}.stack"),
                        &format!("{p}.stack"),
                    );
                }
            }
        }
    }
    if present(base_object, "header") {
        let p = "components_config.base.header";
        match base_object["header"].as_object() {
            None => c.err(p, "header is an object with a stack."),
            Some(header) => {
                if c.req(header, "stack", p) {
                    stack(
                        &mut c,
                        &header["stack"],
                        &format!("{p}.stack"),
                        &format!("{p}.stack"),
                    );
                }
            }
        }
    }
    if c.req(base_object, "background", "components_config.base") {
        background(
            &mut c,
            Some(&base_object["background"]),
            "components_config.base.background",
        );
    }

    // What renders wrong without failing to decode.
    if c.purchase_buttons == 0 {
        c.warnings.push(PaywallIssue {
            path: "components_config.base".to_owned(),
            message: "There is no purchase button, so the paywall cannot sell anything.".to_owned(),
            component_id: None,
        });
    }
    if c.packages.is_empty() {
        c.warnings.push(PaywallIssue {
            path: "components_config.base".to_owned(),
            message:
                "There are no packages; the purchase button buys nothing unless one is selected."
                    .to_owned(),
            component_id: None,
        });
    }
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, package) in c.packages.iter().enumerate() {
        match groups.iter_mut().find(|(group, _)| group == &package.group) {
            Some((_, members)) => members.push(index),
            None => groups.push((package.group.clone(), vec![index])),
        }
    }
    for (_, members) in &groups {
        let selected: Vec<&PackageRef> = members
            .iter()
            .map(|index| &c.packages[*index])
            .filter(|package| package.selected)
            .collect();
        if selected.len() > 1 {
            let ids = selected
                .iter()
                .map(|package| package.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            c.warnings.push(PaywallIssue {
                path: selected[1].path.clone(),
                message: format!(
                    "More than one package is selected by default ({ids}); the first one wins."
                ),
                component_id: None,
            });
        }
    }
    if let Some(packages) = &opts.packages {
        for package in &c.packages {
            if !packages.iter().any(|id| id == &package.id) {
                c.warnings.push(PaywallIssue {
                    path: format!("{}.package_id", package.path),
                    message: format!(
                        "The offering has no package {}; the SDK hides this package.",
                        package.id
                    ),
                    component_id: None,
                });
            }
        }
    }
    // Other locales: a missing string falls back to the default locale when the server publishes
    // (`fill_locales`).
    if let (Some(locs), Some(strings)) = (locs, strings) {
        for (loc, table) in locs {
            if loc == &locale {
                continue;
            }
            let Some(table) = table.as_object() else {
                continue;
            };
            let missing = c
                .texts
                .iter()
                .filter(|key| {
                    let base_is_not_empty = strings
                        .get(*key)
                        .is_none_or(|value| value.as_str() != Some(""));
                    match table.get(*key) {
                        None => true,
                        Some(value) => value.as_str() == Some("") && base_is_not_empty,
                    }
                })
                .count();
            if missing > 0 {
                c.warnings.push(PaywallIssue {
                    path: format!("components_localizations.{loc}"),
                    message: format!(
                        "{missing} string{} not translated; the {locale} text shows instead.",
                        if missing == 1 { "" } else { "s" }
                    ),
                    component_id: None,
                });
            }
        }
    }
    PaywallValidation {
        valid: c.errors.is_empty(),
        errors: c.errors,
        warnings: c.warnings,
    }
}

/// Copies the default locale's string into every other locale that lacks it, so the SDK never
/// shows an empty text. An empty translation counts as missing: the editor leaves `""` behind when
/// a translation is cleared.
pub fn fill_locales(
    localizations: &Map<String, Value>,
    default_locale: &str,
) -> Map<String, Value> {
    let base = localizations
        .get(default_locale)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut out = Map::new();
    for (loc, table) in localizations {
        if loc == default_locale {
            out.insert(loc.clone(), table.clone());
            continue;
        }
        let mut merged = base.clone();
        if let Some(table) = table.as_object() {
            for (key, value) in table {
                if value.as_str() == Some("") && js_in(&base, key) {
                    continue;
                }
                merged.insert(key.clone(), value.clone());
            }
        }
        out.insert(loc.clone(), Value::Object(merged));
    }
    out
}
