//! Tool tests: schemas, argument validation, request mapping and error mapping.
//! Every test uses [`FakeApi`]; none opens a socket.

use std::sync::Arc;

use rmcp::model::JsonObject;
use serde_json::{Value, json};

use super::{TOOL_NAMES, ToolError, ToolRegistry, WRITE_TOOL_NAMES, encode_path_segment};
use crate::api::ApiError;
use crate::test_support::{Call, CallMethod, FakeApi};

fn registry() -> ToolRegistry {
    ToolRegistry::all()
}

fn args(value: Value) -> JsonObject {
    value.as_object().expect("object arguments").clone()
}

fn expected(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn is_write(name: &str) -> bool {
    WRITE_TOOL_NAMES.contains(&name)
}

fn has_query(call: &Call, key: &str, value: &str) -> bool {
    call.query
        .iter()
        .any(|(k, v)| k == key && v.as_str() == value)
}

fn assert_invalid<T>(result: Result<T, ToolError>, needle: &str) {
    match result {
        Err(ToolError::Invalid(message)) => assert!(
            message.contains(needle),
            "expected {message:?} to contain {needle:?}"
        ),
        Err(other) => panic!("expected an argument error, got {other:?}"),
        Ok(_) => panic!("expected an argument error, got a result"),
    }
}

// ---------------------------------------------------------------------------
// Registry and schemas
// ---------------------------------------------------------------------------

#[test]
fn the_registry_has_every_tool_in_order_with_its_annotations() {
    let registry = registry();
    assert_eq!(registry.specs().len(), TOOL_NAMES.len());
    let names = registry
        .specs()
        .iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    assert_eq!(names, TOOL_NAMES);
    let unique: std::collections::BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), TOOL_NAMES.len(), "tool names must be unique");

    for spec in registry.specs() {
        let write = is_write(spec.name);
        assert_eq!(
            spec.annotations.read_only_hint,
            Some(!write),
            "{} readOnlyHint",
            spec.name
        );
        assert_eq!(
            spec.annotations.destructive_hint,
            Some(false),
            "{} destructiveHint",
            spec.name
        );
        assert_eq!(
            spec.annotations.idempotent_hint,
            Some(!write),
            "{} idempotentHint",
            spec.name
        );
        assert_eq!(
            spec.annotations.open_world_hint,
            Some(false),
            "{} openWorldHint",
            spec.name
        );
        assert_eq!(spec.annotations.title.as_deref(), Some(spec.title));
        assert!(!spec.description.is_empty());
        assert!(spec.description.len() > 40, "{} description", spec.name);
        assert!(spec.title.starts_with(|c: char| c.is_ascii_uppercase()));
        assert!(spec.name.len() <= 64);
    }
}

#[test]
fn every_schema_is_a_closed_json_object_without_secret_shaped_properties() {
    for spec in registry().specs() {
        let schema = spec.input_schema.as_object().expect("schema object");
        assert_eq!(schema.get("type"), Some(&json!("object")), "{}", spec.name);
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&json!(false)),
            "{}",
            spec.name
        );
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("properties object");
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for name in required {
                let name = name.as_str().expect("required names are strings");
                assert!(
                    properties.contains_key(name),
                    "{} requires unknown property {name}",
                    spec.name
                );
            }
        }
        for name in properties.keys() {
            let lowered = name.to_ascii_lowercase();
            assert!(
                !lowered.contains("secret")
                    && !lowered.contains("password")
                    && !lowered.contains("api_key"),
                "{} must not take a credential ({name})",
                spec.name
            );
        }
    }
}

#[test]
fn the_write_tools_require_their_ids_and_are_the_three_v2_actions() {
    assert_eq!(
        WRITE_TOOL_NAMES,
        [
            "start-experiment",
            "pause-experiment",
            "retry-webhook-delivery"
        ]
    );
    let registry = registry();
    for name in WRITE_TOOL_NAMES {
        let spec = registry.get(name).expect(name);
        assert_eq!(spec.annotations.read_only_hint, Some(false));
        let schema = spec.input_schema.as_object().expect("schema");
        assert!(
            schema.get("required").is_some(),
            "{name} must require its id"
        );
    }
}

#[test]
fn the_registry_matches_the_committed_snapshot() {
    let actual = registry().json();
    let expected: Value = serde_json::from_str(include_str!("../../tests/snapshots/tools.json"))
        .expect("tests/snapshots/tools.json is valid JSON");
    assert_eq!(
        actual, expected,
        "tool definitions changed; regenerate with \
         `cargo run -p fr-mcp --bin fullrevenue-mcp -- --selftest --json > \
         crates/fr-mcp/tests/snapshots/tools.json`"
    );
}

// ---------------------------------------------------------------------------
// Metrics and setup health
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_metrics_overview_maps_project_and_environment() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "overview" })));
    let value = registry()
        .call(
            "get-metrics",
            Some(&args(
                json!({ "project_id": "proj_1", "environment": "sandbox" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("overview");
    assert_eq!(value, json!({ "object": "overview" }));

    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, CallMethod::Get);
    assert_eq!(calls[0].path, "/v2/projects/proj_1/metrics/overview");
    assert_eq!(calls[0].query, expected(&[("environment", "sandbox")]));
}

#[tokio::test]
async fn get_metrics_history_maps_metric_days_and_environment() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "list" })));
    registry()
        .call(
            "get-metrics",
            Some(&args(json!({
                "project_id": "proj_1",
                "metric": "mrr",
                "days": 7,
                "environment": "production",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("history");

    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].path, "/v2/projects/proj_1/metrics/history");
    assert_eq!(
        calls[0].query,
        expected(&[
            ("metric", "mrr"),
            ("days", "7"),
            ("environment", "production"),
        ])
    );
}

#[tokio::test]
async fn get_metrics_history_without_days_omits_it() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "list" })));
    registry()
        .call(
            "get-metrics",
            Some(&args(
                json!({ "project_id": "proj_1", "metric": "revenue" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("history");
    assert_eq!(fake.calls()[0].query, expected(&[("metric", "revenue")]));
}

#[tokio::test]
async fn get_metrics_validates_metric_days_environment_and_unknown_fields() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let registry = registry();

    let unknown_metric = registry
        .call(
            "get-metrics",
            Some(&args(json!({ "project_id": "p", "metric": "arr" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown_metric, "metric must be one of");

    for days in [0, 367] {
        let out_of_range = registry
            .call(
                "get-metrics",
                Some(&args(
                    json!({ "project_id": "p", "metric": "mrr", "days": days }),
                )),
                fake.as_ref(),
            )
            .await;
        assert_invalid(out_of_range, "days must be between 1 and 366");
    }

    let bad_environment = registry
        .call(
            "get-metrics",
            Some(&args(
                json!({ "project_id": "p", "environment": "staging" }),
            )),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad_environment, "environment must be");

    let unknown_field = registry
        .call(
            "get-metrics",
            Some(&args(json!({ "project_id": "p", "metrics": "mrr" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown_field, "unknown field");

    let wrong_type = registry
        .call(
            "get-metrics",
            Some(&args(
                json!({ "project_id": "p", "metric": "mrr", "days": "seven" }),
            )),
            fake.as_ref(),
        )
        .await;
    assert_invalid(wrong_type, "invalid arguments");

    assert!(fake.calls().is_empty(), "validation must not call the API");
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_projects_pages_the_account_projects() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-projects",
            Some(&args(json!({ "starting_after": "proj_9" }))),
            fake.as_ref(),
        )
        .await
        .expect("projects");
    assert_eq!(fake.calls()[0].path, "/v2/projects");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[("limit", "100"), ("starting_after", "proj_9")])
    );
}

#[tokio::test]
async fn project_id_is_optional_when_the_key_sees_one_project() {
    let fake = Arc::new(FakeApi::new(|path, _| match path {
        "/v2/projects" => Ok(json!({ "items": [{ "id": "proj_only", "name": "Only" }] })),
        "/v2/projects/proj_only/setup_health" => Ok(json!({ "object": "setup_health" })),
        other => panic!("unexpected path {other}"),
    }));
    registry()
        .call("get-setup-health", None, fake.as_ref())
        .await
        .expect("health");

    let calls = fake.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].path, "/v2/projects");
    assert_eq!(calls[0].query, expected(&[("limit", "100")]));
    assert_eq!(calls[1].path, "/v2/projects/proj_only/setup_health");
}

#[tokio::test]
async fn project_resolution_reports_zero_and_several_projects() {
    let none = FakeApi::new(|_, _| Ok(json!({ "items": [] })));
    let error = registry()
        .call("get-setup-health", None, &none)
        .await
        .expect_err("no project");
    let error = error.api().expect("an API error");
    assert_eq!(error.status, 404);
    assert_eq!(error.error_type, "resource_missing");
    assert!(error.message.contains("This key has no project"));

    let many = FakeApi::new(|_, _| {
        Ok(json!({
            "items": [
                { "id": "proj_a", "name": "Alpha" },
                { "id": "proj_b", "name": "Beta" },
            ]
        }))
    });
    let error = registry()
        .call("get-setup-health", None, &many)
        .await
        .expect_err("several projects");
    let error = error.api().expect("an API error");
    assert_eq!(error.status, 400);
    assert_eq!(error.error_type, "parameter_error");
    assert!(error.message.contains("project_id is required"));
    assert!(error.message.contains("proj_a \"Alpha\""));
    assert_eq!(error.param.as_deref(), Some("project_id"));
}

#[tokio::test]
async fn an_explicit_project_id_never_lists_projects() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "setup_health" })));
    registry()
        .call(
            "get-setup-health",
            Some(&args(json!({ "project_id": "proj_1" }))),
            fake.as_ref(),
        )
        .await
        .expect("health");
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test]
async fn a_blank_project_id_is_an_argument_error() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let result = registry()
        .call(
            "get-setup-health",
            Some(&args(json!({ "project_id": " " }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(result, "project_id must not be empty");
}

// ---------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_simple_list_maps_its_path_and_default_limit() {
    let cases = [
        ("list-apps", "/v2/projects/p/apps", "100"),
        ("list-products", "/v2/projects/p/products", "100"),
        ("list-entitlements", "/v2/projects/p/entitlements", "100"),
        ("list-offerings", "/v2/projects/p/offerings", "100"),
        ("list-customers", "/v2/projects/p/customers", "20"),
        ("list-transactions", "/v2/projects/p/transactions", "20"),
        ("list-saved-charts", "/v2/projects/p/saved_charts", "100"),
        (
            "list-webhook-integrations",
            "/v2/projects/p/integrations/webhooks",
            "100",
        ),
        ("list-experiments", "/v2/projects/p/experiments", "100"),
    ];
    for (tool, path, limit) in cases {
        let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
        registry()
            .call(
                tool,
                Some(&args(json!({ "project_id": "p" }))),
                fake.as_ref(),
            )
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error}"));
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "{tool}");
        assert_eq!(calls[0].path, path, "{tool}");
        assert!(has_query(&calls[0], "limit", limit), "{tool}");
        assert_eq!(calls[0].method, CallMethod::Get, "{tool}");
    }
}

#[tokio::test]
async fn list_customers_defaults_to_twenty_and_sends_the_search() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-customers",
            Some(&args(json!({ "project_id": "proj_1" }))),
            fake.as_ref(),
        )
        .await
        .expect("list");
    assert_eq!(fake.calls()[0].query, expected(&[("limit", "20")]));

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-customers",
            Some(&args(json!({
                "project_id": "proj_1",
                "search": "alice@example.com",
                "limit": 5,
                "starting_after": "cus_9",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("search");
    assert_eq!(fake.calls()[0].path, "/v2/projects/proj_1/customers");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("search", "alice@example.com"),
            ("limit", "5"),
            ("starting_after", "cus_9"),
        ])
    );
}

#[tokio::test]
async fn catalog_lists_send_their_fixed_expands() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-products",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("products");
    assert!(has_query(&fake.calls()[0], "expand", "items.app"));

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-offerings",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("offerings");
    assert!(has_query(
        &fake.calls()[0],
        "expand",
        "items.package.product"
    ));

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-entitlements",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("entitlements");
    assert!(!fake.calls()[0].query.iter().any(|(key, _)| key == "expand"));
}

#[tokio::test]
async fn list_limits_are_validated() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    for tool in [
        "list-customers",
        "list-transactions",
        "list-apps",
        "list-experiments",
    ] {
        for limit in [0, 101] {
            let result = registry()
                .call(
                    tool,
                    Some(&args(json!({ "project_id": "p", "limit": limit }))),
                    fake.as_ref(),
                )
                .await;
            assert_invalid(result, "limit must be between 1 and 100");
        }
    }
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn catalog_details_map_their_paths_and_expands() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "product" })));
    registry()
        .call(
            "get-product",
            Some(&args(json!({
                "project_id": "p",
                "product_id": "prod_1",
                "expand": ["app", "indicative_price"],
            }))),
            fake.as_ref(),
        )
        .await
        .expect("product");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/products/prod_1");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[("expand", "app,indicative_price")])
    );

    let fake = Arc::new(FakeApi::returning(json!({ "object": "entitlement" })));
    registry()
        .call(
            "get-entitlement",
            Some(&args(json!({
                "project_id": "p",
                "entitlement_id": "pro",
                "expand": ["product"],
            }))),
            fake.as_ref(),
        )
        .await
        .expect("entitlement");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/entitlements/pro");
    assert!(has_query(&fake.calls()[0], "expand", "product"));

    let fake = Arc::new(FakeApi::returning(json!({ "object": "offering" })));
    registry()
        .call(
            "get-offering",
            Some(&args(
                json!({ "project_id": "p", "offering_id": "default" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("offering");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/offerings/default");
    assert!(has_query(
        &fake.calls()[0],
        "expand",
        "package,package.product"
    ));

    let fake = Arc::new(FakeApi::returning(json!({ "object": "app" })));
    registry()
        .call(
            "get-app",
            Some(&args(json!({ "project_id": "p", "app_id": "app_1" }))),
            fake.as_ref(),
        )
        .await
        .expect("app");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/apps/app_1");
    assert!(fake.calls()[0].query.is_empty());
}

#[tokio::test]
async fn catalog_expands_are_validated() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let result = registry()
        .call(
            "get-product",
            Some(&args(json!({
                "project_id": "p",
                "product_id": "prod_1",
                "expand": ["secret"],
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(result, "expand must only contain");
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn get_customer_merges_attributes_subscriptions_and_purchases() {
    let fake = Arc::new(FakeApi::new(|path, _| match path {
        "/v2/projects/proj_1/customers/alice" => {
            Ok(json!({ "object": "customer", "id": "alice", "entitlements": {} }))
        }
        "/v2/projects/proj_1/customers/alice/subscriptions" => {
            Ok(json!({ "items": [{ "id": "sub_1", "gives_access": true }] }))
        }
        "/v2/projects/proj_1/customers/alice/purchases" => {
            Ok(json!({ "items": [{ "id": "pur_1" }] }))
        }
        other => panic!("unexpected path {other}"),
    }));
    let value = registry()
        .call(
            "get-customer",
            Some(&args(
                json!({ "project_id": "proj_1", "customer_id": "alice" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("customer");

    assert_eq!(value["id"], json!("alice"));
    assert_eq!(value["subscriptions"][0]["gives_access"], json!(true));
    assert_eq!(value["purchases"][0]["id"], json!("pur_1"));

    let calls = fake.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].query, expected(&[("expand", "attributes")]));
    assert_eq!(calls[1].query, expected(&[("limit", "100")]));
    assert_eq!(calls[2].query, expected(&[("limit", "100")]));
}

#[tokio::test]
async fn get_customer_nests_a_403_for_the_optional_lists() {
    let fake = FakeApi::new(|path, _| {
        if path.ends_with("/subscriptions") {
            Err(ApiError::new(
                403,
                "authorization_error",
                "This API key is missing the permission(s): customer_information:subscriptions:read.",
            ))
        } else if path.ends_with("/purchases") {
            Ok(json!({ "items": [{ "id": "pur_1" }] }))
        } else {
            Ok(json!({ "object": "customer", "id": "alice" }))
        }
    });
    let value = registry()
        .call(
            "get-customer",
            Some(&args(json!({ "project_id": "p", "customer_id": "alice" }))),
            &fake,
        )
        .await
        .expect("customer");
    assert_eq!(
        value["subscriptions"]["error"],
        json!(
            "This API key is missing the permission(s): customer_information:subscriptions:read."
        )
    );
    assert_eq!(value["purchases"][0]["id"], json!("pur_1"));
}

#[tokio::test]
async fn get_customer_propagates_a_500_from_the_optional_lists() {
    let fake = FakeApi::new(|path, _| {
        if path.ends_with("/subscriptions") {
            Err(ApiError::new(500, "server_error", "Boom."))
        } else if path.ends_with("/purchases") {
            Ok(json!({ "items": [] }))
        } else {
            Ok(json!({ "object": "customer" }))
        }
    });
    let error = registry()
        .call(
            "get-customer",
            Some(&args(json!({ "project_id": "p", "customer_id": "alice" }))),
            &fake,
        )
        .await
        .expect_err("500");
    let error = error.api().expect("an API error");
    assert_eq!(error.status, 500);
    assert_eq!(error.error_type, "server_error");
}

#[tokio::test]
async fn get_customer_requires_a_non_blank_id_and_encodes_it() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "customer" })));
    let missing = registry()
        .call(
            "get-customer",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(missing, "customer_id");

    let blank = registry()
        .call(
            "get-customer",
            Some(&args(json!({ "project_id": "p", "customer_id": "  " }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(blank, "customer_id must not be empty");

    let fake = FakeApi::new(|path, _| {
        if path.ends_with("/subscriptions") || path.ends_with("/purchases") {
            Ok(json!({ "items": [] }))
        } else {
            Ok(json!({ "object": "customer" }))
        }
    });
    registry()
        .call(
            "get-customer",
            Some(&args(
                json!({ "project_id": "proj/1?x", "customer_id": "a/b?c" }),
            )),
            &fake,
        )
        .await
        .expect("customer");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/proj%2F1%3Fx/customers/a%2Fb%3Fc"
    );
}

// ---------------------------------------------------------------------------
// Transactions and customer lists
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_transactions_maps_environment_customer_and_cursor() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-transactions",
            Some(&args(json!({
                "project_id": "p",
                "environment": "sandbox",
                "customer": "alice",
                "limit": 8,
                "starting_after": "tx_9",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("transactions");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/transactions");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("environment", "sandbox"),
            ("customer", "alice"),
            ("limit", "8"),
            ("starting_after", "tx_9"),
        ])
    );
}

#[tokio::test]
async fn customer_events_map_types_paywall_and_pagination() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-customer-events",
            Some(&args(json!({
                "project_id": "p",
                "customer_id": "alice",
                "environment": "production",
                "type": ["INITIAL_PURCHASE", "RENEWAL"],
                "include_paywall_events": true,
                "limit": 5,
            }))),
            fake.as_ref(),
        )
        .await
        .expect("events");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/customers/alice/events"
    );
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("environment", "production"),
            ("type", "INITIAL_PURCHASE,RENEWAL"),
            ("include_paywall_events", "true"),
            ("limit", "5"),
        ])
    );
}

#[tokio::test]
async fn customer_subscriptions_and_purchases_have_their_own_paths() {
    for (tool, kind) in [
        ("list-customer-subscriptions", "subscriptions"),
        ("list-customer-purchases", "purchases"),
    ] {
        let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
        registry()
            .call(
                tool,
                Some(&args(json!({
                    "project_id": "p",
                    "customer_id": "alice",
                    "environment": "sandbox",
                }))),
                fake.as_ref(),
            )
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error}"));
        let call = &fake.calls()[0];
        assert_eq!(call.path, format!("/v2/projects/p/customers/alice/{kind}"));
        assert_eq!(
            call.query,
            expected(&[("environment", "sandbox"), ("limit", "20")])
        );
    }
}

// ---------------------------------------------------------------------------
// Charts
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_charts_is_the_shared_catalog() {
    let fake = FakeApi::returning(json!({}));
    let value = registry()
        .call("list-charts", None, &fake)
        .await
        .expect("charts");
    let items = value["items"].as_array().expect("items");
    assert_eq!(items.len(), fr_charts::catalog::charts().len());
    assert!(items.iter().any(|chart| chart["name"] == json!("mrr")));
    assert!(items.iter().all(|chart| chart["display_name"].is_string()));
    assert!(fake.calls().is_empty(), "list-charts is local");
}

#[tokio::test]
async fn list_charts_filters_by_group() {
    let fake = FakeApi::returning(json!({}));
    let value = registry()
        .call(
            "list-charts",
            Some(&args(json!({ "group": "revenue" }))),
            &fake,
        )
        .await
        .expect("charts");
    let items = value["items"].as_array().expect("items");
    assert!(!items.is_empty());
    assert!(items.iter().all(|chart| chart["group"] == json!("revenue")));

    let bad = registry()
        .call(
            "list-charts",
            Some(&args(json!({ "group": "nope" }))),
            &fake,
        )
        .await;
    assert_invalid(bad, "group must be one of");
}

#[tokio::test]
async fn get_chart_maps_every_filter_segment_and_selector() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "chart_data" })));
    registry()
        .call(
            "get-chart",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "revenue",
                "resolution": "week",
                "start_date": "2026-01-01",
                "end_date": "2026-02-01",
                "currency": "EUR",
                "environment": "sandbox",
                "filters": [{ "name": "country", "values": ["US", "FR"] }],
                "selectors": { "revenue_type": "proceeds" },
                "segment": "store",
                "limit_num_segments": 5,
                "aggregate": ["average", "total"],
                "realtime": false,
                "include_annotations": true,
                "expand_periods": true,
                "week_start": "monday",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("chart");

    let call = &fake.calls()[0];
    assert_eq!(call.path, "/v2/projects/p/charts/revenue");
    assert_eq!(
        call.query,
        expected(&[
            ("resolution", "week"),
            ("start_date", "2026-01-01"),
            ("end_date", "2026-02-01"),
            ("expand_periods", "true"),
            ("filters", r#"[{"name":"country","values":["US","FR"]}]"#),
            ("selectors", r#"{"revenue_type":"proceeds"}"#),
            ("segment", "store"),
            ("limit_num_segments", "5"),
            ("aggregate", "average,total"),
            ("currency", "EUR"),
            ("week_start", "monday"),
            ("include_annotations", "true"),
            ("realtime", "false"),
            ("environment", "sandbox"),
        ])
    );
}

#[tokio::test]
async fn get_chart_validates_names_filters_selectors_segments_and_ranges() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let registry = registry();

    let unknown_chart = registry
        .call(
            "get-chart",
            Some(&args(json!({ "project_id": "p", "chart_name": "nope" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown_chart, "is not a chart");

    let unknown_filter = registry
        .call(
            "get-chart",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "mrr",
                "filters": [{ "name": "nope", "values": ["x"] }],
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown_filter, "is not a dimension of mrr");

    let unknown_selector = registry
        .call(
            "get-chart",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "revenue",
                "selectors": { "nope": "x" },
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown_selector, "is not on revenue");

    let bad_selector_value = registry
        .call(
            "get-chart",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "revenue",
                "selectors": { "revenue_type": "nope" },
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad_selector_value, "selectors.revenue_type must be one of");

    let bad_segment = registry
        .call(
            "get-chart",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "mrr",
                "segment": "nope",
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad_segment, "cannot be segmented");

    for (field, value, needle) in [
        ("resolution", json!("hour"), "resolution must be one of"),
        (
            "start_date",
            json!("2026/01/01"),
            "start_date must be a date",
        ),
        ("currency", json!("BTC"), "currency must be one of"),
        ("week_start", json!("8"), "week_start must be"),
        ("aggregate", json!(["median"]), "aggregate must be one of"),
        ("limit_num_segments", json!(0), "limit_num_segments must be"),
    ] {
        let mut body = json!({ "project_id": "p", "chart_name": "mrr" });
        body[field] = value;
        let result = registry
            .call("get-chart", Some(&args(body)), fake.as_ref())
            .await;
        assert_invalid(result, needle);
    }

    assert!(fake.calls().is_empty(), "validation must not call the API");
}

#[tokio::test]
async fn chart_options_and_saved_charts_map_their_routes() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "chart_options" })));
    registry()
        .call(
            "get-chart-options",
            Some(&args(json!({
                "project_id": "p",
                "chart_name": "mrr",
                "environment": "sandbox",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("options");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/charts/mrr/options");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[("environment", "sandbox")])
    );

    let fake = Arc::new(FakeApi::returning(json!({ "object": "saved_chart" })));
    registry()
        .call(
            "get-saved-chart",
            Some(&args(
                json!({ "project_id": "p", "saved_chart_id": "sc_1" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("saved chart");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/saved_charts/sc_1");
}

// ---------------------------------------------------------------------------
// Webhooks
// ---------------------------------------------------------------------------

#[tokio::test]
async fn webhook_reads_map_states_integrations_and_deliveries() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "list" })));
    registry()
        .call(
            "list-webhooks",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("states");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/webhooks");

    let fake = Arc::new(FakeApi::returning(
        json!({ "object": "webhook_integration" }),
    ));
    registry()
        .call(
            "get-webhook-integration",
            Some(&args(json!({ "project_id": "p", "webhook_id": "whk_1" }))),
            fake.as_ref(),
        )
        .await
        .expect("integration");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/integrations/webhooks/whk_1"
    );

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-webhook-deliveries",
            Some(&args(json!({
                "project_id": "p",
                "webhook_id": "whk_1",
                "status": "failed",
                "paywall_events": false,
                "limit": 5,
                "starting_after": "whd_9",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("deliveries");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/webhooks/whk_1/deliveries"
    );
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("status", "failed"),
            ("paywall_events", "false"),
            ("limit", "5"),
            ("starting_after", "whd_9"),
        ])
    );

    let fake = Arc::new(FakeApi::returning(json!({ "object": "webhook_delivery" })));
    registry()
        .call(
            "get-webhook-delivery",
            Some(&args(json!({
                "project_id": "p",
                "webhook_id": "whk_1",
                "delivery_id": "whd_1",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("delivery");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/webhooks/whk_1/deliveries/whd_1"
    );

    let bad = registry()
        .call(
            "list-webhook-deliveries",
            Some(&args(json!({
                "project_id": "p",
                "webhook_id": "whk_1",
                "status": "lost",
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad, "status must be one of");
}

// ---------------------------------------------------------------------------
// Experiments, audiences and growth reports
// ---------------------------------------------------------------------------

#[tokio::test]
async fn experiment_reads_map_detail_and_result_filters() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "experiment" })));
    registry()
        .call(
            "get-experiment",
            Some(&args(
                json!({ "project_id": "p", "experiment_id": "exp_1" }),
            )),
            fake.as_ref(),
        )
        .await
        .expect("experiment");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/experiments/exp_1");

    let fake = Arc::new(FakeApi::returning(
        json!({ "object": "experiment_results" }),
    ));
    registry()
        .call(
            "get-experiment-results",
            Some(&args(json!({
                "project_id": "p",
                "experiment_id": "exp_1",
                "environment": "sandbox",
                "paywall": "viewed",
                "platform": "ios",
                "country": "US",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("results");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/experiments/exp_1/results"
    );
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("environment", "sandbox"),
            ("paywall", "viewed"),
            ("platform", "ios"),
            ("country", "US"),
        ])
    );

    let bad = registry()
        .call(
            "get-experiment-results",
            Some(&args(json!({
                "project_id": "p",
                "experiment_id": "exp_1",
                "paywall": "sometimes",
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad, "paywall must be one of");
}

#[tokio::test]
async fn audience_reads_map_expands_and_filter_fields() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "audience" })));
    registry()
        .call(
            "get-audience",
            Some(&args(json!({
                "project_id": "p",
                "audience_id": "aud_1",
                "expand": ["stats", "used_by"],
            }))),
            fake.as_ref(),
        )
        .await
        .expect("audience");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/audiences/aud_1");
    assert!(has_query(&fake.calls()[0], "expand", "stats,used_by"));

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-audience-filter-options",
            Some(&args(json!({
                "project_id": "p",
                "fields": ["country", "product"],
            }))),
            fake.as_ref(),
        )
        .await
        .expect("filter options");
    assert_eq!(
        fake.calls()[0].path,
        "/v2/projects/p/audiences/filter_options"
    );
    assert!(has_query(&fake.calls()[0], "fields", "country,product"));

    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-audiences",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("audiences");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/audiences");
}

#[tokio::test]
async fn growth_report_reads_map_their_query_parameters() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "ads_overview" })));
    registry()
        .call(
            "get-ads-overview",
            Some(&args(json!({
                "project_id": "p",
                "range": "90d",
                "environment": "production",
                "app_id": "app_1",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("ads");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/ads/overview");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("range", "90d"),
            ("environment", "production"),
            ("app_id", "app_1"),
        ])
    );

    let fake = Arc::new(FakeApi::returning(
        json!({ "object": "attribution_report" }),
    ));
    registry()
        .call(
            "get-attribution-report",
            Some(&args(json!({
                "project_id": "p",
                "group_by": "ad_group",
                "environment": "sandbox",
                "start_date": "2026-01-01",
                "end_date": "2026-01-31",
                "media_source": "apple_search_ads",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("attribution");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/attribution/report");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("group_by", "ad_group"),
            ("environment", "sandbox"),
            ("start_date", "2026-01-01"),
            ("end_date", "2026-01-31"),
            ("media_source", "apple_search_ads"),
        ])
    );

    let fake = Arc::new(FakeApi::returning(json!({ "object": "benchmarks" })));
    registry()
        .call(
            "get-benchmarks",
            Some(&args(json!({
                "project_id": "p",
                "category": "productivity",
                "platform": "android",
                "country": "fr",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("benchmarks");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/benchmarks");
    assert_eq!(
        fake.calls()[0].query,
        expected(&[
            ("category", "productivity"),
            ("platform", "android"),
            ("country", "FR"),
        ])
    );

    let bad_country = registry()
        .call(
            "get-benchmarks",
            Some(&args(json!({ "project_id": "p", "country": "FRA" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(bad_country, "two-letter country code");
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

#[tokio::test]
async fn export_reads_map_the_three_routes() {
    let fake = Arc::new(FakeApi::returning(json!({ "items": [] })));
    registry()
        .call(
            "list-exports",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("exports");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/exports");

    let fake = Arc::new(FakeApi::returning(json!({ "object": "export" })));
    registry()
        .call(
            "get-export",
            Some(&args(json!({ "project_id": "p", "export_id": "ex_1" }))),
            fake.as_ref(),
        )
        .await
        .expect("export");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/exports/ex_1");

    let fake = Arc::new(FakeApi::returning(json!({ "object": "export" })));
    registry()
        .call(
            "get-latest-export",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await
        .expect("latest export");
    assert_eq!(fake.calls()[0].path, "/v2/projects/p/export");
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn experiment_writes_post_to_their_action_routes() {
    for (tool, action) in [("start-experiment", "start"), ("pause-experiment", "pause")] {
        let fake = Arc::new(FakeApi::returning(json!({ "object": "experiment" })));
        registry()
            .call(
                tool,
                Some(&args(
                    json!({ "project_id": "p", "experiment_id": "exp_1" }),
                )),
                fake.as_ref(),
            )
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error}"));
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "{tool}");
        assert_eq!(calls[0].method, CallMethod::Post, "{tool}");
        assert_eq!(
            calls[0].path,
            format!("/v2/projects/p/experiments/exp_1/actions/{action}")
        );
        assert!(calls[0].query.is_empty());
        assert_eq!(calls[0].body, Some(json!({})), "{tool}");
    }
}

#[tokio::test]
async fn retry_webhook_delivery_posts_to_the_delivery_retry_route() {
    let fake = Arc::new(FakeApi::returning(json!({ "object": "webhook_delivery" })));
    registry()
        .call(
            "retry-webhook-delivery",
            Some(&args(json!({
                "project_id": "p",
                "webhook_id": "whk_1",
                "delivery_id": "whd_1",
            }))),
            fake.as_ref(),
        )
        .await
        .expect("retry");
    let calls = fake.calls();
    assert_eq!(calls[0].method, CallMethod::Post);
    assert_eq!(
        calls[0].path,
        "/v2/projects/p/webhooks/whk_1/deliveries/whd_1/retry"
    );
    assert_eq!(calls[0].body, Some(json!({})));
}

#[tokio::test]
async fn writes_validate_their_ids_and_unknown_fields() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let registry = registry();

    let missing = registry
        .call(
            "start-experiment",
            Some(&args(json!({ "project_id": "p" }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(missing, "experiment_id");

    let blank = registry
        .call(
            "pause-experiment",
            Some(&args(json!({ "project_id": "p", "experiment_id": " " }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(blank, "experiment_id must not be empty");

    let unknown = registry
        .call(
            "retry-webhook-delivery",
            Some(&args(json!({
                "project_id": "p",
                "webhook_id": "whk_1",
                "delivery_id": "whd_1",
                "force": true,
            }))),
            fake.as_ref(),
        )
        .await;
    assert_invalid(unknown, "unknown field");

    assert!(fake.calls().is_empty());
}

// ---------------------------------------------------------------------------
// Errors and lookup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn api_errors_keep_their_status_type_and_param_for_reads_and_writes() {
    for (status, error_type) in [
        (401, "authentication_error"),
        (404, "resource_missing"),
        (409, "resource_locked_error"),
    ] {
        for (tool, body) in [
            ("get-setup-health", json!({ "project_id": "p" })),
            (
                "start-experiment",
                json!({ "project_id": "p", "experiment_id": "exp_1" }),
            ),
        ] {
            let fake = FakeApi::failing(
                ApiError::new(status, error_type, "the API said no").with_param("experiment_id"),
            );
            let error = registry()
                .call(tool, Some(&args(body)), &fake)
                .await
                .expect_err(tool);
            let error = error.api().expect("an API error");
            assert_eq!(error.status, status, "{tool}");
            assert_eq!(error.error_type, error_type, "{tool}");
            assert_eq!(error.message, "the API said no");
            assert_eq!(error.param.as_deref(), Some("experiment_id"));
        }
    }
}

#[tokio::test]
async fn unknown_tools_list_the_known_ones() {
    let fake = Arc::new(FakeApi::returning(json!({})));
    let error = registry()
        .call("delete-everything", None, fake.as_ref())
        .await
        .expect_err("unknown tool");
    match error {
        ToolError::Invalid(message) => {
            assert!(message.contains("unknown tool \"delete-everything\""));
            assert!(message.contains("list-projects"));
            assert!(message.contains("retry-webhook-delivery"));
        }
        other => panic!("expected an argument error, got {other:?}"),
    }
}

#[test]
fn path_segments_encode_reserved_characters_but_not_unreserved_ones() {
    assert_eq!(encode_path_segment("a/b?c#d e"), "a%2Fb%3Fc%23d%20e");
    assert_eq!(encode_path_segment("aZ09-._~"), "aZ09-._~");
    assert_eq!(encode_path_segment("é"), "%C3%A9");
}
