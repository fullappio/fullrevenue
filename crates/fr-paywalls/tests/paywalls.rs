//! Ported from `packages/core/test/paywall-validate.test.ts`, the validation, localization and icon
//! blocks of `packages/core/test/paywalls.test.ts`, plus the template builder and a round trip on a
//! real paywall document from `crates/fr-core/tests/fixtures/contract`.

use std::collections::BTreeSet;

use fr_paywalls::{
    COMPONENT_TYPES, MAX_STACK_DEPTH, PaywallIssue, PaywallTemplate, PaywallTemplateInput,
    PaywallTemplatePackage, ValidateOptions, build_paywall, fill_locales, icon_name,
    paywall_icon_svg, validate_paywall,
};
use serde_json::{Value, json};

const ICONS: &str = "https://api.example.com/assets/icons";

// ---------------------------------------------------------------------------------------------
// Fixtures and helpers
// ---------------------------------------------------------------------------------------------

fn package(id: &str, label: &str) -> PaywallTemplatePackage {
    PaywallTemplatePackage {
        id: id.to_owned(),
        label: label.to_owned(),
    }
}

fn template_input(template: PaywallTemplate) -> PaywallTemplateInput {
    PaywallTemplateInput {
        template,
        headline: "Unlock Focus".to_owned(),
        subheadline: None,
        features: Vec::new(),
        packages: vec![
            package("$rc_annual", "Yearly"),
            package("$rc_monthly", "Monthly"),
        ],
        selected_package: None,
        cta: None,
        restore_label: None,
        accent_color: Some("#2563eb".to_owned()),
        background_color: None,
        text_color: None,
        image_url: None,
    }
}

fn classic() -> Value {
    let mut input = template_input(PaywallTemplate::Classic);
    input.subheadline = Some("Everything, with no limits.".to_owned());
    input.features = vec![
        "Unlimited access to every feature".to_owned(),
        "No ads, ever".to_owned(),
    ];
    build_paywall(&input)
}

fn zero() -> Value {
    json!({ "bottom": 0, "leading": 0, "top": 0, "trailing": 0 })
}

fn size_fill_fit() -> Value {
    json!({
        "width": { "type": "fill", "value": null },
        "height": { "type": "fit", "value": null },
    })
}

fn text_json(id: &str, text_lid: &str) -> Value {
    json!({
        "id": id,
        "type": "text",
        "text_lid": text_lid,
        "color": { "light": { "type": "hex", "value": "#111111" } },
        "font_size": 16,
        "font_weight": "regular",
        "horizontal_alignment": "center",
        "size": size_fill_fit(),
        "padding": zero(),
        "margin": zero(),
    })
}

fn valid_icon(id: &str) -> Value {
    json!({
        "id": id,
        "type": "icon",
        "base_url": ICONS,
        "icon_name": "check",
        "formats": { "svg": "check.svg", "png": "check.png", "heic": "check.heic", "webp": "check.webp" },
        "size": { "width": { "type": "fixed", "value": 24 }, "height": { "type": "fixed", "value": 24 } },
        "color": { "light": { "type": "hex", "value": "#111111" } },
    })
}

fn stack_json(id: &str, components: Vec<Value>) -> Value {
    // Built as a map rather than through `json!`: nesting 5,000 stacks through the macro would
    // serialize the whole child subtree at every level.
    let mut stack = serde_json::Map::new();
    stack.insert("id".to_owned(), json!(id));
    stack.insert("type".to_owned(), json!("stack"));
    stack.insert("components".to_owned(), Value::Array(components));
    stack.insert(
        "dimension".to_owned(),
        json!({ "type": "vertical", "alignment": "center", "distribution": "start" }),
    );
    stack.insert("size".to_owned(), size_fill_fit());
    stack.insert("spacing".to_owned(), json!(0));
    stack.insert("padding".to_owned(), zero());
    stack.insert("margin".to_owned(), zero());
    stack.insert("background".to_owned(), Value::Null);
    Value::Object(stack)
}

fn empty_stack(id: &str) -> Value {
    stack_json(id, Vec::new())
}

fn base() -> Value {
    let mut doc = classic();
    push_component(&mut doc, valid_icon("ic1"));
    doc
}

fn push_component(doc: &mut Value, component: Value) {
    doc["components_config"]["base"]["stack"]["components"]
        .as_array_mut()
        .expect("the template's root stack has components")
        .push(component);
}

fn escape_pointer(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

fn component_ptrs(root: &Value, wanted: &str) -> Vec<String> {
    fn walk(value: &Value, path: &str, wanted: &str, out: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                if object.get("type").and_then(Value::as_str) == Some(wanted)
                    && object.contains_key("id")
                {
                    out.push(path.to_owned());
                }
                for (key, child) in object {
                    walk(
                        child,
                        &format!("{path}/{}", escape_pointer(key)),
                        wanted,
                        out,
                    );
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    walk(child, &format!("{path}/{index}"), wanted, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(root, "", wanted, &mut out);
    out
}

fn first_ptr(doc: &Value, wanted: &str) -> String {
    component_ptrs(doc, wanted)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no {wanted} component"))
}

fn first<'a>(doc: &'a Value, wanted: &str) -> &'a Value {
    let pointer = first_ptr(doc, wanted);
    doc.pointer(&pointer).expect("the found pointer resolves")
}

fn mutate(doc: &mut Value, wanted: &str, change: impl FnOnce(&mut Value)) {
    let pointer = first_ptr(doc, wanted);
    change(
        doc.pointer_mut(&pointer)
            .expect("the found pointer resolves"),
    );
}

fn remove(object: &mut Value, key: &str) {
    object.as_object_mut().expect("an object").remove(key);
}

fn errors(doc: &Value) -> Vec<PaywallIssue> {
    validate_paywall(doc, &ValidateOptions::default()).errors
}

fn error_paths(doc: &Value) -> Vec<String> {
    errors(doc).into_iter().map(|issue| issue.path).collect()
}

type Mutation = Box<dyn Fn(&mut Value)>;

fn error_lines(doc: &Value) -> Vec<String> {
    errors(doc)
        .into_iter()
        .map(|issue| format!("{}: {}", issue.path, issue.message))
        .collect()
}

fn used_text_keys(config: &Value) -> BTreeSet<String> {
    fn walk(value: &Value, out: &mut BTreeSet<String>) {
        match value {
            Value::Object(object) => {
                for (key, child) in object {
                    if matches!(key.as_str(), "text_lid" | "url_lid" | "override_source_lid")
                        && let Some(text) = child.as_str()
                    {
                        out.insert(text.to_owned());
                    }
                    walk(child, out);
                }
            }
            Value::Array(items) => {
                for child in items {
                    walk(child, out);
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    walk(config, &mut out);
    out
}

fn first_text_lid(doc: &Value) -> String {
    used_text_keys(&doc["components_config"])
        .into_iter()
        .next()
        .expect("the template has text")
}

/// The SDK contract fixture, read at compile time so no test does I/O.
const PAYWALL_COMPONENTS_FIXTURE: &str =
    include_str!("../../fr-core/tests/fixtures/contract/android/offering_paywall_components.json");

// ---------------------------------------------------------------------------------------------
// Publish validation refuses what the iOS SDK cannot decode (paywall-validate.test.ts)
// ---------------------------------------------------------------------------------------------

#[test]
fn checks_every_locales_values_not_only_the_default_locale() {
    let mut doc = base();
    doc["components_localizations"]["fr_FR"] = json!({ "a": 1 });
    assert!(error_paths(&doc).contains(&"components_localizations.fr_FR.a".to_owned()));

    doc["components_localizations"]["fr_FR"] = json!("Bonjour");
    assert!(error_paths(&doc).contains(&"components_localizations.fr_FR".to_owned()));

    doc["components_localizations"]["fr_FR"] = json!({ "a": { "foo": 1 } });
    assert!(
        error_paths(&doc)
            .iter()
            .any(|path| path.starts_with("components_localizations.fr_FR.a"))
    );

    let image = json!({
        "width": 10,
        "height": 10,
        "original": "https://e.com/a.png",
        "heic": "https://e.com/a.heic",
        "heic_low_res": "https://e.com/a.heic",
    });
    doc["components_localizations"]["fr_FR"] = json!({ "a": { "light": image } });
    assert!(errors(&doc).is_empty());
}

#[test]
fn checks_exit_offers_and_the_default_locales_type() {
    let mut doc = base();
    doc["exit_offers"] = json!({ "dismiss": { "offering": "x" } });
    assert!(error_paths(&doc).contains(&"exit_offers.dismiss.offering_id".to_owned()));

    doc["exit_offers"] = json!("x");
    assert!(error_paths(&doc).contains(&"exit_offers".to_owned()));

    doc["exit_offers"] = json!({ "dismiss": { "offering_id": "ofrng1" } });
    assert!(errors(&doc).is_empty());

    doc["default_locale"] = json!(5);
    assert!(error_paths(&doc).contains(&"default_locale".to_owned()));
}

#[test]
fn checks_optional_fields_the_sdk_decodes_strictly() {
    let cases: Vec<(&str, Mutation, &str)> = vec![
        (
            "button transition",
            Box::new(|doc| mutate(doc, "button", |c| c["transition"] = json!("fade"))),
            ".transition",
        ),
        (
            "button state updates",
            Box::new(|doc| mutate(doc, "button", |c| c["state_updates"] = json!({}))),
            ".state_updates",
        ),
        (
            "button destination",
            Box::new(|doc| {
                mutate(doc, "button", |c| {
                    c["action"] = json!({ "type": "navigate_to", "destination": 3 })
                })
            }),
            ".action.destination",
        ),
        (
            "package promo code",
            Box::new(|doc| {
                mutate(doc, "package", |c| {
                    c["apple_promo_offer_product_code"] = json!(1)
                })
            }),
            ".apple_promo_offer_product_code",
        ),
        (
            "package haptics",
            Box::new(|doc| {
                mutate(doc, "package", |c| {
                    c["haptic_feedback_enabled"] = json!("yes")
                })
            }),
            ".haptic_feedback_enabled",
        ),
        (
            "purchase method open_method",
            Box::new(|doc| {
                mutate(doc, "purchase_button", |c| {
                    c["method"] = json!({ "type": "web_checkout", "open_method": 1 })
                })
            }),
            ".method.open_method",
        ),
        (
            "purchase method auto_dismiss",
            Box::new(|doc| {
                mutate(doc, "purchase_button", |c| {
                    c["method"] = json!({ "type": "web_checkout", "auto_dismiss": "no" })
                })
            }),
            ".method.auto_dismiss",
        ),
        (
            "image mask",
            Box::new(|doc| {
                push_component(
                    doc,
                    json!({
                        "type": "image",
                        "id": "im1",
                        "source": { "light": {
                            "width": 1, "height": 1,
                            "original": "https://e.com/a.png",
                            "heic": "https://e.com/a.png",
                            "heic_low_res": "https://e.com/a.png",
                        } },
                        "size": size_fill_fit(),
                        "fit_mode": "fit",
                        "mask_shape": "circle",
                    }),
                )
            }),
            ".mask_shape",
        ),
        (
            "web view protocol",
            Box::new(|doc| {
                push_component(
                    doc,
                    json!({
                        "type": "web_view",
                        "id": "wv1",
                        "protocol_version": 2,
                        "url": "https://e.com",
                        "size": size_fill_fit(),
                    }),
                )
            }),
            ".protocol_version",
        ),
    ];
    for (name, change, suffix) in cases {
        let mut doc = base();
        change(&mut doc);
        assert!(
            error_paths(&doc).iter().any(|path| path.ends_with(suffix)),
            "{name}"
        );
    }
}

#[test]
fn accepts_a_web_view_with_another_protocol_version_when_it_has_a_fallback() {
    let mut doc = base();
    let mut fallback = first(&doc, "text").clone();
    fallback["id"] = json!("fb1");
    push_component(
        &mut doc,
        json!({
            "type": "web_view",
            "id": "wv1",
            "protocol_version": 2,
            "url": "https://e.com",
            "size": size_fill_fit(),
            "fallback": fallback,
        }),
    );
    assert!(errors(&doc).is_empty());
}

#[test]
fn icon_names_resolve_only_to_built_in_icons_never_to_prototype_members() {
    for name in ["constructor", "__proto__", "toString", "hasOwnProperty"] {
        let resolved = icon_name(&json!(name));
        assert_ne!(resolved, name.to_lowercase(), "{name}");
        assert!(paywall_icon_svg(&name.to_lowercase(), "#ffffff", 96).is_none());
    }
    assert_eq!(icon_name(&json!("Check.png")), "check");
}

#[test]
fn javascript_prototype_names_count_as_present_like_the_typescript_in_operator() {
    let mut doc = base();
    mutate(&mut doc, "text", |component| {
        component["text_lid"] = json!("constructor")
    });
    assert!(
        !error_paths(&doc)
            .iter()
            .any(|path| path.contains("constructor"))
    );

    let localizations = json!({
        "en_US": {},
        "de_DE": { "toString": "", "a": "" },
    });
    let filled = fill_locales(localizations.as_object().expect("an object"), "en_US");
    assert_eq!(filled["de_DE"], json!({ "a": "" }));
}

#[test]
fn translations_fall_back_to_the_default_locale_when_missing_or_cleared() {
    let localizations = json!({
        "en_US": { "a": "Hello", "b": "Bye", "c": "" },
        "de_DE": { "a": "", "b": "Tschüss", "c": "" },
    });
    let filled = fill_locales(localizations.as_object().expect("an object"), "en_US");
    assert_eq!(
        filled["de_DE"],
        json!({ "a": "Hello", "b": "Tschüss", "c": "" })
    );

    let mut doc = base();
    let key = first_text_lid(&doc);
    doc["components_localizations"]["de_DE"] = json!({ key: "" });
    let validation = validate_paywall(&doc, &ValidateOptions::default());
    assert!(
        validation
            .warnings
            .iter()
            .any(|warning| warning.path == "components_localizations.de_DE")
    );
}

#[test]
fn refuses_stacks_or_fallbacks_nested_past_the_limit_without_overflowing_the_stack() {
    // 5,000 levels are built and dropped on a worker with a deep stack: serde_json's own `Drop`
    // is recursive like the JavaScript garbage collector is not. Validation itself stops at 40.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let mut doc = base();
            let mut child = empty_stack("s0");
            for i in 1..5000 {
                child = stack_json(&format!("s{i}"), vec![child]);
            }
            push_component(&mut doc, child);
            assert!(
                validate_paywall(&doc, &ValidateOptions::default())
                    .errors
                    .iter()
                    .any(|error| error.message.contains("nested more than 40 deep")),
                "the deep stack is refused"
            );

            let mut doc = base();
            let mut fallback = json!({ "type": "text", "text_lid": "x" });
            for _ in 0..5000 {
                let mut wrapper = serde_json::Map::new();
                wrapper.insert("type".to_owned(), json!("future_thing"));
                wrapper.insert("fallback".to_owned(), fallback);
                fallback = Value::Object(wrapper);
            }
            push_component(&mut doc, fallback);
            assert!(
                validate_paywall(&doc, &ValidateOptions::default())
                    .errors
                    .iter()
                    .any(|error| error.message.contains("nested more than 40 deep")),
                "the deep fallback chain is refused"
            );
            assert_eq!(MAX_STACK_DEPTH, 40);
        })
        .expect("the worker starts")
        .join()
        .expect("the deep-tree checks pass");
}

// ---------------------------------------------------------------------------------------------
// Validation mirrors the SDK decoder (paywalls.test.ts)
// ---------------------------------------------------------------------------------------------

#[test]
fn accepts_the_template() {
    assert!(errors(&classic()).is_empty());
    assert!(errors(&base()).is_empty());
}

#[test]
fn needs_base_stack_and_background() {
    assert!(
        error_paths(&json!({}))
            .iter()
            .any(|path| path.contains("components_config.base"))
    );
    let mut doc = classic();
    remove(&mut doc["components_config"]["base"], "background");
    let lines = error_lines(&doc);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("background is required"), "{lines:?}");
}

#[test]
fn rejects_the_fields_the_decoder_rejects() {
    let cases: Vec<(&str, Mutation, &str)> = vec![
        (
            "text font_weight",
            Box::new(|doc| mutate(doc, "text", |c| remove(c, "font_weight"))),
            "font_weight is required",
        ),
        (
            "text text_lid missing in locale",
            Box::new(|doc| mutate(doc, "text", |c| c["text_lid"] = json!("nope"))),
            "no string \"nope\"",
        ),
        (
            "text font_size",
            Box::new(|doc| mutate(doc, "text", |c| c["font_size"] = json!(true))),
            "font_size must be",
        ),
        (
            "text color",
            Box::new(|doc| {
                mutate(doc, "text", |c| {
                    c["color"] = json!({ "light": { "type": "rgb", "value": 1 } })
                })
            }),
            "Colour type",
        ),
        (
            "stack dimension",
            Box::new(|doc| mutate(doc, "stack", |c| remove(c, "dimension"))),
            "dimension is required",
        ),
        (
            "stack margin",
            Box::new(|doc| mutate(doc, "stack", |c| remove(c, "margin"))),
            "margin is required",
        ),
        (
            "stack gradient percent",
            Box::new(|doc| {
                mutate(doc, "stack", |c| {
                    c["background"] = json!({
                        "type": "color",
                        "value": { "light": {
                            "type": "linear",
                            "degrees": 90,
                            "points": [{ "color": "#fff", "percent": 50.5 }],
                        } },
                    })
                })
            }),
            "whole number",
        ),
        (
            "icon formats",
            Box::new(|doc| mutate(doc, "icon", |c| remove(c, "formats"))),
            "formats is required",
        ),
        (
            "icon base_url",
            Box::new(|doc| mutate(doc, "icon", |c| c["base_url"] = json!("not a url"))),
            "base_url must be a URL",
        ),
        (
            "package package_id",
            Box::new(|doc| mutate(doc, "package", |c| remove(c, "package_id"))),
            "package_id is required",
        ),
        (
            "package is_selected_by_default",
            Box::new(|doc| {
                mutate(doc, "package", |c| {
                    c["is_selected_by_default"] = json!("yes")
                })
            }),
            "true or false",
        ),
        (
            "purchase_button action",
            Box::new(|doc| mutate(doc, "purchase_button", |c| c["action"] = json!("buy_now"))),
            "action must be",
        ),
        (
            "button url",
            Box::new(|doc| {
                mutate(doc, "button", |c| {
                    c["action"] = json!({ "type": "navigate_to", "destination": "terms" })
                })
            }),
            "url is required",
        ),
    ];
    for (name, change, expected) in cases {
        let mut doc = base();
        change(&mut doc);
        let lines = error_lines(&doc).join("\n");
        assert!(lines.contains(expected), "{name}: {lines}");
    }
}

#[test]
fn checks_timeline_tabs_carousel_countdown_video_web_view_and_unknown_types() {
    let mut doc = base();
    let key = first_text_lid(&doc);
    push_component(
        &mut doc,
        json!({
            "id": "tl1",
            "type": "timeline",
            "size": size_fill_fit(),
            "padding": zero(),
            "margin": zero(),
            "items": [
                {
                    "title": text_json("tlt1", &key),
                    "description": text_json("tld1", &key),
                    "icon": valid_icon("tli1"),
                },
                { "title": text_json("tlt2", &key), "icon": valid_icon("tli2") },
            ],
        }),
    );
    mutate(&mut doc, "timeline", |c| {
        c["items"][0]
            .as_object_mut()
            .expect("an item")
            .remove("icon");
    });
    assert!(error_lines(&doc).join("\n").contains("icon is required"));

    let mut doc = base();
    let key = first_text_lid(&doc);
    push_component(
        &mut doc,
        json!({
            "id": "tabs1",
            "type": "tabs",
            "size": size_fill_fit(),
            "padding": zero(),
            "margin": zero(),
            "control": {
                "type": "buttons",
                "stack": stack_json("tcs", vec![
                    json!({
                        "id": "tcb1",
                        "type": "tab_control_button",
                        "tab_id": "plus",
                        "stack": empty_stack("tcbs1"),
                    }),
                    json!({
                        "id": "tcb2",
                        "type": "tab_control_button",
                        "tab_id": "pro",
                        "stack": empty_stack("tcbs2"),
                    }),
                ]),
            },
            "tabs": [
                { "id": "plus", "name": "Plus", "stack": stack_json("ts1", vec![text_json("tt1", &key)]) },
                { "id": "pro", "name": "Pro", "stack": stack_json("ts2", vec![text_json("tt2", &key)]) },
            ],
            "default_tab_id": "pro",
        }),
    );
    mutate(&mut doc, "tabs", |c| {
        c["control"]["type"] = json!("segmented")
    });
    mutate(&mut doc, "tab_control_button", |c| {
        c["tab_id"] = json!("ghost")
    });
    let lines = error_lines(&doc).join("\n");
    let control = lines
        .find("control.type must be buttons or toggle")
        .expect("control error");
    let ghost = lines.find("ghost").expect("ghost error");
    assert!(control < ghost, "{lines}");

    let mut doc = base();
    push_component(
        &mut doc,
        json!({
            "id": "car1",
            "type": "carousel",
            "pages": [empty_stack("cp1"), empty_stack("cp2")],
            "page_alignment": "center",
            "page_spacing": 0,
            "page_peek": 0,
            "initial_page_index": 0,
            "loop": false,
        }),
    );
    mutate(&mut doc, "carousel", |c| c["page_peek"] = json!(1.5));
    assert!(
        error_lines(&doc)
            .join("\n")
            .contains("page_peek must be a whole number")
    );

    let mut doc = base();
    push_component(
        &mut doc,
        json!({
            "id": "cd1",
            "type": "countdown",
            "style": { "type": "date", "date": "2026-12-31T23:59:59Z" },
            "count_from": "days",
            "countdown_stack": empty_stack("cds1"),
        }),
    );
    mutate(&mut doc, "countdown", |c| {
        c["count_from"] = json!("weeks");
        c["style"]["date"] = json!("soon");
    });
    let lines = error_lines(&doc).join("\n");
    let iso = lines.find("ISO 8601").expect("date error");
    let count_from = lines.find("count_from").expect("count_from error");
    assert!(iso < count_from, "{lines}");

    let mut doc = classic();
    push_component(
        &mut doc,
        json!({
            "id": "v1",
            "type": "video",
            "source": { "light": { "width": 10, "height": 10, "url": "https://example.com/v.mp4" } },
            "size": size_fill_fit(),
            "fit_mode": "fill",
            "show_controls": false,
            "auto_play": true,
            "loop": true,
        }),
    );
    push_component(
        &mut doc,
        json!({
            "id": "w1",
            "type": "web_view",
            "protocol_version": 1,
            "url": "http://example.com",
            "size": size_fill_fit(),
        }),
    );
    push_component(&mut doc, json!({ "id": "z", "type": "confetti" }));
    push_component(
        &mut doc,
        json!({
            "id": "z2",
            "type": "confetti",
            "fallback": { "id": "z3", "type": "tab_control" },
        }),
    );
    let lines = error_lines(&doc).join("\n");
    assert!(lines.contains("mute_audio is required"), "{lines}");
    assert!(lines.contains("resolved https URL"), "{lines}");
    assert!(
        lines.contains("Unknown component type \"confetti\""),
        "{lines}"
    );
    assert_eq!(lines.matches("confetti").count(), 1, "{lines}");
}

#[test]
fn warns_for_an_offering_without_the_package_two_selected_packages_and_untranslated_strings() {
    let mut doc = base();
    let key = first_text_lid(&doc);
    doc["components_localizations"]["es_ES"] = json!({ key: "Hola" });
    mutate(&mut doc, "package", |c| {
        c["package_id"] = json!("$rc_weekly")
    });
    let validation = validate_paywall(
        &doc,
        &ValidateOptions {
            packages: Some(vec!["$rc_annual".to_owned(), "$rc_monthly".to_owned()]),
        },
    );
    assert!(validation.valid);
    let messages = validation
        .warnings
        .iter()
        .map(|warning| warning.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let missing_package = messages
        .find("no package $rc_weekly")
        .expect("package warning");
    let untranslated = messages
        .find("not translated")
        .expect("translation warning");
    assert!(missing_package < untranslated, "{messages}");
}

#[test]
fn warns_when_two_packages_are_selected_in_the_same_group() {
    let mut doc = base();
    let packages = component_ptrs(&doc, "package");
    for pointer in packages {
        doc.pointer_mut(&pointer)
            .expect("package pointer")
            .as_object_mut()
            .expect("package object")
            .insert("is_selected_by_default".to_owned(), json!(true));
    }
    let validation = validate_paywall(&doc, &ValidateOptions::default());
    assert!(validation.valid);
    assert!(validation.warnings.iter().any(|warning| {
        warning
            .message
            .contains("More than one package is selected")
    }));
}

#[test]
fn the_validation_result_serializes_with_the_contract_shape() {
    let mut doc = base();
    let text_id = first(&doc, "text")["id"].clone();
    mutate(&mut doc, "text", |c| remove(c, "font_weight"));
    let validation = validate_paywall(&doc, &ValidateOptions::default());
    let json = serde_json::to_value(&validation).expect("validation serializes");
    assert_eq!(json["valid"], false);
    assert_eq!(json["errors"][0]["component_id"], text_id);
    assert!(json["errors"][0]["path"].is_string());
    assert!(json["errors"][0]["message"].is_string());

    let empty = validate_paywall(&json!({}), &ValidateOptions::default());
    let empty_json = serde_json::to_value(&empty).expect("validation serializes");
    let base_error = empty_json["errors"]
        .as_array()
        .expect("errors is a list")
        .iter()
        .find(|error| error["path"] == "components_config.base")
        .expect("the base error");
    assert!(base_error.get("component_id").is_none());
    assert_eq!(empty_json["warnings"], json!([]));
}

#[test]
fn component_types_and_options_deserialize_from_wire_json() {
    assert_eq!(COMPONENT_TYPES.len(), 17);
    let opts: ValidateOptions = serde_json::from_value(json!({})).expect("empty options");
    assert_eq!(opts, ValidateOptions::default());
    let opts: ValidateOptions =
        serde_json::from_value(json!({ "packages": ["$rc_annual"] })).expect("packages option");
    assert_eq!(opts.packages, Some(vec!["$rc_annual".to_owned()]));
}

// ---------------------------------------------------------------------------------------------
// Template builder (paywall-templates.ts)
// ---------------------------------------------------------------------------------------------

#[test]
fn every_template_is_valid_for_every_input() {
    let mut hero = template_input(PaywallTemplate::Hero);
    hero.subheadline = Some("A calmer way to focus.".to_owned());
    hero.features = vec!["One".to_owned(), "Two".to_owned(), "Three".to_owned()];
    hero.accent_color = Some("#ff5500".to_owned());
    hero.background_color = Some("#fafafa".to_owned());
    hero.image_url = Some("https://example.com/hero.png".to_owned());
    hero.packages = vec![
        package("$rc_annual", "Yearly"),
        package("$rc_monthly", "Monthly"),
        package("$rc_weekly", "Weekly"),
    ];

    let mut minimal = template_input(PaywallTemplate::Minimal);
    minimal.subheadline = Some("Ignored by the minimal layout.".to_owned());
    minimal.features = vec!["Also ignored".to_owned()];
    minimal.packages = vec![package("lifetime", "Forever")];
    minimal.cta = Some("Start".to_owned());
    minimal.restore_label = Some("Restore".to_owned());

    let mut selected = template_input(PaywallTemplate::Classic);
    selected.selected_package = Some("$rc_monthly".to_owned());
    selected.features = vec!["  ".to_owned()];

    for input in [
        template_input(PaywallTemplate::Classic),
        hero,
        minimal,
        selected,
    ] {
        let doc = build_paywall(&input);
        let package_ids: Vec<&str> = input
            .packages
            .iter()
            .map(|package| package.id.as_str())
            .collect();
        let validation = validate_paywall(
            &doc,
            &ValidateOptions {
                packages: Some(package_ids.iter().map(|id| (*id).to_owned()).collect()),
            },
        );
        assert!(validation.errors.is_empty(), "{:?}", validation.errors);
        assert!(validation.warnings.is_empty(), "{:?}", validation.warnings);

        assert_eq!(component_ptrs(&doc, "purchase_button").len(), 1);
        for pointer in component_ptrs(&doc, "package") {
            let component = doc.pointer(&pointer).expect("package pointer");
            assert!(
                package_ids.contains(
                    &component["package_id"]
                        .as_str()
                        .expect("package_id is a string")
                )
            );
        }
        assert_eq!(doc["default_locale"], "en_US");
        let strings = doc["components_localizations"]["en_US"]
            .as_object()
            .expect("the default locale table");
        for key in used_text_keys(&doc["components_config"]) {
            assert!(strings.contains_key(&key), "{key}");
        }
        let purchase = first(&doc, "purchase_button");
        assert_eq!(purchase["method"]["type"], "in_app_checkout");

        if input.template == PaywallTemplate::Hero && input.image_url.is_some() {
            assert_eq!(component_ptrs(&doc, "image").len(), 1);
        }
        let selected_id = input
            .selected_package
            .clone()
            .or_else(|| input.packages.first().map(|package| package.id.clone()));
        for pointer in component_ptrs(&doc, "package") {
            let component = doc.pointer(&pointer).expect("package pointer");
            let expected = selected_id.as_deref() == component["package_id"].as_str();
            assert_eq!(component["is_selected_by_default"], expected);
        }
    }
}

#[test]
fn the_minimal_template_leaves_the_features_out_and_the_hero_keeps_its_image() {
    let mut minimal = template_input(PaywallTemplate::Minimal);
    minimal.features = vec!["A feature".to_owned()];
    let doc = build_paywall(&minimal);
    assert!(component_ptrs(&doc, "image").is_empty());
    let mut texts = 0;
    for pointer in component_ptrs(&doc, "text") {
        if doc.pointer(&pointer).expect("text pointer")["text_lid"]
            .as_str()
            .is_some_and(|key| {
                doc["components_localizations"]["en_US"][key]
                    .as_str()
                    .is_some_and(|text| text.contains("A feature"))
            })
        {
            texts += 1;
        }
    }
    assert_eq!(texts, 0);

    let mut hero = template_input(PaywallTemplate::Hero);
    hero.image_url = Some("https://example.com/hero.png".to_owned());
    let doc = build_paywall(&hero);
    assert_eq!(component_ptrs(&doc, "image").len(), 1);
}

#[test]
fn empty_optional_strings_are_left_out_like_the_typescript_truthiness() {
    let mut input = template_input(PaywallTemplate::Hero);
    input.subheadline = Some(String::new());
    input.image_url = Some(String::new());
    let doc = build_paywall(&input);
    assert!(component_ptrs(&doc, "image").is_empty());
    let texts = component_ptrs(&doc, "text").len();
    assert!(errors(&doc).is_empty());
    // headline, two package labels and two prices, the call to action and the restore link.
    assert_eq!(texts, 7);
}

#[test]
fn the_builder_is_deterministic_and_its_ids_are_unique() {
    let first_doc = classic();
    let second_doc = classic();
    assert_eq!(first_doc, second_doc);
    let mut ids = BTreeSet::new();
    for pointer in component_ptrs(&first_doc, "stack") {
        let id = first_doc.pointer(&pointer).expect("stack")["id"]
            .as_str()
            .expect("an id")
            .to_owned();
        assert!(ids.insert(id));
    }
}

#[test]
fn the_template_input_round_trips_through_serde() {
    let input: PaywallTemplateInput = serde_json::from_value(json!({
        "template": "hero",
        "headline": "Unlock Focus",
        "subheadline": "No limits",
        "features": ["One", "Two"],
        "packages": [{ "id": "$rc_annual", "label": "Yearly" }],
        "selectedPackage": "$rc_annual",
        "accentColor": "#ff5500",
        "imageUrl": "https://example.com/hero.png",
    }))
    .expect("the input deserializes");
    assert_eq!(input.template, PaywallTemplate::Hero);
    assert_eq!(input.packages[0].id, "$rc_annual");
    assert_eq!(input.subheadline.as_deref(), Some("No limits"));
    assert_eq!(input.accent_color.as_deref(), Some("#ff5500"));
    assert_eq!(
        input.image_url.as_deref(),
        Some("https://example.com/hero.png")
    );
    let serialized = serde_json::to_value(&input).expect("the input serializes");
    assert_eq!(serialized["accentColor"], "#ff5500");
    assert_eq!(serialized["selectedPackage"], "$rc_annual");
    assert_eq!(serialized["imageUrl"], "https://example.com/hero.png");
    let again: PaywallTemplateInput =
        serde_json::from_value(serialized).expect("the input round-trips");
    assert_eq!(input, again);
    let doc = build_paywall(&input);
    let round_trip: Value =
        serde_json::from_str(&serde_json::to_string(&doc).expect("the doc serializes"))
            .expect("the doc round-trips");
    assert_eq!(doc, round_trip);
}

// ---------------------------------------------------------------------------------------------
// A real paywall document from the SDK contract fixtures
// ---------------------------------------------------------------------------------------------

#[test]
fn the_paywall_components_fixture_round_trips_through_serde_and_validates_identically() {
    let doc: Value = serde_json::from_str(PAYWALL_COMPONENTS_FIXTURE).expect("the fixture is JSON");
    let serialized = serde_json::to_string(&doc).expect("the fixture serializes");
    let back: Value = serde_json::from_str(&serialized).expect("the fixture round-trips");
    assert_eq!(doc, back);

    let first = validate_paywall(&doc, &ValidateOptions::default());
    let second = validate_paywall(&back, &ValidateOptions::default());
    assert_eq!(first, second);
    assert!(!first.valid);
    for path in [
        "components_config.base.stack.dimension",
        "components_config.base.stack.size",
        "components_config.base.stack.padding",
        "components_config.base.stack.margin",
    ] {
        assert!(
            first.errors.iter().any(|error| error.path == path),
            "{path} in {:?}",
            first.errors
        );
    }
    // The real document's only locale is the default one: filling leaves it untouched.
    let localizations = doc["components_localizations"]
        .as_object()
        .expect("the fixture has locales");
    let filled = fill_locales(localizations, "en_US");
    assert_eq!(filled["en_US"], doc["components_localizations"]["en_US"]);
}
