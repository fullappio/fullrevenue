//! The SDK surface of `fr-api`, starting with customer info and identity.
//!
//! Source of truth: `apps/server/src/routes/sdk.ts` and `apps/server/src/repo/customers.ts`. The
//! authentication rules, the health bodies, `GET /v1/subscribers/{app_user_id}`,
//! `POST /v1/subscribers/identify` and `POST /v1/subscribers/{id}/alias` must stay wire-compatible
//! with them. Offerings and the offline entitlement mapping live in [`crate::offerings`] and share
//! [`authorize`].
//!
//! - `Authorization: Bearer <key>`, resolved like `resolveKey` ([`sdk_auth`]): a subscriber token
//!   (`frat_…` or an Auth access JWT) by SHA-256 in `subscriber_tokens`, a `sk_` key by SHA-256 in
//!   `api_keys`, anything else as an app public key. An unknown key is 401
//!   `{"code":7225,"message":"Invalid API Key."}`; an unknown, expired or foreign subscriber token
//!   is 401 `7224`.
//! - Every SDK response, health included, carries `X-RevenueCat-Request-Time` (epoch milliseconds).
//! - Customer info is built by the pure core (`fr_core::build_customer_info`); this module only loads
//!   the rows and maps them onto the domain types. Secret keys see `subscriber_attributes`; public
//!   keys do not, exactly like `isSecret(c)` in the TypeScript route.
//! - `identify` (logIn) answers 201 when the new app user id is new to this project and 200 when it
//!   already existed. Its body is customer info built *without* `subscriber_attributes`: the
//!   TypeScript route calls `buildCustomerInfo` with no options, secret key or not. `alias` answers
//!   `{}` 200 and never touches `last_seen`.
//! - Both identity calls share the logIn rules: the new id wins when it exists; an old anonymous id
//!   whose aliases are all anonymous joins that customer (201), or merges into the existing target
//!   (200); an old non-anonymous id does not.
//!
//! Rewarded ads (`prd/ads/PRD.md`): `GET /v1/subscribers/{id}/ads/reward_verifications/{tx}` is the
//! SDK's poll of the reward verification it asked AdMob to verify; the ledger and grants live in
//! [`crate::ads`].
//!
//! Known gaps versus the TypeScript for this slice (see `prd/rust-migration/EVIDENCE.md`):
//! `SUBSCRIBER_ALIAS` events and `syncCustomerAttribution` after a merge are not written; the merge
//! itself moves every table `mergeCustomers` names.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::customer_info::{CustomerInfoJson, CustomerInfoOptions, build_customer_info};
use fr_core::ids::is_anonymous;
use fr_core::types::{Access, AttributeValue, CustomerState, NonSubscription, Subscription};
use serde_json::{Value, json};

use crate::AppState;
use crate::error::SdkError;
use crate::offerings::decode_uri_component;

// Declared here, not in `lib.rs`: the block's one router merge is `sdk::routes()`.
#[path = "remote_config.rs"]
pub(crate) mod remote_config;
#[path = "rest_v1.rs"]
pub(crate) mod rest_v1;
#[path = "sdk_auth.rs"]
pub(crate) mod sdk_auth;
#[path = "sdk_rest.rs"]
pub(crate) mod sdk_rest;

/// The SDK routes this slice owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/health/connectivity", get(health))
        // Static route so POST /identify does not fall into the subscriber route; the GET is the
        // subscriber route's answer for an app user id literally named `identify`, like Hono.
        .route("/v1/subscribers/identify", get(subscriber).post(identify))
        .route("/v1/subscribers/redeem_purchase", post(redeem_purchase))
        .route("/v1/subscribers/{id}", get(subscriber))
        .route("/v1/subscribers/{id}/alias", post(alias))
        // Rewarded ads: the SDK polls the verification it asked the ad network to confirm.
        .route(
            "/v1/subscribers/{id}/ads/reward_verifications/{tx}",
            get(reward_verification),
        )
        .route("/rcbilling/v1/hosted-checkout", post(hosted_checkout))
        // The rest of the SDK v1 surface (attributes, currencies, Customer Center, offers,
        // rcbilling, the subscriber-token aliases) lives in [`sdk_rest`] so `lib.rs` keeps its one
        // `sdk::routes()` merge.
        .merge(sdk_rest::routes())
        .merge(rest_v1::routes())
        .merge(remote_config::routes())
}

/// `GET /v1/health` and `/v1/health/connectivity`: `{"status":"ok"}`, no key required.
async fn health(State(state): State<AppState>) -> Response {
    let now = state.now();
    let mut response = Json(json!({ "status": "ok" })).into_response();
    set_request_time(&mut response, now);
    response
}

/// `GET /v1/subscribers/{app_user_id}`: the customer-info document the SDK decodes.
pub(crate) async fn subscriber(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    // One clock read for the whole request, like `const now = deps.now()` in the TypeScript handler.
    let now = state.now();
    let mut response = match customer_info(&state, &headers, app_user_id, now).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    set_request_time(&mut response, now);
    response
}

async fn customer_info(
    state: &AppState,
    headers: &HeaderMap,
    app_user_id: String,
    now: DateTime<Utc>,
) -> Result<(StatusCode, CustomerInfoJson), SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    // One client per request (on Workers it is the D1 binding); dropping the client releases it.
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;

    // Authentication runs before the app user id is read, like the Hono middleware.
    let auth = authorize(&client, headers).await?;
    // Hono decodes the path once and the TS `userId()` helper decodes it again. Axum already
    // decoded once, so this is the second pass (`x%2520y` becomes `x y` on both servers).
    let app_user_id = crate::offerings::decode_uri_component(&app_user_id)?;
    let app_user_id = validate_app_user_id(app_user_id)?;

    let (customer, created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    // The TypeScript loads the customer row, builds the body from it, then calls touch(): the answer
    // keeps the pre-touch `last_seen` and touch only advances the stored value.
    fr_db::models::touch_customer(&client, &customer.id, now).await?;
    let (domain_state, entitlement_map) =
        customer_state(&client, &auth.project_id, &customer).await?;

    let body = build_customer_info(
        &domain_state,
        &entitlement_map,
        now,
        CustomerInfoOptions {
            include_attributes: auth.kind == KeyKind::Secret,
        },
    );
    drop(client);
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        body,
    ))
}

/// Everything customer info is built from, like `loadState` in `apps/server/src/repo/customers.ts`.
///
/// The customer row is passed in, not re-read: `identify` builds its body from the row it loaded
/// before `touch`, so its `last_seen` is the pre-touch value, exactly like the TypeScript object.
pub(crate) async fn customer_state(
    client: &fr_db::Client,
    project_id: &str,
    customer: &fr_db::models::CustomerRow,
) -> Result<(CustomerState, BTreeMap<String, Vec<String>>), SdkError> {
    let attributes = fr_db::models::attributes_for(client, &customer.id).await?;
    let subscriptions = fr_db::models::subscriptions_for(client, &customer.id).await?;
    let non_subscriptions = fr_db::models::non_subscriptions_for(client, &customer.id).await?;
    let entitlement_map = fr_db::models::entitlement_map(client, project_id).await?;
    // `accessOf`: the block list and sandbox-testing access, which `compute_entitlements` applies.
    let access = fr_db::customers::access_of(client, project_id, &customer.id).await?;

    let domain_state = CustomerState {
        original_app_user_id: customer.original_app_user_id.clone(),
        first_seen: customer.first_seen,
        last_seen: customer.last_seen,
        original_application_version: customer.original_application_version.clone(),
        original_purchase_date: customer.original_purchase_date,
        // Payment recovery links (recovery_cases) are not mapped in this slice.
        management_url: None,
        subscriptions: subscriptions
            .iter()
            .map(subscription_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        non_subscriptions: non_subscriptions
            .iter()
            .map(non_subscription_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        attributes: attributes
            .into_iter()
            .map(|attribute| {
                (
                    attribute.key,
                    AttributeValue {
                        value: attribute.value,
                        updated_at_ms: attribute.updated_at_ms,
                    },
                )
            })
            .collect(),
        access: access.map(|(blocked, sandbox)| Access {
            blocked: Some(blocked),
            sandbox: Some(sandbox),
        }),
    };
    Ok((domain_state, entitlement_map))
}

/// `POST /v1/subscribers/identify` (logIn): 201 for a customer this request created or first named,
/// 200 when the new app user id already existed.
async fn identify(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let mut response = match identify_answer(&state, &headers, &body, now).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    set_request_time(&mut response, now);
    response
}

async fn identify_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<(StatusCode, CustomerInfoJson), SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let mut client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;

    // Authentication runs before the body is read, like the Hono middleware.
    let auth = authorize(&client, headers).await?;
    let body = parse_body(body);
    // Both ids go through `userId()` in the TypeScript route: decoded once, then the 1-100 UTF-16
    // unit guard, in body key order (`app_user_id` first).
    let old_app_user_id = body_app_user_id(&body, "app_user_id")?;
    let new_app_user_id = body_app_user_id(&body, "new_app_user_id")?;

    let (customer, created, aliased) = identify_customer(
        &mut client,
        &auth.project_id,
        &old_app_user_id,
        &new_app_user_id,
        now,
    )
    .await?;
    if aliased {
        alias_event(&client, &auth, headers, &customer.id, &new_app_user_id, now).await?;
    }
    fr_db::models::touch_customer(&client, &customer.id, now).await?;
    let (domain_state, entitlement_map) =
        customer_state(&client, &auth.project_id, &customer).await?;
    // `buildCustomerInfo(state, map, now)` with no options: no subscriber_attributes, like the route.
    let body = build_customer_info(
        &domain_state,
        &entitlement_map,
        now,
        CustomerInfoOptions::default(),
    );
    drop(client);
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        body,
    ))
}

/// `GET /v1/subscribers/{app_user_id}/ads/reward_verifications/{client_transaction_id}`: `pending`
/// until the ad network's server-side callback is recorded, then `verified` with the reward or
/// `failed` with the reason (the shape both SDKs decode).
pub(crate) async fn reward_verification(
    State(state): State<AppState>,
    Path((app_user_id, client_transaction_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let mut response =
        match reward_verification_answer(&state, &headers, &app_user_id, &client_transaction_id)
            .await
        {
            Ok(body) => (StatusCode::OK, Json(body)).into_response(),
            Err(error) => error.into_response(),
        };
    set_request_time(&mut response, now);
    response
}

async fn reward_verification_answer(
    state: &AppState,
    headers: &HeaderMap,
    app_user_id: &str,
    client_transaction_id: &str,
) -> Result<Value, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let auth = authorize(&client, headers).await?;
    // `safeDecode` decodes once and keeps the raw value on a malformed escape; the transaction id is
    // then cut to 128 UTF-16 units, like the route.
    let app_user_id = crate::offerings::decode_uri_component(app_user_id)
        .unwrap_or_else(|_| app_user_id.to_owned());
    let client_transaction_id = crate::offerings::decode_uri_component(client_transaction_id)
        .unwrap_or_else(|_| client_transaction_id.to_owned());
    let client_transaction_id: String = client_transaction_id.chars().take(128).collect();
    let body = crate::ads::poll_reward(
        &client,
        &auth.project_id,
        &app_user_id,
        &client_transaction_id,
    )
    .await?;
    drop(client);
    Ok(body)
}

/// `POST /v1/subscribers/{app_user_id}/alias` (Android Block Store recovery): always `{}` 200, like
/// the TypeScript route, which does not touch the customer.
async fn alias(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let mut response = match alias_answer(&state, &headers, &app_user_id, &body, now).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(error) => error.into_response(),
    };
    set_request_time(&mut response, now);
    response
}

async fn alias_answer(
    state: &AppState,
    headers: &HeaderMap,
    app_user_id: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<(), SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let mut client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;

    let auth = authorize(&client, headers).await?;
    let body = parse_body(body);
    // The TypeScript validates `new_app_user_id` before the path id (argument order in the identify call).
    let new_app_user_id = body_app_user_id(&body, "new_app_user_id")?;
    // Hono decodes the path once and `userId()` decodes it again; axum already decoded once.
    let old_app_user_id = crate::offerings::decode_uri_component(app_user_id)?;
    let old_app_user_id = validate_app_user_id(old_app_user_id)?;

    let (customer, _created, aliased) = identify_customer(
        &mut client,
        &auth.project_id,
        &old_app_user_id,
        &new_app_user_id,
        now,
    )
    .await?;
    if aliased {
        alias_event(&client, &auth, headers, &customer.id, &new_app_user_id, now).await?;
    }
    drop(client);
    Ok(())
}

/// `aliasEvent`: SUBSCRIBER_ALIAS for a logIn or alias call that gave an existing customer a new
/// app user id (sandbox when the SDK says `X-Is-Sandbox: true`).
async fn alias_event(
    client: &fr_db::Client,
    auth: &Auth,
    headers: &HeaderMap,
    customer_id: &str,
    app_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(), SdkError> {
    let sandbox = headers
        .get("x-is-sandbox")
        .and_then(|value| value.to_str().ok())
        == Some("true");
    crate::subscriber_alias::record_subscriber_alias(
        client,
        &auth.project_id,
        auth.app_id.as_deref(),
        customer_id,
        app_user_id,
        sandbox,
        now,
    )
    .await?;
    Ok(())
}

/// `identify` in `apps/server/src/repo/customers.ts` (the logIn rules), shared by identify and alias.
///
/// Returns the customer the new app user id names, whether this request created it (201), and
/// whether it added an alias or merged a customer (the SUBSCRIBER_ALIAS trigger in the route).
///
/// Both lookups use [`fr_db::models::find_customer`], the alias-only port of `findCustomer`. The
/// new-id fallback creates through `get_or_create_customer`, which also accepts an original id
/// without an alias (a row an import left behind); the TypeScript would create a customer there.
pub(crate) async fn identify_customer(
    client: &mut fr_db::Client,
    project_id: &str,
    old_app_user_id: &str,
    new_app_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(fr_db::models::CustomerRow, bool, bool), SdkError> {
    let target = fr_db::models::find_customer(client, project_id, new_app_user_id).await?;
    let old = fr_db::models::find_customer(client, project_id, old_app_user_id).await?;

    if let Some(target) = target {
        let mut aliased = false;
        // The new id exists: switch to it. An anonymous old customer that has never been linked to
        // a named id merges in, unless the target already has an anonymous alias of its own.
        if let Some(old) = old.as_ref()
            && old.id != target.id
            && is_anonymous(old_app_user_id)
            && is_only_anonymous(client, old).await?
        {
            let target_aliases = fr_db::models::aliases_of(client, &target.id).await?;
            if !target_aliases.iter().any(|alias| is_anonymous(alias)) {
                fr_db::models::merge_customers(client, &old.id, &target.id, now).await?;
                aliased = true;
            }
        }
        let customer = fr_db::models::find_customer(client, project_id, new_app_user_id)
            .await?
            .unwrap_or(target);
        return Ok((customer, false, aliased));
    }

    if let Some(old) = old.as_ref()
        && is_anonymous(old_app_user_id)
        && is_only_anonymous(client, old).await?
    {
        // The new id becomes an alias of the anonymous customer: the purchases and attributes made
        // anonymously follow it. Only the call that inserted the alias reports 201 and the alias.
        let added =
            fr_db::models::insert_alias(client, project_id, new_app_user_id, &old.id, now).await?;
        let customer = fr_db::models::find_customer(client, project_id, new_app_user_id)
            .await?
            .unwrap_or_else(|| old.clone());
        return Ok((customer, true, added));
    }

    let (customer, created) =
        fr_db::models::get_or_create_customer(client, project_id, new_app_user_id, now).await?;
    Ok((customer, created, false))
}

/// `isOnlyAnonymous`: the customer has aliases and every one of them is an anonymous id.
pub(crate) async fn is_only_anonymous(
    client: &fr_db::Client,
    customer: &fr_db::models::CustomerRow,
) -> Result<bool, SdkError> {
    let aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    Ok(!aliases.is_empty() && aliases.iter().all(|alias| is_anonymous(alias)))
}

/// `await c.req.json().catch(() => ({}))`: invalid JSON and an empty body become `{}`; every other
/// JSON value stays as parsed (a JSON `null` then fails like the TypeScript property access).
pub(crate) fn parse_body(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or_else(|_| json!({}))
}

/// `String(b[key] ?? "")` then `userId()`: missing and null are empty, non-strings are converted the
/// way JavaScript's `String()` does, then the value is percent-decoded once and validated.
pub(crate) fn body_app_user_id(body: &Value, key: &str) -> Result<String, SdkError> {
    let value = match body {
        Value::Object(map) => map.get(key),
        // `null.app_user_id` throws in the TypeScript handler: a 500, not a 400.
        Value::Null => return Err(SdkError::NullBody),
        _ => None,
    };
    let raw = match value {
        None | Some(Value::Null) => String::new(),
        Some(value) => js_string(value),
    };
    decode_uri_component(&raw).and_then(validate_app_user_id)
}

/// JavaScript's `String(value)` for JSON scalars and arrays, which is what `String(b[k])` yields.
pub(crate) fn js_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => {
            if let Some(integer) = value.as_i64() {
                integer.to_string()
            } else if let Some(integer) = value.as_u64() {
                integer.to_string()
            } else {
                let number = value.as_f64().unwrap_or_default();
                if number.fract() == 0.0 && number.abs() < 1e21 {
                    format!("{number:.0}")
                } else {
                    number.to_string()
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyKind {
    Public,
    Secret,
}

pub(crate) struct Auth {
    pub(crate) project_id: String,
    pub(crate) kind: KeyKind,
    /// The app this request speaks for: the public key's own app, or (secret keys) the
    /// project's app for the `X-Platform` header, exactly like the TypeScript middleware's
    /// `c.set("app", auth.app ?? await appForPlatform(...))`. `None`: no app for that platform.
    pub(crate) app_id: Option<String>,
    /// That app's type (`test_store`, `app_store`, ...), which `POST /v1/receipts` chooses the
    /// store adapter with.
    pub(crate) app_type: Option<String>,
    /// `auth.subscriber.appUserId`: the app user id a subscriber token speaks for (its kind is
    /// `Public`, like the TypeScript's). [`sdk_auth::subscriber_gate`] already refused an expired
    /// token and any request naming another app user id before the handler runs.
    pub(crate) subscriber: Option<String>,
}

/// `resolveKey` from `apps/server/src/services/auth.ts` with the middleware's answers: an unknown
/// subscriber-shaped key is 401 `7224` (the SDK signs in again), any other unknown key 401 `7225`.
pub(crate) async fn authorize(
    client: &fr_db::Client,
    headers: &HeaderMap,
) -> Result<Auth, SdkError> {
    let key = bearer(headers);
    match sdk_auth::resolve_key(client, key).await? {
        None if sdk_auth::is_subscriber_token(key) => Err(sdk_auth::unknown_token()),
        None => Err(SdkError::InvalidApiKey),
        Some(sdk_auth::ResolvedKey::Secret(row)) => {
            let app = app_for_platform(client, &row.project_id, headers).await?;
            Ok(Auth {
                app_id: app.as_ref().map(|app| app.id.clone()),
                app_type: app.map(|app| app.app_type),
                project_id: row.project_id,
                kind: KeyKind::Secret,
                subscriber: None,
            })
        }
        Some(sdk_auth::ResolvedKey::Public(row)) => Ok(Auth {
            project_id: row.project_id,
            kind: KeyKind::Public,
            app_id: Some(row.id),
            app_type: Some(row.app_type),
            subscriber: None,
        }),
        Some(sdk_auth::ResolvedKey::Subscriber(token)) => Ok(Auth {
            project_id: token.project_id,
            kind: KeyKind::Public,
            app_id: Some(token.app.id),
            app_type: Some(token.app.app_type),
            subscriber: Some(token.app_user_id),
        }),
    }
}

/// `appForPlatform` (`services/auth.ts`): for a secret key, the project's app for `X-Platform`.
/// The header is lowercased, the app types are tried in the same order, and the first app of
/// the project (oldest first) of that type wins.
async fn app_for_platform(
    client: &fr_db::Client,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Option<fr_db::catalog::AppRefRow>, SdkError> {
    const PLATFORM_APPS: &[(&str, &[&str])] = &[
        ("ios", &["app_store", "mac_app_store"]),
        ("macos", &["mac_app_store", "app_store"]),
        ("uikitformac", &["app_store"]),
        ("watchos", &["app_store"]),
        ("tvos", &["app_store"]),
        ("visionos", &["app_store"]),
        ("android", &["play_store"]),
        ("amazon", &["amazon"]),
        ("stripe", &["stripe"]),
        ("web", &["rc_billing", "stripe"]),
        ("roku", &["roku"]),
        ("paddle", &["paddle"]),
        ("galaxy", &["galaxy"]),
    ];
    let platform = header_str(headers, "x-platform")
        .unwrap_or_default()
        .to_lowercase();
    let Some((_, types)) = PLATFORM_APPS.iter().find(|(name, _)| *name == platform) else {
        return Ok(None);
    };
    let apps = fr_db::catalog::apps_for_project(client, project_id).await?;
    for app_type in *types {
        if let Some(app) = apps.iter().find(|app| app.app_type == *app_type) {
            return Ok(Some(app.clone()));
        }
    }
    Ok(None)
}

/// One request header as text, trimmed (`None` when absent or not ASCII).
pub(crate) fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

/// `Authorization: Bearer <key>`, stripped the way `errors.ts`'s middleware does it: the `Bearer`
/// prefix is optional and case-insensitive, and whitespace around the key is ignored.
pub(crate) fn bearer(headers: &HeaderMap) -> &str {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let value = raw.trim();
    match value.get(..6) {
        Some(prefix) if prefix.eq_ignore_ascii_case("bearer") => {
            let rest = &value[6..];
            let key = rest.trim_start();
            if key.len() == rest.len() {
                // "Bearer" with no whitespace after it is a key, not a prefix.
                value
            } else {
                key.trim_end()
            }
        }
        _ => value,
    }
}

/// The TypeScript `userId()` guard: non-empty, at most 100 UTF-16 units.
pub(crate) fn validate_app_user_id(app_user_id: String) -> Result<String, SdkError> {
    if app_user_id.is_empty() || app_user_id.encode_utf16().count() > 100 {
        return Err(SdkError::InvalidAppUserId);
    }
    Ok(app_user_id)
}

/// A path segment read like `userId(c.req.param("id"))`: axum already decoded once, this is the
/// second pass the TypeScript handler makes, then the 1-100 UTF-16 unit guard.
pub(crate) fn path_app_user_id(raw: &str) -> Result<String, SdkError> {
    decode_uri_component(raw).and_then(validate_app_user_id)
}

/// `POST /rcbilling/v1/hosted-checkout`: a Stripe Checkout for the package's web product, bought for
/// this app user id. The SDK shows `checkout_url` and closes it when the browser reaches
/// `success_url` or `cancel_url` (origin and path).
async fn hosted_checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    let now = state.now();
    let mut response = match hosted_checkout_answer(&state, &headers, &uri, &body, now).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    set_request_time(&mut response, now);
    response
}

async fn hosted_checkout_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let mut client = fr_db::connect(database_url).await?;
    let auth = authorize(&client, headers).await?;
    let body = parse_body(body);
    let app_user_id = body.get("app_user_id").map(js_string).unwrap_or_default();
    let app_user_id = decode_uri_component(&app_user_id)?;
    let app_user_id = validate_app_user_id(app_user_id)?;
    let offering_key = body
        .get("presented_offering_identifier")
        .and_then(Value::as_str);
    let offering = fr_db::web_checkout::offering_by_key(&client, &auth.project_id, offering_key)
        .await?
        .ok_or_else(|| {
            SdkError::InvalidPlatform("Web checkout needs the package and its offering.".to_owned())
        })?;
    let Some(package_id) = body.get("package_id").and_then(Value::as_str) else {
        return Err(SdkError::InvalidPlatform(
            "Web checkout needs the package and its offering.".to_owned(),
        ));
    };
    let mut stripe_app = None;
    for app in crate::web::stripe_apps(&client, &auth.project_id)
        .await
        .map_err(|error| SdkError::Internal(error.message))?
    {
        let packages =
            fr_db::web_checkout::web_packages(&client, &auth.project_id, &app.id, &offering.id)
                .await?;
        if packages
            .iter()
            .any(|package| package.package.lookup_key == package_id)
        {
            stripe_app = Some(app);
            break;
        }
    }
    let Some(stripe_app) = stripe_app else {
        return Err(SdkError::InvalidPlatform(
            "This package has no web product, so it cannot be bought on the web.".to_owned(),
        ));
    };
    let domain = crate::web::domain_of(&client, &auth.project_id, now)
        .await
        .map_err(|error| SdkError::Internal(error.message))?;
    let pay_base = crate::web::pay_base_of(
        state.pay_url(),
        &crate::offerings::request_origin(headers, uri),
    );
    let root = format!("{pay_base}/{}/_", domain.slug);
    let input = crate::web_checkout::StartInput {
        app: stripe_app,
        offering,
        package_key: package_id.to_owned(),
        source_type: "sdk".to_owned(),
        source_id: None,
        discount_id: None,
        app_user_id: Some(app_user_id),
        visitor_id: None,
        email: None,
        code: None,
        funnel_session_id: None,
        attributes: serde_json::Map::new(),
        page_url: root.clone(),
        success_url: None,
        cancel_url: Some(format!("{root}/cancel")),
    };
    match crate::web_checkout::start_checkout(state, &mut client, input).await {
        Ok(started) => Ok(json!({
            "operation_session_id": started.checkout.id,
            "checkout_url": started.url,
            "success_url": format!("{root}/success"),
            "cancel_url": format!("{root}/cancel"),
        })),
        Err(crate::web_checkout::WebFailure::Checkout(error)) => {
            if error.status >= 500 {
                Err(SdkError::StoreProblem(error.message))
            } else {
                Err(SdkError::InvalidPlatform(error.message))
            }
        }
        Err(crate::web_checkout::WebFailure::Internal(message)) => Err(SdkError::Internal(message)),
    }
}

/// `POST /v1/subscribers/redeem_purchase`: the redemption link's token attaches an anonymous web
/// purchase to this app user. 7849 invalid token, 7852 redeemed by someone else, 7853 expired (a new
/// link is emailed).
async fn redeem_purchase(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    let now = state.now();
    let mut response = match redeem_purchase_answer(&state, &headers, &uri, &body, now).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    set_request_time(&mut response, now);
    response
}

async fn redeem_purchase_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<CustomerInfoJson, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let mut client = fr_db::connect(database_url).await?;
    let auth = authorize(&client, headers).await?;
    let body = parse_body(body);
    let app_user_id = body.get("app_user_id").map(js_string).unwrap_or_default();
    let app_user_id = decode_uri_component(&app_user_id)?;
    let app_user_id = validate_app_user_id(app_user_id)?;
    let token = body
        .get("redemption_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let pay_base = crate::web_checkout::mail_pay_base(
        state,
        Some(&crate::offerings::request_origin(headers, uri)),
    )
    .unwrap_or_else(|| crate::web::pay_base_of(None, "http://localhost"));
    let owner = crate::web_checkout::redeem_web_purchase(
        state,
        &mut client,
        &auth.project_id,
        &app_user_id,
        &token,
        header_str(headers, "x-platform"),
        &pay_base,
    )
    .await
    .map_err(|error| match error {
        crate::web_checkout::RedeemError::InvalidToken => {
            SdkError::WebRedemption(crate::error::WebRedemptionError::Invalid)
        }
        crate::web_checkout::RedeemError::Expired(email) => {
            SdkError::WebRedemption(crate::error::WebRedemptionError::Expired(email))
        }
        crate::web_checkout::RedeemError::AlreadyRedeemed => {
            SdkError::WebRedemption(crate::error::WebRedemptionError::AlreadyRedeemed)
        }
        crate::web_checkout::RedeemError::Busy => SdkError::StoreProblem(
            "The purchase is being redeemed. Try again in a moment.".to_owned(),
        ),
        crate::web_checkout::RedeemError::Internal(message) => SdkError::Internal(message),
    })?;
    fr_db::models::touch_customer(&client, &owner.id, now).await?;
    let (domain_state, entitlement_map) = customer_state(&client, &auth.project_id, &owner).await?;
    Ok(build_customer_info(
        &domain_state,
        &entitlement_map,
        now,
        CustomerInfoOptions {
            include_attributes: auth.kind == KeyKind::Secret,
        },
    ))
}

/// `subRowToDomain` in `apps/server/src/repo/customers.ts` (the mapping lives in `fr-db` so the
/// audience scans and the SDK share it).
pub(crate) fn subscription_from_row(
    row: &fr_db::models::SubscriptionRow,
) -> Result<Subscription, SdkError> {
    fr_db::models::subscription_to_domain(row).map_err(unrepresentable_domain)
}

/// `nonSubRowToDomain` in `apps/server/src/repo/customers.ts`.
pub(crate) fn non_subscription_from_row(
    row: &fr_db::models::NonSubscriptionRow,
) -> Result<NonSubscription, SdkError> {
    fr_db::models::non_subscription_to_domain(row).map_err(unrepresentable_domain)
}

fn unrepresentable_domain(error: fr_db::models::Unrepresentable) -> SdkError {
    SdkError::Unrepresentable {
        table: error.table,
        column: error.column,
        value: error.value,
    }
}

/// Every SDK response carries the server time in epoch milliseconds (`x-revenuecat-request-time`).
pub(crate) fn set_request_time(response: &mut Response, now: DateTime<Utc>) {
    if let Ok(value) = HeaderValue::from_str(&now.timestamp_millis().to_string()) {
        response
            .headers_mut()
            .insert("x-revenuecat-request-time", value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorization(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn reads_the_bearer_key_like_the_typescript_middleware() {
        assert_eq!(bearer(&authorization("Bearer appl_key")), "appl_key");
        assert_eq!(bearer(&authorization("bearer   appl_key")), "appl_key");
        assert_eq!(bearer(&authorization("appl_key")), "appl_key");
        assert_eq!(bearer(&authorization("Bearer")), "Bearer");
        assert_eq!(bearer(&HeaderMap::new()), "");
    }

    #[test]
    fn rejects_app_user_ids_the_typescript_route_rejects() {
        assert!(validate_app_user_id(String::new()).is_err());
        assert!(validate_app_user_id("a".repeat(100)).is_ok());
        assert!(validate_app_user_id("a".repeat(101)).is_err());
        // UTF-16 units, like JavaScript's String.length.
        assert!(validate_app_user_id("😀".repeat(50)).is_ok());
        assert!(validate_app_user_id("😀".repeat(51)).is_err());
    }

    #[test]
    fn reads_body_app_user_ids_like_string_coercion_then_user_id() {
        assert_eq!(
            body_app_user_id(&json!({ "app_user_id": "a%20b" }), "app_user_id").unwrap(),
            "a b"
        );
        // `String(123)` is "123"; `String(null ?? "")` is "".
        assert_eq!(
            body_app_user_id(&json!({ "app_user_id": 123 }), "app_user_id").unwrap(),
            "123"
        );
        assert_eq!(
            body_app_user_id(&json!({ "app_user_id": 1.5 }), "app_user_id").unwrap(),
            "1.5"
        );
        assert_eq!(
            body_app_user_id(&json!({ "app_user_id": true }), "app_user_id").unwrap(),
            "true"
        );
        assert!(matches!(
            body_app_user_id(&json!({ "app_user_id": null }), "app_user_id"),
            Err(SdkError::InvalidAppUserId)
        ));
        assert!(matches!(
            body_app_user_id(&json!({}), "app_user_id"),
            Err(SdkError::InvalidAppUserId)
        ));
        // A malformed escape is the 500 URIError, not a 400.
        assert!(matches!(
            body_app_user_id(&json!({ "app_user_id": "100%" }), "app_user_id"),
            Err(SdkError::MalformedAppUserId)
        ));
        // A JSON null body throws on property access in the TypeScript route.
        assert!(matches!(
            body_app_user_id(&Value::Null, "app_user_id"),
            Err(SdkError::NullBody)
        ));
    }

    #[test]
    fn parse_body_falls_back_to_an_empty_object_like_the_typescript_catch() {
        assert_eq!(parse_body(b""), json!({}));
        assert_eq!(parse_body(b"{"), json!({}));
        assert_eq!(parse_body(br#"{"k":1}"#), json!({ "k": 1 }));
        assert_eq!(parse_body(b"null"), Value::Null);
    }

    #[test]
    fn js_string_matches_javascript_for_the_json_shapes_a_body_can_hold() {
        assert_eq!(js_string(&json!("x")), "x");
        assert_eq!(js_string(&json!(1.0)), "1");
        assert_eq!(js_string(&json!(-2)), "-2");
        assert_eq!(js_string(&json!([1, null, 2])), "1,,2");
        assert_eq!(js_string(&json!({ "a": 1 })), "[object Object]");
    }
}
