//! The `classic`/`hero`/`minimal` paywall template builder, ported from
//! `packages/core/src/paywall-templates.ts`: builds paywall components (the JSON the SDKs render
//! as "Paywalls V2") from a few fields, so a paywall can be made without a visual editor.
//!
//! The shapes follow a paywall exported from the editor: every stack has id, type, dimension,
//! size, spacing, padding and margin; text points at a localization id (`text_lid`); packages wrap
//! a stack and name an offering package by its identifier; the purchase button sits in a sticky
//! footer. Ids are derived from a counter, so the same input always produces the same document.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The three layouts `build_paywall` can make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaywallTemplate {
    Classic,
    Hero,
    Minimal,
}

/// One offering package shown by a template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaywallTemplatePackage {
    pub id: String,
    pub label: String,
}

/// Everything a template needs. Colours are `#rrggbb` strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaywallTemplateInput {
    pub template: PaywallTemplate,
    pub headline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subheadline: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Package identifiers of the offering, in display order, with the label shown for each.
    pub packages: Vec<PaywallTemplatePackage>,
    /// The package selected when the paywall opens. Default: the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    /// Hero image URL (template `hero`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
}

struct Builder {
    counter: u64,
    loc: Map<String, Value>,
}

impl Builder {
    fn new() -> Self {
        Self {
            counter: 0,
            loc: Map::new(),
        }
    }

    /// A short stable id: the editor uses 10 hex characters; ours come from a counter.
    fn id(&mut self, prefix: &str) -> String {
        self.counter += 1;
        let width = 10usize.saturating_sub(prefix.len());
        let mut id = format!("{prefix}{:0width$x}", self.counter, width = width);
        id.truncate(10);
        id
    }

    fn lid(&mut self, text: &str) -> String {
        let key = self.id("l");
        self.loc.insert(key.clone(), Value::String(text.to_owned()));
        key
    }
}

struct Theme {
    fg: String,
    bg: String,
    accent: String,
    accent_text: String,
    muted: String,
}

struct StackOptions {
    kind: &'static str,
    align: &'static str,
    distribution: &'static str,
    spacing: f64,
    padding: Value,
    width: Value,
    height: Value,
    background: Option<String>,
    shape: Option<Value>,
    border: Option<Value>,
    overrides: Option<Value>,
}

fn default_stack_options() -> StackOptions {
    StackOptions {
        kind: "vertical",
        align: "center",
        distribution: "start",
        spacing: 0.0,
        padding: zero(),
        width: fill(),
        height: fit(),
        background: None,
        shape: None,
        border: None,
        overrides: None,
    }
}

fn zero() -> Value {
    json!({ "bottom": 0, "leading": 0, "top": 0, "trailing": 0 })
}

fn pad(vertical: f64, horizontal: f64) -> Value {
    json!({ "bottom": vertical, "leading": horizontal, "top": vertical, "trailing": horizontal })
}

fn fill() -> Value {
    json!({ "type": "fill", "value": null })
}

fn fit() -> Value {
    json!({ "type": "fit", "value": null })
}

/// `hex(c, alpha)`: `#rrggbb` or `#rrggbbaa`, lowercased; anything unreadable becomes black.
fn hex(c: &str, alpha: &str) -> String {
    let trimmed = crate::json::js_trim(c);
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !(body.len() == 6 || body.len() == 8) || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("#000000{alpha}");
    }
    let rgb = &body[..6];
    let opacity = if body.len() == 8 { &body[6..] } else { alpha };
    format!(
        "#{}{}",
        rgb.to_ascii_lowercase(),
        opacity.to_ascii_lowercase()
    )
}

fn color(c: &str) -> Value {
    json!({ "light": { "type": "hex", "value": hex(c, "ff") } })
}

fn rgb(c: &str) -> [u8; 3] {
    let value = hex(c, "ff");
    [
        u8::from_str_radix(&value[1..3], 16).unwrap_or(0),
        u8::from_str_radix(&value[3..5], 16).unwrap_or(0),
        u8::from_str_radix(&value[5..7], 16).unwrap_or(0),
    ]
}

fn mix(a: &str, b: &str, t: f64) -> String {
    let [x, y] = [rgb(a), rgb(b)];
    let channel = |index: usize| -> String {
        let value = x[index] as f64 + (y[index] as f64 - x[index] as f64) * t;
        format!("{:02x}", value.round() as u32)
    };
    format!("#{}{}{}", channel(0), channel(1), channel(2))
}

fn is_light(c: &str) -> bool {
    let [r, g, b] = rgb(c);
    0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b) > 150.0
}

struct TextStyle<'a> {
    size: f64,
    weight: &'a str,
    align: &'a str,
    color: Option<&'a str>,
    width: Option<&'a Value>,
}

fn text(builder: &mut Builder, value: &str, theme: &Theme, style: TextStyle<'_>) -> Value {
    let id = builder.id("t");
    let text_lid = builder.lid(value);
    json!({
        "id": id,
        "type": "text",
        "text_lid": text_lid,
        "color": color(style.color.unwrap_or(&theme.fg)),
        "font_size": style.size,
        "font_weight": style.weight,
        "horizontal_alignment": style.align,
        "size": { "width": style.width.cloned().unwrap_or_else(fit), "height": fit() },
        "padding": zero(),
        "margin": zero(),
    })
}

/// The stack all templates are made of.
fn stack(builder: &mut Builder, components: Vec<Value>, options: StackOptions) -> Value {
    let id = builder.id("s");
    let mut stack = Map::new();
    stack.insert("id".to_owned(), Value::String(id));
    stack.insert("type".to_owned(), Value::String("stack".to_owned()));
    stack.insert("components".to_owned(), Value::Array(components));
    stack.insert(
        "dimension".to_owned(),
        json!({
            "type": options.kind,
            "alignment": options.align,
            "distribution": options.distribution,
        }),
    );
    stack.insert(
        "size".to_owned(),
        json!({ "width": options.width, "height": options.height }),
    );
    stack.insert("spacing".to_owned(), json!(options.spacing));
    stack.insert("padding".to_owned(), options.padding);
    stack.insert("margin".to_owned(), zero());
    stack.insert(
        "background".to_owned(),
        options
            .background
            .map(|background| json!({ "type": "color", "value": color(&background) }))
            .unwrap_or(Value::Null),
    );
    if let Some(shape) = options.shape {
        stack.insert("shape".to_owned(), shape);
    }
    if let Some(border) = options.border {
        stack.insert("border".to_owned(), border);
    }
    if let Some(overrides) = options.overrides {
        stack.insert("overrides".to_owned(), overrides);
    }
    Value::Object(stack)
}

/// Build a paywall document for `classic`, `hero` or `minimal`.
pub fn build_paywall(input: &PaywallTemplateInput) -> Value {
    let mut builder = Builder::new();
    let fg = input.text_color.clone().unwrap_or_else(|| {
        match input.template {
            PaywallTemplate::Hero => "#ffffff",
            PaywallTemplate::Classic | PaywallTemplate::Minimal => "#111111",
        }
        .to_owned()
    });
    let bg = input.background_color.clone().unwrap_or_else(|| {
        match input.template {
            PaywallTemplate::Hero => "#111111",
            PaywallTemplate::Classic | PaywallTemplate::Minimal => "#ffffff",
        }
        .to_owned()
    });
    let accent = input
        .accent_color
        .clone()
        .unwrap_or_else(|| "#f7b500".to_owned());
    let accent_text = if is_light(&accent) {
        "#111111"
    } else {
        "#ffffff"
    }
    .to_owned();
    let muted = mix(&fg, &bg, 0.35);
    let theme = Theme {
        fg,
        bg,
        accent,
        accent_text,
        muted,
    };

    let mut top: Vec<Value> = Vec::new();
    if input.template == PaywallTemplate::Hero
        && let Some(image_url) = &input.image_url
        && !image_url.is_empty()
    {
        let id = builder.id("i");
        top.push(json!({
            "id": id,
            "type": "image",
            "fit_mode": "fill",
            "size": { "width": fill(), "height": { "type": "fixed", "value": 220 } },
            "margin": zero(),
            "padding": zero(),
            "source": { "light": {
                "original": image_url,
                "heic": image_url,
                "heic_low_res": image_url,
                "webp": image_url,
                "webp_low_res": image_url,
                "width": 1200,
                "height": 800,
            } },
        }));
    }
    top.push(text(
        &mut builder,
        &input.headline,
        &theme,
        TextStyle {
            size: if input.template == PaywallTemplate::Minimal {
                24.0
            } else {
                30.0
            },
            weight: "bold",
            align: "center",
            color: None,
            width: None,
        },
    ));
    if let Some(subheadline) = &input.subheadline
        && !subheadline.is_empty()
    {
        top.push(text(
            &mut builder,
            subheadline,
            &theme,
            TextStyle {
                size: 16.0,
                weight: "regular",
                align: "center",
                color: Some(&theme.muted),
                width: None,
            },
        ));
    }
    let features: Vec<&String> = input
        .features
        .iter()
        .filter(|feature| !feature.trim().is_empty())
        .collect();
    if !features.is_empty() && input.template != PaywallTemplate::Minimal {
        let fill_width = fill();
        let mut lines = Vec::with_capacity(features.len());
        for feature in &features {
            lines.push(text(
                &mut builder,
                &format!("✓  {feature}"),
                &theme,
                TextStyle {
                    size: 16.0,
                    weight: "regular",
                    align: "leading",
                    color: None,
                    width: Some(&fill_width),
                },
            ));
        }
        top.push(stack(
            &mut builder,
            lines,
            StackOptions {
                spacing: 10.0,
                padding: pad(4.0, 8.0),
                align: "leading",
                ..default_stack_options()
            },
        ));
    }

    let selected = input
        .selected_package
        .clone()
        .or_else(|| input.packages.first().map(|package| package.id.clone()));
    let radius = json!({ "top_leading": 12, "top_trailing": 12, "bottom_leading": 12, "bottom_trailing": 12 });
    let mut packages = Vec::with_capacity(input.packages.len());
    for package in &input.packages {
        let id = builder.id("p");
        let width = fill();
        let label = text(
            &mut builder,
            &package.label,
            &theme,
            TextStyle {
                size: 16.0,
                weight: "semibold",
                align: "leading",
                color: None,
                width: Some(&width),
            },
        );
        let price = text(
            &mut builder,
            "{{ product.price_per_period }}",
            &theme,
            TextStyle {
                size: 15.0,
                weight: "regular",
                align: "trailing",
                color: None,
                width: None,
            },
        );
        let card = stack(
            &mut builder,
            vec![label, price],
            StackOptions {
                kind: "horizontal",
                distribution: "space_between",
                padding: pad(14.0, 16.0),
                spacing: 12.0,
                shape: Some(json!({ "type": "rectangle", "corners": radius })),
                border: Some(json!({
                    "color": color(&mix(&theme.fg, &theme.bg, 0.75)),
                    "width": 1,
                })),
                overrides: Some(json!([{
                    "conditions": [{ "type": "selected" }],
                    "properties": { "border": { "color": color(&theme.accent), "width": 2 } },
                }])),
                ..default_stack_options()
            },
        );
        packages.push(json!({
            "id": id,
            "type": "package",
            "package_id": &package.id,
            "is_selected_by_default": selected.as_deref() == Some(package.id.as_str()),
            "stack": card,
        }));
    }

    let plans = stack(
        &mut builder,
        packages,
        StackOptions {
            spacing: 10.0,
            padding: pad(0.0, 0.0),
            ..default_stack_options()
        },
    );
    top.push(plans);
    let main = stack(
        &mut builder,
        top,
        StackOptions {
            spacing: 18.0,
            padding: pad(24.0, 20.0),
            height: fill(),
            ..default_stack_options()
        },
    );

    let footer_id = builder.id("f");
    let button = {
        // The button's id comes before the label's id, as the object literal in the TypeScript does.
        let id = builder.id("b");
        let cta = text(
            &mut builder,
            input.cta.as_deref().unwrap_or("Continue"),
            &theme,
            TextStyle {
                size: 17.0,
                weight: "semibold",
                align: "center",
                color: Some(&theme.accent_text),
                width: None,
            },
        );
        let inner = stack(
            &mut builder,
            vec![cta],
            StackOptions {
                padding: pad(15.0, 16.0),
                background: Some(theme.accent.clone()),
                shape: Some(json!({ "type": "pill" })),
                ..default_stack_options()
            },
        );
        json!({
            "id": id,
            "type": "purchase_button",
            "action": "in_app_checkout",
            "method": { "type": "in_app_checkout" },
            "stack": inner,
        })
    };
    let restore = {
        let id = builder.id("r");
        let label = text(
            &mut builder,
            input
                .restore_label
                .as_deref()
                .unwrap_or("Restore purchases"),
            &theme,
            TextStyle {
                size: 13.0,
                weight: "regular",
                align: "center",
                color: Some(&theme.muted),
                width: None,
            },
        );
        let inner = stack(
            &mut builder,
            vec![label],
            StackOptions {
                width: fit(),
                ..default_stack_options()
            },
        );
        json!({ "id": id, "type": "button", "action": { "type": "restore_purchases" }, "stack": inner })
    };
    let footer_stack = stack(
        &mut builder,
        vec![button, restore],
        StackOptions {
            spacing: 12.0,
            padding: pad(16.0, 20.0),
            background: Some(theme.bg.clone()),
            ..default_stack_options()
        },
    );
    let footer = json!({ "id": footer_id, "type": "footer", "stack": footer_stack });

    let background = json!({ "type": "color", "value": color(&theme.bg) });
    let localizations = json!({ "en_US": Value::Object(builder.loc) });
    json!({
        "components_config": { "base": {
            "background": background,
            "stack": main,
            "sticky_footer": footer,
        } },
        "components_localizations": localizations,
        "default_locale": "en_US",
    })
}
