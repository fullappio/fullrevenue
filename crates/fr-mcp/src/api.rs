//! The FullRevenue REST API v2 surface that the MCP tools use.
//!
//! Every read-only tool is one or more `GET` requests whose paths and query
//! parameters are built in [`crate::tools`]. The TypeScript MCP server does the
//! same through `crates/fr-mcp/src/client.ts`; keeping the trait this narrow
//! lets the tool-to-request mapping be tested with a fake, without a network or
//! a database (`prd/rust-migration/PRD.md`, phase 5).
//!
//! Write tools call [`FullRevenueApi::post`] for the v2 action routes that exist
//! in `crates/fr-api`; every other write is documented as missing in the crate
//! README instead of being sent to an endpoint the server does not serve.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

/// A boxed future returned by [`FullRevenueApi::get`].
///
/// The alias keeps the trait object-safe (`Arc<dyn FullRevenueApi>`) without an
/// `async-trait` dependency. The future borrows the request description it was
/// created from; implementations must finish reading it before they resolve.
pub type ApiFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, ApiError>> + Send + 'a>>;

/// The FullRevenue REST API v2 as the tools use it: reads and the few writes.
///
/// `path` always starts with `/` and is already percent-encoded where needed.
/// `query` pairs are appended in order; an empty slice sends no query string.
pub trait FullRevenueApi: Send + Sync + fmt::Debug {
    /// Reads `path` with `query` appended as URL query parameters.
    fn get<'a>(&'a self, path: &'a str, query: &'a [(String, String)]) -> ApiFuture<'a>;

    /// Posts `body` (always a JSON object) to `path`, with `query` appended.
    fn post<'a>(
        &'a self,
        path: &'a str,
        query: &'a [(String, String)],
        body: &'a Value,
    ) -> ApiFuture<'a>;
}

/// A failure answered by the FullRevenue API, or a transport failure reaching it.
///
/// The fields mirror the API's error body (`type`, `message`, `param`, plus the
/// HTTP status) so the MCP result can show the same wording the dashboard and
/// the TypeScript MCP server show. `status` is `0` when no response arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// HTTP status, or `0` when the request never reached the server.
    pub status: u16,
    /// RevenueCat-compatible error type (`authentication_error`, `resource_missing`,
    /// `server_error`, `http_error`, `network_error` ...).
    pub error_type: String,
    /// The API's message, safe to show to the model.
    pub message: String,
    /// The request parameter the API blamed, when it named one.
    pub param: Option<String>,
}

impl ApiError {
    /// Builds an error from its wire fields.
    pub fn new(status: u16, error_type: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            error_type: error_type.into(),
            message: message.into(),
            param: None,
        }
    }

    /// Names the parameter the API blamed.
    pub fn with_param(mut self, param: impl Into<String>) -> Self {
        self.param = Some(param.into());
        self
    }

    /// Reads the API's error body, falling back to `HTTP <status>` when it is absent
    /// or not the expected object. Used for non-2xx responses.
    pub fn from_response(status: u16, body: Option<&Value>) -> Self {
        let source = match body {
            Some(body) if body.get("type").is_none() && body.get("message").is_none() => {
                body.get("error").unwrap_or(body)
            }
            Some(body) => body,
            None => return Self::new(status, "http_error", format!("HTTP {status}")),
        };
        Self {
            status,
            error_type: source
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("http_error")
                .to_owned(),
            message: source
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("HTTP {status}")),
            param: source
                .get("param")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }

    /// The error as the structured part of an MCP tool result.
    pub fn to_json(&self) -> Value {
        let mut value = serde_json::json!({
            "status": self.status,
            "type": self.error_type,
            "message": self.message,
        });
        if let Some(param) = &self.param {
            value["param"] = Value::String(param.clone());
        }
        value
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FullRevenue API error ({} {}): {}",
            self.status, self.error_type, self.message
        )?;
        if let Some(param) = &self.param {
            write!(f, " [param: {param}]")?;
        }
        Ok(())
    }
}

impl std::error::Error for ApiError {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::ApiError;

    #[test]
    fn display_matches_the_typescript_mcp_wording() {
        let error = ApiError::new(401, "authentication_error", "Invalid API key.");
        assert_eq!(
            error.to_string(),
            "FullRevenue API error (401 authentication_error): Invalid API key."
        );
    }

    #[test]
    fn display_names_the_blamed_parameter() {
        let error =
            ApiError::new(404, "resource_missing", "Customer not found.").with_param("customer_id");
        assert_eq!(
            error.to_string(),
            "FullRevenue API error (404 resource_missing): Customer not found. [param: customer_id]"
        );
    }

    #[test]
    fn response_body_supplies_type_message_and_param() {
        let body = json!({
            "object": "error",
            "type": "authentication_error",
            "message": "Invalid API key.",
            "param": "api_key",
        });
        let error = ApiError::from_response(401, Some(&body));
        assert_eq!(error.status, 401);
        assert_eq!(error.error_type, "authentication_error");
        assert_eq!(error.message, "Invalid API key.");
        assert_eq!(error.param.as_deref(), Some("api_key"));
    }

    #[test]
    fn a_nested_error_object_is_read() {
        let body = json!({
            "error": { "type": "server_error", "message": "There was an internal server error." }
        });
        let error = ApiError::from_response(500, Some(&body));
        assert_eq!(error.error_type, "server_error");
        assert_eq!(error.message, "There was an internal server error.");
        assert_eq!(error.param, None);
    }

    #[test]
    fn a_missing_body_falls_back_to_the_status() {
        let error = ApiError::from_response(502, None);
        assert_eq!(error.error_type, "http_error");
        assert_eq!(error.message, "HTTP 502");
    }

    #[test]
    fn json_omits_an_absent_param() {
        let value = ApiError::new(500, "server_error", "Boom.").to_json();
        assert_eq!(
            value,
            json!({ "status": 500, "type": "server_error", "message": "Boom." })
        );
    }
}
