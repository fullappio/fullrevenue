//! An incremental Server-Sent Events decoder.
//!
//! Every model provider FullRevenue AI can use streams its answer as SSE: the Vercel AI Gateway
//! and OpenAI (`data: {...}` chunks), Anthropic (`event: content_block_delta` + `data: {...}`),
//! and Workers AI's text-generation binding (`data: {"response":"..."}`, `data: [DONE]`).
//! `reqwest::Response::bytes_stream()` and `worker::Response::stream()` hand out **bytes**, which
//! may split a frame, a line or a UTF-8 character anywhere, so the decoder buffers bytes and cuts
//! frames at `\n\n` (or `\r\n\r\n`) before decoding UTF-8. That is the property the tests pin.
//!
//! The decoder follows the SSE fields the providers use: `data`, `event`, and comments (`: ping`
//! keep-alives) which are dropped. `id` and `retry` are accepted and ignored. Unknown fields are
//! ignored, as the SSE specification says.

/// Why a byte stream is not valid SSE.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SseError {
    /// A frame was not valid UTF-8. Frames are split on byte boundaries and only then decoded, so
    /// this means the provider sent something that is not text at all.
    #[error("the model's stream is not valid UTF-8")]
    InvalidUtf8,
    /// A single frame exceeded [`MAX_FRAME_BYTES`]: a run-away provider or a hostile endpoint.
    #[error("the model sent an event larger than {max} bytes")]
    FrameTooLarge { max: usize },
}

/// The largest single SSE frame accepted (1 MiB). A tool result or a long reasoning chunk can be
/// large, but a frame this big means the stream is not what it claims to be.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// One decoded SSE event: the optional `event:` name and the joined `data:` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

impl SseEvent {
    /// Whether the payload is the `[DONE]` sentinel the OpenAI-style providers send.
    pub fn is_done(&self) -> bool {
        self.data.trim() == "[DONE]"
    }
}

/// The incremental decoder. Feed it each network chunk; it returns every complete event.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes held back because they do not yet form a complete frame.
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }

    /// Add a network chunk and return the events it completed.
    ///
    /// Bytes that do not yet end a frame stay buffered; an event split across any number of
    /// chunks is decoded exactly once.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<SseEvent>, SseError> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        loop {
            let Some((frame_end, next)) = frame_boundary(&self.buffer) else {
                if self.buffer.len() > MAX_FRAME_BYTES {
                    return Err(SseError::FrameTooLarge {
                        max: MAX_FRAME_BYTES,
                    });
                }
                return Ok(events);
            };
            let frame = self.buffer[..frame_end].to_vec();
            self.buffer.drain(..next);
            if let Some(event) = parse_frame(&frame)? {
                events.push(event);
            }
        }
    }

    /// The end of the stream: parse a trailing frame that was not followed by a blank line.
    ///
    /// Providers normally end with `data: [DONE]\n\n`; some close right after the last event, and
    /// dropping it would lose the finish reason or the final tool call. Blank trailing bytes are
    /// ignored.
    pub fn finish(&mut self) -> Result<Vec<SseEvent>, SseError> {
        let frame = std::mem::take(&mut self.buffer);
        if frame.iter().all(|byte| byte.is_ascii_whitespace()) {
            return Ok(Vec::new());
        }
        if frame.len() > MAX_FRAME_BYTES {
            return Err(SseError::FrameTooLarge {
                max: MAX_FRAME_BYTES,
            });
        }
        Ok(parse_frame(&frame)?.into_iter().collect())
    }
}

/// Find the first complete frame and the offset just past its delimiter.
///
/// SSE allows `\n`, `\r` and `\r\n` line endings; in practice the providers use `\n\n` or
/// `\r\n\r\n`, which is what this accepts. A bare `\r\n` blank line is handled.
fn frame_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    let mut index = 0;
    while index < buffer.len() {
        // `\r\n\r\n`
        if buffer[index..].starts_with(b"\r\n\r\n") {
            return Some((index, index + 4));
        }
        // `\n\n`
        if buffer[index..].starts_with(b"\n\n") {
            return Some((index, index + 2));
        }
        index += 1;
    }
    None
}

/// Parse one frame (without its trailing blank line) into an event.
///
/// A frame with no `data:` field is a comment-only keep-alive and is dropped, matching how the SSE
/// spec treats events without data. `data:` values join with `\n`.
fn parse_frame(frame: &[u8]) -> Result<Option<SseEvent>, SseError> {
    let text = std::str::from_utf8(frame).map_err(|_| SseError::InvalidUtf8)?;
    let mut event = None;
    let mut data: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            // A line without a colon is a field with an empty value; none of the used fields
            // carry meaning that way.
            None => (line, ""),
        };
        match field {
            "event" => event = Some(value.to_owned()),
            "data" => data.push(value),
            _ => {}
        }
    }
    if data.is_empty() {
        return Ok(None);
    }
    Ok(Some(SseEvent {
        event,
        data: data.join("\n"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_is_decoded() {
        let mut decoder = SseDecoder::new();
        let events = decoder.push(b"data: {\"a\":1}\n\n").expect("valid SSE");
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "{\"a\":1}".to_owned()
            }]
        );
        assert_eq!(decoder.buffered(), 0);
    }

    #[test]
    fn several_frames_in_one_chunk_are_all_returned() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b"data: one\n\ndata: two\n\n")
            .expect("valid SSE");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data, "one");
        assert_eq!(events[1].data, "two");
    }

    #[test]
    fn a_frame_split_across_chunks_is_decoded_once() {
        let mut decoder = SseDecoder::new();
        assert!(decoder.push(b"da").unwrap().is_empty());
        assert!(decoder.push(b"ta: hel").unwrap().is_empty());
        let events = decoder.push(b"lo\n").unwrap();
        assert!(events.is_empty(), "no blank line yet: {events:?}");
        let events = decoder.push(b"\n").unwrap();
        assert_eq!(events[0].data, "hello");
        assert!(decoder.push(b"data: next\n\n").unwrap().len() == 1);
    }

    #[test]
    fn a_utf8_character_split_across_chunks_is_not_corrupted() {
        let mut decoder = SseDecoder::new();
        let frame = "data: 🎉 party\n\n".as_bytes();
        // Split inside the 4-byte emoji.
        let split = "data: ".len() + 1;
        assert!(decoder.push(&frame[..split]).unwrap().is_empty());
        let events = decoder.push(&frame[split..]).unwrap();
        assert_eq!(events[0].data, "🎉 party");
    }

    #[test]
    fn crlf_frames_and_comments_are_handled() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b": ping\r\nevent: message_delta\r\ndata: {\"x\":1}\r\n\r\n")
            .expect("valid SSE");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message_delta"));
        assert_eq!(events[0].data, "{\"x\":1}");

        // A comment-only frame is a keep-alive, not an event.
        let events = decoder.push(b": keep-alive\n\n").unwrap();
        assert!(events.is_empty());
    }

    #[test]
    fn multi_line_data_joins_with_newlines_and_leading_space_is_stripped_once() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b"data: first\ndata:  second\n\ndata:third\n\n")
            .unwrap();
        assert_eq!(events[0].data, "first\n second");
        assert_eq!(events[1].data, "third");
    }

    #[test]
    fn id_and_retry_fields_are_ignored_and_unknown_fields_do_not_break_a_frame() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b"id: 7\nretry: 100\nfoo: bar\ndata: ok\n\n")
            .unwrap();
        assert_eq!(events[0].data, "ok");
    }

    #[test]
    fn the_done_sentinel_is_recognized() {
        let mut decoder = SseDecoder::new();
        let events = decoder.push(b"data: [DONE]\n\n").unwrap();
        assert!(events[0].is_done());
        let events = decoder.push(b"data:[DONE] \n\n").unwrap();
        assert!(events[0].is_done());
    }

    #[test]
    fn a_trailing_frame_without_a_blank_line_is_flushed_by_finish() {
        let mut decoder = SseDecoder::new();
        assert!(decoder.push(b"data: last").unwrap().is_empty());
        let events = decoder.finish().unwrap();
        assert_eq!(events[0].data, "last");
        assert!(decoder.finish().unwrap().is_empty());
        assert_eq!(decoder.buffered(), 0);
    }

    #[test]
    fn invalid_utf8_is_an_error_not_a_replacement_character() {
        let mut decoder = SseDecoder::new();
        let error = decoder.push(b"data: \xff\xfe\n\n").unwrap_err();
        assert_eq!(error, SseError::InvalidUtf8);
        assert!(error.to_string().contains("UTF-8"));
    }

    #[test]
    fn an_unterminated_giant_frame_is_refused_before_memory_blows_up() {
        let mut decoder = SseDecoder::new();
        let chunk = vec![b'a'; 64 * 1024];
        let mut error = None;
        for _ in 0..(MAX_FRAME_BYTES / chunk.len() + 2) {
            match decoder.push(&chunk) {
                Ok(_) => {}
                Err(found) => {
                    error = Some(found);
                    break;
                }
            }
        }
        assert_eq!(
            error,
            Some(SseError::FrameTooLarge {
                max: MAX_FRAME_BYTES
            })
        );
    }
}
