//! Paddle Billing: the developer's own Paddle account over the server-side API key.
//!
//! Ported from `apps/server/src/stores/paddle/`:
//!
//! - [`api`]: the object shapes, request builders, paging, credentials rules and error
//!   classification behind [`api::PaddleTransport`] (`api.ts`), plus the reads the dashboard makes
//!   (`credential-health.ts` `checkPaddle`, `routes/v2/setup.ts` `applyNotificationSettings`,
//!   `services/store-import.ts` `listPaddle`) and the subscription/transaction reads webhooks need;
//! - [`signature`]: `Paddle-Signature` verification (`signature.ts`);
//! - [`map`]: subscriptions and one-time transactions as verified purchases (`map.ts`);
//! - [`sync`]: the event sets, the event route and the app-user rule (`sync.ts`).
//!
//! The webhook route itself is `fr_api::paddle_notifications`; it re-reads through
//! `fr_api::paddle_client` and applies through the receipt pipeline.
//!
//! Everything here is pure: no clock, no network, no database. The HTTP adapter is in
//! [`crate::http::PaddleHttp`].

pub mod api;
pub mod map;
pub mod signature;
pub mod sync;

pub use api::{
    DEFAULT_MAX_PAGES, PADDLE_LIVE, PADDLE_PER_PAGE, PADDLE_SANDBOX, PADDLE_VERSION, PaddleAddress,
    PaddleAdjustment, PaddleAnswer, PaddleApiError, PaddleBillingCycle, PaddleClient, PaddleEnv,
    PaddleErrorKind, PaddleLineItem, PaddleLineTotals, PaddleList, PaddleListed, PaddleMeta,
    PaddleMethod, PaddleMoney, PaddleNotificationSetting, PaddlePagination, PaddlePayment,
    PaddlePeriod, PaddlePrice, PaddleProduct, PaddleRequest, PaddleResponse, PaddleScheduledChange,
    PaddleScope, PaddleSubscription, PaddleSubscriptionItem, PaddleTransaction,
    PaddleTransactionDetails, PaddleTransactionItem, PaddleTransactionTotals, PaddleTransport,
    PaddleTrialDates, api_url, classify_error, get_request, is_client_token, is_legacy_key,
    missing_key_message, next_page_path, paddle_env_of, paddle_key_of, patch_request, post_request,
};
pub use map::{
    Catalog, MapContext, MapError, OneTimeContext, PADDLE_GRACE_DAYS, StoredChain, StoredPeriod,
    cycle_duration, date, is_period_payment, map_one_time, map_subscription, merge_snapshot,
    product_id_of_price, transaction_price,
};
pub use signature::{
    PADDLE_TOLERANCE_SECONDS, PaddleSignatureError, paddle_signature, sign_paddle_payload,
    verify_paddle_signature,
};
pub use sync::{
    ADJUSTMENT_EVENTS, EventRoute, PaddleEvent, SUBSCRIPTION_EVENTS, SyncResult, SyncStatus,
    TRANSACTION_EVENTS, adjustment_of, app_user_id_for, custom_data, is_simulated, object_id,
    paddle_events, parse_event, route_event, tracks_new_purchases,
};
