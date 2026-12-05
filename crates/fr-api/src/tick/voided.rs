//! The daily Google Play voided-purchases scan (`stores/google/voided.ts`): refunds, chargebacks
//! and revocations Google never notified us about.
//!
//! `purchases.voidedpurchases.list` (type 1, so subscriptions are included) since the last scan,
//! at most Google's 30-day window. Each voided purchase we know and have not recorded yet is applied
//! like a `voidedPurchaseNotification` ([`crate::google_notifications::apply_voided`]). Voided
//! earlier periods of a subscription are left alone, as only the latest period's refund is
//! reported. A failed scan retries in an hour; a credentials error marks the app failing.

use chrono::{DateTime, Duration, TimeZone, Utc};
use fr_stores::google::SyncStatus;
use fr_stores::google::VoidedPurchaseNotification;
use fr_stores::google::api::{GoogleApiError, GoogleErrorKind, VoidedPurchasesQuery};

use crate::AppState;
use crate::google_client::PlayReader;
use crate::google_notifications::Failure;

const STORE: &str = "play_store";
/// Pages of `voidedpurchases.list` read per scan (1000 rows each).
const MAX_PAGES: usize = 10;

/// Why one app's scan failed.
#[derive(Debug)]
enum ScanError {
    Google(GoogleApiError),
    Apply(String),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Google(error) => f.write_str(&error.message),
            Self::Apply(message) => f.write_str(message),
        }
    }
}

impl From<GoogleApiError> for ScanError {
    fn from(error: GoogleApiError) -> Self {
        Self::Google(error)
    }
}

impl From<Failure> for ScanError {
    fn from(error: Failure) -> Self {
        match error {
            Failure::InvalidToken(message) | Failure::Internal(message) => Self::Apply(message),
        }
    }
}

impl From<fr_db::models::QueryError> for ScanError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Apply(error.to_string())
    }
}

/// `scanDueVoidedPurchases`: every Google Play app whose last scan is a day old. Returns how many
/// voided purchases were applied.
pub(crate) async fn scan_due_voided_purchases(
    state: &AppState,
    client: &mut fr_db::Client,
    now: DateTime<Utc>,
) -> Result<usize, fr_db::models::QueryError> {
    let due = fr_db::catalog_v2::apps_due_voided_scan(client, now).await?;
    let mut applied = 0;
    for (app_id, checked_at) in due {
        let Some(app) = fr_db::notifications::notification_app(client, &app_id).await? else {
            continue;
        };
        if app.bundle_id.as_deref().is_none_or(str::is_empty) {
            continue;
        }
        // The service account is sealed; opened in memory for this scan only.
        let app = match crate::store_secrets::with_store_secrets(state, app) {
            Ok(app) => app,
            Err(error) => {
                eprintln!("Google voided purchases scan failed for {app_id}: {error}");
                retry_in_an_hour(client, &app_id, now).await?;
                continue;
            }
        };
        if !fr_stores::google::api::has_service_account(&app.credentials) {
            continue;
        }
        match scan_voided_purchases(state, client, &app, checked_at, now).await {
            Ok(count) => applied += count,
            Err(error) => {
                eprintln!("Google voided purchases scan failed for {app_id}: {error}");
                if let ScanError::Google(google) = &error
                    && google.kind == GoogleErrorKind::Credentials
                {
                    fr_db::stripe::record_credential_failure(client, &app_id, &google.message, now)
                        .await?;
                }
                retry_in_an_hour(client, &app_id, now).await?;
            }
        }
    }
    Ok(applied)
}

/// A failed scan is due again in an hour: the check time is set a day minus an hour back.
async fn retry_in_an_hour(
    client: &fr_db::Client,
    app_id: &str,
    now: DateTime<Utc>,
) -> Result<(), fr_db::models::QueryError> {
    let at = now - Duration::hours(24) + Duration::hours(1);
    fr_db::catalog_v2::set_voided_purchases_checked_at(client, app_id, at).await
}

/// `scanVoidedPurchases` for one app: returns how many voided purchases were applied.
async fn scan_voided_purchases(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    checked_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<usize, ScanError> {
    let floor = now - Duration::days(30) + Duration::hours(1);
    let start = checked_at
        .map(|at| at - Duration::hours(1))
        .filter(|last| *last > floor)
        .unwrap_or(floor);
    let reader = PlayReader::for_app(state, app).await?;
    let filters = VoidedPurchasesQuery {
        start_time: Some(start),
        end_time: Some(now),
        product_type: Some(1),
        max_results: None,
    };
    let list = reader
        .api()
        .list_voided_purchases(reader.auth(), &filters, MAX_PAGES)
        .await?;
    let mut applied = 0;
    for voided in list {
        if voided.purchase_token.is_empty() {
            continue;
        }
        let event_time = voided
            .voided_time_millis
            .as_deref()
            .and_then(|ms| ms.parse::<i64>().ok())
            .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
            .unwrap_or(now);
        let subscription = fr_db::purchases::subscription_by_store_key(
            client,
            &app.project_id,
            STORE,
            &voided.purchase_token,
        )
        .await?;
        let notification = if let Some(sub) = subscription {
            let other_period = match (&voided.order_id, &sub.store_transaction_id) {
                (Some(order), Some(current)) => order != current,
                _ => false,
            };
            if sub.refunded_at.is_some() || other_period {
                continue;
            }
            VoidedPurchaseNotification {
                purchase_token: Some(voided.purchase_token.clone()),
                order_id: voided.order_id.clone(),
                product_type: Some(1),
                refund_type: voided.refund_type,
            }
        } else {
            let mut found = None;
            for id in voided
                .order_id
                .iter()
                .filter(|id| !id.is_empty())
                .chain(std::iter::once(&voided.purchase_token))
            {
                if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
                    client,
                    &app.project_id,
                    STORE,
                    id,
                )
                .await?
                {
                    found = Some(row);
                    break;
                }
            }
            let Some(one) = found else { continue };
            if one.refunded_at.is_some() {
                continue;
            }
            VoidedPurchaseNotification {
                purchase_token: Some(one.store_transaction_id.clone()),
                order_id: voided.order_id.clone(),
                product_type: Some(2),
                refund_type: voided.refund_type,
            }
        };
        let result = crate::google_notifications::apply_voided(
            state,
            client,
            app,
            &notification,
            event_time,
            now,
        )
        .await?;
        if result.status == SyncStatus::Processed {
            applied += 1;
        }
    }
    fr_db::catalog_v2::set_voided_purchases_checked_at(client, &app.id, now).await?;
    Ok(applied)
}
