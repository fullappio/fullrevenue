//! `retryAppleForwards` (revenuedot/revenuedot#167, `stores/apple/notifications.ts`): the cron's
//! second try for Apple notifications whose forward got no answer, so a dual run's other server
//! still gets the event (Apple was answered 200 and will not resend it).
//!
//! A forward with a URL starts at `forward_status = 0` (the Apple handler sets it before sending),
//! so one cancelled before its answer stays 0. Rows are claimed (-1) in one `UPDATE … RETURNING`
//! before sending, so overlapping runs never send one twice; the claimed batch goes out at once, so a
//! target that is down holds the tick for one timeout at most. Rejected requests are not retried; a
//! retry that gets no answer either stays -1 and is never sent again.

use chrono::{DateTime, Duration, Utc};
use fr_db::Executor;
use futures::future::join_all;

use crate::webhook_delivery::{ExportTransport, HttpRequest};

/// A forward with no answer is tried once more after this long…
pub const FORWARD_RETRY_AFTER_MS: i64 = 2 * 60_000;
/// …and not after this long, so a target that stays down is not sent a backlog later.
pub const FORWARD_RETRY_WITHIN_MS: i64 = 6 * 3_600_000;
/// A row claimed by a retry, and what stays when the retry got no answer either.
pub const FORWARD_RETRY_FAILED: i32 = -1;

/// Retries up to `limit` due forwards; returns how many got an answer.
pub(crate) async fn retry_apple_forwards(
    client: &fr_db::Client,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
    strict: bool,
    limit: i64,
) -> Result<usize, fr_db::models::QueryError> {
    let from = now - Duration::milliseconds(FORWARD_RETRY_WITHIN_MS);
    let to = now - Duration::milliseconds(FORWARD_RETRY_AFTER_MS);
    let claimed = client
        .query(
            "update store_notifications set forward_status = $1 \
             where id in ( \
               select n.id from store_notifications n join apps a on a.id = n.app_id \
               where a.notification_forward_url is not null \
                 and a.type in ('app_store', 'mac_app_store') and n.rejected = false \
                 and n.forward_status = 0 and n.created_at between $2 and $3 \
               order by n.created_at limit $4) \
             returning id, body, app_id",
            &[&FORWARD_RETRY_FAILED, &from, &to, &limit],
        )
        .await?;
    if claimed.is_empty() {
        return Ok(0);
    }
    let mut app_ids: Vec<String> = claimed.iter().map(|row| row.get("app_id")).collect();
    app_ids.sort();
    app_ids.dedup();
    let urls: Vec<(String, Option<String>)> = client
        .query(
            "select id, notification_forward_url from apps where id = any($1)",
            &[&app_ids],
        )
        .await?
        .iter()
        .map(|row| (row.get("id"), row.get("notification_forward_url")))
        .collect();
    let sends = claimed.iter().map(|row| {
        let id: String = row.get("id");
        let body: String = row.get("body");
        let app_id: String = row.get("app_id");
        let url = urls
            .iter()
            .find(|(app, _)| *app == app_id)
            .and_then(|(_, url)| url.clone());
        async move {
            let url =
                url.filter(|url| crate::moves::outbound_url_problem(url, strict).is_none())?;
            let request = HttpRequest {
                method: "POST".to_owned(),
                url,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body,
            };
            let response = transport.send(request).await.ok()?;
            Some((id, i32::from(response.status)))
        }
    });
    let mut answered = 0;
    for (id, status) in join_all(sends).await.into_iter().flatten() {
        fr_db::notifications::set_forward_status(client, &id, status).await?;
        answered += 1;
    }
    Ok(answered)
}
