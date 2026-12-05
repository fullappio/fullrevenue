//! Galaxy Store: the Samsung server APIs and the purchase mapping.
//!
//! Ported from `apps/server/src/stores/galaxy/`:
//!
//! - [`api`]: the receipt API, the Developer API (access token, subscriptions, subscription
//!   actions, items) and Samsung's date and error classification, behind the
//!   [`api::GalaxyTransport`] seam (`api.ts`);
//! - [`map`]: a Samsung receipt plus its subscription state → the verified purchase the pipeline
//!   stores (`map.ts`, `countries.ts`).
//!
//! Everything here is pure: no clock of its own, no network, no database, so the same code runs in
//! a Worker, in the self-host binary and in tests with a fake transport.

pub mod api;
pub mod isn;
pub mod map;

/// The purchase types the pipeline consumes are shared with the App Store mapper.
pub use crate::apple::map::{VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};

pub use api::{
    ACCESS_TOKEN_LIFETIME_SECONDS, GalaxyAction, GalaxyApi, GalaxyApiError, GalaxyCredentials,
    GalaxyErrorKind, GalaxyItem, GalaxyItemPrice, GalaxyPrice, GalaxyPriceChange, GalaxyReceipt,
    GalaxyRequest, GalaxyResponse, GalaxySubscription, GalaxyTokenCache, GalaxyTransport,
    SAMSUNG_DEVAPI, SAMSUNG_RECEIPT, access_token_assertion, credentials_of, has_service_account,
    samsung_date,
};
pub use isn::{
    CLOCK_TOLERANCE_SECONDS, GalaxyNotification, GalaxyNotificationError, SAMSUNG_ISSUER,
    read_galaxy_notification,
};
pub use map::{
    MapContext, Posted, alpha2_of, is_subscription_receipt, is_test_receipt, map_item,
    map_purchase, map_subscription,
};
