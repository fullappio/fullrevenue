//! Roku Pay receipts on `POST /v1/receipts` (`apps/server/src/stores/roku/{api,map,index}.ts`).
//!
//! The Roku SDK posts `fetch_token` = the Roku transaction id with `X-Platform: roku`. The
//! transaction is validated with Roku Pay's web service through the deployment's outbound transport
//! (`AppState::export_transport`, the same seam exports, FX refreshes and store forwards use):
//!
//! ```text
//! GET https://apipub.roku.com/listen/transaction-service.svc/validate-transaction/{key}/{id}
//! ```
//!
//! The app's Roku Pay API key goes into the URL, so neither the URL nor a transport error's text ever
//! reaches a log or an answer. Roku's answers:
//! - HTTP 400 (`Invalid URI format.`): not a Roku transaction id → 400 `7103`;
//! - HTTP 404, or HTTP 200 with a non-success `status`: an unknown transaction → 400 `7103`;
//! - HTTP 200 with `errorMessage: "UNAUTHORIZED"`: the key is refused → 500 `7101` "Roku
//!   credentials problem: …", which marks the app's credentials failing;
//! - anything else (5xx, no JSON, no answer): 503 `7101`, which the SDK retries.
//!
//! The mapping (`mapTransaction`): a product the catalog marks one-time, or a transaction without
//! an expiration date, is a one-time purchase; anything else is a period of the chain keyed by the
//! original transaction id, with Roku's 3-day grace after a failed renewal. An upgrade's
//! `cancelledTransactionIds` (at most 3) are read too: the plans it replaced end when it starts.
//! Price and currency come from Roku (the SDK sends a formatted price and no currency); sandbox is
//! the SDK's `X-Is-Sandbox`.
//!
//! Roku's pushes (`POST /v1/notifications/roku/{app_id}`) are in `crate::roku_notifications`. The
//! TypeScript's 10 s client timeout is the shared transport's own.

use chrono::{DateTime, Duration, Utc};
use fr_core::types::{OwnershipType, PeriodType, Price, Store};
use fr_stores::apple::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use serde_json::Value;

use crate::AppState;
use crate::error::SdkError;
use crate::receipts::{Catalog, ReceiptInput};
use crate::webhook_delivery::HttpRequest;

/// `ROKU_API`.
pub(crate) const ROKU_API: &str = "https://apipub.roku.com/listen/transaction-service.svc";

/// Roku keeps access for 3 days after a failed renewal.
const ROKU_GRACE_DAYS: i64 = 3;

/// `RokuApiError.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RokuErrorKind {
    Invalid,
    Credentials,
    Transient,
}

/// `RokuApiError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RokuError {
    pub(crate) kind: RokuErrorKind,
    pub(crate) message: String,
}

impl RokuError {
    fn new(kind: RokuErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// `toRCError`: never a 4xx for anything that can succeed later.
fn to_sdk_error(error: RokuError) -> SdkError {
    match error.kind {
        RokuErrorKind::Invalid => SdkError::InvalidReceipt(format!("Roku: {}", error.message)),
        RokuErrorKind::Credentials => {
            SdkError::StoreCredentials(format!("Roku credentials problem: {}", error.message))
        }
        RokuErrorKind::Transient => SdkError::StoreProblem(format!(
            "Roku Pay is temporarily unavailable: {}. Try again later.",
            error.message
        )),
    }
}

/// The fields of a validated transaction this server reads (`RokuTransaction`).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RokuTransaction {
    pub(crate) transaction_id: Option<String>,
    pub(crate) original_transaction_id: Option<String>,
    pub(crate) purchase_date: Option<String>,
    pub(crate) original_purchase_date: Option<String>,
    pub(crate) expiration_date: Option<String>,
    pub(crate) product_id: Option<String>,
    pub(crate) amount: Option<f64>,
    pub(crate) total: Option<f64>,
    pub(crate) currency: Option<String>,
    pub(crate) cancelled: Option<bool>,
    pub(crate) is_entitled: Option<bool>,
    pub(crate) purchase_status: Option<String>,
    pub(crate) cancelled_transaction_ids: Vec<String>,
}

impl RokuTransaction {
    fn from_json(value: &Value) -> Self {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            transaction_id: text("transactionId"),
            original_transaction_id: text("OriginalTransactionId"),
            purchase_date: text("purchaseDate"),
            original_purchase_date: text("originalPurchaseDate"),
            expiration_date: text("expirationDate"),
            product_id: text("productId"),
            amount: value.get("amount").and_then(Value::as_f64),
            total: value.get("total").and_then(Value::as_f64),
            currency: text("currency"),
            cancelled: value.get("cancelled").and_then(Value::as_bool),
            is_entitled: value.get("isEntitled").and_then(Value::as_bool),
            purchase_status: text("purchaseStatus"),
            cancelled_transaction_ids: value
                .get("cancelledTransactionIds")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// `chainKeyOf`: the first transaction of the subscription.
    fn chain_key(&self) -> String {
        self.original_transaction_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .or_else(|| self.transaction_id.clone())
            .unwrap_or_default()
    }

    /// `isPending`: a downgrade Roku charges when the current plan ends.
    fn is_pending(&self) -> bool {
        self.purchase_status.as_deref() == Some("PendingActive")
    }
}

/// `rokuDate`: WCF (`/Date(1588892919000+0000)/`), ISO 8601, or a zone-less date read as UTC.
pub(crate) fn roku_date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let value = value.filter(|value| !value.is_empty())?;
    if let Some(inner) = value
        .strip_prefix("/Date(")
        .and_then(|rest| rest.strip_suffix(")/"))
    {
        let digits_end = inner
            .char_indices()
            .find(|(index, c)| !(c.is_ascii_digit() || (*index == 0 && *c == '-')))
            .map_or(inner.len(), |(index, _)| index);
        let (ms, zone) = inner.split_at(digits_end);
        let zone_ok = zone.is_empty()
            || (zone.len() == 5
                && (zone.starts_with('+') || zone.starts_with('-'))
                && zone[1..].chars().all(|c| c.is_ascii_digit()));
        if zone_ok && let Ok(ms) = ms.parse::<i64>() {
            return fr_core::dates::from_epoch_ms(ms);
        }
    }
    let zoned = value.ends_with('Z') || value.ends_with('z') || has_offset(value);
    let text = if zoned {
        value.to_owned()
    } else {
        format!("{value}Z")
    };
    if let Some(date) = fr_core::dates::parse_iso(&text) {
        return Some(date);
    }
    // `+0000` without a colon.
    DateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f%z")
        .ok()
        .and_then(|date| fr_core::dates::from_epoch_ms(date.timestamp_millis()))
}

/// `/[+-]\d{2}:?\d{2}$/`.
fn has_offset(value: &str) -> bool {
    let bytes = value.as_bytes();
    let digits = |slice: &[u8]| slice.iter().all(u8::is_ascii_digit);
    let n = bytes.len();
    (n >= 6
        && matches!(bytes[n - 6], b'+' | b'-')
        && digits(&bytes[n - 5..n - 3])
        && bytes[n - 3] == b':'
        && digits(&bytes[n - 2..]))
        || (n >= 5 && matches!(bytes[n - 5], b'+' | b'-') && digits(&bytes[n - 4..]))
}

/// `rokuPrice`: the total (else the amount), rounded to cents, in Roku's lower-case currency.
fn roku_price(transaction: &RokuTransaction) -> Option<Price> {
    let amount = transaction.total.or(transaction.amount)?;
    let currency = transaction
        .currency
        .as_deref()
        .filter(|code| code.len() == 3 && code.chars().all(|c| c.is_ascii_alphabetic()))?
        .to_ascii_uppercase();
    Some(Price {
        amount: (amount * 100.0).round() / 100.0,
        currency,
        tax: None,
    })
}

/// What the SDK posted next to the transaction id (`Posted`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Posted {
    pub(crate) trial_duration: Option<String>,
    pub(crate) intro_duration: Option<String>,
}

/// `mapTransaction`.
pub(crate) fn map_transaction(
    transaction: &RokuTransaction,
    catalog: &Catalog,
    now: DateTime<Utc>,
    sandbox: bool,
    posted: Option<&Posted>,
) -> Result<VerifiedPurchase, RokuError> {
    let (Some(transaction_id), Some(product_id)) = (
        transaction.transaction_id.clone(),
        transaction.product_id.clone(),
    ) else {
        return Err(RokuError::new(
            RokuErrorKind::Invalid,
            "Roku returned a transaction without an id or product.",
        ));
    };
    let purchase_date = roku_date(transaction.purchase_date.as_deref()).unwrap_or(now);
    let mut expires = roku_date(transaction.expiration_date.as_deref());
    let kind = catalog.product_type(&product_id).map(str::to_owned);
    let price = roku_price(transaction);
    let one_time = kind.as_deref().is_some_and(|kind| kind != "subscription");
    let Some(mut expires_date) = expires.take().filter(|_| !one_time) else {
        return Ok(VerifiedPurchase::NonSubscription(VerifiedOneTime {
            store: Store::Roku,
            product_identifier: product_id,
            store_transaction_id: transaction_id,
            is_sandbox: sandbox,
            is_consumable: kind.as_deref() == Some("consumable"),
            purchase_date,
            refunded_at: transaction.cancelled.unwrap_or(false).then_some(now),
            price,
            country_code: None,
            app_account_token: None,
            revocation_reason: None,
        }));
    };
    let cancelled = transaction.cancelled.unwrap_or(false);
    // Roku says the customer has no access now (an upgraded-away or refunded plan): access ends now.
    if transaction.is_entitled == Some(false)
        && expires_date > now
        && (cancelled || transaction.purchase_status.as_deref() == Some("Inactive"))
    {
        expires_date = now;
    }
    let chain = transaction.chain_key();
    let first = chain == transaction_id;
    let free = transaction.total.or(transaction.amount) == Some(0.0);
    let posted_trial = posted
        .and_then(|posted| posted.trial_duration.as_deref())
        .is_some_and(|value| !value.is_empty());
    let posted_intro = posted
        .and_then(|posted| posted.intro_duration.as_deref())
        .is_some_and(|value| !value.is_empty());
    let period_type = if first && (posted_trial || free) {
        PeriodType::Trial
    } else if first && posted_intro {
        PeriodType::Intro
    } else {
        PeriodType::Normal
    };
    let mut billing_issues_detected_at = None;
    let mut grace_period_expires_date = None;
    if !cancelled && expires_date <= now {
        // The renewal charge failed (Roku retries during grace and on hold).
        billing_issues_detected_at = Some(expires_date);
        if transaction.is_entitled == Some(true) {
            grace_period_expires_date = Some(expires_date + Duration::days(ROKU_GRACE_DAYS));
        }
    }
    let price = if period_type == PeriodType::Trial {
        Some(Price {
            amount: 0.0,
            currency: price
                .as_ref()
                .map(|price| price.currency.clone())
                .unwrap_or_else(|| "USD".to_owned()),
            tax: None,
        })
    } else {
        price
    };
    Ok(VerifiedPurchase::Subscription(VerifiedSubscription {
        store: Store::Roku,
        store_key: chain.clone(),
        product_identifier: product_id.clone(),
        product_plan_identifier: None,
        is_sandbox: sandbox,
        purchase_date,
        original_purchase_date: roku_date(transaction.original_purchase_date.as_deref())
            .unwrap_or(purchase_date),
        expires_date: Some(expires_date),
        period_type,
        ownership_type: OwnershipType::Purchased,
        unsubscribe_detected_at: cancelled.then_some(now),
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: None,
        store_transaction_id: transaction_id,
        original_transaction_id: chain,
        price,
        country_code: None,
        auto_renew_product_id: Some(product_id),
        price_increase_status: Reported::Unstated,
        cancel_reason: Reported::Absent,
        offer_type: None,
        offer_id: None,
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: None,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: true,
    }))
}

/// `rokuKeyOf`: the trimmed `roku_api_key`.
pub(crate) fn roku_key(credentials: &Value) -> Option<String> {
    credentials
        .get("roku_api_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// `status === 0 || status === "0" || status === "Success"`.
fn success(status: Option<&Value>) -> bool {
    match status {
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::String(text)) => text == "0" || text == "Success",
        _ => false,
    }
}

/// `RokuClient.validateWith(key, transactionId)`.
pub(crate) async fn validate_with(
    state: &AppState,
    key: &str,
    transaction_id: &str,
) -> Result<RokuTransaction, RokuError> {
    let Some(transport) = state.export_transport() else {
        return Err(RokuError::new(
            RokuErrorKind::Transient,
            "Roku Pay could not be reached",
        ));
    };
    let encode = crate::v2::encode_uri_component;
    let request = HttpRequest {
        method: "GET".to_owned(),
        url: format!(
            "{ROKU_API}/validate-transaction/{}/{}",
            encode(key),
            encode(transaction_id)
        ),
        headers: vec![("accept".to_owned(), "application/json".to_owned())],
        body: String::new(),
    };
    // Never the error's text: a transport error can quote the URL, which holds the API key.
    let response = transport
        .send(request)
        .await
        .map_err(|_| RokuError::new(RokuErrorKind::Transient, "Roku Pay could not be reached"))?;
    match response.status {
        400 => {
            return Err(RokuError::new(
                RokuErrorKind::Invalid,
                "This is not a Roku transaction id (Roku: Invalid URI format).",
            ));
        }
        404 => {
            return Err(RokuError::new(
                RokuErrorKind::Invalid,
                "Roku does not know this transaction.",
            ));
        }
        200..=299 => {}
        status => {
            return Err(RokuError::new(
                RokuErrorKind::Transient,
                format!("Roku Pay answered {status}"),
            ));
        }
    }
    let body: Value = serde_json::from_str(&response.body)
        .map_err(|_| RokuError::new(RokuErrorKind::Transient, "Roku Pay answered without JSON"))?;
    if !body.is_object() {
        return Err(RokuError::new(
            RokuErrorKind::Transient,
            "Roku Pay answered without a transaction",
        ));
    }
    let transaction = RokuTransaction::from_json(&body);
    if success(body.get("status"))
        && transaction
            .transaction_id
            .as_deref()
            .is_some_and(|id| !id.is_empty())
    {
        return Ok(transaction);
    }
    let message = match body.get("errorMessage") {
        None | Some(Value::Null) => String::new(),
        Some(value) => crate::sdk::js_string(value).trim().to_owned(),
    };
    if message.to_ascii_lowercase().contains("unauthorized")
        || message.to_ascii_lowercase().contains("unauthorised")
    {
        return Err(RokuError::new(
            RokuErrorKind::Credentials,
            "Roku rejected the API key (UNAUTHORIZED). Copy the key from the Roku developer dashboard → Roku Pay web services again.",
        ));
    }
    Err(RokuError::new(
        RokuErrorKind::Invalid,
        if message.is_empty() {
            "Roku does not know this transaction.".to_owned()
        } else {
            format!("Roku does not know this transaction ({message}).")
        },
    ))
}

/// The answer when the app has no key (`RokuClient.validate`).
pub(crate) fn missing_key() -> SdkError {
    SdkError::StoreCredentials(
        "This Roku app has no Roku Pay API key yet. Add it in the app's settings (Roku developer dashboard → Roku Pay web services).".to_owned(),
    )
}

/// `purchasesForTransaction`: the transaction's own period (none while a downgrade is pending),
/// plus, for an upgrade, the plans it replaced, whose access ends when the upgrade starts.
pub(crate) async fn purchases_for_transaction(
    state: &AppState,
    key: &str,
    transaction: &RokuTransaction,
    catalog: &Catalog,
    now: DateTime<Utc>,
    sandbox: bool,
    posted: Option<&Posted>,
) -> Result<Vec<VerifiedPurchase>, RokuError> {
    let mut out = Vec::new();
    let pending = transaction.is_pending();
    if !pending {
        out.push(map_transaction(transaction, catalog, now, sandbox, posted)?);
    }
    let starts_at = roku_date(transaction.purchase_date.as_deref()).unwrap_or(now);
    let replaced: Vec<&String> = transaction
        .cancelled_transaction_ids
        .iter()
        .filter(|id| !id.is_empty() && Some(id.as_str()) != transaction.transaction_id.as_deref())
        .take(3)
        .collect();
    for id in replaced {
        let old = match validate_with(state, key, id).await {
            Ok(old) => old,
            Err(error) if error.kind == RokuErrorKind::Invalid => continue,
            Err(error) => return Err(error),
        };
        let VerifiedPurchase::Subscription(mut subscription) =
            map_transaction(&old, catalog, now, sandbox, None)?
        else {
            continue;
        };
        subscription.unsubscribe_detected_at = subscription.unsubscribe_detected_at.or(Some(now));
        if !pending {
            // The replaced plan was cancelled by the upgrade and its access ends when it starts.
            subscription.billing_issues_detected_at = None;
            subscription.grace_period_expires_date = None;
            if let Some(expires) = subscription.expires_date {
                subscription.expires_date = Some(expires.min(starts_at.min(now)));
            }
        }
        out.push(VerifiedPurchase::Subscription(subscription));
    }
    Ok(out)
}

/// `rokuStore.verify`: the purchases a posted Roku transaction id proves.
pub(crate) async fn verify_roku(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    catalog: &Catalog,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let id = input
        .fetch_token
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            SdkError::InvalidReceipt(
                "fetch_token (the Roku transaction id) is required.".to_owned(),
            )
        })?;
    let key = roku_key(&app.credentials).ok_or_else(missing_key)?;
    let posted = Posted {
        trial_duration: input.trial_duration.clone(),
        intro_duration: input.intro_duration.clone(),
    };
    let transaction = validate_with(state, &key, id).await.map_err(to_sdk_error)?;
    purchases_for_transaction(
        state,
        &key,
        &transaction,
        catalog,
        now,
        input.is_sandbox_header,
        Some(&posted),
    )
    .await
    .map_err(to_sdk_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn roku_dates_read_wcf_iso_and_zone_less_values() {
        assert_eq!(
            roku_date(Some("/Date(1588892919000+0000)/")),
            Some(at("2020-05-07T23:08:39Z"))
        );
        assert_eq!(
            roku_date(Some("/Date(1588892919000)/")),
            Some(at("2020-05-07T23:08:39Z"))
        );
        assert_eq!(
            roku_date(Some("2020-05-07T23:08:39")),
            Some(at("2020-05-07T23:08:39Z"))
        );
        assert_eq!(
            roku_date(Some("2020-05-07T23:08:39+02:00")),
            Some(at("2020-05-07T21:08:39Z"))
        );
        assert_eq!(roku_date(Some("")), None);
        assert_eq!(roku_date(Some("nope")), None);
        assert_eq!(roku_date(None), None);
    }

    #[test]
    fn prices_round_to_cents_and_need_a_currency() {
        let transaction = RokuTransaction {
            total: Some(4.9912),
            amount: Some(4.5),
            currency: Some("usd".to_owned()),
            ..RokuTransaction::default()
        };
        assert_eq!(
            roku_price(&transaction),
            Some(Price {
                amount: 4.99,
                currency: "USD".to_owned(),
                tax: None
            })
        );
        let no_currency = RokuTransaction {
            amount: Some(4.5),
            ..RokuTransaction::default()
        };
        assert_eq!(roku_price(&no_currency), None);
    }

    #[test]
    fn errors_answer_like_the_typescript() {
        let invalid = to_sdk_error(RokuError::new(RokuErrorKind::Invalid, "x"));
        assert!(matches!(invalid, SdkError::InvalidReceipt(message) if message == "Roku: x"));
        let credentials = to_sdk_error(RokuError::new(RokuErrorKind::Credentials, "x"));
        assert!(
            matches!(credentials, SdkError::StoreCredentials(message) if message == "Roku credentials problem: x")
        );
        let transient = to_sdk_error(RokuError::new(RokuErrorKind::Transient, "x"));
        assert!(matches!(transient, SdkError::StoreProblem(message)
            if message == "Roku Pay is temporarily unavailable: x. Try again later."));
    }
}
