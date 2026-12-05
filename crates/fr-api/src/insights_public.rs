//! The one-click opt-out in the weekly insights digest (`prd/attribution-benchmarks-insights` §3).
//!
//! Sources, ported literally: `apps/server/src/routes/insights-public.ts`
//! (`GET`/`POST /auth/insights/unsubscribe`) and `apps/server/src/services/insights/digest.ts`
//! (`digestKey`, `verifyDigestToken`).
//!
//! Wire rules kept exactly: no sign-in; a `GET` changes nothing (mail scanners follow links), it
//! shows the button; a `POST` (also RFC 8058 one-click from the List-Unsubscribe header) turns the
//! digest off; a bad or missing token is a 404 page; turning it back on stays in Account settings.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::AppState;
use crate::oauth::page;
use crate::v2::{database, first};
use fr_db::Executor;

type HmacSha256 = Hmac<Sha256>;

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new().route("/auth/insights/unsubscribe", get(show).post(stop))
}

/// `b64url`.
fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `hmac(`fullrevenue-insights-unsubscribe:${key}`, userId)`.
fn signature(key: &str, user_id: &str) -> Option<String> {
    let mut mac =
        HmacSha256::new_from_slice(format!("fullrevenue-insights-unsubscribe:{key}").as_bytes())
            .ok()?;
    mac.update(user_id.as_bytes());
    Some(b64url(&mac.finalize().into_bytes()))
}

/// `digestToken`: the opaque opt-out token an unsubscribe link carries, or `None` without a key
/// (the email then points at the notification settings instead).
pub(crate) fn digest_token(user_id: &str, key: Option<&str>) -> Option<String> {
    let key = key?;
    Some(format!(
        "{}.{}",
        b64url(user_id.as_bytes()),
        signature(key, user_id)?
    ))
}

/// `verifyDigestToken`: the user id the link was signed for, or `None`.
pub(crate) fn verify_digest_token(token: &str, key: Option<&str>) -> Option<String> {
    let key = key?;
    let (id, sig) = token.split_once('.')?;
    let user_id = String::from_utf8(URL_SAFE_NO_PAD.decode(id).ok()?).ok()?;
    let want = signature(key, &user_id)?;
    if want.len() != sig.len() {
        return None;
    }
    let equal: bool = want.as_bytes().ct_eq(sig.as_bytes()).into();
    equal.then_some(user_id)
}

/// The account a token names (`who`), with its digest switch.
async fn who(
    state: &AppState,
    client: &fr_db::Client,
    token: Option<&str>,
) -> Result<Option<(String, String, bool)>, crate::v2::V2Error> {
    let Some(user_id) = token.and_then(|token| verify_digest_token(token, state.digest_key()))
    else {
        return Ok(None);
    };
    let row = client
        .query_opt(
            "select id, email, insights_emails from users where id = $1 limit 1",
            &[&user_id],
        )
        .await
        .map_err(fr_db::models::QueryError::from)?;
    Ok(row.map(|row| {
        (
            row.get::<_, String>("id"),
            row.get::<_, String>("email"),
            row.get::<_, bool>("insights_emails"),
        )
    }))
}

async fn show(
    State(state): State<AppState>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match show_answer(&state, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn show_answer(
    state: &AppState,
    query: &[(String, String)],
) -> Result<Response, crate::v2::V2Error> {
    let client = database(state).await?;
    let Some((_, email, on)) = who(state, &client, first(query, "token")).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Html(page(
                "Link not valid",
                "This link is not valid. Turn the weekly digest off in Account settings instead.",
            )),
        )
            .into_response());
    };
    if !on {
        return Ok(Html(page(
            "The digest is off",
            &format!(
                "{} gets no weekly insights digest. Turn it back on in Account settings.",
                crate::oauth::esc_html(&email)
            ),
        ))
        .into_response());
    }
    Ok(Html(page(
        "Stop the weekly digest?",
        &format!(
            "{} will stop getting the weekly growth insights email for every project.</p>\
             <form method=\"post\"><button type=\"submit\">Stop the digest</button></form>",
            crate::oauth::esc_html(&email)
        ),
    ))
    .into_response())
}

async fn stop(
    State(state): State<AppState>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match stop_answer(&state, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn stop_answer(
    state: &AppState,
    query: &[(String, String)],
) -> Result<Response, crate::v2::V2Error> {
    let client = database(state).await?;
    let Some((user_id, email, _)) = who(state, &client, first(query, "token")).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Html(page(
                "Link not valid",
                "This link is not valid. Turn the weekly digest off in Account settings instead.",
            )),
        )
            .into_response());
    };
    client
        .execute(
            "update users set insights_emails = false where id = $1",
            &[&user_id],
        )
        .await
        .map_err(fr_db::models::QueryError::from)?;
    Ok(Html(page(
        "The digest is off",
        &format!(
            "{} gets no more weekly insights emails. Turn it back on in Account settings.",
            crate::oauth::esc_html(&email)
        ),
    ))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_token_verifies_and_a_swapped_signature_does_not() {
        let key = "secret";
        let user_id = "usr_abc";
        let token = format!(
            "{}.{}",
            b64url(user_id.as_bytes()),
            signature(key, user_id).unwrap()
        );
        assert_eq!(
            verify_digest_token(&token, Some(key)).as_deref(),
            Some(user_id)
        );
        assert!(verify_digest_token(&token, None).is_none());
        assert!(verify_digest_token(&token, Some("other")).is_none());
        assert!(verify_digest_token("bad", Some(key)).is_none());
        assert!(verify_digest_token("bm90IGpzb24=.AAAA", Some(key)).is_none());
    }
}
