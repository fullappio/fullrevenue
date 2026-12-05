//! The Worker-side authentication and ownership check for `/agents/assistant/{id}`.
//!
//! Ported from `apps/server/src/assistant-agent.worker.ts` (`routeAssistantAgent`), the only place
//! the TypeScript Worker authenticates before forwarding to the `AssistantAgent` Durable Object:
//!
//! | Check | Answer (the TypeScript's status and body) |
//! |---|---|
//! | the id is a conversation id (`aic…`) | 404 `{"object":"error","type":"resource_missing","message":"Not found."}` |
//! | `Origin` is present and its host is not this request's host | the same 404 |
//! | `Sec-Fetch-Site` is `cross-site` or `same-site` | the same 404 |
//! | no unexpired `fr_session` session | 401 `type: authentication_error`, "Sign in to use FullRevenue AI." |
//! | the conversation is missing, another person's, or its project membership is gone | 404 `type: resource_missing`, "Conversation not found." |
//! | the enterprise extension denies (deprovisioned, enforced SSO) | the extension's 403 or 404 |
//! | otherwise | forward, with every `x-fullrevenue-ai-*` rebuilt from the database |
//!
//! A secret API key (`Authorization: Bearer sk_…`) is deliberately **not** accepted: the
//! TypeScript route only reads the cookie, because a conversation belongs to a signed-in person.
//!
//! The decision itself ([`decide`]) takes rows, never a database, so `cargo test` covers every
//! branch. The async wrapper ([`authorize`]) is the Worker-only part that reads them.
//!
//! `FULLREVENUE_ASSISTANT_FAKE=1` is the local-only demo path: it skips every check and sets no
//! owner headers, so the Durable Object falls back to its local owner and `wrangler dev` needs
//! neither a session nor a database. A deployed Worker must never set it; the same variable also
//! switches the object's model to the demo transport.

use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// The header prefix the Durable Object trusts. Every header under it that the browser sent is
/// removed before forwarding; only this route sets it, from the database.
const OWNER_PREFIX: &str = "x-fullrevenue-ai-";

/// The owner headers the Durable Object reads (`fr-assistant/src/store.rs`, `Owner`).
const USER_HEADER: &str = "x-fullrevenue-ai-user";
const PROJECT_HEADER: &str = "x-fullrevenue-ai-project";
const ROLE_HEADER: &str = "x-fullrevenue-ai-role";
const ACCESS_HEADER: &str = "x-fullrevenue-ai-access";
const USER_NAME_HEADER: &str = "x-fullrevenue-ai-user-name";
const USER_EMAIL_HEADER: &str = "x-fullrevenue-ai-user-email";
const PROJECT_NAME_HEADER: &str = "x-fullrevenue-ai-project-name";

// `SESSION_COOKIE` in `services/sessions.ts`: the only credential this route accepts (a person's
// conversation, never a secret API key).

/// What the browser sent that decides the origin rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestFacts<'a> {
    /// This request's host (`new URL(req.url).host`).
    pub host: &'a str,
    /// The `Origin` header, when the browser sent one.
    pub origin: Option<&'a str>,
    /// The `Sec-Fetch-Site` header, when the browser sent one.
    pub sec_fetch_site: Option<&'a str>,
}

impl RequestFacts<'_> {
    /// The TypeScript's `origin !== null && hostOf(origin) !== url.host`: a socket handshake always
    /// carries `Origin`, and only the same host passes (`null` and malformed origins never do).
    fn origin_is_foreign(&self) -> bool {
        let Some(origin) = self.origin else {
            return false;
        };
        match host_of(origin) {
            Some(host) => !host.eq_ignore_ascii_case(self.host),
            None => true,
        }
    }

    /// The TypeScript's `sec-fetch-site` check: `cross-site` (another site) and `same-site`
    /// (another subdomain) are refused; `same-origin`, `none` and a missing header pass.
    fn sec_fetch_site_is_foreign(&self) -> bool {
        matches!(self.sec_fetch_site, Some("cross-site") | Some("same-site"))
    }
}

/// The signed-in caller, reduced to what the ownership check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUser {
    pub user_id: String,
}

/// The owner values the Durable Object stores on its first request and checks on every later one.
/// Built from the database row, never from a request header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerHeaders {
    pub user_id: String,
    pub project_id: String,
    pub role: String,
    pub access: String,
    pub user_name: Option<String>,
    pub user_email: String,
    pub project_name: String,
}

impl OwnerHeaders {
    fn from_row(
        session: &SessionUser,
        conversation: &fr_db::assistant::ConversationAccessRow,
    ) -> Self {
        Self {
            user_id: session.user_id.clone(),
            project_id: conversation.project_id.clone(),
            role: conversation.role.clone(),
            access: conversation.ai_access.clone(),
            user_name: conversation.user_name.clone(),
            user_email: conversation.user_email.clone(),
            project_name: conversation.project_name.clone(),
        }
    }

    fn entries(&self) -> Vec<(&'static str, &str)> {
        let mut entries = vec![
            (USER_HEADER, self.user_id.as_str()),
            (PROJECT_HEADER, self.project_id.as_str()),
            (ROLE_HEADER, self.role.as_str()),
            (ACCESS_HEADER, self.access.as_str()),
            (USER_EMAIL_HEADER, self.user_email.as_str()),
            (PROJECT_NAME_HEADER, self.project_name.as_str()),
        ];
        if let Some(name) = &self.user_name {
            entries.push((USER_NAME_HEADER, name.as_str()));
        }
        entries
    }
}

/// A refusal: the Worker answers it instead of forwarding anything to the Durable Object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub status: StatusCode,
    /// The `type` string, which the TypeScript derives from the status alone.
    pub kind: &'static str,
    pub message: String,
}

impl Denial {
    /// The path/origin refusal: the route does not reveal that it exists.
    pub fn not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            kind: "resource_missing",
            message: "Not found.".to_owned(),
        }
    }

    /// No unexpired `fr_session` session.
    pub fn sign_in() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            kind: "authentication_error",
            message: "Sign in to use FullRevenue AI.".to_owned(),
        }
    }

    /// The conversation does not belong to the caller, or the caller left its project.
    pub fn conversation_not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            kind: "resource_missing",
            message: "Conversation not found.".to_owned(),
        }
    }

    /// `json(status, message)` in the TypeScript picks the type from the status alone, so the
    /// enterprise extension's 403 is `resource_missing` too.
    pub fn from_extension(status: StatusCode, message: String) -> Self {
        Self {
            status,
            kind: if status == StatusCode::UNAUTHORIZED {
                "authentication_error"
            } else {
                "resource_missing"
            },
            message,
        }
    }

    /// A database or configuration failure. The TypeScript has no equivalent body (Hono answers a
    /// plain 500); this keeps the route's JSON shape and names the cause in the log only.
    pub fn internal() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            kind: "server_error",
            message: "There was an internal server error.".to_owned(),
        }
    }

    pub fn body(&self) -> Value {
        json!({
            "object": "error",
            "type": self.kind,
            "message": self.message,
        })
    }

    pub fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

/// What the route does with one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Authenticated and the conversation belongs to the caller: forward with these headers.
    Allow(OwnerHeaders),
    /// `FULLREVENUE_ASSISTANT_FAKE=1`: forward without owner headers (the Durable Object's local
    /// owner).
    Local,
    /// Refuse; nothing is forwarded.
    Deny(Denial),
}

/// The route decision, from rows alone.
///
/// `conversation` is the row [`fr_db::assistant::conversation_access`] returned for the session's
/// user; `extension` is the enterprise deny ([`fr_api::assistant::project_access_denial`]) when
/// there is one. The order is the TypeScript's: origin, then session, then ownership, then the
/// extension.
pub fn decide(
    facts: &RequestFacts<'_>,
    session: Option<&SessionUser>,
    conversation: Option<&fr_db::assistant::ConversationAccessRow>,
    extension: Option<Denial>,
) -> Verdict {
    if facts.origin_is_foreign() || facts.sec_fetch_site_is_foreign() {
        return Verdict::Deny(Denial::not_found());
    }
    let Some(session) = session else {
        return Verdict::Deny(Denial::sign_in());
    };
    let Some(conversation) = conversation else {
        return Verdict::Deny(Denial::conversation_not_found());
    };
    // The SQL already filters on the owner; checking again keeps the decision honest whatever the
    // caller passed in, and makes another person's conversation a 404, never a 403 (no id probing).
    if conversation.user_id != session.user_id {
        return Verdict::Deny(Denial::conversation_not_found());
    }
    if let Some(denial) = extension {
        return Verdict::Deny(denial);
    }
    Verdict::Allow(OwnerHeaders::from_row(session, conversation))
}

/// Remove every `x-fullrevenue-ai-*` header the client may have sent, then set the owner headers
/// from the database (or none on the local fake path).
pub fn apply_owner_headers(headers: &mut HeaderMap, owner: Option<&OwnerHeaders>) {
    let stale: Vec<_> = headers
        .keys()
        .filter(|name| name.as_str().starts_with(OWNER_PREFIX))
        .cloned()
        .collect();
    for name in stale {
        headers.remove(name);
    }
    let Some(owner) = owner else {
        return;
    };
    for (name, value) in owner.entries() {
        if let Some(value) = header_value(value) {
            headers.insert(name, value);
        }
    }
}

/// `aic` followed by letters and digits, the TypeScript route's `PATH` regex (`aic[A-Za-z0-9]+`).
pub fn is_conversation_id(id: &str) -> bool {
    id.strip_prefix("aic").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// `new URL(origin).host`, or `None` where the browser's parser throws.
///
/// `host` keeps an explicit non-default port and lower-cases the name; the scheme's default port is
/// dropped, as `URL.host` does (`https://app.example:443` is `app.example`).
fn host_of(origin: &str) -> Option<String> {
    let origin = origin.trim();
    let (scheme, rest) = origin.split_once("://")?;
    if scheme.is_empty() {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    // `user:password@host` is legal in a URL; the host is the part after the last `@`.
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => Some(":80"),
        "https" | "wss" => Some(":443"),
        _ => None,
    };
    let host = match default_port {
        Some(port) if authority.ends_with(port) => &authority[..authority.len() - port.len()],
        _ => authority,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// A header value the Durable Object will keep: no control characters, at most 200 bytes (its
/// `header()` filter), never empty.
fn header_value(value: &str) -> Option<HeaderValue> {
    let mut cleaned = String::new();
    for character in value.chars().filter(|character| !character.is_control()) {
        if cleaned.len() + character.len_utf8() > 200 {
            break;
        }
        cleaned.push(character);
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    HeaderValue::from_bytes(trimmed.as_bytes()).ok()
}

/// The request's host: the URI's authority (host **and** port, like `new URL(req.url).host`) when
/// the runtime kept one, else the `Host` header (Workers requests are origin-form).
#[cfg(target_arch = "wasm32")]
fn request_host(req: &worker::HttpRequest) -> String {
    req.uri()
        .authority()
        .map(|authority| authority.as_str().to_owned())
        .or_else(|| header_str(req.headers(), "host").map(str::to_owned))
        .unwrap_or_default()
        .to_ascii_lowercase()
}

#[cfg(target_arch = "wasm32")]
fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// `FULLREVENUE_ASSISTANT_FAKE=1`: the local demo path ([`Verdict::Local`]).
#[cfg(target_arch = "wasm32")]
fn fake(env: &worker::Env) -> bool {
    env.var("FULLREVENUE_ASSISTANT_FAKE")
        .ok()
        .map(|value| value.to_string())
        .is_some_and(|value| value.trim() == "1")
}

/// The deployment's enterprise extension, read from the Worker's vars once per isolate (Cloud
/// always has one: `EeConfig::from_env` returns the plan mode). The route only needs its deny.
#[cfg(target_arch = "wasm32")]
fn enterprise_for(env: &worker::Env, state: &fr_api::AppState) -> Option<fr_api::EeConfig> {
    use std::cell::OnceCell;
    thread_local! {
        static ENTERPRISE: OnceCell<Option<fr_api::EeConfig>> = const { OnceCell::new() };
    }
    ENTERPRISE.with(|cell| {
        cell.get_or_init(|| {
            fr_api::EeConfig::from_env(
                &|name| env.var(name).ok().map(|value| value.to_string()),
                state.edition(),
                worker::Date::now().as_millis() as i64,
            )
        })
        .clone()
    })
}

/// Authenticate the request against the database and decide. Only the Workers adapter can call this
/// (the native tests exercise [`decide`] directly).
///
/// The Durable Object is never reached on a denial; the error paths log the cause and answer the
/// generic 500, so a database outage does not become a 404 that hides a real problem.
#[cfg(target_arch = "wasm32")]
pub async fn authorize(
    env: &worker::Env,
    state: &fr_api::AppState,
    conversation_id: &str,
    req: &worker::HttpRequest,
) -> Verdict {
    if fake(env) {
        return Verdict::Local;
    }
    let host = request_host(req);
    let facts = RequestFacts {
        host: &host,
        origin: header_str(req.headers(), "origin"),
        sec_fetch_site: header_str(req.headers(), "sec-fetch-site"),
    };
    if !is_conversation_id(conversation_id) {
        return Verdict::Deny(Denial::not_found());
    }
    let Some(session_id) = fr_api::assistant::session_cookie(req.headers()) else {
        return decide(&facts, None, None, None);
    };
    let Some(database_url) = state.database_url() else {
        worker::console_error!("assistant route: no database; the D1 binding `DB` is missing");
        return Verdict::Deny(Denial::internal());
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            worker::console_error!("assistant route: cannot reach the database: {error}");
            return Verdict::Deny(Denial::internal());
        }
    };
    let now = state.now();
    let session = match fr_db::ee::session_user(&client, &session_id, now).await {
        Ok(session) => session,
        Err(error) => {
            worker::console_error!("assistant route: session lookup failed: {error}");
            return Verdict::Deny(Denial::internal());
        }
    };
    let Some(session) = session else {
        return decide(&facts, None, None, None);
    };
    let caller = SessionUser {
        user_id: session.id.clone(),
    };
    let conversation = match fr_db::assistant::conversation_access(
        &client,
        conversation_id,
        &caller.user_id,
    )
    .await
    {
        Ok(conversation) => conversation,
        Err(error) => {
            worker::console_error!("assistant route: conversation lookup failed: {error}");
            return Verdict::Deny(Denial::internal());
        }
    };
    let extension = match &conversation {
        None => None,
        Some(row) => match enterprise_for(env, state) {
            None => None,
            Some(ee) => match fr_api::assistant::project_access_denial(
                &client,
                &ee,
                &caller.user_id,
                &session.email,
                &session_id,
                &row.project_id,
            )
            .await
            {
                Ok(denial) => {
                    denial.map(|denial| Denial::from_extension(denial.status, denial.message))
                }
                Err(error) => {
                    worker::console_error!("assistant route: project access failed: {error}");
                    return Verdict::Deny(Denial::internal());
                }
            },
        },
    };
    decide(&facts, Some(&caller), conversation.as_ref(), extension)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_db::assistant::ConversationAccessRow;

    fn session(user_id: &str) -> SessionUser {
        SessionUser {
            user_id: user_id.to_owned(),
        }
    }

    fn conversation(user_id: &str) -> ConversationAccessRow {
        ConversationAccessRow {
            conversation_id: "aicConversation1".to_owned(),
            user_id: user_id.to_owned(),
            project_id: "prj_1".to_owned(),
            project_name: "My app".to_owned(),
            ai_access: "read_write".to_owned(),
            role: "admin".to_owned(),
            user_name: Some("Ada Lovelace".to_owned()),
            user_email: "ada@example.com".to_owned(),
        }
    }

    fn facts(host: &'static str) -> RequestFacts<'static> {
        RequestFacts {
            host,
            origin: None,
            sec_fetch_site: None,
        }
    }

    fn deny(verdict: Verdict) -> Denial {
        match verdict {
            Verdict::Deny(denial) => denial,
            other => panic!("expected a denial, got {other:?}"),
        }
    }

    fn assert_denied(verdict: Verdict, status: StatusCode, kind: &str, message: &str) {
        let denial = deny(verdict);
        assert_eq!(denial.status, status);
        assert_eq!(denial.kind, kind);
        assert_eq!(denial.message, message);
    }

    #[test]
    fn a_same_host_origin_passes_and_anything_else_is_not_found() {
        let caller = session("usr_1");
        let row = conversation("usr_1");
        for origin in [
            "https://app.example",
            "https://app.example/",
            "https://app.example:443",
            "http://app.example",
            "https://user:secret@app.example",
        ] {
            let verdict = decide(
                &RequestFacts {
                    host: "app.example",
                    origin: Some(origin),
                    sec_fetch_site: None,
                },
                Some(&caller),
                Some(&row),
                None,
            );
            assert!(matches!(verdict, Verdict::Allow(_)), "{origin}");
        }
        for origin in [
            "https://evil.example",
            "https://api.app.example",
            "https://app.example.evil.example",
            "null",
            "",
            "not a url",
            "https://",
            "//app.example",
        ] {
            let verdict = decide(
                &RequestFacts {
                    host: "app.example",
                    origin: Some(origin),
                    sec_fetch_site: None,
                },
                Some(&caller),
                Some(&row),
                None,
            );
            assert_denied(
                verdict,
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Not found.",
            );
        }
    }

    #[test]
    fn the_origin_is_only_checked_when_the_browser_sent_one() {
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&conversation("usr_1")),
            None,
        );
        assert!(matches!(verdict, Verdict::Allow(_)));
    }

    #[test]
    fn a_non_default_port_must_match() {
        let mut base = facts("app.example:8799");
        base.origin = Some("https://app.example:8799");
        assert!(matches!(
            decide(
                &base,
                Some(&session("usr_1")),
                Some(&conversation("usr_1")),
                None
            ),
            Verdict::Allow(_)
        ));
        base.origin = Some("https://app.example");
        assert_eq!(
            deny(decide(
                &base,
                Some(&session("usr_1")),
                Some(&conversation("usr_1")),
                None
            ))
            .status,
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn cross_site_and_same_site_are_not_found_but_same_origin_none_and_absent_pass() {
        let caller = session("usr_1");
        let row = conversation("usr_1");
        for site in ["cross-site", "same-site"] {
            let verdict = decide(
                &RequestFacts {
                    host: "app.example",
                    origin: None,
                    sec_fetch_site: Some(site),
                },
                Some(&caller),
                Some(&row),
                None,
            );
            assert_denied(
                verdict,
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Not found.",
            );
        }
        for site in [None, Some("same-origin"), Some("none")] {
            let verdict = decide(
                &RequestFacts {
                    host: "app.example",
                    origin: None,
                    sec_fetch_site: site,
                },
                Some(&caller),
                Some(&row),
                None,
            );
            assert!(matches!(verdict, Verdict::Allow(_)), "{site:?}");
        }
    }

    #[test]
    fn without_a_session_the_route_asks_the_person_to_sign_in() {
        let verdict = decide(&facts("app.example"), None, None, None);
        assert_denied(
            verdict,
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Sign in to use FullRevenue AI.",
        );
    }

    #[test]
    fn a_missing_conversation_is_not_found() {
        let verdict = decide(&facts("app.example"), Some(&session("usr_1")), None, None);
        assert_denied(
            verdict,
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Conversation not found.",
        );
    }

    #[test]
    fn another_persons_conversation_is_a_404_and_never_a_403() {
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_intruder")),
            Some(&conversation("usr_owner")),
            None,
        );
        assert_denied(
            verdict,
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Conversation not found.",
        );
    }

    #[test]
    fn the_enterprise_deny_is_returned_with_the_typescript_body() {
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&conversation("usr_1")),
            Some(Denial::from_extension(
                StatusCode::FORBIDDEN,
                "This project's organization requires single sign-on. Sign out, then sign in with SSO."
                    .to_owned(),
            )),
        );
        let denial = deny(verdict);
        assert_eq!(denial.status, StatusCode::FORBIDDEN);
        // The TypeScript's `json(status, message)` types everything but 401 as resource_missing.
        assert_eq!(denial.kind, "resource_missing");
        assert_eq!(
            denial.body(),
            json!({
                "object": "error",
                "type": "resource_missing",
                "message": "This project's organization requires single sign-on. Sign out, then sign in with SSO.",
            })
        );
        let not_found = deny(decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&conversation("usr_1")),
            Some(Denial::from_extension(
                StatusCode::NOT_FOUND,
                "Project not found.".to_owned(),
            )),
        ));
        assert_eq!(not_found.status, StatusCode::NOT_FOUND);
        assert_eq!(not_found.message, "Project not found.");
    }

    #[test]
    fn an_allowed_request_carries_the_database_owner() {
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&conversation("usr_1")),
            None,
        );
        let Verdict::Allow(owner) = verdict else {
            panic!("expected an allow, got {verdict:?}");
        };
        assert_eq!(owner.user_id, "usr_1");
        assert_eq!(owner.project_id, "prj_1");
        assert_eq!(owner.role, "admin");
        assert_eq!(owner.access, "read_write");
        assert_eq!(owner.user_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(owner.user_email, "ada@example.com");
        assert_eq!(owner.project_name, "My app");
    }

    #[test]
    fn client_owner_headers_are_removed_and_replaced_from_the_database() {
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&conversation("usr_1")),
            None,
        );
        let Verdict::Allow(owner) = verdict else {
            panic!("expected an allow");
        };
        let mut headers = HeaderMap::new();
        headers.insert(USER_HEADER, "usr_attacker".parse().unwrap());
        headers.insert(PROJECT_HEADER, "prj_attacker".parse().unwrap());
        headers.insert(ROLE_HEADER, "admin".parse().unwrap());
        headers.insert(ACCESS_HEADER, "read_write".parse().unwrap());
        headers.insert("x-fullrevenue-ai-unknown", "1".parse().unwrap());
        headers.insert("cookie", "fr_session=sess_1".parse().unwrap());
        headers.insert("upgrade", "websocket".parse().unwrap());
        apply_owner_headers(&mut headers, Some(&owner));

        assert_eq!(headers[USER_HEADER], "usr_1");
        assert_eq!(headers[PROJECT_HEADER], "prj_1");
        assert_eq!(headers[ROLE_HEADER], "admin");
        assert_eq!(headers[ACCESS_HEADER], "read_write");
        assert_eq!(headers[USER_EMAIL_HEADER], "ada@example.com");
        assert_eq!(headers[PROJECT_NAME_HEADER], "My app");
        assert_eq!(headers[USER_NAME_HEADER], "Ada Lovelace");
        assert!(
            !headers.contains_key("x-fullrevenue-ai-unknown"),
            "an unknown owner header must not reach the object"
        );
        // Nothing else is touched: the cookie, the upgrade and the content type still arrive.
        assert_eq!(headers["cookie"], "fr_session=sess_1");
        assert_eq!(headers["upgrade"], "websocket");
    }

    #[test]
    fn the_local_fake_path_forwards_with_no_owner_headers_at_all() {
        let mut headers = HeaderMap::new();
        headers.insert(USER_HEADER, "usr_attacker".parse().unwrap());
        headers.insert(PROJECT_HEADER, "prj_attacker".parse().unwrap());
        headers.insert(ROLE_HEADER, "admin".parse().unwrap());
        headers.insert("cookie", "fr_session=sess_1".parse().unwrap());
        apply_owner_headers(&mut headers, None);
        assert!(
            headers
                .keys()
                .all(|name| !name.as_str().starts_with(OWNER_PREFIX)),
            "{headers:?}"
        );
        assert_eq!(headers["cookie"], "fr_session=sess_1");
    }

    #[test]
    fn header_values_are_filtered_like_the_durable_objects_own_filter() {
        assert_eq!(
            header_value("  ada@example.com  ").unwrap(),
            "ada@example.com"
        );
        assert_eq!(header_value("a\nb").unwrap(), "ab");
        assert_eq!(header_value("a\0b").unwrap(), "ab");
        assert_eq!(header_value("   "), None);
        assert_eq!(header_value(""), None);
        let long = "x".repeat(300);
        let capped = header_value(&long).unwrap();
        assert_eq!(capped.as_bytes().len(), 200);
        // A non-ASCII name still fits in an obs-text header value.
        assert!(header_value("José").is_some());
        // A multi-byte character is never cut in half (200 bytes is the object's limit).
        let accented = "é".repeat(150);
        assert!(header_value(&accented).unwrap().as_bytes().len() <= 200);
    }

    #[test]
    fn a_missing_optional_user_name_is_simply_omitted() {
        let mut row = conversation("usr_1");
        row.user_name = None;
        let verdict = decide(
            &facts("app.example"),
            Some(&session("usr_1")),
            Some(&row),
            None,
        );
        let Verdict::Allow(owner) = verdict else {
            panic!("expected an allow");
        };
        let mut headers = HeaderMap::new();
        apply_owner_headers(&mut headers, Some(&owner));
        assert!(!headers.contains_key(USER_NAME_HEADER));
        assert_eq!(headers[USER_EMAIL_HEADER], "ada@example.com");
    }

    #[test]
    fn conversation_ids_are_aic_followed_by_letters_and_digits() {
        assert!(is_conversation_id("aicabc123"));
        assert!(is_conversation_id("aicA"));
        assert!(is_conversation_id("aic0123456789ABCDEF"));
        assert!(!is_conversation_id("aic"));
        assert!(!is_conversation_id("aic-conversation"));
        assert!(!is_conversation_id("aic_conversation"));
        assert!(!is_conversation_id("demo"));
        assert!(!is_conversation_id(""));
        assert!(!is_conversation_id("AICabc"));
    }

    #[test]
    fn the_unauthorized_body_names_the_authentication_error() {
        assert_eq!(
            Denial::sign_in().body(),
            json!({
                "object": "error",
                "type": "authentication_error",
                "message": "Sign in to use FullRevenue AI.",
            })
        );
        assert_eq!(
            Denial::not_found().body(),
            json!({
                "object": "error",
                "type": "resource_missing",
                "message": "Not found.",
            })
        );
        assert_eq!(Denial::internal().status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(Denial::internal().kind, "server_error");
    }
}
