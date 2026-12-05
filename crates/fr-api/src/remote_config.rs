//! Remote configuration for the SDKs (`POST /v1/config/{domain}`), and the JSON fallback host.
//!
//! Source of truth: `apps/server/src/services/remote-config.ts` (`container`, `blobRef`,
//! `workflowFor`, `buildRemoteConfig`), with `uiConfig`, `fontConfig`, `paywallLocales` and
//! `brandColors` reused from [`crate::offerings`] so the two answers cannot drift.
//!
//! The response is an RC Container (`application/x-rc-format`), little-endian:
//!
//! ```text
//! header  8 bytes: "R" "C" 0x01 0x00 0 0 0 0
//! element checksum[24] | size u32 | encoding u8 (0 = none) | 3 zero bytes | payload | zero padding
//! ```
//!
//! Element 0 is the configuration JSON; the other elements are the blobs it references, inlined so
//! no CDN is needed. A checksum is the first 24 bytes of SHA-256 of the payload; a blob ref is that
//! checksum in base64url without padding. Blobs are also kept in `config_blobs` and served at
//! `GET /blobs/{ref}`, for SDKs that download a blob instead of taking it inline.
//!
//! The manifest (`v1.<blob ref of the topics>`) changes whenever any topic changes: the SDK echoes
//! it back as `manifest` and gets 204 while it is unchanged.
//!
//! `GET /v1/config/{domain}` is the SDK's JSON fallback host, never used with a proxy URL: "no
//! configuration" (204, no body).

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::error::SdkError;
use crate::offerings::{brand_colors, fill_locales, fonts_json, is_truthy, ui_config};
use crate::sdk;
use crate::sdk::sdk_rest::{connect_and_authorize, sdk_error};

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/v1/config/{domain}", post(config_post).get(config_get))
}

/// The RC Container content type.
const CONTENT_TYPE: &str = "application/x-rc-format";

/// `POST /v1/config/{domain}`: the SDKs' remote configuration (paywalls as workflows, `ui_config`).
async fn config_post(
    State(state): State<AppState>,
    Path(domain): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let now = state.now();
    match config_post_answer(&state, &domain, &headers, &uri, &body).await {
        Ok(Some(payload)) => {
            let mut response = (StatusCode::OK, payload).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static(CONTENT_TYPE),
            );
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            sdk::set_request_time(&mut response, now);
            response
        }
        Ok(None) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            sdk::set_request_time(&mut response, now);
            response
        }
        Err(error) => sdk_error(now, error),
    }
}

async fn config_post_answer(
    state: &AppState,
    _domain: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Option<Vec<u8>>, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let body = sdk::parse_body(body);
    let manifest = match body.get("manifest") {
        Some(Value::String(manifest)) => Some(manifest.clone()),
        _ => None,
    };
    let mut prefetched: Vec<String> = Vec::new();
    if let Some(Value::Array(items)) = body.get("prefetched_blobs") {
        for item in items {
            if let Value::String(item) = item {
                prefetched.push(item.clone());
            }
        }
    }
    let origin = crate::offerings::request_origin(headers, uri);
    let built =
        build_remote_config(&client, &auth, &origin, manifest.as_deref(), &prefetched).await?;
    drop(client);
    Ok(built)
}

/// `GET /v1/config/{domain}`: "no configuration" (the SDK's JSON fallback host).
async fn config_get(
    State(state): State<AppState>,
    Path(_domain): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    match connect_and_authorize(&state, &headers).await {
        Ok(_) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            sdk::set_request_time(&mut response, now);
            response
        }
        Err(error) => sdk_error(now, error),
    }
}

/// `buildRemoteConfig`: the container, or `None` when the SDK's manifest is current.
async fn build_remote_config(
    client: &fr_db::Client,
    auth: &sdk::Auth,
    origin: &str,
    known: Option<&str>,
    prefetched: &[String],
) -> Result<Option<Vec<u8>>, SdkError> {
    let asset_base = format!("{origin}/assets/{}", auth.project_id);
    let paywalls = fr_db::paywalls::list(client, &auth.project_id).await?;
    let fonts = fr_db::catalog::font_assets(client, &auth.project_id).await?;
    let brand = fr_db::catalog::project_brand(client, &auth.project_id).await?;

    // `paywallLocales(pws)`: every locale a published paywall translates.
    let mut locales: Vec<String> = Vec::new();
    for paywall in &paywalls {
        let Some(published) = paywall.published.as_ref() else {
            continue;
        };
        if let Some(table) = published
            .get("components_localizations")
            .and_then(Value::as_object)
        {
            for locale in table.keys() {
                if !locales.iter().any(|known| known == locale) {
                    locales.push(locale.clone());
                }
            }
        }
    }
    let ui = ui_config(
        fonts_json(&fonts, &asset_base),
        &locales,
        brand_colors(brand.as_ref()),
    );
    let ui = serde_json::to_value(&ui)
        .map_err(|error| SdkError::Internal(format!("ui_config did not serialize: {error}")))?;

    // Blob refs in insertion order: the container inlines them in this order.
    let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add_blob = |value: &Value| {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        let reference = blob_ref(&bytes);
        if !blobs.iter().any(|(known, _)| known == &reference) {
            blobs.push((reference.clone(), bytes));
        }
        reference
    };

    let mut ui_items = Map::new();
    for key in [
        "app",
        "localizations",
        "variable_config",
        "custom_variables",
    ] {
        let value = ui.get(key).cloned().unwrap_or(Value::Null);
        let reference = add_blob(&value);
        ui_items.insert(
            key.to_owned(),
            json!({ "blob_ref": reference, "prefetch": true }),
        );
    }

    // `workflows`: one workflow per published paywall whose offering is active.
    let offerings = fr_db::catalog::active_offerings(client, &auth.project_id).await?;
    let mut sorted: Vec<&fr_db::paywalls::PaywallRow> = paywalls.iter().collect();
    sorted.sort_by(|left, right| left.id.cmp(&right.id));
    let mut workflows = Map::new();
    for paywall in sorted {
        let Some(offering_id) = paywall.offering_id.as_deref() else {
            continue;
        };
        let Some(offering) = offerings.iter().find(|offering| offering.id == offering_id) else {
            continue;
        };
        let Some(published) = paywall.published.as_ref() else {
            continue;
        };
        let Some(components) = published.get("components_config") else {
            continue;
        };
        if !is_truthy(components) {
            continue;
        }
        let workflow = workflow_for(paywall, &offering.lookup_key, &asset_base);
        let reference = add_blob(&workflow);
        workflows.insert(
            format!("wf_{}", paywall.id),
            json!({
                "blob_ref": reference,
                "prefetch": true,
                "offering_identifier": offering.lookup_key,
            }),
        );
    }

    let topics = json!({
        "sources": {
            "blob": {
                "sources": [{
                    "url_format": format!("{origin}/blobs/{{blob_ref}}"),
                    "priority": 0,
                    "weight": 100,
                }],
            },
        },
        "ui_config": Value::Object(ui_items),
        "workflows": Value::Object(workflows),
    });
    let manifest = format!(
        "v1.{}",
        blob_ref(&serde_json::to_vec(&topics).unwrap_or_default())
    );
    if known == Some(manifest.as_str()) {
        return Ok(None);
    }
    for (reference, bytes) in &blobs {
        let data = String::from_utf8_lossy(bytes).into_owned();
        fr_db::sdk_surface::save_config_blob(client, reference, &data).await?;
    }
    let active_topics: Vec<&str> = ["sources", "ui_config", "workflows"].to_vec();
    let config = json!({
        "domain": "app",
        "manifest": manifest,
        "active_topics": active_topics,
        "prefetch_blobs": [],
        "topics": topics,
    });
    let mut elements: Vec<Vec<u8>> = vec![serde_json::to_vec(&config).unwrap_or_default()];
    for (reference, bytes) in &blobs {
        if !prefetched.iter().any(|known| known == reference) {
            elements.push(bytes.clone());
        }
    }
    Ok(Some(container(&elements)))
}

/// `workflowFor`: a `PublishedWorkflow` with one paywall screen for one offering.
fn workflow_for(
    paywall: &fr_db::paywalls::PaywallRow,
    offering_key: &str,
    asset_base: &str,
) -> Value {
    let published = paywall.published.clone().unwrap_or(Value::Null);
    let revision = published.get("revision").cloned().unwrap_or(Value::Null);
    let default_locale = published
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("en_US");
    let localizations = fill_locales(published.get("components_localizations"), default_locale);
    let mut screen = Map::new();
    screen.insert("template_name".to_owned(), json!("components"));
    screen.insert("revision".to_owned(), revision);
    screen.insert("asset_base_url".to_owned(), json!(asset_base));
    screen.insert("offering_identifier".to_owned(), json!(offering_key));
    screen.insert("default_locale".to_owned(), json!(default_locale));
    screen.insert(
        "components_config".to_owned(),
        published
            .get("components_config")
            .cloned()
            .unwrap_or(Value::Null),
    );
    screen.insert(
        "components_localizations".to_owned(),
        Value::Object(localizations),
    );
    screen.insert(
        "automatically_scale_font_size".to_owned(),
        published
            .get("automatically_scale_font_size")
            .cloned()
            .unwrap_or(Value::Bool(false)),
    );
    screen.insert(
        "zero_decimal_place_countries".to_owned(),
        json!({
            "apple": ["TWN", "KAZ", "MEX", "PHL", "THA"],
            "google": ["TW", "KZ", "MX", "PH", "TH"],
        }),
    );
    for key in ["exit_offers", "state_declarations"] {
        if let Some(value) = published.get(key) {
            screen.insert(key.to_owned(), value.clone());
        }
    }

    let step = json!({
        "id": "step_1",
        "type": "screen",
        "screen_id": "screen_1",
        "param_values": { "offering": { "identifier": offering_key } },
        "metadata": { "screen_type": ["paywall"] },
    });
    json!({
        "id": format!("wf_{}", paywall.id),
        "display_name": paywall.name.clone().unwrap_or_else(|| "Paywall".to_owned()),
        "initial_step_id": "step_1",
        "single_step_fallback_id": "step_1",
        "steps": { "step_1": step },
        "screens": { "screen_1": Value::Object(screen) },
    })
}

/// `blobRef`: the first 24 bytes of SHA-256, base64url without padding.
pub(crate) fn blob_ref(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    base64_url(&digest[..24])
}

fn base64_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// `container`: the RC Container around the configuration JSON and the inlined blobs.
pub(crate) fn container(elements: &[Vec<u8>]) -> Vec<u8> {
    let mut out: Vec<u8> = vec![0x52, 0x43, 0x01, 0, 0, 0, 0, 0];
    for (index, payload) in elements.iter().enumerate() {
        let digest = Sha256::digest(payload);
        let mut head = vec![0_u8; 32];
        head[..24].copy_from_slice(&digest[..24]);
        head[24..28].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&head);
        out.extend_from_slice(payload);
        if index + 1 < elements.len() {
            let pad = (8 - (payload.len() % 8)) % 8;
            out.extend(std::iter::repeat_n(0_u8, pad));
        }
    }
    out
}

/// `parseContainer` (tests, and checking what was sent).
#[cfg(test)]
pub(crate) fn parse_container(bytes: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    assert_eq!(&bytes[..3], &[0x52, 0x43, 0x01], "not an RC container");
    let mut out = Vec::new();
    let mut at = 8;
    while at + 32 <= bytes.len() {
        let size = u32::from_le_bytes([
            bytes[at + 24],
            bytes[at + 25],
            bytes[at + 26],
            bytes[at + 27],
        ]) as usize;
        out.push((
            bytes[at..at + 24].to_vec(),
            bytes[at + 32..at + 32 + size].to_vec(),
        ));
        at += 32 + size + ((8 - (size % 8)) % 8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_ref_is_the_first_24_bytes_of_sha256_in_base64url() {
        // `btoa(String.fromCharCode(...digest.slice(0,24)))` with `+`/`/` swapped and no padding.
        let reference = blob_ref(br#"{"a":1}"#);
        assert_eq!(reference.len(), 32);
        assert!(!reference.contains('='));
        assert!(!reference.contains('+') && !reference.contains('/'));
    }

    #[test]
    fn container_round_trips_with_its_checksums() {
        let first = br#"{"domain":"app"}"#.to_vec();
        let second = br#"{"a":1}"#.to_vec();
        let built = container(&[first.clone(), second.clone()]);
        assert_eq!(&built[..3], &[0x52, 0x43, 0x01]);
        let parsed = parse_container(&built);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].1, first);
        assert_eq!(parsed[1].1, second);
        assert_eq!(parsed[0].0, Sha256::digest(&first)[..24].to_vec());
        // The last element is not padded: the container ends exactly at its payload.
        assert_eq!(built.len(), 8 + 32 + first.len() + 32 + second.len());
    }
}
