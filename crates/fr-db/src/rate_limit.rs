//! Fixed-window rate limits kept in the database, so they hold across Workers isolates and server
//! restarts.
//!
//! Source: `apps/server/src/services/rate-limit.ts` (`hit`), used by the paywall AI route
//! (`paywall-ai:{project}`, `paywall-ai-day:{project}`, `paywall-ai-user:{user}`,
//! `paywall-ai-server`). One upsert counts the hit and returns whether it is inside the window's
//! limit, exactly like the Drizzle query:
//!
//! ```sql
//! insert into rate_limits (key, window_start, count) values ($1, $2, 1)
//! on conflict (key) do update set
//!   count = case when rate_limits.window_start <= $3 then 1 else rate_limits.count + 1 end,
//!   window_start = case when rate_limits.window_start <= $3 then $2 else rate_limits.window_start end
//! returning count
//! ```
//!
//! `$3` is `now - windowMs`: an expired window restarts at the request time instead of extending
//! the old one, so a caller who waited out the window is served immediately.

use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// Counts this hit and returns whether it is within `limit` for the window (`hit`).
pub async fn hit(
    client: &Client,
    key: &str,
    limit: i64,
    window_ms: i64,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let expired = now - chrono::Duration::milliseconds(window_ms);
    let row = client
        .query_one(
            "insert into rate_limits (key, window_start, count) values ($1, $2, 1) \
             on conflict (key) do update set \
               count = case when rate_limits.window_start <= $3 then 1 \
                            else rate_limits.count + 1 end, \
               window_start = case when rate_limits.window_start <= $3 then $2 \
                                   else rate_limits.window_start end \
             returning count",
            &[&key, &now, &expired],
        )
        .await?;
    let count: i32 = row.get("count");
    Ok(i64::from(count) <= limit)
}
