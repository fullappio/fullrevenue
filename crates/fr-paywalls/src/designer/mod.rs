//! The AI paywall designer (`packages/core/src/paywalls/designer`): a brief, a typed design, a
//! compiler to the components JSON, a checker and the pipeline that runs them against a model.
//! Everything here is pure; the model is the [`run::JsonModel`] seam the server implements.

pub mod check;
pub mod color;
pub mod compile;
pub mod normalize;
pub mod prompt;
pub mod run;
pub mod schema;

pub use check::{DesignIssue, check_design, contrast_problems, vars_in};
pub use compile::{CompileOptions, Compiled, compile_design};
pub use normalize::{NormalizeInput, normalize_design};
pub use prompt::{
    DesignerInput, OfferingFacts, OfferingRef, PAYWALL_AI_MAX_PROMPT, PackageFacts, PriceFacts,
    ProductFacts, RefineInput, money,
};
pub use run::{
    DesignerError, DesignerResult, JsonAnswer, JsonFuture, JsonModel, JsonRequest, RunOptions,
    StepEvent, Usage, coerce_brief, coerce_design, merge_translations, run_designer,
};
pub use schema::{PaywallBrief, PaywallDesign, brief_schema, design_schema, translation_schema};
