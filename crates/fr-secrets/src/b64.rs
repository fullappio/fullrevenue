//! Lenient base64, matching `toBase64`/`fromBase64` in `apps/server/src/services/signing.ts`:
//! standard alphabet with padding on encode, and on decode URL-safe characters accepted, padding
//! optional or restored, and whitespace ignored.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

pub(crate) fn encode(bytes: impl AsRef<[u8]>) -> String {
    STANDARD.encode(bytes)
}

pub(crate) fn decode(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let mut cleaned = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_whitespace() {
            continue;
        }
        cleaned.push(match c {
            '-' => '+',
            '_' => '/',
            c => c,
        });
    }
    let unpadded = cleaned.trim_end_matches('=');
    let pad = (4 - unpadded.len() % 4) % 4;
    let mut padded = String::with_capacity(unpadded.len() + pad);
    padded.push_str(unpadded);
    for _ in 0..pad {
        padded.push('=');
    }
    STANDARD.decode(padded)
}
