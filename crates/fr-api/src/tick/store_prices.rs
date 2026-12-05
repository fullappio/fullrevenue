//! The daily store prices refresh (`refreshDueStorePrices` in `services/store-prices.ts`): App
//! Store apps with an App Store Connect key and Play apps with a service account whose prices are
//! older than a day, oldest first, at most [`PRICE_APPS_PER_RUN`] apps and [`PRICE_BUDGET_MS`] of
//! starting new ones per run. Each app is claimed before it is read, so overlapping ticks never
//! read one twice; a failure is recorded on the app's sync row (by
//! [`crate::store_products::refresh_store_prices`]) and the run moves on.

use chrono::{DateTime, Duration, Utc};

use crate::AppState;

/// Apps refreshed per run (`max = 5`).
pub(crate) const PRICE_APPS_PER_RUN: usize = 5;
/// Wall-clock time a run may spend starting new refreshes (`DAILY_BUDGET_MS`).
pub(crate) const PRICE_BUDGET_MS: i64 = 20_000;
/// Cached prices older than this are refreshed (`STALE_MS`).
const STALE_HOURS: i64 = 24;

/// Returns how many apps were read.
pub(crate) async fn refresh_due_store_prices(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
    max: usize,
    budget_ms: i64,
) -> Result<usize, fr_db::models::QueryError> {
    let stale = now - Duration::hours(STALE_HOURS);
    let due = fr_db::catalog_v2::apps_due_price_refresh(client, stale, (max * 2) as i64).await?;
    let started = super::rollups::wall_ms();
    let mut done = 0;
    for row in due {
        if done >= max || super::rollups::wall_ms() - started > budget_ms {
            break;
        }
        if !fr_db::catalog_v2::claim_price_refresh(client, &row.id, &row.project_id, now, stale)
            .await?
        {
            continue;
        }
        let apple = matches!(row.app_type.as_str(), "app_store" | "mac_app_store");
        let configured = if apple {
            crate::product_edits::connect_key_set(&row)
        } else {
            crate::product_edits::has_service_account(&row)
        };
        if !configured {
            fr_db::store_listings::record_sync_failure(
                client,
                &row.id,
                &row.project_id,
                "The app's store key is incomplete.",
                now,
            )
            .await?;
            continue;
        }
        done += 1;
        // A failure is recorded on the sync row; the run moves on to the next app.
        if let Err(error) = crate::store_products::refresh_store_prices(state, client, &row).await {
            eprintln!(
                "store prices: refresh failed for {}: {}",
                row.id, error.message
            );
        }
    }
    Ok(done)
}
