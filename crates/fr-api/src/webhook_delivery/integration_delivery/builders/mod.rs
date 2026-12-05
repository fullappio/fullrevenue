//! The 36 partner payload builders, one module per group:
//! - [`core`]: the first ten wired by hand (Slack, Segment, Amplitude, Mixpanel, PostHog, Firebase,
//!   BigQuery, AppsFlyer, Adjust, Meta);
//! - [`analytics`]: mParticle, Statsig, TelemetryDeck (and Superwall's webhook adapter);
//! - [`attribution`]: Asapty, Branch, Google Tag Manager, Kochava, Airbridge, Singular, Tenjin;
//! - [`marketing`]: Airship, Braze, CleverTap, Customer.io, Discord, Intercom, Iterable, OneSignal;
//! - [`webhook`]: the documented-webhook adapter (Appstack, SolarEngine, SplitMetrics, Superwall);
//! - [`connections`]: the connections that send no events (AdMob, Apple Search Ads, the Intercom
//!   inbox, Zendesk);
//! - [`catalog`]: which steps each kind sends, its default names, and `responseError`.
//!
//! Sources, ported literally: `packages/core/src/integrations/*.ts`.

pub mod analytics;
pub mod attribution;
pub mod catalog;
pub mod connections;
pub mod core;
pub mod marketing;
pub mod webhook;

// The group modules reach the shared types and helpers through `super::…`.
pub use super::common;
pub use super::{BuildInput, EventContext, OutRequest, Plan, json_request, request, skip};
