//! Cloudflare for SaaS custom hostnames: the TLS certificate a customer's web domain needs on
//! FullRevenue Cloud.
//!
//! Source, ported from `apps/server/src/services/cloudflare-saas.ts` (`call`,
//! `ensureCustomHostname`, `getCustomHostname`, `deleteCustomHostname`, `shape`), with the API
//! rules of <https://developers.cloudflare.com/api/resources/custom_hostnames/>.
//!
//! What a deployment needs: `FULLREVENUE_CF_SAAS_ZONE_ID` (the zone of the instance host, `vocostar.com` in production) and
//! `FULLREVENUE_CF_SAAS_API_TOKEN` (a token with "SSL and Certificates: Edit" on that zone, and
//! Cloudflare for SaaS enabled). Without both, no gateway is injected and adding a custom domain
//! stays a manual step in the Cloudflare dashboard, exactly as `docs/cloud.md` describes: the
//! dashboard tells the developer the certificate is added by hand.
//!
//! Wire rules kept:
//! - every call is `https://api.cloudflare.com/client/v4/zones/{zone}/custom_hostnames…` with a
//!   bearer token, a 15-second whole-request timeout and no redirect following;
//! - Verify reads a stored hostname by its id (`GET …/custom_hostnames/{id}`, one call), and only
//!   a domain without a stored id, or one Cloudflare no longer has (404), goes through `create`;
//! - `create` first asks by hostname (`?hostname=…`) and reuses the existing custom hostname, so a
//!   retried Verify never adds a duplicate;
//! - a hostname is added with an HTTP-validated DV certificate (`ssl: { method: "http", type:
//!   "dv", settings: { min_tls_version: "1.2" } }`);
//! - `success: false` or a non-2xx answer is an error carrying Cloudflare's own messages; errors are
//!   classified so a caller can tell bad credentials (401/403), a hostname already in use (409) and
//!   a transient answer (429, 5xx, a network failure) apart;
//! - the SSL status is mapped to the four words the dashboard shows: `pending`, `active`, `failed`
//!   or `unknown`.
//!
//! The network is a seam: [`CloudflareTransport`] (the webhook worker's [`HttpTransport`] adapter)
//! is implemented by `worker::Fetch` on Workers and `reqwest` self-hosted. [`CloudflareGateway`] is
//! what [`crate::AppState`] holds, so a test injects a fake with canned answers.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

/// The boxed future of one transport call; a String is the network failure (never a header value).
pub type CloudflareTransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CloudflareAnswer, String>> + Send + 'a>>;

/// The Cloudflare API root (`API` in `cloudflare-saas.ts`).
pub const API: &str = "https://api.cloudflare.com/client/v4";

/// The whole-request timeout every call gets (the adapters build their client with it).
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The environment variables a deployment sets to turn the gateway on (`worker-deps.ts`).
pub const ZONE_ID_ENV: &str = "FULLREVENUE_CF_SAAS_ZONE_ID";
pub const API_TOKEN_ENV: &str = "FULLREVENUE_CF_SAAS_API_TOKEN";

/// `deps.cloudflareSaas`: the zone and the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudflareConfig {
    pub zone_id: String,
    pub api_token: String,
}

impl CloudflareConfig {
    /// Both variables, trimmed and non-empty; either one missing leaves the gateway off.
    pub fn from_vars(read: &dyn Fn(&str) -> Option<String>) -> Option<Self> {
        let value = |name: &str| {
            read(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        Some(Self {
            zone_id: value(ZONE_ID_ENV)?,
            api_token: value(API_TOKEN_ENV)?,
        })
    }
}

/// `CustomHostname`: one customer hostname and its certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomHostname {
    pub id: String,
    pub hostname: String,
    /// Cloudflare's hostname status (`pending`, `active`, `moved`, `deleted`, …).
    pub status: String,
    /// `ssl.status` (`initializing`, `pending_validation`, `active`, `expired`, …), when present.
    pub ssl_status: Option<String>,
    /// The first validation or verification error Cloudflare reports, if any.
    pub error: Option<String>,
}

impl CustomHostname {
    /// The certificate stage the dashboard records: Cloudflare's SSL status, folded into the four
    /// words the TypeScript shows (`domainSslStatus`, `domain_status`).
    pub fn certificate_status(&self) -> &'static str {
        match self.ssl_status.as_deref() {
            Some("active") => "active",
            Some(
                "initializing" | "pending_validation" | "pending_issuance" | "pending_deployment",
            ) => "pending",
            Some("expired" | "deleted" | "validation_timed_out" | "deactivated") => "failed",
            Some(_) => "unknown",
            None => match self.status.as_str() {
                "active" => "active",
                "pending" | "pending_validation" => "pending",
                "moved" | "deleted" | "blocked" => "failed",
                _ => "unknown",
            },
        }
    }
}

/// Why a custom-hostname call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudflareFailureKind {
    /// 401 or 403: the token is missing a permission or is no longer valid.
    Credentials,
    /// 409: the hostname is already attached to another zone or account.
    InUse,
    /// 429, a 5xx or a network failure: worth another attempt later.
    Transient,
    /// Any other answer (400, 404, …): the request itself is wrong.
    Rejected,
}

/// `CloudflareSaasError`: the message and the status Cloudflare answered (0 when unreachable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudflareError {
    pub message: String,
    pub status: u16,
    pub kind: CloudflareFailureKind,
}

impl CloudflareError {
    /// The classification of one answer (`cloudflare-saas.ts` keeps only the status and messages).
    pub fn classify(status: u16, messages: impl Into<String>) -> Self {
        let messages = messages.into();
        let message = if messages.is_empty() {
            format!("Cloudflare answered {status}: no details")
        } else {
            format!("Cloudflare answered {status}: {messages}")
        };
        let kind = match status {
            401 | 403 => CloudflareFailureKind::Credentials,
            409 => CloudflareFailureKind::InUse,
            429 | 500..=599 => CloudflareFailureKind::Transient,
            _ => CloudflareFailureKind::Rejected,
        };
        Self {
            message,
            status,
            kind,
        }
    }

    /// A request that never reached Cloudflare (DNS, TLS, the timeout).
    pub fn unreachable(message: impl Into<String>) -> Self {
        Self {
            message: format!("Cloudflare could not be reached: {}", message.into()),
            status: 0,
            kind: CloudflareFailureKind::Transient,
        }
    }

    /// True when another attempt may succeed (`transient`).
    pub fn transient(&self) -> bool {
        self.kind == CloudflareFailureKind::Transient
    }
}

impl std::fmt::Display for CloudflareError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

/// The boxed future of a gateway call. `Send` on every target (axum handlers require it): the
/// Worker adapter wraps `worker::Fetch`'s promise in `SendFuture`, like the ads and export seams.
pub type CloudflareFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, CloudflareError>> + Send + 'a>>;

/// What [`crate::AppState`] holds: the four calls `web_domain.rs` needs.
pub trait CloudflareGateway: Send + Sync {
    /// `ensureCustomHostname`: add the hostname (HTTP-validated DV certificate), or return the one
    /// Cloudflare already has for it.
    fn create_custom_hostname<'a>(
        &'a self,
        hostname: &'a str,
    ) -> CloudflareFuture<'a, CustomHostname>;
    /// `getCustomHostname`: read one hostname by its hostname (the id is looked up by Cloudflare),
    /// so a deployment never has to store it.
    fn get_custom_hostname<'a>(&'a self, hostname: &'a str)
    -> CloudflareFuture<'a, CustomHostname>;
    /// `getCustomHostname(id)`: read one hostname by the id Cloudflare gave it
    /// (`GET …/custom_hostnames/{id}`), one call where the lookup by name needs a list. A hostname
    /// removed in Cloudflare answers 404.
    fn get_custom_hostname_by_id<'a>(&'a self, id: &'a str)
    -> CloudflareFuture<'a, CustomHostname>;
    /// `deleteCustomHostname`: remove the hostname (and with it its certificate). A hostname
    /// Cloudflare does not have is not an error.
    fn delete_custom_hostname<'a>(&'a self, hostname: &'a str) -> CloudflareFuture<'a, ()>;
    /// Check the token and the zone (`GET /zones/{zone}`), for a deployment that wants to know its
    /// credentials work before it shows the dashboard that certificates are automatic.
    fn verify<'a>(&'a self) -> CloudflareFuture<'a, ()>;
}

/// One outbound Cloudflare call (method, URL, headers, optional JSON body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudflareRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// An answer: the status and the whole body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudflareAnswer {
    pub status: u16,
    pub body: String,
}

/// The network seam a deployment implements (`worker::Fetch` on Workers, `reqwest` self-hosted).
pub trait CloudflareTransport: Send + Sync {
    fn send<'a>(&'a self, request: CloudflareRequest) -> CloudflareTransportFuture<'a>;
}

/// The Cloudflare API client: request shaping, the `success` envelope and the error classification.
pub struct CloudflareClient<T> {
    config: CloudflareConfig,
    transport: Arc<T>,
}

impl<T: CloudflareTransport> CloudflareClient<T> {
    pub fn new(config: CloudflareConfig, transport: Arc<T>) -> Self {
        Self { config, transport }
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{API}/zones/{}/custom_hostnames{path}",
            crate::v2::encode_uri_component(&self.config.zone_id)
        )
    }

    fn headers(&self) -> Vec<(String, String)> {
        vec![
            (
                "authorization".to_owned(),
                format!("Bearer {}", self.config.api_token),
            ),
            ("content-type".to_owned(), "application/json".to_owned()),
        ]
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, CloudflareError> {
        let request = CloudflareRequest {
            method: method.to_owned(),
            url: self.url(path),
            headers: self.headers(),
            body: body.map(|value| value.to_string()),
        };
        let answer = self
            .transport
            .send(request)
            .await
            .map_err(CloudflareError::unreachable)?;
        let document: Option<Value> = serde_json::from_str(&answer.body).ok();
        let success = document
            .as_ref()
            .and_then(|value| value.get("success"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !(200..300).contains(&answer.status) || !success {
            let messages = document
                .as_ref()
                .and_then(|value| value.get("errors"))
                .and_then(Value::as_array)
                .map(|errors| {
                    errors
                        .iter()
                        .filter_map(|error| error.get("message").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            return Err(CloudflareError::classify(answer.status, messages));
        }
        Ok(document
            .as_ref()
            .and_then(|value| value.get("result"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn find(&self, hostname: &str) -> Result<Option<CustomHostname>, CloudflareError> {
        let path = format!("?hostname={}", crate::v2::encode_uri_component(hostname));
        let result = self.call("GET", &path, None).await?;
        Ok(result.as_array().and_then(|hostnames| {
            hostnames
                .iter()
                .find(|candidate| {
                    candidate.get("hostname").and_then(Value::as_str) == Some(hostname)
                })
                .map(shape)
        }))
    }
}

/// `shape` in `cloudflare-saas.ts`: the id, hostname, status, SSL status and first error.
fn shape(value: &Value) -> CustomHostname {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let ssl_status = value
        .get("ssl")
        .and_then(|ssl| ssl.get("status"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut messages: Vec<String> = value
        .get("ssl")
        .and_then(|ssl| ssl.get("validation_errors"))
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .filter_map(|error| error.get("message").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(errors) = value.get("verification_errors").and_then(Value::as_array) {
        messages.extend(errors.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    CustomHostname {
        id: text("id").unwrap_or_default(),
        hostname: text("hostname").unwrap_or_default(),
        status: text("status").unwrap_or_else(|| "pending".to_owned()),
        ssl_status,
        error: (!messages.is_empty()).then(|| messages.join("; ")),
    }
}

impl<T: CloudflareTransport> CloudflareGateway for CloudflareClient<T> {
    fn create_custom_hostname<'a>(
        &'a self,
        hostname: &'a str,
    ) -> CloudflareFuture<'a, CustomHostname> {
        Box::pin(async move {
            if let Some(found) = self.find(hostname).await? {
                return Ok(found);
            }
            let body = serde_json::json!({
                "hostname": hostname,
                "ssl": {
                    "method": "http",
                    "type": "dv",
                    "settings": { "min_tls_version": "1.2" },
                },
            });
            let result = self.call("POST", "", Some(body)).await?;
            Ok(shape(&result))
        })
    }

    fn get_custom_hostname<'a>(
        &'a self,
        hostname: &'a str,
    ) -> CloudflareFuture<'a, CustomHostname> {
        Box::pin(async move {
            self.find(hostname).await?.ok_or_else(|| CloudflareError {
                message: format!("Cloudflare has no custom hostname for {hostname}."),
                status: 404,
                kind: CloudflareFailureKind::Rejected,
            })
        })
    }

    fn get_custom_hostname_by_id<'a>(
        &'a self,
        id: &'a str,
    ) -> CloudflareFuture<'a, CustomHostname> {
        Box::pin(async move {
            let path = format!("/{}", crate::v2::encode_uri_component(id));
            let result = self.call("GET", &path, None).await?;
            Ok(shape(&result))
        })
    }

    fn delete_custom_hostname<'a>(&'a self, hostname: &'a str) -> CloudflareFuture<'a, ()> {
        Box::pin(async move {
            let Some(found) = self.find(hostname).await? else {
                return Ok(());
            };
            let path = format!("/{}", crate::v2::encode_uri_component(&found.id));
            match self.call("DELETE", &path, None).await {
                Ok(_) => Ok(()),
                // Removed between the lookup and the delete: already gone.
                Err(error) if error.status == 404 => Ok(()),
                Err(error) => Err(error),
            }
        })
    }

    fn verify<'a>(&'a self) -> CloudflareFuture<'a, ()> {
        Box::pin(async move {
            let url = format!(
                "{API}/zones/{}",
                crate::v2::encode_uri_component(&self.config.zone_id)
            );
            let request = CloudflareRequest {
                method: "GET".to_owned(),
                url,
                headers: self.headers(),
                body: None,
            };
            let answer = self
                .transport
                .send(request)
                .await
                .map_err(CloudflareError::unreachable)?;
            let success = serde_json::from_str::<Value>(&answer.body)
                .ok()
                .and_then(|value| value.get("success").and_then(Value::as_bool))
                .unwrap_or(false);
            if !(200..300).contains(&answer.status) || !success {
                return Err(CloudflareError::classify(answer.status, ""));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A transport that answers canned bodies and records every call.
    struct FakeTransport {
        answers: Mutex<Vec<Result<CloudflareAnswer, String>>>,
        calls: Mutex<Vec<CloudflareRequest>>,
    }

    impl FakeTransport {
        fn new(answers: Vec<Result<CloudflareAnswer, String>>) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers),
                calls: Mutex::new(Vec::new()),
            })
        }
    }

    impl CloudflareTransport for FakeTransport {
        fn send<'a>(&'a self, request: CloudflareRequest) -> CloudflareTransportFuture<'a> {
            self.calls.lock().unwrap().push(request);
            let answer = self.answers.lock().unwrap().remove(0);
            Box::pin(async move { answer })
        }
    }

    fn answer(status: u16, body: Value) -> Result<CloudflareAnswer, String> {
        Ok(CloudflareAnswer {
            status,
            body: body.to_string(),
        })
    }

    fn client(transport: Arc<FakeTransport>) -> CloudflareClient<FakeTransport> {
        CloudflareClient::new(
            CloudflareConfig {
                zone_id: "zone_1".to_owned(),
                api_token: "token".to_owned(),
            },
            transport,
        )
    }

    fn hostname(id: &str, ssl: &str) -> Value {
        serde_json::json!([{
            "id": id,
            "hostname": "pay.example.com",
            "status": "active",
            "ssl": { "status": ssl },
        }])
    }

    #[tokio::test]
    async fn create_finds_an_existing_hostname_before_adding_one() {
        let transport = FakeTransport::new(vec![answer(
            200,
            serde_json::json!({ "success": true, "result": hostname("cf_1", "active") }),
        )]);
        let found = client(Arc::clone(&transport))
            .create_custom_hostname("pay.example.com")
            .await
            .expect("the existing hostname");
        assert_eq!(found.id, "cf_1");
        assert_eq!(found.certificate_status(), "active");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "GET");
        assert!(
            calls[0]
                .url
                .ends_with("/custom_hostnames?hostname=pay.example.com")
        );
    }

    #[tokio::test]
    async fn create_posts_a_dv_certificate_when_cloudflare_has_none() {
        let transport = FakeTransport::new(vec![
            answer(200, serde_json::json!({ "success": true, "result": [] })),
            answer(
                200,
                serde_json::json!({ "success": true, "result": {
                    "id": "cf_2", "hostname": "pay.example.com", "status": "pending",
                    "ssl": { "status": "pending_validation" },
                }}),
            ),
        ]);
        let created = client(Arc::clone(&transport))
            .create_custom_hostname("pay.example.com")
            .await
            .expect("the new hostname");
        assert_eq!(created.id, "cf_2");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls[1].method, "POST");
        let body: Value = serde_json::from_str(calls[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(body["hostname"], "pay.example.com");
        assert_eq!(body["ssl"]["method"], "http");
        assert_eq!(body["ssl"]["type"], "dv");
        assert_eq!(body["ssl"]["settings"]["min_tls_version"], "1.2");
        assert_eq!(
            calls[1].headers[0].0, "authorization",
            "the bearer token is sent, never logged"
        );
    }

    #[tokio::test]
    async fn get_by_id_is_one_call_and_a_removed_hostname_is_a_404() {
        let transport = FakeTransport::new(vec![
            answer(
                200,
                serde_json::json!({ "success": true, "result": {
                    "id": "cf_9", "hostname": "pay.example.com", "status": "active",
                    "ssl": { "status": "pending_validation" },
                }}),
            ),
            answer(
                404,
                serde_json::json!({ "success": false, "errors": [{ "message": "not found" }] }),
            ),
        ]);
        let gateway = client(Arc::clone(&transport));
        let found = gateway
            .get_custom_hostname_by_id("cf_9")
            .await
            .expect("the hostname");
        assert_eq!(found.id, "cf_9");
        assert_eq!(found.certificate_status(), "pending");
        let error = gateway
            .get_custom_hostname_by_id("cf_9")
            .await
            .expect_err("removed");
        assert_eq!(error.status, 404);
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].method, "GET");
        assert!(
            calls[0]
                .url
                .ends_with("/zones/zone_1/custom_hostnames/cf_9")
        );
    }

    #[tokio::test]
    async fn delete_looks_the_hostname_up_then_deletes_its_id() {
        let transport = FakeTransport::new(vec![
            answer(
                200,
                serde_json::json!({ "success": true, "result": hostname("cf_3", "active") }),
            ),
            answer(200, serde_json::json!({ "success": true, "result": null })),
        ]);
        client(Arc::clone(&transport))
            .delete_custom_hostname("pay.example.com")
            .await
            .expect("deleted");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].method, "DELETE");
        assert!(calls[1].url.ends_with("/custom_hostnames/cf_3"));
    }

    #[tokio::test]
    async fn delete_of_a_hostname_cloudflare_does_not_have_is_not_an_error() {
        let transport = FakeTransport::new(vec![answer(
            200,
            serde_json::json!({ "success": true, "result": [] }),
        )]);
        client(Arc::clone(&transport))
            .delete_custom_hostname("pay.example.com")
            .await
            .expect("nothing to delete");
        assert_eq!(transport.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn errors_are_classified() {
        for (status, kind) in [
            (401, CloudflareFailureKind::Credentials),
            (403, CloudflareFailureKind::Credentials),
            (409, CloudflareFailureKind::InUse),
            (429, CloudflareFailureKind::Transient),
            (500, CloudflareFailureKind::Transient),
            (400, CloudflareFailureKind::Rejected),
        ] {
            let transport = FakeTransport::new(vec![answer(
                status,
                serde_json::json!({ "success": false, "errors": [{ "message": "nope" }] }),
            )]);
            let error = client(Arc::clone(&transport))
                .verify()
                .await
                .expect_err("the answer is an error");
            assert_eq!(error.kind, kind, "status {status}");
            assert_eq!(error.status, status);
            assert!(error.message.contains("Cloudflare answered"));
        }
        let transport = FakeTransport::new(vec![Err("timed out".to_owned())]);
        let error = client(transport).verify().await.expect_err("unreachable");
        assert_eq!(error.kind, CloudflareFailureKind::Transient);
        assert_eq!(error.status, 0);
        assert!(error.message.contains("could not be reached"));
    }

    #[test]
    fn ssl_statuses_map_to_the_dashboards_words() {
        let with = |ssl: Option<&str>, status: &str| CustomHostname {
            id: String::new(),
            hostname: String::new(),
            status: status.to_owned(),
            ssl_status: ssl.map(str::to_owned),
            error: None,
        };
        assert_eq!(
            with(Some("active"), "active").certificate_status(),
            "active"
        );
        assert_eq!(
            with(Some("pending_validation"), "pending").certificate_status(),
            "pending"
        );
        assert_eq!(
            with(Some("initializing"), "pending").certificate_status(),
            "pending"
        );
        assert_eq!(
            with(Some("expired"), "active").certificate_status(),
            "failed"
        );
        assert_eq!(with(None, "active").certificate_status(), "active");
        assert_eq!(with(None, "pending").certificate_status(), "pending");
        assert_eq!(with(None, "moved").certificate_status(), "failed");
        assert_eq!(
            with(Some("something_new"), "active").certificate_status(),
            "unknown"
        );
    }

    #[test]
    fn config_needs_both_variables() {
        let full = |name: &str| match name {
            ZONE_ID_ENV => Some(" zone ".to_owned()),
            API_TOKEN_ENV => Some("token".to_owned()),
            _ => None,
        };
        assert_eq!(
            CloudflareConfig::from_vars(&full),
            Some(CloudflareConfig {
                zone_id: "zone".to_owned(),
                api_token: "token".to_owned()
            })
        );
        let half = |name: &str| (name == ZONE_ID_ENV).then(|| "zone".to_owned());
        assert_eq!(CloudflareConfig::from_vars(&half), None);
    }
}
