//! The `rmcp` server: the tool registry over stdio.
//!
//! This is the adapter between the MCP SDK and [`crate::tools`]. It advertises
//! only the tools capability, returns the registry from `tools/list`, and turns
//! tool outcomes into MCP results:
//!
//! - a JSON result becomes a text block plus `structuredContent` (an object, or
//!   `{ "result": ... }` for an array or scalar, like the TypeScript server);
//! - an API failure becomes `isError: true` with the API's wording in the text
//!   and `{ "error": { status, type, message, param? } }` in the structured part;
//! - bad arguments become JSON-RPC `-32602` (the spec's invalid-params error),
//!   because the client — not the API — has to fix them.
//!
//! The server never writes to stdout except through the SDK; diagnostics go to
//! stderr, so an MCP client's stdin/stdout channel stays clean.

use std::sync::Arc;

use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeResult, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use serde_json::json;

use crate::api::FullRevenueApi;
use crate::tools::{ToolError, ToolRegistry};

/// The `serverInfo.name` clients see.
pub const SERVER_NAME: &str = "fullrevenue";

/// The `initialize` instructions: when to use the tools and what this server
/// cannot do. Kept close to the hosted TypeScript server's wording.
pub const INSTRUCTIONS: &str = "\
FullRevenue is an open-source backend for in-app purchases and subscriptions.
Every tool calls the FullRevenue REST API v2 with the secret key in FULLREVENUE_API_KEY; \
set FULLREVENUE_API_URL for a self-hosted server (default https://up.vocostar.com).
Every project tool takes an optional project_id; leave it out when the key belongs to one project.
Health: get-setup-health, then get-metrics.
Support: list-customers (by app user id, email or transaction id), get-customer, list-transactions, \
list-customer-events, list-customer-subscriptions, list-customer-purchases.
Catalog: list-products, list-entitlements, list-offerings and their get-* details.
Growth: list-charts and get-chart, get-attribution-report, get-benchmarks, get-ads-overview.
Operations: webhooks and deliveries, experiments and results, audiences, exports.
Results are JSON; lists carry items and next_page (pass its id as starting_after).
Writes are only start-experiment, pause-experiment and retry-webhook-delivery: they are annotated \
readOnlyHint false, so the client asks the user first. Other dashboard writes are not available here.";

/// The MCP server: the tool registry plus the API client.
///
/// `McpServer` holds the API client behind `Arc` (one client for the process)
/// and the static registry. `rmcp` calls it once per request and can handle
/// several requests concurrently.
pub struct McpServer {
    api: Arc<dyn FullRevenueApi>,
    registry: ToolRegistry,
}

impl McpServer {
    /// Uses every tool in the registry and `api` for every request.
    pub fn new(api: Arc<dyn FullRevenueApi>) -> Self {
        Self {
            api,
            registry: ToolRegistry::all(),
        }
    }

    /// The tool registry, for `--selftest` and tests.
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// Runs a tool and shapes the outcome as an MCP `tools/call` result.
    ///
    /// This is public so tests (and an eventual HTTP transport) can call it
    /// without constructing an `rmcp` request context. `call_tool` delegates here.
    pub async fn invoke(
        &self,
        name: &str,
        args: Option<&JsonObject>,
    ) -> Result<CallToolResult, McpError> {
        match self.registry.call(name, args, self.api.as_ref()).await {
            Ok(value) => Ok(success_result(value)),
            Err(ToolError::Invalid(message)) => Err(McpError::invalid_params(message, None)),
            Err(ToolError::Api(error)) => {
                let mut result = CallToolResult::error(vec![ContentBlock::text(error.to_string())]);
                result.structured_content = Some(json!({ "error": error.to_json() }));
                Ok(result)
            }
        }
    }
}

fn success_result(value: serde_json::Value) -> CallToolResult {
    let text = serde_json::to_string_pretty(&value).expect("a JSON value serializes");
    let structured = if value.is_object() {
        value
    } else {
        json!({ "result": value })
    };
    let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
    result.structured_content = Some(structured);
    result
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = InitializeResult::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION"))
            .with_title("FullRevenue")
            .with_description(
                "FullRevenue tools for customers, catalog, metrics, growth and operations.",
            );
        info.with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.registry.tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        self.invoke(&request.name, request.arguments.as_ref())
            .await
            .map(Into::into)
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.registry.get(name).map(|spec| spec.tool())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rmcp::ServerHandler;
    use rmcp::model::{CallToolResult, ContentBlock, ErrorCode};
    use serde_json::{Value, json};

    use super::{INSTRUCTIONS, McpServer, SERVER_NAME};
    use crate::api::ApiError;
    use crate::test_support::FakeApi;

    fn args(value: Value) -> rmcp::model::JsonObject {
        value.as_object().expect("object arguments").clone()
    }

    fn text(result: &CallToolResult) -> &str {
        match result.content.first() {
            Some(ContentBlock::Text(text)) => &text.text,
            other => panic!("expected one text block, got {other:?}"),
        }
    }

    #[test]
    fn info_advertises_the_tools_capability_and_the_instructions() {
        let server = McpServer::new(Arc::new(FakeApi::returning(json!({}))));
        let info = ServerHandler::get_info(&server);
        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.server_info.name, SERVER_NAME);
        assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.instructions.as_deref(), Some(INSTRUCTIONS));
    }

    #[test]
    fn get_tool_returns_the_registry_definition() {
        let server = McpServer::new(Arc::new(FakeApi::returning(json!({}))));
        let tool = ServerHandler::get_tool(&server, "get-metrics").expect("tool");
        assert_eq!(tool.name, "get-metrics");
        assert_eq!(tool.title.as_deref(), Some("Get revenue metrics"));
        assert!(
            tool.annotations
                .as_ref()
                .is_some_and(|a| a.read_only_hint == Some(true))
        );
        assert!(ServerHandler::get_tool(&server, "missing").is_none());
    }

    #[tokio::test]
    async fn a_successful_call_returns_text_and_structured_content() {
        let server = McpServer::new(Arc::new(FakeApi::returning(
            json!({ "object": "setup_health", "apps": [] }),
        )));
        let result = server
            .invoke(
                "get-setup-health",
                Some(&args(json!({ "project_id": "proj_1" }))),
            )
            .await
            .expect("tool result");

        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            serde_json::from_str::<Value>(text(&result)).expect("text is JSON"),
            json!({ "object": "setup_health", "apps": [] })
        );
        assert_eq!(
            result.structured_content,
            Some(json!({ "object": "setup_health", "apps": [] }))
        );
    }

    #[tokio::test]
    async fn a_scalar_result_is_wrapped_like_the_typescript_server() {
        let server = McpServer::new(Arc::new(FakeApi::returning(json!(42))));
        let result = server
            .invoke(
                "get-setup-health",
                Some(&args(json!({ "project_id": "p" }))),
            )
            .await
            .expect("tool result");
        assert_eq!(result.structured_content, Some(json!({ "result": 42 })));
        assert_eq!(text(&result), "42");
    }

    #[tokio::test]
    async fn api_errors_become_is_error_results_with_the_api_wording() {
        for (status, error_type) in [
            (401, "authentication_error"),
            (404, "resource_missing"),
            (500, "server_error"),
        ] {
            let server = McpServer::new(Arc::new(FakeApi::failing(ApiError::new(
                status,
                error_type,
                "the API said no",
            ))));
            let result = server
                .invoke(
                    "get-setup-health",
                    Some(&args(json!({ "project_id": "p" }))),
                )
                .await
                .expect("an MCP tool result");

            assert_eq!(result.is_error, Some(true), "status {status}");
            assert_eq!(
                text(&result),
                format!("FullRevenue API error ({status} {error_type}): the API said no")
            );
            let structured = result.structured_content.expect("structured error");
            assert_eq!(structured["error"]["status"], json!(status));
            assert_eq!(structured["error"]["type"], json!(error_type));
            assert_eq!(structured["error"]["message"], json!("the API said no"));
        }
    }

    #[tokio::test]
    async fn a_network_error_is_a_tool_error_too() {
        let server = McpServer::new(Arc::new(FakeApi::failing(ApiError::new(
            0,
            "network_error",
            "Could not reach the FullRevenue server at https://example.test: timed out",
        ))));
        let result = server
            .invoke(
                "get-setup-health",
                Some(&args(json!({ "project_id": "p" }))),
            )
            .await
            .expect("an MCP tool result");
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains("network_error"));
        assert_eq!(
            result.structured_content.expect("structured error")["error"]["status"],
            json!(0)
        );
    }

    #[tokio::test]
    async fn invalid_arguments_are_invalid_params_not_tool_errors() {
        let server = McpServer::new(Arc::new(FakeApi::returning(json!({}))));
        let error = server
            .invoke(
                "get-metrics",
                Some(&args(json!({ "project_id": "p", "days": 0 }))),
            )
            .await
            .expect_err("invalid params");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("days must be between 1 and 366"));
    }

    #[tokio::test]
    async fn an_unknown_tool_is_invalid_params() {
        let server = McpServer::new(Arc::new(FakeApi::returning(json!({}))));
        let error = server
            .invoke("delete-everything", None)
            .await
            .expect_err("invalid params");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("unknown tool"));
    }
}
