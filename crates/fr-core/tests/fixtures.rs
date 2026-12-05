//! Real RevenueCat payloads from `crates/fr-core/tests/fixtures/contract` must deserialize into the Rust wire
//! types and serialize back to an equivalent document. This is the first contract gate: if a real
//! response cannot round-trip, the Rust server cannot replace the TypeScript one for that SDK.

use fr_core::customer_info::CustomerInfoJson;
use serde_json::Value;

fn fixture(path: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/tests/fixtures/contract/{path}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn round_trip(path: &str) -> (CustomerInfoJson, Value) {
    let original = fixture(path);
    let parsed: CustomerInfoJson = serde_json::from_value(original.clone())
        .unwrap_or_else(|e| panic!("{path}: cannot deserialize: {e}"));
    let again = serde_json::to_value(&parsed).unwrap();
    (parsed, again)
}

#[test]
fn real_customer_info_fixtures_parse() {
    for path in [
        "ios/resp-customer-info-real-signed.json",
        "ios/resp-login-real-signed.json",
        "ios/resp-customer-info-full.json",
        "ios/resp-customer-info-v2-schema.json",
    ] {
        let (parsed, again) = round_trip(path);
        assert!(!parsed.subscriber.original_app_user_id.is_empty(), "{path}");
        // The values the SDK reads must survive the round trip exactly.
        let before = &fixture(path)["subscriber"];
        let after = &again["subscriber"];
        for key in ["original_app_user_id", "first_seen", "last_seen"] {
            assert_eq!(before[key], after[key], "{path}: subscriber.{key}");
        }
        assert_eq!(
            before["entitlements"].as_object().map(|m| m.len()),
            after["entitlements"].as_object().map(|m| m.len()),
            "{path}: entitlements count"
        );
        assert_eq!(
            before["subscriptions"].as_object().map(|m| m.len()),
            after["subscriptions"].as_object().map(|m| m.len()),
            "{path}: subscriptions count"
        );
    }
}

#[test]
fn every_customer_info_fixture_deserializes() {
    let dir = format!("{}/tests/fixtures/contract/ios", env!("CARGO_MANIFEST_DIR"));
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("resp-customer-info") && name != "resp-login-real-signed.json" {
            continue;
        }
        let raw = std::fs::read_to_string(entry.path()).unwrap();
        let value: Value = serde_json::from_str(&raw).unwrap();
        // Some fixtures are deliberately malformed error containers; only the customer info object
        // shape is in scope here.
        if value.get("subscriber").is_none() {
            continue;
        }
        serde_json::from_value::<CustomerInfoJson>(value).unwrap_or_else(|e| panic!("{name}: {e}"));
        checked += 1;
    }
    assert!(checked >= 3, "only {checked} customer info fixtures found");
}
