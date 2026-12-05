//! The paywall and funnel AI on the Worker (`services/paywall-ai.ts`): the keyed providers send
//! through `fetch` ([`AiFetch`]), and without a key the `AI` binding runs Kimi K2.6
//! ([`WorkerAi`], used by [`fr_api::paywall_ai::WorkersAiModel`]).
//!
//! `worker::Fetch` and `Ai::run` return JS promises (`!Send`); the isolate is single-threaded, so
//! both are wrapped in [`SendFuture`] like every other Worker seam, and the binding is kept in a
//! [`SendWrapper`].

use std::sync::Arc;
use std::time::Duration;

use fr_api::paywall_ai::{AiFuture, AiHttp, AiHttpRequest, AiHttpResponse, WorkersAiRun};
use futures_util::future::{Either, select};
use serde_json::Value;
use worker::Env;
use worker::send::{SendFuture, SendWrapper};

/// `fetch` with a 120-second race, the whole body read.
pub struct AiFetch;

impl AiHttp for AiFetch {
    fn post(&self, request: AiHttpRequest) -> AiFuture<'_, Result<AiHttpResponse, String>> {
        Box::pin(SendFuture::new(async move {
            let send = Box::pin(crate::export_fetch(
                "POST",
                &request.url,
                &request.headers,
                request.body.into_bytes(),
            ));
            let timeout = Box::pin(worker::Delay::from(Duration::from_secs(
                fr_api::paywall_ai::TIMEOUT_SECONDS,
            )));
            match select(send, timeout).await {
                Either::Left((result, _)) => {
                    let (status, _, body) = result?;
                    Ok(AiHttpResponse {
                        status,
                        body: String::from_utf8_lossy(&body).into_owned(),
                    })
                }
                Either::Right(_) => Err("The language model did not answer in time.".to_owned()),
            }
        }))
    }
}

/// The `AI` binding's `run`.
pub struct WorkerAi {
    ai: SendWrapper<worker::Ai>,
}

impl WorkersAiRun for WorkerAi {
    fn run<'a>(&'a self, model: &'a str, input: Value) -> AiFuture<'a, Result<Value, String>> {
        Box::pin(SendFuture::new(async move {
            let run = Box::pin(self.ai.run::<Value, Value>(model, input));
            let timeout = Box::pin(worker::Delay::from(Duration::from_secs(
                fr_api::paywall_ai::TIMEOUT_SECONDS,
            )));
            match select(run, timeout).await {
                Either::Left((result, _)) => result.map_err(|error| error.to_string()),
                Either::Right(_) => Err("Workers AI did not answer in time.".to_owned()),
            }
        }))
    }
}

/// The AI seams of a Worker state: the transport always, and the Workers AI model when no keyed
/// provider is configured and the `AI` binding exists.
pub fn attach(state: fr_api::AppState, env: &Env) -> fr_api::AppState {
    let state = state.with_ai_http(Arc::new(AiFetch));
    if state.paywall_ai().is_some() {
        return state;
    }
    match env.ai("AI") {
        Ok(ai) => {
            let read = |name: &str| {
                env.var(name)
                    .ok()
                    .map(|value| value.to_string().trim().to_owned())
                    .filter(|value| !value.is_empty())
            };
            let model = read("FULLREVENUE_PAYWALL_MODEL").or_else(|| read("FULLREVENUE_AI_MODEL"));
            let run = Arc::new(WorkerAi {
                ai: SendWrapper::new(ai),
            });
            state.with_paywall_model(Arc::new(fr_api::paywall_ai::WorkersAiModel::new(
                run, model,
            )))
        }
        Err(_) => state,
    }
}
