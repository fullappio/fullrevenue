//! The Samsung Galaxy Store Developer API seam.
//!
//! The Galaxy client, its access-token assertion, the receipt and subscription calls and the
//! subscription actions live in `fr-stores` (`galaxy::api`); this module is the narrow runtime seam
//! around them, exactly like [`crate::amazon_client`] and [`crate::google_client`]. The Worker
//! adapter wraps its `worker::Fetch`, the self-hosted binary its `reqwest` client, and tests inject a
//! fake.
//!
//! Credentials: the service account id and private key are sealed in `apps.secrets` and opened by
//! [`crate::store_secrets`]; the access token minted from the signed assertion is reused for 50
//! minutes through the state's [`fr_stores::galaxy::GalaxyTokenCache`], like `GalaxyClient.tokens`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::galaxy::api::{GalaxyApi, GalaxyRequest, GalaxyResponse, GalaxyTransport};

/// The future of one outbound Samsung call. Boxed because the seam is a trait object.
pub type GalaxyFuture<'a> =
    Pin<Box<dyn Future<Output = Result<GalaxyResponse, String>> + Send + 'a>>;

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub trait GalaxyGateway: Send + Sync {
    fn send<'a>(&'a self, request: GalaxyRequest) -> GalaxyFuture<'a>;
}

/// The [`GalaxyTransport`] adapter around the injected gateway.
pub(crate) struct GatewayTransport {
    gateway: Arc<dyn GalaxyGateway>,
}

impl GalaxyTransport for GatewayTransport {
    async fn send(&self, request: GalaxyRequest) -> Result<GalaxyResponse, String> {
        self.gateway.send(request).await
    }
}

/// The Galaxy client of this deployment, when one is configured.
pub(crate) fn client(state: &crate::AppState) -> Option<GalaxyApi<GatewayTransport>> {
    state.galaxy_gateway().map(|gateway| {
        GalaxyApi::new(GatewayTransport {
            gateway: gateway.clone(),
        })
        .with_token_cache(state.store_caches().galaxy_tokens.clone())
    })
}
