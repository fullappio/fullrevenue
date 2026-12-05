//! The Amazon Receipt Verification Service seam.
//!
//! The RVS client, its URL and its status classification live in `fr-stores`
//! (`amazon::api`); this module is the narrow runtime seam around them, exactly like
//! [`crate::apple_client`], [`crate::google_client`] and [`crate::stripe_client`]. The Worker adapter
//! wraps its `worker::Fetch`, the self-hosted binary its `reqwest` client, and tests inject a fake.
//!
//! Credentials: the shared key is sealed in `apps.secrets` and opened by
//! [`crate::store_secrets`] before the client reads `credentials.shared_secret`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::amazon::api::{AmazonRvs, AmazonTransport, RvsRequest, RvsResponse};

/// The future of one outbound RVS call. Boxed because the seam is a trait object.
pub type AmazonFuture<'a> = Pin<Box<dyn Future<Output = Result<RvsResponse, String>> + Send + 'a>>;

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub trait AmazonGateway: Send + Sync {
    fn send<'a>(&'a self, request: RvsRequest) -> AmazonFuture<'a>;
}

/// The [`AmazonTransport`] adapter around the injected gateway.
pub(crate) struct GatewayTransport {
    gateway: Arc<dyn AmazonGateway>,
}

impl AmazonTransport for GatewayTransport {
    async fn send(&self, request: RvsRequest) -> Result<RvsResponse, String> {
        self.gateway.send(request).await
    }
}

/// The RVS client of this deployment, when one is configured.
pub(crate) fn rvs(state: &crate::AppState) -> Option<AmazonRvs<GatewayTransport>> {
    state.amazon_gateway().map(|gateway| {
        AmazonRvs::new(GatewayTransport {
            gateway: gateway.clone(),
        })
    })
}
