//! Shared fixtures for the SSO integration tests: a recording HTTP transport, a fake identity
//! provider and JWT/JWK builders for every algorithm the TypeScript accepts.
//!
//! No test touches the network: every request is answered from the table below, and every request
//! made is kept so a test can assert the exact discovery, token or DoH call.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::Signer as _;
use fr_ee::sso::http::{HttpRequest, HttpResponse, HttpTransport};
use fr_ee::sso::oidc::Jwk;
use rsa::RsaPrivateKey;
use rsa::pkcs1v15::SigningKey as RsaSigningKey;
use rsa::pss::SigningKey as PssSigningKey;
use rsa::signature::{RandomizedSigner as _, SignatureEncoding as _};
use rsa::traits::PublicKeyParts as _;
use serde_json::{Value, json};
use sha2::{Sha256, Sha384, Sha512};

pub const ISSUER: &str = "https://login.idp.example.test";
pub const CLIENT_ID: &str = "fr-client";
pub const CLIENT_SECRET: &str = "s3cr3t value/with:chars";
pub const NOW_SECS: i64 = 1_700_000_000;
pub const NOW_MS: i64 = NOW_SECS * 1000;

#[derive(Debug, Default)]
struct Inner {
    routes: HashMap<String, HttpResponse>,
    queues: HashMap<String, VecDeque<HttpResponse>>,
    calls: Vec<HttpRequest>,
}

/// An [`HttpTransport`] whose answers and recorded requests are shared with the test.
#[derive(Debug, Clone, Default)]
pub struct FakeTransport {
    inner: Arc<Mutex<Inner>>,
}

impl FakeTransport {
    pub fn route(&self, method: &str, url: &str, response: HttpResponse) {
        self.inner
            .lock()
            .unwrap()
            .routes
            .insert(format!("{method} {url}"), response);
    }

    /// Answers the next calls to `method url` from `responses`, in order, before falling back to
    /// the registered route.
    pub fn queue(&self, method: &str, url: &str, responses: Vec<HttpResponse>) {
        self.inner
            .lock()
            .unwrap()
            .queues
            .insert(format!("{method} {url}"), responses.into());
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.routes.clear();
        inner.queues.clear();
        inner.calls.clear();
    }

    pub fn calls(&self) -> Vec<HttpRequest> {
        self.inner.lock().unwrap().calls.clone()
    }

    /// How many requests went to `method url` (the cache tests count discovery and JWKS calls).
    pub fn count(&self, method: &str, url: &str) -> usize {
        let key = format!("{method} {url}");
        self.inner
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| format!("{} {}", call.method.as_str(), call.url) == key)
            .count()
    }
}

impl HttpTransport for FakeTransport {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, String>> + Send {
        let inner = self.inner.clone();
        async move {
            let key = format!("{} {}", request.method.as_str(), request.url);
            let mut inner = inner.lock().unwrap();
            inner.calls.push(request);
            if let Some(queue) = inner.queues.get_mut(&key)
                && let Some(response) = queue.pop_front()
            {
                return Ok(response);
            }
            inner
                .routes
                .get(&key)
                .cloned()
                .ok_or_else(|| format!("unexpected request: {key}"))
        }
    }
}

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Runs a future to completion on a no-op waker. Every future here is driven by the fake transport
/// and completes on the first poll; a pending future means a test would have hung, so it panics.
pub fn block_on<F: Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct Noop;
    impl Wake for Noop {
        fn wake(self: Arc<Self>) {}
    }
    let waker = Waker::from(Arc::new(Noop));
    let mut context = Context::from_waker(&waker);
    let mut future = Box::pin(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the test future is pending: only the fake transport drives it"),
    }
}

pub fn discovery_url() -> String {
    format!("{ISSUER}/.well-known/openid-configuration")
}

pub fn jwks_url() -> String {
    format!("{ISSUER}/jwks")
}

pub fn token_url() -> String {
    format!("{ISSUER}/token")
}

pub fn authorize_url() -> String {
    format!("{ISSUER}/authorize")
}

/// A discovery document; `methods` is `token_endpoint_auth_methods_supported`.
pub fn discovery_doc(methods: &[&str]) -> Value {
    json!({
        "issuer": ISSUER,
        "authorization_endpoint": authorize_url(),
        "token_endpoint": token_url(),
        "jwks_uri": jwks_url(),
        "token_endpoint_auth_methods_supported": methods,
    })
}

pub fn token_response(id_token: &str) -> HttpResponse {
    HttpResponse::json(
        200,
        &json!({ "access_token": "at", "token_type": "Bearer", "id_token": id_token }),
    )
}

pub fn jwks_response(keys: &[Jwk]) -> HttpResponse {
    HttpResponse::json(200, &json!({ "keys": keys }))
}

/// The claims the TypeScript test's fake provider issues.
pub fn id_claims(nonce: &str) -> Value {
    json!({
        "iss": ISSUER,
        "aud": CLIENT_ID,
        "sub": "user-1",
        "iat": NOW_SECS,
        "exp": NOW_SECS + 300,
        "nonce": nonce,
        "email": "olivia@acme.test",
        "email_verified": true,
        "name": "Olivia Idp",
        "groups": ["Engineering"],
    })
}

/// A lazily generated RSA key, shared by the tests to keep key generation out of their budgets.
pub fn rsa_key() -> RsaPrivateKey {
    use std::sync::OnceLock;
    static KEY: OnceLock<RsaPrivateKey> = OnceLock::new();
    KEY.get_or_init(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("RSA test key"))
        .clone()
}

/// A second RSA key, for "signed with another key" cases.
pub fn other_rsa_key() -> RsaPrivateKey {
    RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("RSA test key")
}

#[derive(Clone)]
pub enum TestKey {
    Rsa(RsaPrivateKey),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
    P521(p521::ecdsa::SigningKey),
    Ed25519(ed25519_dalek::SigningKey),
}

fn fixed_scalar(length: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    bytes[length - 1] = 1;
    bytes
}

impl TestKey {
    pub fn p256() -> Self {
        let bytes = fixed_scalar(32);
        Self::P256(
            p256::ecdsa::SigningKey::from_bytes(&p256::FieldBytes::clone_from_slice(&bytes))
                .expect("P-256 key"),
        )
    }

    pub fn p384() -> Self {
        let bytes = fixed_scalar(48);
        Self::P384(
            p384::ecdsa::SigningKey::from_bytes(&p384::FieldBytes::clone_from_slice(&bytes))
                .expect("P-384 key"),
        )
    }

    pub fn p521() -> Self {
        let bytes = fixed_scalar(66);
        Self::P521(
            p521::ecdsa::SigningKey::from_bytes(&p521::FieldBytes::clone_from_slice(&bytes))
                .expect("P-521 key"),
        )
    }

    pub fn ed25519() -> Self {
        Self::Ed25519(ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]))
    }

    /// The public half as a JWK, with the `kid` and `alg` the provider would publish.
    pub fn jwk(&self, kid: &str, alg: &str) -> Jwk {
        match self {
            Self::Rsa(private) => {
                let public = rsa::RsaPublicKey::from(private);
                Jwk {
                    kty: Some("RSA".to_owned()),
                    kid: Some(kid.to_owned()),
                    alg: Some(alg.to_owned()),
                    n: Some(b64url(&public.n().to_bytes_be())),
                    e: Some(b64url(&public.e().to_bytes_be())),
                    ..Jwk::default()
                }
            }
            Self::P256(key) => ec_jwk(kid, alg, "P-256", &key.verifying_key().to_sec1_bytes(), 32),
            Self::P384(key) => ec_jwk(kid, alg, "P-384", &key.verifying_key().to_sec1_bytes(), 48),
            Self::P521(key) => {
                let point = p521::ecdsa::VerifyingKey::from(key).to_encoded_point(false);
                ec_jwk(kid, alg, "P-521", point.as_bytes(), 66)
            }
            Self::Ed25519(key) => Jwk {
                kty: Some("OKP".to_owned()),
                kid: Some(kid.to_owned()),
                alg: Some(alg.to_owned()),
                crv: Some("Ed25519".to_owned()),
                x: Some(b64url(&key.verifying_key().to_bytes())),
                ..Jwk::default()
            },
        }
    }

    pub fn sign(&self, alg: &str, message: &[u8]) -> Vec<u8> {
        match self {
            Self::Rsa(private) => match alg {
                "RS256" => sign_rs::<Sha256>(private, message),
                "RS384" => sign_rs::<Sha384>(private, message),
                "RS512" => sign_rs::<Sha512>(private, message),
                "PS256" => sign_pss::<Sha256>(private, message),
                "PS384" => sign_pss::<Sha384>(private, message),
                "PS512" => sign_pss::<Sha512>(private, message),
                other => panic!("RSA cannot sign {other}"),
            },
            Self::P256(key) => {
                assert_eq!(alg, "ES256");
                p256::ecdsa::Signature::to_bytes(&key.sign(message))
                    .as_slice()
                    .to_vec()
            }
            Self::P384(key) => {
                assert_eq!(alg, "ES384");
                p384::ecdsa::Signature::to_bytes(&key.sign(message))
                    .as_slice()
                    .to_vec()
            }
            Self::P521(key) => {
                assert_eq!(alg, "ES512");
                // P-521's `Signer` needs its `getrandom` feature; the randomized signer does not.
                p521::ecdsa::Signature::to_bytes(
                    &key.sign_with_rng(&mut rand::thread_rng(), message),
                )
                .as_slice()
                .to_vec()
            }
            Self::Ed25519(key) => {
                assert_eq!(alg, "EdDSA");
                key.sign(message).to_bytes().to_vec()
            }
        }
    }
}

fn ec_jwk(kid: &str, alg: &str, curve: &str, sec1: &[u8], coordinate_length: usize) -> Jwk {
    assert_eq!(sec1.len(), 1 + 2 * coordinate_length);
    Jwk {
        kty: Some("EC".to_owned()),
        kid: Some(kid.to_owned()),
        alg: Some(alg.to_owned()),
        crv: Some(curve.to_owned()),
        x: Some(b64url(&sec1[1..1 + coordinate_length])),
        y: Some(b64url(&sec1[1 + coordinate_length..])),
        ..Jwk::default()
    }
}

fn sign_rs<D>(private: &RsaPrivateKey, message: &[u8]) -> Vec<u8>
where
    D: sha2::Digest + rsa::pkcs8::AssociatedOid,
{
    RsaSigningKey::<D>::new(private.clone())
        .sign(message)
        .to_vec()
}

fn sign_pss<D>(private: &RsaPrivateKey, message: &[u8]) -> Vec<u8>
where
    D: sha2::Digest + rsa::signature::digest::FixedOutputReset,
{
    PssSigningKey::<D>::new(private.clone())
        .sign_with_rng(&mut rand::thread_rng(), message)
        .to_vec()
}

/// Builds a compact JWS over `claims`.
pub fn sign_token(key: &TestKey, alg: &str, kid: &str, claims: &Value) -> String {
    let header = json!({ "alg": alg, "kid": kid, "typ": "JWT" });
    let header = b64url(&serde_json::to_vec(&header).unwrap());
    let payload = b64url(&serde_json::to_vec(claims).unwrap());
    let signing_input = format!("{header}.{payload}");
    let signature = key.sign(alg, signing_input.as_bytes());
    format!("{signing_input}.{}", b64url(&signature))
}

/// A discovery + JWKS pair with a fresh RSA key (`kid` k1, RS256) and the TS default auth methods.
pub fn fake_idp() -> (FakeTransport, TestKey) {
    fake_idp_with(&["client_secret_basic", "client_secret_post"])
}

pub fn fake_idp_with(methods: &[&str]) -> (FakeTransport, TestKey) {
    let key = TestKey::Rsa(rsa_key());
    let http = FakeTransport::default();
    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::json(200, &discovery_doc(methods)),
    );
    http.route("GET", &jwks_url(), jwks_response(&[key.jwk("k1", "RS256")]));
    (http, key)
}

/// A deterministic [`fr_ee::sso::oidc::RandomSource`] closure: byte 0, 1, 2, ...
pub fn sequential_random() -> impl FnMut(&mut [u8]) {
    let mut next = 0u8;
    move |bytes: &mut [u8]| {
        for byte in bytes {
            *byte = next;
            next = next.wrapping_add(1);
        }
    }
}
