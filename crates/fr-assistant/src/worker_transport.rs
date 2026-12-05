//! The wasm32 adapters: `worker::Fetch` for HTTP providers and the `AI` binding for Workers AI.
//!
//! A Cargo feature cannot say "wasm32 only", so the adapters are selected by target: this module
//! is compiled exactly when `cargo check --target wasm32-unknown-unknown` runs, which is the gate
//! that proves the Worker surface. [`WorkerFetchTransport`] shapes the same
//! [`ModelHttpRequest`](crate::providers::ModelHttpRequest) the host adapter sends, and
//! [`WorkersAiTransport`] sends the canonical request through `Ai::run_bytes`, which returns the
//! binding's streaming `ReadableStream` as a [`ByteStream`].
//!
//! The `AI` binding cannot carry an abort signal in workers-rs 0.9. Stop still works: the turn
//! loop stops reading, dropping the JavaScript stream, and the runtime cancels the read.

use std::future::Future;

use futures::StreamExt;
use worker::{
    AbortController, Delay, Fetch, Headers, Method, Request, RequestInit, RequestRedirect,
};

use crate::providers::{
    AssistantModel, ModelRequest, Provider, build_http_request, build_workers_ai_input,
};
use crate::transport::{
    ByteStream, MODEL_STREAM_TIMEOUT_SECS, ModelResponse, ModelTransport, TransportError,
};

/// The Worker's `fetch`-based transport for the HTTP providers.
#[derive(Debug, Clone, Copy, Default)]
pub struct WorkerFetchTransport;

impl WorkerFetchTransport {
    pub fn new() -> Self {
        Self
    }
}

impl ModelTransport for WorkerFetchTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let http = build_http_request(model, request);
        async move {
            let http = http.map_err(|error| TransportError::Config(error.to_string()))?;
            let mut init = RequestInit::new();
            init.with_method(Method::Post);
            // A model endpoint must not bounce the request to another host.
            init.with_redirect(RequestRedirect::Manual);
            let headers = Headers::new();
            for (name, value) in &http.headers {
                headers
                    .set(name, value)
                    .map_err(|_| TransportError::Config(format!("invalid {name} header")))?;
            }
            init.with_headers(headers);
            init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(
                &String::from_utf8_lossy(&http.body),
            )));
            let request = Request::new_with_init(&http.url, &init)
                .map_err(|error| TransportError::Config(error.to_string()))?;

            // The whole step may take minutes; the Worker's timer races the fetch so a stuck
            // provider cannot hold the Durable Object's event open forever.
            let controller = AbortController::default();
            let signal = controller.signal();
            let fetch = Fetch::Request(request);
            let send = fetch.send_with_signal(&signal);
            let timeout = Delay::from(std::time::Duration::from_secs(MODEL_STREAM_TIMEOUT_SECS));
            futures::pin_mut!(send, timeout);
            let mut response = match futures::future::select(send, timeout).await {
                futures::future::Either::Left((result, _)) => {
                    result.map_err(|error| TransportError::Network(error.to_string()))?
                }
                futures::future::Either::Right(((), _)) => {
                    controller.abort();
                    return Err(TransportError::Timeout);
                }
            };

            let status = response.status_code();
            if !(200..300).contains(&status) {
                let message = response
                    .text()
                    .await
                    .map(|text| {
                        text.chars()
                            .take(crate::transport::MAX_ERROR_BODY_BYTES)
                            .collect()
                    })
                    .unwrap_or_default();
                return Err(TransportError::Status { status, message });
            }
            let body = response
                .stream()
                .map_err(|error| TransportError::Body(error.to_string()))?;
            Ok(ModelResponse {
                status,
                body: Box::pin(
                    body.map(|chunk| {
                        chunk.map_err(|error| TransportError::Body(error.to_string()))
                    }),
                ),
            })
        }
    }
}

/// The `AI` binding transport for Workers AI text generation.
///
/// `Ai::run_bytes` is the only streaming entry point in workers-rs 0.9: it passes the input to the
/// binding and returns the `ReadableStream` the model produced. With `stream: true` in the input
/// that stream is the model's SSE body, which [`crate::dialect`] decodes like any other provider.
pub struct WorkersAiTransport {
    ai: worker::Ai,
    model: Option<String>,
}

impl WorkersAiTransport {
    /// Bind to the Worker's `AI` binding (`env.ai("AI")` in the Worker entry).
    pub fn new(env: &worker::Env, binding: &str) -> Result<Self, TransportError> {
        let ai = env
            .ai(binding)
            .map_err(|error| TransportError::Config(format!("no {binding} binding: {error}")))?;
        Ok(Self { ai, model: None })
    }

    /// Use this model id instead of the one the selection returned (a test hook; production uses
    /// the selected model).
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }
}

impl ModelTransport for WorkersAiTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let input = build_workers_ai_input(request);
        let model_id = self.model.clone().unwrap_or_else(|| model.model.clone());
        let provider = model.provider;
        async move {
            if provider != Provider::WorkersAi {
                return Err(TransportError::Config(format!(
                    "the Workers AI binding cannot call {}",
                    provider.label()
                )));
            }
            let stream = self
                .ai
                .run_bytes(&model_id, input)
                .await
                .map_err(|error| TransportError::Network(error.to_string()))?;
            let body: ByteStream = Box::pin(
                stream.map(|chunk| chunk.map_err(|error| TransportError::Body(error.to_string()))),
            );
            Ok(ModelResponse { status: 200, body })
        }
    }
}
