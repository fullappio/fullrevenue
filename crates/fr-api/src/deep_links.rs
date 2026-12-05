//! Grovs-style Deep Links & First-Party Attribution API:
//! - OS Verification files (`/.well-known/apple-app-site-association`, `/.well-known/assetlinks.json`)
//! - Public Edge short link redirect & click logging (`/l/{project_id}/{slug}`)
//! - SDK v1 link resolution (direct + deferred) & dynamic link creation (`/v1/links/resolve`, `/v1/links/create`)
//! - Management v2 config, link CRUD, and revenue-connected analytics (`/v2/projects/{project_id}/deep_links…`)

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Duration};
use fr_db::deep_links::{
    DeepLinkRow, LinkDomainRow, NewLinkAttribution, NewLinkClick, UpsertLinkDomain,
};
use fr_links::{
    AndroidLinkApp, AppleLinkApp, ClickCandidate, DeviceSignals, InterstitialPage, MatchType,
    OgMeta, UserAgentKind, attribution_attributes, build_aasa, build_assetlinks,
    build_play_store_referrer_url, classify_user_agent, extract_click_id_from_referrer,
    fingerprint_hash, hash_ip, match_deferred_click, normalize_slug, render_interstitial_html,
    render_og_html, validate_apple_team_id, validate_domain, validate_route_path, validate_scheme,
    validate_sha256_fingerprint, validate_url,
};
use serde_json::{Value, json};
use url::Url;

use crate::AppState;
use crate::error::SdkError;
use crate::sdk;
use crate::v2::{V2Error, authorize, database, not_found, paginate, read_json, request_now};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        // OS Universal Links & App Links verification files.
        .route("/.well-known/apple-app-site-association", get(serve_aasa))
        .route("/.well-known/assetlinks.json", get(serve_assetlinks))
        // Public short link redirect endpoint.
        .route("/l/{project_id}/{slug}", get(public_redirect))
        // Management API v2.
        .route(
            "/v2/projects/{project_id}/deep_links/config",
            get(config_get).put(config_put),
        )
        .route(
            "/v2/projects/{project_id}/deep_links/analytics/overview",
            get(analytics_overview),
        )
        .route(
            "/v2/projects/{project_id}/deep_links",
            get(links_list).post(link_create),
        )
        .route(
            "/v2/projects/{project_id}/deep_links/{link_id}",
            get(link_detail).post(link_update).delete(link_delete),
        )
        .route(
            "/v2/projects/{project_id}/deep_links/{link_id}/analytics",
            get(link_analytics),
        )
}

/// SDK v1 routes mounted inside the SDK CORS + response-signing surface.
pub(crate) fn sdk_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/links/resolve", post(sdk_resolve_link))
        .route("/v1/links/create", post(sdk_create_link))
}

fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::getrandom(&mut bytes);
    fr_core::ids::new_id(prefix, 12, &bytes)
}

fn host_of(headers: &HeaderMap) -> String {
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or(h).trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn client_ip(headers: &HeaderMap) -> Option<String> {
    for name in ["cf-connecting-ip", "x-forwarded-for", "x-real-ip"] {
        if let Some(raw) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Some(first) = raw
                .split(',')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Some(first.to_owned());
        }
    }
    None
}

fn base_url_for(state: &AppState, domain: Option<&LinkDomainRow>, project_id: &str) -> String {
    if let Some(d) = domain.and_then(|cfg| cfg.domain.as_deref()) {
        return format!("https://{d}/l/{project_id}");
    }
    let root = state
        .public_url()
        .or_else(|| state.api_url())
        .unwrap_or("https://up.fullapp.io")
        .trim_end_matches('/');
    format!("{root}/l/{project_id}")
}

fn link_shape(
    link: &DeepLinkRow,
    base_url: &str,
    stats: Option<&fr_db::deep_links::LinkStatsRow>,
) -> Value {
    let short_url = format!("{base_url}/{}", link.slug);
    let mut obj = json!({
        "object": "deep_link",
        "id": link.id,
        "project_id": link.project_id,
        "slug": link.slug,
        "short_url": short_url,
        "name": link.name,
        "route_path": link.route_path,
        "payload": link.payload,
        "utm": {
            "source": link.utm_source,
            "medium": link.utm_medium,
            "campaign": link.utm_campaign,
            "term": link.utm_term,
            "content": link.utm_content,
        },
        "og": {
            "title": link.og_title,
            "description": link.og_description,
            "image_url": link.og_image_url,
        },
        "fallbacks": {
            "ios": link.ios_fallback_url,
            "android": link.android_fallback_url,
            "web": link.web_fallback_url,
        },
        "referrer_app_user_id": link.referrer_app_user_id,
        "max_clicks": link.max_clicks,
        "expires_at": link.expires_at.map(|t| t.timestamp_millis()),
        "disabled": link.disabled,
        "created_at": link.created_at.timestamp_millis(),
        "updated_at": link.updated_at.timestamp_millis(),
    });
    if let Some(st) = stats
        && let Some(map) = obj.as_object_mut()
    {
        map.insert(
            "stats".to_owned(),
            json!({
                "clicks": st.clicks,
                "installs": st.installs,
                "attributions": st.attributions,
                "revenue_usd_cents": st.revenue_usd_cents,
            }),
        );
    }
    obj
}

fn config_shape(
    state: &AppState,
    project_id: &str,
    cfg: Option<&LinkDomainRow>,
    apps: &[fr_db::catalog_v2::AppCatalogRow],
) -> Value {
    let base_url = base_url_for(state, cfg, project_id);
    let apple_apps = build_apple_apps(cfg, apps);
    let android_apps = build_android_apps(cfg, apps);
    json!({
        "object": "deep_link_config",
        "project_id": project_id,
        "domain": cfg.and_then(|c| c.domain.clone()),
        "subdomain_slug": cfg.and_then(|c| c.subdomain_slug.clone()),
        "base_url": base_url,
        "apple_team_id": cfg.and_then(|c| c.apple_team_id.clone()),
        "android_sha256_fingerprints": cfg.map(|c| c.android_sha256_fingerprints.clone()).unwrap_or_else(|| json!([])),
        "default_scheme": cfg.and_then(|c| c.default_scheme.clone()),
        "fallback_url": cfg.and_then(|c| c.fallback_url.clone()),
        "probabilistic_matching": cfg.map(|c| c.probabilistic_matching).unwrap_or(true),
        "attribution_window_minutes": cfg.map(|c| c.attribution_window_minutes).unwrap_or(30),
        "verified": cfg.map(|c| c.verified).unwrap_or(false),
        "aasa_preview": build_aasa(&apple_apps),
        "assetlinks_preview": build_assetlinks(&android_apps),
    })
}

fn build_apple_apps(
    cfg: Option<&LinkDomainRow>,
    apps: &[fr_db::catalog_v2::AppCatalogRow],
) -> Vec<AppleLinkApp> {
    let Some(team_id) = cfg.and_then(|c| c.apple_team_id.as_deref()) else {
        return Vec::new();
    };
    apps.iter()
        .filter(|a| matches!(a.app_type.as_str(), "app_store" | "mac_app_store"))
        .filter_map(|a| {
            a.bundle_id.as_deref().map(|bundle| AppleLinkApp {
                team_id: team_id.to_owned(),
                bundle_id: bundle.to_owned(),
                paths: Vec::new(),
            })
        })
        .collect()
}

fn build_android_apps(
    cfg: Option<&LinkDomainRow>,
    apps: &[fr_db::catalog_v2::AppCatalogRow],
) -> Vec<AndroidLinkApp> {
    let fps: Vec<String> = cfg
        .and_then(|c| c.android_sha256_fingerprints.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if fps.is_empty() {
        return Vec::new();
    }
    apps.iter()
        .filter(|a| a.app_type == "play_store")
        .filter_map(|a| {
            a.bundle_id.as_deref().map(|pkg| AndroidLinkApp {
                package_name: pkg.to_owned(),
                sha256_cert_fingerprints: fps.clone(),
            })
        })
        .collect()
}

// ---- OS Verification files -------------------------------------------------------------------

async fn serve_aasa(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(db_url) = state.database_url() else {
        return (StatusCode::OK, Json(build_aasa(&[]))).into_response();
    };
    let Ok(client) = fr_db::connect(db_url).await else {
        return (StatusCode::OK, Json(build_aasa(&[]))).into_response();
    };
    let host = host_of(&headers);
    let domains = match fr_db::deep_links::find_domain_by_host(&client, &host).await {
        Ok(Some(d)) => vec![d],
        _ => fr_db::deep_links::list_all_domains(&client)
            .await
            .unwrap_or_default(),
    };
    let mut apple_apps = Vec::new();
    for dom in &domains {
        if let Ok(apps) = fr_db::catalog_v2::apps(&client, &dom.project_id).await {
            apple_apps.extend(build_apple_apps(Some(dom), &apps));
        }
    }
    let body = serde_json::to_string(&build_aasa(&apple_apps)).unwrap_or_else(|_| "{}".to_owned());
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        Body::from(body),
    )
        .into_response()
}

async fn serve_assetlinks(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(db_url) = state.database_url() else {
        return (StatusCode::OK, Json(build_assetlinks(&[]))).into_response();
    };
    let Ok(client) = fr_db::connect(db_url).await else {
        return (StatusCode::OK, Json(build_assetlinks(&[]))).into_response();
    };
    let host = host_of(&headers);
    let domains = match fr_db::deep_links::find_domain_by_host(&client, &host).await {
        Ok(Some(d)) => vec![d],
        _ => fr_db::deep_links::list_all_domains(&client)
            .await
            .unwrap_or_default(),
    };
    let mut android_apps = Vec::new();
    for dom in &domains {
        if let Ok(apps) = fr_db::catalog_v2::apps(&client, &dom.project_id).await {
            android_apps.extend(build_android_apps(Some(dom), &apps));
        }
    }
    let body =
        serde_json::to_string(&build_assetlinks(&android_apps)).unwrap_or_else(|_| "[]".to_owned());
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        Body::from(body),
    )
        .into_response()
}

// ---- Public Edge Short Link Redirect ---------------------------------------------------------

async fn public_redirect(
    State(state): State<AppState>,
    Path((project_id, slug)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let now = state.now();
    let Some(db_url) = state.database_url() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Database unavailable").into_response();
    };
    let Ok(client) = fr_db::connect(db_url).await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Database unavailable").into_response();
    };
    let norm_slug = slug.trim().to_ascii_lowercase();
    let Ok(Some(link)) =
        fr_db::deep_links::find_link_by_slug(&client, &project_id, &norm_slug).await
    else {
        return (StatusCode::NOT_FOUND, "Link not found").into_response();
    };
    if link.disabled || link.expires_at.is_some_and(|exp| exp <= now) {
        return (StatusCode::GONE, "This link has expired or been disabled.").into_response();
    }
    if let Some(max) = link.max_clicks
        && let Ok(count) = fr_db::deep_links::count_clicks_for_link(&client, &link.id).await
        && count >= i64::from(max)
    {
        return (StatusCode::GONE, "This link has reached its click limit.").into_response();
    }

    let domain_cfg = fr_db::deep_links::get_domain(&client, &project_id)
        .await
        .ok()
        .flatten();
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ua_kind = classify_user_agent(ua);
    let canonical = format!(
        "{}/{}",
        base_url_for(&state, domain_cfg.as_ref(), &project_id),
        link.slug
    );

    // Social bots get OpenGraph metadata without polluting click analytics.
    if ua_kind == UserAgentKind::SocialBot {
        let html = render_og_html(&OgMeta {
            title: link.og_title.as_deref().unwrap_or(&link.name),
            description: link.og_description.as_deref().unwrap_or(""),
            image_url: link.og_image_url.as_deref(),
            canonical_url: &canonical,
            redirect_url: None,
        });
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            Body::from(html),
        )
            .into_response();
    }

    let ip = client_ip(&headers);
    let ip_h = ip.as_deref().map(|raw| hash_ip(&project_id, raw));
    let lang = headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let platform = match ua_kind {
        UserAgentKind::Ios => Some("ios"),
        UserAgentKind::Android => Some("android"),
        UserAgentKind::Desktop => Some("desktop"),
        _ => None,
    };
    let fp = fingerprint_hash(
        &project_id,
        &DeviceSignals {
            ip,
            platform: platform.map(str::to_owned),
            os_version: None,
            language: lang,
            timezone: None,
        },
    );
    let country = headers
        .get("cf-ipcountry")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let referrer = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let query_map: serde_json::Map<String, Value> = query
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    let click_id = new_id("clk");
    let _ = fr_db::deep_links::insert_click(
        &client,
        &NewLinkClick {
            id: &click_id,
            project_id: &project_id,
            deep_link_id: &link.id,
            slug: &link.slug,
            ip_hash: ip_h.as_deref(),
            fingerprint_hash: fp.as_deref(),
            platform,
            os_version: None,
            country: country.as_deref(),
            user_agent_kind: ua_kind.as_str(),
            referrer: referrer.as_deref(),
            query: &Value::Object(query_map),
            clicked_at: now,
        },
    )
    .await;

    let android_target = link.android_fallback_url.as_deref().map(|u| {
        build_play_store_referrer_url(
            u,
            &click_id,
            link.utm_source.as_deref(),
            link.utm_medium.as_deref(),
            link.utm_campaign.as_deref(),
        )
    });
    let ios_target = link.ios_fallback_url.as_deref();
    let web_target = link
        .web_fallback_url
        .as_deref()
        .or_else(|| domain_cfg.as_ref().and_then(|c| c.fallback_url.as_deref()));

    let redirect_to = match ua_kind {
        UserAgentKind::Android => android_target.as_deref().or(web_target),
        UserAgentKind::Ios => ios_target.or(web_target),
        _ => web_target,
    };

    if let Some(target) = redirect_to {
        return (
            StatusCode::FOUND,
            [
                (header::LOCATION, target.to_owned()),
                (header::CACHE_CONTROL, "no-store".to_owned()),
                (
                    header::HeaderName::from_static("x-fullrevenue-click-id"),
                    click_id,
                ),
            ],
            Body::empty(),
        )
            .into_response();
    }

    let scheme_url = domain_cfg
        .as_ref()
        .and_then(|c| c.default_scheme.as_deref())
        .map(|s| {
            format!(
                "{s}://{}?fr_click_id={click_id}",
                link.route_path.trim_start_matches('/')
            )
        });
    let html = render_interstitial_html(&InterstitialPage {
        title: link.og_title.as_deref().unwrap_or(&link.name),
        description: link
            .og_description
            .as_deref()
            .unwrap_or("Open this link in the app."),
        app_scheme_url: scheme_url.as_deref(),
        ios_store_url: ios_target,
        android_store_url: android_target.as_deref(),
        web_fallback_url: web_target,
        click_id: &click_id,
    });
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (
                header::HeaderName::from_static("x-fullrevenue-click-id"),
                click_id,
            ),
        ],
        Body::from(html),
    )
        .into_response()
}

// ---- SDK v1 handlers -------------------------------------------------------------------------

async fn sdk_resolve_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let answer = async {
        let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
        let client = fr_db::connect(database_url)
            .await
            .map_err(|_| SdkError::MissingDatabase)?;
        let auth = sdk::authorize(&client, &headers).await?;
        let parsed = sdk::parse_body(&body);
        let app_user_id = parsed
            .get("app_user_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let is_first_launch = parsed
            .get("is_first_launch")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let consent_enabled = parsed
            .get("consent_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let domain_cfg = fr_db::deep_links::get_domain(&client, &auth.project_id).await?;
        let prob_enabled = domain_cfg
            .as_ref()
            .map(|c| c.probabilistic_matching)
            .unwrap_or(true);
        let window_minutes = i64::from(
            domain_cfg
                .as_ref()
                .map(|c| c.attribution_window_minutes)
                .unwrap_or(30),
        );

        // 1. Direct Universal Link / App Link URL resolution.
        let mut matched: Option<(DeepLinkRow, Option<String>, MatchType, bool)> = None;
        if let Some(raw_url) = parsed
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(slug) = extract_slug_from_url(raw_url)
            && let Some(link) =
                fr_db::deep_links::find_link_by_slug(&client, &auth.project_id, &slug).await?
        {
            let explicit_click_id = Url::parse(raw_url).ok().and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "fr_click_id")
                    .map(|(_, v)| v.into_owned())
            });
            matched = Some((link, explicit_click_id, MatchType::Direct, false));
        }

        // 2. Deferred deep link resolution (Play Install Referrer -> Clipboard -> Probabilistic).
        if matched.is_none() {
            let play_click_id = parsed
                .get("play_install_referrer")
                .and_then(Value::as_str)
                .and_then(extract_click_id_from_referrer)
                .or_else(|| {
                    parsed
                        .get("click_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                });
            let clipboard_click_id = parsed
                .get("clipboard_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            let mut candidates = Vec::new();
            for cid in [play_click_id.as_deref(), clipboard_click_id.as_deref()]
                .into_iter()
                .flatten()
            {
                if let Some(click) =
                    fr_db::deep_links::find_click_by_id(&client, &auth.project_id, cid).await?
                {
                    candidates.push(ClickCandidate {
                        click_id: click.id,
                        deep_link_id: click.deep_link_id,
                        fingerprint_hash: click.fingerprint_hash,
                        platform: click.platform,
                        clicked_at: click.clicked_at,
                    });
                }
            }

            let device = parsed.get("device").and_then(Value::as_object);
            let signals = DeviceSignals {
                ip: device
                    .and_then(|d| d.get("ip").and_then(Value::as_str))
                    .map(str::to_owned)
                    .or_else(|| client_ip(&headers)),
                platform: device
                    .and_then(|d| d.get("platform").and_then(Value::as_str))
                    .map(str::to_owned),
                os_version: device
                    .and_then(|d| d.get("os_version").and_then(Value::as_str))
                    .map(str::to_owned),
                language: device
                    .and_then(|d| d.get("language").and_then(Value::as_str))
                    .map(str::to_owned),
                timezone: device
                    .and_then(|d| d.get("timezone").and_then(Value::as_str))
                    .map(str::to_owned),
            };
            let fp = fingerprint_hash(&auth.project_id, &signals);
            if prob_enabled
                && consent_enabled
                && let Some(fp_val) = fp.as_deref()
            {
                let since = now - Duration::minutes(window_minutes.clamp(5, 1440));
                let recent = fr_db::deep_links::find_recent_clicks_by_fingerprint(
                    &client,
                    &auth.project_id,
                    fp_val,
                    since,
                )
                .await?;
                for click in recent {
                    candidates.push(ClickCandidate {
                        click_id: click.id,
                        deep_link_id: click.deep_link_id,
                        fingerprint_hash: click.fingerprint_hash,
                        platform: click.platform,
                        clicked_at: click.clicked_at,
                    });
                }
            }

            if let Some(hit) = match_deferred_click(
                &candidates,
                play_click_id.as_deref(),
                clipboard_click_id.as_deref(),
                fp.as_deref(),
                prob_enabled,
                consent_enabled,
                now,
                window_minutes,
            ) && let Some(link) =
                fr_db::deep_links::find_link(&client, &auth.project_id, &hit.deep_link_id).await?
            {
                matched = Some((link, Some(hit.click_id), hit.match_type, true));
            }
        }

        let Some((link, click_id, match_type, is_deferred)) = matched else {
            return Ok::<Value, SdkError>(json!({
                "matched": false,
                "deep_link": null,
            }));
        };

        // Record attribution & sync reserved subscriber attributes when app_user_id is known.
        let mut synced_attrs = None;
        if let Some(uid) = app_user_id {
            let (customer, _) =
                fr_db::models::get_or_create_customer(&client, &auth.project_id, uid, now).await?;
            let already_has_ft =
                fr_db::deep_links::customer_has_first_touch(&client, &customer.id).await?;
            let attr_id = new_id("lattr");
            fr_db::deep_links::insert_attribution(
                &client,
                &NewLinkAttribution {
                    id: &attr_id,
                    project_id: &auth.project_id,
                    customer_id: &customer.id,
                    app_user_id: uid,
                    deep_link_id: &link.id,
                    click_id: click_id.as_deref(),
                    match_type: match_type.as_str(),
                    is_first_touch: !already_has_ft,
                    is_install: is_first_launch || is_deferred,
                    attributed_at: now,
                },
            )
            .await?;

            let attrs = attribution_attributes(
                &link.id,
                &link.slug,
                link.utm_source.as_deref(),
                link.utm_medium.as_deref(),
                link.utm_campaign.as_deref(),
                link.utm_term.as_deref(),
                link.utm_content.as_deref(),
                link.referrer_app_user_id.as_deref(),
            );
            let ts_ms = now.timestamp_millis();
            for (k, v) in &attrs {
                fr_db::deep_links::upsert_customer_attribute(&client, &customer.id, k, v, ts_ms)
                    .await?;
            }
            let conv_type = if is_first_launch || is_deferred {
                "install"
            } else {
                "reopen"
            };
            fr_db::deep_links::sync_customer_attribution(
                &client,
                &customer.id,
                &auth.project_id,
                link.utm_source.as_deref().or(Some("deep_link")),
                link.utm_campaign.as_deref().or(Some(&link.slug)),
                link.utm_medium.as_deref(),
                link.utm_term.as_deref(),
                link.utm_content.as_deref(),
                conv_type,
                now,
            )
            .await?;
            synced_attrs = Some(attrs);
        }

        let base_url = base_url_for(&state, domain_cfg.as_ref(), &auth.project_id);
        Ok(json!({
            "matched": true,
            "match_type": match_type,
            "is_deferred": is_deferred,
            "click_id": click_id,
            "deep_link": link_shape(&link, &base_url, None),
            "synced_attributes": synced_attrs,
        }))
    }
    .await;
    let mut response = match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

async fn sdk_create_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let answer = async {
        let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
        let client = fr_db::connect(database_url)
            .await
            .map_err(|_| SdkError::MissingDatabase)?;
        let auth = sdk::authorize(&client, &headers).await?;
        let parsed = sdk::parse_body(&body);
        let obj = parsed
            .as_object()
            .ok_or_else(|| SdkError::BadRequest("Body must be a JSON object.".to_owned()))?;
        let slug = match obj
            .get("slug")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => normalize_slug(raw).map_err(|e| SdkError::BadRequest(e.to_string()))?,
            None => new_id("l").to_ascii_lowercase(),
        };
        let route_path =
            validate_route_path(obj.get("route_path").and_then(Value::as_str).unwrap_or("/"))
                .map_err(|e| SdkError::BadRequest(e.to_string()))?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&slug)
            .to_owned();
        let row = DeepLinkRow {
            id: new_id("lnk"),
            project_id: auth.project_id.clone(),
            slug,
            name,
            route_path,
            payload: obj.get("payload").cloned().unwrap_or_else(|| json!({})),
            utm_source: opt_str(obj, "utm_source"),
            utm_medium: opt_str(obj, "utm_medium"),
            utm_campaign: opt_str(obj, "utm_campaign"),
            utm_term: opt_str(obj, "utm_term"),
            utm_content: opt_str(obj, "utm_content"),
            og_title: opt_str(obj, "og_title"),
            og_description: opt_str(obj, "og_description"),
            og_image_url: opt_str(obj, "og_image_url"),
            ios_fallback_url: opt_str(obj, "ios_fallback_url"),
            android_fallback_url: opt_str(obj, "android_fallback_url"),
            web_fallback_url: opt_str(obj, "web_fallback_url"),
            created_by_user_id: None,
            referrer_app_user_id: opt_str(obj, "referrer_app_user_id"),
            max_clicks: obj
                .get("max_clicks")
                .and_then(Value::as_i64)
                .filter(|&n| n > 0)
                .map(|n| n as i32),
            expires_at: obj
                .get("expires_at_ms")
                .and_then(Value::as_i64)
                .and_then(DateTime::from_timestamp_millis),
            disabled: false,
            created_at: now,
            updated_at: now,
        };
        let saved = fr_db::deep_links::insert_link(&client, &row).await?;
        let domain_cfg = fr_db::deep_links::get_domain(&client, &auth.project_id).await?;
        let base_url = base_url_for(&state, domain_cfg.as_ref(), &auth.project_id);
        Ok::<Value, SdkError>(link_shape(&saved, &base_url, None))
    }
    .await;
    let mut response = match answer {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(err) => err.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

fn extract_slug_from_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let segments: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    if segments.len() >= 3 && segments[0] == "l" {
        return Some(segments[2].to_ascii_lowercase());
    }
    segments.last().map(|s| s.to_ascii_lowercase())
}

fn opt_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

// ---- Management v2 handlers ------------------------------------------------------------------

async fn config_get(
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
            "project_configuration:apps:read",
        )
        .await?;
        let cfg = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let apps = fr_db::catalog_v2::apps(&client, &project_id).await?;
        Ok::<Value, V2Error>(config_shape(&state, &project_id, cfg.as_ref(), &apps))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn config_put(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read_write",
        )
        .await?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let existing = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let domain = match obj.get("domain") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => {
                Some(validate_domain(s).map_err(|e| V2Error::param(e.to_string(), "domain"))?)
            }
            Some(_) => return Err(V2Error::param("domain must be a string.", "domain")),
            None => existing.as_ref().and_then(|e| e.domain.clone()),
        };
        let apple_team_id = match obj.get("apple_team_id") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => Some(
                validate_apple_team_id(s)
                    .map_err(|e| V2Error::param(e.to_string(), "apple_team_id"))?,
            ),
            Some(_) => {
                return Err(V2Error::param(
                    "apple_team_id must be a string.",
                    "apple_team_id",
                ));
            }
            None => existing.as_ref().and_then(|e| e.apple_team_id.clone()),
        };
        let android_fps = match obj.get("android_sha256_fingerprints") {
            Some(Value::Array(arr)) => {
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    let s = item.as_str().ok_or_else(|| {
                        V2Error::param(
                            "Each fingerprint must be a string.",
                            "android_sha256_fingerprints",
                        )
                    })?;
                    out.push(Value::String(validate_sha256_fingerprint(s).map_err(
                        |e| V2Error::param(e.to_string(), "android_sha256_fingerprints"),
                    )?));
                }
                Value::Array(out)
            }
            Some(_) => {
                return Err(V2Error::param(
                    "android_sha256_fingerprints must be an array of strings.",
                    "android_sha256_fingerprints",
                ));
            }
            None => existing
                .as_ref()
                .map(|e| e.android_sha256_fingerprints.clone())
                .unwrap_or_else(|| json!([])),
        };
        let default_scheme = match obj.get("default_scheme") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => Some(
                validate_scheme(s).map_err(|e| V2Error::param(e.to_string(), "default_scheme"))?,
            ),
            Some(_) => {
                return Err(V2Error::param(
                    "default_scheme must be a string.",
                    "default_scheme",
                ));
            }
            None => existing.as_ref().and_then(|e| e.default_scheme.clone()),
        };
        let fallback_url = match obj.get("fallback_url") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(Value::String(s)) => Some(
                validate_url("fallback_url", s)
                    .map_err(|e| V2Error::param(e.to_string(), "fallback_url"))?,
            ),
            Some(_) => {
                return Err(V2Error::param(
                    "fallback_url must be a string.",
                    "fallback_url",
                ));
            }
            None => existing.as_ref().and_then(|e| e.fallback_url.clone()),
        };
        let probabilistic_matching = obj
            .get("probabilistic_matching")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|e| e.probabilistic_matching)
                    .unwrap_or(true)
            });
        let attribution_window_minutes = obj
            .get("attribution_window_minutes")
            .and_then(Value::as_i64)
            .map(|n| n.clamp(5, 1440) as i32)
            .unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|e| e.attribution_window_minutes)
                    .unwrap_or(30)
            });

        let now = request_now(&state);
        let id = existing
            .as_ref()
            .map(|e| e.id.clone())
            .unwrap_or_else(|| new_id("ldom"));
        let saved = fr_db::deep_links::upsert_domain(
            &client,
            &UpsertLinkDomain {
                id: &id,
                project_id: &project_id,
                domain: domain.as_deref(),
                subdomain_slug: opt_str(obj, "subdomain_slug").as_deref(),
                apple_team_id: apple_team_id.as_deref(),
                android_sha256_fingerprints: &android_fps,
                default_scheme: default_scheme.as_deref(),
                fallback_url: fallback_url.as_deref(),
                probabilistic_matching,
                attribution_window_minutes,
                verified: existing.as_ref().map(|e| e.verified).unwrap_or(false),
                now,
            },
        )
        .await?;
        let apps = fr_db::catalog_v2::apps(&client, &project_id).await?;
        Ok::<Value, V2Error>(config_shape(&state, &project_id, Some(&saved), &apps))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn links_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read",
        )
        .await?;
        let domain_cfg = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let base_url = base_url_for(&state, domain_cfg.as_ref(), &project_id);
        let links = fr_db::deep_links::list_links(&client, &project_id).await?;
        let stats_map: HashMap<String, fr_db::deep_links::LinkStatsRow> =
            fr_db::deep_links::project_link_stats(&client, &project_id)
                .await?
                .into_iter()
                .map(|s| (s.deep_link_id.clone(), s))
                .collect();
        paginate(
            &uri,
            &query,
            &links,
            |l| l.id.clone(),
            |l| l.created_at.timestamp_millis(),
            |l| link_shape(l, &base_url, stats_map.get(&l.id)),
        )
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn link_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read_write",
        )
        .await?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let slug = match opt_str(obj, "slug") {
            Some(raw) => normalize_slug(&raw).map_err(|e| V2Error::param(e.to_string(), "slug"))?,
            None => new_id("l").to_ascii_lowercase(),
        };
        if fr_db::deep_links::find_link_by_slug(&client, &project_id, &slug)
            .await?
            .is_some()
        {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                format!("A deep link with slug '{slug}' already exists in this project."),
            ));
        }
        let route_path =
            validate_route_path(obj.get("route_path").and_then(Value::as_str).unwrap_or("/"))
                .map_err(|e| V2Error::param(e.to_string(), "route_path"))?;
        let name = opt_str(obj, "name").unwrap_or_else(|| slug.clone());
        let ios_fb = opt_url(obj, "ios_fallback_url")?;
        let android_fb = opt_url(obj, "android_fallback_url")?;
        let web_fb = opt_url(obj, "web_fallback_url")?;
        let og_img = opt_url(obj, "og_image_url")?;
        let now = request_now(&state);
        let row = DeepLinkRow {
            id: new_id("lnk"),
            project_id: project_id.clone(),
            slug,
            name,
            route_path,
            payload: obj.get("payload").cloned().unwrap_or_else(|| json!({})),
            utm_source: opt_str(obj, "utm_source"),
            utm_medium: opt_str(obj, "utm_medium"),
            utm_campaign: opt_str(obj, "utm_campaign"),
            utm_term: opt_str(obj, "utm_term"),
            utm_content: opt_str(obj, "utm_content"),
            og_title: opt_str(obj, "og_title"),
            og_description: opt_str(obj, "og_description"),
            og_image_url: og_img,
            ios_fallback_url: ios_fb,
            android_fallback_url: android_fb,
            web_fallback_url: web_fb,
            created_by_user_id: None,
            referrer_app_user_id: opt_str(obj, "referrer_app_user_id"),
            max_clicks: obj
                .get("max_clicks")
                .and_then(Value::as_i64)
                .filter(|&n| n > 0)
                .map(|n| n as i32),
            expires_at: obj
                .get("expires_at_ms")
                .and_then(Value::as_i64)
                .and_then(DateTime::from_timestamp_millis),
            disabled: obj
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            created_at: now,
            updated_at: now,
        };
        let saved = fr_db::deep_links::insert_link(&client, &row).await?;
        let domain_cfg = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let base_url = base_url_for(&state, domain_cfg.as_ref(), &project_id);
        Ok::<Value, V2Error>(link_shape(&saved, &base_url, None))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn link_detail(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read",
        )
        .await?;
        let link = fr_db::deep_links::find_link(&client, &project_id, &link_id)
            .await?
            .ok_or_else(|| not_found("Deep link"))?;
        let domain_cfg = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let base_url = base_url_for(&state, domain_cfg.as_ref(), &project_id);
        let stats = fr_db::deep_links::project_link_stats(&client, &project_id)
            .await?
            .into_iter()
            .find(|s| s.deep_link_id == link.id);
        Ok::<Value, V2Error>(link_shape(&link, &base_url, stats.as_ref()))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn link_update(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read_write",
        )
        .await?;
        let mut row = fr_db::deep_links::find_link(&client, &project_id, &link_id)
            .await?
            .ok_or_else(|| not_found("Deep link"))?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        if let Some(raw) = opt_str(obj, "slug") {
            let slug = normalize_slug(&raw).map_err(|e| V2Error::param(e.to_string(), "slug"))?;
            if slug != row.slug
                && fr_db::deep_links::find_link_by_slug(&client, &project_id, &slug)
                    .await?
                    .is_some()
            {
                return Err(V2Error::new(
                    StatusCode::CONFLICT,
                    "resource_already_exists",
                    format!("A deep link with slug '{slug}' already exists."),
                ));
            }
            row.slug = slug;
        }
        if let Some(name) = opt_str(obj, "name") {
            row.name = name;
        }
        if let Some(rp) = obj.get("route_path").and_then(Value::as_str) {
            row.route_path =
                validate_route_path(rp).map_err(|e| V2Error::param(e.to_string(), "route_path"))?;
        }
        if let Some(p) = obj.get("payload") {
            row.payload = p.clone();
        }
        if obj.contains_key("utm_source") {
            row.utm_source = opt_str(obj, "utm_source");
        }
        if obj.contains_key("utm_medium") {
            row.utm_medium = opt_str(obj, "utm_medium");
        }
        if obj.contains_key("utm_campaign") {
            row.utm_campaign = opt_str(obj, "utm_campaign");
        }
        if obj.contains_key("utm_term") {
            row.utm_term = opt_str(obj, "utm_term");
        }
        if obj.contains_key("utm_content") {
            row.utm_content = opt_str(obj, "utm_content");
        }
        if obj.contains_key("og_title") {
            row.og_title = opt_str(obj, "og_title");
        }
        if obj.contains_key("og_description") {
            row.og_description = opt_str(obj, "og_description");
        }
        if obj.contains_key("og_image_url") {
            row.og_image_url = opt_url(obj, "og_image_url")?;
        }
        if obj.contains_key("ios_fallback_url") {
            row.ios_fallback_url = opt_url(obj, "ios_fallback_url")?;
        }
        if obj.contains_key("android_fallback_url") {
            row.android_fallback_url = opt_url(obj, "android_fallback_url")?;
        }
        if obj.contains_key("web_fallback_url") {
            row.web_fallback_url = opt_url(obj, "web_fallback_url")?;
        }
        if let Some(disabled) = obj.get("disabled").and_then(Value::as_bool) {
            row.disabled = disabled;
        }
        row.updated_at = request_now(&state);
        let saved = fr_db::deep_links::update_link(&client, &row).await?;
        let domain_cfg = fr_db::deep_links::get_domain(&client, &project_id).await?;
        let base_url = base_url_for(&state, domain_cfg.as_ref(), &project_id);
        Ok::<Value, V2Error>(link_shape(&saved, &base_url, None))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn link_delete(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read_write",
        )
        .await?;
        if !fr_db::deep_links::delete_link(&client, &project_id, &link_id).await? {
            return Err(not_found("Deep link"));
        }
        Ok::<Value, V2Error>(json!({
            "object": "deep_link",
            "id": link_id,
            "deleted_at": request_now(&state).timestamp_millis(),
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn link_analytics(
    State(state): State<AppState>,
    Path((project_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:apps:read",
        )
        .await?;
        let link = fr_db::deep_links::find_link(&client, &project_id, &link_id)
            .await?
            .ok_or_else(|| not_found("Deep link"))?;
        let clicks =
            fr_db::deep_links::list_clicks_for_link(&client, &project_id, &link.id, 500).await?;
        let attributions =
            fr_db::deep_links::list_attributions_for_link(&client, &project_id, &link.id, 500)
                .await?;
        let mut by_platform: HashMap<String, i64> = HashMap::new();
        let mut by_country: HashMap<String, i64> = HashMap::new();
        for c in &clicks {
            *by_platform
                .entry(
                    c.platform
                        .clone()
                        .unwrap_or_else(|| c.user_agent_kind.clone()),
                )
                .or_insert(0) += 1;
            if let Some(country) = &c.country {
                *by_country.entry(country.clone()).or_insert(0) += 1;
            }
        }
        let mut by_match_type: HashMap<String, i64> = HashMap::new();
        let mut installs = 0i64;
        for a in &attributions {
            *by_match_type.entry(a.match_type.clone()).or_insert(0) += 1;
            if a.is_install {
                installs += 1;
            }
        }
        let stats = fr_db::deep_links::project_link_stats(&client, &project_id)
            .await?
            .into_iter()
            .find(|s| s.deep_link_id == link.id)
            .unwrap_or_default();
        Ok::<Value, V2Error>(json!({
            "object": "deep_link_analytics",
            "deep_link_id": link.id,
            "slug": link.slug,
            "clicks": stats.clicks,
            "installs": installs,
            "attributions": stats.attributions,
            "revenue_usd_cents": stats.revenue_usd_cents,
            "by_platform": by_platform,
            "by_country": by_country,
            "by_match_type": by_match_type,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn analytics_overview(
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
            "project_configuration:apps:read",
        )
        .await?;
        let stats = fr_db::deep_links::project_link_stats(&client, &project_id).await?;
        let total_clicks: i64 = stats.iter().map(|s| s.clicks).sum();
        let total_installs: i64 = stats.iter().map(|s| s.installs).sum();
        let total_attributions: i64 = stats.iter().map(|s| s.attributions).sum();
        let total_revenue_usd_cents: i64 = stats.iter().map(|s| s.revenue_usd_cents).sum();
        Ok::<Value, V2Error>(json!({
            "object": "deep_links_overview",
            "project_id": project_id,
            "links_count": stats.len(),
            "total_clicks": total_clicks,
            "total_installs": total_installs,
            "total_attributions": total_attributions,
            "total_revenue_usd_cents": total_revenue_usd_cents,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

fn opt_url(
    obj: &serde_json::Map<String, Value>,
    field: &'static str,
) -> Result<Option<String>, V2Error> {
    match opt_str(obj, field) {
        Some(raw) => Ok(Some(
            validate_url(field, &raw).map_err(|e| V2Error::param(e.to_string(), field))?,
        )),
        None => Ok(None),
    }
}
