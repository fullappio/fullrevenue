//! Cloudflare Email Sending as the router's `Mailer`: the `EMAIL` `send_email` binding.
//!
//! This is `apps/server/src/mail/index.ts` (`cloudflareMailer`) on Workers. The binding's
//! `send()` takes the structured builder — `to`, `from` (a string or `{ email, name }`),
//! `subject`, `text`, `html`, `replyTo` and an optional `headers` object
//! (<https://developers.cloudflare.com/email-service/api/send-emails/workers-api/>) — and answers
//! `{ messageId }`. [`WireMessage`] is that object; [`EmailBinding`] is the one method of the
//! binding, so a native test can hand [`CloudflareMailer`] a fake with the same shape.
//!
//! The TS wire details are kept: `Name <addr>` is split into `{ email, name }`, the subject and the
//! sender name lose control characters (a newline can never add a header), Reply-To falls back to
//! `hello@vocostar.com`, and `List-Unsubscribe` is only ever produced for an `https://` link
//! (Cloudflare rejects the whole send otherwise — `reference/headers/`).
//!
//! `send_with_builder` returns a JS promise (`!Send`), so the binding's future is wrapped in
//! [`SendFuture`] like every other Worker seam (`gateways.rs`); the binding itself lives in a
//! [`SendWrapper`], the isolate being single-threaded.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use fr_api::{MailFuture, Mailer, OutgoingMail};
use worker::send::{SendFuture, SendWrapper};

/// The sender Cloud uses: its own subdomain, so the `hello@` inbox on the apex keeps its own
/// reputation (`CLOUD_FROM`).
pub const CLOUD_FROM: &str = "FullRevenue <no-reply@vocostar.com>";
/// Where a reply goes (`CLOUD_REPLY_TO`); a person on the team reads every reply.
pub const CLOUD_REPLY_TO: &str = "hello@vocostar.com";
/// The binding name: `[[send_email]] name = "EMAIL"` in `wrangler.toml`.
pub const EMAIL_BINDING: &str = "EMAIL";
/// The line the log driver prints when no binding answers (`logMailer`).
pub const LOG_NOT_CONFIGURED: &str = "[mail] No mail driver is configured (set FULLREVENUE_SMTP_URL to send email). This email was not sent:";

/// One address on the wire: `{ email, name? }`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmailAddress {
    pub email: String,
    pub name: Option<String>,
}

/// The exact object the binding's `send()` receives (the structured builder shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireMessage {
    pub to: String,
    pub from: EmailAddress,
    pub subject: String,
    pub text: String,
    pub html: String,
    pub reply_to: Option<String>,
    /// Custom headers, already validated by [`one_click_unsubscribe_headers`].
    pub headers: Vec<(String, String)>,
}

/// A binding send: the message id, or the binding's error text.
pub type BindingFuture<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;

/// The `send()` half of a `send_email` binding, so tests can hand the mailer a fake.
pub trait EmailBinding: Send + Sync {
    fn send<'a>(&'a self, message: WireMessage) -> BindingFuture<'a>;
}

impl<B: EmailBinding + ?Sized> EmailBinding for Arc<B> {
    fn send<'a>(&'a self, message: WireMessage) -> BindingFuture<'a> {
        (**self).send(message)
    }
}

/// A header value without line breaks or other control characters: a subject or display name built
/// from user text can never add a header (`headerSafe`).
pub fn header_safe(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_control_run = false;
    for ch in value.chars() {
        if ch.is_control() {
            if !in_control_run {
                out.push(' ');
                in_control_run = true;
            }
        } else {
            out.push(ch);
            in_control_run = false;
        }
    }
    out.trim().to_owned()
}

/// Splits `Name <addr@x>` into its parts; a bare address has no name (`parseAddress`).
pub fn parse_address(value: &str) -> EmailAddress {
    let trimmed = value.trim();
    if let (Some(open), true) = (trimmed.find('<'), trimmed.ends_with('>')) {
        let name = &trimmed[..open];
        // The TS regex refuses a `<` in the name; the whole string is then a bare address.
        if !name.contains('<') {
            let name = name.trim();
            let name = name.strip_prefix('"').unwrap_or(name);
            let name = name.strip_suffix('"').unwrap_or(name).trim();
            let email = trimmed[open + 1..trimmed.len() - 1].trim();
            return EmailAddress {
                email: header_safe(email),
                name: (!name.is_empty()).then(|| header_safe(name)),
            };
        }
    }
    EmailAddress {
        email: header_safe(trimmed),
        name: None,
    }
}

/// A header list as it belongs on the wire: each name and value loses control characters (a value
/// built from user text cannot add a header line), and an entry with an empty name after that is
/// dropped.
pub fn sanitised_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    headers
        .into_iter()
        .map(|(name, value)| (header_safe(&name), header_safe(&value)))
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

/// RFC 8058 one-click unsubscribe headers for an `https://` link (`oneClickUnsubscribeHeaders`).
/// Gmail and Yahoo honour https only and Cloudflare Email Service rejects the whole send unless
/// `List-Unsubscribe` holds an angle-bracketed https or mailto URI, so an `http://` link gets no
/// headers; the body link is always there.
pub fn one_click_unsubscribe_headers(url: &str) -> Vec<(String, String)> {
    if !url.starts_with("https://") {
        return Vec::new();
    }
    vec![
        ("List-Unsubscribe".to_owned(), format!("<{url}>")),
        (
            "List-Unsubscribe-Post".to_owned(),
            "List-Unsubscribe=One-Click".to_owned(),
        ),
    ]
}

/// `cloudflareMailer.send`: the one `OutgoingMail` of this crate, in the binding's shape.
///
/// The sender is `mail.from` when set (a person's address on an onboarding mail), else the
/// configured one; `mail.from_name` replaces the display name and keeps the address. `mail.headers`
/// are sanitised here, so a value built from user text cannot add a header line.
pub fn wire_message(mail: OutgoingMail, from: &str, reply_to: &str) -> WireMessage {
    let configured = mail
        .from
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(from);
    let sender = parse_address(configured);
    let sender = match mail
        .from_name
        .as_deref()
        .map(header_safe)
        .filter(|name| !name.is_empty())
    {
        Some(name) => EmailAddress {
            email: sender.email,
            name: Some(name),
        },
        None => sender,
    };
    WireMessage {
        to: mail.to,
        from: sender,
        subject: header_safe(&mail.subject),
        text: mail.text,
        html: mail.html,
        reply_to: mail
            .reply_to
            .filter(|value| !value.trim().is_empty())
            .or_else(|| (!reply_to.is_empty()).then(|| reply_to.to_owned())),
        headers: sanitised_headers(mail.headers),
    }
}

/// The log driver's line: the whole text part, so a self-hoster without mail can copy a reset or
/// invite link out of the Worker log (`logMailer`), plus the per-message sender and headers when a
/// mail carries them (the win-back one-click pair).
pub fn log_line(mail: &OutgoingMail) -> String {
    let mut extras = String::new();
    if let Some(from) = mail
        .from
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        extras.push_str(&format!("From: {}\n", header_safe(from)));
    } else if let Some(name) = mail
        .from_name
        .as_deref()
        .map(header_safe)
        .filter(|name| !name.is_empty())
    {
        extras.push_str(&format!("From name: {name}\n"));
    }
    for (name, value) in sanitised_headers(mail.headers.clone()) {
        extras.push_str(&format!("{name}: {value}\n"));
    }
    format!(
        "{LOG_NOT_CONFIGURED}\nTo: {}\n{extras}Subject: {}\n\n{}\n[mail] end",
        mail.to, mail.subject, mail.text
    )
}

/// The mailer the cron's data-export tick passes to `DataExportOptions`: this deployment's own
/// binding (or log driver). Without it, an email export records "The email with the download links
/// could not be sent." and retries transiently for ever.
pub fn export_mailer(state: &fr_api::AppState) -> Option<&dyn Mailer> {
    state.mailer().map(|mailer| mailer.as_ref() as &dyn Mailer)
}

/// The `EMAIL` binding as [`EmailBinding`].
pub struct WorkerEmail {
    binding: SendWrapper<worker::SendEmail>,
}

impl WorkerEmail {
    /// `env.send_email("EMAIL")`: the binding `wrangler.toml` declares.
    pub fn from_env(env: &worker::Env) -> Result<Self, String> {
        env.send_email(EMAIL_BINDING)
            .map(|binding| Self {
                binding: SendWrapper::new(binding),
            })
            .map_err(|error| {
                format!("the {EMAIL_BINDING} send_email binding is unavailable: {error}")
            })
    }
}

impl EmailBinding for WorkerEmail {
    fn send<'a>(&'a self, message: WireMessage) -> BindingFuture<'a> {
        Box::pin(SendFuture::new(async move {
            let WireMessage {
                to,
                from,
                subject,
                text,
                html,
                reply_to,
                headers,
            } = message;
            let builder = match &from.name {
                Some(name) => worker::SendEmailBuilder::builder_with_email_address_and_str(
                    &worker::EmailAddress::new(name, &from.email),
                    &to,
                    &subject,
                ),
                None => worker::SendEmailBuilder::builder(&from.email, &to, &subject),
            };
            let mut builder = builder.text(&text).html(&html);
            if let Some(reply_to) = reply_to {
                builder = builder.reply_to(&reply_to);
            }
            let builder = builder.build();
            if !headers.is_empty() {
                // The binding takes a plain `{ [key]: string }`; `Object<JsString>` is that shape.
                use wasm_bindgen::JsCast;
                let object: js_sys::Object<js_sys::JsString> =
                    js_sys::Object::new().unchecked_into();
                for (name, value) in &headers {
                    let set = js_sys::Reflect::set(
                        object.as_ref(),
                        &wasm_bindgen::JsValue::from_str(name),
                        &wasm_bindgen::JsValue::from_str(value),
                    );
                    if !matches!(set, Ok(true)) {
                        return Err(format!("the {name} header is not valid"));
                    }
                }
                builder.set_headers(&object);
            }
            self.binding
                .send_with_builder(&builder)
                .await
                .map(|sent| sent.message_id())
                .map_err(|error| String::from(error.message()))
        }))
    }
}

/// `cloudflareMailer`: the router's mailer over a `send_email` binding.
pub struct CloudflareMailer<B = WorkerEmail> {
    binding: B,
    from: String,
    reply_to: String,
}

impl<B> CloudflareMailer<B> {
    /// The Cloud sender (`no-reply@vocostar.com`, Reply-To `hello@vocostar.com`).
    pub fn new(binding: B) -> Self {
        Self::with_sender(binding, CLOUD_FROM, CLOUD_REPLY_TO)
    }

    /// A deployment with its own sender (the binding's `allowed_sender_addresses` must allow it).
    pub fn with_sender(binding: B, from: impl Into<String>, reply_to: impl Into<String>) -> Self {
        Self {
            binding,
            from: from.into(),
            reply_to: reply_to.into(),
        }
    }
}

impl<B: EmailBinding + 'static> Mailer for CloudflareMailer<B> {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        let message = wire_message(mail, &self.from, &self.reply_to);
        Box::pin(async move {
            self.binding
                .send(message)
                .await
                .map(|_message_id| true)
                .map_err(|error| error.to_string())
        })
    }
}

/// `logMailer`: no driver configured, so the email and its links go to the Worker log and nothing
/// is sent. The sink is injectable so a native test asserts the exact line.
pub struct LogMailer {
    sink: Arc<dyn Fn(&str) + Send + Sync>,
}

impl LogMailer {
    pub fn new() -> Self {
        Self::with_sink(Arc::new(|line: &str| worker::console_log!("{line}")))
    }

    pub fn with_sink(sink: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        Self { sink }
    }
}

impl Default for LogMailer {
    fn default() -> Self {
        Self::new()
    }
}

impl Mailer for LogMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        let sink = Arc::clone(&self.sink);
        Box::pin(async move {
            sink(&log_line(&mail));
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn mail() -> OutgoingMail {
        OutgoingMail {
            to: "ana@example.com".to_owned(),
            subject: "Reset your FullRevenue password".to_owned(),
            text: "Reset your password\n\nhttps://up.vocostar.com/reset?t=abc".to_owned(),
            html: "<p>Reset your password</p>".to_owned(),
            reply_to: None,
            headers: Vec::new(),
            from_name: None,
            from: None,
        }
    }

    #[derive(Default)]
    struct FakeBinding {
        sent: Mutex<Vec<WireMessage>>,
    }

    impl EmailBinding for FakeBinding {
        fn send<'a>(&'a self, message: WireMessage) -> BindingFuture<'a> {
            Box::pin(async move {
                self.sent.lock().unwrap().push(message);
                Ok("msg_1".to_owned())
            })
        }
    }

    #[tokio::test]
    async fn the_binding_receives_the_exact_message() {
        let binding = Arc::new(FakeBinding::default());
        let mailer = CloudflareMailer::new(Arc::clone(&binding));
        assert!(
            mailer
                .send(OutgoingMail {
                    subject: "Hello\r\nBcc: evil@example.com".to_owned(),
                    ..mail()
                })
                .await
                .expect("the send")
        );
        let sent = binding.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let message = &sent[0];
        assert_eq!(
            message.from,
            EmailAddress {
                email: "no-reply@vocostar.com".to_owned(),
                name: Some("FullRevenue".to_owned()),
            }
        );
        assert_eq!(message.to, "ana@example.com");
        assert_eq!(
            message.subject, "Hello Bcc: evil@example.com",
            "a newline in a subject never becomes a header"
        );
        assert_eq!(message.reply_to.as_deref(), Some(CLOUD_REPLY_TO));
        assert_eq!(message.headers, Vec::<(String, String)>::new());
        assert_eq!(message.text, mail().text);
        assert_eq!(message.html, mail().html);
    }

    #[tokio::test]
    async fn a_reply_to_on_the_mail_wins() {
        let binding = Arc::new(FakeBinding::default());
        let mailer = CloudflareMailer::new(Arc::clone(&binding));
        mailer
            .send(OutgoingMail {
                reply_to: Some("support@example.com".to_owned()),
                ..mail()
            })
            .await
            .expect("the send");
        assert_eq!(
            binding.sent.lock().unwrap()[0].reply_to.as_deref(),
            Some("support@example.com")
        );
    }

    #[tokio::test]
    async fn the_binding_receives_the_per_message_sender_and_headers() {
        let binding = Arc::new(FakeBinding::default());
        let mailer = CloudflareMailer::new(Arc::clone(&binding));
        assert!(
            mailer
                .send(OutgoingMail {
                    from_name: Some("Kai\r\nBcc: evil@example.com".to_owned()),
                    headers: one_click_unsubscribe_headers(
                        "https://up.vocostar.com/unsubscribe?t=abc",
                    ),
                    ..mail()
                })
                .await
                .expect("the send")
        );
        {
            let sent = binding.sent.lock().unwrap();
            assert_eq!(
                sent[0].from,
                EmailAddress {
                    email: "no-reply@vocostar.com".to_owned(),
                    name: Some("Kai Bcc: evil@example.com".to_owned()),
                },
                "the app name is the display name on the configured address, and a newline never adds a header"
            );
            assert_eq!(
                sent[0].headers,
                vec![
                    (
                        "List-Unsubscribe".to_owned(),
                        "<https://up.vocostar.com/unsubscribe?t=abc>".to_owned()
                    ),
                    (
                        "List-Unsubscribe-Post".to_owned(),
                        "List-Unsubscribe=One-Click".to_owned()
                    ),
                ]
            );
        }

        // A whole sender replaces the configured one (onboarding mail from a person).
        assert!(
            mailer
                .send(OutgoingMail {
                    from: Some("Kai <kai@example.com>".to_owned()),
                    ..mail()
                })
                .await
                .expect("the send")
        );
        assert_eq!(
            binding.sent.lock().unwrap()[1].from,
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: Some("Kai".to_owned()),
            }
        );
    }

    #[tokio::test]
    async fn a_refused_send_is_an_error_not_a_success() {
        struct Refusing;
        impl EmailBinding for Refusing {
            fn send<'a>(&'a self, _message: WireMessage) -> BindingFuture<'a> {
                Box::pin(async { Err("E_SENDER_NOT_VERIFIED".to_owned()) })
            }
        }
        let error = CloudflareMailer::new(Refusing)
            .send(mail())
            .await
            .expect_err("a refusal");
        assert_eq!(error, "E_SENDER_NOT_VERIFIED");
    }

    #[test]
    fn addresses_split_like_the_typescript() {
        assert_eq!(
            parse_address("FullRevenue <no-reply@vocostar.com>"),
            EmailAddress {
                email: "no-reply@vocostar.com".to_owned(),
                name: Some("FullRevenue".to_owned()),
            }
        );
        assert_eq!(
            parse_address("\"Kai Müller\" <kai@example.com>"),
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: Some("Kai Müller".to_owned()),
            }
        );
        assert_eq!(
            parse_address("<kai@example.com>"),
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: None,
            }
        );
        assert_eq!(
            parse_address("  kai@example.com "),
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: None,
            }
        );
        // Like the TS regex, `[^>]+` lets the address hold a second `<`, so the first one splits.
        assert_eq!(
            parse_address("a < b <kai@example.com>"),
            EmailAddress {
                email: "b <kai@example.com".to_owned(),
                name: Some("a".to_owned()),
            }
        );
    }

    #[test]
    fn a_header_never_carries_a_line_break() {
        assert_eq!(
            header_safe("Hello\r\nBcc: evil@example.com"),
            "Hello Bcc: evil@example.com"
        );
        assert_eq!(header_safe("a\u{0}\u{1}b"), "a b");
        assert_eq!(header_safe("  padded  "), "padded");
        assert_eq!(header_safe("Grüße\r\n"), "Grüße");
        // A display name loses a newline too, so `<` parsing cannot smuggle a header.
        assert_eq!(
            parse_address("Kai\r\nBcc: x@y <kai@example.com>")
                .name
                .as_deref(),
            Some("Kai Bcc: x@y")
        );
    }

    #[test]
    fn unsubscribe_headers_need_https() {
        assert_eq!(
            one_click_unsubscribe_headers("https://up.vocostar.com/unsubscribe?t=abc"),
            vec![
                (
                    "List-Unsubscribe".to_owned(),
                    "<https://up.vocostar.com/unsubscribe?t=abc>".to_owned()
                ),
                (
                    "List-Unsubscribe-Post".to_owned(),
                    "List-Unsubscribe=One-Click".to_owned()
                ),
            ]
        );
        assert!(
            one_click_unsubscribe_headers("http://localhost:8787/unsubscribe?t=abc").is_empty()
        );
        assert!(one_click_unsubscribe_headers("mailto:hello@vocostar.com").is_empty());
    }

    #[test]
    fn the_log_driver_prints_the_sender_and_headers() {
        let line = log_line(&OutgoingMail {
            from_name: Some("Kai".to_owned()),
            headers: one_click_unsubscribe_headers("https://up.vocostar.com/unsubscribe?t=abc"),
            ..mail()
        });
        assert!(line.contains("From name: Kai\n"), "{line}");
        assert!(
            line.contains("List-Unsubscribe: <https://up.vocostar.com/unsubscribe?t=abc>\n"),
            "{line}"
        );
        assert!(
            line.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click\n"),
            "{line}"
        );
    }

    #[tokio::test]
    async fn the_log_driver_prints_the_email_and_its_links() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&lines);
        let mailer = LogMailer::with_sink(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_owned());
        }));
        assert!(mailer.send(mail()).await.expect("the log send"));
        let logged = lines.lock().unwrap();
        assert_eq!(logged.len(), 1);
        assert_eq!(
            logged[0],
            "[mail] No mail driver is configured (set FULLREVENUE_SMTP_URL to send email). This email was not sent:\n\
             To: ana@example.com\n\
             Subject: Reset your FullRevenue password\n\n\
             Reset your password\n\n\
             https://up.vocostar.com/reset?t=abc\n\
             [mail] end"
        );
    }

    #[tokio::test]
    async fn the_cron_hands_its_export_email_to_the_state_mailer() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&lines);
        let state = fr_api::AppState::new(None, chrono::Utc::now).with_mailer(Arc::new(
            LogMailer::with_sink(Arc::new(move |line: &str| {
                sink.lock().unwrap().push(line.to_owned());
            })),
        ));
        let mailer = export_mailer(&state).expect("the state this Worker builds always has one");
        assert!(
            mailer
                .send(OutgoingMail {
                    to: "ana@example.com".to_owned(),
                    subject: "Email export: data export for 2026-09-01 (1 file)".to_owned(),
                    text: "Download: https://up.vocostar.com/v2/data-exports/download/x".to_owned(),
                    html: "<p>Download</p>".to_owned(),
                    reply_to: None,
                    headers: Vec::new(),
                    from_name: None,
                    from: None,
                })
                .await
                .expect("the export email"),
            "the run's email is accepted instead of failing transiently"
        );
        assert_eq!(lines.lock().unwrap().len(), 1);
    }
}
