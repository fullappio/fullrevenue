//! The paywall editor, first slice, ported from `apps/dashboard/src/pages/paywalls/Editor.tsx`:
//! `/projects/:id/paywalls/:paywallId`. The shell (name, offering, undo/redo, save/publish, view
//! tabs and preview controls), the layers tree, the static phone preview of the seeded Trial
//! timeline template (with selection focus and click-to-select), and the property panel for stacks
//! (the initial selection), text and images; other types show the generic no-editor note.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use serde::Deserialize;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, Tag};
use crate::pages::paywall_lib::{self, any_real_price, CatalogProduct, Offering};
use crate::pages::paywall_previews::preview_html;
use crate::pages::paywalls::{GeneratePaywallDialog, Generation};
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;

const TYPE_LABEL: &[(&str, &str)] = &[
    ("text", "Text"),
    ("image", "Image"),
    ("icon", "Icon"),
    ("stack", "Stack"),
    ("button", "Button"),
    ("package", "Package"),
    ("purchase_button", "Purchase button"),
    ("sticky_footer", "Sticky footer"),
    ("timeline", "Timeline"),
    ("tabs", "Tabs"),
    ("tab_control", "Tab control"),
    ("tab_control_button", "Tab button"),
    ("tab_control_toggle", "Tab toggle"),
    ("carousel", "Carousel"),
    ("video", "Video"),
    ("countdown", "Countdown"),
    ("web_view", "Web view"),
];

const GLYPH: &[(&str, &str)] = &[
    ("text", "T"),
    ("image", "▣"),
    ("icon", "★"),
    ("stack", "▤"),
    ("button", "◉"),
    ("package", "▭"),
    ("purchase_button", "$"),
    ("sticky_footer", "▁"),
    ("timeline", "⋮"),
    ("tabs", "⇆"),
    ("tab_control", "⇆"),
    ("tab_control_button", "◧"),
    ("tab_control_toggle", "◑"),
    ("carousel", "◫"),
    ("video", "▶"),
    ("countdown", "◷"),
    ("web_view", "◎"),
];

const TEMPLATE_NAMES: &[(&str, &str)] = &[
    ("trial_timeline", "Trial timeline"),
    ("annual_two_plan", "Annual first"),
    ("feature_hero", "Feature hero"),
    ("comparison", "Free vs Pro"),
    ("minimal", "Minimal"),
    ("onboarding_pages", "Story pages"),
    ("countdown_offer", "Limited offer"),
    ("tiers_tabs", "Tiers"),
    ("social_proof", "Reviews"),
    ("web_checkout", "Web checkout"),
];

fn type_label(kind: &str) -> &'static str {
    TYPE_LABEL
        .iter()
        .find(|(id, _)| *id == kind)
        .map(|(_, label)| *label)
        .unwrap_or("Component")
}

fn glyph(kind: &str) -> &'static str {
    GLYPH
        .iter()
        .find(|(id, _)| *id == kind)
        .map(|(_, glyph)| *glyph)
        .unwrap_or("·")
}

fn string<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn number(value: &serde_json::Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

fn bool_value(value: &serde_json::Value, key: &str) -> Option<bool> {
    value.get(key)?.as_bool()
}

fn object<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    value.get(key).filter(|value| value.is_object())
}

fn template_for_name(name: &str) -> &'static str {
    let needle = name.to_lowercase();
    TEMPLATE_NAMES
        .iter()
        .find(|(_, template)| needle.contains(&template.to_lowercase()))
        .map(|(id, _)| *id)
        .unwrap_or("trial_timeline")
}

/// The gallery's captured `figure.pwr-phone` scaled to the editor's phone width, with React's
/// preview label and the template's Premium app name (the server built the seeded template
/// without an app name).
fn editor_phone_html(template_id: &str, phone_width: f64) -> String {
    let Some(base) = preview_html(template_id) else {
        return String::new();
    };
    let mut html = base.replace("__APP__", "Premium");
    if let Some(start) = html.find("aria-label=\"") {
        let start = start + "aria-label=\"".len();
        if let Some(end) = html[start..].find('"') {
            html.replace_range(start..start + end, "Paywall preview");
        }
    }
    let width = phone_width + 16.0;
    let scale = phone_width / 390.0;
    let height = 844.0 * scale + 16.0;
    html = html.replace(
        "width: 188px; margin: 0px;",
        &format!("width: {width:.0}px; margin: 0px;"),
    );
    html = html.replace(
        "width: 188px; height: 388.226px;",
        &format!("width: {width:.0}px; height: {height:.3}px;"),
    );
    html = html.replace(
        "transform: scale(0.441026);",
        &format!("transform: scale({scale:.6});"),
    );
    html
}

#[derive(Clone, Debug, Default, Deserialize)]
struct EditorPaywall {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    offering_id: Option<String>,
    #[serde(default)]
    revision: i64,
    #[serde(default)]
    published_at: Option<f64>,
    #[serde(default)]
    offering: Option<Offering>,
    #[serde(default)]
    components: Option<EditorComponents>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct EditorComponents {
    #[serde(default)]
    draft: Option<EditorVersion>,
    #[serde(default)]
    published: Option<EditorVersion>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct EditorVersion {
    #[serde(default)]
    components_config: serde_json::Value,
    #[serde(default)]
    components_localizations: HashMap<String, HashMap<String, serde_json::Value>>,
    #[serde(default)]
    default_locale: Option<String>,
}

#[derive(Clone, Debug)]
struct Doc {
    config: serde_json::Value,
    locales: HashMap<String, HashMap<String, serde_json::Value>>,
    default_locale: String,
}

impl Doc {
    fn string_for(&self, locale: &str, lid: &str) -> String {
        self.locales
            .get(locale)
            .and_then(|strings| strings.get(lid))
            .and_then(|value| value.as_str())
            .or_else(|| {
                self.locales
                    .get(&self.default_locale)
                    .and_then(|strings| strings.get(lid))
                    .and_then(|value| value.as_str())
            })
            .unwrap_or("")
            .to_string()
    }
}

fn doc_from(paywall: &EditorPaywall) -> Option<Doc> {
    let components = paywall.components.as_ref()?;
    let version = components
        .draft
        .as_ref()
        .or(components.published.as_ref())?;
    Some(Doc {
        config: version.components_config.clone(),
        locales: version.components_localizations.clone(),
        default_locale: version
            .default_locale
            .clone()
            .unwrap_or_else(|| "en_US".to_string()),
    })
}

fn first_text(doc: &Doc, value: &serde_json::Value) -> Option<String> {
    if string(value, "type") == Some("text") {
        if let Some(lid) = string(value, "text_lid") {
            let text = doc.string_for(&doc.default_locale, lid);
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    for child in child_components(value) {
        if let Some(text) = first_text(doc, child) {
            return Some(text);
        }
    }
    None
}

fn child_components(value: &serde_json::Value) -> Vec<&serde_json::Value> {
    let mut out = Vec::new();
    match string(value, "type") {
        Some("stack") => {
            if let Some(components) = value.get("components").and_then(|value| value.as_array()) {
                out.extend(components);
            }
        }
        Some("button")
        | Some("package")
        | Some("purchase_button")
        | Some("sticky_footer")
        | Some("tab_control_button")
        | Some("footer")
        | None => {
            if let Some(stack) = object(value, "stack") {
                if let Some(components) = stack.get("components").and_then(|value| value.as_array())
                {
                    out.extend(components);
                }
            }
        }
        Some("tabs") => {
            if let Some(tabs) = value.get("tabs").and_then(|value| value.as_array()) {
                for tab in tabs {
                    if let Some(stack) = object(tab, "stack") {
                        if let Some(components) =
                            stack.get("components").and_then(|value| value.as_array())
                        {
                            out.extend(components);
                        }
                    }
                }
            }
            if let Some(control) =
                object(value, "control").and_then(|control| object(control, "stack"))
            {
                if let Some(components) =
                    control.get("components").and_then(|value| value.as_array())
                {
                    out.extend(components);
                }
            }
        }
        Some("carousel") => {
            if let Some(pages) = value.get("pages").and_then(|value| value.as_array()) {
                for page in pages {
                    if let Some(components) =
                        page.get("components").and_then(|value| value.as_array())
                    {
                        out.extend(components);
                    }
                }
            }
        }
        Some("countdown") => {
            for key in ["countdown_stack", "end_stack"] {
                if let Some(stack) = object(value, key) {
                    if let Some(components) =
                        stack.get("components").and_then(|value| value.as_array())
                    {
                        out.extend(components);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn component_label(doc: &Doc, value: &serde_json::Value) -> String {
    if let Some(name) = string(value, "name") {
        if !name.is_empty() {
            return name.to_string();
        }
    }
    match string(value, "type") {
        Some("text") => {
            let text = string(value, "text_lid")
                .map(|lid| doc.string_for(&doc.default_locale, lid))
                .unwrap_or_default();
            if text.is_empty() {
                "Text".to_string()
            } else {
                text
            }
        }
        Some("package") => string(value, "package_id").unwrap_or("").to_string(),
        Some("icon") => string(value, "icon_name").unwrap_or("").to_string(),
        Some("image") => "Image".to_string(),
        Some("timeline") => format!(
            "{} steps",
            value
                .get("items")
                .and_then(|value| value.as_array())
                .map(Vec::len)
                .unwrap_or(0)
        ),
        Some("tabs") => value
            .get("tabs")
            .and_then(|value| value.as_array())
            .map(|tabs| {
                tabs.iter()
                    .map(|tab| {
                        string(tab, "name")
                            .unwrap_or_else(|| string(tab, "id").unwrap_or(""))
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default(),
        Some("carousel") => format!(
            "{} pages",
            value
                .get("pages")
                .and_then(|value| value.as_array())
                .map(Vec::len)
                .unwrap_or(0)
        ),
        Some("button") => first_text(doc, value).unwrap_or_else(|| {
            if value
                .get("action")
                .and_then(|action| action.get("type"))
                .and_then(|value| value.as_str())
                == Some("restore_purchases")
            {
                "Restore".to_string()
            } else {
                "Button".to_string()
            }
        }),
        Some("purchase_button") => first_text(doc, value).unwrap_or_else(|| "Purchase".to_string()),
        _ => first_text(doc, value).unwrap_or_default(),
    }
}

#[derive(Clone)]
struct Row {
    id: String,
    depth: usize,
    label: String,
    kind: String,
    group: Option<String>,
    movable: bool,
}

fn flatten(doc: &Doc) -> Vec<Row> {
    let mut out = Vec::new();
    let base = object(&doc.config, "base");
    if let Some(base) = base {
        if let Some(mut stack) = object(base, "stack").cloned() {
            if stack.get("name").is_none() {
                stack["name"] = serde_json::Value::String("Content".to_string());
            }
            visit(doc, &stack, 0, false, &mut out);
        }
        if let Some(footer) = object(base, "sticky_footer") {
            let mut footer = footer.clone();
            footer["type"] = serde_json::Value::String("sticky_footer".to_string());
            visit(doc, &footer, 0, false, &mut out);
        }
    }
    out
}

fn visit(doc: &Doc, value: &serde_json::Value, depth: usize, movable: bool, out: &mut Vec<Row>) {
    let kind = string(value, "type").unwrap_or("stack").to_string();
    let id = string(value, "id").unwrap_or("").to_string();
    out.push(Row {
        id: id.clone(),
        depth,
        label: component_label(doc, value),
        kind: kind.clone(),
        group: None,
        movable,
    });
    if kind == "tabs" {
        if let Some(tabs) = value.get("tabs").and_then(|value| value.as_array()) {
            for tab in tabs {
                if let Some(stack) = object(tab, "stack") {
                    let name =
                        string(tab, "name").unwrap_or_else(|| string(tab, "id").unwrap_or(""));
                    let stack_id = string(stack, "id").unwrap_or("").to_string();
                    out.push(Row {
                        id: stack_id.clone(),
                        depth: depth + 1,
                        label: name.to_string(),
                        kind: "stack".to_string(),
                        group: Some(format!("Tab · {name}")),
                        movable: false,
                    });
                    if let Some(components) =
                        stack.get("components").and_then(|value| value.as_array())
                    {
                        for child in components {
                            visit(doc, child, depth + 2, true, out);
                        }
                    }
                }
            }
        }
        if let Some(control) = object(value, "control").and_then(|control| object(control, "stack"))
        {
            let stack_id = string(control, "id").unwrap_or("").to_string();
            out.push(Row {
                id: stack_id,
                depth: depth + 1,
                label: "Tab control".to_string(),
                kind: "stack".to_string(),
                group: Some("Tab control".to_string()),
                movable: false,
            });
            if let Some(components) = control.get("components").and_then(|value| value.as_array()) {
                for child in components {
                    visit(doc, child, depth + 2, true, out);
                }
            }
        }
        return;
    }
    if kind == "carousel" {
        if let Some(pages) = value.get("pages").and_then(|value| value.as_array()) {
            for (index, page) in pages.iter().enumerate() {
                let stack_id = string(page, "id").unwrap_or("").to_string();
                out.push(Row {
                    id: stack_id,
                    depth: depth + 1,
                    label: format!("Page {}", index + 1),
                    kind: "stack".to_string(),
                    group: Some(format!("Page {}", index + 1)),
                    movable: false,
                });
                if let Some(components) = page.get("components").and_then(|value| value.as_array())
                {
                    for child in components {
                        visit(doc, child, depth + 2, true, out);
                    }
                }
            }
        }
        return;
    }
    if kind == "countdown" {
        for (key, label) in [
            ("countdown_stack", "While counting"),
            ("end_stack", "After it ends"),
        ] {
            if let Some(stack) = object(value, key) {
                let stack_id = string(stack, "id").unwrap_or("").to_string();
                out.push(Row {
                    id: stack_id,
                    depth: depth + 1,
                    label: label.to_string(),
                    kind: "stack".to_string(),
                    group: Some(label.to_string()),
                    movable: false,
                });
                if let Some(components) = stack.get("components").and_then(|value| value.as_array())
                {
                    for child in components {
                        visit(doc, child, depth + 2, true, out);
                    }
                }
            }
        }
        return;
    }
    for child in child_components(value) {
        visit(doc, child, depth + 1, true, out);
    }
}

fn find_component<'a>(value: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
    if string(value, "id") == Some(id) {
        return Some(value);
    }
    if let Some(base) = object(value, "base") {
        if let Some(stack) = object(base, "stack") {
            if let Some(found) = find_component(stack, id) {
                return Some(found);
            }
        }
        if let Some(footer) = object(base, "sticky_footer") {
            if let Some(found) = find_component(footer, id) {
                return Some(found);
            }
        }
    }
    for child in child_components(value) {
        if let Some(found) = find_component(child, id) {
            return Some(found);
        }
    }
    None
}

fn replace_component(
    value: &mut serde_json::Value,
    id: &str,
    replacement: &serde_json::Value,
) -> bool {
    if string(value, "id") == Some(id) {
        *value = replacement.clone();
        return true;
    }
    if let Some(base) = value.get_mut("base") {
        if let Some(stack) = base.get_mut("stack") {
            if replace_component(stack, id, replacement) {
                return true;
            }
        }
        if let Some(footer) = base.get_mut("sticky_footer") {
            if replace_component(footer, id, replacement) {
                return true;
            }
        }
    }
    match string(value, "type") {
        Some("stack") => {
            if let Some(components) = value
                .get_mut("components")
                .and_then(|value| value.as_array_mut())
            {
                for child in components {
                    if replace_component(child, id, replacement) {
                        return true;
                    }
                }
            }
        }
        Some("button")
        | Some("package")
        | Some("purchase_button")
        | Some("sticky_footer")
        | Some("tab_control_button")
        | Some("footer")
        | None => {
            if let Some(stack) = value.get_mut("stack") {
                if let Some(components) = stack
                    .get_mut("components")
                    .and_then(|value| value.as_array_mut())
                {
                    for child in components {
                        if replace_component(child, id, replacement) {
                            return true;
                        }
                    }
                }
            }
        }
        Some("tabs") => {
            if let Some(tabs) = value.get_mut("tabs").and_then(|value| value.as_array_mut()) {
                for tab in tabs {
                    if let Some(stack) = tab.get_mut("stack") {
                        if let Some(components) = stack
                            .get_mut("components")
                            .and_then(|value| value.as_array_mut())
                        {
                            for child in components {
                                if replace_component(child, id, replacement) {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(control) = value
                .get_mut("control")
                .and_then(|control| control.get_mut("stack"))
            {
                if let Some(components) = control
                    .get_mut("components")
                    .and_then(|value| value.as_array_mut())
                {
                    for child in components {
                        if replace_component(child, id, replacement) {
                            return true;
                        }
                    }
                }
            }
        }
        Some("carousel") => {
            if let Some(pages) = value
                .get_mut("pages")
                .and_then(|value| value.as_array_mut())
            {
                for page in pages {
                    if let Some(components) = page
                        .get_mut("components")
                        .and_then(|value| value.as_array_mut())
                    {
                        for child in components {
                            if replace_component(child, id, replacement) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        Some("countdown") => {
            for key in ["countdown_stack", "end_stack"] {
                if let Some(stack) = value.get_mut(key) {
                    if let Some(components) = stack
                        .get_mut("components")
                        .and_then(|value| value.as_array_mut())
                    {
                        for child in components {
                            if replace_component(child, id, replacement) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    false
}

fn at_path<'a>(value: &'a serde_json::Value, path: &[&str]) -> Option<&'a serde_json::Value> {
    path.iter().try_fold(value, |value, key| value.get(*key))
}

fn set_path(value: &mut serde_json::Value, path: &[&str], new: serde_json::Value) {
    if path.is_empty() {
        *value = new;
        return;
    }
    let mut current = value;
    for key in &path[..path.len() - 1] {
        if !current
            .get(*key)
            .map(|value| value.is_object())
            .unwrap_or(false)
        {
            current[*key] = serde_json::json!({});
        }
        current = current.get_mut(*key).unwrap();
    }
    current[path[path.len() - 1]] = new;
}

#[component]
pub fn PaywallEditorPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let paywall = read.get("paywall_id").unwrap_or_default();
            drop(read);
            view! { <EditorRoute project_id=project paywall_id=paywall /> }
        }}
    }
}

#[component]
fn EditorRoute(project_id: String, paywall_id: String) -> impl IntoView {
    let paywall = RwSignal::new(None::<EditorPaywall>);
    let load_error = RwSignal::new(None::<String>);
    let doc = RwSignal::new(None::<Doc>);
    let name = RwSignal::new(String::new());
    let revision = RwSignal::new(1_i64);
    let dirty = RwSignal::new(false);
    let selected = RwSignal::new(None::<String>);
    let view = RwSignal::new("design".to_string());
    let locale = RwSignal::new("en_US".to_string());
    let dark = RwSignal::new(false);
    let intro = RwSignal::new(true);
    let pkg_preview = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let publishing = RwSignal::new(false);
    let save_error = RwSignal::new(None::<String>);
    let history = RwSignal::new(Vec::<Doc>::new());
    let future = RwSignal::new(Vec::<Doc>::new());
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let products = RwSignal::new(Vec::<CatalogProduct>::new());
    let products_ready = RwSignal::new(false);
    let ai_available = RwSignal::new(false);
    let ai_open = RwSignal::new(false);
    let navigate = use_navigate();
    let confirm = RwSignal::new(None::<&'static str>);
    let viewport_height = RwSignal::new(
        web_sys::window()
            .and_then(|window| window.inner_height().ok())
            .and_then(|value| value.as_f64())
            .unwrap_or(1000.0),
    );
    let project_for_load = project_id.clone();
    let paywall_for_load = paywall_id.clone();
    Effect::new(move |_| {
        let path = format!(
            "/v2/projects/{}/paywalls/{}?expand=components&expand=offering",
            project_for_load,
            crate::fmt::encode_uri_component(&paywall_for_load)
        );
        spawn_local(async move {
            match api::get::<EditorPaywall>(&path).await {
                Ok(answer) => {
                    name.set(answer.name.clone().unwrap_or_default());
                    revision.set(answer.revision);
                    if let Some(loaded) = doc_from(&answer) {
                        let root = at_path(&loaded.config, &["base", "stack"])
                            .and_then(|stack| string(stack, "id"))
                            .map(str::to_string);
                        selected.set(root);
                        locale.set(loaded.default_locale.clone());
                        doc.set(Some(loaded));
                    }
                    paywall.set(Some(answer));
                }
                Err(failure) => load_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_offerings = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_offerings.clone();
        spawn_local(async move {
            if let Ok(items) = paywall_lib::active_offerings(&path).await {
                offerings.set(items);
            }
        });
    });
    let project_for_products = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_products.clone();
        spawn_local(async move {
            if let Ok(items) = paywall_lib::products(&path).await {
                products.set(items);
                products_ready.set(true);
            }
        });
    });
    let project_for_ai = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_ai.clone();
        spawn_local(async move {
            if let Ok(status) = paywall_lib::ai(&path).await {
                ai_available.set(status.available);
            }
        });
    });
    Effect::new(move |_| {
        let handle = window_event_listener(leptos::ev::resize, move |_| {
            if let Some(window) = web_sys::window() {
                if let Ok(value) = window.inner_height() {
                    if let Some(value) = value.as_f64() {
                        viewport_height.set(value);
                    }
                }
            }
        });
        on_cleanup(move || handle.remove());
    });

    let phone_width = Signal::derive(move || {
        (((viewport_height.get() - 270.0) * 390.0 / 844.0).clamp(260.0, 360.0)).round()
    });
    let offering = move || -> Option<Offering> {
        let p = paywall.get()?;
        let id = p.offering_id.as_ref()?;
        if let Some(offering) = offerings
            .get()
            .into_iter()
            .find(|offering| &offering.id == id)
        {
            return Some(offering);
        }
        p.offering.clone().filter(|offering| &offering.id == id)
    };
    let packages = move || {
        offering()
            .and_then(|offering| offering.packages)
            .map(|page| {
                let mut items = page.items;
                items.sort_by(|a, b| {
                    a.position
                        .partial_cmp(&b.position)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                items
            })
            .unwrap_or_default()
    };
    let ready = move || products_ready.get();
    let any_real = move || {
        offering()
            .map(|offering| any_real_price(&offering, &products.get()))
            .unwrap_or(false)
    };

    let commit = Callback::new(move |next: Doc| {
        if let Some(current) = doc.get_untracked() {
            history.update(|items| {
                items.push(current);
                if items.len() > 100 {
                    items.remove(0);
                }
            });
            future.set(Vec::new());
        }
        doc.set(Some(next));
        dirty.set(true);
    });
    let update_component = Callback::new(move |(id, replacement): (String, serde_json::Value)| {
        let Some(current) = doc.get_untracked() else {
            return;
        };
        let mut config = current.config.clone();
        if replace_component(&mut config, &id, &replacement) {
            commit.run(Doc {
                config,
                locales: current.locales,
                default_locale: current.default_locale,
            });
        }
    });
    let set_string = Callback::new(move |(lid, value): (String, String)| {
        let Some(current) = doc.get_untracked() else {
            return;
        };
        let mut locales = current.locales.clone();
        let language = locale.get_untracked();
        locales
            .entry(language)
            .or_default()
            .insert(lid, serde_json::Value::String(value));
        commit.run(Doc {
            config: current.config,
            locales,
            default_locale: current.default_locale,
        });
    });
    let set_background = Callback::new(move |background: serde_json::Value| {
        let Some(current) = doc.get_untracked() else {
            return;
        };
        let mut config = current.config.clone();
        set_path(&mut config, &["base", "background"], background);
        commit.run(Doc {
            config,
            locales: current.locales,
            default_locale: current.default_locale,
        });
    });
    let undo = Callback::new(move |()| {
        let mut previous = None;
        history.update(|items| previous = items.pop());
        let Some(previous) = previous else {
            return;
        };
        if let Some(current) = doc.get_untracked() {
            future.update(|items| items.push(current));
        }
        doc.set(Some(previous));
        dirty.set(true);
    });
    let redo = Callback::new(move |()| {
        let mut next = None;
        future.update(|items| next = items.pop());
        let Some(next) = next else {
            return;
        };
        if let Some(current) = doc.get_untracked() {
            history.update(|items| items.push(current));
        }
        doc.set(Some(next));
        dirty.set(true);
    });

    let project_for_save = project_id.clone();
    let paywall_for_save = paywall_id.clone();
    let save = {
        let project_for_save = project_for_save.clone();
        let paywall_for_save = paywall_for_save.clone();
        Callback::new(move |()| {
            let Some(current) = doc.get_untracked() else {
                return;
            };
            if saving.get_untracked() {
                return;
            }
            saving.set(true);
            save_error.set(None);
            let path = format!(
                "/v2/projects/{}/paywalls/{}",
                project_for_save,
                crate::fmt::encode_uri_component(&paywall_for_save)
            );
            let body = serde_json::json!({
                "revision": revision.get_untracked(),
                "components_config": current.config,
                "components_localizations": current.locales,
                "default_locale": current.default_locale,
                "name": (!name.get_untracked().trim().is_empty()).then_some(name.get_untracked().trim()),
            });
            spawn_local(async move {
                match api::patch::<EditorPaywall, _>(&path, &body).await {
                    Ok(answer) => {
                        revision.set(answer.revision);
                        dirty.set(false);
                        paywall.update(|current| {
                            if let Some(current) = current {
                                current.revision = answer.revision;
                            }
                        });
                    }
                    Err(failure) => save_error.set(Some(failure.message)),
                }
                saving.set(false);
            });
        })
    };
    let project_for_publish = project_id.clone();
    let paywall_for_publish = paywall_id.clone();
    let publish = {
        let project_for_publish = project_for_publish.clone();
        let paywall_for_publish = paywall_for_publish.clone();
        Callback::new(move |()| {
            let Some(current) = doc.get_untracked() else {
                return;
            };
            if publishing.get_untracked() {
                return;
            }
            publishing.set(true);
            save_error.set(None);
            let base = format!(
                "/v2/projects/{}/paywalls/{}",
                project_for_publish,
                crate::fmt::encode_uri_component(&paywall_for_publish)
            );
            let body = serde_json::json!({
                "revision": revision.get_untracked(),
                "components_config": current.config,
                "components_localizations": current.locales,
                "default_locale": current.default_locale,
                "name": (!name.get_untracked().trim().is_empty()).then_some(name.get_untracked().trim()),
            });
            spawn_local(async move {
                match api::patch::<EditorPaywall, _>(&base, &body).await {
                    Ok(answer) => {
                        revision.set(answer.revision);
                        dirty.set(false);
                        match api::post_empty::<serde_json::Value>(&format!(
                            "{base}/actions/publish"
                        ))
                        .await
                        {
                            Ok(_) => {
                                let _ = api::get::<EditorPaywall>(&format!(
                                    "{base}?expand=components&expand=offering"
                                ))
                                .await
                                .map(|fresh| paywall.set(Some(fresh)));
                            }
                            Err(failure) => save_error.set(Some(failure.message)),
                        }
                    }
                    Err(failure) => save_error.set(Some(failure.message)),
                }
                publishing.set(false);
            });
        })
    };
    let project_for_attach = project_id.clone();
    let paywall_for_attach = paywall_id.clone();
    let attach = Callback::new(move |offering_id: String| {
        let path = format!(
            "/v2/projects/{}/paywalls/{}/actions/attach_offering",
            project_for_attach,
            crate::fmt::encode_uri_component(&paywall_for_attach)
        );
        let project = project_for_attach.clone();
        let paywall_id_for_detail = paywall_for_attach.clone();
        spawn_local(async move {
            if api::post::<serde_json::Value, _>(
                &path,
                &serde_json::json!({ "offering_id": offering_id }),
            )
            .await
            .is_ok()
            {
                let detail = format!(
                    "/v2/projects/{}/paywalls/{}?expand=components&expand=offering",
                    project,
                    crate::fmt::encode_uri_component(&paywall_id_for_detail)
                );
                if let Ok(fresh) = api::get::<EditorPaywall>(&detail).await {
                    paywall.set(Some(fresh));
                }
            }
        });
    });

    let project_for_duplicate = project_id.clone();
    let paywall_for_duplicate = paywall_id.clone();
    let navigate_for_duplicate = navigate.clone();
    let duplicate = Callback::new(move |()| {
        let current = doc.get_untracked();
        let project = project_for_duplicate.clone();
        let paywall_id = paywall_for_duplicate.clone();
        let navigate = navigate_for_duplicate.clone();
        spawn_local(async move {
            let base = format!(
                "/v2/projects/{}/paywalls/{}",
                project,
                crate::fmt::encode_uri_component(&paywall_id)
            );
            if dirty.get_untracked() {
                let Some(current) = current else {
                    return;
                };
                let body = serde_json::json!({
                    "revision": revision.get_untracked(),
                    "components_config": current.config,
                    "components_localizations": current.locales,
                    "default_locale": current.default_locale,
                    "name": (!name.get_untracked().trim().is_empty()).then_some(name.get_untracked().trim()),
                });
                if let Err(failure) = api::patch::<EditorPaywall, _>(&base, &body).await {
                    save_error.set(Some(failure.message));
                    return;
                }
            }
            match api::post::<serde_json::Value, _>(
                &format!("{base}/actions/duplicate"),
                &serde_json::json!({}),
            )
            .await
            {
                Ok(answer) => {
                    if let Some(id) = answer.get("id").and_then(|value| value.as_str()) {
                        navigate(
                            &format!("/projects/{project}/paywalls/{id}"),
                            NavigateOptions::default(),
                        );
                    }
                }
                Err(failure) => save_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_delete_action = project_id.clone();
    let paywall_for_delete_action = paywall_id.clone();
    let navigate_for_delete = navigate.clone();
    let delete_paywall = Callback::new(move |()| {
        let project = project_for_delete_action.clone();
        let paywall_id = paywall_for_delete_action.clone();
        let navigate = navigate_for_delete.clone();
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{}/paywalls/{}",
                project,
                crate::fmt::encode_uri_component(&paywall_id)
            );
            match api::delete::<serde_json::Value>(&path).await {
                Ok(_) => {
                    navigate(
                        &format!("/projects/{project}/paywalls"),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => save_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_unpublish = project_id.clone();
    let paywall_for_unpublish = paywall_id.clone();
    let unpublish = Callback::new(move |()| {
        let project = project_for_unpublish.clone();
        let paywall_id = paywall_for_unpublish.clone();
        spawn_local(async move {
            let base = format!(
                "/v2/projects/{}/paywalls/{}",
                project,
                crate::fmt::encode_uri_component(&paywall_id)
            );
            match api::post_empty::<serde_json::Value>(&format!("{base}/actions/unpublish")).await {
                Ok(_) => {
                    if let Ok(fresh) = api::get::<EditorPaywall>(&format!(
                        "{base}?expand=components&expand=offering"
                    ))
                    .await
                    {
                        paywall.set(Some(fresh));
                    }
                }
                Err(failure) => save_error.set(Some(failure.message)),
            }
        });
    });

    let apply_ai = Callback::new(move |(generated, _offering): (Generation, String)| {
        let root = generated
            .components_config
            .get("base")
            .and_then(|base| base.get("stack"))
            .and_then(|stack| stack.get("id"))
            .and_then(|id| id.as_str())
            .map(str::to_string);
        selected.set(root);
        if let Some(n) = generated.name.clone().filter(|name| !name.is_empty()) {
            if name.get_untracked().trim().is_empty() {
                name.set(n);
            }
        }
        locale.set(
            generated
                .default_locale
                .clone()
                .unwrap_or_else(|| "en_US".to_string()),
        );
        let locales =
            serde_json::from_value(generated.components_localizations).unwrap_or_default();
        doc.set(Some(Doc {
            config: generated.components_config,
            locales,
            default_locale: generated
                .default_locale
                .unwrap_or_else(|| "en_US".to_string()),
        }));
        dirty.set(true);
    });

    let project_for_ai_dialog = project_id.clone();
    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let crumbs = view! {
        <>
            <a class="cat-crumb-up" href=format!("/projects/{project_for_crumbs}/paywalls")>"Paywalls"</a>
            <span class="cat-crumb-up">"/"</span>
            <b class="cat-crumb">{move || if name.get().is_empty() { "Paywall".to_string() } else { name.get() }}</b>
        </>
    }
    .into_any();

    view! {
        <Shell title="Paywall" project_id=project_for_shell crumbs=crumbs>
            <div class="pe">
                <div class="pe-head">
                    <div class="pe-title">
                        <input class="pe-name" aria-label="Paywall name" placeholder="Untitled paywall" prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); dirty.set(true); } />
                        <div class="pe-meta">
                            {move || {
                                let (label, tone) = if dirty.get() {
                                    ("Unsaved changes".to_string(), "gold")
                                } else if let Some(p) = paywall.get() {
                                    if p.published_at.is_some() {
                                        if p.components.as_ref().and_then(|components| components.draft.as_ref()).is_some() {
                                            ("Published, with changes".to_string(), "gold")
                                        } else {
                                            ("Published".to_string(), "up")
                                        }
                                    } else {
                                        ("Not published".to_string(), "muted")
                                    }
                                } else {
                                    ("Not published".to_string(), "muted")
                                };
                                view! { <Tag tone=tone>{label}</Tag> }
                            }}
                            {move || match (paywall.get(), offering()) {
                                (Some(_), Some(offering)) => {
                                    let count = offering.packages.as_ref().map(|page| page.items.len()).unwrap_or(0);
                                    view! {
                                        <span class="subtle">"Offering "<code>{offering.lookup_key.clone()}</code>" · "{count}" package"{if count == 1 { "" } else { "s" }}</span>
                                    }.into_any()
                                }
                                (Some(_), None) => view! {
                                    <span class="pe-attach">
                                        <span class="subtle">"No offering."</span>
                                        <select class="select sm" aria-label="Attach to offering" prop:value="" on:change=move |event| {
                                            let value = event_target_value(&event);
                                            if !value.is_empty() { attach.run(value); }
                                        }>
                                            <option value="">"Attach to…"</option>
                                            {offerings.get().into_iter().map(|offering| view! { <option value=offering.id.clone()>{offering.display_name}</option> }).collect_view()}
                                        </select>
                                    </span>
                                }.into_any(),
                                _ => ().into_any(),
                            }}
                        </div>
                    </div>
                    <div class="pe-actions">
                        <button type="button" class="ib" aria-label="Undo" title="Undo (⌘Z)" disabled=move || history.get().is_empty() on:click=move |_| undo.run(())><Icon name="undo" /></button>
                        <button type="button" class="ib" aria-label="Redo" title="Redo (⇧⌘Z)" disabled=move || future.get().is_empty() on:click=move |_| redo.run(())><Icon name="redo" /></button>
                        {move || ai_available.get().then(|| view! {
                            <button type="button" class="btn btn-line" on:click=move |_| ai_open.set(true)><Icon name="spark" />"Generate with AI"</button>
                        })}
                        <button type="button" class="btn btn-line" disabled=move || saving.get() || doc.get().is_none() on:click=move |_| save.run(())>{move || if saving.get() { "Saving…" } else { "Save draft" }}</button>
                        <button type="button" class="btn btn-dark" disabled=move || publishing.get() || doc.get().is_none() on:click=move |_| publish.run(())>{move || if publishing.get() { "Publishing…" } else { "Publish" }}</button>
                        {move || paywall.get().map(|paywall_now| view! {
                            <Menu label="Paywall actions".to_string() items=vec![
                                MenuItem::action("Save a version…", "archive", Callback::new(|_| ())),
                                MenuItem::action("Duplicate", "copy", duplicate),
                                if paywall_now.published_at.is_some() {
                                    MenuItem::action("Unpublish", "archive", Callback::new(move |_| confirm.set(Some("unpublish"))))
                                } else {
                                    MenuItem { disabled: true, hint_text: Some("Not published".to_string()), ..MenuItem::action("Unpublish", "archive", Callback::new(|_| ())) }
                                },
                                MenuItem::separator(),
                                MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| confirm.set(Some("delete")))) },
                            ] />
                        })}
                    </div>
                </div>
                {move || save_error.get().map(|message| view! {
                    <div class="banner err" role="alert">
                        <span style="flex: 1">{message}</span>
                        <button type="button" class="ib" aria-label="Dismiss" on:click=move |_| save_error.set(None)><Icon name="close" /></button>
                    </div>
                })}
                <div class="tabs">
                    <div role="tablist" aria-label="Editor">
                        {move || {
                            let labels = [("design", "Design".to_string()), ("localizations", format!("Localizations · {}", doc.get().map(|doc| doc.locales.len()).unwrap_or(0))), ("json", "JSON".to_string())];
                            labels.into_iter().map(|(value, label)| {
                                let selected_tab = move || view.get() == value;
                                view! {
                                    <button id=format!("pe-{value}") type="button" role="tab" aria-selected=move || selected_tab().to_string() aria-controls=format!("pe-{value}-panel") tabindex=move || if selected_tab() { "0" } else { "-1" } on:click=move |_| view.set(value.to_string())>{label}</button>
                                }
                            }).collect_view()
                        }}
                    </div>
                    <div class="tabs-r">
                        <div class="pe-tools" role="toolbar" aria-label="Preview">
                            <select class="select sm" aria-label="Locale" prop:value=move || locale.get() on:change=move |event| locale.set(event_target_value(&event))>
                                {move || doc.get().map(|doc| {
                                    let mut locales = doc.locales.keys().cloned().collect::<Vec<_>>();
                                    locales.sort();
                                    locales.into_iter().map(|language| view! {
                                        <option value=language.clone()>{format!("{language}{}", if language == doc.default_locale { " (default)" } else { "" })}</option>
                                    }).collect_view()
                                })}
                            </select>
                            <div class="seg" role="group" aria-label="Appearance">
                                <button type="button" aria-pressed=move || (!dark.get()).to_string() on:click=move |_| dark.set(false)>"Light"</button>
                                <button type="button" aria-pressed=move || dark.get().to_string() on:click=move |_| dark.set(true)>"Dark"</button>
                            </div>
                            <crate::pages::settings_ui::Switch checked=Signal::derive(move || intro.get()) label="Intro offer".to_string() on_click=Callback::new(move |value| intro.set(value)) />
                            <button type="button" class="btn btn-line pe-prob" aria-expanded="false"><Icon name="check" />"No problems"</button>
                        </div>
                    </div>
                </div>
                {move || load_error.get().map(|message| view! {
                    <div class="banner err" role="alert">"The paywall could not be loaded: "{message}</div>
                })}
                {move || match (doc.get(), load_error.get()) {
                    (None, None) => view! { <div class="panel pb subtle">"Loading…"</div> }.into_any(),
                    (None, Some(_)) => ().into_any(),
                    (Some(current), _) if view.get() == "design" => {
                        let rows = flatten(&current);
                        let selected_id = selected.get();
                        let selected_component = selected_id.as_ref().and_then(|id| find_component(&current.config, id)).cloned();
                        let phone = editor_phone_html(template_for_name(&name.get()), phone_width.get());
                        let packages_now = packages();
                        let ready_now = ready();
                        let any_real_now = any_real();
                        view! {
                            <div class="pe-grid">
                                <section class="panel pe-tree" aria-label="Layers">
                                    <div class="pe-ph">
                                        <span class="label">"Layers"</span>
                                        <AddMenu />
                                    </div>
                                    <div class="pe-rows" role="tree" aria-label="Components" tabindex="0">
                                        {rows.into_iter().map(|row| {
                                            let id = row.id.clone();
                                            let on = selected_id.as_deref() == Some(id.as_str());
                                            let label = row.label.clone();
                                            let kind_label = type_label(&row.kind);
                                            let glyph_text = glyph(&row.kind);
                                            let group = row.group.clone();
                                            let depth = row.depth;
                                            let id_for_click = id.clone();
                                            view! {
                                                <div data-row=id.clone() role="treeitem" attr:aria-level=(depth + 1).to_string() aria-selected=on.to_string() class=format!("pe-row{}{}{}", if on { " on" } else { "" }, if group.is_some() { " grp" } else { "" }, "") draggable=row.movable.to_string() style=format!("padding-left: {}px;", 8 + depth * 14) on:click=move |_| selected.set(Some(id_for_click.clone()))>
                                                    {(0..depth).map(|index| view! { <i class="pe-guide" style=format!("left: {}px;", 14 + index * 14)></i> }).collect_view()}
                                                    <span class="pe-glyph" aria-hidden="true">{glyph_text}</span>
                                                    <span class="pe-label">{if let Some(group) = group.clone() { view! { <b>{group}</b> }.into_any() } else if label.is_empty() { view! { <span class="subtle">{kind_label}</span> }.into_any() } else { view! { {label.clone()} }.into_any() }}</span>
                                                    {if group.is_some() { ().into_any() } else { view! { <span class="pe-type">{kind_label}</span> }.into_any() }}
                                                    {row.movable.then(|| {
                                                        let name = if label.is_empty() { kind_label.to_string() } else { label.clone() };
                                                        view! {
                                                            <span class="pe-acts" on:click=move |event| event.stop_propagation()>
                                                                <button type="button" class="ib" aria-label=format!("Move {name} up")><Icon name="up" /></button>
                                                                <button type="button" class="ib" aria-label=format!("Move {name} down")><Icon name="down" /></button>
                                                                <button type="button" class="ib" aria-label=format!("Duplicate {name}")><Icon name="copy" /></button>
                                                                <button type="button" class="ib" aria-label=format!("Remove {name}")><Icon name="trash" /></button>
                                                            </span>
                                                        }
                                                    })}
                                                </div>
                                            }
                                        }).collect_view()}
                                        <p class="subtle pe-keys">"Drag to reorder or drop into a container. Keys: ↑ ↓ select, ⌥↑ ⌥↓ move, ⌥→ into the stack above, ⌥← out, ⌘D duplicate, ⌫ remove."</p>
                                    </div>
                                </section>
                                <section class="pe-stage" aria-label="Preview">
                                    <div class="pe-pkgs" role="group" aria-label="Preview package">
                                        {(!packages_now.is_empty()).then(|| view! {
                                            <>
                                                <span class="label">"Selected"</span>
                                                <select class="select sm" aria-label="Selected package in preview" prop:value=move || pkg_preview.get().unwrap_or_default() on:change=move |event| {
                                                    let value = event_target_value(&event);
                                                    pkg_preview.set((!value.is_empty()).then_some(value));
                                                }>
                                                    <option value="">"Default"</option>
                                                    {packages_now.iter().map(|package| view! {
                                                        <option value=package.lookup_key.clone()>{if package.display_name.is_empty() { package.lookup_key.clone() } else { package.display_name.clone() }}</option>
                                                    }).collect_view()}
                                                </select>
                                            </>
                                        })}
                                    </div>
                                    <PhonePreview html=phone selected=selected on_pick=Callback::new(move |id: String| selected.set(Some(id))) />
                                    <p class="subtle pe-cap" data-testid="price-note">{if !ready_now {
                                        "Sample prices until the offering's products load."
                                    } else if any_real_now {
                                        "Test Store prices from the offering's products; sample prices where a product has none."
                                    } else {
                                        "Sample prices: no product in this offering has any Test Store price."
                                    }}{" Devices show the store's local price."}</p>
                                </section>
                                <section class="panel pe-props" aria-label="Properties">
                                    {if let Some(component) = selected_component.clone() {
                                        let kind = string(&component, "type").unwrap_or("stack").to_string();
                                        let component_id = string(&component, "id").unwrap_or("").to_string();
                                        let on_change = Callback::new(move |replacement: serde_json::Value| update_component.run((component_id.clone(), replacement)));
                                        match kind.as_str() {
                                            "stack" => view! { <StackPanel c=component on_change=on_change /> }.into_any(),
                                            "text" => view! { <TextPanel c=component doc=current.clone() locale=locale.get() on_change=on_change on_string=set_string /> }.into_any(),
                                            "image" => view! { <ImagePanel c=component on_change=on_change /> }.into_any(),
                                            _ => view! { <GenericPanel c=component /> }.into_any(),
                                        }
                                    } else {
                                        view! { <BackgroundPanel doc=current.clone() on_background=set_background /> }.into_any()
                                    }}
                                </section>
                            </div>
                        }.into_any()
                    }
                    (Some(current), _) if view.get() == "json" => view! {
                        <section class="panel pe-json" aria-label="Components JSON">
                            <div class="pe-ph"><span class="label">"What the SDK receives after you publish"</span></div>
                            <textarea class="textarea mono pe-code" aria-label="Paywall JSON" spellcheck="false" prop:value=serde_json::to_string_pretty(&serde_json::json!({ "components_config": current.config, "components_localizations": current.locales, "default_locale": current.default_locale })).unwrap_or_default()></textarea>
                        </section>
                    }.into_any(),
                    (Some(current), _) => view! {
                        <section class="panel pe-loc" aria-label="Localizations">
                            <div class="pe-ph"><span class="label">{format!("{} languages", current.locales.len())}</span></div>
                            <div class="pb subtle">"Editing translations and the raw JSON is a later block. The design panel is the first slice."</div>
                        </section>
                    }.into_any(),
                }}
            </div>
            {move || confirm.get().map(|kind| {
                if kind == "delete" {
                    view! {
                        <ConfirmDialog
                            title="Delete this paywall?".to_string()
                            confirm_label="Delete paywall".to_string()
                            danger=true
                            on_close=Callback::new(move |_| confirm.set(None))
                            on_confirm=Callback::new(move |_| { confirm.set(None); delete_paywall.run(()); })
                        >
                            <p>"Apps stop showing it on their next offerings fetch. This cannot be undone."</p>
                        </ConfirmDialog>
                    }.into_any()
                } else {
                    view! {
                        <ConfirmDialog
                            title="Unpublish this paywall?".to_string()
                            confirm_label="Unpublish".to_string()
                            on_close=Callback::new(move |_| confirm.set(None))
                            on_confirm=Callback::new(move |_| { confirm.set(None); unpublish.run(()); })
                        >
                            <p>"Apps stop receiving it. Your content stays as a draft."</p>
                        </ConfirmDialog>
                    }.into_any()
                }
            })}
        {move || ai_open.get().then(|| view! {
                <GeneratePaywallDialog
                    project_id=project_for_ai_dialog.clone()
                    offerings=offering().into_iter().collect()
                    on_close=Callback::new(move |_| ai_open.set(false))
                    on_apply=apply_ai
                    hide_offering=true
                />
            })}
        </Shell>
    }
}

#[component]
fn PhonePreview(
    html: String,
    selected: RwSignal<Option<String>>,
    on_pick: Callback<String>,
) -> impl IntoView {
    let container = NodeRef::<leptos::html::Div>::new();
    let html_for_effect = html.clone();
    Effect::new(move |_| {
        let _ = html_for_effect.clone();
        let selected = selected.get();
        let Some(container) = container.get_untracked() else {
            return;
        };
        if let Ok(nodes) = container.query_selector_all(".pwr-focus") {
            for index in 0..nodes.length() {
                if let Some(node) = nodes
                    .item(index)
                    .and_then(|node| node.dyn_into::<web_sys::Element>().ok())
                {
                    let _ = node.class_list().remove_1("pwr-focus");
                }
            }
        }
        let Some(selected) = selected else { return };
        if let Ok(Some(node)) = container.query_selector(&format!("[data-pw-id=\"{selected}\"]")) {
            let _ = node.class_list().add_1("pwr-focus");
        }
    });
    view! {
        <div
            class="pwr-pick"
            node_ref=container
            inner_html=html
            on:click=move |event: web_sys::MouseEvent| {
                let target = event.target().and_then(|target| target.dyn_into::<web_sys::Element>().ok());
                if let Some(node) = target.and_then(|target| target.closest("[data-pw-id]").ok().flatten()) {
                    if let Some(id) = node.get_attribute("data-pw-id") {
                        on_pick.run(id);
                    }
                }
            }
        ></div>
    }
}

#[component]
fn AddMenu() -> impl IntoView {
    let open = RwSignal::new(false);
    view! {
        <span style="position: relative; display: inline-flex;">
            <button type="button" class="btn btn-line pe-add" aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|open| *open = !*open)>
                "Add"
                <Icon name="updown" />
            </button>
            {move || open.get().then(|| view! {
                <div class="menu" role="menu" aria-label="Add" style="left: auto; right: 0; width: 220px;">
                    {["text", "image", "icon", "stack", "button", "package", "purchase_button", "sticky_footer", "timeline", "tabs", "carousel", "video", "countdown", "web_view"].into_iter().map(|kind| view! {
                        <button type="button" role="menuitem" on:click=move |_| open.set(false)>{type_label(kind)}</button>
                    }).collect_view()}
                </div>
            })}
        </span>
    }
}

#[component]
fn PfSection(title: String, children: Children) -> impl IntoView {
    view! {
        <details class="pf-sec" open>
            <summary>{title}</summary>
            <div class="pf-body">{children()}</div>
        </details>
    }
}

#[component]
fn PfRow(
    label: String,
    #[prop(optional)] hint: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="pf-row">
            <label>{label}</label>
            <div class="pf-ctl">{children()}</div>
            {hint.map(|hint| view! { <span class="pf-hint">{hint}</span> })}
        </div>
    }
}

#[component]
fn PfSelect(
    value: String,
    label: String,
    options: &'static [(&'static str, &'static str)],
    on_change: Callback<String>,
) -> impl IntoView {
    view! {
        <select class="select" aria-label=label prop:value=value on:change=move |event| on_change.run(event_target_value(&event))>
            {options.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
        </select>
    }
}

#[component]
fn PfSeg(
    value: String,
    label: String,
    options: &'static [(&'static str, &'static str)],
    on_change: Callback<String>,
) -> impl IntoView {
    let current = value.clone();
    view! {
        <div class="seg pf-seg" role="group" aria-label=label>
            {options.iter().map(|(value, label)| {
                let option_value = *value;
                let pressed = current == option_value;
                view! {
                    <button type="button" aria-pressed=pressed.to_string() on:click=move |_| on_change.run(option_value.to_string())>{*label}</button>
                }
            }).collect_view()}
        </div>
    }
}

#[component]
fn PfNumber(
    value: f64,
    label: String,
    #[prop(optional)] min: Option<f64>,
    #[prop(optional)] max: Option<f64>,
    #[prop(default = 1.0)] step: f64,
    on_change: Callback<f64>,
) -> impl IntoView {
    view! {
        <input
            aria-label=label
            class="input pf-num"
            type="number"
            prop:value=if value.fract() == 0.0 { format!("{value:.0}") } else { format!("{value}") }
            min=min.map(|min| min.to_string())
            max=max.map(|max| max.to_string())
            step=format!("{step}")
            on:change=move |event| {
                if let Ok(value) = event_target_value(&event).parse::<f64>() {
                    on_change.run(value);
                }
            }
        />
    }
}

#[component]
fn PfBox(value: [f64; 4], label: String, on_change: Callback<[f64; 4]>) -> impl IntoView {
    let labels: [(&str, usize); 4] = [("top", 0), ("trailing", 1), ("bottom", 2), ("leading", 3)];
    view! {
        <div class="pf-box" role="group" aria-label=label.clone()>
            {labels.into_iter().map(|(side, index)| {
                let label = format!("{label} {side}");
                view! {
                    <PfNumber value=value[index] label=label on_change=Callback::new(move |number| {
                        let mut next = value;
                        next[index] = number;
                        on_change.run(next);
                    }) />
                }
            }).collect_view()}
        </div>
    }
}

fn edited(c: &serde_json::Value, path: &[&str], value: serde_json::Value) -> serde_json::Value {
    let mut next = c.clone();
    set_path(&mut next, path, value);
    next
}

fn visibility_head(
    c: &serde_json::Value,
    on_change: Callback<serde_json::Value>,
    kind: &str,
) -> AnyView {
    let id = string(c, "id").unwrap_or("").to_string();
    let visible = bool_value(c, "visible").unwrap_or(true);
    let label = type_label(kind);
    let c_for_visibility = c.clone();
    view! {
        <div class="pf-head">
            <div><span class="label">{label}</span>{" "}<code class="subtle">{id}</code></div>
            <label class="check pf-vis">
                <input type="checkbox" prop:checked=visible on:change=move |event| {
                    let mut next = c_for_visibility.clone();
                    if event_target_checked(&event) {
                        next.as_object_mut().map(|object| object.remove("visible"));
                    } else {
                        next["visible"] = serde_json::Value::Bool(false);
                    }
                    on_change.run(next);
                } />
                "Visible"
            </label>
        </div>
    }
    .into_any()
}

#[component]
fn StackPanel(c: serde_json::Value, on_change: Callback<serde_json::Value>) -> impl IntoView {
    let direction = at_path(&c, &["dimension", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("vertical")
        .to_string();
    let alignment = at_path(&c, &["dimension", "alignment"])
        .and_then(|value| value.as_str())
        .unwrap_or("center")
        .to_string();
    let distribution = at_path(&c, &["dimension", "distribution"])
        .and_then(|value| value.as_str())
        .unwrap_or("start")
        .to_string();
    let spacing = number(&c, "spacing").unwrap_or(0.0);
    let width = at_path(&c, &["size", "width", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("fit")
        .to_string();
    let height = at_path(&c, &["size", "height", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("fit")
        .to_string();
    let width_value = at_path(&c, &["size", "width", "value"])
        .and_then(|value| value.as_f64())
        .unwrap_or(100.0);
    let height_value = at_path(&c, &["size", "height", "value"])
        .and_then(|value| value.as_f64())
        .unwrap_or(100.0);
    let padding = [
        at_path(&c, &["padding", "top"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "trailing"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "bottom"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "leading"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
    ];
    let margin = [
        at_path(&c, &["margin", "top"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "trailing"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "bottom"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "leading"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
    ];
    let pill = at_path(&c, &["shape", "type"]).and_then(|value| value.as_str()) == Some("pill");
    let corner = at_path(&c, &["shape", "corners", "top_leading"])
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0);
    let background_kind = match c.get("background") {
        None | Some(serde_json::Value::Null) => "none",
        Some(background)
            if background.get("type").and_then(|value| value.as_str()) == Some("image") =>
        {
            "image"
        }
        Some(background)
            if at_path(background, &["value", "light", "type"])
                .and_then(|value| value.as_str())
                == Some("linear") =>
        {
            "gradient"
        }
        _ => "color",
    };
    let border_width = at_path(&c, &["border", "width"])
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0);
    let shadow_radius = at_path(&c, &["shadow", "radius"])
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0);
    let badge = c.get("badge").is_some();
    let head = visibility_head(&c, on_change, "stack");
    let c_direction = c.clone();
    let c_alignment = c.clone();
    let c_distribution = c.clone();
    let c_spacing = c.clone();
    let c_padding = c.clone();
    let c_margin = c.clone();
    let c_background = c.clone();
    let c_corners = c.clone();
    let c_border = c.clone();
    let c_shadow = c.clone();
    let c_width_fixed = c.clone();
    let c_height_fixed = c.clone();
    let c_width_select = c.clone();
    let c_height_select = c.clone();
    let c_corners_number = c.clone();
    let direction_for_seg = direction.clone();
    let alignment_options: &'static [(&'static str, &'static str)] = if direction == "horizontal" {
        &[("top", "Top"), ("center", "Center"), ("bottom", "Bottom")]
    } else if direction == "zlayer" {
        &[
            ("top_leading", "Top leading"),
            ("top", "Top"),
            ("top_trailing", "Top trailing"),
            ("leading", "Leading"),
            ("center", "Center"),
            ("trailing", "Trailing"),
            ("bottom_leading", "Bottom leading"),
            ("bottom", "Bottom"),
            ("bottom_trailing", "Bottom trailing"),
        ]
    } else {
        &[
            ("leading", "Leading"),
            ("center", "Center"),
            ("trailing", "Trailing"),
        ]
    };
    let width_for_select = width.clone();
    let height_for_select = height.clone();
    view! {
        <div class="pf" aria-label="Stack properties">
            {head}
            <PfSection title="Layout".to_string()>
                <PfRow label="Direction".to_string()>
                    <PfSeg value=direction_for_seg label="Direction".to_string() options=&[("vertical", "Vertical"), ("horizontal", "Horizontal"), ("zlayer", "Overlay")] on_change=Callback::new(move |value: String| {
                        let mut next = c_direction.clone();
                        next["dimension"] = if value == "zlayer" {
                            serde_json::json!({ "type": "zlayer", "alignment": "center" })
                        } else {
                            serde_json::json!({ "type": value, "alignment": "center", "distribution": "start" })
                        };
                        on_change.run(next);
                    }) />
                </PfRow>
                <PfRow label="Alignment".to_string()>
                    <PfSelect value=alignment.clone() label="Alignment".to_string() options=alignment_options on_change=Callback::new(move |value| {
                        let mut next = c_alignment.clone();
                        next["dimension"]["alignment"] = serde_json::Value::String(value);
                        on_change.run(next);
                    }) />
                </PfRow>
                {(direction != "zlayer").then(|| view! {
                    <PfRow label="Distribution".to_string()>
                        <PfSelect value=distribution.clone() label="Distribution".to_string() options=&[("start", "Start"), ("center", "Center"), ("end", "End"), ("space_between", "Space between"), ("space_around", "Space around"), ("space_evenly", "Space evenly")] on_change=Callback::new(move |value| {
                            let mut next = c_distribution.clone();
                            next["dimension"]["distribution"] = serde_json::Value::String(value);
                            on_change.run(next);
                        }) />
                    </PfRow>
                })}
                <PfRow label="Spacing".to_string()>
                    <PfNumber value=spacing label="Spacing".to_string() min=0.0 on_change=Callback::new(move |value| {
                        on_change.run(edited(&c_spacing, &["spacing"], serde_json::json!(value)));
                    }) />
                </PfRow>
                <PfRow label="Size".to_string()>
                    <div class="pf-pair">
                        <span class="pf-mini">"W"</span>
                        <span class="pf-size">
                            <PfSelect value=width_for_select label="Width".to_string() options=&[("fit", "Fit"), ("fill", "Fill"), ("fixed", "Fixed")] on_change=Callback::new(move |value| {
                                on_change.run(edited(&c_width_select, &["size", "width"], serde_json::json!({ "type": value, "value": if value == "fixed" { 100 } else { 0 } })));
                            }) />
                            {(width == "fixed").then(|| view! { <PfNumber value=width_value label="width in points".to_string() min=0.0 on_change=Callback::new(move |value| on_change.run(edited(&c_width_fixed, &["size", "width", "value"], serde_json::json!(value)))) /> })}
                        </span>
                        <span class="pf-mini">"H"</span>
                        <span class="pf-size">
                            <PfSelect value=height_for_select label="Height".to_string() options=&[("fit", "Fit"), ("fill", "Fill"), ("fixed", "Fixed")] on_change=Callback::new(move |value| {
                                on_change.run(edited(&c_height_select, &["size", "height"], serde_json::json!({ "type": value, "value": if value == "fixed" { 100 } else { 0 } })));
                            }) />
                            {(height == "fixed").then(|| view! { <PfNumber value=height_value label="height in points".to_string() min=0.0 on_change=Callback::new(move |value| on_change.run(edited(&c_height_fixed, &["size", "height", "value"], serde_json::json!(value)))) /> })}
                        </span>
                    </div>
                </PfRow>
                <PfRow label="Padding".to_string()>
                    <PfBox value=padding label="Padding".to_string() on_change=Callback::new(move |values: [f64; 4]| {
                        on_change.run(edited(&c_padding, &["padding"], serde_json::json!({ "top": values[0], "trailing": values[1], "bottom": values[2], "leading": values[3] })));
                    }) />
                </PfRow>
                <PfRow label="Margin".to_string()>
                    <PfBox value=margin label="Margin".to_string() on_change=Callback::new(move |values: [f64; 4]| {
                        on_change.run(edited(&c_margin, &["margin"], serde_json::json!({ "top": values[0], "trailing": values[1], "bottom": values[2], "leading": values[3] })));
                    }) />
                </PfRow>
            </PfSection>
            <PfSection title="Style".to_string()>
                <PfRow label="Background".to_string()>
                    <PfSelect value=background_kind.to_string() label="Background".to_string() options=&[("none", "None"), ("color", "Colour"), ("gradient", "Gradient"), ("image", "Image")] on_change=Callback::new(move |value: String| {
                        let background = match value.as_str() {
                            "none" => serde_json::Value::Null,
                            "color" => serde_json::json!({ "type": "color", "value": { "light": { "type": "hex", "value": "#f5f5f5ff" } } }),
                            "gradient" => serde_json::json!({ "type": "color", "value": { "light": { "type": "linear", "degrees": 180, "points": [{ "color": "#ffffffff", "percent": 0 }, { "color": "#e5e5e5ff", "percent": 100 }] } } }),
                            _ => serde_json::json!({ "type": "image", "value": { "light": { "original": "" } }, "fit_mode": "fill" }),
                        };
                        on_change.run(edited(&c_background, &["background"], background));
                    }) />
                </PfRow>
                <PfRow label="Corners".to_string()>
                    <span class="pf-pair">
                        <PfSeg value=if pill { "pill".to_string() } else { "rect".to_string() } label="Shape".to_string() options=&[("rect", "Radius"), ("pill", "Pill")] on_change=Callback::new(move |value| {
                            let shape = if value == "pill" { serde_json::json!({ "type": "pill" }) } else { serde_json::json!({ "type": "rectangle", "corners": { "top_leading": 12, "top_trailing": 12, "bottom_leading": 12, "bottom_trailing": 12 } }) };
                            on_change.run(edited(&c_corners, &["shape"], shape));
                        }) />
                        {(!pill).then(|| view! { <PfNumber value=corner label="Corner radius".to_string() min=0.0 on_change=Callback::new(move |value| {
                            let shape = if value == 0.0 { serde_json::Value::Null } else { serde_json::json!({ "type": "rectangle", "corners": { "top_leading": value, "top_trailing": value, "bottom_leading": value, "bottom_trailing": value } }) };
                            on_change.run(edited(&c_corners_number, &["shape"], shape));
                        }) /> })}
                    </span>
                </PfRow>
                <PfRow label="Border".to_string()>
                    <span class="pf-pair">
                        <PfNumber value=border_width label="Border width".to_string() min=0.0 step=0.5 on_change=Callback::new(move |value| {
                            let border = if value == 0.0 { serde_json::Value::Null } else { serde_json::json!({ "color": { "light": { "type": "hex", "value": "#e5e5e5ff" } }, "width": value }) };
                            on_change.run(edited(&c_border, &["border"], border));
                        }) />
                    </span>
                </PfRow>
                <PfRow label="Shadow".to_string()>
                    <span class="pf-pair">
                        <PfNumber value=shadow_radius label="Shadow radius".to_string() min=0.0 on_change=Callback::new(move |value: f64| {
                            let shadow = if value == 0.0 {
                                serde_json::Value::Null
                            } else {
                                let offset = (value / 3.0_f64).round();
                                serde_json::json!({ "color": { "light": { "type": "hex", "value": "#00000022" } }, "radius": value, "x": 0, "y": offset })
                            };
                            on_change.run(edited(&c_shadow, &["shadow"], shadow));
                        }) />
                    </span>
                </PfRow>
                <PfRow label="Badge".to_string()>
                    {(!badge).then(|| view! { <button type="button" class="btn btn-line pf-sm">"Add badge"</button> })}
                </PfRow>
            </PfSection>
        </div>
    }
}

#[component]
fn TextPanel(
    c: serde_json::Value,
    doc: Doc,
    locale: String,
    on_change: Callback<serde_json::Value>,
    on_string: Callback<(String, String)>,
) -> impl IntoView {
    let lid = string(&c, "text_lid").unwrap_or("").to_string();
    let value = doc.string_for(&locale, &lid);
    let font_size = number(&c, "font_size").unwrap_or(16.0);
    let font_weight = string(&c, "font_weight").unwrap_or("regular").to_string();
    let alignment = string(&c, "horizontal_alignment")
        .unwrap_or("center")
        .to_string();
    let width = at_path(&c, &["size", "width", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("fit")
        .to_string();
    let height = at_path(&c, &["size", "height", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("fit")
        .to_string();
    let width_value = at_path(&c, &["size", "width", "value"])
        .and_then(|value| value.as_f64())
        .unwrap_or(100.0);
    let height_value = at_path(&c, &["size", "height", "value"])
        .and_then(|value| value.as_f64())
        .unwrap_or(100.0);
    let padding = [
        at_path(&c, &["padding", "top"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "trailing"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "bottom"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["padding", "leading"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
    ];
    let margin = [
        at_path(&c, &["margin", "top"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "trailing"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "bottom"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
        at_path(&c, &["margin", "leading"])
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0),
    ];
    let head = visibility_head(&c, on_change, "text");
    let c_size = c.clone();
    let c_padding = c.clone();
    let c_margin = c.clone();
    let c_weight = c.clone();
    let c_alignment = c.clone();
    let c_size_number = c.clone();
    let c_width_fixed = c.clone();
    let c_height_fixed = c.clone();
    let lid_for_text = lid.clone();
    let def_text = doc.string_for(&doc.default_locale, &lid);
    let width_for_select = width.clone();
    let height_for_select = height.clone();
    view! {
        <div class="pf" aria-label="Text properties">
            {head}
            <PfSection title="Text".to_string()>
                <PfRow label=if locale == doc.default_locale { "Text".to_string() } else { format!("Text ({locale})") } hint="Variables: {{ product.price_per_period }}, {{ product.offer_period_with_unit }} …".to_string()>
                    <textarea class="textarea pf-text" rows="3" prop:value=value on:input=move |event| on_string.run((lid_for_text.clone(), event_target_value(&event))) placeholder=def_text></textarea>
                </PfRow>
                <PfRow label="Intro offer".to_string() hint="Shown instead when the selected package has a free trial.".to_string()>
                    <button type="button" class="btn btn-line pf-sm">"Add intro offer text"</button>
                </PfRow>
            </PfSection>
            <PfSection title="Font".to_string()>
                <PfRow label="Size".to_string()>
                    <PfNumber value=font_size label="Font size".to_string() min=6.0 max=120.0 on_change=Callback::new(move |value| on_change.run(edited(&c_size_number, &["font_size"], serde_json::json!(value)))) />
                </PfRow>
                <PfRow label="Weight".to_string()>
                    <PfSelect value=font_weight label="Font weight".to_string() options=&[("light", "Light"), ("regular", "Regular"), ("medium", "Medium"), ("semibold", "Semibold"), ("bold", "Bold"), ("extra_bold", "Extra bold"), ("black", "Black")] on_change=Callback::new(move |value| {
                        let mut next = c_weight.clone();
                        next["font_weight"] = serde_json::Value::String(value);
                        next.as_object_mut().map(|object| object.remove("font_weight_int"));
                        on_change.run(next);
                    }) />
                </PfRow>
                <PfRow label="Alignment".to_string()>
                    <PfSeg value=alignment label="Text alignment".to_string() options=&[("leading", "Left"), ("center", "Center"), ("trailing", "Right")] on_change=Callback::new(move |value| on_change.run(edited(&c_alignment, &["horizontal_alignment"], serde_json::json!(value)))) />
                </PfRow>
            </PfSection>
            <PfSection title="Layout".to_string()>
                <PfRow label="Size".to_string()>
                    <div class="pf-pair">
                        <span class="pf-mini">"W"</span>
                        <span class="pf-size"><PfSelect value=width_for_select label="Width".to_string() options=&[("fit", "Fit"), ("fill", "Fill"), ("fixed", "Fixed")] on_change=Callback::new(move |value| on_change.run(edited(&c_size, &["size", "width"], serde_json::json!({ "type": value, "value": if value == "fixed" { 100 } else { 0 } })))) /></span>
                        {(width == "fixed").then(|| view! { <PfNumber value=width_value label="width in points".to_string() min=0.0 on_change=Callback::new(move |value| on_change.run(edited(&c_width_fixed, &["size", "width", "value"], serde_json::json!(value)))) /> })}
                        <span class="pf-mini">"H"</span>
                        <span class="pf-size"><PfSelect value=height_for_select label="Height".to_string() options=&[("fit", "Fit"), ("fill", "Fill"), ("fixed", "Fixed")] on_change=Callback::new(move |value| on_change.run(edited(&c, &["size", "height"], serde_json::json!({ "type": value, "value": if value == "fixed" { 100 } else { 0 } })))) /></span>
                        {(height == "fixed").then(|| view! { <PfNumber value=height_value label="height in points".to_string() min=0.0 on_change=Callback::new(move |value| on_change.run(edited(&c_height_fixed, &["size", "height", "value"], serde_json::json!(value)))) /> })}
                    </div>
                </PfRow>
                <PfRow label="Padding".to_string()>
                    <PfBox value=padding label="Padding".to_string() on_change=Callback::new(move |values: [f64; 4]| on_change.run(edited(&c_padding, &["padding"], serde_json::json!({ "top": values[0], "trailing": values[1], "bottom": values[2], "leading": values[3] })))) />
                </PfRow>
                <PfRow label="Margin".to_string()>
                    <PfBox value=margin label="Margin".to_string() on_change=Callback::new(move |values: [f64; 4]| on_change.run(edited(&c_margin, &["margin"], serde_json::json!({ "top": values[0], "trailing": values[1], "bottom": values[2], "leading": values[3] })))) />
                </PfRow>
            </PfSection>
        </div>
    }
}

#[component]
fn ImagePanel(c: serde_json::Value, on_change: Callback<serde_json::Value>) -> impl IntoView {
    let source = at_path(&c, &["source", "light", "original"])
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let fit = string(&c, "fit_mode").unwrap_or("fit").to_string();
    let mask = at_path(&c, &["mask_shape", "type"])
        .and_then(|value| value.as_str())
        .unwrap_or("none")
        .to_string();
    let head = visibility_head(&c, on_change, "image");
    let c_url = c.clone();
    let c_fit = c.clone();
    let c_mask = c.clone();
    view! {
        <div class="pf" aria-label="Image properties">
            {head}
            <PfSection title="Image".to_string()>
                <PfRow label="Light".to_string()>
                    <div class="pf-assets">
                        <div class="pf-thumbs" role="listbox" aria-label="Media assets">
                            <button type="button" class="pf-up" aria-label="Upload image"><Icon name="plus" /></button>
                        </div>
                        <input class="input mono" aria-label="Image URL" placeholder="https://…" prop:value=source on:change=move |event| {
                            let url = event_target_value(&event);
                            if url.starts_with("http://") || url.starts_with("https://") {
                                on_change.run(edited(&c_url, &["source", "light"], serde_json::json!({ "original": url, "width": 1200, "height": 800 })));
                            }
                        } />
                    </div>
                </PfRow>
                <PfRow label="Fit".to_string()>
                    <PfSeg value=fit label="Fit".to_string() options=&[("fit", "Fit"), ("fill", "Fill")] on_change=Callback::new(move |value| on_change.run(edited(&c_fit, &["fit_mode"], serde_json::json!(value)))) />
                </PfRow>
                <PfRow label="Mask".to_string()>
                    <PfSelect value=mask label="Mask".to_string() options=&[("none", "None"), ("rectangle", "Rounded"), ("circle", "Circle")] on_change=Callback::new(move |value: String| {
                        let mask = match value.as_str() {
                            "none" => serde_json::Value::Null,
                            "circle" => serde_json::json!({ "type": "circle" }),
                            _ => serde_json::json!({ "type": "rectangle", "corners": { "top_leading": 16, "top_trailing": 16, "bottom_leading": 16, "bottom_trailing": 16 } }),
                        };
                        on_change.run(edited(&c_mask, &["mask_shape"], mask));
                    }) />
                </PfRow>
            </PfSection>
        </div>
    }
}

#[component]
fn GenericPanel(c: serde_json::Value) -> impl IntoView {
    let kind = string(&c, "type").unwrap_or("component").to_string();
    let id = string(&c, "id").unwrap_or("").to_string();
    view! {
        <div class="pf" aria-label=format!("{} properties", type_label(&kind))>
            <div class="pf-head"><div><span class="label">{type_label(&kind)}</span>{" "}<code class="subtle">{id}</code></div></div>
            <p class="subtle pf-note">"This component has no editor yet. Change it in the JSON tab."</p>
        </div>
    }
}

#[component]
fn BackgroundPanel(doc: Doc, on_background: Callback<serde_json::Value>) -> impl IntoView {
    let background = object(&doc.config, "base")
        .and_then(|base| base.get("background"))
        .cloned();
    let light = background
        .as_ref()
        .and_then(|background| at_path(background, &["value", "light", "value"]))
        .and_then(|value| value.as_str())
        .unwrap_or("#ffffff");
    let light = if light.len() >= 7 {
        light[..7].to_string()
    } else {
        "#ffffff".to_string()
    };
    let dark = background
        .as_ref()
        .and_then(|background| at_path(background, &["value", "dark", "value"]))
        .and_then(|value| value.as_str())
        .map(|value| {
            if value.len() >= 7 {
                value[..7].to_string()
            } else {
                value.to_string()
            }
        });
    let set = {
        move |light_value: String, dark_value: Option<String>| {
            let background = serde_json::json!({
                "type": "color",
                "value": {
                    "light": { "type": "hex", "value": format!("{light_value}ff") },
                    "dark": dark_value.map(|dark| serde_json::json!({ "type": "hex", "value": format!("{dark}ff") })),
                }
            });
            on_background.run(background);
        }
    };
    let dark_for_light = dark.clone();
    let light_for_dark = light.clone();
    view! {
        <div class="pf">
            <div class="pf-head"><div><span class="label">"Paywall"</span></div></div>
            <details class="pf-sec" open>
                <summary>"Background"</summary>
                <div class="pf-body">
                    <div class="pf-row">
                        <label for="pw-bg">"Light"</label>
                        <div class="pf-ctl"><input id="pw-bg" type="color" value=light.clone() on:input=move |event| set(event_target_value(&event), dark_for_light.clone()) /></div>
                    </div>
                    <div class="pf-row">
                        <label for="pw-bg-d">"Dark"</label>
                        <div class="pf-ctl"><input id="pw-bg-d" type="color" value=dark.clone().unwrap_or_else(|| "#0a0a0a".to_string()) on:input=move |event| set(light_for_dark.clone(), Some(event_target_value(&event))) /></div>
                    </div>
                </div>
            </details>
            <p class="subtle pf-note">"Select a layer or click the preview to edit a component."</p>
        </div>
    }
}
