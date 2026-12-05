//! The AI paywall designer with a scripted JSON model: no network, no provider
//! (`packages/core/test/paywall-designer.test.ts`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use fr_paywalls::designer::prompt::brief_messages;
use fr_paywalls::designer::*;
use fr_paywalls::validate::{ValidateOptions, validate_paywall};
use futures::executor::block_on;
use serde_json::{Value, json};

const ICONS: &str = "https://api.example.com/assets/icons";

fn offering() -> OfferingFacts {
    let product = |id: &str, name: &str, duration: &str, amount: f64| ProductFacts {
        store_identifier: id.to_owned(),
        name: Some(name.to_owned()),
        r#type: "subscription".to_owned(),
        duration: Some(duration.to_owned()),
        price: Some(PriceFacts {
            amount,
            currency: "USD".to_owned(),
        }),
    };
    OfferingFacts {
        offering: Some(OfferingRef {
            id: "ofrng1".to_owned(),
            lookup_key: "default".to_owned(),
            display_name: "Default".to_owned(),
        }),
        packages: vec![
            PackageFacts {
                id: "$rc_annual".to_owned(),
                label: "Yearly".to_owned(),
                product: Some(product("drift.yearly", "Drift Yearly", "P1Y", 59.99)),
            },
            PackageFacts {
                id: "$rc_monthly".to_owned(),
                label: "Monthly".to_owned(),
                product: Some(product("drift.monthly", "Drift Monthly", "P1M", 9.99)),
            },
        ],
    }
}

fn input() -> DesignerInput {
    DesignerInput {
        prompt: "A calm sleep app called Drift. Yearly plan first, three benefits.".to_owned(),
        app_name: Some("Drift".to_owned()),
        brand_colors: vec!["#4f46e5".to_owned()],
        locale: None,
        locales: Vec::new(),
        offering: offering(),
        variation: 0,
        refine: None,
    }
}

fn brief(over: Value) -> Value {
    let mut b = json!({
        "app_name": "Drift", "locale": "en_US", "extra_locales": [], "tone": "calm",
        "plans": {"order": ["$rc_annual", "$rc_monthly"], "selected": "$rc_annual", "trial_packages": [], "trial_days": 0, "missing": []},
        "discount": {"percent": 0, "package_id": "", "limited_time": false}, "benefits": {"count": 3, "named": []},
        "look": {"appearance": "light", "gradient": false, "colors": [], "description": ""}, "sections": [], "facts": [],
    });
    if let (Some(b), Some(over)) = (b.as_object_mut(), over.as_object()) {
        for (k, v) in over {
            b.insert(k.clone(), v.clone());
        }
    }
    b
}

fn design(subtitle: &str) -> Value {
    json!({
        "name": "Drift", "locale": "en_US",
        "theme": {"appearance": "light", "background": {"style": "solid", "colors": ["#ffffff"], "angle": 180}, "accent": "#4f46e5", "on_accent": "#ffffff", "text": "#111111", "secondary_text": "#52525b", "card": "#f4f4f5", "card_border": "#e4e4e7", "corners": "soft", "dark_mode": "adapt"},
        "close_button": "leading", "order": ["hero", "benefits", "plans"],
        "hero": {"art": "icon_glow", "icon": "moon", "decoration": "none", "eyebrow": "", "title": "Sleep better with Drift", "subtitle": "Calm nights, every night.", "align": "center"},
        "benefits": {"style": "list", "title": "", "items": [{"icon": "moon", "title": "Sleep stories", "description": ""}, {"icon": "wind", "title": "Guided breathing", "description": ""}, {"icon": "download", "title": "Offline downloads", "description": ""}]},
        "trial_timeline": null, "social_proof": null, "countdown": null, "comparison": null, "pages": null, "note": null,
        "plans": {"layout": "list", "title": "", "selected": "$rc_annual", "items": [
            {"package_id": "$rc_annual", "title": "Yearly", "subtitle": subtitle, "trial_subtitle": "", "badge": "BEST VALUE", "trial": false},
            {"package_id": "$rc_monthly", "title": "Monthly", "subtitle": "{{ product.price_per_period }}", "trial_subtitle": "", "badge": "", "trial": false},
        ]},
        "footer": {"cta": "Continue", "cta_trial": "", "reassurance": "No commitment, cancel anytime.", "disclosure": "{{ product.price_per_period }}, renews automatically. Cancel anytime.", "disclosure_trial": "", "restore": "Restore purchases"},
        "notes": [],
    })
}

/// A model that answers each call from `answers[name]` in turn and records what it was asked.
struct Scripted {
    answers: Mutex<BTreeMap<String, VecDeque<Result<Value, String>>>>,
    calls: Mutex<Vec<JsonRequest>>,
}

impl Scripted {
    fn new(answers: Vec<(&str, Vec<Result<Value, String>>)>) -> Self {
        Self {
            answers: Mutex::new(
                answers
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v.into_iter().collect()))
                    .collect(),
            ),
            calls: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<JsonRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl JsonModel for Scripted {
    fn json(&self, request: JsonRequest) -> JsonFuture<'_> {
        let next = self
            .answers
            .lock()
            .unwrap()
            .get_mut(&request.name)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Ok(Value::Null));
        self.calls.lock().unwrap().push(request);
        Box::pin(async move {
            next.map(|value| JsonAnswer {
                value,
                usage: Some(Usage {
                    input: 10,
                    output: 5,
                }),
            })
        })
    }
}

fn opts() -> RunOptions<'static> {
    RunOptions {
        icon_base_url: ICONS,
        now_ms: 1_790_000_000_000,
        max_fix_rounds: 2,
    }
}

fn packages_of(doc: &Value, out: &mut Vec<(String, bool)>) {
    match doc {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("package") {
                out.push((
                    map["package_id"].as_str().unwrap().to_owned(),
                    map["is_selected_by_default"].as_bool().unwrap(),
                ));
            }
            for v in map.values() {
                packages_of(v, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| packages_of(v, out)),
        _ => {}
    }
}

#[test]
fn reads_the_brief_with_the_description_the_form_and_the_real_prices() {
    let mut i = input();
    i.locale = Some("es_ES".to_owned());
    let m = brief_messages(&i);
    let user = &m.user;
    let at = |s: &str| user.find(s).unwrap_or_else(|| panic!("{s} in {user}"));
    assert!(at("Drift. Yearly plan first") < at("#4f46e5"));
    assert!(at("#4f46e5") < at("es_ES"));
    assert!(user.contains("$rc_annual \"Yearly\": product drift.yearly"));
    assert!(user.contains("price $59.99"));
}

#[test]
fn designs_a_valid_paywall_in_two_calls_when_the_first_draft_passes() {
    let model = Scripted::new(vec![
        ("paywall_brief", vec![Ok(brief(json!({})))]),
        (
            "paywall_design",
            vec![Ok(design("{{ product.price_per_period }}"))],
        ),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    let calls = model.calls();
    assert_eq!(
        calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["paywall_brief", "paywall_design"]
    );
    assert_eq!((r.rounds, r.calls), (0, 2));
    assert_eq!(
        r.usage,
        Usage {
            input: 20,
            output: 10
        }
    );
    assert!(
        r.first_draft_errors.is_empty(),
        "{:?}",
        r.first_draft_errors
    );
    let v = validate_paywall(
        &r.doc,
        &ValidateOptions {
            packages: Some(vec!["$rc_annual".into(), "$rc_monthly".into()]),
        },
    );
    assert!(v.valid, "{:?}", v.errors);
    let mut pkgs = Vec::new();
    packages_of(&r.doc["components_config"], &mut pkgs);
    assert_eq!(
        pkgs,
        [
            ("$rc_annual".to_owned(), true),
            ("$rc_monthly".to_owned(), false)
        ]
    );
    let strings = r.doc["components_localizations"]["en_US"]
        .as_object()
        .unwrap();
    assert!(strings.values().any(|v| v == "Sleep better with Drift"));
    let steps: Vec<String> = r
        .steps
        .iter()
        .filter(|s| s.status != "running")
        .map(|s| format!("{}:{}", s.id, s.status))
        .collect();
    assert_eq!(
        steps,
        [
            "brief:done",
            "packages:done",
            "draft:done",
            "check:done",
            "fix:skipped",
            "translate:skipped"
        ]
    );
    // The design schema only offers the offering's packages.
    assert!(
        calls[1]
            .schema
            .to_string()
            .contains(r#""enum":["$rc_annual","$rc_monthly"]"#)
    );
}

#[test]
fn sends_the_checkers_problems_back_and_keeps_the_better_draft() {
    let model = Scripted::new(vec![
        ("paywall_brief", vec![Ok(brief(json!({})))]),
        (
            "paywall_design",
            vec![
                Ok(design("$59.99 a year")),
                Ok(design("{{ product.price_per_period }}")),
            ],
        ),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    assert!(
        r.first_draft_errors
            .iter()
            .any(|e| e.code == "price_literal")
    );
    assert_eq!(r.rounds, 1);
    let user = &model.calls()[2].user;
    let found = user.find("The checker found these problems").unwrap();
    assert!(user[found..].contains("typed price"));
    assert!(
        r.fixes
            .contains(&"Replaced typed prices with price variables.".to_owned())
    );
    assert!(
        r.warnings.iter().all(|w| w.severity != "error"),
        "{:?}",
        r.warnings
    );
}

#[test]
fn translates_into_the_extra_languages_the_brief_asks_for() {
    let model = Scripted::new(vec![
        (
            "paywall_brief",
            vec![Ok(brief(json!({"extra_locales": ["de_DE"]})))],
        ),
        (
            "paywall_design",
            vec![Ok(design("{{ product.price_per_period }}"))],
        ),
        (
            "paywall_translations",
            vec![Ok(json!({"locales": [{"locale": "de_DE", "strings": []}]}))],
        ),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    let keys: Vec<&String> = r.doc["components_localizations"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["de_DE", "en_US"]);
}

#[test]
fn credits_fixes_only_from_an_accepted_repair_round() {
    let mut worse = design("{{ product.price_per_period }}");
    worse["footer"]["disclosure"] = json!("$9.99 a month, renews automatically.");
    worse["footer"]["reassurance"] = json!("Only $59.99 a year.");
    let model = Scripted::new(vec![
        ("paywall_brief", vec![Ok(brief(json!({})))]),
        (
            "paywall_design",
            vec![Ok(design("$59.99 a year")), Ok(worse.clone()), Ok(worse)],
        ),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    assert_eq!(r.rounds, 2);
    assert!(r.warnings.iter().any(|w| w.code == "price_literal"));
    assert!(
        !r.fixes
            .contains(&"Replaced typed prices with price variables.".to_owned())
    );
}

#[test]
fn adds_a_plan_the_brief_asks_for_when_the_model_leaves_it_out() {
    let mut only_monthly = design("{{ product.price_per_period }}");
    let items = only_monthly["plans"]["items"].as_array().unwrap().clone();
    only_monthly["plans"]["items"] = json!(
        items
            .into_iter()
            .filter(|p| p["package_id"] == "$rc_monthly")
            .collect::<Vec<_>>()
    );
    only_monthly["plans"]["selected"] = json!("$rc_monthly");
    let model = Scripted::new(vec![
        ("paywall_brief", vec![Ok(brief(json!({})))]),
        ("paywall_design", vec![Ok(only_monthly)]),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    let ids: Vec<&str> = r
        .design
        .plans
        .items
        .iter()
        .map(|p| p.package_id.as_str())
        .collect();
    assert_eq!(ids, ["$rc_annual", "$rc_monthly"]);
    assert_eq!(r.design.plans.selected, "$rc_annual");
    assert!(
        r.fixes
            .contains(&"Added the plans the brief asks for.".to_owned())
    );
}

#[test]
fn knows_lifetime_plans_from_their_products_not_from_life_in_the_id() {
    let product = |id: &str, kind: &str, duration: Option<&str>| ProductFacts {
        store_identifier: id.to_owned(),
        name: None,
        r#type: kind.to_owned(),
        duration: duration.map(str::to_owned),
        price: None,
    };
    let packages = vec![
        PackageFacts {
            id: "lifestyle_monthly".into(),
            label: "Monthly".into(),
            product: Some(product("m", "subscription", Some("P1M"))),
        },
        PackageFacts {
            id: "lifestyle_annual".into(),
            label: "Yearly".into(),
            product: Some(product("y", "subscription", Some("P1Y"))),
        },
        PackageFacts {
            id: "forever".into(),
            label: "Forever".into(),
            product: Some(product("f", "non_consumable", None)),
        },
    ];
    let mut i = input();
    i.offering = OfferingFacts {
        offering: offering().offering,
        packages: packages.clone(),
    };
    let ids: Vec<String> = packages.iter().map(|p| p.id.clone()).collect();
    let b = coerce_brief(
        &json!({"plans": {"trial_packages": ["lifestyle_annual", "forever"]}}),
        &i,
        &ids,
    );
    assert_eq!(b.plans.order, ["lifestyle_annual", "lifestyle_monthly"]);
    assert_eq!(b.plans.selected, "lifestyle_annual");
    assert_eq!(b.plans.trial_packages, ["lifestyle_annual"]);
    // Only lifetime packages: the order falls back to them instead of being empty.
    i.offering = OfferingFacts {
        offering: offering().offering,
        packages: vec![
            packages[2].clone(),
            PackageFacts {
                id: "$rc_lifetime".into(),
                label: "Lifetime".into(),
                product: None,
            },
        ],
    };
    let only = coerce_brief(
        &json!({}),
        &i,
        &["forever".to_owned(), "$rc_lifetime".to_owned()],
    );
    assert_eq!(only.plans.order.len(), 2);
}

#[test]
fn an_offering_without_packages_designs_with_standard_packages() {
    let model = Scripted::new(vec![
        ("paywall_brief", vec![Ok(json!({}))]),
        ("paywall_design", vec![Ok(json!({}))]),
    ]);
    let mut i = input();
    i.offering.packages.clear();
    let r = block_on(run_designer(&i, &model, &opts())).unwrap();
    assert!(
        r.notes[0].contains("\"Default\" has no packages yet"),
        "{:?}",
        r.notes
    );
    assert!(model.calls()[1].schema.to_string().contains("$rc_lifetime"));
}

#[test]
fn keeps_the_finished_paywall_when_translating_fails() {
    let model = Scripted::new(vec![
        (
            "paywall_brief",
            vec![Ok(brief(json!({"extra_locales": ["de_DE"]})))],
        ),
        (
            "paywall_design",
            vec![Ok(design("{{ product.price_per_period }}"))],
        ),
        ("paywall_translations", vec![Err("timeout".to_owned())]),
    ]);
    let r = block_on(run_designer(&input(), &model, &opts())).unwrap();
    let keys: Vec<&String> = r.doc["components_localizations"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["en_US"]);
    let last = r.steps.last().unwrap();
    assert_eq!((last.id, last.status), ("translate", "error"));
    assert!(r.notes.join(" ").contains("Translating into de_DE failed"));
}

#[test]
fn merges_translations_of_the_same_script_only_and_copies_variable_only_strings() {
    let mut doc = json!({"components_config": {"base": {}}, "default_locale": "en_US", "components_localizations": {"en_US": {"a": "Go Pro", "b": "{{ product.price_per_period }}"}}});
    let done = merge_translations(
        &mut doc,
        &json!({"locales": [{"locale": "zh_Hans", "strings": [{"key": "a", "text": "升级"}]}]}),
        &["zh_Hant".to_owned()],
    );
    assert_eq!(done.len(), 1);
    assert_eq!(
        (done[0].locale.as_str(), done[0].translated, done[0].total),
        ("zh_Hant", 0, 1)
    );
    assert_eq!(
        doc["components_localizations"]["zh_Hant"],
        json!({"b": "{{ product.price_per_period }}"})
    );
}

#[test]
fn fails_with_the_step_that_broke_when_the_model_errors() {
    let model = Scripted::new(vec![(
        "paywall_brief",
        vec![Err("gateway down".to_owned())],
    )]);
    let e = block_on(run_designer(&input(), &model, &opts())).unwrap_err();
    assert_eq!(
        (e.step, e.message.as_str(), e.retryable),
        ("brief", "gateway down", true)
    );
}

#[test]
fn keeps_the_brief_to_the_offerings_packages_and_sane_numbers() {
    let b = coerce_brief(
        &json!({"plans": {"order": ["$rc_lifetime", "$rc_monthly"], "selected": "$rc_weekly", "trial_days": 9999}, "discount": {"percent": 300}}),
        &input(),
        &["$rc_annual".to_owned(), "$rc_monthly".to_owned()],
    );
    assert_eq!(b.plans.order, ["$rc_monthly"]);
    assert_eq!(b.plans.selected, "$rc_monthly");
    assert_eq!(b.plans.trial_days, 365);
    assert_eq!(b.discount.percent, 95);
    assert_eq!(b.app_name, "Drift");
}

#[test]
fn writes_a_strict_schema() {
    fn walk(s: &Value) {
        match s {
            Value::Object(o) => {
                if o.get("type") == Some(&json!("object")) {
                    assert_eq!(o["additionalProperties"], json!(false));
                    let keys: Vec<Value> = o["properties"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .map(|k| json!(k))
                        .collect();
                    assert_eq!(o["required"], Value::Array(keys));
                }
                o.values().for_each(walk);
            }
            Value::Array(items) => items.iter().for_each(walk),
            _ => {}
        }
    }
    walk(&design_schema(&schema::SchemaOptions {
        packages: &["$rc_annual".to_owned()],
    }));
}
