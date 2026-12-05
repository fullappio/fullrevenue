//! The store transports: one thin adapter per store over a shared HTTP client.
//!
//! Each adapter exists twice at the source level — `reqwest` on native targets, `worker::Fetch` on
//! wasm32 — but this module presents the same types (`AppleHttp`, `PlayHttp`, `StripeHttp`,
//! `PaddleHttp`) and the same constructors on both. The clients in `crate::apple`, `crate::google`,
//! `crate::stripe` and `crate::paddle` therefore do not know which runtime they run on.

use std::time::Duration;

use crate::apple::api::{AppleRequest, AppleResponse, AppleTransport};
use crate::google::api::{PlayRequest, PlayResponse, PlayTransport};
use crate::paddle::api::{PaddleRequest, PaddleResponse, PaddleTransport};
use crate::stripe::api::{StripeRequest, StripeResponse, StripeTransport};

use super::oauth::{TokenRequest, TokenResponse, TokenTransport};
use super::{HttpCall, HttpError};

#[cfg(not(target_arch = "wasm32"))]
use super::native::HttpClient;
#[cfg(target_arch = "wasm32")]
use super::worker::HttpClient;

/// The `Accept` every store's JSON API is sent.
const ACCEPT_JSON: &str = "application/json";
/// Apple and Play send JSON bodies; Stripe's builder already names its form encoding.
const CONTENT_TYPE_JSON: &str = "application/json";

/// The App Store Server API over the platform HTTP client.
#[derive(Debug, Clone)]
pub struct AppleHttp {
    client: HttpClient,
}

impl AppleHttp {
    /// The default adapter: a 15-second whole-request timeout and no redirects.
    pub fn new() -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new()?,
        })
    }

    /// The same adapter with another timeout (tests use a short one).
    pub fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::with_timeout(timeout)?,
        })
    }

    /// The timeout a slow call is reported with.
    pub fn timeout(&self) -> Duration {
        self.client.timeout()
    }
}

impl AppleTransport for AppleHttp {
    async fn send(&self, request: AppleRequest) -> Result<AppleResponse, String> {
        let AppleRequest {
            method,
            url,
            bearer_token,
            body,
        } = request;
        let mut headers = Vec::with_capacity(3);
        headers.push(("authorization".to_owned(), format!("Bearer {bearer_token}")));
        headers.push(("accept".to_owned(), ACCEPT_JSON.to_owned()));
        if body.is_some() {
            headers.push(("content-type".to_owned(), CONTENT_TYPE_JSON.to_owned()));
        }
        let answer = self
            .client
            .execute(HttpCall {
                method: method.as_str(),
                url,
                headers,
                body,
            })
            .await?;
        Ok(AppleResponse {
            status: answer.status,
            body: answer.body,
            retry_after: answer.retry_after,
        })
    }
}

/// The Play Developer API over the platform HTTP client.
#[derive(Debug, Clone)]
pub struct PlayHttp {
    client: HttpClient,
}

impl PlayHttp {
    /// The default adapter: a 15-second whole-request timeout and no redirects.
    pub fn new() -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new()?,
        })
    }

    /// The same adapter with another timeout (tests use a short one).
    pub fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::with_timeout(timeout)?,
        })
    }

    pub fn timeout(&self) -> Duration {
        self.client.timeout()
    }
}

impl PlayTransport for PlayHttp {
    async fn send(&self, request: PlayRequest) -> Result<PlayResponse, String> {
        let PlayRequest {
            method,
            url,
            access_token,
            body,
        } = request;
        let mut headers = Vec::with_capacity(3);
        headers.push(("authorization".to_owned(), format!("Bearer {access_token}")));
        headers.push(("accept".to_owned(), ACCEPT_JSON.to_owned()));
        if body.is_some() {
            // The TypeScript sends an empty JSON body on bodiless POSTs and still names its type.
            headers.push(("content-type".to_owned(), CONTENT_TYPE_JSON.to_owned()));
        }
        let answer = self
            .client
            .execute(HttpCall {
                method: method.as_str(),
                url,
                headers,
                body,
            })
            .await?;
        Ok(PlayResponse {
            status: answer.status,
            body: answer.body,
        })
    }
}

/// The Stripe API over the platform HTTP client.
#[derive(Debug, Clone)]
pub struct StripeHttp {
    client: HttpClient,
}

impl StripeHttp {
    /// The default adapter: a 15-second whole-request timeout and no redirects.
    pub fn new() -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new()?,
        })
    }

    /// The same adapter with another timeout (tests use a short one).
    pub fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::with_timeout(timeout)?,
        })
    }

    pub fn timeout(&self) -> Duration {
        self.client.timeout()
    }
}

impl StripeTransport for StripeHttp {
    async fn send(&self, request: StripeRequest) -> Result<StripeResponse, String> {
        // `headers` already carries the bearer key, the form content type, and Stripe's
        // idempotency, account and version headers; this adapter adds nothing that could change
        // their meaning.
        let headers = request.headers();
        let StripeRequest {
            method, url, body, ..
        } = request;
        let answer = self
            .client
            .execute(HttpCall {
                method: method.as_str(),
                url,
                headers,
                body,
            })
            .await?;
        Ok(StripeResponse {
            status: answer.status,
            body: answer.body,
        })
    }
}

/// The Paddle Billing API over the platform HTTP client.
#[derive(Debug, Clone)]
pub struct PaddleHttp {
    client: HttpClient,
}

impl PaddleHttp {
    /// The default adapter: a 15-second whole-request timeout and no redirects.
    pub fn new() -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new()?,
        })
    }

    /// The same adapter with another timeout (tests use a short one).
    pub fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::with_timeout(timeout)?,
        })
    }

    pub fn timeout(&self) -> Duration {
        self.client.timeout()
    }
}

impl PaddleTransport for PaddleHttp {
    async fn send(&self, request: PaddleRequest) -> Result<PaddleResponse, String> {
        // `headers` carries the bearer key, `Paddle-Version: 1` and the JSON content type.
        let headers = request.headers();
        let PaddleRequest {
            method, url, body, ..
        } = request;
        let answer = self
            .client
            .execute(HttpCall {
                method: method.as_str(),
                url,
                headers,
                body,
            })
            .await?;
        Ok(PaddleResponse {
            status: answer.status,
            body: answer.body,
        })
    }
}

/// Google's OAuth token endpoint over the platform HTTP client, for [`super::GoogleServiceAccount`].
#[derive(Debug, Clone)]
pub struct TokenHttp {
    client: HttpClient,
}

impl TokenHttp {
    /// The default adapter: a 15-second whole-request timeout and no redirects.
    pub fn new() -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new()?,
        })
    }

    /// The same adapter with another timeout (tests use a short one).
    pub fn with_timeout(timeout: Duration) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::with_timeout(timeout)?,
        })
    }

    pub fn timeout(&self) -> Duration {
        self.client.timeout()
    }
}

impl TokenTransport for TokenHttp {
    async fn send(&self, request: TokenRequest) -> Result<TokenResponse, String> {
        let content_type = request.content_type().to_owned();
        let answer = self
            .client
            .execute(HttpCall {
                method: "POST",
                url: request.url,
                headers: vec![
                    ("content-type".to_owned(), content_type),
                    ("accept".to_owned(), ACCEPT_JSON.to_owned()),
                ],
                body: Some(request.body),
            })
            .await?;
        Ok(TokenResponse {
            status: answer.status,
            body: answer.body,
        })
    }
}
