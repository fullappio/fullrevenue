//! The App Store Server API and App Store Connect seams.
//!
//! The clients, their ES256 JWTs and their error classification live in `fr-stores`
//! (`apple::api`, `apple::connect`); this module is the narrow runtime seam around them, exactly
//! like [`crate::StripeGateway`] and [`crate::PlayGateway`]. The Worker adapter wraps
//! `fr_stores::http::AppleHttp` (with `worker::Fetch`) and the self-hosted binary wraps its
//! `reqwest` client; tests inject a fake.
//!
//! Both App Store APIs answer on their own hosts but carry the same `Authorization: Bearer …`
//! header, so one transport serves both: [`ConnectTransport`] sends an App Store Connect call
//! through the deployment's [`AppleGateway`]. A route that reads the product list or the prices
//! ([`crate::store_products`]) builds an [`AppStoreConnectApi`] from the app's opened `.p8`.
//!
//! Credentials: the `.p8` is sealed in `apps.secrets`; callers open the app first
//! ([`crate::store_secrets`]) and pass the opened credentials to `fr_stores::apple`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::apple::api::{AppleMethod, AppleRequest, AppleResponse};
use fr_stores::apple::connect::{
    AppStoreConnectApi, ConnectCredentials, ConnectMethod, ConnectRequest, ConnectResponse,
    ConnectTransport,
};

/// The future of one outbound App Store Server API call. Boxed because the seam is a trait object.
pub type AppleFuture<'a> = Pin<Box<dyn Future<Output = Result<AppleResponse, String>> + Send + 'a>>;

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
///
/// It mirrors `fr_stores::apple::api::AppleTransport`, with a boxed `Send` future so the router can
/// hold it as a trait object (the Worker wraps its `!Send` fetch future in
/// `worker::send::SendFuture`, like the other gateways).
pub trait AppleGateway: Send + Sync {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a>;
}

/// The [`ConnectTransport`] adapter around the injected gateway: an App Store Connect call is an
/// Apple call with a different URL and token.
pub(crate) struct GatewayTransport {
    gateway: Arc<dyn AppleGateway>,
}

impl ConnectTransport for GatewayTransport {
    async fn send(&self, request: ConnectRequest) -> Result<ConnectResponse, String> {
        let response = self
            .gateway
            .send(AppleRequest {
                method: match request.method {
                    ConnectMethod::Get => AppleMethod::Get,
                    ConnectMethod::Post => AppleMethod::Post,
                    ConnectMethod::Patch => AppleMethod::Patch,
                },
                url: request.url,
                bearer_token: request.bearer_token,
                body: request.body,
            })
            .await?;
        Ok(ConnectResponse {
            status: response.status,
            body: response.body,
        })
    }
}

/// The App Store Connect client of this deployment for one app's key, or `None` when the
/// deployment injected no Apple transport.
pub(crate) fn connect_client(
    state: &crate::AppState,
    credentials: ConnectCredentials,
) -> Option<AppStoreConnectApi<GatewayTransport>> {
    state.apple_gateway().map(|gateway| {
        AppStoreConnectApi::new(
            credentials,
            GatewayTransport {
                gateway: Arc::clone(gateway),
            },
            state.now(),
        )
    })
}
