# fr-secrets

AES-256-GCM sealing for store credentials, integration credentials and data exports — the Rust
port of `apps/server/src/services/secrets.ts`, byte-compatible with what the TypeScript server
(WebCrypto on Node and Cloudflare Workers) already has in the database.

The crate is pure: no database, no clock, no HTTP. The only entropy is the 12-byte nonce that
`seal` draws from the platform RNG; `seal_with_nonce` takes it as an argument so every cross-language
vector is reproducible.

## Stored format

```text
v1:<key id>:<base64 nonce>:<base64 ciphertext>
plain:<base64 JSON>
```

| Part | Value |
|---|---|
| Version | `v1`; anything else is an unknown format |
| Key id | first 8 lowercase hex characters of SHA-256 over the raw 32-byte AES key |
| Nonce | 12 random bytes (96 bits), base64, no padding |
| Ciphertext | AES-256-GCM output with the 16-byte tag appended, as WebCrypto writes it |
| AAD | none |
| Plaintext | compact JSON object of strings, e.g. `{"api_key":"…","webhook_secret":"…"}` |

`plain:` is written only when the server has no key at all; it is never returned by the API.

Base64 follows the TypeScript helpers: standard alphabet with padding on write, URL-safe characters
and missing padding accepted on read, whitespace ignored.

## Key sourcing

`secret_key_from(encryption_key, signing_key)` mirrors `secretKeyFrom`:

1. `FULLREVENUE_ENCRYPTION_KEY` when set: base64 of 32 random bytes, or `"new,old,…"` during a
   rotation. The first key seals; every key opens.
2. Otherwise a key derived from `FULLREVENUE_SIGNING_KEY`:
   `HKDF-SHA256(signing seed, salt "revenuedot", info "integration secrets v1")` → 32 bytes. This is
   what FullRevenue Cloud uses today.
3. Neither → `None`, and `seal_secrets` writes `plain:`.

When both settings are present, the signing-derived key stays in the ring as a predecessor, so a
server that adds a dedicated key keeps reading values sealed before.

Rotation, as in `docs/cloud.md`: set `FULLREVENUE_ENCRYPTION_KEY="NEW,OLD"`, let the tick's backfill
re-seal with `NEW`, then set it to `NEW` alone. `is_current(stored, key)` is the backfill's stale
rule (a `plain:` value once a key exists; a `v1:` value whose id is not the primary's).

## API

```rust
// Keys
secret_key_from(Option<&str>, Option<&str>) -> Result<Option<SecretKey>, SecretError>
SecretKey::from_raw([u8; 32]) / SecretKey::from_base64(&str) / .with_previous([…]) / .id()

// Bytes
seal(&[u8], &SecretKey) -> Result<String, SecretError>              // random nonce
seal_with_nonce(&[u8], &SecretKey, [u8; 12]) -> Result<String, SecretError>
open(&str, Option<&SecretKey>) -> Result<String, SecretError>       // UTF-8
open_bytes(&str, Option<&SecretKey>) -> Result<Vec<u8>, SecretError>

// Secret maps (the TypeScript `seal` / `unseal`)
seal_secrets(&SecretMap, Option<&SecretKey>) -> Result<Option<String>, SecretError>
unseal(Option<&str>, Option<&SecretKey>) -> Result<SecretMap, SecretError>
merge_secrets(Option<&str>, &BTreeMap<String, SecretUpdate>, Option<&SecretKey>) -> Result<MergedSecrets, SecretError>

// Hints shown by the dashboard
hint_of(name, value) -> String
store_secret_hint(field, value) -> String                            // rk_live_…abcd / pdl_… / client_email / "set"
stripe_key_hint_of(Option<&str>) -> StripeKeyHint                    // configured, mode, kind, last4
paddle_key_hint_of(Option<&str>) -> PaddleKeyHint                    // configured, environment, last4
store_secret_fields(store_type) / secret_text(&serde_json::Value)
```

`seal` returns `Result` because the platform RNG can fail where the TypeScript `crypto.getRandomValues`
cannot; callers propagate it like any other server error. Everything else matches the TypeScript
results, including the four user-facing messages (`unknown format`, `no key`, `different key`,
`could not be decrypted`).

Small, deliberate differences that do not affect stored bytes:

* `unseal` requires a JSON object whose values are strings; the TypeScript code would keep whatever
  `JSON.parse` returns. Rows written by either implementation always satisfy this.
* Objects serialized by `secret_text` have sorted keys (`serde_json` default) rather than insertion
  order; they are the same JSON document.
* The URL branch of `hint_of` approximates the WHATWG parser (lowercase host, userinfo dropped,
  default ports omitted) and does not punycode international domains. Hints are display-only.
* `hint_of` only uses a `client_email` that is a non-empty string; a non-string JSON value falls
  through to the last-four rule instead of being returned as a hint.

## Cross-language proof

`vectors/vectors.json` is frozen output of the real TypeScript implementation under Node 24
WebCrypto; `vectors/generate.mts` regenerates it. `tests/vectors.rs` asserts:

* a map sealed by `seal()` in TypeScript opens in Rust, and a `plain:` value opens with or without
  a key;
* with the same key, nonce and plaintext, Rust's `v1:` string equals WebCrypto's byte for byte (the
  reverse direction: Node and Workers open Rust's output);
* key ids, the signing-key HKDF derivation and every hint match TypeScript.

The reverse direction was also run once against the real module:

```text
INTEROP_KEY KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=
INTEROP_SEALED v1:544e62ce:JkKaaIAMV2H4zSKN:Kauos8zLs9/Kj7r9Nm5yxxCPv6zu7tZJW7yGlaZRtyH/V9fZk3FAGo34hpLGR5ObicZPAYvC7WC3njwMmh6PaDSxPaa4iFT2be86F105k7sIfzIFn60bVbZdgohYBWD3lykMTtvRxBMe0w85ZqpVSDzOL8c=
```

`unseal(INTEROP_SEALED, await secretKeyFrom(INTEROP_KEY))` in `apps/server/src/services/secrets.ts`
returned the map that was sealed in Rust (`key id 544e62ce`, the id Rust wrote).

`tests/secrets.rs` covers random round trips, nonce uniqueness, wrong key, tampered/truncated
ciphertext, wrong IV length, malformed and `plain:` input, empty and UTF-8 values, binary bytes,
key-list parsing, rotation, `is_current`, merge semantics and every hint shape.

## Gates

```sh
cargo fmt -p fr-secrets -- --check
cargo clippy -p fr-secrets --all-targets -- -D warnings
cargo test -p fr-secrets
cargo build -p fr-secrets --target wasm32-unknown-unknown
```

## Not in this crate

The wiring, deliberately left to the next blocks: reading and writing `apps.secrets`,
`integrations.secrets`, `export_jobs.secrets`, `users.totp_secret`, `project_moves.secrets`,
`project_exports.secret_key`, `project_imports.secret_key` (fr-db / API adapters); sourcing the two
settings from Worker secrets and the self-host environment; the tick's backfill loop
(`services/seal-backfill.ts`) and the store save paths (`services/store-secrets.ts`).