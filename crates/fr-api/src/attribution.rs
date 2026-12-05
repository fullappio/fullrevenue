//! `GET /v2/projects/{project_id}/attribution/report`: revenue by campaign.
//!
//! Source, ported literally: `apps/server/src/routes/v2/attribution.ts`. The report itself is
//! `fr_charts::attribution_report` (from `packages/core/src/charts/attribution-report.ts`); the rows
//! are loaded by `fr_db::charts`.
//!
//! The route accepts the four dimensions the dashboard offers (`media_source`, `campaign`,
//! `ad_group`, `keyword`). The report engine also knows `ad` and `creative`, which the TypeScript
//! route refuses; this port keeps that wire behaviour and records the extension as a gap.
//!
//! "Spend" is typed into the dashboard's table and kept in the browser (`localStorage`); no server
//! route or column exists, so there is nothing to port.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{NaiveDate, Utc};
use fr_db::charts::{ChartLoadOptions, ChartSources};
use fr_db::js::number as jsnum;
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{V2Error, authorize, database, first, request_now};

/// `DAY`.
const DAY: i64 = 86_400_000;

/// `GROUPS`: what the route accepts.
const GROUPS: [&str; 4] = ["media_source", "campaign", "ad_group", "keyword"];

/// `ATTRIBUTION_DIMS.filter((d) => GROUPS.includes(d))`.
const DIMENSIONS: [&str; 4] = ["media_source", "campaign", "ad_group", "keyword"];

/// `NO_ATTRIBUTION`.
const NO_ATTRIBUTION: &str = "No attribution";

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/v2/projects/{project_id}/attribution/report", get(report))
}

async fn report(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match report_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn report_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "charts_metrics:charts:read",
    )
    .await?;
    let group_by = first(query, "group_by")
        .filter(|value| !value.is_empty())
        .unwrap_or("campaign");
    if !GROUPS.contains(&group_by) {
        return Err(V2Error::param(
            format!("group_by must be one of {}.", GROUPS.join(", ")),
            "group_by",
        ));
    }
    let environment = first(query, "environment")
        .filter(|value| !value.is_empty())
        .unwrap_or("production");
    let sandbox = match environment {
        "production" => false,
        "sandbox" => true,
        _ => {
            return Err(V2Error::param(
                "environment must be production or sandbox.",
                "environment",
            ));
        }
    };
    let today = now.timestamp_millis().div_euclid(DAY) * DAY;
    let last = date_param("end_date", first(query, "end_date"))?.unwrap_or(today);
    let first_day =
        date_param("start_date", first(query, "start_date"))?.unwrap_or(last - 29 * DAY);
    if last < first_day {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            "end_date",
        ));
    }
    if last - first_day > 3 * 366 * DAY {
        return Err(V2Error::param(
            "The range can be at most 3 years.",
            "start_date",
        ));
    }
    let media_source = match first(query, "media_source") {
        None => None,
        Some(value) if value == NO_ATTRIBUTION => Some(String::new()),
        Some(value) => Some(value.to_owned()),
    };
    let input = fr_db::charts::load(
        &client,
        &ChartLoadOptions {
            project_id: project_id.to_owned(),
            sandbox,
            now,
            currency: "USD".to_owned(),
            as_of: None,
            sources: ChartSources::default(),
        },
    )
    .await?;
    let report = fr_charts::attribution_report(
        &input,
        &fr_charts::AttributionReportOptions {
            from: first_day,
            to: last + DAY,
            group_by: group_by.to_owned(),
            media_source: media_source.clone(),
        },
    );
    let mut sources = fr_db::attribution::media_sources(&client, project_id).await?;
    drop(client);
    sources.sort();

    let label = |key: &str| {
        if key.is_empty() {
            NO_ATTRIBUTION.to_owned()
        } else {
            key.to_owned()
        }
    };
    let rows: Vec<Value> = report
        .rows
        .iter()
        .map(|row| report_row(row, &label(&row.key)))
        .collect();
    let mut total = report_row(&report.total, "Total");
    total["key"] = json!("total");
    Ok(json!({
        "object": "attribution_report",
        "group_by": group_by,
        "media_source": media_source,
        "environment": if sandbox { "sandbox" } else { "production" },
        "currency": "USD",
        "start_date": fr_charts::time::iso_day(first_day),
        "end_date": fr_charts::time::iso_day(last),
        "computed_at": now.timestamp_millis(),
        "dimensions": DIMENSIONS,
        "media_sources": sources,
        "rows": rows,
        "total": total,
    }))
}

/// `dateParam`: `undefined` and `""` are absent; otherwise `^\d{4}-\d{2}-\d{2}$` and a day
/// `Date.parse("…T00:00:00Z")` accepts (a day past the month rolls into the next month, like
/// JavaScript).
fn date_param(name: &str, value: Option<&str>) -> Result<Option<i64>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    let invalid = || V2Error::param(format!("{name} must be a date such as 2026-01-31."), name);
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return Err(invalid());
    }
    let year: i32 = value[0..4].parse().map_err(|_| invalid())?;
    let month: u32 = value[5..7].parse().map_err(|_| invalid())?;
    let day: u32 = value[8..10].parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(invalid());
    }
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Err(invalid());
    };
    let Some(date) = first.checked_add_days(chrono::Days::new(u64::from(day - 1))) else {
        return Err(invalid());
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return Err(invalid());
    };
    let at: chrono::DateTime<Utc> = midnight.and_utc();
    Ok(Some(at.timestamp_millis()))
}

/// `{ object: "attribution_report_row", ...row, label }`.
fn report_row(row: &fr_charts::AttributionReportRow, label: &str) -> Value {
    json!({
        "object": "attribution_report_row",
        "key": row.key,
        "customers": row.customers,
        "trial_starts": row.trial_starts,
        "paying_customers": row.paying_customers,
        "conversion_to_paying": row.conversion_to_paying.map(jsnum).unwrap_or(Value::Null),
        "revenue_day_0": jsnum(row.revenue_day_0),
        "revenue_day_7": jsnum(row.revenue_day_7),
        "revenue_day_30": jsnum(row.revenue_day_30),
        "revenue_to_date": jsnum(row.revenue_to_date),
        "revenue_per_customer": row.revenue_per_customer.map(jsnum).unwrap_or(Value::Null),
        "revenue_per_paying_customer": row.revenue_per_paying_customer.map(jsnum).unwrap_or(Value::Null),
        "day_7_incomplete": row.day_7_incomplete,
        "day_30_incomplete": row.day_30_incomplete,
        "label": label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_typescript_parser() {
        assert_eq!(date_param("start_date", None), Ok(None));
        assert_eq!(date_param("start_date", Some("")), Ok(None));
        assert!(date_param("start_date", Some("2026-1-01")).is_err());
        assert!(date_param("start_date", Some("2026-13-01")).is_err());
        assert!(date_param("start_date", Some("2026-00-01")).is_err());
        assert!(date_param("start_date", Some("2026-01-32")).is_err());
        assert!(date_param("start_date", Some("not-a-date")).is_err());
        // A day past the month rolls over, like `Date.parse("2026-02-30T00:00:00Z")`.
        assert_eq!(
            date_param("start_date", Some("2026-02-30")).unwrap(),
            date_param("start_date", Some("2026-03-02")).unwrap()
        );
        assert_eq!(
            date_param("start_date", Some("2026-01-01")).unwrap(),
            Some(1_767_225_600_000)
        );
    }

    #[test]
    fn the_error_bodies_name_the_parameter() {
        let error = date_param("end_date", Some("2026-99-01")).expect_err("invalid");
        assert_eq!(error.param.as_deref(), Some("end_date"));
        assert_eq!(error.message, "end_date must be a date such as 2026-01-31.");
    }
}
