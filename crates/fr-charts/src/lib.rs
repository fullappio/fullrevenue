//! `fr-charts`: the pure chart engine, ported from `packages/core/src/charts`.
//!
//! Periods, dimensions, measures, subscriptions built from the ledger, and the 43 chart definitions
//! live here; the SQL that fills the ledger stays in `fr-api` / `fr-db`. No I/O, no clock.
//!
//! The modules mirror the TypeScript files one for one:
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `time.ts` | [`time`] |
//! | `model.ts` | [`model`] |
//! | `periods.ts` | [`periods`] |
//! | `catalog.ts` | [`catalog`] |
//! | `compute.ts` | [`compute`] |
//! | `run.ts` | [`run`] |
//! | `contributors.ts` | [`contributors`] |
//! | `view.ts` | [`view`] |
//! | `rollup.ts` | [`rollup`] |
//! | `attribution-report.ts` | [`attribution_report`] |
//!
//! Semantics follow the TypeScript exactly: epoch milliseconds (with `f64` where the TypeScript can
//! produce `Infinity`, such as a period with no expiry), `Math.round` through
//! [`fr_core::js::js_round`], and the same string unions for dimensions, measures and selectors.

#![forbid(unsafe_code)]

pub mod attribution_report;
pub mod benchmarks;
pub mod catalog;
pub mod compute;
pub mod contributors;
pub mod model;
pub mod periods;
pub mod rollup;
pub mod run;
pub mod share;
pub mod time;
pub mod view;

pub use attribution_report::{
    AttributionReport, AttributionReportOptions, AttributionReportRow, attribution_report,
};
pub use benchmarks::{
    ALL, BENCHMARK_CATEGORIES, BENCHMARK_METRICS, BenchmarkAggregate, BenchmarkChart,
    BenchmarkContribution, BenchmarkMetricDef, BenchmarkOptions, BenchmarkSlice, Better,
    K_ANONYMITY, K_DECILES, MetricValue, MetricValues, PeerComparison, PeerPercentiles, Standing,
    aggregate_benchmarks, benchmark_metric, benchmark_platform, benchmark_values, benchmark_window,
    compare_to_peers, estimate_percentile, is_category, percentile, project_benchmark_slices,
    rounded_count,
};
pub use catalog::{
    CANCEL_REASONS, CUSTOM_ATTRIBUTE_PREFIX, CUSTOM_ATTRIBUTES_GROUP, ChartDef, Dim, DisplayType,
    GroupId, MeasureDef, SelectorDef, SelectorOption, Shape, Unit, api_chart_names, chart_def,
    custom_attribute_dim, custom_attribute_key, dim_label, dim_label_for, is_custom_attribute_dim,
    supports_dim,
};
pub use compute::{
    ChartOutput, ChartRequest, CohortCell, CohortOutput, CohortPeriod, CohortRow, Frame, Prepared,
    Scale, SeriesOutput, SeriesPoint, compute_chart, has_computation, selector_days,
};
pub use contributors::{
    Contributor, ContributorsResult, Sum, chart_contributors, contributors_measure,
    has_contributors,
};
pub use model::{
    ActivityDay, ChartCustomer, ChartInput, ChartLifecycle, ChartProduct, ChartRefundEvent,
    ChartSdkEvent, ChartSubState, ChartTx, Fx, Gap, LifecycleType, MoveType, Origin, Period,
    ProductIndex, RefundEventKind, Sub, SubMove, TxKind, build_subscriptions, chain_key,
    identity_fx, is_excluded_store, money_of, paid_at, purchase_times, refund_times, sub_moves,
    trial_at,
};
pub use periods::{
    OFFER_TYPE, PeriodDim, PeriodFilter, PeriodTag, PeriodTags, RENEWAL_CYCLE, ad_revenue_tag,
    cycle_id, cycle_label, is_period_dim, offer_label, offer_type_of, period_dim_label,
    period_tags, tag_value, tx_tag,
};
pub use rollup::{
    ROLLUP_VERSION, RollupDay, add_rollup_days, chart_from_rollup, compute_rollup_days,
    compute_rollup_days_with, finish_rollup_days, first_data_day, first_days, is_empty_day,
    is_rollup_chart, new_customer_days, rollup_charts_list, rollup_charts_names, rollup_keys,
};
pub use run::{
    AD_REVENUE_VALUE, ChartFilter, RunOptions, RunResult, SegmentResult, dim_values, restrict,
    run_chart,
};
pub use share::{
    ChartBody, ChartOptionsBody, ChartSnapshot, CohortColumn, CohortSnap, MeasureSnap, PeriodSnap,
    SeriesSnap, SnapshotType, StatSnap, build_snapshot, card_svg, format_tick, format_value,
    gone_html, layout, period_label, plot_svg, share_html,
};
pub use time::{
    Bucket, DAY, DEFAULT_WEEK_START, HOUR, Resolution, add_months, add_periods, buckets,
    buckets_default, day_start, floor_to, iso_day, iso_ms, mrr_factor,
};
pub use view::{
    CHART_TYPES, ChartType, ChartView, Environment, chart_type_for, default_chart_type,
    group_label, is_stacked_type, measure_groups, range_days, stack_period, view_query,
};
