//! The Play Developer API reads a notification needs, over an injected transport.
//!
//! A Google Play real-time developer notification names a purchase token; the TypeScript re-reads
//! the subscription (`purchases.subscriptionsv2`) or the one-time product (`purchases.products`)
//! through the app's service account, and acknowledges what Google still expects acknowledged. The
//! request builders, the payload types and the error classification live in `fr-stores`
//! (`google::api`); this module is the narrow reader around them.
//!
//! Three seams are injected through [`crate::AppState`]: the HTTP transport ([`PlayGateway`], the
//! Worker's `worker::Fetch` or the self-host binary's `reqwest`), the OAuth access token
//! ([`PlayTokenSource`]) and Google's OIDC certificate set ([`GoogleJwksSource`]). None of the
//! deployment adapters exists in this crate, exactly like Stripe's gateway; tests supply fakes.
//! The service-account RS256 assertion and its cache are the deployment's job: this block does not
//! implement them (see the module's gaps in `prd/rust-migration/EVIDENCE.md`).
//!
//! Credentials: the service account is read from `apps.credentials.service_account` /
//! `play_service_account_credentials_json` after the caller opened `apps.secrets` with
//! [`crate::store_secrets::with_store_secrets`] (or the notification-tolerant variant); the legacy
//! plaintext field still works for apps saved before sealing. A service account this server cannot
//! open is absent from `credentials`, so a Play read is a transient error and Pub/Sub retries instead
//! of calling Google without credentials.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::google::PlayTransport;
use fr_stores::google::api::{
    GoogleApiError, PlayApi, PlayRequest, PlayResponse, ServiceAccount, package_name_of,
    service_account_of,
};
use fr_stores::google_oidc::Jwks;

/// The future of one outbound Play call. Boxed because the seam is a trait object.
pub type PlayFuture<'a> = Pin<Box<dyn Future<Output = Result<PlayResponse, String>> + Send + 'a>>;

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
///
/// It mirrors `fr_stores::google::PlayTransport`, with a boxed `Send` future so the router can hold
/// it as a trait object. A deployment wraps its `PlayTransport` implementation in an `async fn`
/// that calls `send` and boxes the future.
pub trait PlayGateway: Send + Sync {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a>;
}

/// The future that resolves one OAuth access token for a service account.
pub type PlayTokenFuture<'a> =
    Pin<Box<dyn Future<Output = Result<String, PlayTokenError>> + Send + 'a>>;

/// Why no access token came back (`GoogleApiError` kinds of `GooglePlayClient.accessToken`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayTokenError {
    /// Google refused the service account (`invalid_grant`, `invalid_client`, an unusable key):
    /// the app's credentials are marked failing.
    Credentials(String),
    /// Google is unreachable, rate limiting or answered 5xx: retried later.
    Transient(String),
}

impl From<String> for PlayTokenError {
    /// A bare message is a transient failure.
    fn from(message: String) -> Self {
        Self::Transient(message)
    }
}

/// The OAuth seam: a deployment exchanges the app's service-account key for a Play access token and
/// caches it. The TypeScript does this in `GooglePlayClient` (RS256 assertion, one-hour cache); this
/// crate does not, so a deployment must inject one.
pub trait PlayTokenSource: Send + Sync {
    fn access_token<'a>(&'a self, account: &'a ServiceAccount) -> PlayTokenFuture<'a>;
}

/// The future that resolves Google's OIDC signing keys.
pub type JwksFuture<'a> = Pin<Box<dyn Future<Output = Result<Jwks, String>> + Send + 'a>>;

/// Google's `https://www.googleapis.com/oauth2/v3/certs` key set, behind a deployment seam.
///
/// The TypeScript caches it for an hour per client and forces one refresh when a token names a
/// `kid` that is not in the set; the notification route does the forced retry, the source owns the
/// HTTP fetch and any cache.
pub trait GoogleJwksSource: Send + Sync {
    fn fetch<'a>(&'a self) -> JwksFuture<'a>;
}

/// The `PlayTransport` adapter around the injected gateway.
pub(crate) struct GatewayTransport {
    gateway: Arc<dyn PlayGateway>,
}

impl PlayTransport for GatewayTransport {
    async fn send(&self, request: PlayRequest) -> Result<PlayResponse, String> {
        self.gateway.send(request).await
    }
}

/// The Play reader for one app: its package name, access token and transport.
pub(crate) struct PlayReader {
    api: PlayApi<GatewayTransport>,
    package_name: String,
    access_token: String,
}

impl PlayReader {
    /// Reads the app's service account and asks the deployment for a token, or says why it cannot.
    pub(crate) async fn for_app(
        state: &crate::AppState,
        app: &fr_db::notifications::NotificationAppRow,
    ) -> Result<Self, GoogleApiError> {
        Self::for_credentials(state, &app.credentials, app.bundle_id.as_deref()).await
    }

    /// The same reader for a dashboard app row (the product listing and the price read), whose
    /// sealed service account the caller opened with [`crate::store_secrets`].
    pub(crate) async fn for_catalog_app(
        state: &crate::AppState,
        app: &fr_db::catalog_v2::AppCatalogRow,
    ) -> Result<Self, GoogleApiError> {
        Self::for_credentials(state, &app.credentials, app.bundle_id.as_deref()).await
    }

    async fn for_credentials(
        state: &crate::AppState,
        credentials: &serde_json::Value,
        bundle_id: Option<&str>,
    ) -> Result<Self, GoogleApiError> {
        let account = service_account_of(credentials)?;
        let package_name = package_name_of(bundle_id)?.to_owned();
        let Some(gateway) = state.play_gateway() else {
            return Err(GoogleApiError::transient(
                "no Google Play transport is configured",
            ));
        };
        let Some(tokens) = state.play_tokens() else {
            return Err(GoogleApiError::transient(
                "no Google Play OAuth token source is configured",
            ));
        };
        let access_token = tokens
            .access_token(&account)
            .await
            .map_err(|error| match error {
                PlayTokenError::Credentials(message) => GoogleApiError::credentials(message),
                PlayTokenError::Transient(message) => {
                    GoogleApiError::transient(format!("Google OAuth failed: {message}"))
                }
            })?;
        Ok(Self {
            api: PlayApi::new(GatewayTransport {
                gateway: Arc::clone(gateway),
            }),
            package_name,
            access_token,
        })
    }

    /// The auth every Play call carries.
    pub(crate) fn auth(&self) -> fr_stores::google::api::PlayAuth<'_> {
        fr_stores::google::api::PlayAuth {
            package_name: &self.package_name,
            access_token: &self.access_token,
        }
    }

    pub(crate) fn api(&self) -> &PlayApi<GatewayTransport> {
        &self.api
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use chrono::{DateTime, Utc};
    use serde_json::json;

    use crate::AppState;
    use crate::store_secrets::with_store_secrets;

    const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

    fn sealed() -> String {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../tests/vectors/app_secrets_ts.json"))
                .expect("fixture");
        vectors["sealed_app_secrets"]
            .as_str()
            .expect("sealed text")
            .to_owned()
    }

    fn app() -> fr_db::notifications::NotificationAppRow {
        fr_db::notifications::NotificationAppRow {
            id: "app_play".to_owned(),
            project_id: "proj".to_owned(),
            app_type: "play_store".to_owned(),
            bundle_id: Some("com.example.app".to_owned()),
            credentials: json!({"pubsub_audience": "https://api.example/hook"}),
            secrets: Some(sealed()),
            secret_hints: json!({"play_service_account_credentials_json": "play-bot@example.iam.gserviceaccount.com"}),
            notification_forward_url: None,
            last_notification_at: None,
        }
    }

    struct FakeGateway {
        requests: Mutex<Vec<PlayRequest>>,
    }

    impl PlayGateway for FakeGateway {
        fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
            self.requests.lock().unwrap().push(request);
            Box::pin(async { Ok(PlayResponse::empty(204)) })
        }
    }

    struct FakeTokens;

    impl PlayTokenSource for FakeTokens {
        fn access_token<'a>(&'a self, account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
            assert_eq!(
                account.client_email, "play-bot@example.iam.gserviceaccount.com",
                "the sealed service account is what the token source sees"
            );
            Box::pin(async { Ok("token-from-fake".to_owned()) })
        }
    }

    #[tokio::test]
    async fn the_sealed_service_account_drives_the_play_client() {
        let at = DateTime::from_timestamp_millis(1_788_264_000_000).unwrap();
        let state = AppState::new(None, move || at).with_encryption_key(Some(KEY_A.to_owned()));
        let app = with_store_secrets(&state, app()).expect("key A opens the service account");
        let gateway = Arc::new(FakeGateway {
            requests: Mutex::new(Vec::new()),
        });
        let state = state
            .with_play_gateway(gateway.clone())
            .with_play_tokens(Arc::new(FakeTokens));

        let reader = PlayReader::for_app(&state, &app).await.expect("a reader");
        reader
            .api()
            .acknowledge_subscription(reader.auth(), "monthly", "purchase-token-1")
            .await
            .expect("acknowledged");

        let requests = gateway.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].access_token, "token-from-fake");
        assert!(
            requests[0]
                .url
                .contains("/purchases/subscriptions/monthly/tokens/purchase-token-1:acknowledge"),
            "{}",
            requests[0].url
        );
        assert!(
            requests[0].url.contains("com.example.app"),
            "{}",
            requests[0].url
        );
    }

    #[tokio::test]
    async fn without_an_injected_transport_a_play_read_is_transient() {
        let state = AppState::new(None, Utc::now);
        let error = PlayReader::for_app(&state, &app())
            .await
            .err()
            .expect("no credentials and no gateway");
        assert_eq!(
            error.kind,
            fr_stores::google::api::GoogleErrorKind::Credentials,
            "an unopened app is a credentials gap: {error}"
        );
        assert!(
            error.message.contains("service account") || error.message.contains("credentials"),
            "{}",
            error.message
        );
    }
}
