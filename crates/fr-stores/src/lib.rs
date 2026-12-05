//! `fr-stores`: store integrations (Apple, Google, Stripe, Paddle, Amazon, Roku, Galaxy, Test Store).
//!
//! Pure protocol code lives here — signatures, JWS/JWT verification, payload mapping — with the HTTP
//! calls kept behind traits so the same code runs in a Worker and in the self-host binary.
//!
//! Blocks: the Stripe store — webhook signatures, subscription/Checkout mapping, notification and
//! Connect decisions, and the API request builders (`apps/server/src/stores/stripe/`) — App Store
//! JWS verification, transaction mapping, notifications and Server API
//! (`apps/server/src/stores/apple/`), Google Play notification payloads, purchase mapping and
//! Developer API shapes (`apps/server/src/stores/google/`), and the Paddle Billing client, webhook
//! signatures and purchase mapping (`apps/server/src/stores/paddle/`).

#![forbid(unsafe_code)]

pub mod amazon;
pub mod apple;
pub mod archive;
pub mod galaxy;
pub mod google;
pub mod google_oidc;
pub mod http;
pub mod paddle;
pub mod roku_push;
pub mod stripe;

pub use apple::{
    AppStoreServerApi, AppleApiError, AppleEnv, AppleJwsError, AppleJwsOptions, AppleRenewalInfo,
    AppleTransaction, NotificationAction, NotificationPayload, VerifiedPurchase,
    VerifiedSubscription, looks_like_jws, verify_apple_jws,
};
#[cfg(not(target_arch = "wasm32"))]
pub use archive::ReqwestS3Transport;
pub use archive::{
    S3Config, S3Error, S3Future, S3Request, S3Response, S3Store, S3Transport, s3_config_from_env,
};
pub use google::{DeveloperNotification, decode_pubsub_data, notification_type};
pub use google_oidc::{GoogleTokenError, Jwks, PubSubClaims, verify_pubsub_token};
pub use stripe::{
    StripeApiError, StripeErrorKind, StripeEvent, StripeRequest, StripeResponse,
    StripeSignatureError, StripeTransport, sign_stripe_payload, stripe_signature,
    verify_stripe_signature,
};
