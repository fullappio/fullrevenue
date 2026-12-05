//! The binary's `--selftest` contract: list the tools and exit, without an API
//! key, and never write diagnostics to stdout.

use std::process::{Command, Output};

use serde_json::Value;

const TOOLS: [&str; 42] = [
    "list-projects",
    "get-setup-health",
    "get-metrics",
    "list-apps",
    "get-app",
    "list-products",
    "get-product",
    "list-entitlements",
    "get-entitlement",
    "list-offerings",
    "get-offering",
    "list-customers",
    "get-customer",
    "list-transactions",
    "list-customer-events",
    "list-customer-subscriptions",
    "list-customer-purchases",
    "list-charts",
    "get-chart",
    "get-chart-options",
    "list-saved-charts",
    "get-saved-chart",
    "list-webhooks",
    "list-webhook-integrations",
    "get-webhook-integration",
    "list-webhook-deliveries",
    "get-webhook-delivery",
    "list-experiments",
    "get-experiment",
    "get-experiment-results",
    "list-audiences",
    "get-audience",
    "list-audience-filter-options",
    "get-ads-overview",
    "get-attribution-report",
    "get-benchmarks",
    "list-exports",
    "get-export",
    "get-latest-export",
    "start-experiment",
    "pause-experiment",
    "retry-webhook-delivery",
];

fn run(args: &[&str], key: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fullrevenue-mcp"));
    command.args(args);
    command.env_remove("FULLREVENUE_API_URL");
    match key {
        Some(key) => command.env("FULLREVENUE_API_KEY", key),
        None => command.env_remove("FULLREVENUE_API_KEY"),
    };
    command.output().expect("run fullrevenue-mcp")
}

#[test]
fn selftest_lists_every_tool_without_reading_the_environment() {
    let output = run(&["--selftest"], None);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    for name in TOOLS {
        assert!(stdout.contains(name), "missing {name} in:\n{stdout}");
    }
    assert!(stdout.contains("42 tools"));
}

#[test]
fn selftest_json_is_the_forty_two_tool_definitions() {
    let output = run(&["--selftest", "--json"], None);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("JSON registry");
    let tools = value.as_array().expect("an array of tools");
    assert_eq!(tools.len(), TOOLS.len());
    for (tool, name) in tools.iter().zip(TOOLS) {
        assert_eq!(tool["name"], name);
        assert_eq!(tool["inputSchema"]["type"], "object");
        let read_only = !matches!(
            name,
            "start-experiment" | "pause-experiment" | "retry-webhook-delivery"
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only, "{name}");
    }
}

#[test]
fn serving_without_a_key_exits_2_with_a_clear_message() {
    let output = run(&[], None);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "protocol stdout must stay clean");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert!(
        stderr.contains("FULLREVENUE_API_KEY is not set"),
        "{stderr}"
    );
}

#[test]
fn help_and_version_exit_zero() {
    let help = run(&["--help"], None);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("FULLREVENUE_API_URL"));

    let version = run(&["--version"], None);
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("fullrevenue-mcp "));
}
