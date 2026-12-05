//! OpenID Connect sign-in against a fake identity provider: discovery, JWKS, the token endpoint,
//! PKCE, state/nonce, every accepted signature algorithm and every refusal the TypeScript makes.
//! No network: every request is answered by [`support::FakeTransport`].

mod support;

use std::collections::HashMap;

use fr_ee::sso::http::HttpResponse;
use fr_ee::sso::oidc::{
    CACHE_MS, CallbackParams, Discovery, FinishRequest, Jwks, OidcCaches, OidcConfig, OidcError,
    StartRequest, StartedSignIn, basic_credential, callback_request, discover, finish,
    identity_from_claims, pkce_challenge, pkce_from_random, start, state_value, verify_id_token,
};
use fr_ee::sso::{FailCode, SsoIdentity};
use serde_json::{Value, json};
use support::*;

fn config() -> OidcConfig {
    OidcConfig {
        issuer: ISSUER.to_owned(),
        client_id: CLIENT_ID.to_owned(),
        scopes: None,
        groups_claim: Some("groups".to_owned()),
    }
}

fn config_with_issuer(issuer: &str) -> OidcConfig {
    OidcConfig {
        issuer: issuer.to_owned(),
        ..config()
    }
}

fn query(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .expect("URL")
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn begin(http: &FakeTransport, config: &OidcConfig, caches: &mut OidcCaches) -> StartedSignIn {
    let mut random = sequential_random();
    block_on(start(
        http,
        caches,
        StartRequest {
            base: "https://dash.example.com",
            connection_id: "ssoc_1",
            config,
            next: "/projects",
            login_hint: Some("olivia@acme.test"),
            strict: true,
            now_ms: NOW_MS,
        },
        &mut random,
    ))
    .expect("start")
}

fn complete(
    http: &FakeTransport,
    config: &OidcConfig,
    caches: &mut OidcCaches,
    started: &StartedSignIn,
    secret: Option<&str>,
) -> Result<SsoIdentity, OidcError> {
    block_on(finish(
        http,
        caches,
        FinishRequest {
            base: "https://dash.example.com",
            connection_id: "ssoc_1",
            config,
            client_secret: secret,
            code: "code_1",
            nonce: &started.nonce,
            verifier: &started.verifier,
            strict: true,
            now_ms: NOW_MS,
        },
    ))
}

fn route_token(http: &FakeTransport, key: &TestKey, alg: &str, kid: &str, claims: &Value) {
    http.route(
        "POST",
        &token_url(),
        token_response(&sign_token(key, alg, kid, claims)),
    );
}

fn identify(
    keys: &Jwks,
    token: &str,
    config: &OidcConfig,
    nonce: &str,
) -> Result<SsoIdentity, OidcError> {
    let verified = verify_id_token(token, keys, ISSUER, CLIENT_ID, NOW_SECS)?;
    identity_from_claims(&verified.claims, config, nonce)
}

fn raw_token(header: Value, payload: Value) -> String {
    format!(
        "{}.{}.{}",
        b64url(&serde_json::to_vec(&header).unwrap()),
        b64url(&serde_json::to_vec(&payload).unwrap()),
        b64url(b"signature")
    )
}

#[test]
fn signs_in_with_code_pkce_nonce_and_basic_auth() {
    let (http, key) = fake_idp();
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);

    assert!(started.url.starts_with(&format!("{}?", authorize_url())));
    let params = query(&started.url);
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["client_id"], CLIENT_ID);
    assert_eq!(
        params["redirect_uri"],
        "https://dash.example.com/sso/oidc/ssoc_1/callback"
    );
    assert_eq!(params["scope"], "openid email profile");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["code_challenge"], pkce_challenge(&started.verifier));
    assert_eq!(params["login_hint"], "olivia@acme.test");
    assert_eq!(params["state"], started.state);
    assert_eq!(params["nonce"], started.nonce);
    assert!(started.state.starts_with("st_"));
    assert_eq!(started.state.len(), 51);
    assert_eq!(started.nonce.len(), 48);
    assert_eq!(started.verifier.len(), 43);
    assert_eq!(started.return_to, "/projects");
    assert_eq!(started.expires_at_ms, NOW_MS + 10 * 60_000);

    route_token(&http, &key, "RS256", "k1", &id_claims(&started.nonce));
    let identity =
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).expect("sign in");
    assert_eq!(
        identity,
        SsoIdentity {
            email: "olivia@acme.test".to_owned(),
            name: Some("Olivia Idp".to_owned()),
            groups: vec!["Engineering".to_owned()],
        }
    );

    let calls = http.calls();
    let token_call = calls
        .iter()
        .find(|call| call.url == token_url())
        .expect("token request");
    assert_eq!(
        token_call.header("authorization"),
        Some(basic_credential(CLIENT_ID, CLIENT_SECRET).as_str())
    );
    let body = form(token_call.body.as_deref().expect("form body"));
    assert_eq!(body["grant_type"], "authorization_code");
    assert_eq!(body["code"], "code_1");
    assert_eq!(
        body["redirect_uri"],
        "https://dash.example.com/sso/oidc/ssoc_1/callback"
    );
    assert_eq!(body["code_verifier"], started.verifier);
    assert!(!body.contains_key("client_id"));
    assert!(!body.contains_key("client_secret"));

    // Discovery is cached for ten minutes: a second start does not fetch it again.
    let _second = begin(&http, &config, &mut caches);
    assert_eq!(http.count("GET", &discovery_url()), 1);
    assert_eq!(http.count("GET", &jwks_url()), 1);
}

#[test]
fn uses_client_secret_post_when_basic_is_not_listed() {
    let (http, key) = fake_idp_with(&["client_secret_post"]);
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);
    route_token(&http, &key, "RS256", "k1", &id_claims(&started.nonce));
    complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).expect("sign in");

    let token_call = http
        .calls()
        .into_iter()
        .find(|call| call.url == token_url())
        .expect("token request");
    assert_eq!(token_call.header("authorization"), None);
    let body = form(token_call.body.as_deref().expect("form body"));
    assert_eq!(body["client_id"], CLIENT_ID);
    assert_eq!(body["client_secret"], CLIENT_SECRET);
    assert_eq!(body["code_verifier"], started.verifier);
}

#[test]
fn omits_login_hint_when_there_is_none() {
    let (http, _) = fake_idp();
    let config = config();
    let mut random = sequential_random();
    let started = block_on(start(
        &http,
        &mut OidcCaches::new(),
        StartRequest {
            base: "https://dash.example.com",
            connection_id: "ssoc_1",
            config: &config,
            next: "/",
            login_hint: None,
            strict: true,
            now_ms: NOW_MS,
        },
        &mut random,
    ))
    .expect("start");
    assert!(!query(&started.url).contains_key("login_hint"));
}

#[test]
fn rejects_wrong_nonce_audience_issuer_expiry_and_azp() {
    let (http, key) = fake_idp();
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);

    let wrong_nonce = id_claims("not-the-nonce");
    let mut wrong_audience = id_claims(&started.nonce);
    wrong_audience["aud"] = json!("someone-else");
    let mut wrong_issuer = id_claims(&started.nonce);
    wrong_issuer["iss"] = json!("https://evil.example");
    let mut expired = id_claims(&started.nonce);
    expired["iat"] = json!(NOW_SECS - 3600);
    expired["exp"] = json!(NOW_SECS - 600);
    let mut wrong_azp = id_claims(&started.nonce);
    wrong_azp["aud"] = json!([CLIENT_ID, "other"]);
    wrong_azp["azp"] = json!("other");
    let mut unverified_email = id_claims(&started.nonce);
    unverified_email["email_verified"] = json!(false);
    let mut no_email = id_claims(&started.nonce);
    no_email.as_object_mut().unwrap().remove("email");

    let cases = [
        ("nonce", wrong_nonce, OidcError::NonceMismatch),
        ("aud", wrong_audience, OidcError::WrongAudience),
        ("iss", wrong_issuer, OidcError::WrongIssuer),
        ("exp", expired, OidcError::Expired),
        ("azp", wrong_azp, OidcError::WrongAzp),
        (
            "email_verified",
            unverified_email,
            OidcError::EmailNotVerified,
        ),
        ("email", no_email, OidcError::MissingEmail),
    ];
    for (label, claims, expected) in cases {
        route_token(&http, &key, "RS256", "k1", &claims);
        assert_eq!(
            complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
            Err(expected),
            "{label}"
        );
    }
    // A token that expired 59 seconds ago still passes the 60-second clock tolerance.
    let mut tolerated = id_claims(&started.nonce);
    tolerated["exp"] = json!(NOW_SECS - 59);
    route_token(&http, &key, "RS256", "k1", &tolerated);
    assert!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).is_ok(),
        "clock tolerance"
    );
}

#[test]
fn refuses_a_bad_signature_without_refetching_the_jwks() {
    let (http, _) = fake_idp();
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);
    let other = TestKey::Rsa(other_rsa_key());
    route_token(&http, &other, "RS256", "k1", &id_claims(&started.nonce));
    assert_eq!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
        Err(OidcError::InvalidSignature)
    );
    assert_eq!(http.count("GET", &jwks_url()), 1);
}

#[test]
fn refetches_a_rotated_jwks_once() {
    let (http, old) = fake_idp();
    let rotated = TestKey::Rsa(other_rsa_key());
    http.queue(
        "GET",
        &jwks_url(),
        vec![
            jwks_response(&[old.jwk("k1", "RS256")]),
            jwks_response(&[rotated.jwk("k2", "RS256")]),
        ],
    );
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);
    route_token(&http, &rotated, "RS256", "k2", &id_claims(&started.nonce));
    let identity =
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).expect("rotated key");
    assert_eq!(identity.email, "olivia@acme.test");
    assert_eq!(http.count("GET", &jwks_url()), 2);
}

#[test]
fn refuses_an_unknown_kid_after_the_fresh_fetch() {
    let (http, key) = fake_idp();
    http.queue(
        "GET",
        &jwks_url(),
        vec![
            jwks_response(&[key.jwk("k1", "RS256")]),
            jwks_response(&[key.jwk("k1", "RS256")]),
        ],
    );
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);
    route_token(&http, &key, "RS256", "missing", &id_claims(&started.nonce));
    assert_eq!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
        Err(OidcError::UnknownKey)
    );
    assert_eq!(http.count("GET", &jwks_url()), 2);
}

#[test]
fn accepts_every_algorithm_jose_accepts() {
    let rsa = TestKey::Rsa(rsa_key());
    let cases = [
        ("RS256", rsa.clone()),
        ("RS384", rsa.clone()),
        ("RS512", rsa.clone()),
        ("PS256", rsa.clone()),
        ("PS384", rsa.clone()),
        ("PS512", rsa.clone()),
        ("ES256", TestKey::p256()),
        ("ES384", TestKey::p384()),
        ("ES512", TestKey::p521()),
        ("EdDSA", TestKey::ed25519()),
    ];
    for (alg, key) in cases {
        let keys = Jwks {
            keys: vec![key.jwk("k1", alg)],
        };
        let token = sign_token(&key, alg, "k1", &id_claims("nonce-1"));
        let verified = verify_id_token(&token, &keys, ISSUER, CLIENT_ID, NOW_SECS)
            .unwrap_or_else(|error| panic!("{alg}: {error}"));
        assert_eq!(verified.header.alg, alg);
        let identity = identity_from_claims(&verified.claims, &config(), "nonce-1")
            .unwrap_or_else(|error| panic!("{alg}: {error}"));
        assert_eq!(identity.email, "olivia@acme.test", "{alg}");
    }
}

#[test]
fn rejects_malformed_and_unsupported_tokens() {
    let key = TestKey::Rsa(rsa_key());
    let keys = Jwks {
        keys: vec![key.jwk("k1", "RS256")],
    };
    let claims = id_claims("nonce-1");

    assert_eq!(
        verify_id_token("a.b", &keys, ISSUER, CLIENT_ID, NOW_SECS),
        Err(OidcError::MalformedToken)
    );
    assert_eq!(
        verify_id_token("a.b.c.d", &keys, ISSUER, CLIENT_ID, NOW_SECS),
        Err(OidcError::MalformedToken)
    );
    assert_eq!(
        verify_id_token(
            &raw_token(json!({"alg": "HS256", "kid": "k1"}), claims.clone()),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::UnsupportedAlgorithm("HS256".to_owned()))
    );
    let good = sign_token(&key, "RS256", "k1", &claims);
    let parts: Vec<&str> = good.split('.').collect();
    assert_eq!(
        verify_id_token(
            &format!("{}.{}.%%%", parts[0], parts[1]),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::MalformedToken)
    );

    // A valid RSA signature over a payload that is not JSON.
    let header = b64url(&serde_json::to_vec(&json!({"alg": "RS256", "kid": "k1"})).unwrap());
    let payload = b64url(b"not json");
    let signing_input = format!("{header}.{payload}");
    let signature = b64url(&key.sign("RS256", signing_input.as_bytes()));
    assert_eq!(
        verify_id_token(
            &format!("{signing_input}.{signature}"),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::MalformedToken)
    );

    let mut missing_exp = claims.clone();
    missing_exp.as_object_mut().unwrap().remove("exp");
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &missing_exp),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::MissingClaim("exp"))
    );
    let mut missing_iat = claims.clone();
    missing_iat.as_object_mut().unwrap().remove("iat");
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &missing_iat),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::MissingClaim("iat"))
    );
    let mut missing_sub = claims.clone();
    missing_sub.as_object_mut().unwrap().remove("sub");
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &missing_sub),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::MissingClaim("sub"))
    );
    let mut string_exp = claims.clone();
    string_exp["exp"] = json!("soon");
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &string_exp),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::InvalidClaim("exp"))
    );
    let mut future_nbf = claims.clone();
    future_nbf["nbf"] = json!(NOW_SECS + 120);
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &future_nbf),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::NotYetValid)
    );
    let mut numeric_sub = claims.clone();
    numeric_sub["sub"] = json!(42);
    assert_eq!(
        verify_id_token(
            &sign_token(&key, "RS256", "k1", &numeric_sub),
            &keys,
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::InvalidClaim("sub"))
    );
}

#[test]
fn audience_arrays_and_azp_follow_jose() {
    let key = TestKey::Rsa(rsa_key());
    let keys = Jwks {
        keys: vec![key.jwk("k1", "RS256")],
    };
    let config = config();

    let mut multiple = id_claims("nonce-1");
    multiple["aud"] = json!([CLIENT_ID, "other"]);
    multiple["azp"] = json!(CLIENT_ID);
    assert!(
        identify(
            &keys,
            &sign_token(&key, "RS256", "k1", &multiple),
            &config,
            "nonce-1"
        )
        .is_ok()
    );

    let mut one_of_many = id_claims("nonce-1");
    one_of_many["aud"] = json!([CLIENT_ID]);
    assert!(
        identify(
            &keys,
            &sign_token(&key, "RS256", "k1", &one_of_many),
            &config,
            "nonce-1"
        )
        .is_ok()
    );

    let mut no_azp = id_claims("nonce-1");
    no_azp["aud"] = json!([CLIENT_ID, "other"]);
    assert_eq!(
        identify(
            &keys,
            &sign_token(&key, "RS256", "k1", &no_azp),
            &config,
            "nonce-1"
        ),
        Err(OidcError::WrongAzp)
    );

    let mut matching_azp = id_claims("nonce-1");
    matching_azp["azp"] = json!(CLIENT_ID);
    assert!(
        identify(
            &keys,
            &sign_token(&key, "RS256", "k1", &matching_azp),
            &config,
            "nonce-1"
        )
        .is_ok()
    );
}

#[test]
fn identity_claims_cover_groups_names_and_email() {
    let key = TestKey::Rsa(rsa_key());
    let keys = Jwks {
        keys: vec![key.jwk("k1", "RS256")],
    };
    let config = config();

    let mut groups_string = id_claims("nonce-1");
    groups_string["groups"] = json!("Engineering");
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &groups_string),
        &config,
        "nonce-1",
    )
    .expect("groups as a string");
    assert_eq!(identity.groups, vec!["Engineering".to_owned()]);

    let mut custom_claim = id_claims("nonce-1");
    custom_claim["roles"] = json!(["admin", 3, "viewer"]);
    let mut custom_config = config.clone();
    custom_config.groups_claim = Some("roles".to_owned());
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &custom_claim),
        &custom_config,
        "nonce-1",
    )
    .expect("custom groups claim");
    assert_eq!(
        identity.groups,
        vec!["admin".to_owned(), "viewer".to_owned()]
    );

    // A groups claim naming a standard claim reads that claim, not only custom ones.
    let mut standard_claim = id_claims("nonce-1");
    standard_claim["email"] = json!("olivia@acme.test");
    let mut email_config = config.clone();
    email_config.groups_claim = Some("email".to_owned());
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &standard_claim),
        &email_config,
        "nonce-1",
    )
    .expect("standard claim");
    assert_eq!(identity.groups, vec!["olivia@acme.test".to_owned()]);

    let mut names = id_claims("nonce-1");
    names.as_object_mut().unwrap().remove("name");
    names["given_name"] = json!(" Olivia ");
    names["family_name"] = json!("Idp");
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &names),
        &config,
        "nonce-1",
    )
    .expect("names");
    assert_eq!(identity.name.as_deref(), Some("Olivia Idp"));

    let mut long_name = id_claims("nonce-1");
    long_name["name"] = json!("a".repeat(150));
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &long_name),
        &config,
        "nonce-1",
    )
    .expect("long name");
    assert_eq!(identity.name.unwrap().chars().count(), 100);

    let mut email = id_claims("nonce-1");
    email["email"] = json!("  Olivia@ACME.Test ");
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &email),
        &config,
        "nonce-1",
    )
    .expect("email");
    assert_eq!(identity.email, "olivia@acme.test");

    let mut unverified = id_claims("nonce-1");
    unverified["email_verified"] = json!("false");
    assert_eq!(
        identify(
            &keys,
            &sign_token(&key, "RS256", "k1", &unverified),
            &config,
            "nonce-1"
        ),
        Err(OidcError::EmailNotVerified)
    );
    let mut no_name = id_claims("nonce-1");
    no_name.as_object_mut().unwrap().remove("name");
    let identity = identify(
        &keys,
        &sign_token(&key, "RS256", "k1", &no_name),
        &config,
        "nonce-1",
    )
    .expect("no name");
    assert_eq!(identity.name, None);
}

#[test]
fn discovery_validates_the_document_and_its_endpoints() {
    let (http, _) = fake_idp();
    let mut caches = OidcCaches::new();

    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::json(200, &json!({ "issuer": ISSUER })),
    );
    assert_eq!(
        block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)),
        Err(OidcError::DiscoveryIncomplete)
    );

    let mut other_issuer = discovery_doc(&[]);
    other_issuer["issuer"] = json!("https://evil.example");
    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::json(200, &other_issuer),
    );
    assert_eq!(
        block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)),
        Err(OidcError::DiscoveryIssuerMismatch(
            "https://evil.example".to_owned()
        ))
    );

    let mut private_jwks = discovery_doc(&[]);
    private_jwks["jwks_uri"] = json!("https://10.0.0.1/jwks");
    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::json(200, &private_jwks),
    );
    assert_eq!(
        block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)),
        Err(OidcError::EndpointNotAllowed(
            "points at a private network address"
        ))
    );

    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::json(200, &discovery_doc(&[])),
    );
    assert!(block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)).is_ok());

    http.route(
        "GET",
        &discovery_url(),
        HttpResponse::new(500, b"oops".to_vec()),
    );
    caches = OidcCaches::new();
    assert_eq!(
        block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)),
        Err(OidcError::DiscoveryStatus(500))
    );

    http.route("GET", &discovery_url(), HttpResponse::new(302, Vec::new()));
    assert_eq!(
        block_on(discover(&http, &mut caches, ISSUER, true, NOW_MS)),
        Err(OidcError::Redirected(302))
    );
}

#[test]
fn discovery_cache_expires_and_trailing_slashes_are_trimmed() {
    let (http, _) = fake_idp();
    let mut caches = OidcCaches::new();
    let with_slash = format!("{ISSUER}/");
    let discovery = block_on(discover(&http, &mut caches, &with_slash, true, NOW_MS)).unwrap();
    assert_eq!(discovery.issuer, ISSUER);
    assert_eq!(http.calls()[0].url, discovery_url());
    block_on(discover(
        &http,
        &mut caches,
        &with_slash,
        true,
        NOW_MS + CACHE_MS - 1,
    ))
    .unwrap();
    assert_eq!(http.count("GET", &discovery_url()), 1);
    block_on(discover(
        &http,
        &mut caches,
        &with_slash,
        true,
        NOW_MS + CACHE_MS,
    ))
    .unwrap();
    assert_eq!(http.count("GET", &discovery_url()), 2);
}

#[test]
fn discovery_transport_failures_name_the_host_only() {
    let http = FakeTransport::default();
    let error = block_on(discover(
        &http,
        &mut OidcCaches::new(),
        ISSUER,
        true,
        NOW_MS,
    ))
    .unwrap_err();
    match error {
        OidcError::Unreachable { host, message } => {
            assert_eq!(host, "login.idp.example.test");
            assert!(message.contains("unexpected request"));
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn the_outbound_guard_refuses_bad_issuers() {
    let (http, _) = fake_idp();
    for (issuer, problem) in [
        ("http://login.idp.example.test", "must be an https URL"),
        ("https://10.0.0.5", "points at a private network address"),
        (
            "https://169.254.169.254/latest",
            "points at an address the server must not call",
        ),
    ] {
        let config = config_with_issuer(issuer);
        let mut random = sequential_random();
        let error = block_on(start(
            &http,
            &mut OidcCaches::new(),
            StartRequest {
                base: "https://dash.example.com",
                connection_id: "ssoc_1",
                config: &config,
                next: "/",
                login_hint: None,
                strict: true,
                now_ms: NOW_MS,
            },
            &mut random,
        ))
        .unwrap_err();
        assert_eq!(error, OidcError::UrlNotAllowed(problem), "{issuer}");
    }
}

#[test]
fn token_endpoint_failures_are_explained_without_secrets() {
    let (http, key) = fake_idp();
    let config = config();
    let mut caches = OidcCaches::new();
    let started = begin(&http, &config, &mut caches);

    http.route(
        "POST",
        &token_url(),
        HttpResponse::json(400, &json!({ "error": "invalid_grant" })),
    );
    let error = complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).unwrap_err();
    assert_eq!(
        error,
        OidcError::TokenStatus {
            status: 400,
            detail: " (invalid_grant)".to_owned(),
        }
    );
    assert_eq!(
        error.to_string(),
        "The token endpoint answered 400 (invalid_grant)."
    );

    http.route(
        "POST",
        &token_url(),
        HttpResponse::json(200, &json!({ "access_token": "at" })),
    );
    assert_eq!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
        Err(OidcError::NoIdToken)
    );

    http.route(
        "POST",
        &token_url(),
        HttpResponse::new(200, b"not json".to_vec()),
    );
    assert_eq!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
        Err(OidcError::NoIdToken)
    );

    http.route("POST", &token_url(), HttpResponse::new(302, Vec::new()));
    assert_eq!(
        complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)),
        Err(OidcError::Redirected(302))
    );

    // A valid answer with a signed token, to be sure the route table is still wired correctly.
    route_token(&http, &key, "RS256", "k1", &id_claims(&started.nonce));
    assert!(complete(&http, &config, &mut caches, &started, Some(CLIENT_SECRET)).is_ok());
}

#[test]
fn pkce_and_state_helpers_are_deterministic() {
    let mut random = sequential_random();
    let pkce = pkce_from_random(&mut random);
    assert_eq!(pkce.verifier.len(), 43);
    assert!(
        pkce.verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(pkce.challenge, pkce_challenge(&pkce.verifier));

    let value = state_value("n", "v");
    assert_eq!(value, r#"{"nonce":"n","verifier":"v"}"#);

    let row = fr_ee::sso::oidc::SsoRequestRow {
        id: "st_1".to_owned(),
        connection_id: "ssoc_1".to_owned(),
        value,
        return_to: Some("/projects".to_owned()),
        expires_at_ms: NOW_MS,
    };
    let params = CallbackParams {
        state: Some("st_1".to_owned()),
        code: Some("code_1".to_owned()),
        error: None,
    };
    assert_eq!(
        callback_request(&params, false, Some(row.clone()), "ssoc_1", NOW_MS),
        Err(FailCode::OtherBrowser)
    );
    assert_eq!(
        callback_request(&params, true, Some(row), "ssoc_1", NOW_MS),
        Err(FailCode::Failed),
        "a row expiring exactly now is refused"
    );
}

#[test]
fn ids_tokens_without_a_matching_key_are_refused() {
    let key = TestKey::Rsa(rsa_key());
    let token = sign_token(&key, "RS256", "k1", &id_claims("n"));
    assert_eq!(
        verify_id_token(&token, &Jwks::default(), ISSUER, CLIENT_ID, NOW_SECS),
        Err(OidcError::UnknownKey)
    );
    // A key of the wrong type for the algorithm is "no matching key", not a bad signature.
    let ec = TestKey::p256();
    assert_eq!(
        verify_id_token(
            &token,
            &Jwks {
                keys: vec![ec.jwk("k1", "ES256")]
            },
            ISSUER,
            CLIENT_ID,
            NOW_SECS
        ),
        Err(OidcError::UnknownKey)
    );
}

#[test]
fn discovery_type_is_serializable_for_caching_adapters() {
    let discovery = Discovery {
        issuer: ISSUER.to_owned(),
        authorization_endpoint: authorize_url(),
        token_endpoint: token_url(),
        jwks_uri: jwks_url(),
        token_endpoint_auth_methods_supported: Some(vec!["client_secret_basic".to_owned()]),
    };
    let json = serde_json::to_value(&discovery).unwrap();
    assert_eq!(json["issuer"], ISSUER);
    assert_eq!(json["jwks_uri"], jwks_url());
}
