//! `fr-core`: the pure domain of FullRevenue, ported from `packages/core`.
//!
//! Rules: no I/O, no clock, no randomness, no environment. Everything here is a function of its inputs,
//! exactly like the TypeScript core, so the same fixtures run against both implementations.

#![forbid(unsafe_code)]

pub mod commission;
pub mod customer_info;
pub mod dates;
pub mod entitlements;
pub mod events;
pub mod ids;
pub mod js;
pub mod storekit;
pub mod tax;
pub mod types;
pub mod wire_str;

pub use commission::{CommissionSettings, CommissionTx, commission_rate, commission_rates};
pub use customer_info::build_customer_info;
pub use dates::{IsoMs, RcDate, format_iso_ms, format_rc, rc_date};
pub use entitlements::{compute_entitlements, is_active, will_renew};
pub use events::{
    CancelReason, DerivedEvent, EVENT_TYPES, EventType, ExpirationReason, FUNNEL_WEBHOOK_TYPES,
    FromProduct, NEVER_SENT_EVENT_TYPES, OPT_IN_EVENT_TYPES, PAYWALL_WEBHOOK_TYPES,
    cancel_reason_of, diff_non_subscription, diff_subscription, expiration_reason_of,
    is_never_sent_event_type, is_opt_in_event_type, webhook_store,
};
pub use js::js_round;
pub use storekit::{
    STOREKIT_MAX_PRODUCTS, StoreKitConfig, StoreKitGroup, StoreKitIntroOffer, StoreKitOfferMode,
    StoreKitParseError, StoreKitProduct, StoreKitProductType, parse_store_kit_config,
};
pub use tax::estimated_tax_share;
pub use types::*;
