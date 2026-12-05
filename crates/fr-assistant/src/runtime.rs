//! A boxed assistant runtime: the model, its transport, the tool executor and the tool catalog.
//!
//! The self-host v2 routes own one [`AssistantRuntime`] per deployment (from the environment, or
//! injected by a test) and run [`crate::turn::run_turn`] against it. [`ModelTransport`] and
//! [`ToolExecutor`] use `-> impl Future`, which is not dyn-compatible; the two `*Handle` traits
//! in this module box those futures so a deployment (and a test) can keep one trait object behind
//! [`std::sync::Arc`].

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::caps::AssistantCaps;
use crate::providers::{AssistantModel, ModelRequest};
use crate::tools::{ToolCall, ToolError, ToolExecutor, ToolSpec};
use crate::transport::{ModelResponse, ModelTransport, TransportError};

/// A [`ModelTransport`] with its future boxed, so it can be held behind a trait object.
#[cfg(not(target_arch = "wasm32"))]
pub trait TransportHandle: Send + Sync {
    fn send<'a>(
        &'a self,
        model: &'a AssistantModel,
        request: &'a ModelRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, TransportError>> + Send + 'a>>;
}

#[cfg(target_arch = "wasm32")]
pub trait TransportHandle: Send + Sync {
    fn send<'a>(
        &'a self,
        model: &'a AssistantModel,
        request: &'a ModelRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, TransportError>> + 'a>>;
}

impl<T> TransportHandle for T
where
    T: ModelTransport + Send + Sync,
{
    #[cfg(not(target_arch = "wasm32"))]
    fn send<'a>(
        &'a self,
        model: &'a AssistantModel,
        request: &'a ModelRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, TransportError>> + Send + 'a>> {
        Box::pin(ModelTransport::send(self, model, request))
    }

    #[cfg(target_arch = "wasm32")]
    fn send<'a>(
        &'a self,
        model: &'a AssistantModel,
        request: &'a ModelRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ModelResponse, TransportError>> + 'a>> {
        Box::pin(ModelTransport::send(self, model, request))
    }
}

/// A [`ModelTransport`] view of one boxed handle, so `run_turn` can take `&BoxedTransport`.
#[derive(Clone)]
pub struct BoxedTransport(Arc<dyn TransportHandle>);

impl BoxedTransport {
    pub fn new(handle: Arc<dyn TransportHandle>) -> Self {
        Self(handle)
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl ModelTransport for BoxedTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> + Send {
        let inner = Arc::clone(&self.0);
        let model = model.clone();
        let request = request.clone();
        async move { inner.send(&model, &request).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(target_arch = "wasm32")]
impl ModelTransport for BoxedTransport {
    fn send(
        &self,
        model: &AssistantModel,
        request: &ModelRequest,
    ) -> impl Future<Output = Result<ModelResponse, TransportError>> {
        let inner = Arc::clone(&self.0);
        let model = model.clone();
        let request = request.clone();
        async move { inner.send(&model, &request).await }
    }
}

/// A [`ToolExecutor`] with its future boxed, so it can be held behind a trait object.
#[cfg(not(target_arch = "wasm32"))]
pub trait ExecutorHandle: Send + Sync {
    fn execute<'a>(
        &'a self,
        call: &'a ToolCall,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolError>> + Send + 'a>>;
}

#[cfg(target_arch = "wasm32")]
pub trait ExecutorHandle: Send + Sync {
    fn execute<'a>(
        &'a self,
        call: &'a ToolCall,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolError>> + 'a>>;
}

impl<T> ExecutorHandle for T
where
    T: ToolExecutor + Send + Sync,
{
    #[cfg(not(target_arch = "wasm32"))]
    fn execute<'a>(
        &'a self,
        call: &'a ToolCall,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolError>> + Send + 'a>> {
        Box::pin(ToolExecutor::execute(self, call))
    }

    #[cfg(target_arch = "wasm32")]
    fn execute<'a>(
        &'a self,
        call: &'a ToolCall,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolError>> + 'a>> {
        Box::pin(ToolExecutor::execute(self, call))
    }
}

/// A [`ToolExecutor`] view of one boxed handle.
#[derive(Clone)]
pub struct BoxedExecutor(Arc<dyn ExecutorHandle>);

impl BoxedExecutor {
    pub fn new(handle: Arc<dyn ExecutorHandle>) -> Self {
        Self(handle)
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(not(target_arch = "wasm32"))]
impl ToolExecutor for BoxedExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> + Send {
        let inner = Arc::clone(&self.0);
        let call = call.clone();
        async move { inner.execute(&call).await }
    }
}

#[allow(clippy::manual_async_fn)]
#[cfg(target_arch = "wasm32")]
impl ToolExecutor for BoxedExecutor {
    fn execute(&self, call: &ToolCall) -> impl Future<Output = Result<Value, ToolError>> {
        let inner = Arc::clone(&self.0);
        let call = call.clone();
        async move { inner.execute(&call).await }
    }
}

/// Everything one chat turn needs that is fixed for the deployment.
#[derive(Clone)]
pub struct AssistantRuntime {
    /// The label the dashboard shows (`"Fake"`, `"Vercel AI Gateway"`, `"Anthropic"`, …).
    pub provider: String,
    pub model: AssistantModel,
    pub transport: Arc<dyn TransportHandle>,
    /// The tool executor. `None` on a deployment that builds one per request (the self-host
    /// route uses the signed-in person's session against its own API), and in tests that do not
    /// exercise tools.
    pub executor: Option<Arc<dyn ExecutorHandle>>,
    /// The full catalog; [`crate::access::allowed_tools`] filters it per person.
    pub tools: Vec<ToolSpec>,
    pub caps: AssistantCaps,
}

impl fmt::Debug for AssistantRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssistantRuntime")
            .field("provider", &self.provider)
            .field("model", &self.model.model)
            .field("tools", &self.tools.len())
            .field("caps", &self.caps)
            .finish_non_exhaustive()
    }
}

impl AssistantRuntime {
    /// The deterministic demo (`FULLREVENUE_ASSISTANT_FAKE=1`): no key, no socket.
    pub fn demo() -> Self {
        Self {
            provider: "Fake".to_owned(),
            model: crate::fake::demo_model(),
            transport: Arc::new(crate::fake::DemoTransport::new()),
            executor: Some(Arc::new(crate::fake::DemoExecutor)),
            tools: crate::fake::demo_tools(),
            caps: AssistantCaps::default(),
        }
    }

    /// The label and model id the status route answers with.
    pub fn status(&self) -> (&str, &str) {
        (&self.provider, &self.model.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ScriptedExecutor;
    use crate::transport::ScriptedTransport;
    use serde_json::json;

    #[test]
    fn the_demo_runtime_runs_through_the_boxed_seams() {
        use crate::access::{AiAccess, allowed_tools, assistant_scope};
        use crate::prompt::{PromptContext, instructions};
        use crate::providers::{ModelRequest, Provider};
        use crate::store::Owner;
        use crate::turn::{NotCancelled, TurnContext, TurnInput, run_turn};
        use futures::executor::block_on;

        let runtime = AssistantRuntime::demo();
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let owner = Owner::local("demo");
        let scope = assistant_scope(AiAccess::ReadWrite, &owner.role);
        let tools: Vec<ToolSpec> = allowed_tools(&runtime.tools, scope)
            .into_iter()
            .cloned()
            .collect();
        let prompt = PromptContext {
            project_id: &owner.project_id,
            project_name: &owner.project_name,
            user_name: owner.user_name.as_deref(),
            user_email: &owner.user_email,
            role: &owner.role,
            can_write: scope.can_write,
            read_only_reason: scope.reason,
        };
        let text = instructions(&prompt, now);
        let mut events = Vec::new();
        let transport = BoxedTransport::new(Arc::clone(&runtime.transport));
        let executor = BoxedExecutor::new(
            runtime
                .executor
                .as_ref()
                .expect("the demo has an executor")
                .clone(),
        );
        let outcome = block_on(run_turn(
            &transport,
            &executor,
            &TurnContext {
                model: &runtime.model,
                instructions: &text,
                tools: &tools,
                caps: &runtime.caps,
            },
            TurnInput {
                message_id: "msg_1".to_owned(),
                messages: vec![crate::history::ChatMessage::user("grant pro to alex")],
                usage: crate::caps::UsageToday::default(),
                approvals: Vec::new(),
                minute_allowed: true,
            },
            &NotCancelled,
            &mut |event| events.push(event),
        ));
        assert_eq!(outcome.status, crate::turn::TurnStatus::AwaitingApproval);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, crate::wire::TurnEvent::ToolApprovalRequest { .. }))
        );
        assert_eq!(runtime.status(), ("Fake", crate::fake::DEMO_MODEL));

        // The boxed scripted seams are usable too.
        let transport: Arc<dyn TransportHandle> =
            Arc::new(ScriptedTransport::new().then_bytes(vec![
                b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_vec(),
            ]));
        let executor: Arc<dyn ExecutorHandle> = Arc::new(ScriptedExecutor::new());
        let _executor = BoxedExecutor::new(executor);
        let model = AssistantModel {
            provider: Provider::Gateway,
            model: "m".to_owned(),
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
        let transport = BoxedTransport::new(transport);
        let response = block_on(ModelTransport::send(&transport, &model, &request)).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(json!({"ok": true})["ok"], true);
    }
}
