//! The Paddle Billing reads the dashboard needs, over a pluggable transport.
//!
//! The request builders, paging and error classification live in `fr-stores`
//! (`apps/server/src/stores/paddle/api.ts`); the runtime adapters (the Worker's `worker::Fetch`,
//! the self-host binary's `reqwest`) implement [`PaddleGateway`] and inject it through
//! [`crate::AppState`]. This crate has no network stack of its own.
//!
//! Credentials: the key is read from `apps.credentials.paddle_api_key` after the caller opened
//! `apps.secrets` with [`crate::store_secrets::with_store_secrets`]; the legacy plaintext field
//! still works for apps saved before sealing. The key's prefix decides the environment
//! (`pdl_sdbx_…` sandbox, `pdl_live_…` live), else `paddle_is_sandbox`, exactly like `paddleEnvOf`.
//!
//! What this covers, ported from the TypeScript:
//! - `checkPaddle`'s probes: `/event-types`, `/products?per_page=1`, `/subscriptions?per_page=1`
//!   (`services/credential-health.ts`);
//! - `listPaddle`: `/products?status=active&include=prices`, paged (`services/store-import.ts`);
//! - `applyNotificationSettings`: `POST`/`PATCH /notification-settings` and a read
//!   (`routes/v2/setup.ts`);
//! - the webhook reads: `GET /subscriptions/{id}`, `GET /transactions/{id}` and
//!   `GET /transactions?subscription_id=…` (`stores/paddle/index.ts` `readSubscription`).
//!
//! The webhook route is `crate::paddle_notifications`; signatures and mapping are in
//! `fr_stores::paddle`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::paddle::{
    PaddleApiError, PaddleClient, PaddleEnv, PaddleListed, PaddleNotificationSetting,
    PaddleProduct, PaddleRequest, PaddleResponse, PaddleScope, PaddleTransport,
    missing_key_message, paddle_env_of, paddle_key_of,
};
use serde_json::Value;

/// The network seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub type PaddleFuture<'a> =
    Pin<Box<dyn Future<Output = Result<PaddleResponse, String>> + Send + 'a>>;

/// One outbound Paddle call. The request is fully shaped (URL, headers, body) by `fr-stores`.
pub trait PaddleGateway: Send + Sync {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a>;
}

/// Why a Paddle read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PaddleFailure {
    /// Paddle answered, or could not be reached (`PaddleApiError` in the TypeScript).
    Api(PaddleApiError),
    /// No key can be used: the app never saved one.
    NoKey(String),
    /// The app's `secret_hints` name a key with no opened value (a hint-only row); a sealed value
    /// that cannot be opened already failed the route before this reader was built.
    Sealed,
}

impl From<PaddleApiError> for PaddleFailure {
    fn from(error: PaddleApiError) -> Self {
        Self::Api(error)
    }
}

/// The [`PaddleTransport`] adapter around the injected gateway.
pub(crate) struct PaddleTransportAdapter {
    gateway: Arc<dyn PaddleGateway>,
}

impl PaddleTransportAdapter {
    pub(crate) fn new(gateway: Arc<dyn PaddleGateway>) -> Self {
        Self { gateway }
    }
}

impl PaddleTransport for PaddleTransportAdapter {
    async fn send(&self, request: PaddleRequest) -> Result<PaddleResponse, String> {
        self.gateway.send(request).await
    }
}

/// An app's Paddle client: the key, its environment, and the gateway.
pub(crate) struct PaddleReader {
    client: PaddleClient<PaddleTransportAdapter>,
    scope: OwnedScope,
}

/// The key and environment a reader sends (owned, so the reader outlives the app row).
#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedScope {
    env: PaddleEnv,
    api_key: String,
}

impl OwnedScope {
    fn borrow(&self) -> PaddleScope<'_> {
        PaddleScope::new(self.env, &self.api_key)
    }
}

impl PaddleReader {
    /// The reader for a dashboard app row, or why it has no usable key.
    pub(crate) fn for_app(
        app: &fr_db::catalog_v2::AppCatalogRow,
        gateway: &Arc<dyn PaddleGateway>,
    ) -> Result<Self, PaddleFailure> {
        Self::from_credentials(&app.credentials, &app.secret_hints, gateway)
    }

    /// The reader for one key in one environment: the credential check's two attempts.
    pub(crate) fn for_environment(
        key: &str,
        env: PaddleEnv,
        gateway: &Arc<dyn PaddleGateway>,
    ) -> Self {
        Self {
            client: PaddleClient::new(PaddleTransportAdapter::new(Arc::clone(gateway))),
            scope: OwnedScope {
                env,
                api_key: key.to_owned(),
            },
        }
    }

    /// The key rules every app shape shares: an opened key, a sealed hint without a value, else no
    /// key.
    pub(crate) fn from_credentials(
        credentials: &Value,
        secret_hints: &Value,
        gateway: &Arc<dyn PaddleGateway>,
    ) -> Result<Self, PaddleFailure> {
        let Some(api_key) = paddle_key_of(credentials) else {
            if secret_hints.get("paddle_api_key").is_some() {
                return Err(PaddleFailure::Sealed);
            }
            return Err(PaddleFailure::NoKey(missing_key_message()));
        };
        let env = paddle_env_of(credentials, Some(&api_key));
        Ok(Self::for_environment(&api_key, env, gateway))
    }

    /// `paddleEnvOf(app)`: which environment this reader talks to (the check's answers name it).
    #[allow(dead_code)] // read by this module's tests; no dashboard route shows it yet.
    pub(crate) fn env(&self) -> PaddleEnv {
        self.scope.env
    }

    /// `client.listAll<PaddleProduct>(app, "/products", { status: "active", include: "prices" })`.
    pub(crate) async fn products(&self) -> Result<PaddleListed<PaddleProduct>, PaddleFailure> {
        self.client
            .products(self.scope.borrow())
            .await
            .map_err(PaddleFailure::Api)
    }

    /// A product's active prices (`GET /prices?product_id=…`), for a caller that wants one
    /// product's prices without the whole catalog.
    #[allow(dead_code)] // part of the ported client; the import lists prices inline.
    pub(crate) async fn prices_of_product(
        &self,
        product_id: &str,
    ) -> Result<PaddleListed<fr_stores::paddle::PaddlePrice>, PaddleFailure> {
        self.client
            .prices_of_product(self.scope.borrow(), product_id)
            .await
            .map_err(PaddleFailure::Api)
    }

    /// Reads a notification destination by id.
    #[allow(dead_code)] // part of the ported client; Apply only writes.
    pub(crate) async fn notification_setting(
        &self,
        id: &str,
    ) -> Result<PaddleNotificationSetting, PaddleFailure> {
        self.client
            .notification_setting(self.scope.borrow(), id)
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `client.subscription`: one subscription by id (`GET /subscriptions/{id}`).
    pub(crate) async fn subscription(
        &self,
        id: &str,
    ) -> Result<fr_stores::paddle::PaddleSubscription, PaddleFailure> {
        self.client
            .subscription(self.scope.borrow(), id)
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `client.transaction`: one transaction with its address.
    pub(crate) async fn transaction(
        &self,
        id: &str,
    ) -> Result<fr_stores::paddle::PaddleTransaction, PaddleFailure> {
        self.client
            .transaction(self.scope.borrow(), id)
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `readSubscription`: the subscription and the transactions that decide its period.
    pub(crate) async fn read_subscription(
        &self,
        id: &str,
    ) -> Result<
        (
            fr_stores::paddle::PaddleSubscription,
            Option<fr_stores::paddle::PaddleTransaction>,
            Option<fr_stores::paddle::PaddleTransaction>,
        ),
        PaddleFailure,
    > {
        let subscription = self.subscription(id).await?;
        let transactions = self
            .client
            .recent_transactions(self.scope.borrow(), &subscription.id)
            .await
            .map_err(PaddleFailure::Api)?;
        let paid = transactions
            .iter()
            .find(|transaction| fr_stores::paddle::is_period_payment(transaction))
            .cloned();
        let latest = transactions.first().cloned();
        Ok((subscription, paid, latest))
    }

    /// `client.notificationSetting`: creates the destination, or updates `id`, and returns its
    /// secret key.
    pub(crate) async fn write_notification_setting(
        &self,
        body: &Value,
        id: Option<&str>,
    ) -> Result<PaddleNotificationSetting, PaddleFailure> {
        self.client
            .write_notification_setting(self.scope.borrow(), body, id)
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `checkPaddle`'s first probe.
    pub(crate) async fn event_types(&self) -> Result<Value, PaddleFailure> {
        self.client
            .event_types(self.scope.borrow())
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `checkPaddle`'s second probe (Products and Prices).
    pub(crate) async fn probe_products(&self) -> Result<Value, PaddleFailure> {
        self.client
            .probe_products(self.scope.borrow())
            .await
            .map_err(PaddleFailure::Api)
    }

    /// `checkPaddle`'s third probe (Subscriptions).
    pub(crate) async fn probe_subscriptions(&self) -> Result<Value, PaddleFailure> {
        self.client
            .probe_subscriptions(self.scope.borrow())
            .await
            .map_err(PaddleFailure::Api)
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

    /// Node/WebCrypto-sealed by `tests/vectors/seal.mts`, key A of `fr-secrets/vectors`.
    const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

    fn at() -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_788_264_000_000).expect("valid")
    }

    fn sealed(field: &str) -> String {
        let vectors: Value =
            serde_json::from_str(include_str!("../tests/vectors/app_secrets_ts.json"))
                .expect("fixture");
        vectors[field].as_str().expect("sealed text").to_owned()
    }

    fn app(
        credentials: Value,
        secret_hints: Value,
        secrets: Option<String>,
    ) -> fr_db::catalog_v2::AppCatalogRow {
        fr_db::catalog_v2::AppCatalogRow {
            id: "app_paddle".to_owned(),
            project_id: "proj".to_owned(),
            app_type: "paddle".to_owned(),
            name: "Paddle".to_owned(),
            bundle_id: None,
            public_key: "paddle_key".to_owned(),
            credentials,
            secrets,
            secret_hints,
            created_at: at(),
        }
    }

    /// A gateway that keeps the requests and answers one recorded product page.
    struct Fake {
        requests: Mutex<Vec<PaddleRequest>>,
        answers: Mutex<Vec<Result<PaddleResponse, String>>>,
    }

    impl Fake {
        fn answering(answer: PaddleResponse) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                answers: Mutex::new(vec![Ok(answer)]),
            }
        }
    }

    impl PaddleGateway for Fake {
        fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
            self.requests.lock().unwrap().push(request);
            let answer = self.answers.lock().unwrap().remove(0);
            Box::pin(async move { answer })
        }
    }

    #[tokio::test]
    async fn the_sandbox_key_sends_a_bearer_paddle_request() {
        let fake = Arc::new(Fake::answering(PaddleResponse::json(
            200,
            json!({"data": [{"id": "pro_1", "name": "Pro", "status": "active"}],
                   "meta": {"pagination": {"has_more": false, "next": null}}})
            .to_string(),
        )));
        let state = AppState::new(None, at).with_encryption_key(Some(KEY_A.to_owned()));
        let app = with_store_secrets(
            &state,
            app(
                json!({}),
                json!({"paddle_api_key": "pdl_sdbx_apikey_…abcd"}),
                Some(sealed("sealed_app_secrets")),
            ),
        )
        .expect("opens the sealed key");
        let gateway: Arc<dyn PaddleGateway> = fake.clone();
        let reader = PaddleReader::for_app(&app, &gateway).expect("a usable key");
        assert_eq!(reader.env(), PaddleEnv::Sandbox);
        let listed = reader.products().await.expect("a page");
        assert_eq!(listed.data.len(), 1);

        let requests = fake.requests.lock().unwrap();
        assert_eq!(
            requests[0].url,
            "https://sandbox-api.paddle.com/products?per_page=200&status=active&include=prices"
        );
        assert_eq!(
            requests[0].api_key,
            concat!(
                "pdl_sdbx_",
                "apikey_01234567890123456789012345_0123456789012345678901_abc"
            )
        );
    }

    #[test]
    fn a_hint_without_a_value_is_sealed_and_no_hint_is_no_key() {
        let fake = Arc::new(Fake::answering(PaddleResponse::empty(200)));
        let gateway: Arc<dyn PaddleGateway> = fake;
        assert_eq!(
            PaddleReader::for_app(
                &app(json!({}), json!({"paddle_api_key": "set"}), None),
                &gateway
            )
            .err(),
            Some(PaddleFailure::Sealed)
        );
        assert_eq!(
            PaddleReader::for_app(&app(json!({}), json!({}), None), &gateway).err(),
            Some(PaddleFailure::NoKey(missing_key_message()))
        );
    }

    #[test]
    fn a_legacy_key_follows_the_sandbox_flag() {
        let fake = Arc::new(Fake::answering(PaddleResponse::empty(200)));
        let gateway: Arc<dyn PaddleGateway> = fake;
        let legacy = app(
            json!({"paddle_api_key": "abcdefghij", "paddle_is_sandbox": true}),
            json!({}),
            None,
        );
        assert_eq!(
            PaddleReader::for_app(&legacy, &gateway)
                .expect("a key")
                .env(),
            PaddleEnv::Sandbox
        );
        let live = app(json!({"paddle_api_key": "abcdefghij"}), json!({}), None);
        assert_eq!(
            PaddleReader::for_app(&live, &gateway).expect("a key").env(),
            PaddleEnv::Live
        );
    }
}
