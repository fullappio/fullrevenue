//! Google Play: real-time developer notifications, purchase mapping and the Developer API shapes.
//!
//! Ported from `apps/server/src/stores/google/`:
//!
//! - `notifications`: the Pub/Sub payload and Google's notification types (`notifications.ts`);
//! - [`map`]: `SubscriptionPurchaseV2` / `ProductPurchase` → the verified purchase the pipeline
//!   stores, with period types, offers, prices and the subscription state decisions (`map.ts`);
//! - [`api`]: the Play Developer API request and response types, URLs and JSON bodies, behind the
//!   [`api::PlayTransport`] seam (`api.ts`);
//! - [`sync`]: the decisions `syncSubscription`, `syncOneTime` and `applyVoided` take from a
//!   verified payload, with the database lookups passed in (`sync.ts`).
//!
//! Everything here is pure: no clock, no network, no database, so the same code runs in a Worker,
//! in the self-host binary and in tests.

pub mod api;
pub mod map;
mod notifications;
pub mod sync;

#[cfg(test)]
mod test_support;

pub use api::{
    GoogleApiError, GoogleErrorKind, PlayApi, PlayAuth, PlayRequest, PlayResponse, PlayTransport,
};
pub use map::{
    Catalog, CatalogMap, Offer, Posted, PurchaseKind, Reported, VerifiedOneTime, VerifiedPurchase,
    VerifiedSubscription,
};
pub use notifications::{
    DeveloperNotification, OneTimeProductNotification, SubscriptionNotification, TestNotification,
    VoidedPurchaseNotification, decode_pubsub_data, notification_type,
};
pub use sync::{
    AdoptChain, OneTimeDisposition, OneTimePlan, OneTimeSync, OneTimeSyncOptions,
    SubscriptionDisposition, SubscriptionPlan, SubscriptionSync, SubscriptionSyncOptions,
    SyncError, SyncResult, SyncStatus, VoidedSync, merge_with_stored, refund_one_time,
    sync_one_time, sync_subscription, voided_sync,
};
