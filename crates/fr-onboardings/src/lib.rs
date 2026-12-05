//! `fr-onboardings`: the pure onboarding flow model, validator, branching engine,
//! attribute extractor, funnel analytics and starter templates.
//!
//! Rules: no I/O, no clock, no randomness. Both the dashboard editor, the publish endpoint,
//! and the SDK runtime validate and evaluate the exact same document.

#![forbid(unsafe_code)]

pub mod engine;
pub mod model;
pub mod templates;
pub mod validate;

pub use engine::{
    AnswerDistribution, FunnelEventInput, OnboardingFunnelReport, ScreenFunnelMetric,
    compute_funnel_report, evaluate_next_screen, extract_paywall_variables,
    extract_subscriber_attributes,
};
pub use model::{
    BLOCK_TYPES, CONDITION_OPS, EXIT_ACTION_KINDS, MAX_SCREENS, OnboardingIssue,
    OnboardingValidation, SCREEN_KINDS,
};
pub use templates::{OnboardingTemplateMeta, TEMPLATES, build_template};
pub use validate::{fill_locales, normalize_for_sdk, validate_onboarding};
