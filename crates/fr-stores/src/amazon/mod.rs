//! Amazon Appstore: the Receipt Verification Service client and its purchase mapping.
//!
//! Ported from `apps/server/src/stores/amazon/`:
//!
//! - [`api`]: RVS URLs, receipt types and Amazon's status classification, behind the
//!   [`api::AmazonTransport`] seam (`api.ts`);
//! - [`map`]: an RVS receipt → the verified purchase the pipeline stores (`map.ts`).
//!
//! Everything here is pure: no clock of its own, no network, no database, so the same code runs in
//! a Worker, in the self-host binary and in tests with a fake transport.

pub mod api;
pub mod map;
pub mod sns;

/// The purchase types the pipeline consumes are shared with the App Store mapper.
pub use crate::apple::map::{VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};

pub use api::{
    AmazonApiError, AmazonEnv, AmazonErrorKind, AmazonPromotion, AmazonReceipt, AmazonRvs,
    AmazonTransport, RvsRequest, RvsResponse, VerifiedReceipt, shared_secret_of,
};
pub use map::{
    MapContext, Posted, map_one_time, map_receipt, map_subscription, product_id_of, term_duration,
};
pub use sns::{
    SnsError, SnsMessage, check_envelope, is_sns_host, parse_sns, string_to_sign, verify_sns,
};
