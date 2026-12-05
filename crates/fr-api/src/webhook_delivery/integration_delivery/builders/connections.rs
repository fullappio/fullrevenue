//! The connections that send no lifecycle events: Google AdMob, Apple Search Ads, the Intercom
//! inbox app and Zendesk.
//!
//! Source, ported literally: `packages/core/src/integrations/partners-connections.ts` — each has its
//! own dashboard page (AdMob loads ad units, the help desk apps read the support summary) and its
//! builder answers `skip("This connection sends no events.")`.

use super::{BuildInput, Plan, skip};

/// `none`: this connection sends no events.
pub fn build_connection(_input: &BuildInput<'_>) -> Plan {
    skip("This connection sends no events.")
}
