//! Provider stream decoding: SSE frames in, one canonical event stream out.
//!
//! The turn loop must not know whether the answer came from the AI Gateway, OpenAI, Anthropic or
//! Workers AI. Each provider streams the same concepts with different JSON, so this module turns
//! every chunk into [`ProviderEvent`]:
//!
//! | Concept | OpenAI-compatible | Anthropic | Workers AI |
//! |---|---|---|---|
//! | text | `choices[0].delta.content` | `content_block_delta` / `text_delta` | `response` |
//! | tool call start | `delta.tool_calls[i].{id,function.name}` | `content_block_start` / `tool_use` | `tool_calls[i]` |
//! | tool arguments | `delta.tool_calls[i].function.arguments` (string, in pieces) | `input_json_delta.partial_json` | `tool_calls[i].arguments` (object) |
//! | usage | `usage.{prompt,completion}_tokens` | `usage.{input,output}_tokens` | `usage.{prompt,completion}_tokens` |
//! | finish | `choices[0].finish_reason` | `message_delta.delta.stop_reason` | `finish_reason` |
//!
//! Unknown chunk types and unknown fields are ignored: providers add fields and the assistant must
//! not fail a turn because of one. A chunk that is not JSON at all is an error: guessing would be
//! worse than saying the stream broke.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::caps::TokenUsage;
use crate::providers::Provider;
use crate::sse::{SseDecoder, SseError};

/// Why the model stopped producing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// The model finished its answer.
    Stop,
    /// The model asked for tools; the turn loop executes them and calls the model again.
    ToolCalls,
    /// The output budget was reached (`max_tokens`).
    Length,
    /// The provider filtered the answer.
    ContentFilter,
    /// The provider reported an error after the response started.
    Error,
    /// A reason this port does not know; treated like `Stop` by the loop.
    Other,
}

impl FinishReason {
    /// The AI SDK UI chunk's `finishReason` value.
    pub fn ui_label(self) -> &'static str {
        match self {
            Self::Stop | Self::Other => "stop",
            Self::ToolCalls => "tool-calls",
            Self::Length => "length",
            Self::ContentFilter => "content-filter",
            Self::Error => "error",
        }
    }
}

/// One event from a provider's stream, in the loop's own vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
    /// A piece of the answer's text.
    TextDelta(String),
    /// A tool call began. `index` is the provider's block/tool index within the step.
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    /// A piece of the tool call's JSON arguments.
    ToolCallDelta { index: usize, delta: String },
    /// The tool call's arguments are complete; the loop parses them.
    ToolCallComplete { index: usize },
    /// What the step cost so far.
    Usage(TokenUsage),
    /// The step's end reason. Emitted once, by [`StreamDecoder::finish`].
    Finish(FinishReason),
    /// The provider reported an error inside the stream (`{"error": …}` or an `error` event).
    Error(String),
}

/// Why a provider's stream could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StreamError {
    #[error("the model's stream could not be read: {0}")]
    Sse(#[from] SseError),
    #[error("the model sent a chunk that is not JSON: {0}")]
    Malformed(String),
}

/// A tool call whose arguments are still arriving.
#[derive(Debug)]
struct OpenCall {
    name: String,
    arguments: String,
}

/// Decodes one provider's SSE stream into [`ProviderEvent`]s.
///
/// `call_prefix` names generated tool-call ids for providers that do not send one (Workers AI);
/// the loop passes the step number so ids stay unique across the turn.
#[derive(Debug)]
pub struct StreamDecoder {
    provider: Provider,
    sse: SseDecoder,
    call_prefix: String,
    open: BTreeMap<usize, OpenCall>,
    /// Arguments that arrived before their call's name (OpenAI streams name and id first, but a
    /// compatible provider may not).
    pending_arguments: BTreeMap<usize, String>,
    finish: Option<FinishReason>,
    saw_tool_call: bool,
    finished: bool,
}

impl StreamDecoder {
    pub fn new(provider: Provider, call_prefix: impl Into<String>) -> Self {
        Self {
            provider,
            sse: SseDecoder::new(),
            call_prefix: call_prefix.into(),
            open: BTreeMap::new(),
            pending_arguments: BTreeMap::new(),
            finish: None,
            saw_tool_call: false,
            finished: false,
        }
    }

    /// Feed one network chunk. Returns every event the chunk completed.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<ProviderEvent>, StreamError> {
        let frames = self.sse.push(bytes)?;
        let mut events = Vec::new();
        for frame in frames {
            self.decode_frame(&frame.data, &mut events)?;
        }
        Ok(events)
    }

    /// The end of the stream: flush a trailing frame, close open tool calls and emit exactly one
    /// [`ProviderEvent::Finish`].
    ///
    /// Safe to call twice: the second call returns nothing.
    pub fn finish(&mut self) -> Result<Vec<ProviderEvent>, StreamError> {
        if self.finished {
            return Ok(Vec::new());
        }
        let frames = self.sse.finish()?;
        let mut events = Vec::new();
        for frame in frames {
            self.decode_frame(&frame.data, &mut events)?;
        }
        for (index, call) in std::mem::take(&mut self.open) {
            if call.name.is_empty() {
                events.push(ProviderEvent::Error(
                    "the model asked for a tool without naming it".to_owned(),
                ));
                continue;
            }
            events.push(ProviderEvent::ToolCallComplete { index });
        }
        if !self.pending_arguments.is_empty() {
            events.push(ProviderEvent::Error(
                "the model streamed tool arguments without starting a tool call".to_owned(),
            ));
        }
        self.finished = true;
        let reason = self.finish.unwrap_or(if self.saw_tool_call {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
        events.push(ProviderEvent::Finish(reason));
        Ok(events)
    }

    /// The reason the decoder has seen so far, before [`Self::finish`] adds a fallback.
    pub fn finish_reason(&self) -> Option<FinishReason> {
        self.finish
    }

    /// Whether [`Self::finish`] has run (and therefore the [`ProviderEvent::Finish`] was emitted).
    pub fn is_done(&self) -> bool {
        self.finished
    }

    fn decode_frame(
        &mut self,
        data: &str,
        events: &mut Vec<ProviderEvent>,
    ) -> Result<(), StreamError> {
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        if self.finished {
            return Ok(());
        }
        let value: Value = serde_json::from_str(data)
            .map_err(|error| StreamError::Malformed(error.to_string()))?;
        match self.provider {
            Provider::Gateway | Provider::OpenAi => self.decode_openai(&value, events),
            Provider::Anthropic => self.decode_anthropic(&value, events),
            Provider::WorkersAi => self.decode_workers_ai(&value, events),
        }
        Ok(())
    }

    fn generated_id(&self, index: usize) -> String {
        format!("call_{}_{}", self.call_prefix, index)
    }

    /// Start a call unless it is already open; emit the buffered arguments after the start.
    fn open_call(
        &mut self,
        index: usize,
        id: Option<&str>,
        name: Option<&str>,
        events: &mut Vec<ProviderEvent>,
    ) {
        if self.open.contains_key(&index) {
            return;
        }
        let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else {
            return;
        };
        let id = id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.generated_id(index));
        self.open.insert(
            index,
            OpenCall {
                name: name.to_owned(),
                arguments: String::new(),
            },
        );
        self.saw_tool_call = true;
        events.push(ProviderEvent::ToolCallStart {
            index,
            id,
            name: name.to_owned(),
        });
        if let Some(rest) = self.pending_arguments.remove(&index) {
            if let Some(call) = self.open.get_mut(&index) {
                call.arguments.push_str(&rest);
            }
            events.push(ProviderEvent::ToolCallDelta { index, delta: rest });
        }
    }

    /// Append argument text to an open call; buffer it if the call has not started yet.
    fn push_arguments(&mut self, index: usize, delta: &str, events: &mut Vec<ProviderEvent>) {
        if delta.is_empty() {
            return;
        }
        match self.open.get_mut(&index) {
            Some(call) => {
                call.arguments.push_str(delta);
                events.push(ProviderEvent::ToolCallDelta {
                    index,
                    delta: delta.to_owned(),
                });
            }
            None => {
                self.pending_arguments
                    .entry(index)
                    .or_default()
                    .push_str(delta);
            }
        }
    }

    fn decode_openai(&mut self, value: &Value, events: &mut Vec<ProviderEvent>) {
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            events.push(ProviderEvent::Error(provider_error_message(error)));
            return;
        }
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null())
            && let Some(usage) = parse_usage(usage)
        {
            events.push(ProviderEvent::Usage(usage));
        }
        let Some(choices) = value.get("choices").and_then(Value::as_array) else {
            return;
        };
        for choice in choices {
            let delta = &choice["delta"];
            if let Some(text) = delta.get("content").and_then(Value::as_str)
                && !text.is_empty()
            {
                events.push(ProviderEvent::TextDelta(text.to_owned()));
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let index = index_of(&call["index"]);
                    let function = &call["function"];
                    self.open_call(
                        index,
                        call.get("id").and_then(Value::as_str),
                        function.get("name").and_then(Value::as_str),
                        events,
                    );
                    if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                        self.push_arguments(index, arguments, events);
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish = Some(openai_finish_reason(reason));
            }
        }
    }

    fn decode_anthropic(&mut self, value: &Value, events: &mut Vec<ProviderEvent>) {
        match value.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                if let Some(usage) = value.get("message").map(|message| &message["usage"])
                    && let Some(usage) = anthropic_usage(usage)
                {
                    events.push(ProviderEvent::Usage(usage));
                }
            }
            Some("content_block_start") => {
                let index = index_of(&value["index"]);
                let block = &value["content_block"];
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    self.open_call(
                        index,
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                        events,
                    );
                    // The real API starts with `input: {}` and streams it in `input_json_delta`
                    // pieces. A compatible provider may send the whole input here instead; if it
                    // does, hand it to the loop as one delta (the real API sends nothing else for
                    // this block, so there is no duplication).
                    if let Some(input) = block
                        .get("input")
                        .filter(|input| input.as_object().is_some_and(|object| !object.is_empty()))
                        && let Ok(text) = serde_json::to_string(input)
                    {
                        self.push_arguments(index, &text, events);
                    }
                }
            }
            Some("content_block_delta") => {
                let index = index_of(&value["index"]);
                let delta = &value["delta"];
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            events.push(ProviderEvent::TextDelta(text.to_owned()));
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(partial) = delta.get("partial_json").and_then(Value::as_str) {
                            self.push_arguments(index, partial, events);
                        }
                    }
                    // Thinking, signatures and citations are not shown
                    // (`sendReasoning: false`); they still arrive and are ignored.
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                let index = index_of(&value["index"]);
                if self.open.remove(&index).is_some() {
                    events.push(ProviderEvent::ToolCallComplete { index });
                }
            }
            Some("message_delta") => {
                if let Some(reason) = value["delta"].get("stop_reason").and_then(Value::as_str) {
                    self.finish = Some(anthropic_finish_reason(reason));
                }
                if let Some(usage) = value.get("usage")
                    && let Some(usage) = anthropic_usage(usage)
                {
                    // `message_delta.usage` is the output count; input may repeat from
                    // `message_start`, so a zero input is not counted twice.
                    events.push(ProviderEvent::Usage(usage));
                }
            }
            Some("message_stop") => {
                self.finish.get_or_insert(if self.saw_tool_call {
                    FinishReason::ToolCalls
                } else {
                    FinishReason::Stop
                });
            }
            Some("error") => {
                events.push(ProviderEvent::Error(provider_error_message(
                    &value["error"],
                )));
            }
            // `ping` and any event this port does not know.
            _ => {}
        }
    }

    fn decode_workers_ai(&mut self, value: &Value, events: &mut Vec<ProviderEvent>) {
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            events.push(ProviderEvent::Error(provider_error_message(error)));
            return;
        }
        if let Some(text) = value.get("response").and_then(Value::as_str)
            && !text.is_empty()
        {
            events.push(ProviderEvent::TextDelta(text.to_owned()));
        }
        if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
            for (index, call) in calls.iter().enumerate() {
                let name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| call["function"].get("name").and_then(Value::as_str));
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .or_else(|| call["function"].get("id").and_then(Value::as_str));
                self.open_call(index, id, name, events);
                let arguments = match call.get("arguments") {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Object(_)) => {
                        serde_json::to_string(&call["arguments"]).unwrap_or_default()
                    }
                    _ => "{}".to_owned(),
                };
                if self.open.contains_key(&index) {
                    self.push_arguments(index, &arguments, events);
                    self.open.remove(&index);
                    events.push(ProviderEvent::ToolCallComplete { index });
                }
            }
        }
        if let Some(usage) = value.get("usage")
            && let Some(usage) = parse_usage(usage)
        {
            events.push(ProviderEvent::Usage(usage));
        }
        if let Some(reason) = value.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(openai_finish_reason(reason));
        }
    }
}

/// The provider's error message, trimmed and never longer than 500 characters.
fn provider_error_message(error: &Value) -> String {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .unwrap_or("the model provider reported an error");
    message.chars().take(500).collect()
}

/// A non-negative JSON index; a missing or absurd index is zero.
fn index_of(value: &Value) -> usize {
    value
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .unwrap_or(0)
}

/// OpenAI and Workers AI usage: `prompt_tokens` / `completion_tokens`, with the Responses API's
/// `input_tokens` / `output_tokens` accepted too.
fn parse_usage(value: &Value) -> Option<TokenUsage> {
    let input = value
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .or_else(|| value.get("input_tokens").and_then(Value::as_u64));
    let output = value
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .or_else(|| value.get("output_tokens").and_then(Value::as_u64));
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage::new(input.unwrap_or(0), output.unwrap_or(0)))
}

/// Anthropic usage: `input_tokens` plus both cache counters (they are billed input), and
/// `output_tokens`.
fn anthropic_usage(value: &Value) -> Option<TokenUsage> {
    let input = value.get("input_tokens").and_then(Value::as_u64);
    let output = value.get("output_tokens").and_then(Value::as_u64);
    if input.is_none() && output.is_none() {
        return None;
    }
    let cache = ["cache_creation_input_tokens", "cache_read_input_tokens"]
        .iter()
        .filter_map(|key| value.get(key).and_then(Value::as_u64))
        .sum::<u64>();
    Some(TokenUsage::new(
        input.unwrap_or(0).saturating_add(cache),
        output.unwrap_or(0),
    ))
}

fn openai_finish_reason(reason: &str) -> FinishReason {
    match reason {
        "stop" | "end_turn" => FinishReason::Stop,
        "tool_calls" | "function_call" => FinishReason::ToolCalls,
        "length" | "max_tokens" => FinishReason::Length,
        "content_filter" | "refusal" => FinishReason::ContentFilter,
        "error" => FinishReason::Error,
        _ => FinishReason::Other,
    }
}

fn anthropic_finish_reason(reason: &str) -> FinishReason {
    match reason {
        "end_turn" | "stop_sequence" => FinishReason::Stop,
        "tool_use" => FinishReason::ToolCalls,
        "max_tokens" => FinishReason::Length,
        "refusal" => FinishReason::ContentFilter,
        _ => FinishReason::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collect(provider: Provider, chunks: &[&[u8]]) -> Vec<ProviderEvent> {
        let mut decoder = StreamDecoder::new(provider, "1");
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(decoder.push(chunk).unwrap());
        }
        events.extend(decoder.finish().unwrap());
        events
    }

    fn frame(value: Value) -> Vec<u8> {
        format!("data: {value}\n\n").into_bytes()
    }

    #[test]
    fn openai_text_deltas_usage_and_stop() {
        let events = collect(
            Provider::Gateway,
            &[
                &frame(json!({"choices":[{"delta":{"role":"assistant"}}]})),
                &frame(json!({"choices":[{"delta":{"content":"MRR is "}}]})),
                &frame(json!({"choices":[{"delta":{"content":"$12."}}]})),
                &frame(
                    json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":12}}),
                ),
                b"data: [DONE]\n\n",
            ],
        );
        assert_eq!(
            events,
            vec![
                ProviderEvent::TextDelta("MRR is ".to_owned()),
                ProviderEvent::TextDelta("$12.".to_owned()),
                ProviderEvent::Usage(TokenUsage::new(100, 12)),
                ProviderEvent::Finish(FinishReason::Stop),
            ]
        );
    }

    #[test]
    fn openai_tool_calls_accumulate_arguments_by_index() {
        let events = collect(
            Provider::Gateway,
            &[
                &frame(json!({"choices":[{"delta":{"tool_calls":[
                    {"index":0,"id":"call_abc","type":"function","function":{"name":"get-chart","arguments":""}},
                    {"index":1,"id":"call_def","type":"function","function":{"name":"get-metrics","arguments":""}}
                ]}}]})),
                &frame(json!({"choices":[{"delta":{"tool_calls":[
                    {"index":0,"function":{"arguments":"{\"chart\":"}},
                    {"index":1,"function":{"arguments":"{\"range\":"}}
                ]}}]})),
                &frame(json!({"choices":[{"delta":{"tool_calls":[
                    {"index":0,"function":{"arguments":"\"mrr\"}"}},
                    {"index":1,"function":{"arguments":"90}"}}
                ]},"finish_reason":"tool_calls"}]})),
            ],
        );
        assert_eq!(
            events,
            vec![
                ProviderEvent::ToolCallStart {
                    index: 0,
                    id: "call_abc".to_owned(),
                    name: "get-chart".to_owned()
                },
                ProviderEvent::ToolCallStart {
                    index: 1,
                    id: "call_def".to_owned(),
                    name: "get-metrics".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    delta: "{\"chart\":".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 1,
                    delta: "{\"range\":".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    delta: "\"mrr\"}".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 1,
                    delta: "90}".to_owned()
                },
                ProviderEvent::ToolCallComplete { index: 0 },
                ProviderEvent::ToolCallComplete { index: 1 },
                ProviderEvent::Finish(FinishReason::ToolCalls),
            ]
        );
    }

    #[test]
    fn an_openai_error_chunk_becomes_an_error_not_a_panic() {
        let events = collect(
            Provider::Gateway,
            &[&frame(
                json!({"error":{"message":"Upstream provider returned 503"}}),
            )],
        );
        assert_eq!(
            events,
            vec![
                ProviderEvent::Error("Upstream provider returned 503".to_owned()),
                ProviderEvent::Finish(FinishReason::Stop),
            ]
        );
    }

    #[test]
    fn malformed_json_is_a_named_error() {
        let mut decoder = StreamDecoder::new(Provider::Gateway, "1");
        let error = decoder.push(b"data: {not json\n\n").unwrap_err();
        assert!(matches!(error, StreamError::Malformed(_)), "{error}");
        assert!(error.to_string().contains("not JSON"), "{error}");
    }

    #[test]
    fn anthropic_text_tool_use_and_usage() {
        let chunks: Vec<Vec<u8>> = vec![
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":40,\"cache_read_input_tokens\":10,\"output_tokens\":1}}}\n\n".to_vec(),
            b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_vec(),
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Checking \"}}\n\n".to_vec(),
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"the chart.\"}}\n\n".to_vec(),
            b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec(),
            b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get-chart\",\"input\":{}}}\n\n".to_vec(),
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"chart\\\":\"}}\n\n".to_vec(),
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"mrr\\\"}\"}}\n\n".to_vec(),
            b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n".to_vec(),
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":30}}\n\n".to_vec(),
            b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec(),
        ];
        let refs: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        let events = collect(Provider::Anthropic, &refs);
        assert_eq!(
            events,
            vec![
                ProviderEvent::Usage(TokenUsage::new(50, 1)),
                ProviderEvent::TextDelta("Checking ".to_owned()),
                ProviderEvent::TextDelta("the chart.".to_owned()),
                ProviderEvent::ToolCallStart {
                    index: 1,
                    id: "toolu_1".to_owned(),
                    name: "get-chart".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 1,
                    delta: "{\"chart\":".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 1,
                    delta: "\"mrr\"}".to_owned()
                },
                ProviderEvent::ToolCallComplete { index: 1 },
                ProviderEvent::Usage(TokenUsage::new(0, 30)),
                ProviderEvent::Finish(FinishReason::ToolCalls),
            ]
        );
    }

    #[test]
    fn anthropic_thinking_blocks_are_ignored_and_an_error_event_is_reported() {
        let chunks: Vec<Vec<u8>> = vec![
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"secret\"}}\n\n".to_vec(),
            b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n".to_vec(),
        ];
        let refs: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        let events = collect(Provider::Anthropic, &refs);
        assert_eq!(
            events,
            vec![
                ProviderEvent::Error("Overloaded".to_owned()),
                ProviderEvent::Finish(FinishReason::Stop),
            ]
        );
    }

    #[test]
    fn workers_ai_response_and_complete_tool_calls() {
        let events = collect(
            Provider::WorkersAi,
            &[
                &frame(json!({"response":"Hel"})),
                &frame(json!({"response":"lo"})),
                &frame(json!({
                    "response":"",
                    "tool_calls":[{"name":"get-metrics","arguments":{"chart":"mrr"}}],
                    "usage":{"prompt_tokens":7,"completion_tokens":3},
                    "finish_reason":"tool_calls"
                })),
                b"data: [DONE]\n\n",
            ],
        );
        assert_eq!(
            events,
            vec![
                ProviderEvent::TextDelta("Hel".to_owned()),
                ProviderEvent::TextDelta("lo".to_owned()),
                ProviderEvent::ToolCallStart {
                    index: 0,
                    id: "call_1_0".to_owned(),
                    name: "get-metrics".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    delta: "{\"chart\":\"mrr\"}".to_owned()
                },
                ProviderEvent::ToolCallComplete { index: 0 },
                ProviderEvent::Usage(TokenUsage::new(7, 3)),
                ProviderEvent::Finish(FinishReason::ToolCalls),
            ]
        );
    }

    #[test]
    fn a_stream_that_ends_without_a_finish_chunk_still_finishes_once() {
        let mut decoder = StreamDecoder::new(Provider::Gateway, "2");
        let events = decoder
            .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n")
            .unwrap();
        assert_eq!(events, vec![ProviderEvent::TextDelta("hi".to_owned())]);
        let finish = decoder.finish().unwrap();
        assert_eq!(finish, vec![ProviderEvent::Finish(FinishReason::Stop)]);
        assert!(decoder.finish().unwrap().is_empty());
        assert!(decoder.is_done());
    }

    #[test]
    fn arguments_before_a_name_are_held_until_the_call_starts() {
        let events = collect(
            Provider::Gateway,
            &[
                &frame(
                    json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"a\":"}}]}}]}),
                ),
                &frame(
                    json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","function":{"name":"get-chart","arguments":"1}"}}]}}]}),
                ),
                &frame(json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})),
            ],
        );
        assert_eq!(
            events,
            vec![
                ProviderEvent::ToolCallStart {
                    index: 0,
                    id: "call_x".to_owned(),
                    name: "get-chart".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    delta: "{\"a\":".to_owned()
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    delta: "1}".to_owned()
                },
                ProviderEvent::ToolCallComplete { index: 0 },
                ProviderEvent::Finish(FinishReason::ToolCalls),
            ]
        );
    }

    #[test]
    fn a_frame_split_across_chunks_still_decodes() {
        let mut decoder = StreamDecoder::new(Provider::Gateway, "1");
        assert!(
            decoder
                .push(b"data: {\"choices\":[{\"delta\":{\"con")
                .unwrap()
                .is_empty()
        );
        let events = decoder.push(b"tent\":\"hi\"}}]}\n\n").unwrap();
        assert_eq!(events, vec![ProviderEvent::TextDelta("hi".to_owned())]);
    }

    #[test]
    fn finish_reason_labels_are_the_ai_sdk_ones() {
        assert_eq!(FinishReason::Stop.ui_label(), "stop");
        assert_eq!(FinishReason::ToolCalls.ui_label(), "tool-calls");
        assert_eq!(FinishReason::Length.ui_label(), "length");
        assert_eq!(FinishReason::ContentFilter.ui_label(), "content-filter");
        assert_eq!(FinishReason::Error.ui_label(), "error");
        assert_eq!(FinishReason::Other.ui_label(), "stop");
    }
}
