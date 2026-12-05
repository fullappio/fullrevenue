//! A fake forward URL for the store notification forwarding tests (`apps.notification_forward_url`):
//! the deployment's outbound transport, recording every request and answering one status.
//!
//! The routes queue a forward to run after the answer; the test helpers drain the response's
//! deferred jobs and await them (`fr_api::take_deferred`), like the TypeScript tests'
//! `flushStoreForwards()`.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use fr_api::webhook_delivery::{ExportFuture, ExportTransport};
use fr_api::{HttpRequest, HttpResponse};
use fr_db::{Client, Executor};

/// Records each forward and answers `status`.
pub struct FakeForward {
    status: u16,
    requests: Mutex<Vec<HttpRequest>>,
    /// `follow_redirects` of each forward, in order.
    follows: Mutex<Vec<bool>>,
}

impl FakeForward {
    pub fn answering(status: u16) -> Arc<Self> {
        Arc::new(Self {
            status,
            requests: Mutex::new(Vec::new()),
            follows: Mutex::new(Vec::new()),
        })
    }

    /// Whether each forward asked the transport to follow redirects.
    pub fn follows(&self) -> Vec<bool> {
        self.follows.lock().unwrap().clone()
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl ExportTransport for FakeForward {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        self.requests.lock().unwrap().push(request);
        let status = self.status;
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                body: String::new(),
                ms: 1,
            })
        })
    }

    fn send_forward<'a>(
        &'a self,
        request: HttpRequest,
        follow_redirects: bool,
    ) -> ExportFuture<'a> {
        self.follows.lock().unwrap().push(follow_redirects);
        self.send(request)
    }
}

/// One header of a recorded request, by name.
pub fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Sets the app's forward URL.
pub async fn set_forward_url(client: &Client, app_id: &str, url: &str) {
    client
        .execute(
            "update apps set notification_forward_url = $2 where id = $1",
            &[&app_id, &url],
        )
        .await
        .expect("set the forward URL");
}

/// `store_notifications.forward_status` of one row.
pub async fn forward_status(client: &Client, id: &str) -> Option<i32> {
    client
        .query_one(
            "select forward_status from store_notifications where id = $1",
            &[&id],
        )
        .await
        .expect("the notification row")
        .get("forward_status")
}
