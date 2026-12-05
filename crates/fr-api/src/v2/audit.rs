//! The project audit log's writer (`routes/v2/audit.ts` `auditMiddleware`): every successful write
//! on `/v2/projects/{id}/…` becomes one `audit_logs` row, named by [`parse_write`]'s path-to-action
//! map. Reads and request bodies (which can carry secrets) are never recorded. The list route is
//! `crate::settings::audit_list`.
//!
//! The layer runs after the handler, like the Hono middleware: it records nothing for a status of
//! 300 or more, and an audit failure never fails the write it describes. A creation without an id
//! in its path is named by the answer's `id` (or `code`), else the project.
//!
//! The actor (`auditActor`) is read from the request the handler already authorized: the
//! assistant on a user's behalf when the in-process assistant marked the request with
//! [`AssistantActor`], a secret key (`api_key`, or `oauth_client` for a key named `OAuth: …`), or
//! the session's user.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, header};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Map, Value, json};

use crate::AppState;

/// A project write the in-process assistant makes for a user after they approved it in the chat
/// (`ASSISTANT_CTX` in the TypeScript): set as a request extension, read by the audit layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssistantActor {
    pub user_id: String,
    pub email: Option<String>,
    pub conversation_id: String,
}

/// What a write is recorded as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedWrite {
    pub action_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
}

/// `SINGULAR`: a collection's target type.
fn singular(collection: &str) -> String {
    let known = match collection {
        "apps" => "app",
        "products" => "product",
        "entitlements" => "entitlement",
        "offerings" => "offering",
        "packages" => "package",
        "customers" => "customer",
        "subscriptions" => "subscription",
        "purchases" => "purchase",
        "webhooks" => "webhook_integration",
        "api_keys" => "api_key",
        "virtual_currencies" => "virtual_currency",
        "invites" => "invite",
        "collaborators" => "collaborator",
        "paywalls" => "paywall",
        "audiences" => "audience",
        "discounts" => "discount",
        "experiments" => "experiment",
        "customer_center_config" => "customer_center",
        "test_purchases" => "test_purchase",
        "partners" => "integration",
        "exports" => "data_export",
        "refund_control" => "refund_control",
        "retention_offers" => "retention_offer",
        "support_tickets" => "support_ticket",
        "winback_campaigns" => "winback_campaign",
        "blocked_customers" => "blocked_customer",
        "verified_metrics" => "verified_metrics",
        "brand" => "brand",
        "fonts" => "font",
        "providers" => "auth_provider",
        "identities" => "auth_identity",
        "settings" => "auth_settings",
        _ => return strip_s(collection).to_owned(),
    };
    known.to_owned()
}

/// `.replace(/s$/, "")`.
fn strip_s(value: &str) -> &str {
    value.strip_suffix('s').unwrap_or(value)
}

/// `SINGLETONS`: one object per project, a POST without an id updates it.
const SINGLETONS: &[&str] = &["brand", "verified_metrics", "auth_settings"];
/// `QUIET`: actions that change nothing worth auditing.
const QUIET: &[&str] = &[
    "verify_credentials",
    "verify_app_store_connect_key",
    "preview",
    "test",
    "check",
    "advance",
    "refresh",
    "estimate",
];

/// `decodeURIComponent`, keeping the raw segment when it does not decode.
fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = segment
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            let Some(byte) = hex else {
                return segment.to_owned();
            };
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

fn parsed(action_type: String, target_type: &str, target_id: Option<&str>) -> Option<ParsedWrite> {
    Some(ParsedWrite {
        action_type,
        target_type: target_type.to_owned(),
        target_id: target_id.map(str::to_owned),
    })
}

/// `parseWrite`: `POST /v2/projects/p/products/x/actions/archive` is `product_archive` on `x`;
/// `None` for paths that are not audited.
pub(crate) fn parse_write(method: &Method, path: &str) -> Option<ParsedWrite> {
    let seg: Vec<String> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(decode)
        .collect();
    if seg.first().map(String::as_str) != Some("v2")
        || seg.get(1).map(String::as_str) != Some("projects")
    {
        return None;
    }
    let project = seg.get(2)?.as_str();
    let rest = &seg[3..];
    let post = method == Method::POST;
    let Some(first) = rest.first() else {
        // Deleting the project deletes its log too.
        return post.then(|| ParsedWrite {
            action_type: "project_updated".into(),
            target_type: "project".into(),
            target_id: Some(project.to_owned()),
        });
    };
    if first == "actions"
        && let Some(action) = rest.get(1)
    {
        return if post {
            parsed(format!("project_{action}"), "project", Some(project))
        } else {
            None
        };
    }
    if first == "ai" {
        return (rest.get(1).map(String::as_str) == Some("settings") && post)
            .then(|| parsed("ai_settings_updated".into(), "project", Some(project)))
            .flatten();
    }
    if first == "benchmarks" {
        return (rest.get(1).map(String::as_str) == Some("settings") && post)
            .then(|| {
                parsed(
                    "benchmarks_settings_updated".into(),
                    "project",
                    Some(project),
                )
            })
            .flatten();
    }
    let i = usize::from(matches!(first.as_str(), "integrations" | "ads" | "auth"));
    let collection = rest.get(i).map(String::as_str)?;
    let mut id: Option<String> = rest.get(i + 1).cloned();
    let target = singular(collection);
    let mut tail: Vec<String> = rest.iter().skip(i + 2).cloned().collect();
    if collection == "identities" && tail.len() == 1 {
        id = Some(format!("{}/{}", id.unwrap_or_default(), tail[0]));
        tail.clear();
    }
    let quiet = |action: &str| QUIET.contains(&action);
    if id.as_deref() == Some("actions") && tail.len() == 1 {
        return (post && !quiet(&tail[0]))
            .then(|| parsed(format!("{target}_{}", tail[0]), &target, Some(project)))
            .flatten();
    }
    if tail.first().map(String::as_str) == Some("actions")
        && let Some(action) = tail.get(1)
    {
        return if quiet(action) {
            None
        } else {
            parsed(format!("{target}_{action}"), &target, id.as_deref())
        };
    }
    if tail.len() == 3 && tail[1] == "actions" {
        return (post && !quiet(&tail[2]))
            .then(|| {
                parsed(
                    format!("{target}_{}_{}", tail[0], tail[2]),
                    &target,
                    id.as_deref(),
                )
            })
            .flatten();
    }
    if collection == "products" && tail.len() == 2 && tail[0] == "prices" {
        return match *method {
            Method::PATCH => parsed("product_price_updated".into(), &target, id.as_deref()),
            Method::DELETE => parsed("product_price_deleted".into(), &target, id.as_deref()),
            _ => None,
        };
    }
    if !tail.is_empty() {
        return post
            .then(|| {
                parsed(
                    format!("{target}_{}_created", strip_s(&tail.join("_"))),
                    &target,
                    id.as_deref(),
                )
            })
            .flatten();
    }
    if post && SINGLETONS.contains(&target.as_str()) {
        return parsed(format!("{target}_updated"), &target, Some(project));
    }
    match *method {
        Method::POST => match id.as_deref() {
            Some(id) => parsed(format!("{target}_updated"), &target, Some(id)),
            None => parsed(format!("{target}_created"), &target, None),
        },
        Method::PATCH => id
            .as_deref()
            .and_then(|id| parsed(format!("{target}_updated"), &target, Some(id))),
        Method::DELETE => parsed(format!("{target}_deleted"), &target, id.as_deref()),
        _ => None,
    }
}

/// `auditActor`: `(actor_type, actor_identifier, extra data)`, or `None` when the request carries
/// no caller this server knows (the handler then answered 401, so nothing is recorded anyway).
async fn audit_actor(
    client: &fr_db::Client,
    headers: &axum::http::HeaderMap,
    assistant: Option<&AssistantActor>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Option<(String, String, Map<String, Value>)>, fr_db::models::QueryError> {
    if let Some(assistant) = assistant {
        let mut data = Map::new();
        data.insert(
            "actor_display".into(),
            json!(format!(
                "assistant on behalf of {}",
                assistant.email.as_deref().unwrap_or(&assistant.user_id)
            )),
        );
        data.insert("on_behalf_of".into(), json!(assistant.user_id));
        data.insert("conversation_id".into(), json!(assistant.conversation_id));
        return Ok(Some(("assistant".into(), assistant.user_id.clone(), data)));
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(super::bearer_value)
        .filter(|value| value.starts_with("sk_"));
    if let Some(key) = bearer {
        let hash = fr_db::models::sha256_hex(key);
        let Some(row) = fr_db::models::api_key_by_hash(client, &hash).await? else {
            return Ok(None);
        };
        let name = fr_db::product_edits::api_key_name(client, &row.id).await?;
        let oauth = name.is_some_and(|name| name.starts_with("OAuth: "));
        let mut data = Map::new();
        if oauth {
            data.insert("key_id".into(), json!(row.id));
        }
        let kind = if oauth { "oauth_client" } else { "api_key" };
        return Ok(Some((kind.into(), row.id, data)));
    }
    let Some(session_id) = super::session_cookie(headers) else {
        return Ok(None);
    };
    Ok(
        fr_db::product_edits::session_user_id(client, &session_id, now)
            .await?
            .map(|user_id| ("user".to_owned(), user_id, Map::new())),
    )
}

/// The largest answer read back for its `id` (creations answer one object).
const ANSWER_LIMIT: usize = 4 * 1024 * 1024;

/// `auditMiddleware`, mounted on the whole router by `crate::router_with_state`; it only acts on
/// writes under `/v2/projects/{id}/`.
pub(crate) async fn audit_writes(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }
    let path = request.uri().path().to_owned();
    let Some(parsed) = parse_write(&method, &path) else {
        return next.run(request).await;
    };
    let headers = request.headers().clone();
    let assistant = request.extensions().get::<AssistantActor>().cloned();
    let response = next.run(request).await;
    let status = response.status();
    if status.as_u16() >= 300 {
        return response;
    }
    let project_id = decode(path.split('/').nth(3).unwrap_or_default());
    let (response, answer_id) = if parsed.target_id.is_some() {
        (response, None)
    } else {
        let (parts, body) = response.into_parts();
        match axum::body::to_bytes(body, ANSWER_LIMIT).await {
            Ok(bytes) => {
                let answer: Option<Value> = serde_json::from_slice(&bytes).ok();
                let id = answer.as_ref().and_then(|answer| {
                    ["id", "code"]
                        .iter()
                        .find_map(|key| answer.get(*key).and_then(Value::as_str))
                        .map(str::to_owned)
                });
                (Response::from_parts(parts, Body::from(bytes)), id)
            }
            // The answer could not be read back; it is gone, so say so rather than lose the write.
            Err(error) => {
                eprintln!("audit log failed: {error}");
                return Response::from_parts(parts, Body::empty());
            }
        }
    };
    let target = parsed
        .target_id
        .clone()
        .or(answer_id)
        .unwrap_or_else(|| project_id.clone());
    if let Err(error) = record(
        &state,
        &headers,
        assistant.as_ref(),
        &project_id,
        &parsed,
        &target,
        &method,
        status.as_u16(),
    )
    .await
    {
        // An audit failure must never fail the write it describes.
        eprintln!("audit log failed: {error}");
    }
    response
}

#[allow(clippy::too_many_arguments)]
async fn record(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    assistant: Option<&AssistantActor>,
    project_id: &str,
    parsed: &ParsedWrite,
    target: &str,
    method: &Method,
    status: u16,
) -> Result<(), String> {
    let client = super::database(state)
        .await
        .map_err(|error| format!("{error:?}"))?;
    let now = super::request_now(state);
    let Some((actor_type, actor_id, extra)) = audit_actor(&client, headers, assistant, now)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(());
    };
    let mut data = Map::new();
    data.insert("method".into(), json!(method.as_str()));
    data.insert("status".into(), json!(status));
    data.extend(extra);
    let id = fr_core::ids::new_id(
        "log",
        12,
        &crate::apps::random_bytes().map_err(|error| format!("{error:?}"))?,
    );
    fr_db::product_edits::insert_audit_log(
        &client,
        &fr_db::product_edits::NewAuditLog {
            id: &id,
            project_id,
            action_type: &parsed.action_type,
            target_type: &parsed.target_type,
            target_identifier: target,
            actor_type: &actor_type,
            actor_identifier: &actor_id,
            data: &Value::Object(data),
            occurred_at: now,
        },
    )
    .await
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(method: Method, path: &str) -> Option<(String, String, Option<String>)> {
        parse_write(&method, path).map(|p| (p.action_type, p.target_type, p.target_id))
    }

    fn some(
        action: &str,
        target: &str,
        id: Option<&str>,
    ) -> Option<(String, String, Option<String>)> {
        Some((action.into(), target.into(), id.map(str::to_owned)))
    }

    /// The cases of `test/v2-audit.test.ts` `parseWrite`, plus every branch of the map.
    #[test]
    fn writes_map_to_the_typescript_actions() {
        let p = "/v2/projects/proj_1";
        assert_eq!(
            parse(Method::POST, p),
            some("project_updated", "project", Some("proj_1"))
        );
        assert_eq!(parse(Method::DELETE, p), None);
        assert_eq!(
            parse(Method::POST, &format!("{p}/actions/transfer_ownership")),
            some("project_transfer_ownership", "project", Some("proj_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/products")),
            some("product_created", "product", None)
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/products/prod_1")),
            some("product_updated", "product", Some("prod_1"))
        );
        assert_eq!(
            parse(Method::PATCH, &format!("{p}/products/prod_1")),
            some("product_updated", "product", Some("prod_1"))
        );
        assert_eq!(parse(Method::PATCH, &format!("{p}/products")), None);
        assert_eq!(
            parse(Method::DELETE, &format!("{p}/webhooks/wh_1")),
            some(
                "webhook_integration_deleted",
                "webhook_integration",
                Some("wh_1")
            )
        );
        assert_eq!(
            parse(
                Method::POST,
                &format!("{p}/products/prod_1/actions/archive")
            ),
            some("product_archive", "product", Some("prod_1"))
        );
        assert_eq!(
            parse(
                Method::POST,
                &format!("{p}/apps/app_1/actions/verify_credentials")
            ),
            None
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/experiments/actions/reorder")),
            some("experiment_reorder", "experiment", Some("proj_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/paywalls/actions/preview")),
            None
        );
        assert_eq!(
            parse(
                Method::POST,
                &format!("{p}/apps/app_1/store_products/actions/import")
            ),
            some("app_store_products_import", "app", Some("app_1"))
        );
        assert_eq!(
            parse(Method::PATCH, &format!("{p}/products/prod_1/prices/EUR")),
            some("product_price_updated", "product", Some("prod_1"))
        );
        assert_eq!(
            parse(Method::DELETE, &format!("{p}/products/prod_1/prices/EUR")),
            some("product_price_deleted", "product", Some("prod_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/offerings/ofrng_1/packages")),
            some("offering_package_created", "offering", Some("ofrng_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/brand")),
            some("brand_updated", "brand", Some("proj_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/auth/settings")),
            some("auth_settings_updated", "auth_settings", Some("proj_1"))
        );
        assert_eq!(
            parse(Method::DELETE, &format!("{p}/auth/identities/google/1234")),
            some(
                "auth_identity_deleted",
                "auth_identity",
                Some("google/1234")
            )
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/integrations/partners")),
            some("integration_created", "integration", None)
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/ai/settings")),
            some("ai_settings_updated", "project", Some("proj_1"))
        );
        assert_eq!(parse(Method::POST, &format!("{p}/ai/conversations")), None);
        assert_eq!(
            parse(Method::POST, &format!("{p}/benchmarks/settings")),
            some("benchmarks_settings_updated", "project", Some("proj_1"))
        );
        assert_eq!(
            parse(Method::POST, &format!("{p}/exports")),
            some("data_export_created", "data_export", None)
        );
        // Ids are decoded one segment at a time.
        assert_eq!(
            parse(
                Method::DELETE,
                &format!("{p}/customers/%24RCAnonymousID%3Aabc")
            ),
            some("customer_deleted", "customer", Some("$RCAnonymousID:abc"))
        );
        assert_eq!(
            parse(Method::POST, "/v2/organizations/org_1/sso/connections"),
            None
        );
        assert_eq!(parse(Method::POST, "/v2/projects"), None);
    }
}
