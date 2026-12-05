//! Write tool handlers: the v2 action routes that exist in `crates/fr-api`.
//!
//! Every write is a `POST` with an empty JSON object. The API reads no body on
//! these routes, but sending `{}` keeps the request shape uniform and explicit.

use rmcp::model::JsonObject;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ToolError, encode_path_segment, parse_args, project_path, require_non_blank, resolve_project,
};
use crate::api::FullRevenueApi;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExperimentActionArgs {
    project_id: Option<String>,
    experiment_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryRetryArgs {
    project_id: Option<String>,
    webhook_id: String,
    delivery_id: String,
}

pub(super) async fn start_experiment(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ExperimentActionArgs = parse_args(args)?;
    experiment_action(args, api, "start").await
}

pub(super) async fn pause_experiment(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: ExperimentActionArgs = parse_args(args)?;
    experiment_action(args, api, "pause").await
}

async fn experiment_action(
    args: ExperimentActionArgs,
    api: &dyn FullRevenueApi,
    action: &str,
) -> Result<Value, ToolError> {
    require_non_blank(&args.experiment_id, "experiment_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!(
            "experiments/{}/actions/{action}",
            encode_path_segment(&args.experiment_id)
        ),
    );
    Ok(api.post(&path, &[], &json!({})).await?)
}

pub(super) async fn retry_webhook_delivery(
    args: Option<&JsonObject>,
    api: &dyn FullRevenueApi,
) -> Result<Value, ToolError> {
    let args: DeliveryRetryArgs = parse_args(args)?;
    require_non_blank(&args.webhook_id, "webhook_id")?;
    require_non_blank(&args.delivery_id, "delivery_id")?;
    let project = resolve_project(api, args.project_id).await?;
    let path = project_path(
        &project,
        &format!(
            "webhooks/{}/deliveries/{}/retry",
            encode_path_segment(&args.webhook_id),
            encode_path_segment(&args.delivery_id)
        ),
    );
    Ok(api.post(&path, &[], &json!({})).await?)
}
