//! `fr-ee`: FullRevenue Enterprise (`ee/`), under `ee/LICENSE`, never imported by the AGPL core.
//!
//! Blocks ported so far:
//! - [`license`]: licence keys (`ee/server/license.ts`).
//! - [`sso`]: SAML 2.0 service provider, OpenID Connect relying party and verified email domains
//!   (`ee/server/sso/`).
//! - [`scim`]: SCIM 2.0 filters, PATCH, resource shapes and pure provisioning decisions
//!   (`ee/server/scim/`); the database and HTTP glue remains in TypeScript.
//! - [`access`]: the API v2 scope catalogue, custom-role rules and role ranking
//!   (`ee/server/access.ts`, `ee/server/util.ts`).
//! - [`plans`]: Cloud plan features and gates (`ee/server/plans.ts`, billing `plans.ts`).

#![forbid(unsafe_code)]

pub mod access;
pub mod exports;
pub mod license;
pub mod plans;
pub mod scim;
pub mod sso;

/// An enterprise feature name (`FEATURES` is the closed list).
pub type Feature = String;

pub use license::{
    FEATURES, GRACE_DAYS, LicenseMode, LicensePayload, LicenseState, check_license, issue_license,
};
