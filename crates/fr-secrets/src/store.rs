//! Store-credential hints, from `services/store-secrets.ts`: what the dashboard may show about a
//! saved store secret without ever returning the value.
//!
//! `apps.secrets` holds the value; `apps.secret_hints` holds one of these strings per field. A
//! Stripe key keeps its prefix and last four (`rk_live_…abcd`), a Paddle key its environment and
//! last four (`pdl_sdbx_apikey_…abcd`), a Play service-account JSON its `client_email`, and every
//! other secret is just `set`.

use serde_json::Value;

use crate::hint::{last_four, utf16_len};

const APPLE_SECRETS: &[&str] = &[
    "subscription_private_key",
    "private_key",
    "app_store_connect_api_key",
    "shared_secret",
];

/// The secret fields of each store type, in the order `apps.secrets` writes them (the same table as
/// `STORE_SECRET_FIELDS` in TypeScript).
pub const STORE_SECRET_FIELDS: &[(&str, &[&str])] = &[
    ("app_store", APPLE_SECRETS),
    ("mac_app_store", APPLE_SECRETS),
    (
        "play_store",
        &["play_service_account_credentials_json", "service_account"],
    ),
    ("amazon", &["shared_secret"]),
    (
        "stripe",
        &[
            "stripe_secret_key",
            "stripe_webhook_secret",
            "stripe_connect_account_id",
        ],
    ),
    ("paddle", &["paddle_api_key", "paddle_webhook_secret"]),
    ("roku", &["roku_api_key"]),
    ("galaxy", &["galaxy_service_account_private_key"]),
];

/// The secret fields of a store type; empty for the Test Store, RevenueCat Billing and unknown
/// types.
pub fn store_secret_fields(store_type: &str) -> &'static [&'static str] {
    STORE_SECRET_FIELDS
        .iter()
        .find(|(name, _)| *name == store_type)
        .map(|(_, fields)| *fields)
        .unwrap_or(&[])
}

/// A secret value as text: a trimmed string, or an object (a service account saved as JSON) as its
/// JSON. Anything else — null, an array, a number — is not a secret.
///
/// Objects are serialized with sorted keys (`serde_json`'s default); the TypeScript version keeps
/// insertion order. Both are the same JSON document, and Google accepts either.
pub fn secret_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Value::Object(_) => serde_json::to_string(value).ok(),
        _ => None,
    }
}

/// `storeSecretHint(field, value)`: the string saved in `apps.secret_hints`.
pub fn store_secret_hint(field: &str, value: &str) -> String {
    match field {
        "stripe_secret_key" => {
            let prefix = ["rk_live_", "rk_test_", "sk_live_", "sk_test_"]
                .into_iter()
                .find(|prefix| value.starts_with(prefix))
                .unwrap_or("");
            format!("{prefix}…{}", last_four(value))
        }
        "stripe_connect_account_id" => format!("acct_…{}", last_four(value)),
        "play_service_account_credentials_json" | "service_account" => {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(value)
                && let Some(Value::String(email)) = map.get("client_email")
                && utf16_len(email) <= 320
            {
                return email.clone();
            }
            "set".to_owned()
        }
        "paddle_api_key" => {
            let prefix = ["pdl_live_apikey_", "pdl_sdbx_apikey_"]
                .into_iter()
                .find(|prefix| value.starts_with(prefix))
                .unwrap_or("");
            format!("{prefix}…{}", last_four(value))
        }
        _ => "set".to_owned(),
    }
}

/// The Stripe mode a key was issued in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripeMode {
    Test,
    Live,
}

/// The Stripe key's kind, from its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripeKeyKind {
    /// `rk_…`: a restricted key.
    Restricted,
    /// `sk_…`: a secret key.
    Secret,
    /// Another key (for example a platform key configured on the server).
    Other,
}

/// The dashboard's view of a Stripe key, recovered from its hint: mode, kind and last four. The key
/// itself is never available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripeKeyHint {
    pub configured: bool,
    pub mode: Option<StripeMode>,
    pub kind: Option<StripeKeyKind>,
    pub last4: Option<String>,
}

/// `stripeKeyHintOf`: `None`, `Some("")` and a missing hint are all "not configured".
pub fn stripe_key_hint_of(hint: Option<&str>) -> StripeKeyHint {
    let Some(hint) = hint.filter(|hint| !hint.is_empty()) else {
        return StripeKeyHint {
            configured: false,
            mode: None,
            kind: None,
            last4: None,
        };
    };
    StripeKeyHint {
        configured: true,
        mode: Some(if hint.contains("_test_") {
            StripeMode::Test
        } else {
            StripeMode::Live
        }),
        kind: Some(if hint.starts_with("rk_") {
            StripeKeyKind::Restricted
        } else if hint.starts_with("sk_") {
            StripeKeyKind::Secret
        } else {
            StripeKeyKind::Other
        }),
        last4: Some(last_four(hint)),
    }
}

/// The Paddle environment a key was issued in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaddleEnvironment {
    Sandbox,
    Live,
}

/// The dashboard's view of a Paddle key, recovered from its hint: environment (absent for keys from
/// before 2025-05-06, whose prefix did not say) and last four.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaddleKeyHint {
    pub configured: bool,
    pub environment: Option<PaddleEnvironment>,
    pub last4: Option<String>,
}

/// `paddleKeyHintOf`: `None`, `Some("")` and a missing hint are all "not configured".
pub fn paddle_key_hint_of(hint: Option<&str>) -> PaddleKeyHint {
    let Some(hint) = hint.filter(|hint| !hint.is_empty()) else {
        return PaddleKeyHint {
            configured: false,
            environment: None,
            last4: None,
        };
    };
    PaddleKeyHint {
        configured: true,
        environment: if hint.starts_with("pdl_sdbx_") {
            Some(PaddleEnvironment::Sandbox)
        } else if hint.starts_with("pdl_live_") {
            Some(PaddleEnvironment::Live)
        } else {
            None
        },
        last4: Some(last_four(hint)),
    }
}
