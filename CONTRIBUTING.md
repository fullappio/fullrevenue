# Contributing

Thank you for helping build FullRevenue.

1. Open an issue before large changes, so we can agree on the approach.
2. Every feature starts with a spec in `prd/<feature>/PRD.md`.
3. Changes to anything the RevenueCat SDKs call must pass the contract tests.
4. **Sign the Contributor License Agreement (CLA).** We use the Harmony agreements, version 1.0: the [Individual CLA](.github/CLA.md), or the [Entity CLA](.github/CLA-entity.md) if you contribute for a company. On your first pull request, a bot asks you to sign; sign the individual one by replying with the comment it shows: "I have read the CLA Document and I hereby sign the CLA". The CLA lets Circo, Inc. offer FullRevenue under both the AGPL-3.0 and the Enterprise License; you keep the copyright in your work.
5. CI (`.github/workflows/rust.yml`) runs `scripts/rust/check.sh` (`cargo fmt`, `cargo clippy`, `cargo test`, and the `wasm32-unknown-unknown` check), the Zola site build (`apps/site-rust`) and the Cloudflare Worker size budget check on every pull request and push to `dev` or `main`. Use the Rust toolchain pinned in `rust-toolchain.toml`.

## Work you do not own

The CLA covers only work you own the copyright in. If part of your pull request is someone else's work, for example code copied from another project:

1. Say so in the pull request description, with its source (a link) and its license.
2. Email legal@vocostar.com before the pull request is merged.

We do not accept code under the AGPL or other copyleft licenses from other projects.
