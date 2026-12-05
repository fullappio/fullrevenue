//! `stores/rejected.ts`: store notification requests that failed authentication.
//!
//! They are kept (`rejected = true`) so the dashboard shows them as "rejected requests", but they
//! never change the app's notification status. Anyone who knows an app id can send them, so each
//! (app, IP) may log 30 per window and each app 300; past that they are not kept and the route
//! answers 429. The id is random, so a rejected body can never take a real event's id.

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use fr_core::js::truncate_utf16;
use serde_json::json;

/// `REJECTED_LIMIT`: rejected requests per (app, IP bucket) per window.
pub(crate) const REJECTED_LIMIT: i64 = 30;
/// `REJECTED_APP_LIMIT`: rejected requests per app per window.
pub(crate) const REJECTED_APP_LIMIT: i64 = 300;
/// `REJECTED_WINDOW_MS`: the fixed window both limits use.
pub(crate) const REJECTED_WINDOW_MS: i64 = 10 * 60_000;
/// `logRejected` keeps at most this many UTF-16 units of the raw body.
pub(crate) const REJECTED_BODY_UNITS: usize = 64_000;

/// One rejected request.
pub(crate) struct Rejection<'a> {
    pub store: &'a str,
    pub raw: &'a str,
    /// The stored error, already prefixed `rejected: `.
    pub error: &'a str,
    pub notification_type: Option<&'a str>,
    pub subtype: Option<&'a str>,
}

/// Logs the request unless the (app, IP) or the app is over its limit. Returns the row id, or
/// `None` when the caller must answer 429.
pub(crate) async fn log_rejected(
    client: &fr_db::Client,
    app_id: &str,
    project_id: &str,
    headers: &HeaderMap,
    now: DateTime<Utc>,
    rejection: Rejection<'_>,
) -> Result<Option<String>, fr_db::models::QueryError> {
    if !within_limits(client, app_id, headers, now).await? {
        return Ok(None);
    }
    let id = format!(
        "{}_{}_rejected_{}",
        rejection.store,
        app_id,
        random_hex_32()
    );
    let body = truncate_utf16(rejection.raw, REJECTED_BODY_UNITS);
    fr_db::notifications::insert_rejected(
        client,
        &fr_db::notifications::RejectedNotification {
            id: &id,
            project_id,
            app_id,
            store: rejection.store,
            notification_type: rejection.notification_type,
            subtype: rejection.subtype,
            body: &body,
            received_at: now,
            error: rejection.error,
        },
    )
    .await?;
    Ok(Some(id))
}

/// Whether another rejected request may be kept for this (app, IP) and app. Each allowed call
/// counts against both windows, exactly like the two `hit` calls in `logRejected`.
pub(crate) async fn within_limits(
    client: &fr_db::Client,
    app_id: &str,
    headers: &HeaderMap,
    now: DateTime<Utc>,
) -> Result<bool, fr_db::models::QueryError> {
    let ip = ip_bucket(&client_ip(headers));
    let per_address = format!("ntf-rejected:{app_id}:{ip}");
    if !fr_db::rate_limit::hit(
        client,
        &per_address,
        REJECTED_LIMIT,
        REJECTED_WINDOW_MS,
        now,
    )
    .await?
    {
        return Ok(false);
    }
    let per_app = format!("ntf-rejected:{app_id}");
    fr_db::rate_limit::hit(
        client,
        &per_app,
        REJECTED_APP_LIMIT,
        REJECTED_WINDOW_MS,
        now,
    )
    .await
}

/// `demoteToRejected`: a message that was stored, then proved not to be Google's (an invalid
/// purchase token without push authentication), becomes a rejected request. Past the rate limits it
/// is simply dropped. The caller answers exactly as before either way.
pub(crate) async fn demote_to_rejected(
    client: &fr_db::Client,
    app_id: &str,
    id: &str,
    headers: &HeaderMap,
    now: DateTime<Utc>,
    store: &str,
    error: &str,
) -> Result<(), fr_db::models::QueryError> {
    if !within_limits(client, app_id, headers, now).await? {
        return fr_db::notifications::delete(client, id).await;
    }
    let rejected_id = format!("{store}_{app_id}_rejected_{}", random_hex_32());
    fr_db::notifications::demote_rejected(client, id, &rejected_id, error, now).await
}

/// `tooManyRejected`: the 429 when a request was not logged.
pub(crate) fn too_many_rejected() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "code": crate::error::BAD_REQUEST,
            "message": "Too many rejected notifications from this address. Try again later.",
        })),
    )
        .into_response()
}

/// `clientIp` (`services/rate-limit.ts`): Cloudflare's header, the first proxy hop, then the real IP.
pub(crate) fn client_ip(headers: &HeaderMap) -> String {
    if let Some(value) = header_str(headers, "cf-connecting-ip") {
        return value.to_owned();
    }
    if let Some(value) = header_str(headers, "x-forwarded-for")
        && let Some(first) = value.split(',').next()
    {
        return first.trim().to_owned();
    }
    if let Some(value) = header_str(headers, "x-real-ip") {
        return value.to_owned();
    }
    "unknown".to_owned()
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// `ipBucket`: IPv4 by address, IPv6 by /64 (one subscriber's block).
pub(crate) fn ip_bucket(ip: &str) -> String {
    if !ip.contains(':') {
        return ip.to_owned();
    }
    let (head, tail) = match ip.split_once("::") {
        Some((head, tail)) => (head, tail),
        None => (ip, ""),
    };
    let head: Vec<&str> = if head.is_empty() {
        Vec::new()
    } else {
        head.split(':').collect()
    };
    let tail: Vec<&str> = if tail.is_empty() {
        Vec::new()
    } else {
        tail.split(':').collect()
    };
    let mut full: Vec<&str> = if ip.contains("::") {
        let mut full = head;
        full.resize(
            full.len() + 8usize.saturating_sub(full.len() + tail.len()),
            "0",
        );
        full.extend(tail);
        full
    } else {
        head
    };
    full.truncate(4);
    let groups: Vec<String> = full
        .iter()
        .map(|group| {
            let lower = group.to_ascii_lowercase();
            let trimmed = lower.trim_start_matches('0');
            if trimmed.is_empty() {
                "0".to_owned()
            } else {
                trimmed.to_owned()
            }
        })
        .collect();
    format!("{}::/64", groups.join(":"))
}

/// A random 32-hex suffix, the shape of `crypto.randomUUID().replace(/-/g, "")`.
pub(crate) fn random_hex_32() -> String {
    let bytes: [u8; 16] = rand::random();
    let mut out = String::with_capacity(32);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_addresses_are_bucketed_by_64() {
        assert_eq!(ip_bucket("203.0.113.7"), "203.0.113.7");
        assert_eq!(ip_bucket("2001:db8:1:2::1"), "2001:db8:1:2::/64");
        assert_eq!(
            ip_bucket("2001:0db8:0001:0002:aaaa::1"),
            "2001:db8:1:2::/64"
        );
        assert_eq!(ip_bucket("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::/64");
        assert_eq!(ip_bucket("::1"), "0:0:0:0::/64");
    }
}
