//! The Worker's move transport: `worker::Fetch` against the destination's import API.
//!
//! The `Authorization: Bearer fri_…` header the move built travels untouched, redirects are not
//! followed (`RequestRedirect::Error`), and the whole request is bounded at 15 seconds with an
//! `AbortController`, like `HttpTarget`'s `fetch` in the TypeScript.

use std::time::Duration;

use fr_api::{MoveHttpError, MoveHttpFuture, MoveHttpRequest, MoveHttpResponse, MoveTransport};
use futures_util::future::{Either, select};
use worker::send::SendFuture;

/// The whole-request timeout, as `fr-stores` gives every store call.
pub const MOVE_TIMEOUT: Duration = Duration::from_secs(15);

/// Stateless: the request's own headers carry the import token.
#[derive(Default)]
pub struct WorkerMoveTransport {
    /// Added only when the caller set no `authorization` header.
    token: Option<String>,
}

impl WorkerMoveTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a bearer token to requests that carry none. The move always sets its own, so this is
    /// for a caller that hands the transport a bare request.
    #[allow(dead_code)]
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }
}

impl MoveTransport for WorkerMoveTransport {
    fn send<'a>(&'a self, request: MoveHttpRequest) -> MoveHttpFuture<'a> {
        Box::pin(SendFuture::new(async move {
            let method = match request.method.as_str() {
                "GET" => worker::Method::Get,
                "POST" => worker::Method::Post,
                "PUT" => worker::Method::Put,
                "PATCH" => worker::Method::Patch,
                "DELETE" => worker::Method::Delete,
                "HEAD" => worker::Method::Head,
                other => {
                    return Err(MoveHttpError {
                        message: format!("the {other} method is not supported"),
                    });
                }
            };
            let headers = worker::Headers::new();
            let mut has_authorization = false;
            for (name, value) in &request.headers {
                has_authorization |= name.eq_ignore_ascii_case("authorization");
                headers.set(name, value).map_err(|error| MoveHttpError {
                    message: format!("the {name} header is not valid: {error}"),
                })?;
            }
            if !has_authorization && let Some(token) = &self.token {
                headers
                    .set("authorization", &format!("Bearer {token}"))
                    .map_err(|error| MoveHttpError {
                        message: format!("the authorization header is not valid: {error}"),
                    })?;
            }
            let mut init = worker::RequestInit::new();
            init.with_method(method);
            init.with_headers(headers);
            init.with_redirect(worker::RequestRedirect::Error);
            if !request.body.is_empty() {
                let body = js_sys::Uint8Array::from(request.body.as_slice());
                init.with_body(Some(body.into()));
            }
            let url = worker::Request::new_with_init(&request.url, &init).map_err(|error| {
                MoveHttpError {
                    message: format!("the destination URL is not valid: {error}"),
                }
            })?;
            let controller = worker::AbortController::default();
            let signal = controller.signal();
            let fetch = worker::Fetch::Request(url);
            let send = fetch.send_with_signal(&signal);
            let timeout = worker::Delay::from(MOVE_TIMEOUT);
            futures_util::pin_mut!(send, timeout);
            let mut response = match select(send, timeout).await {
                Either::Left((Ok(response), _)) => response,
                Either::Left((Err(error), _)) => {
                    return Err(MoveHttpError {
                        message: error.to_string(),
                    });
                }
                Either::Right(((), _)) => {
                    controller.abort();
                    return Err(MoveHttpError {
                        message: format!(
                            "the destination timed out after {} s",
                            MOVE_TIMEOUT.as_secs()
                        ),
                    });
                }
            };
            let status = response.status_code();
            let headers = response.headers().entries().collect();
            let body = response.bytes().await.map_err(|error| MoveHttpError {
                message: format!("the destination answer could not be read: {error}"),
            })?;
            Ok(MoveHttpResponse {
                status,
                headers,
                body,
            })
        }))
    }
}
