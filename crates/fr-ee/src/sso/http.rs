//! The one seam between the single sign-on modules and the network.
//!
//! Discovery, the token endpoint and DNS over HTTPS all go through [`HttpTransport`]. The Workers
//! adapter implements it with `worker::Fetch`, the self-hosted one with `reqwest`, and tests with a
//! recorded table of answers, so none of the logic in this crate needs a network to be tested.
//!
//! Adapters are responsible for the rules the TypeScript passes to `fetch`: a 10 s timeout for
//! identity provider calls, an 8 s timeout for DoH, and never following a redirect (this crate
//! refuses a 3xx answer itself, but a transport that follows redirects would hide it).

use core::future::Future;

/// The HTTP methods these modules use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
}

impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// A request an adapter turns into its platform's own request type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post(url: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: Vec::new(),
            body: Some(body.into()),
        }
    }

    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// A request header by name, case-insensitively (for adapters and tests).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The part of a response these modules read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }

    /// A JSON answer, as the identity provider and DoH fixtures build them.
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self::new(
            status,
            serde_json::to_vec(value).expect("JSON value serializes"),
        )
    }
}

/// Sends one request. An error is a transport failure (DNS, TCP, TLS, timeout), whose text is shown
/// only in the organization's audit log, never to the person signing in.
pub trait HttpTransport {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, String>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_are_case_insensitive_and_requests_keep_their_body() {
        let request = HttpRequest::post("https://idp.example/token", "a=b")
            .with_header("Content-Type", "application/x-www-form-urlencoded");
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.body.as_deref(), Some("a=b"));
        assert_eq!(
            request.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(request.header("accept"), None);
    }
}
