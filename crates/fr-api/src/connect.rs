//! Dynamic Multi-Instance & Multi-Project Connection API (`prd/dynamic-connect/PRD.md`).
//!
//! Enables external builders such as FullApp Studio (`fullappio/fullapp`) to connect dynamically
//! to ANY FullRevenue installation across ANY Cloudflare account or self-hosted server, discover
//! its capabilities and projects, fetch a complete app-export manifest in one call, and
//! idempotently bootstrap apps/offerings/entitlements.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fr_db::Executor;
use fr_db::apps::NewApp;
use fr_db::deep_links::UpsertLinkDomain;
use fr_links::{validate_apple_team_id, validate_scheme, validate_sha256_fingerprint};
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{
    V2Error, authorize, authorize_scopes, database, not_found, read_json, request_now,
};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/.well-known/fullrevenue.json", get(instance_discovery))
        .route("/v2/connect/projects", get(connect_projects))
        .route(
            "/v2/connect/projects/{project_id}/manifest",
            get(connect_manifest),
        )
        .route(
            "/v2/connect/projects/{project_id}/bootstrap",
            post(connect_bootstrap),
        )
}

fn base_url_from_request(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(u) = state.public_url().or_else(|| state.api_url()) {
        return u.trim_end_matches('/').to_owned();
    }
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("https");
        return format!("{proto}://{}", host.trim());
    }
    "http://localhost:8787".to_owned()
}

fn instance_json(state: &AppState, base: &str) -> Value {
    json!({
        "object": "fullrevenue_instance",
        "name": "FullRevenue",
        "version": "1.0",
        "edition": state.edition().as_str(),
        "api_base_url": base,
        "sdk_proxy_url": base,
        "signing_key_url": format!("{base}/.well-known/fullrevenue-signing-key"),
        "signing_key_public": state.signer().map(|s| s.public_key()),
        "oauth_metadata_url": format!("{base}/.well-known/oauth-authorization-server"),
        "connect_url": format!("{base}/v2/connect/projects"),
        "features": {
            "paywalls": true,
            "onboardings": true,
            "deep_links": true,
            "experiments": true,
            "web_billing": true,
            "oauth": true,
        }
    })
}

/// Public discovery manifest (`GET /.well-known/fullrevenue.json`), CORS `*`.
async fn instance_discovery(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let base = base_url_from_request(&state, &headers);
    let mut res = (StatusCode::OK, Json(instance_json(&state, &base))).into_response();
    res.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    res
}

/// Lists all projects on this instance accessible to the authenticated caller (dashboard session
/// cookie OR project-scoped `sk_...` secret key).
async fn connect_projects(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let answer = async {
        let client = database(&state).await?;
        let now = request_now(&state);
        let base = base_url_from_request(&state, &headers);

        // 1. Bearer secret key (`sk_...`) -> scoped to its single project.
        let project_ids: Vec<(String, String)> = if let Some(auth_hdr) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let token = auth_hdr
                .strip_prefix("Bearer ")
                .or_else(|| auth_hdr.strip_prefix("bearer "))
                .unwrap_or(auth_hdr)
                .trim();
            if !token.starts_with("sk_") {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Missing or invalid secret API key.",
                ));
            }
            let hash = fr_db::models::sha256_hex(token);
            let Some(key_row) = fr_db::models::api_key_by_hash(&client, &hash).await? else {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Invalid API key.",
                ));
            };
            fr_db::api_keys::touch_last_used(&client, &key_row.id, now).await?;
            let proj = client
                .query_opt(
                    "select id, name from projects where id = $1 limit 1",
                    &[&key_row.project_id],
                )
                .await?;
            match proj {
                Some(r) => vec![(r.get("id"), r.get("name"))],
                None => Vec::new(),
            }
        } else if let Some(cookie) = crate::v2::session_cookie(&headers) {
            let Some(user) = fr_db::auth::session_user(&client, &cookie, now).await? else {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Session expired or invalid.",
                ));
            };
            let projects = fr_db::auth::projects_for_user(&client, &user.id).await?;
            projects.into_iter().map(|p| (p.id, p.name)).collect()
        } else {
            return Err(V2Error::new(
                StatusCode::UNAUTHORIZED,
                "authentication_error",
                "Authentication required (session cookie or Bearer sk_ key).",
            ));
        };

        let mut items = Vec::with_capacity(project_ids.len());
        for (pid, pname) in project_ids {
            let apps = fr_db::catalog_v2::apps(&client, &pid).await?;
            let offerings = fr_db::catalog_v2::offerings(&client, &pid).await?;
            let paywalls = fr_db::paywalls::list(&client, &pid).await?;
            let onboardings = fr_db::onboardings::list(&client, &pid).await?;
            let link_domain = fr_db::deep_links::get_domain(&client, &pid).await?;
            items.push(json!({
                "id": pid,
                "name": pname,
                "manifest_url": format!("{base}/v2/connect/projects/{pid}/manifest"),
                "apps": apps.iter().map(|a| json!({
                    "id": a.id,
                    "name": a.name,
                    "type": a.app_type,
                    "bundle_id": a.bundle_id,
                    "public_key": a.public_key,
                })).collect::<Vec<_>>(),
                "counts": {
                    "apps": apps.len(),
                    "offerings": offerings.len(),
                    "paywalls": paywalls.len(),
                    "onboardings": onboardings.len(),
                },
                "deep_link_domain": link_domain.and_then(|d| d.domain),
            }));
        }

        Ok::<Value, V2Error>(json!({
            "object": "connect_projects",
            "instance": instance_json(&state, &base),
            "projects": items,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

/// Full dynamic connection manifest for one project (`GET /v2/connect/projects/{project_id}/manifest`).
async fn connect_manifest(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        build_manifest(&client, &state, &headers, &project_id).await
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

/// Idempotent provisioning for FullApp (`POST /v2/connect/projects/{project_id}/bootstrap`).
async fn connect_bootstrap(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize_scopes(
            &client,
            &state,
            &headers,
            &project_id,
            &[
                "project_configuration:apps:read_write",
                "project_configuration:offerings:read_write",
            ],
        )
        .await?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let now = request_now(&state);

        // 1. Idempotently ensure requested apps exist (matched by type + bundle_id, or type alone for test_store).
        if let Some(apps_in) = obj.get("apps").and_then(Value::as_array) {
            let existing = fr_db::catalog_v2::apps(&client, &project_id).await?;
            for item in apps_in {
                let Some(aobj) = item.as_object() else {
                    continue;
                };
                let app_type = aobj
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if !crate::apps::APP_TYPES.contains(&app_type) {
                    return Err(V2Error::param(
                        format!("Unsupported app type '{app_type}'."),
                        "apps",
                    ));
                }
                let bundle_id = aobj
                    .get("bundle_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let already = existing.iter().any(|e| {
                    e.app_type == app_type
                        && (bundle_id.is_none() || e.bundle_id.as_deref() == bundle_id)
                });
                if already {
                    continue;
                }
                let name = aobj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(app_type);
                let id = random_id("app", 8);
                let public_key = random_sdk_key(app_type);
                let empty_obj = json!({});
                fr_db::apps::insert(
                    &client,
                    &NewApp {
                        id: &id,
                        project_id: &project_id,
                        name,
                        app_type,
                        bundle_id,
                        public_key: &public_key,
                        credentials: &empty_obj,
                        secrets: None,
                        secret_hints: &empty_obj,
                        notification_forward_url: None,
                        created_at: now,
                    },
                )
                .await?;
            }
        }

        // 2. Idempotently ensure default entitlement.
        if let Some(ent) = obj.get("entitlement").and_then(Value::as_object) {
            let lookup_key = ent
                .get("lookup_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("pro");
            let display_name = ent
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Pro");
            if fr_db::catalog_write::entitlement_id_for_lookup(&client, &project_id, lookup_key)
                .await?
                .is_none()
            {
                let id = random_id("entl", 10);
                fr_db::catalog_write::insert_entitlement(
                    &client,
                    &id,
                    &project_id,
                    lookup_key,
                    display_name,
                    now,
                )
                .await?;
            }
        }

        // 3. Idempotently ensure default offering.
        if let Some(off) = obj.get("offering").and_then(Value::as_object) {
            let lookup_key = off
                .get("lookup_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("default");
            let display_name = off
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Default Offering");
            let is_current = off
                .get("is_current")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if fr_db::catalog_write::offering_id_for_lookup(&client, &project_id, lookup_key)
                .await?
                .is_none()
            {
                let id = random_id("ofrng", 10);
                if is_current {
                    fr_db::catalog_write::clear_current_offerings(&client, &project_id, &id)
                        .await?;
                }
                let empty_meta = json!({});
                fr_db::catalog_write::insert_offering(
                    &client,
                    &fr_db::catalog_write::NewOffering {
                        id: &id,
                        project_id: &project_id,
                        lookup_key,
                        display_name,
                        is_current,
                        metadata: Some(&empty_meta),
                        created_at: now,
                    },
                )
                .await?;
            }
        }

        // 4. Optional deep-links domain/scheme bootstrap.
        if let Some(dl) = obj.get("deep_links").and_then(Value::as_object) {
            let existing = fr_db::deep_links::get_domain(&client, &project_id).await?;
            let team_id = match dl.get("apple_team_id").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    validate_apple_team_id(s)
                        .map_err(|e| V2Error::param(e.to_string(), "deep_links.apple_team_id"))?,
                ),
                _ => existing.as_ref().and_then(|e| e.apple_team_id.clone()),
            };
            let scheme = match dl.get("default_scheme").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    validate_scheme(s)
                        .map_err(|e| V2Error::param(e.to_string(), "deep_links.default_scheme"))?,
                ),
                _ => existing.as_ref().and_then(|e| e.default_scheme.clone()),
            };
            let fps = match dl
                .get("android_sha256_fingerprints")
                .and_then(Value::as_array)
            {
                Some(arr) => {
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        let s = item.as_str().ok_or_else(|| {
                            V2Error::param(
                                "Fingerprint must be string.",
                                "deep_links.android_sha256_fingerprints",
                            )
                        })?;
                        out.push(Value::String(validate_sha256_fingerprint(s).map_err(
                            |e| {
                                V2Error::param(
                                    e.to_string(),
                                    "deep_links.android_sha256_fingerprints",
                                )
                            },
                        )?));
                    }
                    Value::Array(out)
                }
                None => existing
                    .as_ref()
                    .map(|e| e.android_sha256_fingerprints.clone())
                    .unwrap_or_else(|| json!([])),
            };
            let id = existing
                .as_ref()
                .map(|e| e.id.clone())
                .unwrap_or_else(|| random_id("ldom", 10));
            fr_db::deep_links::upsert_domain(
                &client,
                &UpsertLinkDomain {
                    id: &id,
                    project_id: &project_id,
                    domain: existing.as_ref().and_then(|e| e.domain.as_deref()),
                    subdomain_slug: existing.as_ref().and_then(|e| e.subdomain_slug.as_deref()),
                    apple_team_id: team_id.as_deref(),
                    android_sha256_fingerprints: &fps,
                    default_scheme: scheme.as_deref(),
                    fallback_url: existing.as_ref().and_then(|e| e.fallback_url.as_deref()),
                    probabilistic_matching: existing
                        .as_ref()
                        .map(|e| e.probabilistic_matching)
                        .unwrap_or(true),
                    attribution_window_minutes: existing
                        .as_ref()
                        .map(|e| e.attribution_window_minutes)
                        .unwrap_or(30),
                    verified: existing.as_ref().map(|e| e.verified).unwrap_or(false),
                    now,
                },
            )
            .await?;
        }

        build_manifest(&client, &state, &headers, &project_id).await
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn build_manifest(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
) -> Result<Value, V2Error> {
    let proj_row = client
        .query_opt(
            "select id, name from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let project_name: String = proj_row.get("name");
    let base = base_url_from_request(state, headers);

    let apps = fr_db::catalog_v2::apps(client, project_id).await?;
    let entitlements = fr_db::catalog_v2::entitlements(client, project_id).await?;
    let offerings = fr_db::catalog_v2::offerings(client, project_id).await?;
    let paywalls = fr_db::paywalls::list(client, project_id).await?;
    let paywall_by_offering: HashMap<String, (String, bool)> = paywalls
        .iter()
        .filter_map(|p| {
            p.offering_id
                .as_ref()
                .map(|oid| (oid.clone(), (p.id.clone(), p.published.is_some())))
        })
        .collect();
    let offering_ids: Vec<String> = offerings.iter().map(|o| o.id.clone()).collect();
    let packages = fr_db::catalog_v2::packages_for(client, &offering_ids).await?;
    let mut packages_by_offering: HashMap<String, Vec<Value>> = HashMap::new();
    for pkg in packages {
        packages_by_offering
            .entry(pkg.offering_id)
            .or_default()
            .push(json!({
                "id": pkg.id,
                "lookup_key": pkg.lookup_key,
                "display_name": pkg.display_name,
                "position": pkg.position,
            }));
    }

    let onboardings = fr_db::onboardings::list(client, project_id).await?;
    let link_cfg = fr_db::deep_links::get_domain(client, project_id).await?;
    let links = fr_db::deep_links::list_links(client, project_id).await?;
    let link_base = match link_cfg.as_ref().and_then(|c| c.domain.as_deref()) {
        Some(d) => format!("https://{d}/l/{project_id}"),
        None => format!("{base}/l/{project_id}"),
    };

    Ok(json!({
        "object": "connect_manifest",
        "instance": instance_json(state, &base),
        "project": {
            "id": project_id,
            "name": project_name,
        },
        "apps": apps.iter().map(|a| json!({
            "id": a.id,
            "name": a.name,
            "type": a.app_type,
            "bundle_id": a.bundle_id,
            "public_key": a.public_key,
        })).collect::<Vec<_>>(),
        "entitlements": entitlements.iter().map(|e| json!({
            "id": e.id,
            "lookup_key": e.lookup_key,
            "display_name": e.display_name,
        })).collect::<Vec<_>>(),
        "offerings": offerings.iter().map(|o| {
            let pw = paywall_by_offering.get(&o.id);
            json!({
                "id": o.id,
                "lookup_key": o.lookup_key,
                "display_name": o.display_name,
                "is_current": o.is_current,
                "has_paywall": pw.is_some_and(|(_, pubd)| *pubd),
                "paywall_id": pw.map(|(id, _)| id.clone()),
                "packages": packages_by_offering.remove(&o.id).unwrap_or_default(),
            })
        }).collect::<Vec<_>>(),
        "onboardings": onboardings.iter().map(|o| json!({
            "id": o.id,
            "identifier": o.identifier,
            "name": o.name,
            "placement": o.placement,
            "status": o.status,
            "has_published": o.published.is_some() && o.status == "published",
            "revision": o.revision,
        })).collect::<Vec<_>>(),
        "deep_links": {
            "domain": link_cfg.as_ref().and_then(|c| c.domain.clone()),
            "base_url": link_base,
            "apple_team_id": link_cfg.as_ref().and_then(|c| c.apple_team_id.clone()),
            "android_sha256_fingerprints": link_cfg.as_ref().map(|c| c.android_sha256_fingerprints.clone()).unwrap_or_else(|| json!([])),
            "default_scheme": link_cfg.as_ref().and_then(|c| c.default_scheme.clone()),
            "fallback_url": link_cfg.as_ref().and_then(|c| c.fallback_url.clone()),
            "probabilistic_matching": link_cfg.as_ref().map(|c| c.probabilistic_matching).unwrap_or(true),
            "attribution_window_minutes": link_cfg.as_ref().map(|c| c.attribution_window_minutes).unwrap_or(30),
            "links_count": links.len(),
        },
    }))
}

fn random_id(prefix: &str, len: usize) -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::getrandom(&mut bytes);
    fr_core::ids::new_id(prefix, len, &bytes)
}

fn random_sdk_key(app_type: &str) -> String {
    let prefix = match app_type {
        "app_store" => "appl_",
        "mac_app_store" => "mac_",
        "play_store" => "goog_",
        "amazon" => "amzn_",
        "stripe" => "strp_",
        "rc_billing" => "rcb_",
        "roku" => "roku_",
        "paddle" => "pdl_",
        "galaxy" => "galx_",
        _ => "test_",
    };
    let mut bytes = [0u8; 16];
    let _ = getrandom::getrandom(&mut bytes);
    let mut out = String::with_capacity(prefix.len() + 32);
    out.push_str(prefix);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
