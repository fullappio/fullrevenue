//! RevenueCat error bodies (`apps/server/src/errors.ts`).
//!
//! The SDKs decode `{ code, message }`; iOS ignores bodies it cannot parse but Android fails on an
//! empty body, so every failure answered here is JSON. Codes are the RevenueCat constants the SDKs
//! already understand.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// `Codes.INVALID_API_KEY`: the bearer key is unknown or revoked.
pub(crate) const INVALID_API_KEY: u16 = 7225;
/// `Codes.INVALID_AUTH_TOKEN`: a store push's authentication token is missing or invalid.
pub(crate) const INVALID_AUTH_TOKEN: u16 = 7224;
/// `Codes.INVALID_APP_USER_ID`: empty, or longer than the 100 UTF-16 units the TypeScript accepts.
pub(crate) const INVALID_APP_USER_ID: u16 = 7220;
/// `Codes.INVALID_RECEIPT`: the store could not prove the posted purchase.
pub(crate) const INVALID_RECEIPT: u16 = 7103;
/// `Codes.RECEIPT_ALREADY_IN_USE`: the purchase belongs to another customer and may not move.
pub(crate) const RECEIPT_ALREADY_IN_USE: u16 = 7102;
/// `Codes.UNSUPPORTED_RECEIPT`: this store is not verified by this server (yet).
pub(crate) const UNSUPPORTED_RECEIPT: u16 = 7662;
/// `Codes.BAD_REQUEST`: the request does not apply to this app (a secret key without `X-Platform`).
pub(crate) const BAD_REQUEST: u16 = 7000;
/// `Codes.STORE_PROBLEM`: the store is temporarily unavailable; the caller retries.
pub(crate) const STORE_PROBLEM: u16 = 7101;
/// `Codes.NOT_FOUND`: no app with this id.
pub(crate) const NOT_FOUND: u16 = 7259;
/// `Codes.INTERNAL`: never 4xx for our own failures, so the device retries the purchase.
pub(crate) const INTERNAL: u16 = 7110;

/// `Codes.INVALID_WEB_REDEMPTION_TOKEN`: the redemption token is malformed or unknown.
pub(crate) const INVALID_WEB_REDEMPTION_TOKEN: u16 = 7849;
/// `Codes.INVALID_PLATFORM`: this request does not apply to this app (a web checkout with no web product).
pub(crate) const INVALID_PLATFORM: u16 = 7000;
/// `Codes.INVALID_SUBSCRIBER_ATTRIBUTES`: some keys were refused (the rest were saved).
pub(crate) const INVALID_SUBSCRIBER_ATTRIBUTES: u16 = 7263;
/// `Codes.BAD_REQUEST_PARAMS`: a malformed SDK parameter.
pub(crate) const BAD_REQUEST_PARAMS: u16 = 7226;
/// `Codes.INVALID_APPLE_SUBSCRIPTION_KEY`: promotional offers need the app's In-App Purchase key.
pub(crate) const INVALID_APPLE_SUBSCRIPTION_KEY: u16 = 7234;
/// `Codes.INVALID_OPERATION_SESSION`: no such web-billing checkout session.
pub(crate) const INVALID_OPERATION_SESSION: u16 = 7877;

/// A handler failure with the exact wire answer.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SdkError {
    #[error("invalid API key")]
    InvalidApiKey,
    #[error("invalid app_user_id")]
    InvalidAppUserId,
    #[error("the app_user_id is not decodable (malformed percent escape)")]
    MalformedAppUserId,
    #[error("the request body is JSON null: the TypeScript handler reads it as a TypeError")]
    NullBody,
    #[error("invalid receipt: {0}")]
    InvalidReceipt(String),
    #[error("receipt already in use: {0}")]
    ReceiptAlreadyInUse(String),
    #[error("unsupported receipt: {0}")]
    UnsupportedReceipt(String),
    #[error("a secret key needs X-Platform to name an app")]
    MissingPlatform,
    #[error("invalid platform: {0}")]
    InvalidPlatform(String),
    #[error("store problem: {0}")]
    StoreProblem(String),
    /// `Codes.STORE_PROBLEM` with a 500: the app's store credentials cannot be used (Amazon RVS
    /// 496, a Galaxy service account Samsung refuses).
    #[error("store credentials problem: {0}")]
    StoreCredentials(String),
    /// `Codes.UNSUPPORTED_RECEIPT` with a 400: this key does not belong to an app of that store.
    #[error("{0}")]
    UnsupportedReceiptRequest(String),
    #[error("web redemption: {0}")]
    WebRedemption(WebRedemptionError),
    #[error("bad subscription duration: {0}")]
    BadDuration(String),
    /// `Codes.INVALID_SUBSCRIBER_ATTRIBUTES`: some keys could not be saved (the valid ones were).
    #[error("some subscriber attributes were not saved: {0:?}")]
    InvalidAttributes(Vec<(String, String)>),
    /// `Codes.BAD_REQUEST_PARAMS`: malformed parameters in an SDK body.
    #[error("bad request params: {0}")]
    BadRequestParams(String),
    /// `Codes.BAD_REQUEST` (7000): the request does not apply here, with the handler's own message.
    #[error("{0}")]
    BadRequest(String),
    /// 422 `Codes.BAD_REQUEST` (7000): a currency spend the balance cannot cover.
    #[error("{0}")]
    Unprocessable(String),
    /// `Codes.STORE_PROBLEM` with a 400: the store refused the action.
    #[error("{0}")]
    StoreRefused(String),
    /// 403 `Codes.INVALID_API_KEY`: the REST v1 routes are secret-key only.
    #[error("a secret API key is required")]
    SecretKeyRequired,
    /// `Codes.INVALID_APPLE_SUBSCRIPTION_KEY`: promotional offers need the app's In-App Purchase key.
    #[error("invalid Apple subscription key: {0}")]
    InvalidAppleKey(String),
    /// 500 `Codes.INVALID_APPLE_SUBSCRIPTION_KEY`: the App Store In-App Purchase key is missing,
    /// incomplete or refused while verifying a receipt. A 5xx, so the SDK keeps the transaction and
    /// retries once the key is fixed.
    #[error("App Store key problem: {0}")]
    AppleKeyProblem(String),
    /// `Codes.INVALID_AUTH_TOKEN`: a `frat_` subscriber token path called with an app API key.
    #[error("a subscriber access token is required")]
    SubscriberRequired,
    /// `Codes.INVALID_AUTH_TOKEN` with the handler's own message (attributes read with a public key).
    #[error("{0}")]
    InvalidAuthToken(String),
    /// `Codes.INVALID_OPERATION_SESSION`: an `rcbilling` checkout session that does not exist.
    #[error("no such checkout session")]
    NoOperationSession,
    /// `Codes.NOT_FOUND` with a route-specific message (a workflow that was never built).
    #[error("{0}")]
    NotFound(String),
    #[error("internal error: {0}")]
    Internal(String),
    #[error("no database URL configured (FULLREVENUE_DATABASE_URL or DATABASE_URL)")]
    MissingDatabase,
    #[error(transparent)]
    Connect(#[from] fr_db::ConnectError),
    #[error(transparent)]
    Query(#[from] fr_db::models::QueryError),
    #[error("{table}.{column} holds a value this server cannot represent: {value:?}")]
    Unrepresentable {
        table: &'static str,
        column: &'static str,
        value: String,
    },
}

/// The SDK's answers to `POST /v1/subscribers/redeem_purchase` (7853 adds the obfuscated email).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WebRedemptionError {
    #[error("invalid redemption token")]
    Invalid,
    #[error("expired redemption link")]
    Expired(Option<String>),
    #[error("already redeemed")]
    AlreadyRedeemed,
}

impl SdkError {
    pub(crate) fn status(&self) -> StatusCode {
        match self {
            Self::InvalidApiKey => StatusCode::UNAUTHORIZED,
            Self::InvalidAppUserId | Self::InvalidReceipt(_) | Self::ReceiptAlreadyInUse(_) => {
                StatusCode::BAD_REQUEST
            }
            Self::InvalidAttributes(_) | Self::BadRequestParams(_) | Self::InvalidAppleKey(_) => {
                StatusCode::BAD_REQUEST
            }
            Self::BadRequest(_) | Self::StoreRefused(_) => StatusCode::BAD_REQUEST,
            Self::Unprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::SecretKeyRequired => StatusCode::FORBIDDEN,
            Self::SubscriberRequired => StatusCode::UNAUTHORIZED,
            Self::InvalidAuthToken(_) => StatusCode::UNAUTHORIZED,
            Self::NoOperationSession => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::MissingPlatform => StatusCode::BAD_REQUEST,
            Self::InvalidPlatform(_) => StatusCode::BAD_REQUEST,
            Self::StoreProblem(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::StoreCredentials(_) | Self::AppleKeyProblem(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
            Self::UnsupportedReceiptRequest(_) => StatusCode::BAD_REQUEST,
            Self::WebRedemption(_) => StatusCode::BAD_REQUEST,
            Self::UnsupportedReceipt(_) => StatusCode::NOT_IMPLEMENTED,
            Self::MissingDatabase
            | Self::Connect(_)
            | Self::Query(_)
            | Self::MalformedAppUserId
            | Self::NullBody
            | Self::BadDuration(_)
            | Self::Internal(_)
            | Self::Unrepresentable { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn body(&self) -> Value {
        match self {
            Self::InvalidApiKey => json!({
                "code": INVALID_API_KEY,
                "message": "Invalid API Key.",
            }),
            Self::InvalidAppUserId => json!({
                "code": INVALID_APP_USER_ID,
                "message": "Invalid app_user_id.",
            }),
            Self::InvalidReceipt(message) => json!({
                "code": INVALID_RECEIPT,
                "message": message,
            }),
            Self::ReceiptAlreadyInUse(message) => json!({
                "code": RECEIPT_ALREADY_IN_USE,
                "message": message,
            }),
            Self::UnsupportedReceipt(message) => json!({
                "code": UNSUPPORTED_RECEIPT,
                "message": message,
            }),
            Self::InvalidAttributes(errors) => json!({
                "code": INVALID_SUBSCRIBER_ATTRIBUTES,
                "message": "Some subscriber attributes keys were unable to be saved.",
                "attribute_errors": errors.iter()
                    .map(|(key, message)| json!({ "key_name": key, "message": message }))
                    .collect::<Vec<_>>(),
            }),
            Self::BadRequestParams(message) => json!({
                "code": BAD_REQUEST_PARAMS,
                "message": message,
            }),
            Self::BadRequest(message) | Self::Unprocessable(message) => json!({
                "code": BAD_REQUEST,
                "message": message,
            }),
            Self::StoreRefused(message) => json!({
                "code": STORE_PROBLEM,
                "message": message,
            }),
            Self::SecretKeyRequired => json!({
                "code": INVALID_API_KEY,
                "message": "This endpoint requires a secret API key.",
            }),
            Self::InvalidAppleKey(message) | Self::AppleKeyProblem(message) => json!({
                "code": INVALID_APPLE_SUBSCRIPTION_KEY,
                "message": message,
            }),
            Self::SubscriberRequired => json!({
                "code": INVALID_AUTH_TOKEN,
                "message": "This path needs a subscriber access token (from POST /v2/projects/{project_id}/apps/{app_id}/authenticate), not an app API key.",
            }),
            Self::InvalidAuthToken(message) => json!({
                "code": INVALID_AUTH_TOKEN,
                "message": message,
            }),
            Self::NoOperationSession => json!({
                "code": INVALID_OPERATION_SESSION,
                "message": "There is no such checkout session.",
            }),
            Self::NotFound(message) => json!({
                "code": NOT_FOUND,
                "message": message,
            }),
            Self::MissingPlatform => json!({
                "code": BAD_REQUEST,
                "message": "X-Platform header is required with a secret key.",
            }),
            Self::InvalidPlatform(message) => json!({
                "code": INVALID_PLATFORM,
                "message": message,
            }),
            Self::StoreProblem(message) | Self::StoreCredentials(message) => json!({
                "code": STORE_PROBLEM,
                "message": message,
            }),
            Self::UnsupportedReceiptRequest(message) => json!({
                "code": UNSUPPORTED_RECEIPT,
                "message": message,
            }),
            Self::WebRedemption(error) => match error {
                WebRedemptionError::Invalid => json!({
                    "code": INVALID_WEB_REDEMPTION_TOKEN,
                    "message": "Invalid redemption token.",
                }),
                WebRedemptionError::Expired(email) => match email {
                    Some(email) => json!({
                        "code": 7853,
                        "message": "The link has expired.",
                        "purchase_redemption_error_info": {"obfuscated_email": email},
                    }),
                    None => json!({
                        "code": 7853,
                        "message": "The link has expired.",
                    }),
                },
                WebRedemptionError::AlreadyRedeemed => json!({
                    "code": 7852,
                    "message": "The purchase has already been redeemed.",
                }),
            },
            _ => json!({
                "code": INTERNAL,
                "message": "Internal server error.",
            }),
        }
    }
}

impl IntoResponse for SdkError {
    fn into_response(self) -> Response {
        let status = self.status();
        if status.is_server_error() {
            // The TypeScript handler logs these too; the body stays generic.
            eprintln!("sdk error: {self:?}");
        }
        (status, Json(self.body())).into_response()
    }
}
