//! Store notification forwarding (`apps.notification_forward_url`): a copy of the raw body the store
//! sent, posted to the app's forward URL after the answer (a dual run with another server), and the
//! forward URL's answer recorded as `store_notifications.forward_status` (0 = no answer).
//!
//! Sources: `apps/server/src/stores/forward.ts` (`forwardStoreNotification`, used by Amazon, Galaxy,
//! Paddle, Stripe and Roku), the Apple `forward()` in `stores/apple/notifications.ts` and the Google
//! `forward()` in `stores/google/notifications.ts`. Two kinds, as in the TypeScript:
//!
//! - [`forward_store_notification`]: the URL goes through the outbound guard
//!   ([`crate::moves::outbound_url_problem`], strict on Cloud). A refused URL is recorded as 0
//!   without a request. Headers are `content-type: application/json` overridden by the store's own;
//! - [`forward_unguarded`] (Apple, Google): no guard, one `content-type` header (Apple: the request's
//!   content type, default `application/json`; Google: `application/json`).
//!
//! The work runs after the response ([`crate::deferred`]): it opens its own database connection,
//! sends through the deployment's outbound transport ([`AppState::export_transport`], `Send` on
//! every target) and writes `forward_status`. A send error is recorded as 0, like the TypeScript's
//! `catch`. A deployment with no transport records nothing (logged once per process).
//!
//! The transport call is [`ExportTransport::send_forward`](crate::webhook_delivery::ExportTransport::send_forward):
//! it gives up after 10 s ([`FORWARD_TIMEOUT`](crate::webhook_delivery::FORWARD_TIMEOUT), the
//! TypeScript `STORE_FORWARD_TIMEOUT_MS` / Google's `FORWARD_TIMEOUT_MS`), and a guarded forward
//! does not follow redirects (`redirect: "manual"`): a 3xx is recorded as the status, and the
//! redirect target, which the outbound guard never saw, is never requested. The Apple and Google
//! forwards use the fetch default in the TypeScript and follow redirects.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::AppState;
use crate::deferred::Deferred;
use crate::state::Edition;
use crate::webhook_delivery::HttpRequest;

/// Set once the missing-transport line was logged.
static NO_TRANSPORT_LOGGED: AtomicBool = AtomicBool::new(false);

/// One `forwardStoreNotification` call.
pub(crate) struct StoreForward<'a> {
    pub url: &'a str,
    pub notification_id: &'a str,
    pub raw: &'a str,
    /// The store's own headers; a `content-type` here replaces the `application/json` default.
    pub headers: Vec<(&'static str, String)>,
}

/// `forwardStoreNotification`: guarded (strict on Cloud), `content-type: application/json` plus the
/// store's headers, queued on `deferred` to run after the response.
pub(crate) fn forward_store_notification(
    state: &AppState,
    deferred: &Deferred,
    forward: StoreForward<'_>,
) {
    let strict = state.edition() == Edition::Cloud;
    let refused = crate::moves::outbound_url_problem(forward.url, strict).is_some();
    let headers = merged_headers(&forward.headers);
    queue(
        state,
        deferred,
        forward.url,
        forward.notification_id,
        forward.raw,
        headers,
        refused,
        false,
    );
}

/// The Apple and Google `forward()`: no outbound guard, one `content-type` header.
pub(crate) fn forward_unguarded(
    state: &AppState,
    deferred: &Deferred,
    url: &str,
    notification_id: &str,
    raw: &str,
    content_type: &str,
) {
    let headers = vec![("content-type".to_owned(), content_type.to_owned())];
    queue(
        state,
        deferred,
        url,
        notification_id,
        raw,
        headers,
        false,
        true,
    );
}

/// `{ "content-type": "application/json", ...o.headers }`: a later header replaces an earlier one
/// of the same name (the TypeScript object keys are lower case, so names compare case-insensitively).
fn merged_headers(extra: &[(&'static str, String)]) -> Vec<(String, String)> {
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    for (name, value) in extra {
        match headers
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        {
            Some(slot) => slot.1 = value.clone(),
            None => headers.push(((*name).to_owned(), value.clone())),
        }
    }
    headers
}

#[allow(clippy::too_many_arguments)]
fn queue(
    state: &AppState,
    deferred: &Deferred,
    url: &str,
    notification_id: &str,
    raw: &str,
    headers: Vec<(String, String)>,
    refused: bool,
    follow_redirects: bool,
) {
    let Some(database_url) = state.database_url().map(str::to_owned) else {
        return;
    };
    let transport = state.export_transport().cloned();
    if transport.is_none() && !refused {
        if !NO_TRANSPORT_LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!(
                "store notification forward: this deployment has no outbound transport; \
                 notifications are not forwarded"
            );
        }
        return;
    }
    let request = HttpRequest {
        method: "POST".to_owned(),
        url: url.to_owned(),
        headers,
        body: raw.to_owned(),
    };
    let notification_id = notification_id.to_owned();
    deferred.push(async move {
        // A refused URL is recorded as no answer, without a request.
        let status = match transport {
            Some(transport) if !refused => {
                match transport.send_forward(request, follow_redirects).await {
                    Ok(response) => i32::from(response.status),
                    Err(_) => 0,
                }
            }
            _ => 0,
        };
        let client = match fr_db::connect(&database_url).await {
            Ok(client) => client,
            Err(error) => {
                eprintln!("Store notification forward failed: {error}");
                return;
            }
        };
        if let Err(error) =
            fr_db::notifications::set_forward_status(&client, &notification_id, status).await
        {
            eprintln!("Store notification forward failed: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_headers_replace_the_json_default_and_keep_their_order() {
        assert_eq!(
            merged_headers(&[]),
            vec![("content-type".to_owned(), "application/json".to_owned())]
        );
        assert_eq!(
            merged_headers(&[
                ("content-type", "text/plain; charset=UTF-8".to_owned()),
                ("x-amz-sns-message-type", "Notification".to_owned()),
            ]),
            vec![
                (
                    "content-type".to_owned(),
                    "text/plain; charset=UTF-8".to_owned()
                ),
                (
                    "x-amz-sns-message-type".to_owned(),
                    "Notification".to_owned()
                ),
            ]
        );
        assert_eq!(
            merged_headers(&[("stripe-signature", "t=1,v1=abc".to_owned())]),
            vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("stripe-signature".to_owned(), "t=1,v1=abc".to_owned()),
            ]
        );
    }
}
