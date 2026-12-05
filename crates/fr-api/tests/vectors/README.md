# TypeScript-sealed fixtures

`app_secrets_ts.json` is a frozen fixture originally produced by the retired TypeScript sealing
service under Node WebCrypto (the same API Cloudflare Workers expose), kept to guarantee wire
compatibility with the Rust implementation.

It holds `apps.secrets` for a store app with every secret field the dashboard can save (Apple `.p8`,
Play service account, Amazon shared secret, Stripe keys and Connect account, Paddle, Roku, Galaxy),
sealed under key A of `crates/fr-secrets/vectors/vectors.json`. `src/store_secrets.rs` opens it with
`FULLREVENUE_ENCRYPTION_KEY` set to that key, proves the opened map equals `map`, and drives the store
clients with the opened values.