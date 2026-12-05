//! Spike S3 — Cloudflare Email Sending from a Rust Worker (`prd/rust-migration/PRD.md` §4).
//!
//! A standalone Workers entrypoint (`#[event(fetch)]`, no axum) that proves the `EMAIL`
//! `send_email` binding in workers-rs 0.9 in both shapes:
//!
//! - `GET /send` — the structured builder (`SendEmailBuilder`): from, to, subject, text, html and one
//!   attachment. This is the shape `apps/server/src/mail/index.ts` sends through in TypeScript today,
//!   and the one `fr-mail` should use on Cloud.
//! - `GET /send-raw` — a hand-built MIME `multipart/mixed` message through `EmailMessage`: the path
//!   that hands the binding a whole RFC 5322 document, headers included.
//!
//! Both answer `{ "ok": true, "message_id": "..." }` and answer 503 with JSON when the binding is
//! missing or the send fails. Nothing here is deployed: `wrangler.toml` has no account, route or
//! real sender. See `README.md` for the commands and the evidence this spike produced.

use serde_json::{Value, json};
use worker::*;

const FROM: &str = "no-reply@example.com";
const TO: &str = "test@example.com";
const SUBJECT: &str = "FullRevenue spike S3: Email Sending from a Rust Worker";
const REPLY_TO: &str = "hello@example.com";
const ATTACHMENT_NAME: &str = "proof.txt";
const ATTACHMENT_BODY: &str =
    "This attachment was sent by fr-email-spike through the Cloudflare send_email binding.\n";

const TEXT_BODY: &str = "FullRevenue spike S3.\n\nThis plain-text part came from a Rust Worker through the Cloudflare `send_email` binding, with an HTML alternative and one attachment.\n";

const HTML_BODY: &str = "<!doctype html><html><body><h1>FullRevenue spike S3</h1><p>This HTML part came from a Rust Worker through the Cloudflare <code>send_email</code> binding.</p><p>Attachment: <code>proof.txt</code>.</p></body></html>";

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let path = req.path();
    let method = req.method();
    console_log!("[fr-email-spike] {method} {path}");

    match (method, path.as_str()) {
        (Method::Get, "/") => index(),
        (Method::Get, "/send") => send_structured(&env).await,
        (Method::Get, "/send-raw") => send_raw(&env).await,
        (Method::Get, "/health") => json(200, json!({ "ok": true })),
        (Method::Get, _) => json(
            404,
            json!({
                "ok": false,
                "error": "not_found",
                "message": "GET /, /health, /send (structured builder) or /send-raw (MIME multipart)"
            }),
        ),
        _ => json(
            405,
            json!({ "ok": false, "error": "method_not_allowed", "message": "This spike only answers GET." }),
        ),
    }
}

/// The production shape: `env.EMAIL.send({ from, to, subject, text, html, attachments })`.
///
/// A missing `[[send_email]]` binding already fails in `env.send_email("EMAIL")`, before a message
/// is built; a refused send fails in `send_with_builder`. Both become a 503 JSON.
async fn send_structured(env: &Env) -> Result<Response> {
    let email = match binding(env) {
        Ok(email) => email,
        Err(response) => return Ok(response),
    };

    let attachment = EmailAttachment::new_attachment(
        ATTACHMENT_NAME,
        "text/plain",
        &base64(ATTACHMENT_BODY.as_bytes()),
    );
    let message = SendEmailBuilder::builder(FROM, TO, SUBJECT)
        .reply_to(REPLY_TO)
        .text(TEXT_BODY)
        .html(HTML_BODY)
        .attachments(&[attachment])
        .build();

    match email.send_with_builder(&message).await {
        Ok(sent) => {
            let message_id = sent.message_id();
            console_log!("[fr-email-spike] structured send accepted, message_id={message_id}");
            json(
                200,
                json!({
                    "ok": true,
                    "message_id": message_id,
                    "route": "structured",
                    "from": FROM,
                    "to": TO,
                    "subject": SUBJECT,
                    "text": true,
                    "html": true,
                    "attachment": ATTACHMENT_NAME,
                }),
            )
        }
        Err(e) => send_failed("structured", e.into()),
    }
}

/// The other shape: a whole MIME document, `multipart/mixed` with a `multipart/alternative` body and
/// one attachment, parsed by the binding exactly as a client would parse it.
async fn send_raw(env: &Env) -> Result<Response> {
    let email = match binding(env) {
        Ok(email) => email,
        Err(response) => return Ok(response),
    };

    let raw = mime_multipart();
    let message = match EmailMessage::new(FROM, TO, &raw) {
        Ok(message) => message,
        Err(e) => {
            let message = Error::from(e).to_string();
            console_error!(
                "[fr-email-spike] EmailMessage::new refused the MIME document: {message}"
            );
            return json(
                422,
                json!({ "ok": false, "error": "invalid_message", "message": message }),
            );
        }
    };

    match email.send(&message).await {
        Ok(sent) => {
            let message_id = sent.message_id();
            console_log!("[fr-email-spike] raw MIME send accepted, message_id={message_id}");
            json(
                200,
                json!({
                    "ok": true,
                    "message_id": message_id,
                    "route": "raw-mime",
                    "from": FROM,
                    "to": TO,
                    "subject": SUBJECT,
                    "bytes": raw.len(),
                    "attachment": ATTACHMENT_NAME,
                }),
            )
        }
        Err(e) => send_failed("raw-mime", e.into()),
    }
}

fn binding(env: &Env) -> std::result::Result<SendEmail, Response> {
    match env.send_email("EMAIL") {
        Ok(email) => Ok(email),
        Err(e) => {
            console_error!("[fr-email-spike] missing EMAIL binding: {e}");
            Err(json(
                503,
                json!({ "ok": false, "error": "missing_binding", "binding": "EMAIL", "message": e.to_string() }),
            )
            .expect("a JSON response always builds"))
        }
    }
}

fn send_failed(route: &str, e: Error) -> Result<Response> {
    console_error!("[fr-email-spike] {route} send refused: {e}");
    json(
        503,
        json!({ "ok": false, "error": "send_failed", "route": route, "message": e.to_string() }),
    )
}

/// An RFC 5322 `multipart/mixed` document: `multipart/alternative` (text then HTML) plus a text
/// attachment. The `From:` header has to equal the envelope sender the binding is called with, and a
/// `Message-ID` is required; both are Email Sending's own rules, not this spike's.
fn mime_multipart() -> String {
    let mixed = "fr-spike-s3-mixed";
    let alternative = "fr-spike-s3-alternative";
    let message_id = format!("<fr-spike-s3-{}@example.com>", Date::now().as_millis());

    let mut mime = String::new();
    mime.push_str(&format!("From: {FROM}\r\n"));
    mime.push_str(&format!("To: {TO}\r\n"));
    mime.push_str(&format!("Subject: {SUBJECT}\r\n"));
    mime.push_str(&format!("Date: {}\r\n", Date::now()));
    mime.push_str(&format!("Message-ID: {message_id}\r\n"));
    mime.push_str("MIME-Version: 1.0\r\n");
    mime.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{mixed}\"\r\n\r\n"
    ));

    mime.push_str(&format!("--{mixed}\r\n"));
    mime.push_str(&format!(
        "Content-Type: multipart/alternative; boundary=\"{alternative}\"\r\n\r\n"
    ));

    mime.push_str(&format!("--{alternative}\r\n"));
    mime.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    mime.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    mime.push_str(TEXT_BODY);
    mime.push_str("\r\n");

    mime.push_str(&format!("--{alternative}\r\n"));
    mime.push_str("Content-Type: text/html; charset=utf-8\r\n");
    mime.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    mime.push_str(HTML_BODY);
    mime.push_str("\r\n");

    mime.push_str(&format!("--{alternative}--\r\n\r\n"));

    mime.push_str(&format!("--{mixed}\r\n"));
    mime.push_str(&format!(
        "Content-Type: text/plain; charset=utf-8; name=\"{ATTACHMENT_NAME}\"\r\n"
    ));
    mime.push_str(&format!(
        "Content-Disposition: attachment; filename=\"{ATTACHMENT_NAME}\"\r\n"
    ));
    mime.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    mime.push_str(ATTACHMENT_BODY);
    mime.push_str(&format!("--{mixed}--\r\n"));

    mime
}

/// The binding's `attachments[].content` is a base64 string (or binary content; binary cannot be
/// serialised by `wrangler dev`'s local simulator), so text attachments are encoded here.
fn base64(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn index() -> Result<Response> {
    let body = r#"FullRevenue spike S3 — Cloudflare Email Sending from a Rust Worker

GET /send      structured builder: text + html + one attachment
GET /send-raw  hand-built MIME multipart/mixed through EmailMessage
GET /health    {"ok":true}

Nothing is deployed. See crates/fr-email-spike/README.md.
"#;
    Response::ok(body).map(|response| {
        let headers = Headers::new();
        let _ = headers.set("content-type", "text/plain; charset=utf-8");
        response.with_headers(headers)
    })
}

fn json(status: u16, body: Value) -> Result<Response> {
    Response::from_json(&body).map(|response| response.with_status(status))
}

#[cfg(test)]
mod tests {
    use super::base64;

    /// RFC 4648 §10 test vectors: the attachment payload is encoded, not passed through.
    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
