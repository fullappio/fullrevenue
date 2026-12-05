//! Opening and sealing `apps.secrets`: the `withStoreSecrets`, `withStoreSecretsOrNone`,
//! `sealStoreSecrets` and `takeStoreSecrets` ports of `apps/server/src/services/store-secrets.ts`.
//!
//! Every store's secrets live sealed in `apps.secrets` (AES-256-GCM, `fr-secrets`), never in
//! `apps.credentials` and never in an API answer. `apps.secret_hints` holds what the dashboard may
//! show: that a secret is set, for a Stripe key its mode, kind and last four (`rk_test_…abcd`), for a
//! Play service account its `client_email`. Identifiers that are not secret (key ids, issuer ids,
//! bundle ids, Pub/Sub audience) stay in `apps.credentials`.
//!
//! The three behaviours copied from the TypeScript, which differ deliberately:
//!
//! - [`with_store_secrets`] throws when a non-empty `apps.secrets` cannot be opened. A store route
//!   that cannot read its key answers 500, never a 4xx (receipts must make the store retry).
//! - [`with_store_secrets_or_none`] is for notifications, which must keep flowing: the app comes back
//!   as if no secret were saved (the ids that belong to the unopened keys are dropped too, so the app
//!   reads as "no key", not "incomplete key") and the app id is logged, never a value.
//! - [`seal_store_secrets`] refuses a save (422 `store_error`) when a field the dashboard says is
//!   saved cannot be opened and the same save does not enter or clear it: a key rotation must never
//!   drop credentials silently.
//!
//! A stored value this server cannot open is otherwise treated as empty, exactly like the
//! TypeScript's `unseal(...).catch(() => ({}))` in `mergeSecrets`.

use std::collections::BTreeMap;

use fr_secrets::{
    SecretError, SecretKey, SecretMap, SecretUpdate, seal_secrets, secret_text,
    store_secret_fields, store_secret_hint, unseal,
};
use serde_json::{Map, Value};

use crate::AppState;
use crate::v2::V2Error;

/// Identifiers that are only meaningful with their sealed key: dropped in memory when the key cannot
/// be opened (`KEY_IDS` in `services/store-secrets.ts`).
const APPLE_KEY_IDS: &[&str] = &[
    "subscription_key_id",
    "subscription_key_issuer",
    "key_id",
    "issuer_id",
    "app_store_connect_api_key_id",
    "app_store_connect_api_key_issuer",
];

/// The key ids of each store type, dropped by [`with_store_secrets_or_none`].
fn key_ids(app_type: &str) -> &'static [&'static str] {
    match app_type {
        "app_store" | "mac_app_store" => APPLE_KEY_IDS,
        "galaxy" => &["galaxy_service_account_id"],
        _ => &[],
    }
}

/// The app fields the secret helpers read and replace. Implemented by the two `apps` rows the API
/// loads: [`fr_db::notifications::NotificationAppRow`] (store notifications) and
/// [`fr_db::catalog_v2::AppCatalogRow`] (the dashboard's app shapes).
pub(crate) trait SecretApp: Sized {
    fn app_id(&self) -> &str;
    fn app_type(&self) -> &str;
    fn credentials(&self) -> &Value;
    /// `apps.secrets`, the sealed JSON map. Never leaves the server.
    fn sealed(&self) -> Option<&str>;
    fn secret_hints(&self) -> &Value;
    /// The same row with the opened values merged into `credentials` and, for
    /// [`with_store_secrets_or_none`], the hints that no longer describe a readable value.
    fn with_opened(self, credentials: Value, secret_hints: Value) -> Self;
}

impl SecretApp for fr_db::notifications::NotificationAppRow {
    fn app_id(&self) -> &str {
        &self.id
    }

    fn app_type(&self) -> &str {
        &self.app_type
    }

    fn credentials(&self) -> &Value {
        &self.credentials
    }

    fn sealed(&self) -> Option<&str> {
        self.secrets.as_deref()
    }

    fn secret_hints(&self) -> &Value {
        &self.secret_hints
    }

    fn with_opened(mut self, credentials: Value, secret_hints: Value) -> Self {
        self.credentials = credentials;
        self.secret_hints = secret_hints;
        self
    }
}

impl SecretApp for fr_db::catalog_v2::AppCatalogRow {
    fn app_id(&self) -> &str {
        &self.id
    }

    fn app_type(&self) -> &str {
        &self.app_type
    }

    fn credentials(&self) -> &Value {
        &self.credentials
    }

    fn sealed(&self) -> Option<&str> {
        self.secrets.as_deref()
    }

    fn secret_hints(&self) -> &Value {
        &self.secret_hints
    }

    fn with_opened(mut self, credentials: Value, secret_hints: Value) -> Self {
        self.credentials = credentials;
        self.secret_hints = secret_hints;
        self
    }
}

/// The opened secrets of an app, or why they could not be opened, resolved from this deployment's
/// key ring. `Ok(None)` is the TypeScript's unchanged app: an app with no secret fields or no sealed
/// value.
fn open(state: &AppState, app: &impl SecretApp) -> Result<Option<SecretMap>, SecretError> {
    if store_secret_fields(app.app_type()).is_empty() {
        return Ok(None);
    }
    let Some(sealed) = app.sealed().filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let key = state.store_secret_key()?;
    unseal(Some(sealed), key.as_ref()).map(Some)
}

/// [`with_store_secrets`] that hands the app back on failure, so the tolerant caller can keep it.
fn open_app<A: SecretApp>(state: &AppState, app: A) -> Result<A, (A, SecretError)> {
    let Some(opened) = (match open(state, &app) {
        Ok(opened) => opened,
        Err(error) => return Err((app, error)),
    }) else {
        return Ok(app);
    };
    let mut opened = opened;
    let mut credentials = app.credentials().as_object().cloned().unwrap_or_default();
    // The TypeScript always destructures the Connect account id out of the opened map.
    let account = opened.remove("stripe_connect_account_id");
    if app.app_type() == "stripe"
        && let Some(account) = account
    {
        let mode_test = credentials
            .get("stripe_connect_mode")
            .and_then(Value::as_str)
            == Some("test");
        let key = state.platform_key_for(mode_test).map(str::to_owned);
        for (name, value) in opened {
            credentials.insert(name, Value::String(value));
        }
        credentials.insert("stripe_account_id".to_owned(), Value::String(account));
        credentials.insert("stripe_connected".to_owned(), Value::Bool(true));
        credentials.remove("stripe_secret_key");
        if let Some(key) = key {
            credentials.insert("stripe_secret_key".to_owned(), Value::String(key));
        }
    } else {
        for (name, value) in opened {
            credentials.insert(name, Value::String(value));
        }
    }
    let hints = app.secret_hints().clone();
    Ok(app.with_opened(Value::Object(credentials), hints))
}

/// `withStoreSecrets`: the app with its sealed store secrets opened into `credentials`, in memory
/// only, for the store clients. Apps of other stores come back unchanged.
///
/// A Stripe app linked with "Connect with Stripe" gets the platform's secret key of the connection's
/// mode as its key and the connected account as `stripe_account_id` (sent as `Stripe-Account`), so
/// every Stripe path acts on the developer's account unchanged. Without the platform keys (removed
/// from the environment) it has no key at all.
pub(crate) fn with_store_secrets<A: SecretApp>(state: &AppState, app: A) -> Result<A, SecretError> {
    open_app(state, app).map_err(|(_, error)| error)
}

/// `withStoreSecretsOrNone`: for store notifications, which must keep flowing. When the secrets
/// cannot be opened, the app comes back as if no secret were saved, so only the steps that need a
/// key are skipped. The app id is logged, never a value.
pub(crate) fn with_store_secrets_or_none<A: SecretApp>(state: &AppState, app: A) -> A {
    match open_app(state, app) {
        Ok(app) => app,
        Err((app, error)) => {
            let app_type = app.app_type().to_owned();
            eprintln!(
                "Store secrets of app {} could not be opened: {error}",
                app.app_id()
            );
            let mut credentials = app.credentials().as_object().cloned().unwrap_or_default();
            for field in key_ids(&app_type) {
                credentials.remove(*field);
            }
            app.with_opened(Value::Object(credentials), Value::Object(Map::new()))
        }
    }
}

/// What a save writes: the sealed text (null when no secret is left), the new hints and the
/// credentials without any copy of a store secret.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SealedStoreSecrets {
    pub secrets: Option<String>,
    pub secret_hints: Value,
    pub credentials: Value,
}

/// `sealStoreSecrets`: applies a secrets update, returns the sealed text, the hints, and the
/// credentials without a plain copy of a store secret (apps saved before sealing are moved over on
/// their next save).
///
/// A save is refused (422 `store_error`, the first lost field as its parameter) when the app's
/// `secret_hints` name a field this key cannot open and the update neither sets nor clears it.
pub(crate) fn seal_store_secrets(
    app_type: &str,
    credentials: &Value,
    sealed: Option<&str>,
    secret_hints: &Value,
    update: &BTreeMap<String, SecretUpdate>,
    key: Option<&SecretKey>,
) -> Result<SealedStoreSecrets, V2Error> {
    let fields = store_secret_fields(app_type);
    let mut current: SecretMap = SecretMap::new();
    let mut credentials = credentials.as_object().cloned().unwrap_or_default();
    for field in fields {
        // `secretText`: a trimmed string or an object as its JSON. Other values are not secrets.
        if let Some(value) = credentials.get(*field).and_then(secret_text) {
            current.insert((*field).to_owned(), value);
        }
        credentials.remove(*field);
    }

    // Secrets sealed under a key the server cannot open are never dropped silently.
    let opened = match unseal(sealed, key) {
        Ok(opened) => opened,
        Err(_) => {
            let mut lost: Vec<&str> = secret_hints
                .as_object()
                .map(|hints| {
                    hints
                        .keys()
                        .map(String::as_str)
                        .filter(|field| fields.contains(field) && !update.contains_key(*field))
                        .collect()
                })
                .unwrap_or_default();
            if !lost.is_empty() {
                lost.sort_unstable();
                let them = if lost.len() > 1 { "them" } else { "it" };
                return Err(V2Error {
                    status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                    kind: "store_error",
                    message: format!(
                        "The saved {} could not be opened (the server's encryption key changed). \
                         Enter {them} again in the same save.",
                        lost.join(", ")
                    ),
                    param: Some(lost[0].to_owned()),
                    retryable: false,
                });
            }
            SecretMap::new()
        }
    };
    current.extend(opened);
    for (name, change) in update {
        match change {
            SecretUpdate::Clear => {
                current.remove(name);
            }
            SecretUpdate::Set(value) if value.is_empty() => {
                current.remove(name);
            }
            SecretUpdate::Set(value) => {
                current.insert(name.clone(), value.clone());
            }
        }
    }
    let hints: Map<String, Value> = current
        .iter()
        .map(|(name, value)| (name.clone(), Value::String(store_secret_hint(name, value))))
        .collect();
    let sealed = seal_secrets(&current, key).map_err(|error| {
        V2Error::internal(format!("the store secrets could not be sealed: {error}"))
    })?;
    Ok(SealedStoreSecrets {
        secrets: sealed,
        secret_hints: Value::Object(hints),
        credentials: Value::Object(credentials),
    })
}

/// `takeStoreSecrets`: the store's secret fields come out of a request body (a string sets, null or
/// `""` clears, absent keeps), everything else stays in `rest`.
///
/// `stripe_connect_account_id` is dropped without appearing in the update: only "Connect with
/// Stripe" sets it.
pub(crate) fn take_store_secrets(
    app_type: &str,
    rest: &mut Map<String, Value>,
) -> BTreeMap<String, SecretUpdate> {
    let mut out = BTreeMap::new();
    for field in store_secret_fields(app_type) {
        if *field == "stripe_connect_account_id" {
            rest.remove(*field);
            continue;
        }
        let Some(value) = rest.remove(*field) else {
            continue;
        };
        match secret_text(&value) {
            Some(value) => {
                out.insert((*field).to_owned(), SecretUpdate::Set(value));
            }
            None => {
                out.insert((*field).to_owned(), SecretUpdate::Clear);
            }
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use serde_json::json;

    /// Node/WebCrypto-sealed by `tests/vectors/seal.mts`, key A of
    /// `crates/fr-secrets/vectors/vectors.json`.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/vectors/app_secrets_ts.json"))
            .expect("the fixture is JSON")
    }

    const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
    /// Key B of the same file: sealing with it produces values key A cannot open.
    const KEY_B: &str = "BQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU=";

    fn at() -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_788_264_000_000).expect("valid")
    }

    fn state(key: Option<&str>) -> AppState {
        AppState::new(None, at).with_encryption_key(key.map(str::to_owned))
    }

    fn app(
        app_type: &str,
        credentials: Value,
        sealed: Option<&str>,
        hints: Value,
    ) -> fr_db::notifications::NotificationAppRow {
        fr_db::notifications::NotificationAppRow {
            id: "app_test".to_owned(),
            project_id: "proj".to_owned(),
            app_type: app_type.to_owned(),
            bundle_id: Some("com.example.app".to_owned()),
            credentials,
            secrets: sealed.map(str::to_owned),
            secret_hints: hints,
            notification_forward_url: None,
            last_notification_at: None,
        }
    }

    fn with_platform_key(state: AppState) -> AppState {
        state.with_stripe_connect(Some(crate::StripeConnectConfig {
            client_id: Some("ca_Platform".to_owned()),
            secret_key: Some("sk_live_platform".to_owned()),
            test_secret_key: Some("sk_test_platform".to_owned()),
            webhook_secrets: Vec::new(),
        }))
    }

    #[test]
    fn a_typescript_sealed_map_opens_into_the_credentials() {
        let vectors = vectors();
        let sealed = vectors["sealed_app_secrets"].as_str().expect("sealed text");
        let stored = app(
            "app_store",
            json!({ "track_new_purchases": true }),
            Some(sealed),
            json!({}),
        );
        let opened = with_store_secrets(&state(Some(KEY_A)), stored).expect("key A opens it");
        let credentials = opened.credentials.as_object().expect("object");

        let expected = vectors["map"].as_object().expect("map");
        for (name, value) in expected {
            assert_eq!(credentials.get(name), Some(value), "{name}");
        }
        assert_eq!(credentials.get("track_new_purchases"), Some(&json!(true)));
        assert_eq!(
            credentials.get("subscription_key_id"),
            Some(&json!("KEYID12345"))
        );
        assert_eq!(
            credentials.get("stripe_webhook_secret"),
            Some(&json!("whsec_testonlyrevenuedotsigningsecret0000"))
        );
        // The sealed text is untouched in the row: only the in-memory copy is opened.
        assert_eq!(opened.secrets.as_deref(), Some(sealed));
    }

    #[test]
    fn an_unopenable_map_errors_and_the_notification_variant_reads_as_no_secret() {
        let vectors = vectors();
        let sealed = vectors["sealed_app_secrets"].as_str().expect("sealed text");
        let stored = app(
            "app_store",
            json!({
                "subscription_key_id": "KEYID12345",
                "subscription_key_issuer": "issuer-uuid",
                "bundle_id": "com.example.app",
            }),
            Some(sealed),
            json!({"subscription_private_key": "set"}),
        );

        // No key at all: the TypeScript's "this server has no key" error.
        let error = with_store_secrets(&state(None), stored.clone()).expect_err("no key");
        assert!(matches!(error, SecretError::NoKey), "{error:?}");

        // A key the value was not sealed with: the "different key" error.
        let error = with_store_secrets(&state(Some(KEY_B)), stored.clone()).expect_err("wrong key");
        assert!(matches!(error, SecretError::WrongKey), "{error:?}");

        // Notifications keep flowing: no key, no hint, and the ids of the unopened key are gone so
        // the app reads as "not configured" instead of "incomplete key".
        let tolerant = with_store_secrets_or_none(&state(Some(KEY_B)), stored);
        assert_eq!(
            tolerant.credentials,
            json!({ "bundle_id": "com.example.app" })
        );
        assert_eq!(tolerant.secret_hints, json!({}));
    }

    #[test]
    fn an_app_with_no_sealed_value_is_returned_unchanged() {
        let stored = app("stripe", json!({"stripe_connected": true}), None, json!({}));
        let opened = with_store_secrets(&state(None), stored.clone()).expect("nothing to open");
        assert_eq!(opened, stored);
    }

    #[test]
    fn a_stripe_connect_account_gets_the_platform_key_and_the_account() {
        let vectors = vectors();
        let sealed = vectors["sealed_connect_secrets"]
            .as_str()
            .expect("sealed connect text");
        let stored = app(
            "stripe",
            json!({"stripe_connect_mode": "test"}),
            Some(sealed),
            json!({"stripe_connect_account_id": "acct_…bc12"}),
        );
        let opened = with_store_secrets(&with_platform_key(state(Some(KEY_A))), stored)
            .expect("key A opens it");
        assert_eq!(
            opened.credentials["stripe_account_id"],
            json!("acct_1Abc123")
        );
        assert_eq!(opened.credentials["stripe_connected"], json!(true));
        assert_eq!(
            opened.credentials["stripe_secret_key"],
            json!("sk_test_platform"),
            "the connected account acts with the platform key of its mode"
        );
        // Without the platform key the app has no key at all (the TypeScript deletes its own).
        let opened = with_store_secrets(
            &state(Some(KEY_A)),
            app(
                "stripe",
                json!({"stripe_connect_mode": "test"}),
                Some(sealed),
                json!({}),
            ),
        )
        .expect("key A opens it");
        assert!(
            !opened
                .credentials
                .as_object()
                .unwrap()
                .contains_key("stripe_secret_key")
        );
        assert_eq!(
            opened.credentials["stripe_account_id"],
            json!("acct_1Abc123")
        );
    }

    #[test]
    fn a_save_seals_the_map_and_moves_legacy_plain_credentials() {
        let key = fr_secrets::SecretKey::from_base64(KEY_A).unwrap();
        let mut update = BTreeMap::new();
        update.insert(
            "shared_secret".to_owned(),
            SecretUpdate::Set("amzn_new_shared_secret".to_owned()),
        );
        let sealed = seal_store_secrets(
            "amazon",
            &json!({"shared_secret": "amzn_legacy_secret", "sns_topic_arn": "arn:x"}),
            None,
            &json!({}),
            &update,
            Some(&key),
        )
        .expect("a save with a key works");
        assert_eq!(sealed.credentials, json!({"sns_topic_arn": "arn:x"}));
        assert_eq!(sealed.secret_hints, json!({"shared_secret": "set"}));
        let opened = unseal(sealed.secrets.as_deref(), Some(&key)).expect("opens");
        assert_eq!(opened["shared_secret"], "amzn_new_shared_secret");
        assert!(
            !serde_json::to_string(&sealed.credentials)
                .unwrap()
                .contains("amzn_legacy_secret")
        );

        // No key: the same save writes `plain:` and is still readable.
        let plain = seal_store_secrets("amazon", &json!({}), None, &json!({}), &update, None)
            .expect("a save without a key works");
        assert!(plain.secrets.as_deref().unwrap().starts_with("plain:"));
        assert_eq!(
            unseal(plain.secrets.as_deref(), None).unwrap()["shared_secret"],
            "amzn_new_shared_secret"
        );
    }

    #[test]
    fn a_save_refuses_to_drop_a_field_it_cannot_open() {
        let other = fr_secrets::SecretKey::from_base64(KEY_B).unwrap();
        let sealed = seal_secrets(
            &SecretMap::from([(
                "stripe_webhook_secret".to_owned(),
                "whsec_saved_under_another_key".to_owned(),
            )]),
            Some(&other),
        )
        .unwrap();
        let key = fr_secrets::SecretKey::from_base64(KEY_A).unwrap();
        let credentials = json!({"stripe_connected": true});
        let hints = json!({"stripe_webhook_secret": "set"});

        // A save that touches something else must not lose the unreadable webhook secret.
        let mut update = BTreeMap::new();
        update.insert(
            "stripe_secret_key".to_owned(),
            SecretUpdate::Set("rk_live_new".to_owned()),
        );
        let error = seal_store_secrets(
            "stripe",
            &credentials,
            sealed.as_deref(),
            &hints,
            &update,
            Some(&key),
        )
        .expect_err("the lost field refuses the save");
        assert_eq!(error.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.kind, "store_error");
        assert_eq!(error.param.as_deref(), Some("stripe_webhook_secret"));
        assert!(
            error
                .message
                .contains("The saved stripe_webhook_secret could not be opened"),
            "{}",
            error.message
        );

        // Entering the field in the same save is how the developer replaces it.
        update.insert(
            "stripe_webhook_secret".to_owned(),
            SecretUpdate::Set("whsec_reentered".to_owned()),
        );
        let reopened = seal_store_secrets(
            "stripe",
            &credentials,
            sealed.as_deref(),
            &hints,
            &update,
            Some(&key),
        )
        .expect("the re-entered field unblocks the save");
        let opened = unseal(reopened.secrets.as_deref(), Some(&key)).unwrap();
        assert_eq!(opened["stripe_webhook_secret"], "whsec_reentered");
        assert_eq!(opened["stripe_secret_key"], "rk_live_new");

        // Clearing the field is allowed too.
        let mut clear = BTreeMap::new();
        clear.insert("stripe_webhook_secret".to_owned(), SecretUpdate::Clear);
        let cleared = seal_store_secrets(
            "stripe",
            &json!({}),
            sealed.as_deref(),
            &hints,
            &clear,
            Some(&key),
        )
        .expect("clearing unblocks the save");
        assert!(cleared.secrets.is_none());
        assert_eq!(cleared.secret_hints, json!({}));
    }
}
