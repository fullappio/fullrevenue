//! The paywall component builders, ported from `packages/core/src/paywalls/build.ts`.
//!
//! Every builder returns a component with all the fields the SDK's decoder requires (see
//! `prd/paywalls/PRD.md` and [`crate::validate`]), so anything made here decodes. Texts go through
//! [`DocBuilder::str`], which stores the string in the localization table and returns its key.
//!
//! Ids and localization keys come from counters, exactly like the TypeScript (`id`: the prefix's
//! first character plus a 9-character zero-padded base-36 counter; `str`: `l` plus the same), so the
//! same input always produces the same document. The golden test
//! `crates/fr-paywalls/tests/gallery_golden.rs` compares every gallery template with the TypeScript
//! output, key for key.

use serde_json::{Map, Value, json};

/// A JSON value (what `build.ts` calls `Json`).
pub type Json = Value;

// ---- Colours, sizes and padding --------------------------------------------------------------

/// `"#rgb"`, `"#rrggbb"` or `"#rrggbbaa"` (with or without `"#"`) → `"#rrggbbaa"`, or `None`.
pub fn hex8(color: &str) -> Option<String> {
    let trimmed = crate::json::js_trim(color);
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed).to_lowercase();
    if body.len() == 3 && body.bytes().all(|b| b.is_ascii_hexdigit()) {
        let doubled: String = body.chars().flat_map(|c| [c, c]).collect();
        return Some(format!("#{doubled}ff"));
    }
    if (body.len() == 6 || body.len() == 8) && body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(if body.len() == 8 {
            format!("#{body}")
        } else {
            format!("#{body}ff")
        });
    }
    None
}

/// `colorInfo(c)`: an unreadable colour is black.
pub fn color_info(color: &str) -> Json {
    json!({"type": "hex", "value": hex8(color).unwrap_or_else(|| "#000000ff".to_owned())})
}

/// `scheme(light, dark)`: light, and dark when it is set and non-empty.
pub fn scheme(light: &str, dark: Option<&str>) -> Json {
    let mut scheme = Map::new();
    scheme.insert("light".to_owned(), color_info(light));
    if let Some(dark) = dark.filter(|dark| !dark.is_empty()) {
        scheme.insert("dark".to_owned(), color_info(dark));
    }
    Value::Object(scheme)
}

/// `gradient(degrees, stops, dark?)`.
pub fn gradient(degrees: f64, stops: &[(&str, f64)], dark: Option<&[(&str, f64)]>) -> Json {
    let points = |stops: &[(&str, f64)]| -> Json {
        Value::Array(
            stops
                .iter()
                .map(|(color, percent)| {
                    json!({
                        "color": hex8(color).unwrap_or_else(|| "#000000ff".to_owned()),
                        "percent": number(percent.round()),
                    })
                })
                .collect(),
        )
    };
    let mut value = Map::new();
    value.insert(
        "light".to_owned(),
        json!({"type": "linear", "degrees": number(degrees.round()), "points": points(stops)}),
    );
    if let Some(dark) = dark {
        value.insert(
            "dark".to_owned(),
            json!({"type": "linear", "degrees": number(degrees.round()), "points": points(dark)}),
        );
    }
    Value::Object(value)
}

/// A JSON number the way `JSON.stringify` writes it: integers without a decimal point.
pub fn number(value: f64) -> Json {
    if value.fract() == 0.0 && value.is_finite() && value.abs() < 9_007_199_254_740_992.0 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

/// `ZERO`: no padding on any edge.
pub fn zero() -> Json {
    json!({"top": 0, "bottom": 0, "leading": 0, "trailing": 0})
}

/// `pad(v, h, b, t)`.
pub fn pad4(vertical: f64, horizontal: f64, bottom: f64, trailing: f64) -> Json {
    json!({
        "top": number(vertical),
        "bottom": number(bottom),
        "leading": number(horizontal),
        "trailing": number(trailing),
    })
}

/// `pad(v)`: the same value on every edge.
pub fn pad(value: f64) -> Json {
    pad4(value, value, value, value)
}

/// `pad(v, h)`: `b = v`, `t = h`.
pub fn pad2(vertical: f64, horizontal: f64) -> Json {
    pad4(vertical, horizontal, vertical, horizontal)
}

/// `pad(v, h, b)`: `t = h`.
pub fn pad3(vertical: f64, horizontal: f64, bottom: f64) -> Json {
    pad4(vertical, horizontal, bottom, horizontal)
}

/// `FILL`.
pub fn fill() -> Json {
    json!({"type": "fill", "value": null})
}

/// `FIT`.
pub fn fit() -> Json {
    json!({"type": "fit", "value": null})
}

/// `fixed(n)`.
pub fn fixed(n: f64) -> Json {
    json!({"type": "fixed", "value": number(n.max(0.0).round())})
}

/// `relative(n)`.
pub fn relative(n: f64) -> Json {
    json!({"type": "relative", "value": number(n)})
}

/// `sz(width, height)`.
pub fn sz(width: Json, height: Json) -> Json {
    json!({"width": width, "height": height})
}

/// `corners(r)`.
pub fn corners(radius: f64) -> Json {
    json!({
        "top_leading": number(radius),
        "top_trailing": number(radius),
        "bottom_leading": number(radius),
        "bottom_trailing": number(radius),
    })
}

/// `rounded(r)`.
pub fn rounded(radius: f64) -> Json {
    json!({"type": "rectangle", "corners": corners(radius)})
}

/// `PILL`.
pub fn pill() -> Json {
    json!({"type": "pill"})
}

/// `colorBg(light, dark?)`.
pub fn color_bg(light: &str, dark: Option<&str>) -> Json {
    json!({"type": "color", "value": scheme(light, dark)})
}

/// `imageUrls(url, width, height)`.
pub fn image_urls(url: &str, width: f64, height: f64) -> Json {
    json!({
        "original": url,
        "heic": url,
        "heic_low_res": url,
        "webp": url,
        "webp_low_res": url,
        "width": number(width.round().max(1.0)),
        "height": number(height.round().max(1.0)),
    })
}

/// `border(color, width, dark?)`.
pub fn border(color: &str, width: f64, dark: Option<&str>) -> Json {
    json!({"color": scheme(color, dark), "width": number(width)})
}

/// `shadow(color, radius, x, y)`.
pub fn shadow(color: &str, radius: f64, x: f64, y: f64) -> Json {
    json!({"color": scheme(color, None), "radius": number(radius), "x": number(x), "y": number(y)})
}

fn edge(padding: &Json, edge: &str) -> f64 {
    padding.get(edge).and_then(Value::as_f64).unwrap_or(0.0)
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn non_empty_owned(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

// ---- Builder options ------------------------------------------------------------------------

/// [`DocBuilder::stack`] options (`StackOpts`).
#[derive(Debug, Clone)]
pub struct StackOptions {
    /// `vertical` (default), `horizontal` or `zlayer`.
    pub dir: &'static str,
    /// Vertical: leading/center/trailing; horizontal: top/center/bottom; zlayer: any alignment.
    pub align: Option<&'static str>,
    pub distribution: Option<&'static str>,
    pub spacing: Option<f64>,
    pub padding: Option<Json>,
    pub margin: Option<Json>,
    pub size: Option<Json>,
    pub bg: Option<String>,
    pub bg_dark: Option<String>,
    /// An explicit background (`o.background`), including `null`; wins over `bg`.
    pub background: Option<Json>,
    pub shape: Option<Json>,
    pub border: Option<Json>,
    pub shadow: Option<Json>,
    pub badge: Option<Json>,
    pub overrides: Option<Json>,
    pub name: Option<String>,
    pub scroll: bool,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            dir: "vertical",
            align: None,
            distribution: None,
            spacing: None,
            padding: None,
            margin: None,
            size: None,
            bg: None,
            bg_dark: None,
            background: None,
            shape: None,
            border: None,
            shadow: None,
            badge: None,
            overrides: None,
            name: None,
            scroll: false,
        }
    }
}

/// [`DocBuilder::text`] options (`TextOpts`).
#[derive(Debug, Clone, Default)]
pub struct TextOptions {
    pub size: Option<f64>,
    pub weight: Option<&'static str>,
    pub align: Option<&'static str>,
    pub color: Option<String>,
    pub color_dark: Option<String>,
    pub width: Option<Json>,
    pub height: Option<Json>,
    pub padding: Option<Json>,
    pub margin: Option<Json>,
    pub bg: Option<String>,
    pub overrides: Option<Json>,
    pub name: Option<String>,
    pub font: Option<String>,
}

/// [`DocBuilder::image`] options.
#[derive(Debug, Clone, Default)]
pub struct ImageOptions {
    pub size: Option<Json>,
    pub fit: Option<&'static str>,
    pub mask: Option<Json>,
    pub margin: Option<Json>,
    pub padding: Option<Json>,
    pub dark_url: Option<String>,
    pub overlay: Option<String>,
    pub name: Option<String>,
}

/// [`DocBuilder::icon`] options.
#[derive(Debug, Clone, Default)]
pub struct IconOptions {
    pub size: Option<f64>,
    pub color: Option<String>,
    pub color_dark: Option<String>,
    pub bg: Option<String>,
    pub bg_shape: Option<&'static str>,
    pub padding: Option<Json>,
    pub margin: Option<Json>,
}

/// One [`DocBuilder::timeline`] item.
#[derive(Debug, Clone)]
pub struct TimelineItem {
    pub icon: String,
    pub title: String,
    pub description: Option<String>,
}

/// [`DocBuilder::timeline`] options.
#[derive(Debug, Clone)]
pub struct TimelineOptions {
    pub base_url: String,
    pub color: String,
    pub muted: String,
    pub accent: String,
    pub icon_bg: Option<String>,
    pub icon_color: Option<String>,
    pub line: Option<String>,
}

/// [`DocBuilder::carousel`] options.
#[derive(Debug, Clone, Default)]
pub struct CarouselOptions {
    pub peek: Option<f64>,
    pub spacing: Option<f64>,
    pub r#loop: Option<bool>,
    pub auto_ms: Option<f64>,
    pub dot: Option<String>,
    pub dot_active: Option<String>,
    pub height: Option<f64>,
}

/// One [`DocBuilder::tabs`] tab: its id, its button label and its content components.
#[derive(Debug, Clone)]
pub struct Tab {
    pub id: String,
    pub label: String,
    pub content: Vec<Json>,
}

/// [`DocBuilder::tabs`] options.
#[derive(Debug, Clone)]
pub struct TabsOptions {
    pub selected_bg: String,
    pub selected_fg: String,
    pub fg: String,
    pub track_bg: String,
    pub default_tab: Option<String>,
}

/// [`DocBuilder::purchase`]'s action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurchaseMethod {
    InAppCheckout,
    WebCheckout,
    WebProductSelection,
}

impl PurchaseMethod {
    pub fn action(self) -> &'static str {
        match self {
            Self::InAppCheckout => "in_app_checkout",
            Self::WebCheckout => "web_checkout",
            Self::WebProductSelection => "web_product_selection",
        }
    }
}

// ---- The builder ----------------------------------------------------------------------------

/// Collects localized strings and hands out unique ids while a paywall is built.
pub struct DocBuilder {
    strings: Map<String, Value>,
    n: u64,
    keys: u64,
    seed: String,
    locale: String,
}

impl DocBuilder {
    pub fn new(locale: impl Into<String>) -> Self {
        Self {
            strings: Map::new(),
            n: 0,
            keys: 0,
            seed: String::new(),
            locale: locale.into(),
        }
    }

    /// `new DocBuilder(locale, seed)`: ids and keys carry the seed before the counter.
    pub fn with_seed(locale: impl Into<String>, seed: impl Into<String>) -> Self {
        Self {
            seed: seed.into(),
            ..Self::new(locale)
        }
    }

    /// The strings stored so far (`b.strings`).
    pub fn strings(&self) -> &Map<String, Value> {
        &self.strings
    }

    /// A unique 10-character id (`${prefix[0]}${(seed + n).padStart(9, "0").slice(-9)}`).
    pub fn id(&mut self, prefix: &str) -> String {
        self.n += 1;
        let mut slot = format!("{}{}", self.seed, base36(self.n));
        if slot.len() < 9 {
            slot = format!("{:0>9}", slot);
        }
        let tail = &slot[slot.len() - 9..];
        let head = prefix.chars().next().unwrap_or('c');
        format!("{head}{tail}")
    }

    /// Stores a string and returns its localization key.
    pub fn str(&mut self, text: &str) -> String {
        self.keys += 1;
        let mut slot = format!("{}{}", self.seed, base36(self.keys));
        if slot.len() < 9 {
            slot = format!("{:0>9}", slot);
        }
        let tail = &slot[slot.len() - 9..];
        let key = format!("l{tail}");
        self.strings
            .insert(key.clone(), Value::String(text.to_owned()));
        key
    }

    /// A stack (`StackOpts` in the TypeScript).
    pub fn stack(&mut self, components: Vec<Json>, o: StackOptions) -> Json {
        let id = self.id("s");
        let dimension = if o.dir == "zlayer" {
            json!({"type": "zlayer", "alignment": o.align.unwrap_or("center")})
        } else {
            json!({
                "type": o.dir,
                "alignment": o.align.unwrap_or("center"),
                "distribution": o.distribution.unwrap_or("start"),
            })
        };
        let background = match o.background {
            Some(background) => background,
            None => non_empty_owned(o.bg)
                .map(|bg| color_bg(&bg, o.bg_dark.as_deref()))
                .unwrap_or(Value::Null),
        };
        let mut stack = Map::new();
        stack.insert("id".to_owned(), Value::String(id));
        if let Some(name) = non_empty_owned(o.name) {
            stack.insert("name".to_owned(), Value::String(name));
        }
        stack.insert("type".to_owned(), json!("stack"));
        stack.insert("components".to_owned(), Value::Array(components));
        stack.insert("dimension".to_owned(), dimension);
        stack.insert(
            "size".to_owned(),
            o.size.unwrap_or_else(|| sz(fill(), fit())),
        );
        stack.insert("spacing".to_owned(), number(o.spacing.unwrap_or(0.0)));
        stack.insert("padding".to_owned(), o.padding.unwrap_or_else(zero));
        stack.insert("margin".to_owned(), o.margin.unwrap_or_else(zero));
        stack.insert("background".to_owned(), background);
        if let Some(shape) = o.shape {
            stack.insert("shape".to_owned(), shape);
        }
        if let Some(border) = o.border {
            stack.insert("border".to_owned(), border);
        }
        if let Some(shadow) = o.shadow {
            stack.insert("shadow".to_owned(), shadow);
        }
        if let Some(badge) = o.badge {
            stack.insert("badge".to_owned(), badge);
        }
        if o.scroll {
            stack.insert("overflow".to_owned(), json!("scroll"));
        }
        if let Some(Value::Array(overrides)) = o.overrides
            && !overrides.is_empty()
        {
            stack.insert("overrides".to_owned(), Value::Array(overrides));
        }
        Value::Object(stack)
    }

    /// A text component (`TextOpts` in the TypeScript).
    pub fn text(&mut self, value: &str, o: TextOptions) -> Json {
        let id = self.id("t");
        let text_lid = self.str(value);
        let mut text = Map::new();
        text.insert("id".to_owned(), Value::String(id));
        if let Some(name) = non_empty_owned(o.name) {
            text.insert("name".to_owned(), Value::String(name));
        }
        text.insert("type".to_owned(), json!("text"));
        text.insert("text_lid".to_owned(), Value::String(text_lid));
        text.insert(
            "color".to_owned(),
            scheme(
                o.color.as_deref().unwrap_or("#111111"),
                o.color_dark.as_deref(),
            ),
        );
        text.insert("font_size".to_owned(), number(o.size.unwrap_or(16.0)));
        text.insert(
            "font_weight".to_owned(),
            json!(o.weight.unwrap_or("regular")),
        );
        text.insert(
            "horizontal_alignment".to_owned(),
            json!(o.align.unwrap_or("center")),
        );
        text.insert(
            "size".to_owned(),
            sz(o.width.unwrap_or_else(fill), o.height.unwrap_or_else(fit)),
        );
        text.insert("padding".to_owned(), o.padding.unwrap_or_else(zero));
        text.insert("margin".to_owned(), o.margin.unwrap_or_else(zero));
        if let Some(font) = non_empty_owned(o.font) {
            text.insert("font_name".to_owned(), Value::String(font));
        }
        if let Some(bg) = non_empty_owned(o.bg) {
            text.insert("background_color".to_owned(), scheme(&bg, None));
        }
        if let Some(Value::Array(overrides)) = o.overrides
            && !overrides.is_empty()
        {
            text.insert("overrides".to_owned(), Value::Array(overrides));
        }
        Value::Object(text)
    }

    /// Text whose string changes when the selected package has an intro offer (a free trial).
    ///
    /// The intro string is registered before the base one, exactly as the TypeScript object literal
    /// evaluates `this.str(introValue)` before `text()` runs.
    pub fn text_intro(&mut self, value: &str, intro_value: &str, o: TextOptions) -> Json {
        let intro_key = self.str(intro_value);
        let mut overrides = match o.overrides {
            Some(Value::Array(overrides)) => overrides,
            _ => Vec::new(),
        };
        overrides.push(json!({
            "conditions": [{"type": "intro_offer"}],
            "properties": {"text_lid": intro_key},
        }));
        self.text(
            value,
            TextOptions {
                overrides: Some(Value::Array(overrides)),
                ..o
            },
        )
    }

    /// An image component.
    pub fn image(&mut self, url: &str, width: f64, height: f64, o: ImageOptions) -> Json {
        let id = self.id("i");
        let mut source = Map::new();
        source.insert("light".to_owned(), image_urls(url, width, height));
        if let Some(dark_url) = o.dark_url {
            source.insert("dark".to_owned(), image_urls(&dark_url, width, height));
        }
        let mut image = Map::new();
        image.insert("id".to_owned(), Value::String(id));
        if let Some(name) = non_empty_owned(o.name) {
            image.insert("name".to_owned(), Value::String(name));
        }
        image.insert("type".to_owned(), json!("image"));
        image.insert("source".to_owned(), Value::Object(source));
        image.insert(
            "size".to_owned(),
            o.size.unwrap_or_else(|| sz(fill(), fit())),
        );
        image.insert("fit_mode".to_owned(), json!(o.fit.unwrap_or("fill")));
        image.insert("margin".to_owned(), o.margin.unwrap_or_else(zero));
        image.insert("padding".to_owned(), o.padding.unwrap_or_else(zero));
        if let Some(mask) = o.mask {
            image.insert("mask_shape".to_owned(), mask);
        }
        if let Some(overlay) = non_empty_owned(o.overlay) {
            image.insert("color_overlay".to_owned(), scheme(&overlay, None));
        }
        Value::Object(image)
    }

    /// An icon component; the frame is the glyph plus its padding, as RevenueCatUI draws it.
    pub fn icon(&mut self, base_url: &str, name: &str, o: IconOptions) -> Json {
        let id = self.id("n");
        let size = o.size.unwrap_or(20.0);
        let padding = o.padding.clone().unwrap_or_else(zero);
        let width = fixed(size + edge(&padding, "leading") + edge(&padding, "trailing"));
        let height = fixed(size + edge(&padding, "top") + edge(&padding, "bottom"));
        let mut icon = Map::new();
        icon.insert("id".to_owned(), Value::String(id));
        icon.insert("type".to_owned(), json!("icon"));
        icon.insert(
            "base_url".to_owned(),
            Value::String(base_url.trim_end_matches('/').to_owned()),
        );
        icon.insert("icon_name".to_owned(), Value::String(name.to_owned()));
        icon.insert(
            "formats".to_owned(),
            json!({
                "svg": format!("{name}.svg"),
                "png": format!("{name}.png"),
                "heic": format!("{name}.png"),
                "webp": format!("{name}.png"),
            }),
        );
        icon.insert("size".to_owned(), sz(width, height));
        icon.insert("padding".to_owned(), padding);
        icon.insert("margin".to_owned(), o.margin.unwrap_or_else(zero));
        icon.insert(
            "color".to_owned(),
            scheme(
                o.color.as_deref().unwrap_or("#111111"),
                o.color_dark.as_deref(),
            ),
        );
        icon.insert(
            "icon_background".to_owned(),
            match non_empty_owned(o.bg) {
                Some(bg) => {
                    let shape = if o.bg_shape == Some("rectangle") {
                        json!({"type": "rectangle", "corners": corners(8.0)})
                    } else {
                        json!({"type": "circle"})
                    };
                    json!({"color": scheme(&bg, None), "shape": shape})
                }
                None => Value::Null,
            },
        );
        Value::Object(icon)
    }

    /// A button wrapping a stack.
    pub fn button(&mut self, action: Json, stack: Json, name: Option<&str>) -> Json {
        let id = self.id("b");
        let mut button = Map::new();
        button.insert("id".to_owned(), Value::String(id));
        if let Some(name) = non_empty(name) {
            button.insert("name".to_owned(), Value::String(name.to_owned()));
        }
        button.insert("type".to_owned(), json!("button"));
        button.insert("action".to_owned(), action);
        button.insert("stack".to_owned(), stack);
        Value::Object(button)
    }

    /// The "Restore" button.
    pub fn restore(&mut self, label: &str, color: &str, size: f64) -> Json {
        let text = self.text(
            label,
            TextOptions {
                size: Some(size),
                color: Some(color.to_owned()),
                width: Some(fit()),
                ..TextOptions::default()
            },
        );
        let stack = self.stack(
            vec![text],
            StackOptions {
                size: Some(sz(fit(), fit())),
                ..StackOptions::default()
            },
        );
        self.button(json!({"type": "restore_purchases"}), stack, Some("Restore"))
    }

    /// The "Close" button (navigate back).
    pub fn close(&mut self, base_url: &str, color: &str) -> Json {
        let icon = self.icon(
            base_url,
            "x",
            IconOptions {
                size: Some(18.0),
                color: Some(color.to_owned()),
                ..IconOptions::default()
            },
        );
        let stack = self.stack(
            vec![icon],
            StackOptions {
                size: Some(sz(fit(), fit())),
                padding: Some(pad(6.0)),
                ..StackOptions::default()
            },
        );
        self.button(json!({"type": "navigate_back"}), stack, Some("Close"))
    }

    /// A link button to terms, privacy or any URL; the URL is a localized string.
    pub fn link(
        &mut self,
        label: &str,
        destination: &str,
        url: &str,
        color: &str,
        size: f64,
    ) -> Json {
        let url_lid = self.str(url);
        let action = json!({
            "type": "navigate_to",
            "destination": destination,
            "url": {"url_lid": url_lid, "method": "in_app_browser"},
        });
        let text = self.text(
            label,
            TextOptions {
                size: Some(size),
                color: Some(color.to_owned()),
                width: Some(fit()),
                ..TextOptions::default()
            },
        );
        let stack = self.stack(
            vec![text],
            StackOptions {
                size: Some(sz(fit(), fit())),
                ..StackOptions::default()
            },
        );
        self.button(action, stack, Some(label))
    }

    /// A package component.
    pub fn pkg(
        &mut self,
        package_id: &str,
        selected: bool,
        stack: Json,
        name: Option<&str>,
    ) -> Json {
        let id = self.id("p");
        let mut package = Map::new();
        package.insert("id".to_owned(), Value::String(id));
        if let Some(name) = non_empty(name) {
            package.insert("name".to_owned(), Value::String(name.to_owned()));
        }
        package.insert("type".to_owned(), json!("package"));
        package.insert(
            "package_id".to_owned(),
            Value::String(package_id.to_owned()),
        );
        package.insert("is_selected_by_default".to_owned(), json!(selected));
        package.insert("stack".to_owned(), stack);
        Value::Object(package)
    }

    /// The purchase button.
    pub fn purchase(&mut self, stack: Json, method: PurchaseMethod) -> Json {
        let id = self.id("u");
        let action = method.action();
        let method_value = match method {
            PurchaseMethod::InAppCheckout => json!({"type": action}),
            PurchaseMethod::WebCheckout | PurchaseMethod::WebProductSelection => json!({
                "type": action,
                "auto_dismiss": true,
                "open_method": "in_app_browser",
            }),
        };
        json!({
            "id": id,
            "type": "purchase_button",
            "action": action,
            "method": method_value,
            "stack": stack,
        })
    }

    /// The sticky footer.
    pub fn footer(&mut self, stack: Json) -> Json {
        let id = self.id("f");
        json!({"id": id, "type": "sticky_footer", "stack": stack})
    }

    /// A vertical timeline of icon, title and optional description.
    pub fn timeline(&mut self, items: &[TimelineItem], o: TimelineOptions) -> Json {
        let id = self.id("l");
        let items: Vec<Json> = items
            .iter()
            .map(|item| {
                let title = self.text(
                    &item.title,
                    TextOptions {
                        size: Some(16.0),
                        weight: Some("semibold"),
                        align: Some("leading"),
                        color: Some(o.color.clone()),
                        ..TextOptions::default()
                    },
                );
                let description = item.description.as_ref().map(|description| {
                    self.text(
                        description,
                        TextOptions {
                            size: Some(14.0),
                            align: Some("leading"),
                            color: Some(o.muted.clone()),
                            ..TextOptions::default()
                        },
                    )
                });
                let icon = self.icon(
                    &o.base_url,
                    &item.icon,
                    IconOptions {
                        size: Some(16.0),
                        color: Some(o.icon_color.clone().unwrap_or("#ffffff".to_owned())),
                        bg: Some(o.icon_bg.clone().unwrap_or_else(|| o.accent.clone())),
                        padding: Some(pad(6.0)),
                        ..IconOptions::default()
                    },
                );
                let connector = json!({
                    "width": 2,
                    "color": scheme(o.line.as_deref().or(o.icon_bg.as_deref()).unwrap_or(&o.accent), None),
                    "margin": pad2(4.0, 0.0),
                });
                let mut item = Map::new();
                item.insert("title".to_owned(), title);
                if let Some(description) = description {
                    item.insert("description".to_owned(), description);
                }
                item.insert("icon".to_owned(), icon);
                item.insert("connector".to_owned(), connector);
                Value::Object(item)
            })
            .collect();
        json!({
            "id": id,
            "type": "timeline",
            "icon_alignment": "title",
            "item_spacing": 18,
            "text_spacing": 4,
            "column_gutter": 14,
            "size": sz(fill(), fit()),
            "padding": zero(),
            "margin": zero(),
            "items": items,
        })
    }

    /// A horizontally paged carousel.
    pub fn carousel(&mut self, pages: Vec<Json>, o: CarouselOptions) -> Json {
        let id = self.id("r");
        let size = match o.height {
            Some(height) if height != 0.0 => sz(fill(), fixed(height)),
            _ => sz(fill(), fit()),
        };
        let mut carousel = Map::new();
        carousel.insert("id".to_owned(), Value::String(id));
        carousel.insert("type".to_owned(), json!("carousel"));
        carousel.insert("size".to_owned(), size);
        carousel.insert("padding".to_owned(), zero());
        carousel.insert("margin".to_owned(), zero());
        carousel.insert("background".to_owned(), Value::Null);
        carousel.insert("pages".to_owned(), Value::Array(pages));
        carousel.insert("page_alignment".to_owned(), json!("center"));
        carousel.insert("page_spacing".to_owned(), number(o.spacing.unwrap_or(12.0)));
        carousel.insert("page_peek".to_owned(), number(o.peek.unwrap_or(0.0)));
        carousel.insert("initial_page_index".to_owned(), json!(0));
        carousel.insert("loop".to_owned(), json!(o.r#loop.unwrap_or(false)));
        if let Some(auto_ms) = o.auto_ms.filter(|ms| *ms != 0.0) {
            carousel.insert(
                "auto_advance".to_owned(),
                json!({
                    "ms_time_per_page": number(auto_ms),
                    "ms_transition_time": 400,
                    "transition_type": "slide",
                }),
            );
        }
        carousel.insert(
            "page_control".to_owned(),
            json!({
                "position": "bottom",
                "spacing": 6,
                "padding": pad2(10.0, 0.0),
                "margin": zero(),
                "default": {"width": 6, "height": 6, "color": scheme(o.dot.as_deref().unwrap_or("#d4d4d4"), None)},
                "active": {"width": 18, "height": 6, "color": scheme(o.dot_active.as_deref().unwrap_or("#111111"), None)},
            }),
        );
        Value::Object(carousel)
    }

    /// A countdown to a date, with the stack shown while counting and the one shown after.
    pub fn countdown(
        &mut self,
        end_iso: &str,
        countdown_stack: Json,
        end_stack: Option<Json>,
        count_from: &str,
    ) -> Json {
        let id = self.id("d");
        let mut countdown = Map::new();
        countdown.insert("id".to_owned(), Value::String(id));
        countdown.insert("type".to_owned(), json!("countdown"));
        countdown.insert("style".to_owned(), json!({"type": "date", "date": end_iso}));
        countdown.insert("count_from".to_owned(), json!(count_from));
        countdown.insert("countdown_stack".to_owned(), countdown_stack);
        if let Some(end_stack) = end_stack {
            countdown.insert("end_stack".to_owned(), end_stack);
        }
        Value::Object(countdown)
    }

    /// Tabs: the control holds the tab buttons; each tab's stack shows the control where
    /// `tab_control` sits.
    pub fn tabs(&mut self, tabs: &[Tab], o: TabsOptions) -> Json {
        let id = self.id("a");
        let buttons: Vec<Json> = tabs
            .iter()
            .map(|tab| {
                let button_id = self.id("k");
                let text = self.text(
                    &tab.label,
                    TextOptions {
                        size: Some(14.0),
                        weight: Some("semibold"),
                        color: Some(o.fg.clone()),
                        width: Some(fit()),
                        overrides: Some(json!([{
                            "conditions": [{"type": "selected"}],
                            "properties": {"color": scheme(&o.selected_fg, None)},
                        }])),
                        ..TextOptions::default()
                    },
                );
                let stack = self.stack(
                    vec![text],
                    StackOptions {
                        size: Some(sz(fill(), fit())),
                        padding: Some(pad2(8.0, 8.0)),
                        shape: Some(rounded(8.0)),
                        overrides: Some(json!([{
                            "conditions": [{"type": "selected"}],
                            "properties": {"background": color_bg(&o.selected_bg, None)},
                        }])),
                        ..StackOptions::default()
                    },
                );
                json!({"id": button_id, "type": "tab_control_button", "tab_id": tab.id, "stack": stack})
            })
            .collect();
        let control_stack = self.stack(
            buttons,
            StackOptions {
                dir: "horizontal",
                spacing: Some(4.0),
                padding: Some(pad(4.0)),
                bg: Some(o.track_bg.clone()),
                shape: Some(rounded(10.0)),
                ..StackOptions::default()
            },
        );
        let tabs: Vec<Json> = tabs
            .iter()
            .map(|tab| {
                let mut content = vec![json!({"id": self.id("c"), "type": "tab_control"})];
                content.extend(tab.content.iter().cloned());
                let stack = self.stack(
                    content,
                    StackOptions {
                        spacing: Some(14.0),
                        ..StackOptions::default()
                    },
                );
                json!({"id": tab.id, "name": tab.label, "stack": stack})
            })
            .collect();
        let default_tab = o.default_tab.clone().or_else(|| tabs_first_id(&tabs));
        json!({
            "id": id,
            "type": "tabs",
            "size": sz(fill(), fit()),
            "padding": zero(),
            "margin": zero(),
            "control": {"type": "buttons", "stack": control_stack},
            "tabs": tabs,
            "default_tab_id": default_tab,
        })
    }

    /// The paywall document: base stack, optional sticky footer, background and localizations.
    pub fn doc(&mut self, stack: Json, footer: Option<Json>, background: Json) -> Json {
        let mut base = Map::new();
        base.insert("stack".to_owned(), stack);
        if let Some(footer) = footer {
            base.insert("sticky_footer".to_owned(), footer);
        }
        base.insert("background".to_owned(), background);
        let locale = self.locale.clone();
        json!({
            "components_config": {"base": Value::Object(base)},
            "components_localizations": {locale.clone(): Value::Object(std::mem::take(&mut self.strings))},
            "default_locale": locale,
        })
    }
}

fn tabs_first_id(tabs: &[Json]) -> Option<String> {
    tabs.first()
        .and_then(|tab| tab.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_owned();
    }
    let mut digits = Vec::new();
    while value > 0 {
        digits.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    digits.reverse();
    String::from_utf8(digits).expect("base-36 digits are ASCII")
}
