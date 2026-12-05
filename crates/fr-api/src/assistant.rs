//! FullRevenue AI conversation access for the Worker's `/agents/assistant/{id}` route.
//!
//! The TypeScript route (`apps/server/src/assistant-agent.worker.ts`, `routeAssistantAgent`) does
//! three database reads before it forwards to the Durable Object: the session, the conversation's
//! owner and membership, and the enterprise extension's `projectAccess`. The first two and the
//! browser rules live in the adapter (`fr-api-worker/src/assistant_auth.rs`); this module is the
//! shared server's part: the enterprise deny, ported from `ee/server/index.ts`'s `projectAccess`:
//!
//! - a person the organization deprovisioned keeps no access, even through a project membership
//!   added later by hand → 404 "Project not found.";
//! - a project in an organization that enforces single sign-on needs a session that began with
//!   that organization's SSO, for members whose email domain the organization verified (owners may
//!   still use a password: break-glass) → 403.
//!
//! The route's other checks (session cookie, conversation ownership, same-origin) are decided by
//! the adapter, which is also where the owner headers are built — never from the browser.

use axum::http::StatusCode;

use fr_db::ee;

use crate::EeConfig;
use crate::v2::must_use_sso;

/// A refusal the route answers verbatim: `{object:"error",type,message}` with this status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDenial {
    pub status: StatusCode,
    pub message: String,
}

/// A failure that is not a decision: the route answers 500 and forwards nothing.
#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error(transparent)]
    Database(#[from] fr_db::models::QueryError),
    /// The enterprise features lookup failed; `V2Error`'s message names the cause.
    #[error("enterprise features: {0}")]
    Enterprise(String),
}

/// `projectAccess`'s deny for one dashboard user, or `None` when the request may continue.
///
/// `ee` is this deployment's loaded extension ([`EeConfig::from_env`] or `AppState::enterprise`);
/// a deployment without one has no deny. `email` is the signed-in user's address (compared against
/// the organization's verified domains) and `session_id` the `fr_session` cookie (checked for a
/// session that began with the organization's single sign-on).
pub async fn project_access_denial(
    client: &fr_db::Client,
    ee: &EeConfig,
    user_id: &str,
    email: &str,
    session_id: &str,
    project_id: &str,
) -> Result<Option<AccessDenial>, AccessError> {
    if !ee.enabled() {
        return Ok(None);
    }
    let Some((org_id, sso_enforced)) = ee::project_organization(client, project_id).await? else {
        // A project outside any organization: built-in roles only, no plan lookup needed.
        return Ok(None);
    };
    let features = crate::ee::org_features(client, ee, &org_id)
        .await
        .map_err(|error| AccessError::Enterprise(error.message))?;
    let member = ee::member_row(client, &org_id, user_id).await?;
    // Deprovisioned people keep no access, even through a membership added later by hand.
    if member.as_ref().is_some_and(|member| !member.active) {
        return Ok(Some(AccessDenial {
            status: StatusCode::NOT_FOUND,
            message: "Project not found.".to_owned(),
        }));
    }
    // Someone who joined an organization project through a project invite becomes an organization
    // member, so the member list, seats and access reviews include them. The insert only lands
    // while the project membership still exists, so a request that raced their removal cannot add
    // them back.
    if member.is_none() {
        ee::insert_member_from_project(client, &org_id, user_id, project_id).await?;
    }
    let owner = member.as_ref().is_some_and(|member| member.role == "owner");
    if sso_enforced
        && features.iter().any(|feature| feature == "sso")
        && !owner
        && must_use_sso(client, &org_id, email)
            .await
            .map_err(|error| AccessError::Enterprise(error.message))?
        && !ee::sso_session_exists(client, session_id, &org_id).await?
    {
        return Ok(Some(AccessDenial {
            status: StatusCode::FORBIDDEN,
            message: "This project's organization requires single sign-on. Sign out, then sign in \
                      with SSO."
                .to_owned(),
        }));
    }
    Ok(None)
}

/// `getCookie(c, "fr_session")`: the first `fr_session` cookie, decoded as the browser sent it
/// (`services/sessions.ts`'s `SESSION_COOKIE`).
///
/// The route only accepts this cookie; the TypeScript does not accept a secret API key here,
/// because a conversation belongs to a person.
pub fn session_cookie(headers: &axum::http::HeaderMap) -> Option<String> {
    crate::v2::session_cookie(headers)
}
