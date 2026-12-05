//! Amazon Appstore Receipt Verification Service (RVS) v1.0.
//!
//! Ported from `apps/server/src/stores/amazon/api.ts`:
//!
//! - production `https://appstore-sdk.amazon.com/version/1.0/verifyReceiptId/developer/{secret}/user/{userId}/receiptId/{receiptId}`,
//!   sandbox under `/sandbox` (the RVS cloud sandbox the App Tester posts to);
//! - Amazon's status codes: 200 ok, 400 the receipt does not exist, 410 no longer valid
//!   (cancelled), 496 the shared key is wrong, 497 the Amazon user id is unknown, 429/5xx try later;
//! - production first, then the sandbox for a receipt production does not know — that second lookup
//!   is what makes an App Tester purchase work.
//!
//! Every call is built here as a plain [`RvsRequest`] and handed to an [`AmazonTransport`], so the
//! Worker (`worker::Fetch`) and the self-host binary (`reqwest`) differ only in that adapter and
//! tests use a fake with no network. The shared key is part of the URL, exactly as Amazon's API
//! requires: errors never repeat it (the TypeScript never returns a fetch error's text either).

use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The RVS host.
pub const RVS_ORIGIN: &str = "https://appstore-sdk.amazon.com";

/// Which RVS endpoint a lookup goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmazonEnv {
    Production,
    Sandbox,
}

impl AmazonEnv {
    /// The path segment the sandbox adds, empty for production.
    pub fn segment(self) -> &'static str {
        match self {
            Self::Production => "",
            Self::Sandbox => "/sandbox",
        }
    }
}

/// An RVS promotion entry (`promotions`), only the two fields the mapping reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AmazonPromotion {
    pub promotion_type: Option<String>,
    pub promotion_status: Option<String>,
}

/// An RVS receipt. Dates are epoch milliseconds; Amazon may add fields, which are ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AmazonReceipt {
    pub receipt_id: Option<String>,
    pub product_id: Option<String>,
    /// `SUBSCRIPTION`, `CONSUMABLE`, `ENTITLED` (Amazon adds more).
    pub product_type: Option<String>,
    pub purchase_date: Option<f64>,
    pub renewal_date: Option<f64>,
    pub cancel_date: Option<f64>,
    /// `null` not cancelled, 0 unavailable, 1 customer, 2 Amazon (system).
    pub cancel_reason: Option<f64>,
    pub auto_renewing: Option<bool>,
    pub free_trial_end_date: Option<f64>,
    pub grace_period_end_date: Option<f64>,
    pub deferred_date: Option<f64>,
    pub deferred_sku: Option<String>,
    pub term: Option<String>,
    pub term_sku: Option<String>,
    pub test_transaction: Option<bool>,
    pub beta_product: Option<bool>,
    pub country_code: Option<String>,
    pub quantity: Option<f64>,
    pub parent_product_id: Option<String>,
    pub promotions: Option<Vec<AmazonPromotion>>,
    pub fulfillment_date: Option<f64>,
    pub fulfillment_result: Option<String>,
}

/// Why an RVS call failed: the receipt is bad (never retry), the shared key is wrong, or Amazon is
/// unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmazonErrorKind {
    InvalidReceipt,
    Cancelled,
    Credentials,
    Transient,
}

impl AmazonErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidReceipt => "invalid_receipt",
            Self::Cancelled => "cancelled",
            Self::Credentials => "credentials",
            Self::Transient => "transient",
        }
    }
}

/// An RVS failure with Amazon's status (`0` when the request never completed).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AmazonApiError {
    pub kind: AmazonErrorKind,
    pub message: String,
    pub status: u16,
}

impl AmazonApiError {
    pub fn new(kind: AmazonErrorKind, message: impl Into<String>, status: u16) -> Self {
        Self {
            kind,
            message: message.into(),
            status,
        }
    }

    /// The TypeScript's `RCError` for an Amazon app with no shared key (`AmazonRvsClient.verify`).
    pub fn missing_shared_secret() -> Self {
        Self::new(
            AmazonErrorKind::Credentials,
            "This Amazon app has no shared key yet. Add it in the app's settings (Developer Console → Settings → Identity → Shared Key).",
            0,
        )
    }
}

/// One RVS lookup: a plain GET, no body, no headers beyond `accept`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RvsRequest {
    pub url: String,
}

impl RvsRequest {
    pub fn method(&self) -> &'static str {
        "GET"
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        vec![("accept".to_owned(), "application/json".to_owned())]
    }
}

/// RVS's answer, body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RvsResponse {
    pub status: u16,
    pub body: String,
}

/// The HTTP seam a deployment implements (`worker::Fetch`, `reqwest`, or a test fake).
pub trait AmazonTransport {
    fn send(&self, request: RvsRequest)
    -> impl Future<Output = Result<RvsResponse, String>> + Send;
}

/// `sharedSecretOf`: `credentials.shared_secret`, trimmed, when it is a non-empty string.
pub fn shared_secret_of(credentials: &Value) -> Option<&str> {
    credentials
        .get("shared_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
}

/// `encodeURIComponent`: everything but `A-Za-z0-9-_.!~*'()` percent-encoded, uppercase hex.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The RVS receipt and whether the sandbox answered it.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedReceipt {
    pub receipt: AmazonReceipt,
    pub sandbox: bool,
}

/// The RVS client over an injected transport.
#[derive(Debug, Clone)]
pub struct AmazonRvs<T> {
    transport: T,
}

impl<T> AmazonRvs<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The URL of one lookup, with the shared key in the path exactly as Amazon's API takes it.
    pub fn url(env: AmazonEnv, secret: &str, user_id: &str, receipt_id: &str) -> String {
        format!(
            "{RVS_ORIGIN}{}/version/1.0/verifyReceiptId/developer/{}/user/{}/receiptId/{}",
            env.segment(),
            encode_uri_component(secret),
            encode_uri_component(user_id),
            encode_uri_component(receipt_id)
        )
    }
}

impl<T: AmazonTransport> AmazonRvs<T> {
    /// One RVS call whose status is not a failure, classified the way the TypeScript classifies
    /// Amazon's statuses.
    async fn response(
        &self,
        env: AmazonEnv,
        secret: &str,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<RvsResponse, AmazonApiError> {
        let request = RvsRequest {
            url: Self::url(env, secret, user_id, receipt_id),
        };
        let response = self.transport.send(request).await.map_err(|_| {
            // Never the transport's text as is: a fetch error can quote the URL, which holds the
            // shared key.
            AmazonApiError::new(
                AmazonErrorKind::Transient,
                "Amazon's Receipt Verification Service could not be reached",
                0,
            )
        })?;
        match response.status {
            200 => Ok(response),
            400 => Err(AmazonApiError::new(
                AmazonErrorKind::InvalidReceipt,
                "Amazon does not know this receipt id.",
                400,
            )),
            410 => Err(AmazonApiError::new(
                AmazonErrorKind::Cancelled,
                "Amazon says this receipt is no longer valid (cancelled).",
                410,
            )),
            496 => Err(AmazonApiError::new(
                AmazonErrorKind::Credentials,
                "Amazon rejected the shared key (RVS 496). Copy the Shared Key from Developer Console → Settings → Identity again.",
                496,
            )),
            497 => Err(AmazonApiError::new(
                AmazonErrorKind::InvalidReceipt,
                "Amazon does not know this Amazon user id (RVS 497).",
                497,
            )),
            status => Err(AmazonApiError::new(
                AmazonErrorKind::Transient,
                format!("Amazon's Receipt Verification Service answered {status}"),
                status,
            )),
        }
    }

    /// One RVS call, parsed as a receipt.
    pub async fn verify_in(
        &self,
        env: AmazonEnv,
        secret: &str,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<AmazonReceipt, AmazonApiError> {
        let response = self.response(env, secret, user_id, receipt_id).await?;
        serde_json::from_str::<AmazonReceipt>(&response.body)
            .ok()
            .filter(|receipt| receipt.product_id.is_some())
            .ok_or_else(|| {
                AmazonApiError::new(
                    AmazonErrorKind::Transient,
                    "Amazon's Receipt Verification Service answered without a receipt",
                    200,
                )
            })
    }

    /// One RVS call, as the JSON Amazon sent (the SDK's receipt-data route answers it unchanged).
    pub async fn verify_value_in(
        &self,
        env: AmazonEnv,
        secret: &str,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<Value, AmazonApiError> {
        let response = self.response(env, secret, user_id, receipt_id).await?;
        let value: Option<Value> = serde_json::from_str(&response.body).ok();
        value
            .filter(|value| value.get("productId").is_some_and(Value::is_string))
            .ok_or_else(|| {
                AmazonApiError::new(
                    AmazonErrorKind::Transient,
                    "Amazon's Receipt Verification Service answered without a receipt",
                    200,
                )
            })
    }

    /// Production first; a receipt production does not know is looked up in the RVS cloud sandbox.
    pub async fn verify_with_secret(
        &self,
        secret: &str,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<VerifiedReceipt, AmazonApiError> {
        match self
            .verify_in(AmazonEnv::Production, secret, user_id, receipt_id)
            .await
        {
            Ok(receipt) => {
                return Ok(VerifiedReceipt {
                    receipt,
                    sandbox: false,
                });
            }
            Err(error) if error.kind == AmazonErrorKind::InvalidReceipt && error.status == 400 => {}
            Err(error) => return Err(error),
        }
        let receipt = self
            .verify_in(AmazonEnv::Sandbox, secret, user_id, receipt_id)
            .await?;
        Ok(VerifiedReceipt {
            receipt,
            sandbox: true,
        })
    }

    /// `verify` for the receipt-data route: the JSON Amazon answered, production first then the
    /// sandbox.
    pub async fn value_with_secret(
        &self,
        secret: &str,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<(Value, bool), AmazonApiError> {
        match self
            .verify_value_in(AmazonEnv::Production, secret, user_id, receipt_id)
            .await
        {
            Ok(value) => return Ok((value, false)),
            Err(error) if error.kind == AmazonErrorKind::InvalidReceipt && error.status == 400 => {}
            Err(error) => return Err(error),
        }
        let value = self
            .verify_value_in(AmazonEnv::Sandbox, secret, user_id, receipt_id)
            .await?;
        Ok((value, true))
    }

    /// `verify`: the shared key comes from the app's opened credentials.
    pub async fn verify(
        &self,
        credentials: &Value,
        user_id: &str,
        receipt_id: &str,
    ) -> Result<VerifiedReceipt, AmazonApiError> {
        let secret = shared_secret_of(credentials)
            .ok_or_else(AmazonApiError::missing_shared_secret)?
            .to_owned();
        self.verify_with_secret(&secret, user_id, receipt_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_percent_encodes_the_secret_and_ids_like_javascript() {
        assert_eq!(
            AmazonRvs::<()>::url(AmazonEnv::Production, "a b+c/d", "amzn1.abc", "receipt/1"),
            "https://appstore-sdk.amazon.com/version/1.0/verifyReceiptId/developer/a%20b%2Bc%2Fd/user/amzn1.abc/receiptId/receipt%2F1"
        );
        assert_eq!(
            AmazonRvs::<()>::url(AmazonEnv::Sandbox, "k", "u", "r"),
            "https://appstore-sdk.amazon.com/sandbox/version/1.0/verifyReceiptId/developer/k/user/u/receiptId/r"
        );
    }

    #[test]
    fn the_shared_secret_is_read_from_the_opened_credentials() {
        assert_eq!(
            shared_secret_of(&serde_json::json!({"shared_secret": " k "})),
            Some("k")
        );
        assert_eq!(
            shared_secret_of(&serde_json::json!({"shared_secret": "  "})),
            None
        );
        assert_eq!(shared_secret_of(&serde_json::json!({})), None);
    }
}
