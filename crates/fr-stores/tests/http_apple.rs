//! The App Store Connect JWT cache: one signature per nineteen minutes, shared between clients,
//! and dropped on invalidate. The signer is counted; no network is touched.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Utc};
use fr_stores::apple::{
    AppStoreServerApi, AppleCredentials, AppleRequest, AppleResponse, AppleTransport, Es256Signer,
    P256Signer,
};
use fr_stores::http::{AppleTokenCache, AppleTokenSource};
use support::apple::{BUNDLE, T0, make_p8};

fn now(offset_seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + offset_seconds * 1000).expect("a valid date")
}

fn credentials() -> AppleCredentials {
    AppleCredentials {
        key_id: "KEY123".to_owned(),
        issuer_id: "issuer-1".to_owned(),
        private_key: make_p8(),
        bundle_id: BUNDLE.to_owned(),
    }
}

/// Counts how often the real P-256 signer ran.
struct CountingSigner {
    calls: Arc<AtomicUsize>,
}

impl CountingSigner {
    fn new() -> Self {
        Self {
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Es256Signer for CountingSigner {
    fn sign_es256(&self, private_key_pem: &str, message: &[u8]) -> Result<Vec<u8>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        P256Signer.sign_es256(private_key_pem, message)
    }
}

/// The cache tests never send a request; a transport is still required by the client type.
struct NoTransport;

impl AppleTransport for NoTransport {
    async fn send(&self, _request: AppleRequest) -> Result<AppleResponse, String> {
        Err("the token cache test does not use the network".to_owned())
    }
}

#[test]
fn a_jwt_is_signed_once_and_served_for_nineteen_minutes() {
    let credentials = credentials();
    let signer = CountingSigner::new();
    let calls = Arc::clone(&signer.calls);
    let source = AppleTokenSource::new(signer);

    let first = source.token(&credentials, now(0)).expect("a token");
    let second = source.token(&credentials, now(60)).expect("a token");
    assert_eq!(first, second, "the same cached JWT");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "one ES256 signature for two reads"
    );
    assert_eq!(
        source.cache().get(&credentials, now(0)).as_deref(),
        Some(first.as_str())
    );

    // The token lives 20 minutes; the last minute is never served.
    assert_eq!(
        source.token(&credentials, now(1139)).expect("a token"),
        first
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let refreshed = source.token(&credentials, now(1140)).expect("a token");
    assert_ne!(refreshed, first);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn the_server_api_client_can_share_the_cache() {
    let credentials = credentials();
    let cache = AppleTokenCache::new();
    let first_signer = CountingSigner::new();
    let first_calls = Arc::clone(&first_signer.calls);
    let api = AppStoreServerApi::new(credentials.clone(), NoTransport)
        .with_signer(first_signer)
        .with_token_cache(cache.clone());

    let first = api.token(now(0)).expect("a token");
    assert_eq!(api.token(now(60)).expect("a token"), first);
    assert_eq!(first_calls.load(Ordering::SeqCst), 1);

    // A second client for the same key picks up the shared token without signing.
    let second_signer = CountingSigner::new();
    let second_calls = Arc::clone(&second_signer.calls);
    let second_api = AppStoreServerApi::new(credentials.clone(), NoTransport)
        .with_signer(second_signer)
        .with_token_cache(cache);
    assert_eq!(second_api.token(now(120)).expect("a token"), first);
    assert_eq!(second_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn invalidate_drops_the_cached_jwt() {
    let credentials = credentials();
    let signer = CountingSigner::new();
    let calls = Arc::clone(&signer.calls);
    let source = AppleTokenSource::new(signer);
    let first = source.token(&credentials, now(0)).expect("a token");
    source.invalidate(&credentials);
    let second = source.token(&credentials, now(0)).expect("a token");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // Same second, same claims: the re-signed token is byte-identical, but it was not cached.
    assert_eq!(second, first);
}

#[test]
fn another_key_never_reads_the_first_ones_token() {
    let first = credentials();
    let mut second = credentials();
    second.key_id = "KEY456".to_owned();
    let signer = CountingSigner::new();
    let calls = Arc::clone(&signer.calls);
    let source = AppleTokenSource::new(signer);
    let first_token = source.token(&first, now(0)).expect("a token");
    let second_token = source.token(&second, now(0)).expect("a token");
    assert_ne!(first_token, second_token);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "a new key id is a cache miss"
    );
}
