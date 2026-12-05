//! The MCP tools and their mapping to REST API v2 requests.
//!
//! Names, titles, descriptions and argument schemas follow the TypeScript MCP
//! server (`crates/fr-mcp/src/tools.ts`) where the same tool exists, so a
//! prompt written for the hosted server keeps working here. The additions are
//! the read tools the v2 API already serves (charts, transactions, catalog
//! details, webhooks, experiments, audiences, growth reports and exports) and
//! the write tools whose endpoints exist in `crates/fr-api`:
//!
//! - reads are [`FullRevenueApi::get`], writes are [`FullRevenueApi::post`];
//! - `get-setup-health` is the Rust name for the TypeScript `get-project-health`
//!   (same `GET .../setup_health` call);
//! - `list-charts` reads the shared chart catalog in `fr_charts` instead of a
//!   route, because the API has no chart-list endpoint;
//! - every project tool takes an optional `project_id`, resolved through
//!   `GET /v2/projects`; `list-projects` and `list-charts` are account- and
//!   catalog-level and take none.
//!
//! Each tool parses its arguments with `serde` (unknown fields are refused),
//! validates ranges explicitly so the model gets a sentence rather than a serde
//! path, builds one request, and returns the API's JSON unchanged. The tests
//! pin the request mapping, the schemas (a committed snapshot), the validation
//! and the error mapping; they use [`crate::test_support::FakeApi`] and never
//! open a socket.
//!
//! Write tools are only the ones `crates/fr-api` serves today: experiment
//! start/pause and webhook delivery retry. Grants, revokes, catalog creation,
//! attaching products, setting the current offering and StoreKit imports exist
//! only in the TypeScript API and are documented as gaps in the crate README.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::api::{ApiError, FullRevenueApi};

mod read;
mod write;

#[cfg(test)]
mod tests;

/// Every tool name, in registry order.
pub const TOOL_NAMES: [&str; 42] = [
    "list-projects",
    "get-setup-health",
    "get-metrics",
    "list-apps",
    "get-app",
    "list-products",
    "get-product",
    "list-entitlements",
    "get-entitlement",
    "list-offerings",
    "get-offering",
    "list-customers",
    "get-customer",
    "list-transactions",
    "list-customer-events",
    "list-customer-subscriptions",
    "list-customer-purchases",
    "list-charts",
    "get-chart",
    "get-chart-options",
    "list-saved-charts",
    "get-saved-chart",
    "list-webhooks",
    "list-webhook-integrations",
    "get-webhook-integration",
    "list-webhook-deliveries",
    "get-webhook-delivery",
    "list-experiments",
    "get-experiment",
    "get-experiment-results",
    "list-audiences",
    "get-audience",
    "list-audience-filter-options",
    "get-ads-overview",
    "get-attribution-report",
    "get-benchmarks",
    "list-exports",
    "get-export",
    "get-latest-export",
    "start-experiment",
    "pause-experiment",
    "retry-webhook-delivery",
];

/// The write tools, annotated `readOnlyHint: false`.
pub const WRITE_TOOL_NAMES: [&str; 3] = [
    "start-experiment",
    "pause-experiment",
    "retry-webhook-delivery",
];

const PROJECT_ID_DOC: &str =
    "FullRevenue project id (proj...). Optional when the key or account has exactly one project.";
const CURSOR_DOC: &str = "Cursor: the id of the last item of the previous page (from next_page).";
const LIMIT_20_DOC: &str = "Page size, 1 to 100 (default 20).";
const LIMIT_100_DOC: &str = "Page size, 1 to 100 (default 100).";
const ENVIRONMENT_DOC: &str =
    "Default production; sandbox shows Test Store and App Store/Play sandbox purchases.";

/// Metrics accepted by `get-metrics`; the API names them in `snake_case`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// Customers currently in a trial.
    ActiveTrials,
    /// Customers with access through an auto-renewing subscription.
    ActiveSubscriptions,
    /// Monthly recurring revenue.
    Mrr,
    /// Revenue in the selected period.
    Revenue,
    /// Customers seen for the first time.
    NewCustomers,
    /// Customers active in the period.
    ActiveUsers,
}

impl Metric {
    /// Every accepted metric, in schema order.
    pub const ALL: [Metric; 6] = [
        Metric::ActiveTrials,
        Metric::ActiveSubscriptions,
        Metric::Mrr,
        Metric::Revenue,
        Metric::NewCustomers,
        Metric::ActiveUsers,
    ];

    /// The wire name used by `GET .../metrics/history?metric=`.
    pub fn as_str(self) -> &'static str {
        match self {
            Metric::ActiveTrials => "active_trials",
            Metric::ActiveSubscriptions => "active_subscriptions",
            Metric::Mrr => "mrr",
            Metric::Revenue => "revenue",
            Metric::NewCustomers => "new_customers",
            Metric::ActiveUsers => "active_users",
        }
    }
}

/// The two environments the API reports separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    /// Real purchases.
    Production,
    /// Test Store, App Store sandbox and Play licence-test purchases.
    Sandbox,
}

impl Environment {
    /// The wire name used by the `environment` query parameter.
    pub fn as_str(self) -> &'static str {
        match self {
            Environment::Production => "production",
            Environment::Sandbox => "sandbox",
        }
    }
}

/// One tool as the MCP `tools/list` response shows it, plus its schema.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    /// The tool name the model calls.
    pub name: &'static str,
    /// A human-readable title.
    pub title: &'static str,
    /// What the tool does; written for a model.
    pub description: &'static str,
    /// A closed JSON Schema object (`additionalProperties: false`).
    pub input_schema: Value,
    /// MCP annotations: reads are read-only, writes say so.
    pub annotations: ToolAnnotations,
}

impl ToolSpec {
    /// Converts this specification into the SDK's [`Tool`] type.
    pub fn tool(&self) -> Tool {
        let schema = self
            .input_schema
            .as_object()
            .expect("every tool schema is a JSON object")
            .clone();
        Tool::new(self.name, self.description, schema)
            .with_title(self.title)
            .with_annotations(self.annotations.clone())
    }
}

/// The tool registry.
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    tools: Vec<ToolSpec>,
}

impl ToolRegistry {
    /// Every tool, in a stable order (`TOOL_NAMES`).
    pub fn all() -> Self {
        Self {
            tools: vec![
                ToolSpec {
                    name: "list-projects",
                    title: "List projects",
                    description: "Every project this key can read, with its id and name. Use it when a tool asked for project_id: the key may see more than one project.",
                    input_schema: object_with(
                        vec![
                            ("limit", integer_property(LIMIT_100_DOC, 1, 100, 100)),
                            ("starting_after", string_property(CURSOR_DOC)),
                        ],
                        &[],
                    ),
                    annotations: read_only_annotations("List projects"),
                },
                ToolSpec {
                    name: "get-setup-health",
                    title: "Get setup health",
                    description: "Setup health in one call: for each app whether the store credentials work and notifications arrive, plus whether webhooks are being delivered. Use it first when something looks wrong.",
                    input_schema: object_with(
                        vec![("project_id", id_property(PROJECT_ID_DOC))],
                        &[],
                    ),
                    annotations: read_only_annotations("Get setup health"),
                },
                ToolSpec {
                    name: "get-metrics",
                    title: "Get revenue metrics",
                    description: "Without metric: the overview cards (MRR, revenue, active subscriptions, active trials, new customers, active customers, last 28 days, USD). With metric: that metric's daily history over `days` days.",
                    input_schema: object_with(
                        vec![
                            ("project_id", id_property(PROJECT_ID_DOC)),
                            (
                                "metric",
                                enum_property(
                                    &[
                                        "active_trials",
                                        "active_subscriptions",
                                        "mrr",
                                        "revenue",
                                        "new_customers",
                                        "active_users",
                                    ],
                                    "Leave out for the overview.",
                                ),
                            ),
                            (
                                "days",
                                integer_property(
                                    "History length in days (default 28). Only with metric.",
                                    1,
                                    366,
                                    28,
                                ),
                            ),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                        ],
                        &[],
                    ),
                    annotations: read_only_annotations("Get revenue metrics"),
                },
                ToolSpec {
                    name: "list-apps",
                    title: "List apps",
                    description: "The project's apps, with their store type and identifiers. Products and transactions carry an app id; use this list to read the names behind them.",
                    input_schema: page_schema(vec![], LIMIT_100_DOC, 100),
                    annotations: read_only_annotations("List apps"),
                },
                ToolSpec {
                    name: "get-app",
                    title: "Get app",
                    description: "One app by id: its store type, bundle id or package name, notification forwarding and public SDK key.",
                    input_schema: detail_schema(
                        vec![("app_id", id_property("The app id (app...)."))],
                        &["app_id"],
                    ),
                    annotations: read_only_annotations("Get app"),
                },
                ToolSpec {
                    name: "list-products",
                    title: "List products",
                    description: "Lists the project's products (store product ids per app), optionally for one app.",
                    input_schema: page_schema(
                        vec![("app_id", id_property("Only this app's products."))],
                        LIMIT_100_DOC,
                        100,
                    ),
                    annotations: read_only_annotations("List products"),
                },
                ToolSpec {
                    name: "get-product",
                    title: "Get product",
                    description: "One product by id, optionally with its app, its indicative price and its store details. Attached offerings and entitlements come from list-entitlements and list-offerings.",
                    input_schema: detail_schema(
                        vec![
                            ("product_id", id_property("The product id (prod...).")),
                            (
                                "expand",
                                expand_property(
                                    &["app", "indicative_price", "store_details"],
                                    "Extra members to embed in the answer.",
                                ),
                            ),
                        ],
                        &["product_id"],
                    ),
                    annotations: read_only_annotations("Get product"),
                },
                ToolSpec {
                    name: "list-entitlements",
                    title: "List entitlements",
                    description: "The project's access entitlements. Use get-entitlement with expand product to see which products grant one, or list-offerings to see what the SDK sells.",
                    input_schema: page_schema(
                        vec![(
                            "expand",
                            expand_property(
                                &["items.product"],
                                "Embed the products attached to each entitlement.",
                            ),
                        )],
                        LIMIT_100_DOC,
                        100,
                    ),
                    annotations: read_only_annotations("List entitlements"),
                },
                ToolSpec {
                    name: "get-entitlement",
                    title: "Get entitlement",
                    description: "One entitlement by id, optionally with the products attached to it. This is the access name a customer holds, such as pro or premium.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "entitlement_id",
                                id_property("The entitlement id (entl...)."),
                            ),
                            (
                                "expand",
                                expand_property(
                                    &["product"],
                                    "Embed the products that grant this entitlement.",
                                ),
                            ),
                        ],
                        &["entitlement_id"],
                    ),
                    annotations: read_only_annotations("Get entitlement"),
                },
                ToolSpec {
                    name: "list-offerings",
                    title: "List offerings",
                    description: "Lists the project's offerings with their packages and each package's products. The current offering (is_current) is what the SDK shows by default.",
                    input_schema: page_schema(vec![], LIMIT_100_DOC, 100),
                    annotations: read_only_annotations("List offerings"),
                },
                ToolSpec {
                    name: "get-offering",
                    title: "Get offering",
                    description: "One offering with its packages and each package's products by default. is_current marks the offering the SDK returns when no placement or targeting rule applies.",
                    input_schema: detail_schema(
                        vec![
                            ("offering_id", id_property("The offering id (ofrng...).")),
                            (
                                "expand",
                                expand_property(
                                    &["package", "package.product"],
                                    "Default both: packages, and the products attached to them.",
                                ),
                            ),
                        ],
                        &["offering_id"],
                    ),
                    annotations: read_only_annotations("Get offering"),
                },
                ToolSpec {
                    name: "list-customers",
                    title: "Find customers",
                    description: "Newest customers first, or a search: an exact app user id, the $email attribute, or a store transaction id. Use it to find who a support request is about, then call get-customer.",
                    input_schema: page_schema(
                        vec![(
                            "search",
                            string_property(
                                "App user id, email or store transaction id (exact match).",
                            ),
                        )],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("Find customers"),
                },
                ToolSpec {
                    name: "get-customer",
                    title: "Get customer",
                    description: "Looks up a customer by app user id: active entitlements, attributes, subscriptions (gives_access says whether each one grants access now) and one-time purchases.",
                    input_schema: detail_schema(
                        vec![(
                            "customer_id",
                            id_property("The app user id (any alias works)."),
                        )],
                        &["customer_id"],
                    ),
                    annotations: read_only_annotations("Get customer"),
                },
                ToolSpec {
                    name: "list-transactions",
                    title: "List transactions",
                    description: "Recent store transactions, newest first, optionally for one customer or environment. Each row names its app, product, store, price in USD and customer.",
                    input_schema: page_schema(
                        vec![
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            (
                                "customer",
                                id_property(
                                    "Only this customer's transactions (app user id, any alias).",
                                ),
                            ),
                        ],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("List transactions"),
                },
                ToolSpec {
                    name: "list-customer-events",
                    title: "List customer events",
                    description: "A customer's event timeline, newest first: purchases, renewals, cancellations, billing issues, refunds and paywall events. Use it to explain why access changed.",
                    input_schema: id_page_schema(
                        "customer_id",
                        "The app user id (any alias works).",
                        vec![
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            (
                                "type",
                                array_property(
                                    "Only these event types (for example INITIAL_PURCHASE, RENEWAL); omit for every type except paywall events.",
                                ),
                            ),
                            (
                                "include_paywall_events",
                                boolean_property(
                                    "Include paywall impression, close and cancel events (default false).",
                                ),
                            ),
                        ],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("List customer events"),
                },
                ToolSpec {
                    name: "list-customer-subscriptions",
                    title: "List customer subscriptions",
                    description: "A customer's subscriptions in one environment, with the product, store, state and gives_access. Different from get-customer, which merges the first page with purchases.",
                    input_schema: id_page_schema(
                        "customer_id",
                        "The app user id (any alias works).",
                        vec![(
                            "environment",
                            enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                        )],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("List customer subscriptions"),
                },
                ToolSpec {
                    name: "list-customer-purchases",
                    title: "List customer purchases",
                    description: "A customer's one-time purchases in one environment, with product, store, price and purchase date. Subscriptions are in list-customer-subscriptions.",
                    input_schema: id_page_schema(
                        "customer_id",
                        "The app user id (any alias works).",
                        vec![(
                            "environment",
                            enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                        )],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("List customer purchases"),
                },
                ToolSpec {
                    name: "list-charts",
                    title: "List charts",
                    description: "The chart names get-chart accepts, with display names, groups, units, dimensions and selectors. Read from the shared chart catalog, so it needs no project and makes no API call.",
                    input_schema: object_with(
                        vec![(
                            "group",
                            enum_property(
                                &[
                                    "revenue",
                                    "subscriptions",
                                    "ads",
                                    "ltv",
                                    "customers",
                                    "conversion",
                                    "paywalls",
                                    "trials",
                                    "churn",
                                    "retention",
                                ],
                                "Only charts in this group.",
                            ),
                        )],
                        &[],
                    ),
                    annotations: read_only_annotations("List charts"),
                },
                ToolSpec {
                    name: "get-chart",
                    title: "Get chart data",
                    description: "Runs one chart over a date range and returns its series or cohort table, summary and measure metadata. Filters, segments and selectors come from get-chart-options.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "chart_name",
                                string_property(
                                    "The chart name from list-charts, such as mrr, revenue or churn.",
                                ),
                            ),
                            (
                                "resolution",
                                enum_property(
                                    &["day", "week", "month", "quarter", "year"],
                                    "Bucket size; default is the chart's own (day, or month for cohort tables).",
                                ),
                            ),
                            (
                                "start_date",
                                string_property(
                                    "First day, YYYY-MM-DD. Default 30 days ago (12 months for cohort tables).",
                                ),
                            ),
                            (
                                "end_date",
                                string_property("Last day inclusive, YYYY-MM-DD. Default today."),
                            ),
                            (
                                "currency",
                                enum_property(
                                    &[
                                        "USD", "EUR", "GBP", "AUD", "CAD", "JPY", "BRL", "KRW",
                                        "CNY", "MXN", "SEK", "PLN", "NZD", "CHF",
                                    ],
                                    "Display currency (default USD).",
                                ),
                            ),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            (
                                "filters",
                                chart_filters_property(
                                    "Filters as {name, values}; names come from get-chart-options.",
                                ),
                            ),
                            (
                                "selectors",
                                selector_property(
                                    "Selector values keyed by selector id, such as {\"revenue_type\":\"proceeds\"}.",
                                ),
                            ),
                            (
                                "segment",
                                string_property(
                                    "Split the chart by one dimension from get-chart-options.",
                                ),
                            ),
                            (
                                "limit_num_segments",
                                integer_property(
                                    "Keep the top N segments by the first measure; the rest become Other.",
                                    1,
                                    1000,
                                    10,
                                ),
                            ),
                            (
                                "aggregate",
                                enum_array_property(
                                    &["average", "total"],
                                    "average, total or both: then values is empty and summary holds only these.",
                                ),
                            ),
                            (
                                "realtime",
                                boolean_property(
                                    "Default true: compute from the ledger. false may use daily rollups.",
                                ),
                            ),
                            (
                                "include_annotations",
                                boolean_property(
                                    "Add the chart annotations in the range (default false).",
                                ),
                            ),
                            (
                                "expand_periods",
                                boolean_property(
                                    "Count the whole first period of flow charts (default false).",
                                ),
                            ),
                            (
                                "week_start",
                                string_property(
                                    "First day of weekly buckets: 0 (Sunday) to 6 (Saturday) or a day name.",
                                ),
                            ),
                        ],
                        &["chart_name"],
                    ),
                    annotations: read_only_annotations("Get chart data"),
                },
                ToolSpec {
                    name: "get-chart-options",
                    title: "Get chart options",
                    description: "The filter and segment values, resolutions and selectors a chart accepts in this project. Call it before get-chart when a filter or selector is needed.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "chart_name",
                                string_property("The chart name from list-charts."),
                            ),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                        ],
                        &["chart_name"],
                    ),
                    annotations: read_only_annotations("Get chart options"),
                },
                ToolSpec {
                    name: "list-saved-charts",
                    title: "List saved charts",
                    description: "The chart views the team saved on the Charts page, with their name, chart_name and URL state (range, filters, segment, environment, chart type).",
                    input_schema: page_schema(vec![], LIMIT_100_DOC, 100),
                    annotations: read_only_annotations("List saved charts"),
                },
                ToolSpec {
                    name: "get-saved-chart",
                    title: "Get saved chart",
                    description: "One saved chart view by id: name, chart_name and the stored view. Feed chart_name and the view to get-chart to reproduce it.",
                    input_schema: detail_schema(
                        vec![("saved_chart_id", id_property("The saved chart id (sc...)."))],
                        &["saved_chart_id"],
                    ),
                    annotations: read_only_annotations("Get saved chart"),
                },
                ToolSpec {
                    name: "list-webhooks",
                    title: "List webhook states",
                    description: "Whether webhooks are switched on and delivering in this project, one state per event family. For the configured endpoints use list-webhook-integrations.",
                    input_schema: object_with(
                        vec![("project_id", id_property(PROJECT_ID_DOC))],
                        &[],
                    ),
                    annotations: read_only_annotations("List webhook states"),
                },
                ToolSpec {
                    name: "list-webhook-integrations",
                    title: "List webhook integrations",
                    description: "The project's webhook endpoints with their URL, event types, app filter, environment and enabled switch. Signing secrets are never returned.",
                    input_schema: page_schema(vec![], LIMIT_100_DOC, 100),
                    annotations: read_only_annotations("List webhook integrations"),
                },
                ToolSpec {
                    name: "get-webhook-integration",
                    title: "Get webhook integration",
                    description: "One webhook endpoint by id: URL, event types, app filter, environment and enabled switch. The signing secret is only returned once, when it is created in the dashboard.",
                    input_schema: detail_schema(
                        vec![(
                            "webhook_id",
                            id_property("The webhook integration id (whk...)."),
                        )],
                        &["webhook_id"],
                    ),
                    annotations: read_only_annotations("Get webhook integration"),
                },
                ToolSpec {
                    name: "list-webhook-deliveries",
                    title: "List webhook deliveries",
                    description: "A webhook's delivery log, newest first, with status, HTTP code, attempts and next attempt time. Filter failed or pending deliveries when debugging.",
                    input_schema: id_page_schema(
                        "webhook_id",
                        "The webhook integration id (whk...).",
                        vec![
                            (
                                "status",
                                enum_property(
                                    &["pending", "delivered", "failed", "held"],
                                    "Only deliveries in this state.",
                                ),
                            ),
                            (
                                "paywall_events",
                                boolean_property(
                                    "Only paywall-event deliveries (true) or only non-paywall ones (false).",
                                ),
                            ),
                        ],
                        LIMIT_20_DOC,
                        20,
                    ),
                    annotations: read_only_annotations("List webhook deliveries"),
                },
                ToolSpec {
                    name: "get-webhook-delivery",
                    title: "Get webhook delivery",
                    description: "One delivery with exactly what was sent and what came back: request URL and body, response status and body, each attempt, and a redacted curl command.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "webhook_id",
                                id_property("The webhook integration id (whk...)."),
                            ),
                            ("delivery_id", id_property("The delivery id (whd...).")),
                        ],
                        &["webhook_id", "delivery_id"],
                    ),
                    annotations: read_only_annotations("Get webhook delivery"),
                },
                ToolSpec {
                    name: "list-experiments",
                    title: "List experiments",
                    description: "The project's offering experiments in enrollment order, with status, variants, enrollment percentage and enrolled customers.",
                    input_schema: page_schema(vec![], LIMIT_100_DOC, 100),
                    annotations: read_only_annotations("List experiments"),
                },
                ToolSpec {
                    name: "get-experiment",
                    title: "Get experiment",
                    description: "One experiment by id: status, audience, variants, metrics, schedule and enrollment. Use get-experiment-results for the numbers per variant.",
                    input_schema: detail_schema(
                        vec![("experiment_id", id_property("The experiment id (exp...)."))],
                        &["experiment_id"],
                    ),
                    annotations: read_only_annotations("Get experiment"),
                },
                ToolSpec {
                    name: "get-experiment-results",
                    title: "Get experiment results",
                    description: "Results per variant: customers, conversion, revenue and the primary metric with confidence intervals, chance to beat control and lift. Filters match the dashboard.",
                    input_schema: detail_schema(
                        vec![
                            ("experiment_id", id_property("The experiment id (exp...).")),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            (
                                "paywall",
                                enum_property(
                                    &["all", "viewed", "not_viewed"],
                                    "Paywall exposure filter; default depends on the experiment.",
                                ),
                            ),
                            (
                                "platform",
                                string_property("Only this platform, such as ios or android."),
                            ),
                            (
                                "country",
                                string_property("Only this country code, such as US."),
                            ),
                        ],
                        &["experiment_id"],
                    ),
                    annotations: read_only_annotations("Get experiment results"),
                },
                ToolSpec {
                    name: "list-audiences",
                    title: "List audiences",
                    description: "The project's saved audiences: named condition sets used by targeting rules, experiments and win-back campaigns. All audiences fit in one page.",
                    input_schema: object_with(
                        vec![("project_id", id_property(PROJECT_ID_DOC))],
                        &[],
                    ),
                    annotations: read_only_annotations("List audiences"),
                },
                ToolSpec {
                    name: "get-audience",
                    title: "Get audience",
                    description: "One audience by id with its conditions. Expand stats for a customer count, customer_sample for example members and used_by for the rules and experiments that use it.",
                    input_schema: detail_schema(
                        vec![
                            ("audience_id", id_property("The audience id (aud...).")),
                            (
                                "expand",
                                expand_property(
                                    &["stats", "customer_sample", "used_by"],
                                    "Extra members to compute and embed.",
                                ),
                            ),
                        ],
                        &["audience_id"],
                    ),
                    annotations: read_only_annotations("Get audience"),
                },
                ToolSpec {
                    name: "list-audience-filter-options",
                    title: "List audience filter options",
                    description: "Known values for the audience condition fields, such as media sources, campaigns, countries and products. Pass fields to choose them; omit for attribution fields.",
                    input_schema: detail_schema(
                        vec![(
                            "fields",
                            array_property(
                                "Only these fields, for example [\"country\", \"product\"].",
                            ),
                        )],
                        &[],
                    ),
                    annotations: read_only_annotations("List audience filter options"),
                },
                ToolSpec {
                    name: "get-ads-overview",
                    title: "Get ads overview",
                    description: "Ad revenue, impressions, eCPM and ARPDAU over 7, 28, 90 days or 12 months, with the previous period and per-network breakdown. FullRevenue Ads extension.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "range",
                                enum_property(
                                    &["7d", "28d", "90d", "12m"],
                                    "Period to aggregate (default 28d).",
                                ),
                            ),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            ("app_id", id_property("Only this app.")),
                        ],
                        &[],
                    ),
                    annotations: read_only_annotations("Get ads overview"),
                },
                ToolSpec {
                    name: "get-attribution-report",
                    title: "Get attribution report",
                    description: "New customers and revenue by media source, campaign, ad group or keyword over a date range, with the rows and the total. Rows without attribution are labelled.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "group_by",
                                enum_property(
                                    &["media_source", "campaign", "ad_group", "keyword"],
                                    "Dimension to group by (default campaign).",
                                ),
                            ),
                            (
                                "environment",
                                enum_property(&["production", "sandbox"], ENVIRONMENT_DOC),
                            ),
                            (
                                "start_date",
                                string_property("First day, YYYY-MM-DD. Default 30 days ago."),
                            ),
                            (
                                "end_date",
                                string_property("Last day inclusive, YYYY-MM-DD. Default today."),
                            ),
                            (
                                "media_source",
                                string_property(
                                    "Only this media source; \"No attribution\" keeps only unattributed rows.",
                                ),
                            ),
                        ],
                        &[],
                    ),
                    annotations: read_only_annotations("Get attribution report"),
                },
                ToolSpec {
                    name: "get-benchmarks",
                    title: "Get benchmarks",
                    description: "The project's metrics against similar apps: percentile standing per metric, the peer group and the opportunity list. A FullRevenue Cloud feature; self-hosted servers answer available=false.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "category",
                                string_property(
                                    "Peer category to compare with, from the answer's categories; omit for the project's saved one.",
                                ),
                            ),
                            (
                                "platform",
                                enum_property(&["ios", "android"], "Only this platform's peers."),
                            ),
                            (
                                "country",
                                string_property(
                                    "Two-letter country code to compare within, such as US.",
                                ),
                            ),
                        ],
                        &[],
                    ),
                    annotations: read_only_annotations("Get benchmarks"),
                },
                ToolSpec {
                    name: "list-exports",
                    title: "List exports",
                    description: "The project's full-archive exports, newest first, with status, progress, size and the signed download URL. Requires a key with the project read_write scope.",
                    input_schema: object_with(
                        vec![("project_id", id_property(PROJECT_ID_DOC))],
                        &[],
                    ),
                    annotations: read_only_annotations("List exports"),
                },
                ToolSpec {
                    name: "get-export",
                    title: "Get export",
                    description: "One export by id: status, tables and files written, checksums, and the signed download URL while it is ready. Requires a key with the project read_write scope.",
                    input_schema: detail_schema(
                        vec![("export_id", id_property("The export id (exp_...)."))],
                        &["export_id"],
                    ),
                    annotations: read_only_annotations("Get export"),
                },
                ToolSpec {
                    name: "get-latest-export",
                    title: "Get latest export",
                    description: "The most recent full-archive export of the project, or a 404 when there is none. Requires a key with the project read_write scope.",
                    input_schema: object_with(
                        vec![("project_id", id_property(PROJECT_ID_DOC))],
                        &[],
                    ),
                    annotations: read_only_annotations("Get latest export"),
                },
                ToolSpec {
                    name: "start-experiment",
                    title: "Start experiment",
                    description: "Starts a draft experiment, or resumes a paused one, so new customers join its variants. Fails with 409 when the experiment changed state since it was read.",
                    input_schema: detail_schema(
                        vec![("experiment_id", id_property("The experiment id (exp...)."))],
                        &["experiment_id"],
                    ),
                    annotations: write_annotations("Start experiment"),
                },
                ToolSpec {
                    name: "pause-experiment",
                    title: "Pause experiment",
                    description: "Pauses a running experiment: enrolled customers keep their variant and nobody new joins. Start resumes it; stop ends it for good.",
                    input_schema: detail_schema(
                        vec![("experiment_id", id_property("The experiment id (exp...)."))],
                        &["experiment_id"],
                    ),
                    annotations: write_annotations("Pause experiment"),
                },
                ToolSpec {
                    name: "retry-webhook-delivery",
                    title: "Retry webhook delivery",
                    description: "Queues one failed or held webhook delivery again with the same payload and event id. Fails with 409 while the delivery is being sent; retry after a minute.",
                    input_schema: detail_schema(
                        vec![
                            (
                                "webhook_id",
                                id_property("The webhook integration id (whk...)."),
                            ),
                            ("delivery_id", id_property("The delivery id (whd...).")),
                        ],
                        &["webhook_id", "delivery_id"],
                    ),
                    annotations: write_annotations("Retry webhook delivery"),
                },
            ],
        }
    }

    /// Every specification, in registry order.
    pub fn specs(&self) -> &[ToolSpec] {
        &self.tools
    }

    /// Looks a tool up by name.
    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    /// The `tools/list` payload.
    pub fn tools(&self) -> Vec<Tool> {
        self.tools.iter().map(ToolSpec::tool).collect()
    }

    /// The registry as JSON, in the same shape `tools/list` uses. `--selftest --json`
    /// prints it and the snapshot test compares it with `tests/snapshots/tools.json`.
    pub fn json(&self) -> Value {
        Value::Array(
            self.tools
                .iter()
                .map(|spec| {
                    serde_json::to_value(spec.tool()).expect("a tool definition is serializable")
                })
                .collect(),
        )
    }

    /// Runs one tool.
    ///
    /// Argument problems are [`ToolError::Invalid`] (JSON-RPC `-32602`); API and
    /// transport failures are [`ToolError::Api`] (an MCP tool result with
    /// `isError: true`, so the model sees the API's wording).
    pub async fn call(
        &self,
        name: &str,
        args: Option<&JsonObject>,
        api: &dyn FullRevenueApi,
    ) -> Result<Value, ToolError> {
        match name {
            "list-projects" => read::list_projects(args, api).await,
            "get-setup-health" => read::get_setup_health(args, api).await,
            "get-metrics" => read::get_metrics(args, api).await,
            "list-apps" => read::list_apps(args, api).await,
            "get-app" => read::get_app(args, api).await,
            "list-products" => read::list_products(args, api).await,
            "get-product" => read::get_product(args, api).await,
            "list-entitlements" => read::list_entitlements(args, api).await,
            "get-entitlement" => read::get_entitlement(args, api).await,
            "list-offerings" => read::list_offerings(args, api).await,
            "get-offering" => read::get_offering(args, api).await,
            "list-customers" => read::list_customers(args, api).await,
            "get-customer" => read::get_customer(args, api).await,
            "list-transactions" => read::list_transactions(args, api).await,
            "list-customer-events" => read::list_customer_events(args, api).await,
            "list-customer-subscriptions" => read::list_customer_subscriptions(args, api).await,
            "list-customer-purchases" => read::list_customer_purchases(args, api).await,
            "list-charts" => read::list_charts(args, api).await,
            "get-chart" => read::get_chart(args, api).await,
            "get-chart-options" => read::get_chart_options(args, api).await,
            "list-saved-charts" => read::list_saved_charts(args, api).await,
            "get-saved-chart" => read::get_saved_chart(args, api).await,
            "list-webhooks" => read::list_webhooks(args, api).await,
            "list-webhook-integrations" => read::list_webhook_integrations(args, api).await,
            "get-webhook-integration" => read::get_webhook_integration(args, api).await,
            "list-webhook-deliveries" => read::list_webhook_deliveries(args, api).await,
            "get-webhook-delivery" => read::get_webhook_delivery(args, api).await,
            "list-experiments" => read::list_experiments(args, api).await,
            "get-experiment" => read::get_experiment(args, api).await,
            "get-experiment-results" => read::get_experiment_results(args, api).await,
            "list-audiences" => read::list_audiences(args, api).await,
            "get-audience" => read::get_audience(args, api).await,
            "list-audience-filter-options" => read::list_audience_filter_options(args, api).await,
            "get-ads-overview" => read::get_ads_overview(args, api).await,
            "get-attribution-report" => read::get_attribution_report(args, api).await,
            "get-benchmarks" => read::get_benchmarks(args, api).await,
            "list-exports" => read::list_exports(args, api).await,
            "get-export" => read::get_export(args, api).await,
            "get-latest-export" => read::get_latest_export(args, api).await,
            "start-experiment" => write::start_experiment(args, api).await,
            "pause-experiment" => write::pause_experiment(args, api).await,
            "retry-webhook-delivery" => write::retry_webhook_delivery(args, api).await,
            other => {
                let known = self
                    .tools
                    .iter()
                    .map(|tool| tool.name)
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(ToolError::invalid(format!(
                    "unknown tool \"{other}\". Known tools: {known}."
                )))
            }
        }
    }
}

/// Why a tool call failed.
#[derive(Debug)]
pub enum ToolError {
    /// The arguments do not satisfy the tool's schema; the caller must fix them.
    Invalid(String),
    /// The API or the network failed while the tool ran.
    Api(ApiError),
}

impl ToolError {
    /// Builds an argument error.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    /// The API error, when this is one.
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => write!(f, "Invalid arguments: {message}"),
            Self::Api(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ToolError {}

impl From<ApiError> for ToolError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

// ---------------------------------------------------------------------------
// Schemas
// ---------------------------------------------------------------------------

fn read_only_annotations(title: &str) -> ToolAnnotations {
    ToolAnnotations::from_raw(
        Some(title.to_owned()),
        Some(true),
        Some(false),
        Some(true),
        Some(false),
    )
}

fn write_annotations(title: &str) -> ToolAnnotations {
    ToolAnnotations::from_raw(
        Some(title.to_owned()),
        Some(false),
        Some(false),
        Some(false),
        Some(false),
    )
}

fn object_with(properties: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert(
        "properties".to_owned(),
        Value::Object(
            properties
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        ),
    );
    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }
    schema.insert("additionalProperties".to_owned(), json!(false));
    Value::Object(schema)
}

/// A list tool: `project_id`, extra filters, `limit` and `starting_after`.
fn page_schema(extra: Vec<(&str, Value)>, limit_doc: &str, default: i64) -> Value {
    let mut properties = vec![("project_id", id_property(PROJECT_ID_DOC))];
    properties.extend(extra);
    properties.push(("limit", integer_property(limit_doc, 1, 100, default)));
    properties.push(("starting_after", string_property(CURSOR_DOC)));
    object_with(properties, &[])
}

/// A detail tool: `project_id` plus the id members and any extras.
fn detail_schema(extra: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut properties = vec![("project_id", id_property(PROJECT_ID_DOC))];
    properties.extend(extra);
    object_with(properties, required)
}

/// A list nested under one id: `project_id`, the parent id, extra filters, then pagination.
fn id_page_schema(
    id_name: &str,
    id_doc: &str,
    extra: Vec<(&str, Value)>,
    limit_doc: &str,
    default: i64,
) -> Value {
    let mut properties = vec![
        ("project_id", id_property(PROJECT_ID_DOC)),
        (id_name, id_property(id_doc)),
    ];
    properties.extend(extra);
    properties.push(("limit", integer_property(limit_doc, 1, 100, default)));
    properties.push(("starting_after", string_property(CURSOR_DOC)));
    object_with(properties, &[id_name])
}

fn string_property(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn boolean_property(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn array_property(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

fn enum_array_property(values: &[&str], description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "string", "enum": values },
        "uniqueItems": true,
        "description": description,
    })
}

fn chart_filters_property(description: &str) -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "minLength": 1 },
                "values": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                },
            },
            "required": ["name", "values"],
            "additionalProperties": false,
        },
        "description": description,
    })
}

fn selector_property(description: &str) -> Value {
    json!({
        "type": "object",
        "additionalProperties": { "type": "string" },
        "description": description,
    })
}

fn id_property(description: &str) -> Value {
    json!({ "type": "string", "minLength": 1, "description": description })
}

fn enum_property(values: &[&str], description: &str) -> Value {
    json!({ "type": "string", "enum": values, "description": description })
}

fn expand_property(values: &[&str], description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "string", "enum": values },
        "uniqueItems": true,
        "description": description,
    })
}

fn integer_property(description: &str, minimum: i64, maximum: i64, default: i64) -> Value {
    json!({
        "type": "integer",
        "minimum": minimum,
        "maximum": maximum,
        "default": default,
        "description": description,
    })
}

// ---------------------------------------------------------------------------
// Argument parsing and validation
// ---------------------------------------------------------------------------

fn parse_args<T: DeserializeOwned>(args: Option<&JsonObject>) -> Result<T, ToolError> {
    let value = Value::Object(args.cloned().unwrap_or_default());
    serde_json::from_value(value)
        .map_err(|error| ToolError::invalid(format!("invalid arguments: {error}")))
}

fn parse_metric(value: Option<&str>) -> Result<Option<Metric>, ToolError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if let Some(metric) = Metric::ALL.iter().find(|metric| metric.as_str() == value) {
        return Ok(Some(*metric));
    }
    let expected = Metric::ALL
        .iter()
        .map(|metric| metric.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Err(ToolError::invalid(format!(
        "metric must be one of {expected}; got \"{value}\"."
    )))
}

fn parse_environment(value: Option<&str>) -> Result<Option<Environment>, ToolError> {
    match value {
        None => Ok(None),
        Some("production") => Ok(Some(Environment::Production)),
        Some("sandbox") => Ok(Some(Environment::Sandbox)),
        Some(other) => Err(ToolError::invalid(format!(
            "environment must be \"production\" or \"sandbox\"; got \"{other}\"."
        ))),
    }
}

fn parse_days(days: Option<i64>) -> Result<Option<u32>, ToolError> {
    match days {
        None => Ok(None),
        Some(days) if (1..=366).contains(&days) => Ok(Some(days as u32)),
        Some(_) => Err(ToolError::invalid("days must be between 1 and 366.")),
    }
}

fn parse_limit(limit: Option<i64>, default: u32) -> Result<u32, ToolError> {
    match limit {
        None => Ok(default),
        Some(limit) if (1..=100).contains(&limit) => Ok(limit as u32),
        Some(_) => Err(ToolError::invalid("limit must be between 1 and 100.")),
    }
}

fn require_non_blank(value: &str, param: &str) -> Result<(), ToolError> {
    if value.trim().is_empty() {
        Err(ToolError::invalid(format!("{param} must not be empty.")))
    } else {
        Ok(())
    }
}

/// Validates and appends an `expand` list; values are comma-joined as the API reads them.
fn push_expand(
    query: &mut Vec<(String, String)>,
    expand: Option<&[String]>,
    allowed: &[&str],
    default: &[&str],
) -> Result<(), ToolError> {
    let values: Vec<&str> = match expand {
        Some(values) => values.iter().map(String::as_str).collect(),
        None => default.to_vec(),
    };
    for value in &values {
        if !allowed.contains(value) {
            return Err(ToolError::invalid(format!(
                "expand must only contain {}; got \"{value}\".",
                allowed.join(", ")
            )));
        }
    }
    if !values.is_empty() {
        push(query, "expand", values.join(","));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Request mapping
// ---------------------------------------------------------------------------

fn push(query: &mut Vec<(String, String)>, key: &str, value: impl Into<String>) {
    query.push((key.to_owned(), value.into()));
}

fn push_optional(query: &mut Vec<(String, String)>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        push(query, key, value);
    }
}

/// `limit` first, then the cursor; empty cursors are omitted.
fn page_query(limit: u32, starting_after: Option<&str>) -> Vec<(String, String)> {
    let mut query = vec![("limit".to_owned(), limit.to_string())];
    if let Some(cursor) = starting_after.filter(|cursor| !cursor.trim().is_empty()) {
        push(&mut query, "starting_after", cursor);
    }
    query
}

/// `/v2/projects/{project}/{suffix}` with the project id percent-encoded.
fn project_path(project: &str, suffix: &str) -> String {
    format!("/v2/projects/{}/{}", encode_path_segment(project), suffix)
}

/// Resolves the project to read: the explicit id, or the only project the key sees.
async fn resolve_project(
    api: &dyn FullRevenueApi,
    project_id: Option<String>,
) -> Result<String, ToolError> {
    if let Some(project_id) = project_id {
        require_non_blank(&project_id, "project_id")?;
        return Ok(project_id);
    }

    let query = [("limit".to_owned(), "100".to_owned())];
    let value = api.get("/v2/projects", &query).await?;
    let projects = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ApiError::new(
                502,
                "invalid_response",
                "GET /v2/projects did not return a list.",
            )
        })?;

    if projects.len() == 1 {
        let id = projects[0]
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApiError::new(
                    502,
                    "invalid_response",
                    "GET /v2/projects returned a project without an id.",
                )
            })?;
        return Ok(id.to_owned());
    }
    if projects.is_empty() {
        return Err(ApiError::new(
            404,
            "resource_missing",
            "This key has no project. Create one in the FullRevenue dashboard.",
        )
        .into());
    }

    let names = projects
        .iter()
        .filter_map(|project| {
            let id = project.get("id").and_then(Value::as_str)?;
            Some(match project.get("name").and_then(Value::as_str) {
                Some(name) => format!("{id} \"{name}\""),
                None => id.to_owned(),
            })
        })
        .collect::<Vec<_>>();
    Err(ApiError::new(
        400,
        "parameter_error",
        format!(
            "project_id is required: this account has {} projects ({}).",
            projects.len(),
            names.join(", ")
        ),
    )
    .with_param("project_id")
    .into())
}

/// Percent-encodes one path segment, leaving RFC 3986 unreserved characters alone.
/// App user ids may contain `/`, `?`, `#` or spaces; all of them must stay data.
pub fn encode_path_segment(value: &str) -> String {
    const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(value, PATH_SEGMENT).to_string()
}
