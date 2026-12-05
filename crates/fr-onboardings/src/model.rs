//! Constants and result structures for onboarding documents.

use serde::{Deserialize, Serialize};

/// Maximum screens allowed in a single onboarding flow.
pub const MAX_SCREENS: usize = 30;

/// Supported screen kinds.
pub const SCREEN_KINDS: [&str; 7] = [
    "welcome",
    "quiz",
    "input",
    "info",
    "loader",
    "permission",
    "paywall_handoff",
];

/// Supported UI block types inside a screen.
pub const BLOCK_TYPES: [&str; 17] = [
    "heading",
    "text",
    "image",
    "icon",
    "video",
    "lottie",
    "single_choice",
    "multi_choice",
    "text_input",
    "slider",
    "date_picker",
    "feature_list",
    "progress_loader",
    "permission_prompt",
    "testimonial",
    "spacer",
    "button",
];

/// Supported conditional transition operators.
pub const CONDITION_OPS: [&str; 8] = [
    "always", "eq", "neq", "in", "contains", "gt", "lt", "exists",
];

/// Supported exit actions when the onboarding completes.
pub const EXIT_ACTION_KINDS: [&str; 4] = ["open_paywall", "close", "url", "custom"];

/// One validation error or warning on an onboarding document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingIssue {
    pub path: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_id: Option<String>,
}

/// Validation result returned by [`crate::validate_onboarding`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingValidation {
    pub valid: bool,
    pub errors: Vec<OnboardingIssue>,
    pub warnings: Vec<OnboardingIssue>,
}
