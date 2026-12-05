//! Native HTTP transport for [`FullRevenueApi`], behind the `native` feature.
//!
//! Authentication is the FullRevenue secret key (`sk_...`) sent as
//! `Authorization: Bearer`, exactly like the TypeScript MCP server
//! (`crates/fr-mcp/src/client.ts`). `FULLREVENUE_API_URL` selects the server,
//! so a self-hosted FullRevenue and Cloud use the same binary.
//!
//! Every request is authenticated with the same header; reads are `GET` and the
//! few writes are `POST` with a JSON object body. The response body is kept as
//! JSON so tool results stay byte-compatible with the API and the TypeScript MCP
//! server. The HTTP client never logs or formats the key.

use std::fmt;
use std::time::Duration;

use reqwest::Url;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::Value;

use crate::DEFAULT_API_URL;
use crate::api::{ApiError, ApiFuture, FullRevenueApi};

/// The `User-Agent` every request carries.
pub const USER_AGENT: &str = concat!("fullrevenue-mcp/", env!("CARGO_PKG_VERSION"));

/// How long a whole request may take before it is reported as a network error.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long opening the TCP+TLS connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the native client could not be configured.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// `FULLREVENUE_API_KEY` is absent.
    #[error(
        "FULLREVENUE_API_KEY is not set. Create a secret API key in the FullRevenue dashboard \
         (Project settings > API keys) and give it to this server."
    )]
    MissingApiKey,
    /// `FULLREVENUE_API_URL` is not an absolute `http`/`https` URL without a query or fragment.
    #[error("FULLREVENUE_API_URL is not a valid http(s) URL: {0}")]
    InvalidBaseUrl(String),
    /// The key cannot be embedded in an HTTP header (empty, or it holds control characters).
    #[error("FULLREVENUE_API_KEY is not a valid HTTP header value")]
    InvalidApiKey,
    /// The underlying `reqwest` client could not be built.
    #[error("could not build the HTTP client: {0}")]
    Http(#[from] reqwest::Error),
}

/// A `reqwest` client for the FullRevenue REST API v2.
///
/// Construct it with [`HttpApi::from_env`] in the binary, or [`HttpApi::new`]
/// in tests and embeddings. Its `Debug` output redacts the key.
pub struct HttpApi {
    base_url: String,
    auth: HeaderValue,
    http: reqwest::Client,
}

impl HttpApi {
    /// Builds a client for `base_url` (for example `https://up.vocostar.com`)
    /// authenticated with `api_key`.
    ///
    /// A trailing slash on the base URL is ignored, a path prefix is kept (the
    /// self-hosted server can live under one), and query strings and fragments
    /// are refused because requests append their own.
    pub fn new(base_url: impl AsRef<str>, api_key: impl AsRef<str>) -> Result<Self, ClientError> {
        let raw_base = base_url.as_ref().trim();
        let parsed =
            Url::parse(raw_base).map_err(|error| ClientError::InvalidBaseUrl(error.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ClientError::InvalidBaseUrl(format!(
                "scheme {} is not http or https",
                parsed.scheme()
            )));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(ClientError::InvalidBaseUrl(
                "a query string or fragment is not allowed".to_owned(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(ClientError::InvalidBaseUrl(
                "credentials in the URL are not allowed; use FULLREVENUE_API_KEY".to_owned(),
            ));
        }
        let base_url = parsed.as_str().trim_end_matches('/').to_owned();

        let key = api_key.as_ref().trim();
        if key.is_empty() {
            return Err(ClientError::InvalidApiKey);
        }
        let auth = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| ClientError::InvalidApiKey)?;

        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()?;

        Ok(Self {
            base_url,
            auth,
            http,
        })
    }

    /// Reads `FULLREVENUE_API_URL` (default [`DEFAULT_API_URL`]) and `FULLREVENUE_API_KEY`.
    pub fn from_env() -> Result<Self, ClientError> {
        let base_url =
            std::env::var("FULLREVENUE_API_URL").unwrap_or_else(|_| DEFAULT_API_URL.to_owned());
        let api_key =
            std::env::var("FULLREVENUE_API_KEY").map_err(|_| ClientError::MissingApiKey)?;
        Self::new(base_url, api_key)
    }

    /// The normalized server URL (no trailing slash).
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn build_request(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<reqwest::Request, ApiError> {
        let mut url = Url::parse(&format!("{}{}", self.base_url, path)).map_err(|error| {
            ApiError::new(
                0,
                "invalid_request",
                format!("could not build the API URL: {error}"),
            )
        })?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in query {
                pairs.append_pair(key, value);
            }
        }
        let mut request = self
            .http
            .request(method, url)
            .header(AUTHORIZATION, self.auth.clone())
            .header(ACCEPT, "application/json");
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").json(body);
        }
        request.build().map_err(|error| {
            ApiError::new(
                0,
                "invalid_request",
                format!("could not build the HTTP request: {error}"),
            )
        })
    }

    /// Executes one built request and classifies its answer.
    async fn execute(&self, request: reqwest::Request) -> Result<Value, ApiError> {
        let response = self.http.execute(request).await.map_err(|error| {
            ApiError::new(
                0,
                "network_error",
                format!(
                    "Could not reach the FullRevenue server at {}: {error}",
                    self.base_url
                ),
            )
        })?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(|error| {
            ApiError::new(
                0,
                "network_error",
                format!(
                    "Could not read the FullRevenue server's answer from {}: {error}",
                    self.base_url
                ),
            )
        })?;
        classify_response(status, &body)
    }
}

impl fmt::Debug for HttpApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpApi")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .field("http", &"reqwest::Client")
            .finish()
    }
}

impl FullRevenueApi for HttpApi {
    fn get<'a>(&'a self, path: &'a str, query: &'a [(String, String)]) -> ApiFuture<'a> {
        Box::pin(async move {
            let request = self.build_request(reqwest::Method::GET, path, query, None)?;
            self.execute(request).await
        })
    }

    fn post<'a>(
        &'a self,
        path: &'a str,
        query: &'a [(String, String)],
        body: &'a Value,
    ) -> ApiFuture<'a> {
        Box::pin(async move {
            let request = self.build_request(reqwest::Method::POST, path, query, Some(body))?;
            self.execute(request).await
        })
    }
}

/// Turns an HTTP status and body into the API's JSON or an [`ApiError`].
///
/// A 2xx must carry JSON (an empty body is `null`); a non-2xx body is parsed
/// for `type`/`message`/`param` when it is JSON, and otherwise reported as
/// `http_error` with `HTTP <status>`. This is the mapping the tests pin for
/// 401, 404 and 500.
pub fn classify_response(status: u16, body: &str) -> Result<Value, ApiError> {
    if !(200..300).contains(&status) {
        let parsed = serde_json::from_str::<Value>(body).ok();
        return Err(ApiError::from_response(status, parsed.as_ref()));
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str::<Value>(body).map_err(|error| {
        ApiError::new(
            status,
            "invalid_response",
            format!("the FullRevenue API answered {status} with a body that is not JSON: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use reqwest::Method;
    use reqwest::header::AUTHORIZATION;
    use serde_json::json;

    use super::{HttpApi, classify_response};

    fn client() -> HttpApi {
        HttpApi::new("https://up.vocostar.com/", "sk_test_123").expect("valid client")
    }

    #[test]
    fn a_two_hundred_body_is_json() {
        let value = classify_response(200, r#"{"object":"overview","mrr":42}"#).expect("ok");
        assert_eq!(value, json!({ "object": "overview", "mrr": 42 }));
    }

    #[test]
    fn an_empty_success_body_is_null() {
        assert_eq!(classify_response(204, "").expect("ok"), json!(null));
    }

    #[test]
    fn a_non_json_success_body_is_an_error() {
        let error = classify_response(200, "<html>captive portal</html>").expect_err("not JSON");
        assert_eq!(error.status, 200);
        assert_eq!(error.error_type, "invalid_response");
        assert!(error.message.contains("not JSON"));
    }

    #[test]
    fn a_401_body_names_the_api_error() {
        let error = classify_response(
            401,
            r#"{"object":"error","type":"authentication_error","message":"Invalid API key.","param":"api_key"}"#,
        )
        .expect_err("401");
        assert_eq!(error.status, 401);
        assert_eq!(error.error_type, "authentication_error");
        assert_eq!(error.message, "Invalid API key.");
        assert_eq!(error.param.as_deref(), Some("api_key"));
    }

    #[test]
    fn a_404_body_names_the_missing_resource() {
        let error = classify_response(
            404,
            r#"{"type":"resource_missing","message":"Project not found."}"#,
        )
        .expect_err("404");
        assert_eq!(error.status, 404);
        assert_eq!(error.error_type, "resource_missing");
        assert_eq!(error.message, "Project not found.");
    }

    #[test]
    fn a_500_with_a_json_body_keeps_the_api_wording() {
        let error = classify_response(
            500,
            r#"{"type":"server_error","message":"There was an internal server error.","retryable":true}"#,
        )
        .expect_err("500");
        assert_eq!(error.status, 500);
        assert_eq!(error.error_type, "server_error");
        assert_eq!(error.message, "There was an internal server error.");
    }

    #[test]
    fn a_409_body_names_the_locked_resource() {
        let error = classify_response(
            409,
            r#"{"type":"resource_locked_error","message":"This delivery is being sent right now. Try again in a minute."}"#,
        )
        .expect_err("409");
        assert_eq!(error.status, 409);
        assert_eq!(error.error_type, "resource_locked_error");
        assert!(error.message.contains("Try again in a minute"));
    }

    #[test]
    fn a_500_with_a_non_json_body_is_an_http_error() {
        let error = classify_response(500, "upstream exploded").expect_err("500");
        assert_eq!(error.status, 500);
        assert_eq!(error.error_type, "http_error");
        assert_eq!(error.message, "HTTP 500");
    }

    #[test]
    fn requests_are_get_with_bearer_auth_and_encoded_query() {
        let request = client()
            .build_request(
                Method::GET,
                "/v2/projects/proj_1/customers",
                &[
                    ("search".to_owned(), "a b&c".to_owned()),
                    ("limit".to_owned(), "20".to_owned()),
                ],
                None,
            )
            .expect("request");
        assert_eq!(request.method(), Method::GET);
        assert_eq!(
            request.url().as_str(),
            "https://up.vocostar.com/v2/projects/proj_1/customers?search=a+b%26c&limit=20"
        );
        assert_eq!(
            request
                .headers()
                .get(AUTHORIZATION)
                .expect("authorization")
                .to_str()
                .expect("visible header"),
            "Bearer sk_test_123"
        );
        assert_eq!(
            request
                .headers()
                .get(reqwest::header::ACCEPT)
                .expect("accept")
                .to_str()
                .expect("visible header"),
            "application/json"
        );
    }

    #[test]
    fn a_post_carries_a_json_body_and_the_content_type() {
        let body = json!({ "name": "Pro" });
        let request = client()
            .build_request(
                Method::POST,
                "/v2/projects/proj_1/experiments/exp_1/actions/start",
                &[],
                Some(&body),
            )
            .expect("request");
        assert_eq!(request.method(), Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://up.vocostar.com/v2/projects/proj_1/experiments/exp_1/actions/start"
        );
        assert_eq!(
            request
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .expect("content type")
                .to_str()
                .expect("visible header"),
            "application/json"
        );
        let bytes = request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .expect("body");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(bytes).expect("JSON body"),
            json!({ "name": "Pro" })
        );
    }

    #[test]
    fn a_trailing_slash_and_a_path_prefix_are_normalized() {
        let api = HttpApi::new("https://example.com/base/", "sk_test").expect("valid client");
        assert_eq!(api.base_url(), "https://example.com/base");
        let request = api
            .build_request(Method::GET, "/v2/projects", &[], None)
            .expect("request");
        assert_eq!(
            request.url().as_str(),
            "https://example.com/base/v2/projects"
        );
    }

    #[test]
    fn a_non_http_scheme_is_refused() {
        let error = HttpApi::new("ftp://example.com", "sk_test").expect_err("scheme");
        assert!(error.to_string().contains("not a valid http(s) URL"));
    }

    #[test]
    fn a_query_string_in_the_base_url_is_refused() {
        let error = HttpApi::new("https://example.com?x=1", "sk_test").expect_err("query string");
        assert!(error.to_string().contains("not a valid http(s) URL"));
    }

    #[test]
    fn an_empty_key_is_refused() {
        let error = HttpApi::new("https://example.com", "   ").expect_err("empty key");
        assert!(error.to_string().contains("not a valid HTTP header value"));
    }

    #[test]
    fn debug_redacts_the_key() {
        let rendered = format!("{:?}", client());
        assert!(rendered.contains("https://up.vocostar.com"));
        assert!(!rendered.contains("sk_test_123"));
        assert!(rendered.contains("<redacted>"));
    }
}
