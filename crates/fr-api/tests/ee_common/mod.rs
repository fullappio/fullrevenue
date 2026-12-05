//! Shared fixtures for the enterprise HTTP suites (`sso.rs`, `scim.rs`).
//!
//! It opens a temp SQLite file with the generated schema and drives the router with
//! `tower::ServiceExt::oneshot`, exactly like the Worker adapter. The identity provider and DNS are
//! a recorded table behind [`fr_api::SsoTransport`]: no test touches the network.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use fr_api::{AppState, EeConfig};
use http::{HeaderMap, Method, Request, StatusCode};

use fr_test_support::TestDb as TestDatabase;
use rsa::pkcs1v15::SigningKey as RsaSigningKey;
use rsa::signature::{SignatureEncoding as _, Signer as _};
use rsa::traits::PublicKeyParts as _;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tower::ServiceExt;

pub const NOW_STR: &str = "2026-09-01T12:00:00Z";
pub const PUBLIC_URL: &str = "https://dash.example.com";
pub const ISSUER: &str = "https://login.idp.example.test";
pub const CLIENT_ID: &str = "fr-client";
pub const CLIENT_SECRET: &str = "s3cr3t value/with:chars";

/// A value unique to this test process, used to make SCIM codes distinct.
fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before the epoch")
        .as_nanos()
}

/// A migrated and seeded database, with its router built by `app`.
pub async fn database(seed: &str) -> (TestDatabase, String) {
    // The fixture applies `0001_ee.sql`, so the enterprise tables exist.
    let database = TestDatabase::start_enterprise(seed).await;
    let url = database.url();
    (database, url)
}

pub fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(NOW_STR)
        .expect("fixed clock")
        .with_timezone(&Utc)
}

pub fn state(url: &str, transport: Arc<FakeTransport>) -> AppState {
    state_at(url, transport, now())
}

/// State whose clock reads `clock` (the SCIM token `last_used_at` test moves it).
pub fn state_at(url: &str, transport: Arc<FakeTransport>, clock: DateTime<Utc>) -> AppState {
    AppState::new(Some(url.to_owned()), move || clock)
        .with_enterprise(Some(EeConfig::development()))
        .with_public_url(Some(PUBLIC_URL.to_owned()))
        // The e2e server's key: sealed values must be `v1:` like the TypeScript's.
        .with_encryption_key(Some(
            "ZTJlLWlkZW50aXR5LWtleS1mb3ItdGVzdHMtb25seSE=".to_owned(),
        ))
        .with_sso_transport(transport)
}

pub fn app(state: AppState) -> Router {
    fr_api::router_with_state(state)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

/// One request: headers as name/value pairs (`cookie`, `authorization`, `if-match`, …).
pub async fn call(
    router: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (StatusCode, Value, HeaderMap) {
    raw_call(
        router,
        method,
        path,
        headers,
        body.map(|body| serde_json::to_vec(body).expect("body serializes")),
    )
    .await
}

pub async fn raw_call(
    router: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> (StatusCode, Value, HeaderMap) {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(body)
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, parsed, headers)
}

pub async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    let headers: Vec<(&str, &str)> = cookie
        .map(|cookie| vec![("cookie", cookie)])
        .unwrap_or_default();
    let (status, body, _) = call(router, Method::GET, path, &headers, None).await;
    (status, body)
}

pub async fn post_scim(
    router: &Router,
    token: &str,
    path: &str,
    body: &Value,
) -> (StatusCode, Value, HeaderMap) {
    call(
        router,
        Method::POST,
        path,
        &[("authorization", &format!("Bearer {token}"))],
        Some(body),
    )
    .await
}

pub async fn scim_with_headers(
    router: &Router,
    token: &str,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (StatusCode, Value, HeaderMap) {
    let authorization = format!("Bearer {token}");
    let mut all: Vec<(&str, &str)> = vec![("authorization", authorization.as_str())];
    all.extend_from_slice(headers);
    call(router, method, path, &all, body).await
}

pub fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": status.is_server_error(),
    })
}

pub fn scim_error(status: u16, detail: &str, scim_type: Option<&str>) -> Value {
    let mut body = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
        "status": status.to_string(),
    });
    if let Some(scim_type) = scim_type {
        body["scimType"] = json!(scim_type);
    }
    body["detail"] = json!(detail);
    body
}

// ---- Fake identity provider and DNS ---------------------------------------------------------

#[derive(Debug, Clone)]
struct Authorization {
    nonce: String,
    challenge: String,
    redirect_uri: String,
    email: String,
}

#[derive(Debug, Default)]
struct Inner {
    discovery_methods: Option<Vec<String>>,
    /// Claims merged over the defaults for the next token exchange.
    next_claims: Option<Value>,
    /// Sign the next id_token with this other key (a signature that must be refused).
    next_key: Option<RsaPrivateKey>,
    authorizations: HashMap<String, Authorization>,
    token_calls: Vec<(Option<String>, HashMap<String, String>)>,
    dns: HashMap<String, Vec<String>>,
    calls: Vec<String>,
    jwks_hits: usize,
}

/// A recording transport: the identity provider's discovery/JWKS/token endpoints and the DoH
/// resolver, all answered from memory. Every request is kept for assertions.
#[derive(Debug, Clone)]
pub struct FakeTransport {
    inner: Arc<Mutex<Inner>>,
    key: Arc<RsaPrivateKey>,
}

impl FakeTransport {
    pub fn new() -> Self {
        let mut rng = rand::thread_rng();
        FakeTransport {
            inner: Arc::default(),
            key: Arc::new(RsaPrivateKey::new(&mut rng, 2048).expect("RSA key")),
        }
    }

    pub fn jwk(&self) -> Value {
        let public = RsaPublicKey::from(self.key.as_ref());
        json!({
            "kty": "RSA",
            "kid": "k1",
            "alg": "RS256",
            "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
            "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
        })
    }

    pub fn set_token_endpoint_methods(&self, methods: &[&str]) {
        self.inner.lock().unwrap().discovery_methods =
            Some(methods.iter().map(|method| (*method).to_owned()).collect());
    }

    pub fn set_next_claims(&self, claims: Value) {
        self.inner.lock().unwrap().next_claims = Some(claims);
    }

    pub fn sign_with_another_key(&self) {
        let mut rng = rand::thread_rng();
        self.inner.lock().unwrap().next_key =
            Some(RsaPrivateKey::new(&mut rng, 2048).expect("RSA key"));
    }

    pub fn set_dns(&self, name: &str, values: &[&str]) {
        self.inner.lock().unwrap().dns.insert(
            name.to_owned(),
            values.iter().map(|value| (*value).to_owned()).collect(),
        );
    }

    pub fn clear_dns(&self) {
        self.inner.lock().unwrap().dns.clear();
    }

    pub fn token_calls(&self) -> Vec<(Option<String>, HashMap<String, String>)> {
        self.inner.lock().unwrap().token_calls.clone()
    }

    pub fn calls(&self) -> Vec<String> {
        self.inner.lock().unwrap().calls.clone()
    }

    /// The IdP's side of an authorization request: remembers nonce and PKCE challenge, returns a
    /// code the token endpoint will accept.
    pub fn authorize(&self, location: &str, email: &str) -> Authorized {
        let url = url::Url::parse(location).expect("authorization URL");
        let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let code = format!("code_{}", unique_suffix());
        self.inner.lock().unwrap().authorizations.insert(
            code.clone(),
            Authorization {
                nonce: params.get("nonce").cloned().unwrap_or_default(),
                challenge: params.get("code_challenge").cloned().unwrap_or_default(),
                redirect_uri: params.get("redirect_uri").cloned().unwrap_or_default(),
                email: email.to_owned(),
            },
        );
        Authorized {
            code,
            state: params.get("state").cloned().unwrap_or_default(),
            redirect_uri: params.get("redirect_uri").cloned().unwrap_or_default(),
            params,
        }
    }

    fn token(&self, body: &str, inner: &mut Inner) -> String {
        let form: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect();
        let code = form.get("code").cloned().unwrap_or_default();
        let Some(authorization) = inner.authorizations.remove(&code) else {
            return json!({ "error": "invalid_grant" }).to_string();
        };
        if form
            .get("code_verifier")
            .map(|verifier| URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes())))
            != Some(authorization.challenge.clone())
        {
            return json!({ "error": "invalid_grant", "error_description": "PKCE" }).to_string();
        }
        if form.get("redirect_uri") != Some(&authorization.redirect_uri) {
            return json!({ "error": "invalid_grant" }).to_string();
        }
        let now = Utc::now().timestamp();
        let mut claims = json!({
            "iss": ISSUER,
            "aud": CLIENT_ID,
            "sub": "user-1",
            "iat": now,
            "exp": now + 300,
            "nonce": authorization.nonce,
            "email": authorization.email,
            "email_verified": true,
            "name": "Olivia Idp",
            "groups": ["Engineering"],
        });
        if let Some(extra) = inner.next_claims.take() {
            for (key, value) in extra.as_object().cloned().unwrap_or_default() {
                claims[key] = value;
            }
        }
        let key = inner
            .next_key
            .take()
            .unwrap_or_else(|| self.key.as_ref().clone());
        json!({
            "access_token": "at",
            "token_type": "Bearer",
            "id_token": sign_jwt(&key, &claims),
        })
        .to_string()
    }
}

pub struct Authorized {
    pub code: String,
    pub state: String,
    pub redirect_uri: String,
    pub params: HashMap<String, String>,
}

fn sign_jwt(key: &RsaPrivateKey, claims: &Value) -> String {
    let header = json!({ "alg": "RS256", "kid": "k1", "typ": "JWT" });
    let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).expect("header"));
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims"));
    let signing = RsaSigningKey::<Sha256>::new(key.clone());
    let signature = signing.sign(format!("{header}.{payload}").as_bytes());
    format!(
        "{header}.{payload}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    )
}

impl fr_api::SsoTransport for FakeTransport {
    fn send<'a>(&'a self, request: fr_ee::sso::http::HttpRequest) -> fr_api::SsoFuture<'a> {
        let this = self.clone();
        Box::pin(async move {
            let mut inner = this.inner.lock().unwrap();
            inner
                .calls
                .push(format!("{} {}", request.method.as_str(), request.url));
            if request
                .url
                .starts_with("https://cloudflare-dns.com/dns-query")
            {
                let url = url::Url::parse(&request.url).map_err(|error| error.to_string())?;
                let name = url
                    .query_pairs()
                    .find(|(key, _)| key == "name")
                    .map(|(_, value)| value.into_owned())
                    .unwrap_or_default();
                let answers: Vec<Value> = inner
                    .dns
                    .get(&name)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|data| json!({ "name": name, "type": 16, "TTL": 60, "data": format!("\"{data}\"") }))
                    .collect();
                return Ok(fr_ee::sso::http::HttpResponse::json(
                    200,
                    &json!({ "Status": 0, "Answer": answers }),
                ));
            }
            let discovery = format!("{ISSUER}/.well-known/openid-configuration");
            if request.url == discovery {
                let methods = inner.discovery_methods.clone().unwrap_or_else(|| {
                    vec!["client_secret_basic".into(), "client_secret_post".into()]
                });
                return Ok(fr_ee::sso::http::HttpResponse::json(
                    200,
                    &json!({
                        "issuer": ISSUER,
                        "authorization_endpoint": format!("{ISSUER}/authorize"),
                        "token_endpoint": format!("{ISSUER}/token"),
                        "jwks_uri": format!("{ISSUER}/jwks"),
                        "token_endpoint_auth_methods_supported": methods,
                    }),
                ));
            }
            if request.url == format!("{ISSUER}/jwks") {
                inner.jwks_hits += 1;
                return Ok(fr_ee::sso::http::HttpResponse::json(
                    200,
                    &json!({ "keys": [this.jwk()] }),
                ));
            }
            if request.url == format!("{ISSUER}/token")
                && request.method == fr_ee::sso::http::HttpMethod::Post
            {
                let authorization = request.header("authorization").map(str::to_owned);
                let form: HashMap<String, String> =
                    url::form_urlencoded::parse(request.body.as_deref().unwrap_or("").as_bytes())
                        .into_owned()
                        .collect();
                inner.token_calls.push((authorization, form.clone()));
                let body = this.token(request.body.as_deref().unwrap_or(""), &mut inner);
                let status = if body.contains("invalid_grant") {
                    400
                } else {
                    200
                };
                return Ok(fr_ee::sso::http::HttpResponse::new(status, body));
            }
            Err(format!(
                "unexpected request to the fake IdP: {}",
                request.url
            ))
        })
    }
}
