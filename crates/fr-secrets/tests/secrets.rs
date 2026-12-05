//! Sealing, opening, rotation, hints and malformed-input behaviour. Cross-language proof lives in
//! `tests/vectors.rs`; these tests pin the rest of the contract.

use std::collections::BTreeMap;

use fr_secrets::{
    MergedSecrets, PaddleEnvironment, SecretError, SecretKey, SecretMap, SecretUpdate,
    StripeKeyKind, StripeMode, hint_of, is_current, last_four, merge_secrets, open, open_bytes,
    paddle_key_hint_of, seal, seal_secrets, seal_with_nonce, secret_key_from, secret_text,
    store_secret_fields, store_secret_hint, stripe_key_hint_of, unseal,
};
use serde_json::{Value, json};

/// Base64 of 32 bytes of `0x03`; id `648aa5c5`.
const KEY3: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
/// Base64 of 32 bytes of `0x05`; id `f849d673`.
const KEY5: &str = "BQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU=";
/// Base64 of 32 bytes of `0x07`; the signing key of the cross-language vectors, derived key id
/// `94737f0c`.
const KEY7: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
/// Base64 of 32 bytes of `0x09`.
const KEY9: &str = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=";
/// Base64 of 31 bytes, one short of an AES-256 key.
const KEY31: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
/// Base64 of 32 bytes of `0x00`.
const KEY0: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

fn key(byte: u8) -> SecretKey {
    SecretKey::from_raw([byte; 32])
}

fn one(name: &str, value: &str) -> SecretMap {
    BTreeMap::from([(name.to_owned(), value.to_owned())])
}

fn fields(sealed: &str) -> Vec<&str> {
    sealed.split(':').collect()
}

/// Flips one base64 character in the middle of the ciphertext, keeping the string well formed.
fn tampered(sealed: &str) -> String {
    let mut parts: Vec<String> = sealed.split(':').map(str::to_owned).collect();
    let ciphertext = &mut parts[3];
    let mut chars: Vec<char> = ciphertext.chars().collect();
    let middle = chars.len() / 2;
    chars[middle] = if chars[middle] == 'A' { 'B' } else { 'A' };
    *ciphertext = chars.into_iter().collect();
    parts.join(":")
}

#[test]
fn sealed_string_has_the_documented_shape() {
    let key = key(3);
    let sealed = seal(b"hello", &key).unwrap();
    let parts = fields(&sealed);
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0], "v1");
    assert_eq!(parts[1], key.id());
    assert_eq!(parts[1].len(), 8);
    assert!(
        parts[1]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    );
    // 12-byte nonce, base64 without padding.
    assert_eq!(parts[2].len(), 16);
    // 5-byte plaintext + 16-byte GCM tag = 21 bytes, base64 without padding.
    assert_eq!(parts[3].len(), 28);
    assert_eq!(open(&sealed, Some(&key)).unwrap(), "hello");
}

#[test]
fn random_nonces_are_always_12_bytes_and_never_repeat() {
    let key = key(3);
    let mut nonces = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let sealed = seal(b"same plaintext", &key).unwrap();
        let iv = fields(&sealed)[2].to_owned();
        assert_eq!(iv.len(), 16);
        assert!(nonces.insert(iv), "a nonce repeated");
    }
}

#[test]
fn map_round_trip_keeps_utf8_nul_and_long_values() {
    let key = key(3);
    let long = "x".repeat(100_000);
    let map = BTreeMap::from([
        (
            "unicode".to_owned(),
            "héllo 👋 — 日本語 \u{0} after a NUL".to_owned(),
        ),
        ("long".to_owned(), long),
        ("space_only".to_owned(), " ".to_owned()),
    ]);
    let sealed = seal_secrets(&map, Some(&key)).unwrap().unwrap();
    assert_eq!(unseal(Some(&sealed), Some(&key)).unwrap(), map);
}

#[test]
fn empty_maps_are_null_columns() {
    let key = key(3);
    assert_eq!(seal_secrets(&SecretMap::new(), Some(&key)).unwrap(), None);
    assert_eq!(seal_secrets(&SecretMap::new(), None).unwrap(), None);
    let empty = BTreeMap::from([
        ("a".to_owned(), String::new()),
        ("b".to_owned(), String::new()),
    ]);
    assert_eq!(seal_secrets(&empty, Some(&key)).unwrap(), None);
    assert_eq!(unseal(None, Some(&key)).unwrap(), SecretMap::new());
    assert_eq!(unseal(Some(""), Some(&key)).unwrap(), SecretMap::new());
    assert_eq!(unseal(None, None).unwrap(), SecretMap::new());
}

#[test]
fn empty_strings_are_dropped_but_spaces_are_kept() {
    let key = key(3);
    let map = BTreeMap::from([
        ("empty".to_owned(), String::new()),
        ("spaces".to_owned(), "  ".to_owned()),
        ("set".to_owned(), "value".to_owned()),
    ]);
    let sealed = seal_secrets(&map, Some(&key)).unwrap().unwrap();
    let opened = unseal(Some(&sealed), Some(&key)).unwrap();
    assert!(!opened.contains_key("empty"));
    assert_eq!(opened.get("spaces").map(String::as_str), Some("  "));
}

#[test]
fn plain_values_need_no_key_and_are_json() {
    let sealed = seal_secrets(&one("api_key", "k-123"), None)
        .unwrap()
        .unwrap();
    assert!(sealed.starts_with("plain:"));
    assert_eq!(
        unseal(Some(&sealed), None).unwrap(),
        one("api_key", "k-123")
    );
    assert_eq!(
        unseal(Some(&sealed), Some(&key(3))).unwrap(),
        one("api_key", "k-123"),
        "a key is ignored for plain: values"
    );
    // Whitespace inside base64 is ignored, as fromBase64 does.
    let (prefix, encoded) = sealed.split_at(6);
    let spaced = format!("{prefix}{} {}", &encoded[..8], &encoded[8..]);
    assert_eq!(
        unseal(Some(&spaced), None).unwrap(),
        one("api_key", "k-123")
    );
}

#[test]
fn bytes_that_are_not_utf8_work_through_open_bytes() {
    let key = key(3);
    let bytes: Vec<u8> = (0..=255).collect();
    let sealed = seal(&bytes, &key).unwrap();
    assert_eq!(open_bytes(&sealed, Some(&key)).unwrap(), bytes);
    assert_eq!(open(&sealed, Some(&key)), Err(SecretError::Utf8));

    let plain = "plain:/w=="; // 0xff
    assert_eq!(open_bytes(plain, None).unwrap(), vec![0xff]);
    assert_eq!(open(plain, None), Err(SecretError::Utf8));
}

#[test]
fn a_wrong_key_is_named() {
    let sealed = seal_secrets(&one("api_key", "k-123"), Some(&key(3)))
        .unwrap()
        .unwrap();
    let error = unseal(Some(&sealed), Some(&key(5))).unwrap_err();
    assert_eq!(error, SecretError::WrongKey);
    assert!(error.to_string().contains("different key"));
    assert_eq!(unseal(Some(&sealed), None).unwrap_err(), SecretError::NoKey);
    assert_eq!(
        SecretError::NoKey.to_string(),
        "The credentials are encrypted, but this server has no FULLREVENUE_ENCRYPTION_KEY or FULLREVENUE_SIGNING_KEY to decrypt them."
    );
}

#[test]
fn tampered_or_truncated_ciphertext_is_refused() {
    let key = key(3);
    let sealed = seal(b"a secret", &key).unwrap();

    assert_eq!(
        open(&tampered(&sealed), Some(&key)),
        Err(SecretError::Decrypt)
    );

    let parts = fields(&sealed);
    let truncated = format!(
        "v1:{}:{}:{}",
        parts[1],
        parts[2],
        &parts[3][..parts[3].len() - 4]
    );
    assert_eq!(open(&truncated, Some(&key)), Err(SecretError::Decrypt));

    // A 3-byte "ciphertext" is shorter than the 16-byte tag.
    let short = format!("v1:{}:{}:AAAA", parts[1], parts[2]);
    assert_eq!(open(&short, Some(&key)), Err(SecretError::Decrypt));

    // A different nonce with the same ciphertext fails the tag check.
    let wrong_nonce = format!("v1:{}:AAECAwQFBgcICQoL:{}", parts[1], parts[3]);
    assert_eq!(open(&wrong_nonce, Some(&key)), Err(SecretError::Decrypt));

    // An 11-byte nonce is refused.
    let eleven = format!("v1:{}:AAECAwQFBgcICQo=:{}", parts[1], parts[3]);
    assert_eq!(open(&eleven, Some(&key)), Err(SecretError::Decrypt));

    // Invalid base64 in the ciphertext.
    let garbage = format!("v1:{}:{}:!!!!", parts[1], parts[2]);
    assert_eq!(open(&garbage, Some(&key)), Err(SecretError::Decrypt));
}

#[test]
fn malformed_values_are_unknown_formats() {
    let key = key(3);
    for stored in [
        "sealed",
        "v1",
        "v1:abc",
        "v1:abc:def",
        "v1:abc::def",
        "v1:abc:def:",
        "v2:abc:def:ghi",
        "PLAIN:AAAA",
        "plain",
    ] {
        assert_eq!(
            unseal(Some(stored), Some(&key)),
            Err(SecretError::Format),
            "stored value {stored:?}"
        );
    }

    // TypeScript ignores fields after the fourth; the format check stays byte-compatible.
    let sealed = seal(b"x", &key).unwrap();
    assert_eq!(open(&format!("{sealed}:extra"), Some(&key)).unwrap(), "x");
}

#[test]
fn malformed_plain_values_are_reported() {
    let key = key(3);
    assert!(matches!(
        unseal(Some("plain:not base64!"), Some(&key)),
        Err(SecretError::Plain(_))
    ));
    for bad in [
        "plain:",
        "plain:bm90IGpzb24=",
        "plain:WzEsMl0=",
        "plain:eyJhIjoxfQ==",
    ] {
        assert!(
            matches!(unseal(Some(bad), Some(&key)), Err(SecretError::Json(_))),
            "stored value {bad:?} must not parse as a secret map"
        );
    }
    assert_eq!(
        unseal(Some("plain:eyJhIjoiYiJ9"), Some(&key)).unwrap(),
        one("a", "b")
    );
}

#[test]
fn a_sealed_non_object_is_reported_as_undecryptable_like_typescript() {
    let key = key(3);
    let nonce = [0u8; 12];
    let sealed = seal_with_nonce(b"[1,2]", &key, nonce).unwrap();
    assert_eq!(unseal(Some(&sealed), Some(&key)), Err(SecretError::Decrypt));
}

#[test]
fn keys_parse_encryption_key_lists_and_signing_fallbacks() {
    assert!(secret_key_from(None, None).unwrap().is_none());
    assert!(secret_key_from(Some(""), None).unwrap().is_none());
    assert!(secret_key_from(Some("   "), None).unwrap().is_none());
    assert!(
        secret_key_from(Some(" \t\n"), Some("  "))
            .unwrap()
            .is_none()
    );

    let a = secret_key_from(Some(KEY3), None).unwrap().unwrap();
    assert_eq!(a.id(), "648aa5c5");
    assert!(a.previous().is_empty());

    // Padding optional, whitespace ignored, leading and trailing spaces trimmed.
    let unpadded = KEY3.trim_end_matches('=');
    assert_eq!(
        secret_key_from(Some(unpadded), None).unwrap().unwrap().id(),
        a.id()
    );
    assert_eq!(
        secret_key_from(Some(&format!("  {KEY3}\n")), None)
            .unwrap()
            .unwrap()
            .id(),
        a.id()
    );

    // "new,old": the first seals, the rest open.
    let ring = secret_key_from(Some(&format!("{KEY5},{KEY3}")), None)
        .unwrap()
        .unwrap();
    assert_eq!(ring.id(), "f849d673");
    assert_eq!(
        ring.previous()
            .iter()
            .map(SecretKey::id)
            .collect::<Vec<_>>(),
        ["648aa5c5"]
    );
    // Empty parts around commas are ignored.
    let ring2 = secret_key_from(Some(&format!(" , {KEY5} ,, {KEY3} , ")), None)
        .unwrap()
        .unwrap();
    assert_eq!(ring2.id(), "f849d673");

    // A signing key alone derives the Cloud key (the vectors pin the HKDF parameters).
    for signing in [KEY7, KEY9] {
        let derived = secret_key_from(None, Some(signing)).unwrap().unwrap();
        assert!(derived.previous().is_empty());
        assert_ne!(derived.id(), "648aa5c5", "a derived key is not the seed");
    }
    assert_eq!(
        secret_key_from(None, Some(KEY7)).unwrap().unwrap().id(),
        "94737f0c"
    );
}

#[test]
fn bad_keys_are_rejected_with_the_typescript_messages() {
    assert_eq!(
        secret_key_from(Some(" , ,"), None).unwrap_err(),
        SecretError::NoEncryptionKey
    );
    for bad in ["dG9vIHNob3J0", KEY31, "!!!!"] {
        assert_eq!(
            secret_key_from(Some(bad), None).unwrap_err(),
            SecretError::BadEncryptionKey,
            "key {bad:?}"
        );
    }
    // 32 zero bytes, padded or not, is a valid key.
    assert_eq!(
        secret_key_from(Some(KEY0), None).unwrap().unwrap().id(),
        secret_key_from(Some(KEY0.trim_end_matches('=')), None)
            .unwrap()
            .unwrap()
            .id()
    );
    assert!(matches!(
        secret_key_from(None, Some("!!!!")),
        Err(SecretError::BadSigningKey(_))
    ));
    assert!(matches!(
        secret_key_from(None, Some("====")),
        Err(SecretError::BadSigningKey(_))
    ));
}

#[test]
fn both_settings_make_the_signing_key_a_predecessor() {
    let ring = secret_key_from(Some(&format!("{KEY5},{KEY3}")), Some(KEY7))
        .unwrap()
        .unwrap();
    assert_eq!(ring.id(), "f849d673");
    let previous: Vec<&str> = ring.previous().iter().map(SecretKey::id).collect();
    assert_eq!(previous, ["648aa5c5", "94737f0c"]);

    let derived = secret_key_from(None, Some(KEY7)).unwrap().unwrap();
    let sealed_with_derived = seal_secrets(&one("api_key", "k-1"), Some(&derived))
        .unwrap()
        .unwrap();
    assert_eq!(
        unseal(Some(&sealed_with_derived), Some(&ring)).unwrap(),
        one("api_key", "k-1"),
        "a derived-key value stays readable after the dedicated key is added"
    );
}

#[test]
fn rotation_reseals_with_the_primary_key_and_the_old_key_stops_opening() {
    let old = key(3);
    let new = key(5);
    let map = one("api_key", "k-123");
    let sealed_old = seal_secrets(&map, Some(&old)).unwrap().unwrap();
    assert!(sealed_old.starts_with("v1:648aa5c5:"));

    let ring = new.clone().with_previous([old.clone()]);
    assert_eq!(unseal(Some(&sealed_old), Some(&ring)).unwrap(), map);
    assert!(!is_current(Some(&sealed_old), Some(&ring)));
    assert!(is_current(Some(&sealed_old), Some(&old)));

    let sealed_new = seal_secrets(&map, Some(&ring)).unwrap().unwrap();
    assert!(sealed_new.starts_with("v1:f849d673:"));
    assert!(is_current(Some(&sealed_new), Some(&ring)));
    assert_eq!(
        unseal(Some(&sealed_new), Some(&old)).unwrap_err(),
        SecretError::WrongKey,
        "a key that is no longer in the ring cannot open the new value"
    );
}

#[test]
fn is_current_matches_the_backfill_rule() {
    let a = key(3);
    let b = key(5);
    let sealed_a = seal_secrets(&one("api_key", "k"), Some(&a))
        .unwrap()
        .unwrap();

    assert!(is_current(None, Some(&a)));
    assert!(is_current(Some(""), Some(&a)));
    assert!(is_current(Some(&sealed_a), Some(&a)));
    assert!(
        is_current(Some(&sealed_a), None),
        "no key: any v1: is left alone"
    );
    assert!(is_current(Some("plain:AAAA"), None));
    assert!(is_current(Some("v1:whatever:fields"), None));
    assert!(!is_current(Some("plain:AAAA"), Some(&a)));
    assert!(!is_current(Some(&sealed_a), Some(&b)));
    assert!(!is_current(
        Some(&sealed_a),
        Some(&b.clone().with_previous([a.clone()]))
    ));
    assert!(!is_current(Some("v1:nope"), Some(&a)));
    // An id that only starts with the primary's id is not the primary's value.
    let lookalike = format!("v1:{}x:AAECAwQFBgcICQoL:AAAA", a.id());
    assert!(!is_current(Some(&lookalike), Some(&a)));
}

#[test]
fn merge_sets_clears_and_keeps_fields() {
    let key = key(3);
    let stored = seal_secrets(
        &BTreeMap::from([
            ("api_key".to_owned(), "old".to_owned()),
            ("webhook_secret".to_owned(), "hook".to_owned()),
            ("keep".to_owned(), "me".to_owned()),
        ]),
        Some(&key),
    )
    .unwrap();

    let update = BTreeMap::from([
        ("api_key".to_owned(), SecretUpdate::from("new")),
        ("webhook_secret".to_owned(), SecretUpdate::Clear),
        ("keep".to_owned(), SecretUpdate::from("")),
        ("added".to_owned(), SecretUpdate::from("here")),
    ]);
    let MergedSecrets {
        sealed,
        hints,
        values,
    } = merge_secrets(stored.as_deref(), &update, Some(&key)).unwrap();

    assert_eq!(
        values,
        BTreeMap::from([
            ("api_key".to_owned(), "new".to_owned()),
            ("added".to_owned(), "here".to_owned()),
        ])
    );
    assert_eq!(unseal(sealed.as_deref(), Some(&key)).unwrap(), values);
    assert_eq!(hints.get("api_key").map(String::as_str), Some("••••"));
    assert_eq!(hints.get("added").map(String::as_str), Some("••••"));
    assert!(!hints.contains_key("webhook_secret"));
    assert!(!hints.contains_key("keep"));
}

#[test]
fn merge_starts_empty_when_the_stored_value_cannot_be_opened() {
    let sealing = key(3);
    let stored = seal_secrets(&one("old", "value"), Some(&key(5))).unwrap();
    let update = BTreeMap::from([("new".to_owned(), SecretUpdate::from("value"))]);
    let merged = merge_secrets(stored.as_deref(), &update, Some(&sealing)).unwrap();
    assert_eq!(merged.values, one("new", "value"));
    assert_eq!(
        unseal(merged.sealed.as_deref(), Some(&sealing)).unwrap(),
        one("new", "value")
    );
}

#[test]
fn merge_with_no_secret_left_writes_null() {
    let key = key(3);
    let stored = seal_secrets(&one("api_key", "value"), Some(&key)).unwrap();
    let update = BTreeMap::from([("api_key".to_owned(), SecretUpdate::Clear)]);
    let merged = merge_secrets(stored.as_deref(), &update, Some(&key)).unwrap();
    assert_eq!(merged.sealed, None);
    assert!(merged.hints.is_empty());
    assert!(merged.values.is_empty());
}

#[test]
fn merge_without_a_key_writes_plain() {
    let update = BTreeMap::from([("api_key".to_owned(), SecretUpdate::from("value"))]);
    let merged = merge_secrets(None, &update, None).unwrap();
    assert!(merged.sealed.as_deref().unwrap().starts_with("plain:"));
    assert_eq!(
        unseal(merged.sealed.as_deref(), None).unwrap(),
        one("api_key", "value")
    );
}

#[test]
fn hints_follow_the_typescript_rules() {
    assert_eq!(hint_of("api_key", ""), "••••");
    assert_eq!(hint_of("api_key", "abcdefgh"), "••••");
    assert_eq!(hint_of("api_key", "abcdefghi"), "••••fghi");
    assert_eq!(hint_of("k", "aé👋"), "••••", "4 UTF-16 units is short");
    assert_eq!(hint_of("k", "abcdefé👋"), "••••fé👋");
    assert_eq!(
        hint_of("callback_url", "https://bucket.example.com/key/abcd"),
        "bucket.example.com/…abcd"
    );
    assert_eq!(
        hint_of("callback_url", "https://x.test:8443/hook/abcd"),
        "x.test:8443/…abcd"
    );
    assert_eq!(
        hint_of("callback_url", "https://x.test:443/hook/abcd"),
        "x.test/…abcd"
    );
    assert_eq!(
        hint_of("callback_url", "ssh://user:pw@Host:22/x/1234"),
        "host:22/…1234"
    );
    assert_eq!(hint_of("callback_url", "not a url"), "•••• url");
    assert_eq!(hint_of("WEBHOOK_URL", "https://x.test/abcdef"), "••••cdef");
    assert_eq!(
        hint_of("credentials", r#"{"client_email":"bot@example.com"}"#),
        "bot@example.com"
    );
    assert_eq!(
        hint_of("credentials", r#"{"client_email":""}"#),
        r#"••••:""}"#
    );
    assert_eq!(hint_of("credentials", "{not json"), "••••json");
    assert_eq!(hint_of("credentials", "[1,2]"), "••••");
}

#[test]
fn last_four_counts_utf16_units_like_javascript() {
    assert_eq!(last_four("abcdef"), "cdef");
    assert_eq!(last_four("abc"), "abc");
    assert_eq!(last_four(""), "");
    assert_eq!(last_four("aé👋"), "aé👋");
    assert_eq!(last_four("abé👋"), "bé👋");
}

#[test]
fn store_secret_fields_lists_every_store() {
    assert_eq!(
        store_secret_fields("stripe"),
        [
            "stripe_secret_key",
            "stripe_webhook_secret",
            "stripe_connect_account_id"
        ]
    );
    assert_eq!(
        store_secret_fields("app_store"),
        store_secret_fields("mac_app_store")
    );
    assert_eq!(
        store_secret_fields("app_store"),
        [
            "subscription_private_key",
            "private_key",
            "app_store_connect_api_key",
            "shared_secret"
        ]
    );
    assert_eq!(
        store_secret_fields("play_store"),
        ["play_service_account_credentials_json", "service_account"]
    );
    assert!(store_secret_fields("test_store").is_empty());
    assert!(store_secret_fields("nope").is_empty());
}

#[test]
fn store_hints_keep_prefix_mode_and_email() {
    assert_eq!(
        store_secret_hint("stripe_secret_key", "sk_live_51Nxyz"),
        "sk_live_…Nxyz"
    );
    assert_eq!(
        store_secret_hint("stripe_secret_key", "rk_test_abcd"),
        "rk_test_…abcd"
    );
    assert_eq!(
        store_secret_hint("stripe_secret_key", "platform-key-1234"),
        "…1234"
    );
    assert_eq!(
        store_secret_hint("paddle_api_key", "pdl_live_apikey_abcd"),
        "pdl_live_apikey_…abcd"
    );
    assert_eq!(
        store_secret_hint("paddle_api_key", "pdl_sdbx_apikey_abcd"),
        "pdl_sdbx_apikey_…abcd"
    );
    assert_eq!(
        store_secret_hint("stripe_connect_account_id", "acct_1AbCdEf"),
        "acct_…CdEf"
    );
    assert_eq!(
        store_secret_hint("play_service_account_credentials_json", "{}"),
        "set"
    );
    assert_eq!(store_secret_hint("service_account", "{not json"), "set");
    assert_eq!(
        store_secret_hint("service_account", r#"{"client_email":""}"#),
        ""
    );
    let long = "a".repeat(321);
    assert_eq!(
        store_secret_hint(
            "service_account",
            &format!(r#"{{"client_email":"{long}"}}"#)
        ),
        "set"
    );
    let ok = "a".repeat(320);
    assert_eq!(
        store_secret_hint("service_account", &format!(r#"{{"client_email":"{ok}"}}"#)),
        ok
    );
    assert_eq!(store_secret_hint("shared_secret", "anything"), "set");
}

#[test]
fn stripe_and_paddle_hints_recover_mode_and_environment() {
    assert_eq!(
        stripe_key_hint_of(None),
        fr_secrets::StripeKeyHint {
            configured: false,
            mode: None,
            kind: None,
            last4: None
        }
    );
    assert!(!stripe_key_hint_of(Some("")).configured);

    let key = stripe_key_hint_of(Some("sk_live_…wxyz"));
    assert!(key.configured);
    assert_eq!(key.mode, Some(StripeMode::Live));
    assert_eq!(key.kind, Some(StripeKeyKind::Secret));
    assert_eq!(key.last4.as_deref(), Some("wxyz"));

    let connected = stripe_key_hint_of(Some("acct_…1234"));
    assert_eq!(connected.mode, Some(StripeMode::Live));
    assert_eq!(connected.kind, Some(StripeKeyKind::Other));

    assert_eq!(
        paddle_key_hint_of(None),
        fr_secrets::PaddleKeyHint {
            configured: false,
            environment: None,
            last4: None
        }
    );
    assert_eq!(
        paddle_key_hint_of(Some("pdl_sdbx_apikey_…abcd")).environment,
        Some(PaddleEnvironment::Sandbox)
    );
    assert_eq!(
        paddle_key_hint_of(Some("pdl_apikey_…abcd")).environment,
        None,
        "keys from before 2025-05-06 do not name their environment"
    );
}

#[test]
fn secret_text_accepts_trimmed_strings_and_objects_only() {
    assert_eq!(secret_text(&json!("  abc  ")), Some("abc".to_owned()));
    assert_eq!(secret_text(&json!("   ")), None);
    assert_eq!(secret_text(&json!("")), None);
    assert_eq!(secret_text(&json!(null)), None);
    assert_eq!(secret_text(&json!([1, 2])), None);
    assert_eq!(secret_text(&json!(42)), None);
    assert_eq!(secret_text(&json!(true)), None);

    let object = json!({"client_email": "sa@p.iam.gserviceaccount.com", "private_key": "k"});
    let text = secret_text(&object).expect("an object is a secret");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        object,
        "the JSON survives even if key order changes"
    );
}

#[test]
fn debug_never_prints_the_key_material() {
    let key = key(3);
    let debug = format!("{key:?}");
    assert!(debug.contains("648aa5c5"));
    assert!(!debug.contains(KEY3));
    assert!(!debug.contains("030303"));
    assert!(!debug.contains("AwMD"));
}

#[test]
fn empty_plaintext_round_trips() {
    let key = key(3);
    let sealed = seal(b"", &key).unwrap();
    assert_eq!(open_bytes(&sealed, Some(&key)).unwrap(), Vec::<u8>::new());
    assert_eq!(open(&sealed, Some(&key)).unwrap(), "");
}
