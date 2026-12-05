//! In-crate test double for [`crate::api::FullRevenueApi`].
//!
//! It records every request and answers from a closure. Tests can therefore pin
//! the exact method, path, query parameters, body and error mapping without a
//! socket, a server or an API key. This module is only compiled for unit tests.

use std::fmt;
use std::sync::Mutex;

use serde_json::Value;

use crate::api::{ApiError, ApiFuture, FullRevenueApi};

/// The HTTP method a tool used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallMethod {
    /// A read.
    Get,
    /// A write.
    Post,
}

/// One recorded request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    /// The method.
    pub(crate) method: CallMethod,
    /// The path, already percent-encoded by the tool.
    pub(crate) path: String,
    /// Query parameters in the order the tool appended them.
    pub(crate) query: Vec<(String, String)>,
    /// The JSON body of a POST.
    pub(crate) body: Option<Value>,
}

type Handler =
    Box<dyn Fn(&str, &[(String, String)]) -> Result<Value, ApiError> + Send + Sync + 'static>;

/// A fake API that records calls and answers with a closure.
///
/// The same closure answers reads and writes; write tests inspect the recorded
/// method and body rather than the answer.
pub(crate) struct FakeApi {
    calls: Mutex<Vec<Call>>,
    handler: Handler,
}

impl fmt::Debug for FakeApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeApi")
            .field(
                "calls",
                &self.calls.lock().map(|calls| calls.len()).unwrap_or(0),
            )
            .finish()
    }
}

impl FakeApi {
    /// Answers every request through `handler`.
    pub(crate) fn new<F>(handler: F) -> Self
    where
        F: Fn(&str, &[(String, String)]) -> Result<Value, ApiError> + Send + Sync + 'static,
    {
        Self {
            calls: Mutex::new(Vec::new()),
            handler: Box::new(handler),
        }
    }

    /// Answers every request with a clone of `value`.
    pub(crate) fn returning(value: Value) -> Self {
        Self::new(move |_, _| Ok(value.clone()))
    }

    /// Fails every request with a clone of `error`.
    pub(crate) fn failing(error: ApiError) -> Self {
        Self::new(move |_, _| Err(error.clone()))
    }

    /// Every request so far, in order.
    pub(crate) fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("fake API call lock").clone()
    }

    fn record(
        &self,
        method: CallMethod,
        path: &str,
        query: &[(String, String)],
        body: Option<Value>,
    ) {
        self.calls.lock().expect("fake API call lock").push(Call {
            method,
            path: path.to_owned(),
            query: query.to_vec(),
            body,
        });
    }
}

impl FullRevenueApi for FakeApi {
    fn get<'a>(&'a self, path: &'a str, query: &'a [(String, String)]) -> ApiFuture<'a> {
        self.record(CallMethod::Get, path, query, None);
        let result = (self.handler)(path, query);
        Box::pin(async move { result })
    }

    fn post<'a>(
        &'a self,
        path: &'a str,
        query: &'a [(String, String)],
        body: &'a Value,
    ) -> ApiFuture<'a> {
        self.record(CallMethod::Post, path, query, Some(body.clone()));
        let result = (self.handler)(path, query);
        Box::pin(async move { result })
    }
}
