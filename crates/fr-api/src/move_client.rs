//! The outbound HTTP seam a project move uses (source -> target import API).
//!
//! The TypeScript passes `HttpTarget` a `fetch` (`packages/importer/src/move/clients.ts`); the
//! Worker and self-host adapters inject `worker::Fetch`/`reqwest`, and tests inject a fake. Requests
//! carry raw bytes (archive files are gzipped JSON Lines), unlike the webhook transport's text body.

use std::future::Future;
use std::pin::Pin;

/// One request to the target server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveHttpRequest {
    pub method: String,
    pub url: String,
    /// In the order the caller set them (`authorization`, `content-type`, …).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The target's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveHttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A failed request (connection, DNS, timeout) before any answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveHttpError {
    pub message: String,
}

/// The boxed future the transport returns. It is `Send`: the move runs inside axum handlers and
/// middleware, whose futures must be `Send` even on wasm32. A Worker adapter wraps its JS promise
/// in a sendable future (the real transport is a later adapter block).
pub type MoveHttpFuture<'a> =
    Pin<Box<dyn Future<Output = Result<MoveHttpResponse, MoveHttpError>> + Send + 'a>>;

/// The network seam: `worker::Fetch` on Workers, `reqwest` self-hosted, a fake in tests.
pub trait MoveTransport: Send + Sync {
    fn send<'a>(&'a self, request: MoveHttpRequest) -> MoveHttpFuture<'a>;
}
