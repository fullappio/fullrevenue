//! The model transport seam.
//!
//! The turn loop builds a provider-neutral [`ModelRequest`] and
//! hands it to a [`ModelTransport`]. Three adapters implement it:
//!
//! - [`native::ReqwestTransport`](crate::native::ReqwestTransport) — the self-host binary and
//!   tests on the host, over `reqwest` with rustls;
//! - `WorkerFetchTransport` and `WorkersAiTransport` — a Cloudflare Worker,
//!   over `worker::Fetch` and the `AI` binding;
//! - `ScriptedTransport` — tests, offline demos and the e2e server, with no network at all.
//!
//! Errors are mapped here, in one place, so every runtime shows the user the same sentence and
//! never a provider's raw body or a key. Anything after the first byte is the stream's job: a
//! broken stream is [`TransportError::Body`], not a retry of the whole turn.

use std::future::Future;
use std::pin::Pin;

use futures::Stream;

use crate::providers::{AssistantModel, ModelRequest};

/// The model response's bytes, as the provider streams them.
///
/// On the host the stream is `Send` (a tokio task can own it); in a Worker `worker::ByteStream`
/// is a JavaScript future and is not, so the alias deliberately drops the bound there. The turn
/// loop runs in the same task either way.
#[cfg(not(target_arch = "wasm32"))]
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, TransportError>> + Send>>;

#[cfg(target_arch = "wasm32")]
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, TransportError>>>>;

/// How long one model step's HTTP stream may take, whole-request (connect, headers and body).
pub const MODEL_STREAM_TIMEOUT_SECS: u64 = 180;

/// The most of an error body read before it is reported, so a hostile endpoint cannot make the
/// Worker allocate its whole answer.
pub const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

/// Where a model response's bytes come from.
///
/// The returned future is `Send` on the host (the self-host route spawns the turn) and not on
/// wasm32 (`worker::Fetch` returns a JavaScript promise, which is not `Send`).
#[cfg(not(target_arch = "wasm32"))]
pub trait ModelTransport {
    /// Send one request. The returned [`ModelResponse`] carries the status and a byte stream; the
    /// transport has already refused a non-2xx status with [`TransportError::Status`].
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> + Send;
}

#[cfg(target_arch = "wasm32")]
pub trait ModelTransport {
    /// Send one request. The returned [`ModelResponse`] carries the status and a byte stream; the
    /// transport has already refused a non-2xx status with [`TransportError::Status`].
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>>;
}

/// A started model response.
pub struct ModelResponse {
    /// The HTTP status (200 for the Workers AI binding).
    pub status: u16,
    pub body: ByteStream,
}

impl std::fmt::Debug for ModelResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A byte stream has no useful Debug output and may hold the answer.
        f.debug_struct("ModelResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Why a model call could not start or finish.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// DNS, TLS, connection reset, a broken chunk, …
    #[error("the model provider could not be reached: {0}")]
    Network(String),
    /// The provider did not answer (or stopped streaming) within the timeout.
    #[error("the model provider did not answer in time")]
    Timeout,
    /// A non-2xx answer. `message` is at most [`MAX_ERROR_BODY_BYTES`] of the provider's body.
    #[error("the model provider answered HTTP {status}: {message}")]
    Status { status: u16, message: String },
    /// The provider's response body could not be read as bytes.
    #[error("the model response could not be read: {0}")]
    Body(String),
    /// The request could not be built (no key for the provider, the Workers AI binding asked of an
    /// HTTP transport, …). A server configuration problem, never the user's fault.
    #[error("the model request could not be built: {0}")]
    Config(String),
}

impl TransportError {
    /// The sentence the chat shows for this error.
    ///
    /// Never the provider's raw body (which can echo a key or an internal URL): the status maps to
    /// a short explanation, and a 4xx's own words are included only after being cleaned and cut.
    pub fn user_message(&self) -> String {
        match self {
            Self::Timeout => "The model took too long to answer. Try again.".to_owned(),
            Self::Network(_) => "The model provider could not be reached. Try again.".to_owned(),
            Self::Body(_) => "The model's answer was interrupted. Try again.".to_owned(),
            Self::Config(_) => {
                "FullRevenue AI is not set up correctly on this server. Check the model settings."
                    .to_owned()
            }
            Self::Status { status, message } => match status {
                401 | 403 => {
                    "The model provider refused the API key. Check the provider key on this server."
                        .to_owned()
                }
                404 => {
                    "The model or the provider was not found. Check FULLREVENUE_ASSISTANT_MODEL."
                        .to_owned()
                }
                408 => "The model provider timed out. Try again.".to_owned(),
                429 => "The model provider is rate limiting this server. Try again in a moment."
                    .to_owned(),
                400 | 422 => format!(
                    "The model provider rejected the request: {}",
                    sanitize_provider_message(message)
                ),
                500..=599 => "The model provider is unavailable right now. Try again.".to_owned(),
                _ => "The model provider answered with an error. Try again.".to_owned(),
            },
        }
    }

    /// Whether asking again may work: timeouts, network failures, rate limits and provider 5xx.
    /// A configuration error or a refused key never fixes itself.
    pub fn retryable(&self) -> bool {
        match self {
            Self::Timeout | Self::Network(_) | Self::Body(_) => true,
            Self::Config(_) => false,
            Self::Status { status, .. } => matches!(status, 408 | 429 | 500..=599),
        }
    }

    /// A short, log-safe description (no body).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Network(_) => "network",
            Self::Timeout => "timeout",
            Self::Status { status, .. } => match status {
                401 | 403 => "unauthorized",
                404 => "not_found",
                429 => "rate_limited",
                500..=599 => "unavailable",
                _ => "bad_request",
            },
            Self::Body(_) => "body",
            Self::Config(_) => "config",
        }
    }
}

/// One line of the provider's own words, cleaned for a chat bubble: control characters removed,
/// whitespace collapsed, at most 300 characters. The provider's body is JSON; if it names a
/// `message`, that is used, else the text is shown as-is.
fn sanitize_provider_message(message: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(message)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .or_else(|| value.get("message"))
                .and_then(|message| message.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| message.to_owned());
    let cleaned: String = message
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let one_line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = one_line.chars();
    let head: String = chars.by_ref().take(300).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else if one_line.is_empty() {
        "no details were given".to_owned()
    } else {
        one_line
    }
}

/// A test double for [`ModelTransport`]: answers each call with scripted bytes or an error.
///
/// Always available: the turn loop's tests use it to feed real SSE chunks (split frames,
/// malformed JSON, provider errors, timeouts) with no network, and the Durable Object can use it
/// behind `FULLREVENUE_ASSISTANT_FAKE=1`.
#[derive(Debug, Default)]
pub struct ScriptedTransport {
    scripts: std::sync::Mutex<std::collections::VecDeque<Script>>,
    requests: std::sync::Mutex<Vec<(AssistantModel, ModelRequest)>>,
}

/// One scripted answer.
#[derive(Debug)]
pub enum Script {
    /// The response bytes, then an optional stream error (a timeout mid-stream, a reset, …).
    Bytes(Vec<Result<Vec<u8>, TransportError>>),
    /// A non-2xx answer with this status and body.
    Status(u16, String),
}

impl ScriptedTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a successful answer made of these byte chunks (each chunk may split a frame).
    pub fn then_bytes(self, chunks: Vec<Vec<u8>>) -> Self {
        self.then_script(Script::Bytes(
            chunks.into_iter().map(Ok).collect::<Vec<_>>(),
        ))
    }

    /// Queue an answer whose stream fails after these chunks (for example a timeout).
    pub fn then_stream_error(self, chunks: Vec<Vec<u8>>, error: TransportError) -> Self {
        let mut results: Vec<Result<Vec<u8>, TransportError>> =
            chunks.into_iter().map(Ok).collect();
        results.push(Err(error));
        self.then_script(Script::Bytes(results))
    }

    /// Queue a non-2xx answer.
    pub fn then_status(self, status: u16, message: impl Into<String>) -> Self {
        self.then_script(Script::Status(status, message.into()))
    }

    fn then_script(self, script: Script) -> Self {
        self.scripts
            .lock()
            .expect("the scripted transport lock is not poisoned")
            .push_back(script);
        self
    }

    /// Every request that was sent, in order, with the model it was built for.
    pub fn requests(&self) -> Vec<(AssistantModel, ModelRequest)> {
        self.requests
            .lock()
            .expect("the scripted transport lock is not poisoned")
            .clone()
    }
}

impl ModelTransport for ScriptedTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let script = self
            .scripts
            .lock()
            .expect("the scripted transport lock is not poisoned")
            .pop_front();
        self.requests
            .lock()
            .expect("the scripted transport lock is not poisoned")
            .push((model.clone(), request.clone()));
        let script = script.unwrap_or(Script::Status(
            500,
            "the scripted transport has no answer left".to_owned(),
        ));
        async move {
            match script {
                Script::Status(status, message) => Err(TransportError::Status { status, message }),
                Script::Bytes(chunks) => Ok(ModelResponse {
                    status: 200,
                    body: Box::pin(futures::stream::iter(chunks)),
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_short_user_messages_without_the_provider_body() {
        let timeout = TransportError::Timeout;
        assert_eq!(
            timeout.user_message(),
            "The model took too long to answer. Try again."
        );
        assert!(timeout.retryable());

        let unauthorized = TransportError::Status {
            status: 401,
            message: r#"{"error":{"message":"Incorrect API key provided: sk-live-123"}}"#
                .to_owned(),
        };
        let text = unauthorized.user_message();
        assert!(text.contains("refused the API key"), "{text}");
        assert!(!text.contains("sk-live-123"), "{text}");
        assert!(!unauthorized.retryable());
        assert_eq!(unauthorized.code(), "unauthorized");

        let rate_limited = TransportError::Status {
            status: 429,
            message: String::new(),
        };
        assert!(rate_limited.retryable());
        assert_eq!(rate_limited.code(), "rate_limited");

        let unavailable = TransportError::Status {
            status: 503,
            message: String::new(),
        };
        assert!(unavailable.retryable());
        assert_eq!(
            unavailable.user_message(),
            "The model provider is unavailable right now. Try again."
        );

        let config = TransportError::Config("no key".to_owned());
        assert!(!config.retryable());
        assert!(config.user_message().contains("not set up correctly"));
    }

    #[test]
    fn a_bad_request_shows_the_providers_cleaned_message() {
        let error = TransportError::Status {
            status: 400,
            message:
                r#"{"error":{"message":"\n  max_tokens must be\n positive at https://internal.example.com"}}"#
                    .to_owned(),
        };
        let text = error.user_message();
        assert!(text.contains("max_tokens must be positive"), "{text}");
        assert!(!text.contains('\n'), "{text}");
        assert!(!error.retryable());
        assert_eq!(error.code(), "bad_request");
    }

    #[test]
    fn a_non_json_error_body_is_cut_and_made_single_line() {
        let error = TransportError::Status {
            status: 422,
            message: format!("bad\trequest {}", "x".repeat(1_000)),
        };
        let text = error.user_message();
        assert!(
            text.chars().count()
                <= "The model provider rejected the request: ".chars().count() + 301
        );
        assert!(!text.contains('\t'));
    }

    #[test]
    fn an_empty_error_body_still_says_something() {
        let error = TransportError::Status {
            status: 400,
            message: "   ".to_owned(),
        };
        assert!(error.user_message().contains("no details were given"));
    }
}
