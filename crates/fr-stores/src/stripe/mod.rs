//! Stripe: webhook signatures, subscription and Checkout mapping, notification decisions and the API.
//!
//! Ported from `apps/server/src/stores/stripe/` and the Stripe calls of `services/web/` and
//! `services/billing/`:
//!
//! - [`signature`]: `Stripe-Signature` verification (`signature.ts`);
//! - [`api`]: the API object shapes, request builders, form encoding, error classification and the
//!   Connect OAuth/platform calls, behind [`api::StripeTransport`] (`api.ts`, `services/web/*`,
//!   `services/billing/stripe.ts`, `services/stripe-connect.ts`);
//! - [`map`]: `StripeSubscription`, `StripeInvoice` and `StripeCheckoutSession` → the verified
//!   purchase the pipeline stores, with periods, trials, billing issues, cancellations, refunds,
//!   offers, currency and sandbox mode (`map.ts`);
//! - [`sync`]: the decisions a verified event or receipt token leads to, the stored-row merge and the
//!   refund plan, with the database and network passed in (`sync.ts`, `index.ts`);
//! - [`notifications`]: event parsing, dedupe keys, routing and the answers Stripe retries on
//!   (`notifications.ts`);
//! - [`connect_notifications`]: the platform's Connect endpoint: account and mode routing,
//!   `account.updated`, deauthorization, joined statuses (`connect-notifications.ts`).
//!
//! Everything here is pure: no clock, no network, no database, so the same code runs in a Worker, in
//! the self-host binary and in tests. The HTTP adapter, the Connect platform keys and the database
//! glue are the remaining pieces.

pub mod api;
pub mod catalog;
pub mod connect_notifications;
pub mod map;
pub mod notifications;
pub mod signature;
pub mod sync;

pub use api::{
    BILLING_API_VERSION, CONNECT_HOST, CONNECT_NOTIFICATION_PATH, CONNECT_SCOPE, Expandable, HasId,
    NOTIFICATION_PATH, PromotionTarget, RC_INVALID_RECEIPT, RC_STORE_PROBLEM, RcAnswer, STRIPE_API,
    StripeAccount, StripeAccountLink, StripeAddress, StripeApiError, StripeAuth,
    StripeCancellationDetails, StripeCharge, StripeCheckoutSession, StripeConnectToken,
    StripeCoupon, StripeCouponRef, StripeCurrencyOption, StripeCustomer, StripeCustomerDetails,
    StripeDiscount, StripeDiscountAmount, StripeDiscountSource, StripeErrorKind, StripeEvent,
    StripeEventData, StripeId, StripeInvoice, StripeInvoiceParent, StripeInvoiceStatusTransitions,
    StripeLineItem, StripeLineItems, StripeList, StripeMeterEvent, StripeMethod,
    StripePauseCollection, StripePortalSession, StripePrice, StripeProduct, StripePromotionCode,
    StripePromotionCodeRef, StripeRecurring, StripeRefund, StripeRefundEntry, StripeRefunds,
    StripeRequest, StripeResponse, StripeSubscription, StripeSubscriptionDetails,
    StripeSubscriptionItem, StripeSubscriptionItems, StripeTaxAmount, StripeTransport,
    account_request, api_url, cancel_subscription_request, checkout_session_request,
    classify_error, connect_authorize_url, connect_deauthorize_request, connect_post_request,
    connect_token_request, create_account_link_request, create_account_request,
    create_checkout_session_request, create_coupon_request, create_customer_request,
    create_meter_event_request, create_meter_request, create_portal_session_request,
    create_price_request, create_product_request, create_promotion_code_request,
    create_refund_request, customer_request, delete_coupon_request, delete_request,
    encode_uri_component, expire_checkout_session_request, get_request, id_of,
    invoice_for_payment_intent_request, invoice_request, is_connected, is_test_key, json_id,
    list_open_checkout_sessions_request, list_request, list_subscriptions_request,
    missing_key_message, post_request, price_request, promotion_code_params, stripe_form,
    stripe_key_of, subscription_request, update_promotion_code_request,
};
pub use catalog::{DEFAULT_MAX_PAGES as CATALOG_MAX_PAGES, Listed as CatalogListed, StripeCatalog};
pub use connect_notifications::{
    CONNECT_NOT_SET_UP, CONNECT_TEMPORARY_FAILURE, ConnectAnswer, ConnectMode, DISCONNECTED,
    OTHER_MODE, UNKNOWN_ACCOUNT, account_updated, connect_account, connect_notification_id,
    deauthorization_application_id, disconnected_answer, is_account_updated, is_deauthorized,
    is_foreign_deauthorization, is_platform_event, joined_status, mode_accepts, platform_answer,
    targets_answer, unknown_account_answer,
};
pub use map::{
    Catalog, CatalogMap, MapContext, MapError, OfferFields, PurchaseKind, RegisterOn, StoredPeriod,
    VerifiedOneTime, VerifiedPurchase, VerifiedSubscription, from_minor, invoice_paid,
    invoice_subscription_id, invoice_tax, map_checkout_one_time, map_subscription,
    offer_of_invoice, paid_tax, product_id_of_price,
};
pub use notifications::{
    CONNECTED_APP_MESSAGE, EventKind, Failure, INVALID_NOTIFICATION_SUFFIX, MAX_BODY,
    NO_SECRET_MESSAGE, NOT_AN_EVENT_MESSAGE, NotificationAnswer, NotificationRecord,
    NotificationStatus, STORE_PROBLEM_MESSAGE, duplicate, event_environment, event_kind,
    event_time, failure_for, forward_headers, hosted_checkout_answer, hosted_checkout_session_id,
    invalid_notification_id, notification_id, notification_record, object_id, object_metadata,
    parse_event, record_environment, success, truncate_body, webhook_secret,
};
pub use signature::{
    STRIPE_TOLERANCE_SECONDS, StripeSignatureError, sign_stripe_payload, stripe_signature,
    verify_stripe_signature,
};
pub use sync::{
    CheckoutPlan, CheckoutSyncOptions, EventRoute, INVOICE_EVENTS, InvoiceRef, RefundMark,
    RefundPlan, SUBSCRIPTION_EVENTS, StoredOneTime, StoredSubscription, SubscriptionPlan,
    SubscriptionSyncOptions, SyncResult, SyncStatus, TokenContext, TokenKind, TokenPurchases,
    app_user_id_for, apply_refund, event_object_id, is_full_refund, is_invoice_event,
    is_subscription_event, merge_one_time, merge_snapshot, offering_of, purchases_for_token,
    refund_at, route_event, subscription_customer, sync_checkout_session, sync_subscription,
    token_kind, tracks_new_purchases,
};
