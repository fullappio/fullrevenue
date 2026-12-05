//! Apple App Store: JWS verification, StoreKit 2 purchase mapping, notifications and the App Store
//! Server API.
//!
//! Ported from `apps/server/src/stores/apple/`:
//!
//! - the private `jws` module: verification of the signed transaction, renewal info and
//!   notification payloads (compact ES256 JWS, Apple's certificate chain, Xcode StoreKit testing
//!   roots);
//! - [`map`]: `JWSTransactionDecodedPayload` and `JWSRenewalInfoDecodedPayload` → the verified
//!   purchase the pipeline stores, with period types, offers, prices, countries, sandbox, refunds,
//!   ownership, price-increase consent and app account tokens (`map.ts`);
//! - [`notifications`]: App Store Server Notifications V2, the payloads, the notification type and
//!   subtype, the app checks and the state-change decisions (`notifications.ts`);
//! - [`api`]: the App Store Server API request and response types, URL builders, error vocabulary,
//!   rate-limit handling and the ES256 App Store Connect JWT signer, behind [`api::AppleTransport`]
//!   (`api.ts`);
//! - [`receipt`]: StoreKit 1 app receipts (PKCS#7) and the lenient base64 the SDK posts them in
//!   (`receipt.ts`, `asn1.ts`).
//!
//! The JWS payloads are signed with ES256 by a short-lived App Store certificate. The protected
//! header carries the signing chain (`x5c`): leaf, WWDR intermediate and Apple Root CA - G3.
//! Verification follows Apple's `SignedDataVerifier`:
//!
//! 1. the header must say `alg=ES256` and carry a non-empty `x5c`;
//! 2. a production/test payload has exactly three certificates, and the leaf and intermediate carry
//!    Apple's marker OIDs (`1.2.840.113635.100.6.11.1` and `1.2.840.113635.100.6.2.1`);
//! 3. every certificate is valid at `signedDate` (or at the caller-supplied clock when the payload
//!    has no `signedDate`);
//! 4. each certificate in the chain is signed by the next one, the last one is Apple Root CA - G3
//!    (byte-identical or signed by it), and CAs carry the basic-constraints CA bit;
//! 5. the compact signature verifies with the leaf's P-256 public key.
//!
//! Xcode StoreKit testing payloads (`environment` `Xcode` or `LocalTesting`) are signed by a local
//! certificate that ships with the app, not by Apple. They verify only when the caller passes their
//! root in [`AppleJwsOptions::xcode_roots`].
//!
//! Unlike the TypeScript adapter this module keeps no process-wide chain cache and no mutable test
//! roots: trusted roots and the clock are explicit options, so the same code is deterministic in a
//! Worker, in the self-host binary and in tests.

pub mod api;
pub mod connect;
mod jws;
pub mod map;
pub mod notifications;
pub mod receipt;

pub use api::{
    APPSTORE_AUDIENCE, AppStoreServerApi, AppleApiError, AppleCredentials, AppleEnv,
    AppleErrorKind, AppleMethod, AppleRequest, AppleResponse, AppleTransport,
    ConsumptionDeliveryStatus, ConsumptionRequestV1, ConsumptionRequestV2, ConsumptionVersion,
    Es256Signer, ExtendRenewalRequest, ExtendRenewalResponse, HistoryResponse, LookupOrderResponse,
    MESSAGING_PRODUCTION_HOST, MESSAGING_SANDBOX_HOST, MassExtendRequest, MassExtendResponse,
    MassExtendStatusResponse, NoSleeper, P256Signer, PRODUCTION_HOST,
    RC_INVALID_APPLE_SUBSCRIPTION_KEY, RC_INVALID_RECEIPT, RC_STORE_PROBLEM, RateLimitRetry,
    RcAnswer, RefundHistoryResponse, RefundPreference, RetentionMessage, SANDBOX_HOST, Sleeper,
    StatusesResponse, TransactionInfoResponse, app_store_jwt, apple_credentials,
    consumption_version_of, consumption_version_of_body, extend_renewal_url, history_url,
    lookup_order_url, p256_jwt, refund_history_url, subscription_statuses_url, transaction_url,
};
pub use connect::{
    ASC_HOST, AppStoreConnectApi, AscPrice, CONNECT_TOKEN_LIFETIME_SECONDS, ConnectCredentials,
    ConnectError, ConnectErrorKind, ConnectMethod, ConnectRequest, ConnectResponse,
    ConnectTransport, IapSchedule, Listed as ConnectListed, ListedIncluded, Resource, asc_today,
    connect_credentials, connect_jwt,
};
pub use jws::{AppleJwsError, AppleJwsOptions, looks_like_jws, verify_apple_jws};
pub use map::{
    AUTO_RENEWABLE, AppleRenewalInfo, AppleTransaction, MapError, MapOptions, MapOverrides, Offer,
    PreviousDetection, PurchaseKind, Reported, VerifiedOneTime, VerifiedPurchase,
    VerifiedSubscription, alpha2, billing_plan_of, from_transaction, latest_per_chain, offer_of,
    period_type_of,
};
pub use notifications::{
    ApplyDecision, ApplyPlan, NotificationAction, NotificationError, NotificationPayload,
    NotificationVerifyError, STATE_CHANGES, StoredChain, action_of, check_app,
    decode_signed_payload, detected_at, is_state_change, overrides, plan_application, refund_at,
    verify_notification_body,
};
