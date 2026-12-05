//! Self-hosted email: `FULLREVENUE_SMTP_URL` through `lettre`, and the log driver when it is unset.
//!
//! This is `apps/server/src/mail/smtp.ts` (`smtpMailer`) and `apps/server/src/mail/index.ts`
//! (`logMailer`) in Rust, and the last of the three drivers `mail/index.ts` names. `smtp://` uses
//! STARTTLS when the server offers it on the given port (587 when unset); `smtps://` wraps the
//! connection in TLS (465 when unset) — the same reading of the URL as `new URL` + nodemailer.
//!
//! Without `FULLREVENUE_SMTP_URL`, every composed email (links included) is printed to stderr, exactly
//! like the TypeScript fallback: a self-hoster can copy a reset or invite link out of
//! `docker compose logs`.

use std::sync::Arc;
use std::time::Duration;

use fr_api::{MailFuture, Mailer, OutgoingMail};
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};

/// Where the log driver gets no custom sender: `entry.node.ts`'s
/// `FULLREVENUE_MAIL_FROM || "FullRevenue <no-reply@localhost>"`.
pub const DEFAULT_FROM: &str = "FullRevenue <no-reply@localhost>";
/// The line the log driver prints when `FULLREVENUE_SMTP_URL` is unset (`logMailer`).
pub const LOG_NOT_CONFIGURED: &str = "[mail] No mail driver is configured (set FULLREVENUE_SMTP_URL to send email). This email was not sent:";
/// How long one SMTP session may take, whole (`socketTimeout: 30_000`).
pub const SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// One address on the wire, split from `Name <addr@x>` like `parseAddress`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmailAddress {
    pub email: String,
    pub name: Option<String>,
}

/// The parsed `FULLREVENUE_SMTP_URL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    /// `smtps://`: TLS from the first byte. `smtp://`: STARTTLS when the server offers it.
    pub secure: bool,
    pub username: Option<String>,
    pub password: Option<String>,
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
/// Cloudflare Email Service rejects a send whose `List-Unsubscribe` is not an angle-bracketed https
/// (or mailto) URI, and Gmail and Yahoo honour https only, so an `http://` link gets none; the body
/// link is always there.
///
/// The callers are in `fr-api` (the win-back send builds `OutgoingMail::headers`); this copy stays
/// for the driver's own tests and to keep the Worker and Node adapters in step.
#[allow(dead_code)]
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

/// `new URL(url)` for `FULLREVENUE_SMTP_URL`: scheme, credentials, host and port.
pub fn parse_smtp_url(url: &str) -> Result<SmtpConfig, String> {
    let url = url.trim();
    let (secure, rest) = if let Some(rest) = url.strip_prefix("smtps://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("smtp://") {
        (false, rest)
    } else {
        return Err("FULLREVENUE_SMTP_URL must start with smtp:// or smtps://".to_owned());
    };
    // A query or fragment carries nothing for SMTP (nodemailer ignores them too).
    let authority = rest
        .split(['?', '#'])
        .next()
        .unwrap_or(rest)
        .trim_end_matches('/');
    let (credentials, host_port) = match authority.rsplit_once('@') {
        Some((credentials, host_port)) => (Some(credentials), host_port),
        None => (None, authority),
    };
    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        // An IPv6 literal: `[::1]:587`.
        let (host, rest) = rest
            .split_once(']')
            .ok_or_else(|| "FULLREVENUE_SMTP_URL has an unterminated IPv6 host".to_owned())?;
        (host.to_owned(), rest.strip_prefix(':'))
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => (host.to_owned(), Some(port)),
            None => (host_port.to_owned(), None),
        }
    };
    if host.is_empty() {
        return Err("FULLREVENUE_SMTP_URL names no host".to_owned());
    }
    let port = match port.filter(|port| !port.is_empty()) {
        Some(port) => port
            .parse::<u16>()
            .map_err(|_| format!("FULLREVENUE_SMTP_URL has an invalid port: {port}"))?,
        None if secure => 465,
        None => 587,
    };
    let (username, password) = match credentials {
        Some(credentials) => match credentials.split_once(':') {
            Some((user, password)) => (Some(percent_decode(user)), Some(percent_decode(password))),
            None => (Some(percent_decode(credentials)), None),
        },
        None => (None, None),
    };
    Ok(SmtpConfig {
        host,
        port,
        secure,
        username,
        password,
    })
}

/// `decodeURIComponent`: `%40` and `%3A` in a password must not split the URL.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `smtpMailer`: the SMTP transport this deployment sends through.
pub struct SmtpMailer {
    config: SmtpConfig,
    from: String,
    reply_to: Option<String>,
}

impl SmtpMailer {
    pub fn new(config: SmtpConfig, from: impl Into<String>, reply_to: Option<String>) -> Self {
        Self {
            config,
            from: from.into(),
            reply_to: reply_to.filter(|value| !value.trim().is_empty()),
        }
    }

    /// The lettre message for one `OutgoingMail`: sender, headers, text and HTML alternative.
    ///
    /// The sender is `mail.from` when set (a person's address on an onboarding mail), else the
    /// configured one; `mail.from_name` replaces the display name and keeps the address. Both paths
    /// match `smtpMailer` in `apps/server/src/mail/smtp.ts`.
    pub fn message(&self, mail: OutgoingMail) -> Result<Message, String> {
        let configured = mail
            .from
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&self.from);
        let sender = parse_address(configured);
        let name = mail
            .from_name
            .as_deref()
            .map(header_safe)
            .filter(|name| !name.is_empty())
            .or_else(|| sender.name.clone());
        let from = Mailbox::new(
            name,
            sender
                .email
                .parse()
                .map_err(|error| format!("{configured} is not a sender address: {error}"))?,
        );
        let mut builder = Message::builder()
            .from(from)
            .to(mail
                .to
                .trim()
                .parse::<Mailbox>()
                .map_err(|error| format!("{} is not a recipient address: {error}", mail.to))?)
            .subject(header_safe(&mail.subject));
        let reply_to = mail
            .reply_to
            .filter(|value| !value.trim().is_empty())
            .or_else(|| self.reply_to.clone());
        if let Some(reply_to) = reply_to {
            builder = builder.reply_to(
                reply_to
                    .trim()
                    .parse()
                    .map_err(|error| format!("Reply-To {reply_to} is not an address: {error}"))?,
            );
        }
        for (name, value) in sanitised_headers(mail.headers) {
            let name = HeaderName::new_from_ascii(name.clone())
                .map_err(|error| format!("{name} is not a header name: {error}"))?;
            builder = builder.raw_header(HeaderValue::new(name, value));
        }
        builder
            .multipart(MultiPart::alternative_plain_html(mail.text, mail.html))
            .map_err(|error| error.to_string())
    }
}

/// One SMTP session: connect, send, quit. The transport is built per send so no connection state
/// crosses an `await` (nodemailer reuses a pool; a self-hosted server sends few emails).
fn deliver(config: SmtpConfig, message: Message) -> Result<(), String> {
    let mut builder = if config.secure {
        SmtpTransport::relay(&config.host)
            .map_err(|error| error.to_string())?
            .port(config.port)
            .tls(Tls::Wrapper(
                TlsParameters::new(config.host.clone()).map_err(|error| error.to_string())?,
            ))
    } else {
        // STARTTLS when the server offers it, plaintext otherwise (nodemailer's `secure: false`).
        SmtpTransport::builder_dangerous(&config.host)
            .port(config.port)
            .tls(Tls::Opportunistic(
                TlsParameters::new(config.host.clone()).map_err(|error| error.to_string())?,
            ))
    };
    if let (Some(username), Some(password)) = (&config.username, &config.password) {
        builder = builder.credentials(Credentials::new(username.clone(), password.clone()));
    }
    let transport = builder.timeout(Some(SMTP_TIMEOUT)).build();
    transport
        .send(&message)
        .map(|_response| ())
        .map_err(|error| error.to_string())
}

impl Mailer for SmtpMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        let message = self.message(mail);
        Box::pin(async move {
            let message = message?;
            let config = self.config.clone();
            tokio::task::spawn_blocking(move || deliver(config, message))
                .await
                .map_err(|error| format!("the SMTP send did not run: {error}"))?
                .map(|()| true)
        })
    }
}

/// `logMailer`: no SMTP URL, so the email and its links go to stderr and nothing is sent. The sink
/// is injectable so a test asserts the exact line.
pub struct LogMailer {
    sink: Arc<dyn Fn(&str) + Send + Sync>,
}

impl LogMailer {
    pub fn new() -> Self {
        Self::with_sink(Arc::new(|line: &str| eprintln!("{line}")))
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

/// The log driver's line: the whole text part, so a self-hoster without mail can copy a reset or
/// invite link out of the log (`logMailer`), plus the per-message sender and headers when a mail
/// carries them (the win-back one-click pair).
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

/// The self-hosted driver: SMTP when `FULLREVENUE_SMTP_URL` is set, the log otherwise
/// (`entry.node.ts`).
pub fn mailer_from_env(read: &dyn Fn(&str) -> Option<String>) -> Result<Arc<dyn Mailer>, String> {
    let value = |name: &str| {
        read(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let Some(url) = value("FULLREVENUE_SMTP_URL") else {
        return Ok(Arc::new(LogMailer::new()));
    };
    let config = parse_smtp_url(&url)?;
    Ok(Arc::new(SmtpMailer::new(
        config,
        value("FULLREVENUE_MAIL_FROM").unwrap_or_else(|| DEFAULT_FROM.to_owned()),
        value("FULLREVENUE_MAIL_REPLY_TO"),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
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

    fn lookup(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    /// A deliberately small SMTP server: greeting, EHLO, MAIL/RCPT, DATA (captured), QUIT. It does
    /// not advertise STARTTLS, so the opportunistic transport stays on plaintext.
    fn fake_smtp() -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("the address").port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let messages = Arc::clone(&captured);
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("one client");
            let mut reader = BufReader::new(stream.try_clone().expect("a reader"));
            let mut writer = stream;
            writer
                .write_all(b"220 localhost ESMTP\r\n")
                .expect("greeting");
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).expect("a command") == 0 {
                    break;
                }
                let command = line.trim_end().to_ascii_uppercase();
                if command.starts_with("EHLO") || command.starts_with("HELO") {
                    writer
                        .write_all(b"250-localhost\r\n250 8BITMIME\r\n")
                        .expect("ehlo");
                } else if command.starts_with("DATA") {
                    writer
                        .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                        .expect("data");
                    let mut body = String::new();
                    loop {
                        let mut chunk = String::new();
                        if reader.read_line(&mut chunk).expect("a body line") == 0 {
                            break;
                        }
                        if chunk == ".\r\n" || chunk == ".\n" {
                            break;
                        }
                        body.push_str(&chunk);
                    }
                    messages.lock().unwrap().push(body);
                    writer.write_all(b"250 OK\r\n").expect("accepted");
                } else if command.starts_with("QUIT") {
                    writer.write_all(b"221 Bye\r\n").expect("bye");
                    break;
                } else {
                    writer.write_all(b"250 OK\r\n").expect("ok");
                }
            }
        });
        (port, captured, handle)
    }

    #[test]
    fn the_smtp_url_reads_like_new_url() {
        let config = parse_smtp_url("smtp://user:p%40ss@mail.example.com:587").expect("a URL");
        assert_eq!(
            config,
            SmtpConfig {
                host: "mail.example.com".to_owned(),
                port: 587,
                secure: false,
                username: Some("user".to_owned()),
                password: Some("p@ss".to_owned()),
            }
        );
        assert_eq!(
            parse_smtp_url("smtps://mail.example.com")
                .expect("a URL")
                .port,
            465
        );
        assert_eq!(
            parse_smtp_url("smtp://mail.example.com")
                .expect("a URL")
                .port,
            587,
            "smtp:// defaults to 587, smtps:// to 465"
        );
        assert_eq!(
            parse_smtp_url("smtp://[::1]:2525").expect("a URL"),
            SmtpConfig {
                host: "::1".to_owned(),
                port: 2525,
                secure: false,
                username: None,
                password: None,
            }
        );
        assert!(parse_smtp_url("https://mail.example.com").is_err());
        assert!(parse_smtp_url("smtp://mail.example.com:notaport").is_err());
    }

    #[tokio::test]
    async fn smtp_sends_through_a_real_session() {
        let (port, captured, handle) = fake_smtp();
        let mailer = SmtpMailer::new(
            SmtpConfig {
                host: "127.0.0.1".to_owned(),
                port,
                secure: false,
                username: None,
                password: None,
            },
            DEFAULT_FROM,
            Some("hello@vocostar.com".to_owned()),
        );
        assert!(
            mailer
                .send(OutgoingMail {
                    text: "Your code is 123456".to_owned(),
                    html: "<p>Your code is 123456</p>".to_owned(),
                    subject: "Confirm your email\r\nBcc: evil@example.com".to_owned(),
                    ..mail()
                })
                .await
                .expect("the send"),
            "the fake server accepted it"
        );
        handle.join().expect("the server ends");
        let messages = captured.lock().unwrap();
        assert_eq!(messages.len(), 1);
        let message = &messages[0];
        assert!(
            message.contains("From: FullRevenue <no-reply@localhost>"),
            "{message}"
        );
        assert!(message.contains("To: ana@example.com"), "{message}");
        assert!(
            message.contains("Subject: Confirm your email Bcc: evil@example.com"),
            "a CRLF in a subject never becomes a second header: {message}"
        );
        assert!(
            message.contains("Reply-To: hello@vocostar.com"),
            "{message}"
        );
        assert!(
            message.contains("Content-Type: multipart/alternative"),
            "{message}"
        );
        assert!(message.contains("Your code is 123456"), "{message}");
        assert!(
            message.contains("text/plain") && message.contains("text/html"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn smtp_sends_the_per_message_sender_and_unsubscribe_pair() {
        let (port, captured, handle) = fake_smtp();
        let mailer = SmtpMailer::new(
            SmtpConfig {
                host: "127.0.0.1".to_owned(),
                port,
                secure: false,
                username: None,
                password: None,
            },
            DEFAULT_FROM,
            None,
        );
        assert!(
            mailer
                .send(OutgoingMail {
                    from_name: Some("Kai".to_owned()),
                    headers: one_click_unsubscribe_headers(
                        "https://up.vocostar.com/unsubscribe?t=abc",
                    ),
                    ..mail()
                })
                .await
                .expect("the send"),
            "the fake server accepted it"
        );
        handle.join().expect("the server ends");
        let messages = captured.lock().unwrap();
        let message = &messages[0];
        assert!(
            message.contains("From: Kai <no-reply@localhost>"),
            "the app name is the display name on the configured address: {message}"
        );
        assert!(
            message.contains("List-Unsubscribe: <https://up.vocostar.com/unsubscribe?t=abc>"),
            "{message}"
        );
        assert!(
            message.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn an_http_unsubscribe_link_adds_no_header() {
        let (port, captured, handle) = fake_smtp();
        let mailer = SmtpMailer::new(
            SmtpConfig {
                host: "127.0.0.1".to_owned(),
                port,
                secure: false,
                username: None,
                password: None,
            },
            DEFAULT_FROM,
            None,
        );
        assert!(
            mailer
                .send(OutgoingMail {
                    from: Some("Kai <kai@example.com>".to_owned()),
                    headers: one_click_unsubscribe_headers(
                        "http://localhost:8787/unsubscribe?t=abc",
                    ),
                    ..mail()
                })
                .await
                .expect("the send"),
            "the fake server accepted it"
        );
        handle.join().expect("the server ends");
        let messages = captured.lock().unwrap();
        let message = &messages[0];
        assert!(
            message.contains("From: Kai <kai@example.com>"),
            "a whole sender replaces the configured one: {message}"
        );
        assert!(
            !message.contains("List-Unsubscribe"),
            "an http link gets no one-click headers: {message}"
        );
    }

    #[test]
    fn the_log_driver_prints_the_sender_and_headers() {
        let line = log_line(&OutgoingMail {
            from: Some("Kai <kai@example.com>".to_owned()),
            headers: one_click_unsubscribe_headers("https://up.vocostar.com/unsubscribe?t=abc"),
            ..mail()
        });
        assert!(line.contains("From: Kai <kai@example.com>\n"), "{line}");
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
    async fn without_a_url_every_email_is_logged() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let mailer = mailer_from_env(&lookup(&[])).expect("the log driver");
        let sink = Arc::clone(&lines);
        let logger = LogMailer::with_sink(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_owned());
        }));
        assert!(logger.send(mail()).await.expect("the log send"));
        assert_eq!(
            lines.lock().unwrap()[0],
            "[mail] No mail driver is configured (set FULLREVENUE_SMTP_URL to send email). This email was not sent:\n\
             To: ana@example.com\n\
             Subject: Reset your FullRevenue password\n\n\
             Reset your password\n\n\
             https://up.vocostar.com/reset?t=abc\n\
             [mail] end"
        );
        assert!(
            mailer.send(mail()).await.expect("the default driver sends"),
            "no SMTP URL still answers accepted, like `logMailer`"
        );
    }

    #[test]
    fn a_bad_smtp_url_is_reported_not_ignored() {
        let read = lookup(&[("FULLREVENUE_SMTP_URL", "https://mail.example.com")]);
        let error = mailer_from_env(&read).err().expect("the error");
        assert!(error.contains("smtp:// or smtps://"), "{error}");
    }

    #[test]
    fn addresses_split_like_the_typescript() {
        assert_eq!(
            parse_address("FullRevenue <no-reply@localhost>"),
            EmailAddress {
                email: "no-reply@localhost".to_owned(),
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
            parse_address("kai@example.com"),
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: None,
            }
        );
        assert_eq!(
            parse_address("<kai@example.com>"),
            EmailAddress {
                email: "kai@example.com".to_owned(),
                name: None,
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
    }
}
