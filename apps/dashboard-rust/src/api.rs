//! The API client: the Rust twin of `apps/dashboard/src/lib/api.ts`.
//!
//! Every call is same-origin (Trunk proxies `/auth`, `/v1`, `/v2`, `/rcbilling` and `/agents` to the
//! server), so the session cookie travels with it. Errors surface the server's `{type, message}` body,
//! exactly as the React client does, and a 401 is never raised here by itself: callers ask
//! `/auth/config` before `/auth/me` so a signed-out browser never logs a failed request.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct ApiError {
    /// 0 when the request never reached the server.
    pub status: u16,
    pub message: String,
    pub body: Value,
}

impl ApiError {
    pub fn unauthorized(&self) -> bool {
        self.status == 401
    }

    /// The server's `type` code (`sso_required`, `authentication_error`, …), when it sent one.
    pub fn error_type(&self) -> Option<&str> {
        self.body.get("type").and_then(Value::as_str)
    }

    fn transport(error: impl std::fmt::Display) -> Self {
        Self {
            status: 0,
            message: format!("Could not reach the server ({error})."),
            body: Value::Null,
        }
    }
}

fn builder(method: &str, path: &str) -> gloo_net::http::RequestBuilder {
    let builder = match method {
        "POST" => gloo_net::http::Request::post(path),
        "DELETE" => gloo_net::http::Request::delete(path),
        _ => gloo_net::http::Request::get(path),
    };
    builder.credentials(web_sys::RequestCredentials::SameOrigin)
}

async fn send<T: DeserializeOwned>(request: gloo_net::http::Request) -> Result<T, ApiError> {
    let response = request.send().await.map_err(ApiError::transport)?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let data: Value = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    if !(200..300).contains(&status) {
        // FullRevenue answers errors as `{type, message}`; anything else keeps the HTTP status as words.
        let message = data
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Request failed ({status})"));
        return Err(ApiError {
            status,
            message,
            body: data,
        });
    }
    serde_json::from_value(data).map_err(|e| ApiError {
        status,
        message: format!("The server's answer could not be read ({e})."),
        body: Value::Null,
    })
}

/// `GET path`.
pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    send(builder("GET", path).build().map_err(ApiError::transport)?).await
}

/// `GET path` with query parameters. gloo-net appends a stray `&` to a query that is already in the
/// path, so callers pass them here and the URL stays exactly the one the React dashboard sends.
pub async fn get_query<T: DeserializeOwned>(
    path: &str,
    query: &[(&str, &str)],
) -> Result<T, ApiError> {
    let request = builder("GET", path)
        .query(query.iter().copied())
        .build()
        .map_err(ApiError::transport)?;
    send(request).await
}

/// `POST path` with a JSON body.
pub async fn post<T: DeserializeOwned, B: Serialize>(path: &str, body: &B) -> Result<T, ApiError> {
    let json = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let request = builder("POST", path)
        .header("content-type", "application/json")
        .body(json)
        .map_err(ApiError::transport)?;
    send(request).await
}

/// `PATCH path`.
pub async fn patch<T: DeserializeOwned, B: Serialize>(path: &str, body: &B) -> Result<T, ApiError> {
    let json = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let request = match gloo_net::http::Request::patch(path)
        .credentials(web_sys::RequestCredentials::SameOrigin)
        .header("content-type", "application/json")
        .body(json)
    {
        Ok(request) => request,
        Err(error) => return Err(ApiError::transport(error)),
    };
    send(request).await
}

/// `PUT path`.
pub async fn put<T: DeserializeOwned, B: Serialize>(path: &str, body: &B) -> Result<T, ApiError> {
    let json = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let request = match gloo_net::http::Request::put(path)
        .credentials(web_sys::RequestCredentials::SameOrigin)
        .header("content-type", "application/json")
        .body(json)
    {
        Ok(request) => request,
        Err(error) => return Err(ApiError::transport(error)),
    };
    send(request).await
}

/// `DELETE path`.
pub async fn delete<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    send(
        builder("DELETE", path)
            .build()
            .map_err(ApiError::transport)?,
    )
    .await
}

/// `POST path` with no body (`/auth/logout`, `/auth/email/verify/resend`).
pub async fn post_empty<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    send(builder("POST", path).build().map_err(ApiError::transport)?).await
}

/// `/auth/config`, what the sign-in pages need before showing a form. No session required.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AuthConfig {
    #[serde(default)]
    pub edition: String,
    /// "open" or "closed" (a self-hosted server with its owner account).
    #[serde(default)]
    pub signup: String,
    /// Lets the sign-in page skip its form without probing `/auth/me`, which answers 401 when signed out.
    #[serde(default)]
    pub signed_in: Option<bool>,
    /// Only present when an enterprise extension offers single sign-on.
    #[serde(default)]
    pub sso: Option<bool>,
}

/// `GET /auth/me`. Only the fields this dashboard reads are decoded; the server sends more.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Me {
    pub user: User,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct User {
    #[serde(default)]
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default)]
    pub alert_emails: bool,
    #[serde(default)]
    pub integration_alert_emails: Option<bool>,
    #[serde(default)]
    pub insights_emails: Option<bool>,
    #[serde(default)]
    pub product_emails: Option<bool>,
    #[serde(default)]
    pub preferences: Option<Preferences>,
    #[serde(default)]
    pub has_password: Option<bool>,
    #[serde(default)]
    pub two_factor: Option<TwoFactor>,
    #[serde(default)]
    pub pending_email: Option<PendingEmail>,
    #[serde(default)]
    pub password_changed_at: Option<f64>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Preferences {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub tint: Option<String>,
    #[serde(default = "default_week_start")]
    pub week_start: i32,
    #[serde(default = "default_currency")]
    pub display_currency: String,
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_week_start() -> i32 {
    1
}

fn default_currency() -> String {
    "USD".to_string()
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            tint: None,
            week_start: 1,
            display_currency: default_currency(),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct TwoFactor {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub enabled_at: Option<f64>,
    #[serde(default)]
    pub recovery_codes_left: i32,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct PendingEmail {
    pub email: String,
    #[serde(default)]
    pub expires_at: f64,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Account {
    #[serde(default)]
    pub edition: String,
    #[serde(default)]
    pub billing_ready: Option<bool>,
    #[serde(default)]
    pub email_verification_required: bool,
    #[serde(default)]
    pub features: Option<Features>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Features {
    #[serde(default)]
    pub benchmarks: Option<bool>,
    #[serde(default)]
    pub stripe_connect: Option<bool>,
    #[serde(default)]
    pub insights_digest: Option<bool>,
}

/// The answer of `POST /auth/me` (the full updated user).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct UserResponse {
    pub user: User,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
}

/// The answer of `POST /auth/login` and `POST /auth/login/2fa`: `{ok}` or a two-factor challenge.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct LoginResponse {
    #[serde(default)]
    pub two_factor_required: Option<bool>,
    #[serde(default)]
    pub challenge: Option<String>,
}
