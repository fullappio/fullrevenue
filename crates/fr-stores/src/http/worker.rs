//! The wasm32 adapter: `worker::Fetch` inside a Cloudflare Worker.
//!
//! It mirrors the native adapter: 15 seconds for the whole exchange (a `worker::Delay` races the
//! fetch), redirects in manual mode so a 3xx is reported as the 3xx rather than followed, and the
//! `Retry-After` header preserved for Apple. There is no `SystemTime` and no thread: the timeout is
//! a runtime timer, and the token caches use a `RefCell` (see `super::cache`).

use std::time::Duration;

use futures_util::future::{Either, select};
use worker::{
    AbortController, Delay, Fetch, Headers, Method, Request, RequestInit, RequestRedirect,
};

use super::{HttpAnswer, HttpCall, HttpError, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT};

/// The `worker::Fetch` client behind every Worker transport.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HttpClient {
    timeout: Duration,
}

impl HttpClient {
    pub(crate) fn new() -> Result<Self, HttpError> {
        Self::with_timeout(REQUEST_TIMEOUT)
    }

    pub(crate) fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self { timeout })
    }

    pub(crate) fn timeout(&self) -> Duration {
        self.timeout
    }

    pub(crate) async fn execute(&self, call: HttpCall) -> Result<HttpAnswer, String> {
        let HttpCall {
            method,
            url,
            headers,
            body,
        } = call;
        let method = match method {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            other => return Err(format!("the {other} method is not supported")),
        };
        let mut init = RequestInit::new();
        init.with_method(method);
        // Manual: a store redirect is a response with a 3xx status, never a second request.
        init.with_redirect(RequestRedirect::Manual);
        let header_list = Headers::new();
        for (name, value) in headers {
            header_list
                .set(&name, &value)
                .map_err(|_| format!("the {name} header value is not a valid HTTP header value"))?;
        }
        init.with_headers(header_list);
        if let Some(body) = body {
            init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(&body)));
        }
        let request = Request::new_with_init(&url, &init).map_err(|error| error.to_string())?;
        let fetch = Fetch::Request(request);
        // Abort the in-flight fetch when the timer wins, so the Worker does not keep a socket
        // open after the caller has been told the request timed out.
        let controller = AbortController::default();
        let signal = controller.signal();
        let send = fetch.send_with_signal(&signal);
        let timeout = Delay::from(self.timeout);
        futures_util::pin_mut!(send, timeout);
        let response = match select(send, timeout).await {
            Either::Left((result, _)) => result.map_err(|error| error.to_string())?,
            Either::Right(((), _)) => {
                controller.abort();
                return Err(format!(
                    "the request timed out after {} ms",
                    self.timeout.as_millis()
                ));
            }
        };
        let mut response = response;
        let status = response.status_code();
        let retry_after = response.headers().get("retry-after").ok().flatten();
        let body = response
            .text()
            .await
            .map_err(|error| format!("the response body could not be read: {error}"))?;
        if body.len() > MAX_RESPONSE_BYTES {
            return Err(format!(
                "the response body is larger than {MAX_RESPONSE_BYTES} bytes"
            ));
        }
        Ok(HttpAnswer {
            status,
            body,
            retry_after,
        })
    }
}
