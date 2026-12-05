//! Read-only API v2 paywall routes: the Paywalls page's list, one paywall with its components and
//! offering, and whether "Generate with AI" is available.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/paywalls.ts` (`GET …/paywalls`, `GET …/paywalls/:paywall_id`,
//!   `GET …/paywalls/ai`, `shape`, `versionShape`);
//! - `apps/server/src/routes/v2/shapes.ts` (`offeringShape`, without packages);
//! - `packages/core/src/paywalls/designer/prompt.ts` (`PAYWALL_AI_MAX_PROMPT`).
//!
//! Wire rules kept exactly: the list envelope and in-memory `(created_at, id)` pagination of
//! `paginate`, `limit` clamped to 1..100, `expand=offering` (or `expand=items.offering`) adding the
//! offering without its packages and `paywall_id` set to the paywall, `expand=components` adding
//! `{published, draft}` versions (each `null` when absent, `state_declarations` always present).
//!
//! Scope is RevenueCat's: `project_configuration:offerings:read`.
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - the offering is read through the project's catalog (`offeringShape(o, undefined, p.id)` with one
//!   project-wide read for the list), so a paywall pointing at another project's offering — which the
//!   API cannot produce — would read `null` here where the TypeScript reads it by id;
//! - the AI status is the `paywallModelFromEnv` pick on self-host; see below.
//!
//! The AI status answers the dashboard's `AiStatus`: `available` (a model is configured),
//! `provider`, `model` and `max_prompt_length`. `AppState` reads the same variables as
//! `paywallModelFromEnv` on self-host — `AI_GATEWAY_API_KEY` (Vercel AI Gateway,
//! `openai/gpt-6-luna`), else `OPENAI_API_KEY` (`gpt-6-luna`), else `ANTHROPIC_API_KEY`
//! (`claude-sonnet-4-5`), with `FULLREVENUE_PAYWALL_MODEL`/`FULLREVENUE_AI_MODEL` overriding the
//! model id — so a server with no key answers
//! `{"object":"paywall_ai","available":false,"provider":null,"model":null,"max_prompt_length":2000}`,
//! exactly like the TypeScript. The gaps versus the TypeScript are recorded in the block report:
//! the Workers AI binding (Cloud without either key, provider "Workers AI", model
//! `@cf/moonshotai/kimi-k2.6`) has no Rust binding yet, and the e2e server's fake model reports
//! `provider: "Fake"`.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fr_db::catalog_v2::OfferingCatalogRow;
use fr_db::paywalls::PaywallRow;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::catalog::offering_json;
use crate::v2::{V2Error, authorize, database, expands, not_found, paginate};

/// `PAYWALL_AI_MAX_PROMPT` (`packages/core/src/paywalls/designer/prompt.ts`).
pub(crate) const PAYWALL_AI_MAX_PROMPT: i64 = 2000;

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/paywalls", get(paywalls_list))
        // Static path first: matchit prefers it over `{paywall_id}` whatever the order.
        .route("/v2/projects/{project_id}/paywalls/ai", get(paywall_ai))
        .route(
            "/v2/projects/{project_id}/paywall_templates",
            get(paywall_templates),
        )
        .route(
            "/v2/projects/{project_id}/paywalls/{paywall_id}",
            get(paywall_detail),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn paywalls_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match paywalls_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn paywalls_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let rows = fr_db::paywalls::list(&client, project_id).await?;
    let expanded = expands(query);
    let with_offering = expanded.contains("offering") || expanded.contains("items.offering");
    let with_components = expanded.contains("components");
    // `shape` looks the offering up for every expanded paywall; one project-wide read gives the same
    // rows (offering ids are unique in `offerings`).
    let offerings: HashMap<String, OfferingCatalogRow> = if with_offering {
        fr_db::catalog_v2::offerings(&client, project_id)
            .await?
            .into_iter()
            .map(|offering| (offering.id.clone(), offering))
            .collect()
    } else {
        HashMap::new()
    };
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| paywall_json(row, &offerings, with_offering, with_components),
    )?;
    drop(client);
    Ok(body)
}

async fn paywall_detail(
    State(state): State<AppState>,
    Path((project_id, paywall_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match paywall_detail_answer(&state, &project_id, &paywall_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn paywall_detail_answer(
    state: &AppState,
    project_id: &str,
    paywall_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let paywall = find_paywall_or_404(&client, project_id, paywall_id).await?;
    let expanded = expands(query);
    let with_offering = expanded.contains("offering") || expanded.contains("items.offering");
    let mut offerings = HashMap::new();
    if with_offering
        && let Some(offering_id) = paywall.offering_id.as_deref()
        && let Some(offering) =
            fr_db::catalog_v2::offering(&client, project_id, offering_id).await?
    {
        offerings.insert(offering.id.clone(), offering);
    }
    let body = paywall_json(
        &paywall,
        &offerings,
        with_offering,
        expanded.contains("components"),
    );
    drop(client);
    Ok(body)
}

async fn paywall_templates(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match paywall_templates_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `paywallTemplateList`: the gallery's ten templates without their builders (`gallery.ts`). The
/// metadata lives in [`fr_paywalls::gallery::TEMPLATES`], so the list and the builder never drift.
fn template_list() -> Vec<Value> {
    fr_paywalls::gallery::TEMPLATES
        .iter()
        .map(|template| {
            json!({
                "object": "paywall_template",
                "id": template.id,
                "name": template.name,
                "description": template.description,
                "screens": template.screens,
                "purchase_method": template.purchase_method,
                "packages": template.packages,
                "tiers": template.tiers,
                "tags": template.tags,
                "evidence": template.evidence,
            })
        })
        .collect()
}

async fn paywall_templates_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    drop(client);
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
    let icon_base_url = format!("{}/assets/icons", origin.trim_end_matches('/'));
    Ok(json!({
        "object": "list",
        "items": template_list(),
        "next_page": null,
        "url": uri.path(),
        "icon_base_url": icon_base_url,
    }))
}

async fn paywall_ai(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match paywall_ai_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn paywall_ai_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    drop(client);
    let ai = state.paywall_ai();
    Ok(json!({
        "object": "paywall_ai",
        "available": ai.is_some(),
        "provider": ai.map(|ai| ai.provider),
        "model": ai.map(|ai| ai.model.clone()),
        "max_prompt_length": PAYWALL_AI_MAX_PROMPT,
    }))
}

// ---- Shapes ---------------------------------------------------------------------------------

pub(crate) async fn find_paywall_or_404(
    client: &fr_db::Client,
    project_id: &str,
    paywall_id: &str,
) -> Result<PaywallRow, V2Error> {
    fr_db::paywalls::find(client, project_id, paywall_id)
        .await?
        .ok_or_else(|| not_found("Paywall"))
}

/// `shape(c, p, ex)`: the base object, `offering` when expanded (null without one), `components`
/// when expanded (published and draft versions, each null when absent).
pub(crate) fn paywall_json(
    paywall: &PaywallRow,
    offerings: &HashMap<String, OfferingCatalogRow>,
    with_offering: bool,
    with_components: bool,
) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("paywall"));
    out.insert("id".to_owned(), json!(paywall.id));
    out.insert("name".to_owned(), json!(paywall.name));
    out.insert("offering_id".to_owned(), json!(paywall.offering_id));
    out.insert(
        "created_at".to_owned(),
        json!(paywall.created_at.timestamp_millis()),
    );
    out.insert(
        "published_at".to_owned(),
        match paywall.published_at {
            Some(at) => json!(at.timestamp_millis()),
            None => Value::Null,
        },
    );
    out.insert(
        "automatically_scale_font_size".to_owned(),
        json!(paywall.automatically_scale_font_size),
    );
    out.insert("revision".to_owned(), json!(paywall.revision));
    if with_offering {
        let offering = paywall
            .offering_id
            .as_deref()
            .and_then(|id| offerings.get(id))
            // `offeringShape(o, undefined, p.id)`: the paywall that holds it.
            .map(|offering| offering_json(offering, Some(paywall.id.as_str())));
        out.insert("offering".to_owned(), offering.unwrap_or(Value::Null));
    }
    if with_components {
        out.insert(
            "components".to_owned(),
            json!({
                "published": paywall.published.as_ref().map(version_json).unwrap_or(Value::Null),
                "draft": paywall.draft.as_ref().map(version_json).unwrap_or(Value::Null),
            }),
        );
    }
    Value::Object(out)
}

/// `versionShape(c)`: the SDK-relevant members of a paywall content document.
fn version_json(content: &Value) -> Value {
    let member = |name: &str| content.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "revision": member("revision"),
        "components_config": member("components_config"),
        "default_locale": member("default_locale"),
        "components_localizations": member("components_localizations"),
        "automatically_scale_font_size": member("automatically_scale_font_size"),
        // `c.state_declarations ?? null`
        "state_declarations": content.get("state_declarations").cloned().unwrap_or(Value::Null),
    })
}

/// The request time is only used through `request_now` in the other modules; the AI route answers no
/// time, so a test asserts the constant the page reads.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_shape_keeps_the_sdk_members_and_nulls_state_declarations() {
        let content = json!({
            "revision": 3,
            "components_config": {"stack": {}},
            "components_localizations": {"en_US": {"title": "Go Pro"}},
            "default_locale": "en_US",
            "automatically_scale_font_size": false,
            "exit_offers": {"x": 1},
        });
        assert_eq!(
            version_json(&content),
            json!({
                "revision": 3,
                "components_config": {"stack": {}},
                "default_locale": "en_US",
                "components_localizations": {"en_US": {"title": "Go Pro"}},
                "automatically_scale_font_size": false,
                "state_declarations": null,
            })
        );
        let with_state = json!({
            "revision": 1, "components_config": {}, "components_localizations": {},
            "default_locale": null, "automatically_scale_font_size": true,
            "state_declarations": {"selected": "annual"},
        });
        assert_eq!(
            version_json(&with_state)["state_declarations"],
            json!({"selected": "annual"})
        );
    }

    #[test]
    fn paywall_shape_adds_members_only_when_expanded() {
        let paywall = PaywallRow {
            id: "pw_1".to_owned(),
            project_id: "proj".to_owned(),
            name: None,
            offering_id: None,
            automatically_scale_font_size: true,
            revision: 1,
            draft: Some(json!({
                "revision": 1, "components_config": {"a": 1}, "components_localizations": {},
                "default_locale": "en_US", "automatically_scale_font_size": true,
            })),
            published: None,
            template: None,
            published_at: None,
            created_at: chrono::DateTime::from_timestamp_millis(1_700_000_000_000).unwrap(),
        };
        let base = paywall_json(&paywall, &HashMap::new(), false, false);
        assert!(base.get("offering").is_none());
        assert!(base.get("components").is_none());
        assert_eq!(base["name"], Value::Null);
        assert_eq!(base["published_at"], Value::Null);
        assert_eq!(base["created_at"], json!(1_700_000_000_000_i64));

        let expanded = paywall_json(&paywall, &HashMap::new(), true, true);
        assert_eq!(expanded["offering"], Value::Null);
        assert_eq!(expanded["components"]["published"], Value::Null);
        assert_eq!(expanded["components"]["draft"]["revision"], json!(1));
        assert_eq!(
            expanded["components"]["draft"]["state_declarations"],
            Value::Null
        );
    }

    #[test]
    fn ai_limit_is_the_typescript_constant() {
        assert_eq!(PAYWALL_AI_MAX_PROMPT, 2000);
    }
}
