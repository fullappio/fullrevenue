//! `fr-links`: pure deep-linking and first-party attribution domain logic (Grovs.io-style).
//!
//! Rules: no I/O, no clock, no randomness. Everything here is deterministic so Cloudflare
//! Workers, the native SQLite server, and unit tests behave identically.

#![forbid(unsafe_code)]

pub mod attribution;
pub mod os_files;
pub mod routing;
pub mod validate;

pub use attribution::{
    ClickCandidate, DeviceSignals, MatchResult, MatchType, attribution_attributes,
    fingerprint_hash, hash_ip, match_deferred_click,
};
pub use os_files::{AndroidLinkApp, AppleLinkApp, build_aasa, build_assetlinks};
pub use routing::{
    InterstitialPage, OgMeta, UserAgentKind, build_play_store_referrer_url, classify_user_agent,
    extract_click_id_from_referrer, render_interstitial_html, render_og_html,
};
pub use validate::{
    LinkValidationError, normalize_slug, validate_apple_team_id, validate_domain,
    validate_route_path, validate_scheme, validate_sha256_fingerprint, validate_url,
};
