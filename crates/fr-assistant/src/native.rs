//! The host adapter: `reqwest` with rustls, used by the self-host binary and by the crate's
//! tests that want a real HTTP client (the turn loop's tests use `ScriptedTransport` instead).
//!
//! Redirects are not followed (a model endpoint must not bounce the request to another host),
//! the key never reaches a log line, and the timeout covers the whole step including the stream.
//! A non-2xx status is read up to [`MAX_ERROR_BODY_BYTES`] and reported as
//! [`TransportError::Status`] so [`TransportError::user_message`] can explain it.

use std::future::Future;
use std::time::Duration;

use futures::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

use crate::providers::{AssistantModel, ModelRequest, build_http_request};
use crate::transport::{
    MAX_ERROR_BODY_BYTES, MODEL_STREAM_TIMEOUT_SECS, ModelResponse, ModelTransport, TransportError,
};

/// The `User-Agent` every model request carries.
pub const USER_AGENT: &str = concat!("fullrevenue-assistant/", env!("CARGO_PKG_VERSION"));

/// How long opening the connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The `reqwest` transport.
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// The production adapter: a 180-second whole-step timeout and no redirects.
    pub fn new() -> Result<Self, TransportError> {
        Self::with_timeout(Duration::from_secs(MODEL_STREAM_TIMEOUT_SECS))
    }

    /// The same adapter with an explicit timeout, for a proxy or a test.
    pub fn with_timeout(timeout: Duration) -> Result<Self, TransportError> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT)
            .build()
            .map_err(|error| TransportError::Config(error.to_string()))?;
        Ok(Self { client })
    }
}

impl ModelTransport for ReqwestTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let http = build_http_request(model, request);
        let client = self.client.clone();
        async move {
            let http = http.map_err(|error| TransportError::Config(error.to_string()))?;
            let mut headers = HeaderMap::with_capacity(http.headers.len());
            for (name, value) in &http.headers {
                let name = HeaderName::from_bytes(name.as_bytes())
                    .map_err(|error| TransportError::Config(error.to_string()))?;
                let value = HeaderValue::from_str(value)
                    .map_err(|_| TransportError::Config(format!("invalid {name} header")))?;
                headers.insert(name, value);
            }
            let response = client
                .post(&http.url)
                .headers(headers)
                .body(http.body)
                .send()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        TransportError::Timeout
                    } else {
                        TransportError::Network(error.to_string())
                    }
                })?;

            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                let message = read_error_body(response).await;
                return Err(TransportError::Status { status, message });
            }
            let body = response.bytes_stream().map(|chunk| {
                chunk.map(|bytes| bytes.to_vec()).map_err(|error| {
                    if error.is_timeout() {
                        TransportError::Timeout
                    } else {
                        TransportError::Network(error.to_string())
                    }
                })
            });
            Ok(ModelResponse {
                status,
                body: Box::pin(body),
            })
        }
    }
}

/// Read at most [`MAX_ERROR_BODY_BYTES`] of an error response, even if the peer keeps sending.
async fn read_error_body(response: reqwest::Response) -> String {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(bytes) = chunk else {
            break;
        };
        let take = MAX_ERROR_BODY_BYTES
            .saturating_sub(body.len())
            .min(bytes.len());
        body.extend_from_slice(&bytes[..take]);
        if body.len() >= MAX_ERROR_BODY_BYTES {
            break;
        }
    }
    String::from_utf8_lossy(&body).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{ApiKey, Provider};

    #[test]
    fn the_adapter_builds_and_never_prints_the_key() {
        let transport = ReqwestTransport::with_timeout(Duration::from_millis(50));
        assert!(transport.is_ok(), "{:?}", transport.err());
        let model = AssistantModel {
            provider: Provider::OpenAi,
            model: "gpt-6-astra".to_owned(),
            vision: true,
            reasoning: None,
            base_url: "http://127.0.0.1:9".to_owned(),
            api_key: Some(ApiKey::new("sk-test")),
        };
        // The transport's Debug output holds the client, never the key.
        let debug = format!("{:?}", transport.unwrap());
        assert!(!debug.contains("sk-test"), "{debug}");
        assert_eq!(model.api_key.as_ref().unwrap().expose(), "sk-test");
    }

    #[test]
    fn a_workers_ai_model_asked_of_an_http_transport_is_a_config_error() {
        let transport = ReqwestTransport::with_timeout(Duration::from_millis(50)).unwrap();
        let model = AssistantModel {
            provider: Provider::WorkersAi,
            model: "@cf/moonshotai/kimi-k2.6".to_owned(),
            vision: true,
            reasoning: None,
            base_url: String::new(),
            api_key: None,
        };
        let request = ModelRequest {
            instructions: String::new(),
            messages: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: 10,
        };
        let error = futures::executor::block_on(transport.send(&model, &request)).unwrap_err();
        assert!(matches!(error, TransportError::Config(_)), "{error}");
    }
}
