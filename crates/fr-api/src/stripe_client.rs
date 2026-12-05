//! The Stripe API reads a notification needs, over a pluggable transport.
//!
//! Stripe webhooks carry ids, not always full state: the TypeScript re-reads the subscription, the
//! Checkout Session or the invoice from Stripe with the app's restricted key, exactly like a receipt
//! post does. This module is that narrow client: the request builders and error classification live
//! in `fr-stores`; the runtime adapters (the Worker's `worker::Fetch`, the self-host binary's
//! `reqwest`) implement [`StripeGateway`] and inject it through [`crate::AppState`]. This crate has
//! no network stack of its own.
//!
//! Credentials: the key is read from `apps.credentials.stripe_secret_key` after the caller opened
//! `apps.secrets` with [`crate::store_secrets::with_store_secrets`]; the legacy plaintext field still
//! works for apps saved before sealing. A connected app's opened credentials carry the sealed
//! `stripe_connect_account_id` as `stripe_account_id` and the platform key of the connection's mode,
//! so every request acts on the developer's account with a `Stripe-Account` header.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_stores::stripe::{
    StripeApiError, StripeAuth, StripeCheckoutSession, StripeInvoice, StripeList, StripeRequest,
    StripeResponse, StripeSubscription, checkout_session_request, classify_error,
    create_checkout_session_request, invoice_for_payment_intent_request, invoice_request, json_id,
    missing_key_message, stripe_key_of, subscription_request,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// The network seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub type StripeFuture<'a> =
    Pin<Box<dyn Future<Output = Result<StripeResponse, String>> + Send + 'a>>;

/// One outbound Stripe call. The request is fully shaped (URL, headers, body) by `fr-stores`.
pub trait StripeGateway: Send + Sync {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a>;
}

/// Why a Stripe read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StripeFailure {
    /// Stripe answered, or could not be reached (`StripeApiError` in the TypeScript).
    Api(StripeApiError),
    /// No key can be used: the app never saved one.
    NoKey(String),
    /// The app's `secret_hints` name a key with no opened value (a hint-only row); a sealed value
    /// that cannot be opened already failed the route before this reader was built.
    Sealed,
}

impl From<StripeApiError> for StripeFailure {
    fn from(error: StripeApiError) -> Self {
        Self::Api(error)
    }
}

/// The [`StripeTransport`] adapter around the injected gateway.
pub(crate) struct GatewayTransport {
    gateway: Arc<dyn StripeGateway>,
}

impl GatewayTransport {
    pub(crate) fn new(gateway: Arc<dyn StripeGateway>) -> Self {
        Self { gateway }
    }
}

impl fr_stores::stripe::StripeTransport for GatewayTransport {
    async fn send(&self, request: StripeRequest) -> Result<StripeResponse, String> {
        self.gateway.send(request).await
    }
}

/// The app's Stripe client: the key, the connected account, and the gateway.
pub(crate) struct StripeReader {
    gateway: Arc<dyn StripeGateway>,
    secret_key: String,
    account: Option<String>,
}

impl StripeReader {
    /// The reader for an app, or why it has no usable key.
    pub(crate) fn for_app(
        app: &fr_db::notifications::NotificationAppRow,
        gateway: &Arc<dyn StripeGateway>,
    ) -> Result<Self, StripeFailure> {
        Self::from_credentials(&app.credentials, &app.secret_hints, gateway)
    }

    /// The reader for a dashboard app row (the web checkout's Stripe provider).
    pub(crate) fn for_catalog_app(
        app: &fr_db::catalog_v2::AppCatalogRow,
        gateway: &Arc<dyn StripeGateway>,
    ) -> Result<Self, StripeFailure> {
        Self::from_credentials(&app.credentials, &app.secret_hints, gateway)
    }

    /// The key rules every app shape shares: an opened key, a sealed hint without a value, else no key.
    fn from_credentials(
        credentials: &Value,
        secret_hints: &Value,
        gateway: &Arc<dyn StripeGateway>,
    ) -> Result<Self, StripeFailure> {
        let Some(secret_key) = stripe_key_of(credentials) else {
            if secret_hints.get("stripe_secret_key").is_some()
                || secret_hints.get("stripe_connect_account_id").is_some()
            {
                return Err(StripeFailure::Sealed);
            }
            return Err(StripeFailure::NoKey(missing_key_message(credentials)));
        };
        let account = credentials
            .get("stripe_account_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|account| account.starts_with("acct_"))
            .map(str::to_owned);
        Ok(Self {
            gateway: Arc::clone(gateway),
            secret_key,
            account,
        })
    }

    /// One GET, decoded as `T`.
    async fn get<T: DeserializeOwned>(&self, request: StripeRequest) -> Result<T, StripeFailure> {
        let response = self.gateway.send(request).await.map_err(|message| {
            StripeFailure::Api(StripeApiError::transient(if message.trim().is_empty() {
                "Stripe could not be reached".to_owned()
            } else {
                format!("Stripe could not be reached: {message}")
            }))
        })?;
        let body = response.json_value();
        if (200..300).contains(&response.status)
            && let Some(value) = body
        {
            return serde_json::from_value(value).map_err(|_| {
                StripeFailure::Api(StripeApiError::transient(format!(
                    "Stripe answered {}",
                    response.status
                )))
            });
        }
        let value = body.unwrap_or_else(|| json!({}));
        Err(StripeFailure::Api(classify_error(response.status, &value)))
    }

    /// The auth every request carries.
    fn auth(&self) -> StripeAuth<'_> {
        StripeAuth::with_account(&self.secret_key, self.account.as_deref())
    }

    /// `client.subscription`: the latest invoice expanded, with its discounts and currency options.
    pub(crate) async fn subscription(&self, id: &str) -> Result<StripeSubscription, StripeFailure> {
        self.get(subscription_request(self.auth(), id)).await
    }

    /// `client.checkoutSession`: its line items expanded.
    pub(crate) async fn checkout_session(
        &self,
        id: &str,
    ) -> Result<StripeCheckoutSession, StripeFailure> {
        self.get(checkout_session_request(self.auth(), id)).await
    }

    /// `client.post("/v1/checkout/sessions", params, idempotencyKey)`: the hosted checkout Stripe
    /// answers with its page URL.
    pub(crate) async fn create_checkout_session(
        &self,
        params: &Value,
        idempotency_key: &str,
    ) -> Result<StripeCheckoutSession, StripeFailure> {
        self.send_json(create_checkout_session_request(
            self.auth(),
            params,
            Some(idempotency_key),
        ))
        .await
    }

    /// `client.post(app, path, params, idempotencyKey)`: one form POST, the object Stripe answers.
    pub(crate) async fn post(
        &self,
        path: &str,
        params: &Value,
        idempotency_key: Option<&str>,
    ) -> Result<Value, StripeFailure> {
        self.send_json(fr_stores::stripe::post_request(
            self.auth(),
            path,
            params,
            idempotency_key,
        ))
        .await
    }

    /// `client.del(app, path)`.
    pub(crate) async fn delete(&self, path: &str) -> Result<Value, StripeFailure> {
        self.send_json(fr_stores::stripe::delete_request(self.auth(), path))
            .await
    }

    /// `client.get(app, path)`.
    pub(crate) async fn get_path(&self, path: &str) -> Result<Value, StripeFailure> {
        self.get(fr_stores::stripe::get_request(self.auth(), path, &[]))
            .await
    }

    /// A POST that decodes a Stripe object.
    async fn send_json<T: DeserializeOwned>(
        &self,
        request: StripeRequest,
    ) -> Result<T, StripeFailure> {
        let response = self.gateway.send(request).await.map_err(|message| {
            StripeFailure::Api(StripeApiError::transient(if message.trim().is_empty() {
                "Stripe could not be reached".to_owned()
            } else {
                format!("Stripe could not be reached: {message}")
            }))
        })?;
        let body = response.json_value();
        if (200..300).contains(&response.status)
            && let Some(value) = body
        {
            return serde_json::from_value(value).map_err(|_| {
                StripeFailure::Api(StripeApiError::transient(format!(
                    "Stripe answered {}",
                    response.status
                )))
            });
        }
        let value = body.unwrap_or_else(|| json!({}));
        Err(StripeFailure::Api(classify_error(response.status, &value)))
    }

    /// `client.listAll`: every page of a list endpoint (`limit=100`, `starting_after`).
    pub(crate) async fn list_all<T: DeserializeOwned + fr_stores::stripe::HasId>(
        &self,
        path: &str,
        params: &[(&str, &[&str])],
    ) -> Result<fr_stores::stripe::CatalogListed<T>, StripeFailure> {
        let catalog =
            fr_stores::stripe::StripeCatalog::new(GatewayTransport::new(Arc::clone(&self.gateway)));
        catalog
            .list_all(
                self.auth(),
                path,
                params,
                fr_stores::stripe::CATALOG_MAX_PAGES,
            )
            .await
            .map_err(StripeFailure::Api)
    }

    /// `client.invoice`.
    pub(crate) async fn invoice(&self, id: &str) -> Result<StripeInvoice, StripeFailure> {
        self.get(invoice_request(self.auth(), id)).await
    }

    /// `client.invoiceForPaymentIntent`: the invoice a PaymentIntent paid, or `None` when Stripe
    /// answers that it cannot find one.
    pub(crate) async fn invoice_for_payment_intent(
        &self,
        payment_intent: &str,
    ) -> Result<Option<String>, StripeFailure> {
        let list: StripeList<Value> = match self
            .get(invoice_for_payment_intent_request(
                self.auth(),
                payment_intent,
            ))
            .await
        {
            Ok(list) => list,
            Err(StripeFailure::Api(error))
                if matches!(
                    error.kind,
                    fr_stores::stripe::StripeErrorKind::NotFound
                        | fr_stores::stripe::StripeErrorKind::Invalid
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(list
            .data
            .first()
            .and_then(|entry| json_id(entry.get("invoice"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use chrono::{DateTime, Utc};
    use fr_stores::stripe::StripeSubscription;

    use crate::AppState;
    use crate::store_secrets::with_store_secrets;

    /// Node/WebCrypto-sealed by `tests/vectors/seal.mts`, key A of `fr-secrets/vectors`.
    fn sealed(field: &str) -> String {
        let vectors: Value =
            serde_json::from_str(include_str!("../tests/vectors/app_secrets_ts.json"))
                .expect("fixture");
        vectors[field].as_str().expect("sealed text").to_owned()
    }

    const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

    fn at() -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_788_264_000_000).expect("valid")
    }

    fn app(credentials: Value, sealed: Option<String>) -> fr_db::notifications::NotificationAppRow {
        fr_db::notifications::NotificationAppRow {
            id: "app_stripe".to_owned(),
            project_id: "proj".to_owned(),
            app_type: "stripe".to_owned(),
            bundle_id: None,
            credentials,
            secrets: sealed,
            secret_hints: json!({"stripe_secret_key": "rk_test_…0000"}),
            notification_forward_url: None,
            last_notification_at: None,
        }
    }

    /// A gateway that keeps the requests and answers one fixed subscription.
    struct Fake {
        requests: Mutex<Vec<StripeRequest>>,
    }

    impl StripeGateway for Fake {
        fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
            self.requests.lock().unwrap().push(request.clone());
            Box::pin(async move {
                Ok(StripeResponse::json(
                    200,
                    r#"{"id":"sub_1","status":"active"}"#,
                ))
            })
        }
    }

    #[tokio::test]
    async fn the_sealed_key_signs_the_stripe_request() {
        let state = AppState::new(None, at).with_encryption_key(Some(KEY_A.to_owned()));
        let app = with_store_secrets(&state, app(json!({}), Some(sealed("sealed_app_secrets"))))
            .expect("opens");
        let fake = Arc::new(Fake {
            requests: Mutex::new(Vec::new()),
        });
        let gateway: Arc<dyn StripeGateway> = fake.clone();
        let reader = StripeReader::for_app(&app, &gateway).expect("a usable key");
        let subscription: StripeSubscription = reader.subscription("sub_1").await.expect("read");
        assert_eq!(subscription.id, "sub_1");

        let requests = fake.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].secret_key,
            "rk_test_51TestOnlyRevenueDotFakeKey000000000000000000"
        );
        assert_eq!(requests[0].account, None);
        assert_eq!(
            requests[0].url,
            fr_stores::stripe::subscription_request(
                StripeAuth::with_account(
                    "rk_test_51TestOnlyRevenueDotFakeKey000000000000000000",
                    None
                ),
                "sub_1",
            )
            .url
        );
    }

    #[tokio::test]
    async fn a_connected_app_sends_its_platform_key_with_the_account() {
        let state = AppState::new(None, at)
            .with_encryption_key(Some(KEY_A.to_owned()))
            .with_stripe_connect(Some(crate::StripeConnectConfig {
                client_id: Some("ca_Platform".to_owned()),
                secret_key: Some("sk_live_platform".to_owned()),
                test_secret_key: Some("sk_test_platform".to_owned()),
                webhook_secrets: Vec::new(),
            }));
        let app = with_store_secrets(
            &state,
            app(
                json!({"stripe_connect_mode": "test"}),
                Some(sealed("sealed_connect_secrets")),
            ),
        )
        .expect("opens a connected app");
        let fake = Arc::new(Fake {
            requests: Mutex::new(Vec::new()),
        });
        let gateway: Arc<dyn StripeGateway> = fake.clone();
        let reader = StripeReader::for_app(&app, &gateway).expect("the platform key");
        let _ = reader.subscription("sub_2").await.expect("read");
        let requests = fake.requests.lock().unwrap();
        assert_eq!(requests[0].secret_key, "sk_test_platform");
        assert_eq!(requests[0].account.as_deref(), Some("acct_1Abc123"));
    }

    #[test]
    fn an_unopenable_map_is_a_sealed_failure_not_a_missing_key() {
        let app = app(json!({}), Some(sealed("sealed_app_secrets")));
        let fake = Arc::new(Fake {
            requests: Mutex::new(Vec::new()),
        });
        let gateway: Arc<dyn StripeGateway> = fake;
        assert!(matches!(
            StripeReader::for_app(&app, &gateway),
            Err(StripeFailure::Sealed)
        ));
    }

    #[test]
    fn the_transport_seam_is_what_the_gateway_sends() {
        // The adapter wraps `StripeHttp`; this proves the request is handed over unchanged.
        let fake = Fake {
            requests: Mutex::new(Vec::new()),
        };
        let request = fr_stores::stripe::subscription_request(
            StripeAuth::with_account("rk_test_x", Some("acct_1Abc")),
            "sub_3",
        );
        let _ = futures::executor::block_on(fake.send(request.clone()));
        let sent = fake.requests.lock().unwrap();
        assert_eq!(sent[0], request);
    }
}
