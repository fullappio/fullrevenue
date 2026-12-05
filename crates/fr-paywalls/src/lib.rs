//! `fr-paywalls`: the pure paywall document model, validation, templates and the gallery, ported
//! from `packages/core/src/paywalls` and `packages/core/src/paywall-templates.ts`.
//!
//! No I/O, no clock, no randomness: the editor, the publish route and the SDK route all validate
//! the same JSON document. Unknown fields are ignored, exactly like the SDK decoders.
//!
//! Entry points:
//! - [`validate_paywall`] with [`ValidateOptions`] returns a [`PaywallValidation`].
//! - [`fill_locales`] copies the default locale's strings into locales that lack them.
//! - [`build_paywall`] builds a `classic`, `hero` or `minimal` document from [`PaywallTemplateInput`].
//! - [`gallery::build`] builds one of the ten gallery templates from [`TemplateInput`], with the
//!   metadata `GET /paywall_templates` lists in [`TEMPLATES`].
//! - [`paywall_icon_svg`] and [`icon_name`] serve the built-in icon set.
//! - [`repair_paywall`] turns a lenient document (pasted JSON, a model's output, an old draft) into
//!   one that validates, listing what it changed.
//!
//! Two notes on fidelity:
//! - Countdown dates accept the ISO 8601 forms JavaScript's `Date.parse` reads (date, optional time
//!   with seconds and fraction, `Z` or a numeric offset). The legacy human formats `Date.parse`
//!   also accepts (`"December 31, 2026"`, `"2026/12/31"`) are refused, as the SDK's ISO decoder
//!   would refuse them.
//! - JSON object key order is not preserved (`serde_json`'s default map is sorted), so issue order
//!   can differ from the TypeScript validator's while every issue is identical.

#![forbid(unsafe_code)]

pub mod build;
pub mod designer;
pub mod gallery;
pub mod icons;
mod json;
pub mod repair;
pub mod templates;
pub mod validate;

pub use build::DocBuilder;
pub use gallery::{
    DEFAULT_ICON_BASE, TEMPLATES, TemplateColors, TemplateInput, TemplateMeta, TemplatePackage,
};
pub use icons::{PaywallIcon, icon_name, paywall_icon, paywall_icon_svg, paywall_icons};
pub use repair::{LENIENT_TYPES, RepairColors, RepairOptions, Repaired, repair_paywall};
pub use templates::{PaywallTemplate, PaywallTemplateInput, PaywallTemplatePackage, build_paywall};
pub use validate::{
    COMPONENT_TYPES, MAX_STACK_DEPTH, PaywallIssue, PaywallValidation, ValidateOptions,
    fill_locales, validate_paywall,
};
