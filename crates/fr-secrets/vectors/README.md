# Cross-language vectors

`vectors.json` is a frozen fixture originally produced by the retired TypeScript implementation
under Node 24 WebCrypto — the same API Cloudflare Workers expose — kept to guarantee byte-for-byte
compatibility in Rust.

`tests/vectors.rs` reads this file:

* the TypeScript-sealed and `plain:` values must open in Rust;
* with the same key, nonce and plaintext, Rust's sealed string must equal the one WebCrypto
  produced, byte for byte;
* the signing-key derivation and the key ids must match;
* every hint must match the string the dashboard shows.