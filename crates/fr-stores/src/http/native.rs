//! The native adapter: `reqwest` over rustls.
//!
//! One client per adapter (or per [`super::GoogleServiceAccount`]), built with the 15-second
//! timeout the TypeScript store clients use and no redirect following: a store answering a 3xx is
//! reported as the 3xx, never silently followed to another host. `reqwest`'s own errors never
//! include a header, so the bearer tokens and the Stripe key cannot leak through a transport error.

use std::time::Duration;

use reqwest::header::{HeaderName, HeaderValue, RETRY_AFTER};

use super::{HttpAnswer, HttpCall, HttpError, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT, USER_AGENT};

/// The `reqwest` client behind every native transport.
#[derive(Debug, Clone)]
pub(crate) struct HttpClient {
    client: reqwest::Client,
    timeout: Duration,
}

impl HttpClient {
    pub(crate) fn new() -> Result<Self, HttpError> {
        Self::with_timeout(REQUEST_TIMEOUT)
    }

    pub(crate) fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(timeout)
            .connect_timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| HttpError(error.to_string()))?;
        Ok(Self { client, timeout })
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
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| format!("the {method} method is not valid"))?;
        let mut request = self.client.request(method, url);
        for (name, value) in headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| format!("the {name} header name is not valid"))?;
            // Never include the value: it is a bearer token, form body data or a Stripe account.
            let header_value = HeaderValue::from_str(&value)
                .map_err(|_| format!("the {name} header value is not a valid HTTP header value"))?;
            request = request.header(header_name, header_value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| self.transport_error(error))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = response
            .bytes()
            .await
            .map_err(|error| format!("the response body could not be read: {error}"))?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err(format!(
                "the response body is larger than {MAX_RESPONSE_BYTES} bytes"
            ));
        }
        Ok(HttpAnswer {
            status,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            retry_after,
        })
    }

    fn transport_error(&self, error: reqwest::Error) -> String {
        if error.is_timeout() {
            format!(
                "the request timed out after {} ms",
                self.timeout.as_millis()
            )
        } else if error.is_connect() {
            format!("the connection failed: {error}")
        } else if error.is_body() || error.is_decode() {
            format!("the response could not be read: {error}")
        } else {
            error.to_string()
        }
    }
}
