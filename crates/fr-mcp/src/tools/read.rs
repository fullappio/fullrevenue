//! Read-only tool handlers: argument parsing plus one `GET` per tool.

use std::collections::BTreeMap;

use rmcp::model::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Environment, ToolError, encode_path_segment, page_query, parse_args, parse_days,
    parse_environment, parse_limit, parse_metric, project_path, push, push_expand, push_optional,
    require_non_blank, resolve_project,
};
use crate::api::{ApiError, FullRevenueApi};

/// The charts accepted by `get-chart`, with their display names and members.
const CHART_GROUPS: [&str; 10] = [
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
];

/// Currencies `get-chart` accepts (`CURRENCIES` in the chart route).
const CURRENCIES: [&str; 14] = [
    "USD", "EUR", "GBP", "AUD", "CAD", "JPY", "BRL", "KRW", "CNY", "MXN", "SEK", "PLN", "NZD",
    "CHF",
];

const RESOLUTIONS: [&str; 5] = ["day", "week", "month", "quarter", "year"];
const WEEKDAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListProjectsArgs {
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupHealthArgs {
    project_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GetMetricsArgs {
    project_id: Option<String>,
    metric: Option<String>,
    days: Option<i64>,
    environment: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageArgs {
    project_id: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppArgs {
    project_id: Option<String>,
    app_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductPageArgs {
    project_id: Option<String>,
    app_id: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProductArgs {
    project_id: Option<String>,
    product_id: String,
    expand: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntitlementPageArgs {
    project_id: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
    expand: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntitlementArgs {
    project_id: Option<String>,
    entitlement_id: String,
    expand: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OfferingPageArgs {
    project_id: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OfferingArgs {
    project_id: Option<String>,
    offering_id: String,
    expand: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerPageArgs {
    project_id: Option<String>,
    search: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerArgs {
    project_id: Option<String>,
    customer_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransactionArgs {
    project_id: Option<String>,
    environment: Option<String>,
    customer: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerListArgs {
    project_id: Option<String>,
    customer_id: String,
    environment: Option<String>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerEventsArgs {
    project_id: Option<String>,
    customer_id: String,
    environment: Option<String>,
    #[serde(rename = "type")]
    event_types: Option<Vec<String>>,
    include_paywall_events: Option<bool>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListChartsArgs {
    group: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChartFilter {
    name: String,
    values: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartArgs {
    project_id: Option<String>,
    chart_name: String,
    resolution: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    currency: Option<String>,
    environment: Option<String>,
    filters: Option<Vec<ChartFilter>>,
    selectors: Option<BTreeMap<String, String>>,
    segment: Option<String>,
    limit_num_segments: Option<i64>,
    aggregate: Option<Vec<String>>,
    realtime: Option<bool>,
    include_annotations: Option<bool>,
    expand_periods: Option<bool>,
    week_start: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartOptionsArgs {
    project_id: Option<String>,
    chart_name: String,
    environment: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedChartArgs {
    project_id: Option<String>,
    saved_chart_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookArgs {
    project_id: Option<String>,
    webhook_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookDeliveryPageArgs {
    project_id: Option<String>,
    webhook_id: String,
    status: Option<String>,
    paywall_events: Option<bool>,
    limit: Option<i64>,
    starting_after: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookDeliveryArgs {
    project_id: Option<String>,
    webhook_id: String,
    delivery_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExperimentArgs {
    project_id: Option<String>,
    experiment_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExperimentResultsArgs {
    project_id: Option<String>,
    experiment_id: String,
    environment: Option<String>,
    paywall: Option<String>,
    platform: Option<String>,
    country: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AudienceArgs {
    project_id: Option<String>,
    audience_id: String,
    expand: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AudienceFieldsArgs {
    project_id: Option<String>,
    fields: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdsOverviewArgs {
    project_id: Option<String>,
    range: Option<String>,
    environment: Option<String>,
    app_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttributionArgs {
    project_id: Option<String>,
    group_by: Option<String>,
    environment: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    media_source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BenchmarksArgs {
    project_id: Option<String>,
    category: Option<String>,
    platform: Option<String>,
    country: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportArgs {
    project_id: Option<String>,
    export_id: String,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub(super) async fn list_projects(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ListProjectsArgs = parse_args(args)?;
    let limit = parse_limit(args.limit, 100)?;
    let query = page_query(limit, args.starting_after.as_deref());
    Ok(api.get("/v2/projects", &query).await?)
}

pub(super) async fn get_setup_health(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SetupHealthArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(&project, "setup_health");
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn get_metrics(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: GetMetricsArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let metric = parse_metric(args.metric.as_deref())?;
    let environment = parse_environment(args.environment.as_deref())?;
    let days = parse_days(args.days)?;

    let mut query = Vec::new();
    let path = match metric {
        Some(metric) => {
            push(&mut query, "metric", metric.as_str());
            if let Some(days) = days {
                push(&mut query, "days", days.to_string());
            }
            push_optional(
                &mut query,
                "environment",
                environment.map(Environment::as_str),
            );
            project_path(&project, "metrics/history")
        }
        None => {
            push_optional(
                &mut query,
                "environment",
                environment.map(Environment::as_str),
            );
            project_path(&project, "metrics/overview")
        }
    };
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_apps(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: PageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let query = page_query(
        parse_limit(args.limit, 100)?,
        args.starting_after.as_deref(),
    );
    let path = project_path(&project, "apps");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_app(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: AppArgs = parse_args(args)?;
    require_non_blank(&args.app_id, "app_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!("apps/{}", encode_path_segment(&args.app_id)),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn list_products(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ProductPageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let limit = parse_limit(args.limit, 100)?;

    let mut query = Vec::new();
    if let Some(app_id) = args.app_id.as_deref() {
        require_non_blank(app_id, "app_id")?;
        push(&mut query, "app_id", app_id);
    }
    push(&mut query, "limit", limit.to_string());
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }
    push(&mut query, "expand", "items.app");

    let path = project_path(&project, "products");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_product(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ProductArgs = parse_args(args)?;
    require_non_blank(&args.product_id, "product_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    push_expand(
        &mut query,
        args.expand.as_deref(),
        &["app", "indicative_price", "store_details"],
        &[],
    )?;
    let path = project_path(
        &project,
        &format!("products/{}", encode_path_segment(&args.product_id)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_entitlements(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: EntitlementPageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let limit = parse_limit(args.limit, 100)?;
    let mut query = page_query(limit, args.starting_after.as_deref());
    push_expand(&mut query, args.expand.as_deref(), &["items.product"], &[])?;
    let path = project_path(&project, "entitlements");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_entitlement(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: EntitlementArgs = parse_args(args)?;
    require_non_blank(&args.entitlement_id, "entitlement_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    push_expand(&mut query, args.expand.as_deref(), &["product"], &[])?;
    let path = project_path(
        &project,
        &format!("entitlements/{}", encode_path_segment(&args.entitlement_id)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_offerings(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: OfferingPageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let limit = parse_limit(args.limit, 100)?;

    let mut query = Vec::new();
    push(&mut query, "limit", limit.to_string());
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }
    push(&mut query, "expand", "items.package.product");

    let path = project_path(&project, "offerings");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_offering(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: OfferingArgs = parse_args(args)?;
    require_non_blank(&args.offering_id, "offering_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    push_expand(
        &mut query,
        args.expand.as_deref(),
        &["package", "package.product"],
        &["package", "package.product"],
    )?;
    let path = project_path(
        &project,
        &format!("offerings/{}", encode_path_segment(&args.offering_id)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_customers(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: CustomerPageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let limit = parse_limit(args.limit, 20)?;

    let mut query = Vec::new();
    if let Some(search) = args
        .search
        .as_deref()
        .filter(|search| !search.trim().is_empty())
    {
        push(&mut query, "search", search);
    }
    push(&mut query, "limit", limit.to_string());
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }

    let path = project_path(&project, "customers");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_customer(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: CustomerArgs = parse_args(args)?;
    require_non_blank(&args.customer_id, "customer_id")?;
    let project = resolve_project(api, args.project_id).await?;

    let base = project_path(
        &project,
        &format!("customers/{}", encode_path_segment(&args.customer_id)),
    );
    let expand = [("expand".to_owned(), "attributes".to_owned())];
    let customer = api.get(&base, &expand).await?;

    let subscriptions_path = format!("{base}/subscriptions");
    let purchases_path = format!("{base}/purchases");
    let subscriptions = optional_items(api, &subscriptions_path).await?;
    let purchases = optional_items(api, &purchases_path).await?;

    let Value::Object(mut customer) = customer else {
        return Err(ApiError::new(
            502,
            "invalid_response",
            "GET customer did not return a JSON object.",
        )
        .into());
    };
    customer.insert("subscriptions".to_owned(), subscriptions);
    customer.insert("purchases".to_owned(), purchases);
    Ok(Value::Object(customer))
}

/// A customer's subscriptions and purchases need their own scopes; a key without
/// them still gets the customer, with the API's refusal nested under the field,
/// exactly like the TypeScript server.
async fn optional_items(api: &dyn FullRevenueApi, path: &str) -> Result<Value, ApiError> {
    let query = [("limit".to_owned(), "100".to_owned())];
    match api.get(path, &query).await {
        Ok(value) => Ok(value.get("items").cloned().unwrap_or(Value::Null)),
        Err(error) if error.status == 403 => Ok(json!({ "error": error.message })),
        Err(error) => Err(error),
    }
}

pub(super) async fn list_transactions(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: TransactionArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let environment = parse_environment(args.environment.as_deref())?;

    let mut query = Vec::new();
    push_optional(
        &mut query,
        "environment",
        environment.map(Environment::as_str),
    );
    if let Some(customer) = args
        .customer
        .as_deref()
        .filter(|customer| !customer.trim().is_empty())
    {
        push(&mut query, "customer", customer);
    }
    push(
        &mut query,
        "limit",
        parse_limit(args.limit, 20)?.to_string(),
    );
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }

    let path = project_path(&project, "transactions");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_customer_events(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: CustomerEventsArgs = parse_args(args)?;
    require_non_blank(&args.customer_id, "customer_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let environment = parse_environment(args.environment.as_deref())?;

    let mut query = Vec::new();
    push_optional(
        &mut query,
        "environment",
        environment.map(Environment::as_str),
    );
    if let Some(types) = args.event_types.as_deref() {
        let types: Vec<&str> = types
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .collect();
        if !types.is_empty() {
            push(&mut query, "type", types.join(","));
        }
    }
    if let Some(include) = args.include_paywall_events {
        push(
            &mut query,
            "include_paywall_events",
            if include { "true" } else { "false" },
        );
    }
    push(
        &mut query,
        "limit",
        parse_limit(args.limit, 20)?.to_string(),
    );
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }

    let path = project_path(
        &project,
        &format!(
            "customers/{}/events",
            encode_path_segment(&args.customer_id)
        ),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_customer_subscriptions(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: CustomerListArgs = parse_args(args)?;
    customer_list(args, api, "subscriptions").await
}

pub(super) async fn list_customer_purchases(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: CustomerListArgs = parse_args(args)?;
    customer_list(args, api, "purchases").await
}

async fn customer_list(
    args: CustomerListArgs,
    api: &dyn FullRevenueApi,
    kind: &str,
) -> Result<Value, ToolError> {
    require_non_blank(&args.customer_id, "customer_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let environment = parse_environment(args.environment.as_deref())?;

    let mut query = Vec::new();
    push_optional(
        &mut query,
        "environment",
        environment.map(Environment::as_str),
    );
    push(
        &mut query,
        "limit",
        parse_limit(args.limit, 20)?.to_string(),
    );
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }

    let path = project_path(
        &project,
        &format!(
            "customers/{}/{kind}",
            encode_path_segment(&args.customer_id)
        ),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_charts(
    args: Option<&JsonObject>,
    _api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ListChartsArgs = parse_args(args)?;
    let group = check_enum(args.group.as_deref(), &CHART_GROUPS, "group")?;
    let items: Vec<Value> = fr_charts::catalog::charts()
        .iter()
        .filter(|chart| group.is_none_or(|group| chart.group.as_str() == group))
        .map(|chart| serde_json::to_value(chart).expect("a chart definition is serializable"))
        .collect();
    Ok(json!({ "object": "list", "items": items, "next_page": null }))
}

pub(super) async fn get_chart(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ChartArgs = parse_args(args)?;
    let (chart_name, def) = parse_chart(&args.chart_name)?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    if let Some(resolution) = args.resolution.as_deref() {
        check_enum(Some(resolution), &RESOLUTIONS, "resolution")?;
        push(&mut query, "resolution", resolution);
    }
    if let Some(day) = args.start_date.as_deref() {
        check_day("start_date", day)?;
        push(&mut query, "start_date", day);
    }
    if let Some(day) = args.end_date.as_deref() {
        check_day("end_date", day)?;
        push(&mut query, "end_date", day);
    }
    if let Some(expand) = args.expand_periods {
        push(&mut query, "expand_periods", bool_str(expand));
    }
    if let Some(filters) = args.filters.as_deref() {
        for filter in filters {
            if filter.name.trim().is_empty() {
                return Err(ToolError::invalid("filters[].name must not be empty."));
            }
            if !fr_charts::supports_dim(def, &filter.name) {
                return Err(ToolError::invalid(format!(
                    "filter \"{}\" is not a dimension of {chart_name}. Supported: {}. Use get-chart-options.",
                    filter.name,
                    supported_dims(def)
                )));
            }
            if filter.values.is_empty() {
                return Err(ToolError::invalid(format!(
                    "filters[{}].values must not be empty.",
                    filter.name
                )));
            }
        }
        push(
            &mut query,
            "filters",
            serde_json::to_string(filters).expect("filters serialize"),
        );
    }
    if let Some(selectors) = args.selectors.as_ref() {
        for (id, value) in selectors {
            let Some(selector) = def.selector(id) else {
                return Err(ToolError::invalid(format!(
                    "selector \"{id}\" is not on {chart_name}. Supported: {}.",
                    supported_selectors(def)
                )));
            };
            if !selector.options.iter().any(|option| &option.id == value) {
                let options = selector
                    .options
                    .iter()
                    .map(|option| option.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(ToolError::invalid(format!(
                    "selectors.{id} must be one of {options}; got \"{value}\"."
                )));
            }
        }
        push(
            &mut query,
            "selectors",
            serde_json::to_string(selectors).expect("selectors serialize"),
        );
    }
    if let Some(segment) = args.segment.as_deref() {
        if !def.segmentable || !fr_charts::supports_dim(def, segment) {
            return Err(ToolError::invalid(format!(
                "{chart_name} cannot be segmented by \"{segment}\". Segmentable: {}.",
                supported_dims(def)
            )));
        }
        push(&mut query, "segment", segment);
    }
    if let Some(limit) = args.limit_num_segments {
        if !(1..=1000).contains(&limit) {
            return Err(ToolError::invalid(
                "limit_num_segments must be between 1 and 1000.",
            ));
        }
        push(&mut query, "limit_num_segments", limit.to_string());
    }
    if let Some(aggregate) = args.aggregate.as_deref() {
        if aggregate.is_empty() {
            return Err(ToolError::invalid(
                "aggregate must name average, total or both.",
            ));
        }
        for value in aggregate {
            check_enum(Some(value), &["average", "total"], "aggregate")?;
        }
        push(&mut query, "aggregate", aggregate.join(","));
    }
    if let Some(currency) = args.currency.as_deref() {
        check_enum(Some(currency), &CURRENCIES, "currency")?;
        push(&mut query, "currency", currency);
    }
    if let Some(week_start) = args.week_start.as_deref() {
        validate_week_start(week_start)?;
        push(&mut query, "week_start", week_start);
    }
    if let Some(include) = args.include_annotations {
        push(&mut query, "include_annotations", bool_str(include));
    }
    if let Some(realtime) = args.realtime {
        push(&mut query, "realtime", bool_str(realtime));
    }
    if let Some(environment) = parse_environment(args.environment.as_deref())? {
        push(&mut query, "environment", environment.as_str());
    }

    let path = project_path(
        &project,
        &format!("charts/{}", encode_path_segment(chart_name)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_chart_options(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ChartOptionsArgs = parse_args(args)?;
    let (chart_name, _def) = parse_chart(&args.chart_name)?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    if let Some(environment) = parse_environment(args.environment.as_deref())? {
        push(&mut query, "environment", environment.as_str());
    }
    let path = project_path(
        &project,
        &format!("charts/{}/options", encode_path_segment(chart_name)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_saved_charts(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: PageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let query = page_query(
        parse_limit(args.limit, 100)?,
        args.starting_after.as_deref(),
    );
    let path = project_path(&project, "saved_charts");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_saved_chart(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SavedChartArgs = parse_args(args)?;
    require_non_blank(&args.saved_chart_id, "saved_chart_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!("saved_charts/{}", encode_path_segment(&args.saved_chart_id)),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn list_webhooks(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SetupHealthArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    Ok(api.get(&project_path(&project, "webhooks"), &[]).await?)
}

pub(super) async fn list_webhook_integrations(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: PageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let query = page_query(
        parse_limit(args.limit, 100)?,
        args.starting_after.as_deref(),
    );
    let path = project_path(&project, "integrations/webhooks");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_webhook_integration(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: WebhookArgs = parse_args(args)?;
    require_non_blank(&args.webhook_id, "webhook_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!(
            "integrations/webhooks/{}",
            encode_path_segment(&args.webhook_id)
        ),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn list_webhook_deliveries(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: WebhookDeliveryPageArgs = parse_args(args)?;
    require_non_blank(&args.webhook_id, "webhook_id")?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    if let Some(status) = args.status.as_deref() {
        check_enum(
            Some(status),
            &["pending", "delivered", "failed", "held"],
            "status",
        )?;
        push(&mut query, "status", status);
    }
    if let Some(paywall) = args.paywall_events {
        push(&mut query, "paywall_events", bool_str(paywall));
    }
    push(
        &mut query,
        "limit",
        parse_limit(args.limit, 20)?.to_string(),
    );
    if let Some(cursor) = args
        .starting_after
        .as_deref()
        .filter(|cursor| !cursor.trim().is_empty())
    {
        push(&mut query, "starting_after", cursor);
    }

    let path = project_path(
        &project,
        &format!(
            "webhooks/{}/deliveries",
            encode_path_segment(&args.webhook_id)
        ),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_webhook_delivery(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: WebhookDeliveryArgs = parse_args(args)?;
    require_non_blank(&args.webhook_id, "webhook_id")?;
    require_non_blank(&args.delivery_id, "delivery_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!(
            "webhooks/{}/deliveries/{}",
            encode_path_segment(&args.webhook_id),
            encode_path_segment(&args.delivery_id)
        ),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn list_experiments(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: PageArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let query = page_query(
        parse_limit(args.limit, 100)?,
        args.starting_after.as_deref(),
    );
    Ok(api
        .get(&project_path(&project, "experiments"), &query)
        .await?)
}

pub(super) async fn get_experiment(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ExperimentArgs = parse_args(args)?;
    require_non_blank(&args.experiment_id, "experiment_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!("experiments/{}", encode_path_segment(&args.experiment_id)),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn get_experiment_results(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ExperimentResultsArgs = parse_args(args)?;
    require_non_blank(&args.experiment_id, "experiment_id")?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    if let Some(environment) = parse_environment(args.environment.as_deref())? {
        push(&mut query, "environment", environment.as_str());
    }
    if let Some(paywall) = args.paywall.as_deref() {
        check_enum(Some(paywall), &["all", "viewed", "not_viewed"], "paywall")?;
        push(&mut query, "paywall", paywall);
    }
    push_optional(
        &mut query,
        "platform",
        args.platform
            .as_deref()
            .filter(|value| !value.trim().is_empty()),
    );
    push_optional(
        &mut query,
        "country",
        args.country
            .as_deref()
            .filter(|value| !value.trim().is_empty()),
    );

    let path = project_path(
        &project,
        &format!(
            "experiments/{}/results",
            encode_path_segment(&args.experiment_id)
        ),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_audiences(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SetupHealthArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    Ok(api.get(&project_path(&project, "audiences"), &[]).await?)
}

pub(super) async fn get_audience(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: AudienceArgs = parse_args(args)?;
    require_non_blank(&args.audience_id, "audience_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    push_expand(
        &mut query,
        args.expand.as_deref(),
        &["stats", "customer_sample", "used_by"],
        &[],
    )?;
    let path = project_path(
        &project,
        &format!("audiences/{}", encode_path_segment(&args.audience_id)),
    );
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn list_audience_filter_options(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: AudienceFieldsArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    let mut query = Vec::new();
    if let Some(fields) = args.fields.as_deref() {
        let fields: Vec<&str> = fields
            .iter()
            .map(|field| field.trim())
            .filter(|field| !field.is_empty())
            .collect();
        if !fields.is_empty() {
            push(&mut query, "fields", fields.join(","));
        }
    }
    let path = project_path(&project, "audiences/filter_options");
    Ok(api.get(&path, &query).await?)
}

pub(super) async fn get_ads_overview(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: AdsOverviewArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    if let Some(range) = args.range.as_deref() {
        check_enum(Some(range), &["7d", "28d", "90d", "12m"], "range")?;
        push(&mut query, "range", range);
    }
    if let Some(environment) = parse_environment(args.environment.as_deref())? {
        push(&mut query, "environment", environment.as_str());
    }
    if let Some(app_id) = args
        .app_id
        .as_deref()
        .filter(|app_id| !app_id.trim().is_empty())
    {
        push(&mut query, "app_id", app_id);
    }

    Ok(api
        .get(&project_path(&project, "ads/overview"), &query)
        .await?)
}

pub(super) async fn get_attribution_report(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: AttributionArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    if let Some(group_by) = args.group_by.as_deref() {
        check_enum(
            Some(group_by),
            &["media_source", "campaign", "ad_group", "keyword"],
            "group_by",
        )?;
        push(&mut query, "group_by", group_by);
    }
    if let Some(environment) = parse_environment(args.environment.as_deref())? {
        push(&mut query, "environment", environment.as_str());
    }
    if let Some(day) = args.start_date.as_deref() {
        check_day("start_date", day)?;
        push(&mut query, "start_date", day);
    }
    if let Some(day) = args.end_date.as_deref() {
        check_day("end_date", day)?;
        push(&mut query, "end_date", day);
    }
    if let Some(media_source) = args
        .media_source
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        push(&mut query, "media_source", media_source);
    }

    Ok(api
        .get(&project_path(&project, "attribution/report"), &query)
        .await?)
}

pub(super) async fn get_benchmarks(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: BenchmarksArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;

    let mut query = Vec::new();
    push_optional(
        &mut query,
        "category",
        args.category
            .as_deref()
            .filter(|value| !value.trim().is_empty()),
    );
    if let Some(platform) = args.platform.as_deref() {
        check_enum(Some(platform), &["ios", "android"], "platform")?;
        push(&mut query, "platform", platform);
    }
    if let Some(country) = args
        .country
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        if country.len() != 2 || !country.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(ToolError::invalid(
                "country must be a two-letter country code such as US.",
            ));
        }
        push(&mut query, "country", country.to_uppercase());
    }

    Ok(api
        .get(&project_path(&project, "benchmarks"), &query)
        .await?)
}

pub(super) async fn list_exports(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SetupHealthArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    Ok(api.get(&project_path(&project, "exports"), &[]).await?)
}

pub(super) async fn get_export(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ExportArgs = parse_args(args)?;
    require_non_blank(&args.export_id, "export_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!("exports/{}", encode_path_segment(&args.export_id)),
    );
    Ok(api.get(&path, &[]).await?)
}

pub(super) async fn get_latest_export(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: SetupHealthArgs = parse_args(args)?;
    let project = resolve_project(api, args.project_id).await?;
    Ok(api.get(&project_path(&project, "export"), &[]).await?)
}

// ---------------------------------------------------------------------------
// Shared validation
// ---------------------------------------------------------------------------

fn bool_str(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Accepts only the listed values, with the tool's own parameter name in the error.
fn check_enum<'a>(
    value: Option<&'a str>,
    allowed: &[&str],
    param: &str,
) -> Result<Option<&'a str>, ToolError> {
    match value {
        None => Ok(None),
        Some(value) if allowed.contains(&value) => Ok(Some(value)),
        Some(value) => Err(ToolError::invalid(format!(
            "{param} must be one of {}; got \"{value}\".",
            allowed.join(", ")
        ))),
    }
}

fn check_day(param: &str, value: &str) -> Result<(), ToolError> {
    let bytes = value.as_bytes();
    let digits = |range: std::ops::Range<usize>| range.clone().all(|i| bytes[i].is_ascii_digit());
    if bytes.len() == 10
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
    {
        Ok(())
    } else {
        Err(ToolError::invalid(format!(
            "{param} must be a date such as 2026-01-31."
        )))
    }
}

fn validate_week_start(value: &str) -> Result<(), ToolError> {
    if WEEKDAYS.contains(&value) || (value.len() == 1 && ("0"..="6").contains(&value)) {
        Ok(())
    } else {
        Err(ToolError::invalid(
            "week_start must be 0 (Sunday) to 6 (Saturday), or a day such as monday.",
        ))
    }
}

fn parse_chart(name: &str) -> Result<(&str, &'static fr_charts::ChartDef), ToolError> {
    require_non_blank(name, "chart_name")?;
    let name = name.trim();
    let def = fr_charts::chart_def(name).ok_or_else(|| {
        ToolError::invalid(format!(
            "chart_name \"{name}\" is not a chart. Call list-charts for the {} accepted names.",
            fr_charts::catalog::charts().len()
        ))
    })?;
    Ok((name, def))
}

fn supported_dims(def: &fr_charts::ChartDef) -> String {
    let mut dims: Vec<String> = def.dims.iter().map(|dim| dim.as_str().to_owned()).collect();
    if def.custom_attributes {
        dims.push("custom_attribute:<key>".to_owned());
    }
    if dims.is_empty() {
        return "none".to_owned();
    }
    dims.join(", ")
}

fn supported_selectors(def: &fr_charts::ChartDef) -> String {
    if def.selectors.is_empty() {
        return "none".to_owned();
    }
    def.selectors
        .iter()
        .map(|selector| selector.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
