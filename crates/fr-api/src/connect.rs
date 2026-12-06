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
use fr_db::catalog_write::{NewPackage, NewProduct};
use fr_db::deep_links::UpsertLinkDomain;
use fr_db::onboardings::NewOnboarding;
use fr_db::paywalls::{NewPaywall, PaywallWrite};
use fr_links::{validate_apple_team_id, validate_scheme, validate_sha256_fingerprint};
use serde_json::{Map, Value, json};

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
        .route(
            "/v2/connect/projects/{project_id}/auto-paywall",
            post(connect_auto_paywall),
        )
        .route(
            "/v2/connect/projects/{project_id}/auto-onboarding",
            post(connect_auto_onboarding),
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

/// One-click automatic mobile Paywall provisioning for FullApp Studio
/// (`POST /v2/connect/projects/{project_id}/auto-paywall`).
///
/// Idempotently ensures the target entitlement, offering, default packages (`$rc_annual`,
/// `$rc_monthly`) and per-app products exist, builds a ready-to-render paywall from a gallery
/// template, validates & repairs it, attaches it to the offering, and optionally publishes it
/// immediately so mobile SDKs pick it up on the next launch.
async fn connect_auto_paywall(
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
            &["project_configuration:offerings:read_write"],
        )
        .await?;
        let raw: Value = if body.is_empty() {
            json!({})
        } else {
            read_json(&body)?
        };
        let Some(obj) = raw.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let now = request_now(&state);
        let base = base_url_from_request(&state, &headers);

        let template_id = str_opt(obj, "template_id").unwrap_or("trial_timeline");
        let template = fr_paywalls::gallery::template(template_id).ok_or_else(|| {
            let ids = fr_paywalls::gallery::TEMPLATES
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
                .join(", ");
            V2Error::param(
                format!("Unknown template_id '{template_id}'. Available: {ids}."),
                "template_id",
            )
        })?;
        let offering_lookup = str_opt(obj, "offering_lookup_key").unwrap_or("default");
        let offering_display = str_opt(obj, "offering_display_name").unwrap_or("Default Offering");
        let entitlement_lookup = str_opt(obj, "entitlement_lookup_key").unwrap_or("pro");
        let entitlement_display = str_opt(obj, "entitlement_display_name").unwrap_or("Pro");
        let paywall_name = str_opt(obj, "name").unwrap_or(template.name);
        let publish = obj.get("publish").and_then(Value::as_bool).unwrap_or(true);
        let replace_existing = obj
            .get("replace_existing")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        // 1. Ensure entitlement exists.
        let entitlement_id = match fr_db::catalog_write::entitlement_id_for_lookup(
            &client,
            &project_id,
            entitlement_lookup,
        )
        .await?
        {
            Some(id) => id,
            None => {
                let id = random_id("entl", 10);
                fr_db::catalog_write::insert_entitlement(
                    &client,
                    &id,
                    &project_id,
                    entitlement_lookup,
                    entitlement_display,
                    now,
                )
                .await?;
                id
            }
        };

        // 2. Ensure offering exists.
        let offering_id = match fr_db::catalog_write::offering_id_for_lookup(
            &client,
            &project_id,
            offering_lookup,
        )
        .await?
        {
            Some(id) => id,
            None => {
                let id = random_id("ofrng", 10);
                let existing_count =
                    fr_db::catalog_write::offering_count(&client, &project_id).await?;
                let is_current = existing_count == 0 || offering_lookup == "default";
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
                        lookup_key: offering_lookup,
                        display_name: offering_display,
                        is_current,
                        metadata: Some(&empty_meta),
                        created_at: now,
                    },
                )
                .await?;
                id
            }
        };

        // 3. Ensure at least default packages ($rc_annual, $rc_monthly) exist on the offering,
        //    and attach matching store products to every configured app + entitlement.
        let existing_packages = fr_db::paywalls::package_refs(&client, &offering_id).await?;
        let mut packages_created: usize = 0;
        if existing_packages.is_empty() {
            let apps = fr_db::catalog_v2::apps(&client, &project_id).await?;
            let defaults = [
                ("$rc_annual", "Annual", 0_i32, "pro_annual", "P1Y"),
                ("$rc_monthly", "Monthly", 1_i32, "pro_monthly", "P1M"),
            ];
            let mut entitlement_product_ids: Vec<String> = Vec::new();
            for (pkg_key, pkg_label, pos, store_id, duration) in defaults {
                let pkg_id = random_id("pkge", 10);
                fr_db::catalog_write::insert_package(
                    &client,
                    &NewPackage {
                        id: &pkg_id,
                        offering_id: &offering_id,
                        lookup_key: pkg_key,
                        display_name: pkg_label,
                        position: pos,
                        created_at: now,
                    },
                )
                .await?;
                packages_created += 1;

                for app in &apps {
                    let prod_id = match fr_db::catalog_write::product_id_for_store_identifier(
                        &client, &app.id, store_id,
                    )
                    .await?
                    {
                        Some(id) => id,
                        None => {
                            let id = random_id("prod", 10);
                            fr_db::catalog_write::insert_product(
                                &client,
                                &NewProduct {
                                    id: &id,
                                    project_id: &project_id,
                                    app_id: &app.id,
                                    store_identifier: store_id,
                                    product_type: "subscription",
                                    display_name: Some(pkg_label),
                                    duration: Some(duration),
                                    created_at: now,
                                },
                            )
                            .await?;
                            id
                        }
                    };
                    fr_db::catalog_write::upsert_package_product(&client, &pkg_id, &prod_id, "all")
                        .await?;
                    entitlement_product_ids.push(prod_id);
                }
            }
            if !entitlement_product_ids.is_empty() {
                fr_db::catalog_write::attach_entitlement_products(
                    &client,
                    &entitlement_id,
                    &entitlement_product_ids,
                )
                .await?;
            }
        }

        // 4. Build, repair, and validate the paywall document against the offering's packages.
        let pkg_refs = fr_db::paywalls::package_refs(&client, &offering_id).await?;
        let pkg_keys: Vec<String> = pkg_refs.iter().map(|(k, _)| k.clone()).collect();
        let template_pkgs: Vec<fr_paywalls::gallery::TemplatePackage> = pkg_refs
            .into_iter()
            .map(|(id, label)| fr_paywalls::gallery::TemplatePackage {
                id,
                label: Some(label),
            })
            .collect();
        let icon_base = format!("{base}/assets/icons");
        let template_state = obj.get("template_state").cloned();
        let custom_doc_override = if obj.get("components_config").is_some()
            && obj.get("components_localizations").is_some()
        {
            Some(json!({
                "components_config": obj["components_config"].clone(),
                "components_localizations": obj["components_localizations"].clone(),
                "default_locale": str_opt(obj, "locale").unwrap_or("en_US"),
            }))
        } else {
            None
        };
        let built = if let Some(custom) = custom_doc_override {
            custom
        } else {
            fr_paywalls::gallery::build(
                template_id,
                &fr_paywalls::gallery::TemplateInput {
                    app_name: str_opt(obj, "app_name").map(str::to_owned),
                    packages: if template_pkgs.is_empty() {
                        None
                    } else {
                        Some(template_pkgs)
                    },
                    colors: fr_paywalls::gallery::TemplateColors {
                        accent: str_opt(obj, "accent_color").map(str::to_owned),
                        background: str_opt(obj, "background_color").map(str::to_owned),
                        text: str_opt(obj, "text_color").map(str::to_owned),
                    },
                    image_url: str_opt(obj, "image_url").map(str::to_owned),
                    image_width: None,
                    image_height: None,
                    icon_base_url: Some(icon_base.clone()),
                    terms_url: str_opt(obj, "terms_url").map(str::to_owned),
                    privacy_url: str_opt(obj, "privacy_url").map(str::to_owned),
                    locale: str_opt(obj, "locale").map(str::to_owned),
                    now: now.timestamp_millis(),
                },
            )
            .ok_or_else(|| V2Error::internal("gallery template disappeared"))?
        };

        let repaired = fr_paywalls::repair_paywall(
            &built,
            &fr_paywalls::RepairOptions {
                packages: Some(pkg_keys.clone()),
                icon_base_url: icon_base,
                locale: str_opt(obj, "locale").map(str::to_owned),
                colors: fr_paywalls::RepairColors::default(),
                now: now.timestamp_millis(),
            },
        );
        let validation = fr_paywalls::validate_paywall(
            &repaired.doc,
            &fr_paywalls::ValidateOptions {
                packages: Some(pkg_keys),
            },
        );
        if !validation.valid {
            let msg = validation
                .errors
                .first()
                .map(|e| format!("{}: {}", e.path, e.message))
                .unwrap_or_else(|| "Paywall document failed validation.".to_owned());
            return Err(V2Error {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                kind: "unprocessable_entity_error",
                message: msg,
                param: None,
                retryable: false,
            });
        }

        // 5. Upsert and optionally publish the paywall attached to this offering.
        let existing_pw = fr_db::paywalls::paywall_for_offering(&client, &offering_id).await?;
        let row = if let Some(prev_id) = existing_pw {
            if !replace_existing {
                return Err(V2Error {
                    status: StatusCode::CONFLICT,
                    kind: "resource_already_exists",
                    message: "That offering already has a paywall.".to_owned(),
                    param: Some("offering_id".to_owned()),
                    retryable: false,
                });
            }
            let prev = fr_db::paywalls::find(&client, &project_id, &prev_id)
                .await?
                .ok_or_else(|| not_found("Paywall"))?;
            let next_rev = prev.revision + 1;
            let content = wrap_paywall_content(&repaired.doc, next_rev);
            let (draft_ref, pub_ref, pub_at) = if publish {
                (None, Some(&content), Some(now))
            } else {
                (Some(&content), prev.published.as_ref(), prev.published_at)
            };
            let tpl_ref = template_state.as_ref().or(prev.template.as_ref());
            fr_db::paywalls::save(
                &client,
                &prev.id,
                &PaywallWrite {
                    name: Some(paywall_name),
                    offering_id: Some(&offering_id),
                    automatically_scale_font_size: true,
                    revision: next_rev,
                    draft: draft_ref,
                    published: pub_ref,
                    template: tpl_ref,
                    published_at: pub_at,
                },
            )
            .await?
            .ok_or_else(|| V2Error::internal("paywall vanished during auto-paywall save"))?
        } else {
            let pw_id = random_id("pw", 14);
            let content = wrap_paywall_content(&repaired.doc, 1);
            let (draft_ref, pub_ref, pub_at) = if publish {
                (None, Some(&content), Some(now))
            } else {
                (Some(&content), None, None)
            };
            let inserted = fr_db::paywalls::insert(
                &client,
                &NewPaywall {
                    id: &pw_id,
                    project_id: &project_id,
                    name: Some(paywall_name),
                    offering_id: Some(&offering_id),
                    automatically_scale_font_size: true,
                    revision: 1,
                    draft: draft_ref,
                    published: pub_ref,
                    published_at: pub_at,
                    created_at: now,
                },
            )
            .await?;
            if let Some(tpl) = template_state.as_ref() {
                fr_db::paywalls::save(
                    &client,
                    &inserted.id,
                    &PaywallWrite {
                        name: inserted.name.as_deref(),
                        offering_id: inserted.offering_id.as_deref(),
                        automatically_scale_font_size: inserted.automatically_scale_font_size,
                        revision: inserted.revision,
                        draft: inserted.draft.as_ref(),
                        published: inserted.published.as_ref(),
                        template: Some(tpl),
                        published_at: inserted.published_at,
                    },
                )
                .await?
                .unwrap_or(inserted)
            } else {
                inserted
            }
        };

        let manifest = build_manifest(&client, &state, &headers, &project_id).await?;
        Ok::<Value, V2Error>(json!({
            "object": "auto_paywall_result",
            "paywall": {
                "id": row.id,
                "name": row.name,
                "offering_id": row.offering_id,
                "revision": row.revision,
                "status": if row.published.is_some() { "published" } else { "draft" },
                "has_published": row.published.is_some(),
                "published_at": row.published_at.map(|t| t.timestamp_millis()),
                "components": {
                    "published": row.published,
                    "draft": row.draft,
                },
                "template": row.template,
            },
            "template_id": template_id,
            "offering_id": offering_id,
            "entitlement_id": entitlement_id,
            "packages_created": packages_created,
            "published": row.published.is_some(),
            "manifest": manifest,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

/// One-click automatic mobile Onboarding provisioning for FullApp Studio
/// (`POST /v2/connect/projects/{project_id}/auto-onboarding`).
///
/// Builds an Adapty-style onboarding from a built-in template, wires its paywall handoff to the
/// project's target or current offering, validates it, saves it, and optionally publishes it
/// immediately so mobile SDKs fetch it right away.
async fn connect_auto_onboarding(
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
            &["project_configuration:offerings:read_write"],
        )
        .await?;
        let raw: Value = if body.is_empty() {
            json!({})
        } else {
            read_json(&body)?
        };
        let Some(obj) = raw.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let now = request_now(&state);

        let template_id = str_opt(obj, "template_id").unwrap_or("fitness_quiz");
        let meta = fr_onboardings::templates::TEMPLATES
            .iter()
            .find(|t| t.id == template_id)
            .ok_or_else(|| {
                let ids = fr_onboardings::templates::TEMPLATES
                    .iter()
                    .map(|t| t.id)
                    .collect::<Vec<_>>()
                    .join(", ");
                V2Error::param(
                    format!("Unknown template_id '{template_id}'. Available: {ids}."),
                    "template_id",
                )
            })?;
        let name = str_opt(obj, "name").unwrap_or(meta.name);
        let placement = str_opt(obj, "placement").unwrap_or("app_launch");
        let publish = obj.get("publish").and_then(Value::as_bool).unwrap_or(true);
        let replace_existing = obj
            .get("replace_existing")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        // Pick paywall offering id for exit_action handoff.
        let exit_offering =
            match str_opt(obj, "exit_offering_id").or_else(|| str_opt(obj, "offering_id")) {
                Some(o) => Some(o.to_owned()),
                None => fr_db::catalog_v2::offerings(&client, &project_id)
                    .await?
                    .into_iter()
                    .find(|o| o.is_current)
                    .map(|o| o.lookup_key),
            };

        let mut doc =
            fr_onboardings::templates::build_template(template_id, exit_offering.as_deref())
                .ok_or_else(|| V2Error::internal("onboarding template disappeared"))?;

        // Apply optional theme overrides from FullApp Design System.
        if let Some(theme) = doc.get_mut("theme").and_then(Value::as_object_mut) {
            if let Some(primary) =
                str_opt(obj, "primary_color").or_else(|| str_opt(obj, "accent_color"))
            {
                theme.insert("primary".to_owned(), json!(primary));
            }
            if let Some(bg) = str_opt(obj, "background_color") {
                theme.insert("background".to_owned(), json!(bg));
            }
            if let Some(surface) = str_opt(obj, "surface_color") {
                theme.insert("surface".to_owned(), json!(surface));
            }
            if let Some(text) = str_opt(obj, "text_color") {
                theme.insert("text".to_owned(), json!(text));
            }
            if let Some(muted) = str_opt(obj, "muted_text_color") {
                theme.insert("muted_text".to_owned(), json!(muted));
            }
            if let Some(secondary) = str_opt(obj, "secondary_accent") {
                theme.insert("accent".to_owned(), json!(secondary));
            }
            if let Some(radius) = obj.get("corner_radius").and_then(Value::as_i64) {
                theme.insert("corner_radius".to_owned(), json!(radius.clamp(0, 36)));
            }
            if let Some(font) = str_opt(obj, "font_family") {
                theme.insert("font_family".to_owned(), json!(font));
            }
        }
        if let Some(custom_doc) = obj.get("document")
            && custom_doc.is_object()
        {
            doc = custom_doc.clone();
        }

        let validation = fr_onboardings::validate_onboarding(&doc);
        if !validation.valid {
            let msg = validation
                .errors
                .first()
                .map(|e| format!("{}: {}", e.path, e.message))
                .unwrap_or_else(|| "Onboarding document failed validation.".to_owned());
            return Err(V2Error {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                kind: "unprocessable_entity_error",
                message: msg,
                param: None,
                retryable: false,
            });
        }

        let base_identifier = str_opt(obj, "identifier")
            .map(slugify_identifier)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| slugify_identifier(name));
        let existing =
            fr_db::onboardings::find_by_identifier(&client, &project_id, &base_identifier).await?;

        let row = if let Some(mut prev) = existing {
            if replace_existing {
                prev.name = name.to_owned();
                prev.placement = Some(placement.to_owned());
                prev.revision += 1;
                prev.draft = Some(doc.clone());
                if publish {
                    prev.status = "published".to_owned();
                    prev.published = Some(doc.clone());
                    prev.published_at = Some(now);
                }
                prev.updated_at = now;
                let saved = fr_db::onboardings::save(&client, &prev).await?;
                let ver_id = random_id("onbv", 12);
                fr_db::onboardings::insert_version(
                    &client,
                    &ver_id,
                    &saved.id,
                    &project_id,
                    saved.revision,
                    if publish { "published" } else { "draft" },
                    &doc,
                    now,
                )
                .await?;
                saved
            } else {
                let unique_id = format!("{base_identifier}_{}", random_id("", 4));
                create_and_optionally_publish_onboarding(
                    &client,
                    &project_id,
                    &unique_id,
                    name,
                    placement,
                    &doc,
                    publish,
                    now,
                )
                .await?
            }
        } else {
            create_and_optionally_publish_onboarding(
                &client,
                &project_id,
                &base_identifier,
                name,
                placement,
                &doc,
                publish,
                now,
            )
            .await?
        };

        let manifest = build_manifest(&client, &state, &headers, &project_id).await?;
        Ok::<Value, V2Error>(json!({
            "object": "auto_onboarding_result",
            "onboarding": {
                "id": row.id,
                "identifier": row.identifier,
                "name": row.name,
                "placement": row.placement,
                "status": row.status,
                "has_published": row.published.is_some() && row.status == "published",
                "revision": row.revision,
                "published_at": row.published_at.map(|t| t.timestamp_millis()),
                "document": row.published.as_ref().or(row.draft.as_ref()),
            },
            "template_id": template_id,
            "published": row.published.is_some() && row.status == "published",
            "manifest": manifest,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

#[allow(clippy::too_many_arguments)]
async fn create_and_optionally_publish_onboarding(
    client: &fr_db::Client,
    project_id: &str,
    identifier: &str,
    name: &str,
    placement: &str,
    doc: &Value,
    publish: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<fr_db::onboardings::OnboardingRow, V2Error> {
    let id = random_id("onb", 12);
    let mut created = fr_db::onboardings::insert(
        client,
        &NewOnboarding {
            id: &id,
            project_id,
            identifier,
            name,
            placement: Some(placement),
            audience_id: None,
            priority: 100,
            draft: Some(doc),
            now,
        },
    )
    .await?;
    if publish {
        created.status = "published".to_owned();
        created.published = Some(doc.clone());
        created.published_at = Some(now);
        created.revision = 2;
        created.updated_at = now;
        created = fr_db::onboardings::save(client, &created).await?;
    }
    let ver_id = random_id("onbv", 12);
    fr_db::onboardings::insert_version(
        client,
        &ver_id,
        &created.id,
        project_id,
        created.revision,
        if publish { "published" } else { "draft" },
        doc,
        now,
    )
    .await?;
    Ok(created)
}

fn str_opt<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn wrap_paywall_content(doc: &Value, revision: i32) -> Value {
    json!({
        "revision": revision,
        "components_config": doc.get("components_config").cloned().unwrap_or_else(|| json!({})),
        "components_localizations": doc.get("components_localizations").cloned().unwrap_or_else(|| json!({})),
        "default_locale": doc.get("default_locale").cloned().unwrap_or_else(|| json!("en_US")),
        "automatically_scale_font_size": true,
    })
}

fn slugify_identifier(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_underscore = false;
    for ch in input.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        "onboarding".to_owned()
    } else {
        trimmed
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
        "paywalls": paywalls.iter().map(|p| json!({
            "id": p.id,
            "name": p.name,
            "offering_id": p.offering_id,
            "revision": p.revision,
            "status": if p.published.is_some() { "published" } else { "draft" },
            "has_published": p.published.is_some(),
            "published_at": p.published_at.map(|t| t.timestamp_millis()),
            "created_at": p.created_at.timestamp_millis(),
        })).collect::<Vec<_>>(),
        "paywall_templates": fr_paywalls::gallery::TEMPLATES.iter().map(|t| json!({
            "id": t.id,
            "name": t.name,
            "description": t.description,
            "screens": t.screens,
            "packages": t.packages,
            "tags": t.tags,
            "evidence": t.evidence,
        })).collect::<Vec<_>>(),
        "onboarding_templates": fr_onboardings::templates::TEMPLATES.iter().map(|t| json!({
            "id": t.id,
            "name": t.name,
            "category": t.category,
            "description": t.description,
            "screen_count": t.screen_count,
        })).collect::<Vec<_>>(),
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
