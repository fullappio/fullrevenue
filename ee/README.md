# ee/

Paid enterprise features: organizations, custom roles, single sign-on (SAML 2.0 and OpenID Connect), SCIM 2.0 provisioning, data-location controls, audit retention and compliance exports. Licensed under the FullRevenue Enterprise License in `ee/LICENSE` (the n8n Enterprise License with only the names changed), not AGPL-3.0. Free for development and testing; production use needs a valid FullRevenue Enterprise license. Spec: `prd/enterprise/PRD.md`. User docs: https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/enterprise.md

The Rust implementation lives in `crates/fr-ee`, wired into `crates/fr-api` behind the `ee` Cargo feature and surfaced in the Leptos dashboard (`apps/dashboard-rust`) only when enterprise features are active.

## Turning it on
- `FULLREVENUE_LICENSE_KEY=frl1_…` turns on the features the key lists (`crates/fr-ee/src/license.rs` checks its Ed25519 signature).
- `FULLREVENUE_EE_DEV=true` turns on every feature for development and testing (refused on FullRevenue Cloud).
- With neither, a self-hosted server behaves like the open-source build.
- **FullRevenue Cloud** determines features from the organization's owners' best plan (`crates/fr-ee/src/plans.rs`): Pro includes organizations, custom roles and single sign-on; Enterprise includes everything. Spec: `prd/enterprise/PRD.md` §2a.

## Issuing licence keys
Licence key pairs and signed `frl1_…` keys are generated with the `fullrevenue-license` binary in `crates/fr-ee/src/bin/fullrevenue-license.rs`:

```sh
cargo run -p fr-ee --bin fullrevenue-license -- --help
```

## Layout
| Path | What |
|---|---|
| `ee/LICENSE` | FullRevenue Enterprise License |
| `packages/db/migrations-sqlite/0001_ee.sql` | `ee_*` tables for SQLite and Cloudflare D1 |
| `crates/fr-ee/src/lib.rs` | Crate entry point and public exports |
| `crates/fr-ee/src/license.rs` | Ed25519 licence verification, grace period and feature flags |
| `crates/fr-ee/src/plans.rs` | Plan per organization, features per plan and audit-log retention limits |
| `crates/fr-ee/src/access.rs` | API v2 scope catalogue, custom-role rules and role ranking |
| `crates/fr-ee/src/sso/` | SAML 2.0 service provider, OpenID Connect relying party and domain verification |
| `crates/fr-ee/src/scim/` | SCIM 2.0 filters, PATCH, resource shapes and provisioning |
| `crates/fr-ee/src/exports.rs` | Signed compliance exports |
| `crates/fr-ee/src/bin/fullrevenue-license.rs` | CLI for licence keypair generation and issuing |

Run the enterprise test suite with `cargo test -p fr-ee`.
