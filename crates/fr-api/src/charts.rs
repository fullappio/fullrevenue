//! Charts v2: RevenueCat's `get-chart-data` and `get-chart-options`, the customers behind a chart,
//! saved charts and chart annotations.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/charts.ts` (`chartRoutes`, `parseChartQuery`, `summaryOf`, `series`,
//!   `dimLabels`);
//! - `apps/server/src/routes/v2/chart-extras.ts` (the customers drill-down, its CSV, annotations);
//! - `apps/server/src/routes/v2/saved-charts.ts` (saved chart CRUD);
//! - `apps/server/src/services/charts/annotations.ts`.
//!
//! The computation is `fr_charts` (`packages/core/src/charts`) and the rows are loaded by
//! `fr_db::charts`; daily rollups answer `realtime=false` when a fresh generation exists. Scopes:
//! `charts_metrics:charts:read` for reads (the Customers list also `customer_information:customers:read`),
//! `charts_metrics:charts:read_write` for every write.
//!
//! Known gaps versus the TypeScript, recorded in the block report: custom attribute menus sort keys
//! and values bytewise where the TypeScript uses `localeCompare` (identical for ASCII), country
//! display names cover the ISO 3166-1 codes and fall back to the code, and an FX refresh
//! (`ensureEcbRange`) is the periodic job's, not the request's.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, NaiveDate, Utc};
use fr_charts::catalog::{
    ChartDef, Unit, chart_def, custom_attribute_dim, is_custom_attribute_dim, supports_dim,
};
use fr_charts::compute::{ChartOutput, ChartRequest, SeriesOutput};
use fr_charts::contributors::Contributor;
use fr_charts::run::{ChartFilter, RunOptions, dim_values, run_chart};
use fr_charts::time::{DAY, DEFAULT_WEEK_START, Resolution, add_months, floor_to, iso_day};
use fr_db::charts::{ChartLoadOptions, chart_from_rollups, chart_sources};
use fr_db::js::number as jsnum;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::customers::csv_cell;
use crate::v2::{
    self, V2Error, authorize, authorize_scopes, database, first, js_number, list_of, not_found,
    paginate, read_json, request_now, zod_issue,
};

const DOCS: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/charts.md";
const READ: &str = "charts_metrics:charts:read";
const WRITE: &str = "charts_metrics:charts:read_write";
const MAX_PERIODS: i64 = 1000;
const CURRENCIES: [&str; 14] = [
    "USD", "EUR", "GBP", "AUD", "CAD", "JPY", "BRL", "KRW", "CNY", "MXN", "SEK", "PLN", "NZD",
    "CHF",
];
const WEEKDAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/charts/{chart_name}",
            get(chart_data),
        )
        .route(
            "/v2/projects/{project_id}/charts/{chart_name}/options",
            get(chart_options),
        )
        .route(
            "/v2/projects/{project_id}/charts/{chart_name}/customers",
            get(chart_customers),
        )
        .route(
            "/v2/projects/{project_id}/saved_charts",
            get(saved_charts_list).post(saved_chart_create),
        )
        .route(
            "/v2/projects/{project_id}/saved_charts/{saved_chart_id}",
            get(saved_chart_detail)
                .patch(saved_chart_update)
                .delete(saved_chart_delete),
        )
        .route(
            "/v2/projects/{project_id}/chart_annotations",
            get(annotations_list).post(annotation_create),
        )
        .route(
            "/v2/projects/{project_id}/chart_annotations/{annotation_id}",
            get(annotation_detail)
                .patch(annotation_update)
                .delete(annotation_delete),
        )
        .route(
            "/v2/projects/{project_id}/chart_shares",
            get(chart_shares_list).post(chart_share_create),
        )
        .route(
            "/v2/projects/{project_id}/chart_shares/{share_id}",
            axum::routing::delete(chart_share_delete),
        )
}

// ---- Query parsing --------------------------------------------------------------------------

struct Parsed {
    realtime: bool,
    def: &'static ChartDef,
    req: ChartRequest,
    filters: Vec<ChartFilter>,
    segment: Option<String>,
    limit: Option<usize>,
    currency: String,
    sandbox: bool,
    aggregate: Option<Vec<&'static str>>,
    annotations: bool,
    range_start: i64,
    last_day: i64,
}

fn chart_of(name: &str) -> Result<&'static ChartDef, V2Error> {
    chart_def(name).ok_or_else(|| {
        V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            format!("Chart not found. Charts: see {DOCS}."),
        )
        .with_param("chart_name")
    })
}

/// `day(name, value)`: `undefined` and `""` are absent; `YYYY-MM-DD` parsed like
/// `Date.parse("…T00:00:00Z")` (a day past the month rolls over).
fn query_day(name: &str, value: Option<&str>) -> Result<Option<i64>, V2Error> {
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
    Ok(Some(
        date.and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc()
            .timestamp_millis(),
    ))
}

/// `bool(name, value, default)`.
fn query_bool(name: &str, value: Option<&str>, default: bool) -> Result<bool, V2Error> {
    match value {
        None | Some("") => Ok(default),
        Some("true") | Some("1") => Ok(true),
        Some("false") | Some("0") => Ok(false),
        Some(_) => Err(V2Error::param(
            format!("{name} must be true or false."),
            name,
        )),
    }
}

/// `json(name, value, check)`: `undefined` and `""` are absent; bad JSON or a wrong shape is a
/// parameter error.
fn query_json(name: &str, value: Option<&str>) -> Result<Option<Value>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(value)
        .map(Some)
        .map_err(|_| V2Error::param(format!("{name} is not valid JSON."), name))
}

fn parse_chart(project_query: &[(String, String)], now: DateTime<Utc>) -> Result<Parsed, V2Error> {
    let chart_name = first(project_query, "chart_name").unwrap_or("");
    let def = chart_of(chart_name)?;
    let q = |name: &str| first(project_query, name);

    let ws_raw = q("week_start").unwrap_or("").trim().to_lowercase();
    let mut week_start = DEFAULT_WEEK_START;
    if !ws_raw.is_empty() {
        let by_name = WEEKDAYS.iter().position(|day| *day == ws_raw);
        let n = match by_name {
            Some(index) => Some(index as i64),
            None if ws_raw.len() == 1 && ws_raw.bytes().all(|b| b.is_ascii_digit()) => {
                let n = ws_raw.as_bytes()[0] - b'0';
                (n <= 6).then_some(i64::from(n))
            }
            None => None,
        };
        let Some(n) = n else {
            return Err(V2Error::param(
                "week_start must be 0 (Sunday) to 6 (Saturday), or a day such as monday.",
                "week_start",
            ));
        };
        week_start = n;
    }

    let res_raw = q("resolution");
    let mut resolution = def.default_resolution;
    if let Some(res_raw) = res_raw.filter(|value| !value.is_empty()) {
        let parsed = if res_raw.len() == 1 && res_raw.bytes().all(|b| b.is_ascii_digit()) {
            let index = (res_raw.as_bytes()[0] - b'0') as usize;
            Resolution::ALL.get(index).copied()
        } else {
            Resolution::ALL
                .iter()
                .copied()
                .find(|value| value.as_str() == res_raw)
        };
        let Some(parsed) = parsed else {
            return Err(V2Error::param(
                format!(
                    "resolution must be one of {}.",
                    Resolution::ALL
                        .iter()
                        .enumerate()
                        .map(|(index, value)| format!("{index} ({value})"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                "resolution",
            ));
        };
        resolution = parsed;
    }

    let today = (now.timestamp_millis()).div_euclid(DAY) * DAY;
    let last_day = query_day("end_date", q("end_date"))?.unwrap_or(today);
    let cohort_table = def.shape == fr_charts::catalog::Shape::CohortTable;
    let range_start = query_day("start_date", q("start_date"))?.unwrap_or(if cohort_table {
        add_months(floor_to(last_day, Resolution::Month, week_start), -11)
    } else {
        last_day - 29 * DAY
    });
    if last_day < range_start {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            "end_date",
        ));
    }
    let range_end = last_day + DAY;
    let mut periods = 0;
    let mut start = floor_to(range_start, resolution, week_start);
    while start < range_end && periods <= MAX_PERIODS {
        periods += 1;
        start = add_periods_safe(start, resolution);
    }
    if periods > MAX_PERIODS {
        return Err(V2Error::param(
            format!(
                "The range has more than {MAX_PERIODS} {resolution} periods. Use a shorter range or a \
                 coarser resolution."
            ),
            "start_date",
        ));
    }

    let currency = q("currency").unwrap_or("USD").to_uppercase();
    if !CURRENCIES.contains(&currency.as_str()) {
        return Err(V2Error::param(
            format!("currency must be one of {}.", CURRENCIES.join(", ")),
            "currency",
        ));
    }
    let env = q("environment").unwrap_or("production");
    let sandbox = match env {
        "production" => false,
        "sandbox" => true,
        _ => {
            return Err(V2Error::param(
                "environment must be production or sandbox.",
                "environment",
            ));
        }
    };

    let filters_value = query_json("filters", q("filters"))?;
    let mut filters: Vec<ChartFilter> = Vec::new();
    if let Some(value) = filters_value {
        let Value::Array(items) = &value else {
            return Err(V2Error::param("filters has the wrong shape.", "filters"));
        };
        for item in items {
            let Value::Object(object) = item else {
                return Err(V2Error::param("filters has the wrong shape.", "filters"));
            };
            let (Some(Value::String(name)), Some(Value::Array(values))) =
                (object.get("name"), object.get("values"))
            else {
                return Err(V2Error::param("filters has the wrong shape.", "filters"));
            };
            filters.push(ChartFilter::include(
                name.clone(),
                values
                    .iter()
                    .map(|value| match value {
                        Value::String(text) => text.clone(),
                        Value::Null => String::new(),
                        other => js_string(other),
                    })
                    .collect(),
            ));
        }
    }
    let supported = || {
        let mut names: Vec<String> = def.dims.iter().map(|dim| dim.as_str().to_owned()).collect();
        if def.custom_attributes {
            names.push("custom_attribute:<key>".to_owned());
        }
        if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        }
    };
    for filter in &filters {
        if !supports_dim(def, &filter.name) {
            return Err(V2Error::param(
                format!(
                    "Filter \"{}\" is not supported by {}. Supported filters: {}.",
                    filter.name,
                    def.name,
                    supported()
                ),
                "filters",
            ));
        }
    }

    let selectors_value = query_json("selectors", q("selectors"))?;
    let mut selectors: HashMap<String, String> = HashMap::new();
    if let Some(value) = selectors_value {
        let Value::Object(object) = &value else {
            return Err(V2Error::param(
                "selectors has the wrong shape.",
                "selectors",
            ));
        };
        for (key, value) in object {
            let Some(selector) = def.selectors.iter().find(|selector| selector.id == *key) else {
                return Err(V2Error::param(
                    format!(
                        "Selector \"{key}\" is not supported by {}. Supported selectors: {}.",
                        def.name,
                        if def.selectors.is_empty() {
                            "none".to_owned()
                        } else {
                            def.selectors
                                .iter()
                                .map(|selector| selector.id.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ),
                    "selectors",
                ));
            };
            let text = match value {
                Value::String(text) => text.clone(),
                other => js_string(other),
            };
            if !selector.options.iter().any(|option| option.id == text) {
                return Err(V2Error::param(
                    format!(
                        "Selector \"{key}\" must be one of {}.",
                        selector
                            .options
                            .iter()
                            .map(|option| option.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    "selectors",
                ));
            }
            selectors.insert(key.clone(), text);
        }
    }

    let segment = match q("segment").filter(|value| !value.is_empty()) {
        None => None,
        Some(segment) => {
            if !def.segmentable || !supports_dim(def, segment) {
                return Err(V2Error::param(
                    if def.segmentable {
                        format!(
                            "Segment \"{segment}\" is not supported by {}. Supported segments: {}.",
                            def.name,
                            supported()
                        )
                    } else {
                        format!("{} cannot be segmented.", def.name)
                    },
                    "segment",
                ));
            }
            Some(segment.to_owned())
        }
    };

    let limit = match q("limit_num_segments").filter(|value| !value.is_empty()) {
        None => None,
        Some(raw) => match js_number(raw) {
            Some(value) if value.is_finite() && value.fract() == 0.0 && value >= 1.0 => {
                Some(value as usize)
            }
            _ => {
                return Err(V2Error::param(
                    "limit_num_segments must be a positive integer.",
                    "limit_num_segments",
                ));
            }
        },
    };

    let aggregate = match q("aggregate").filter(|value| !value.is_empty()) {
        None => None,
        Some(raw) => {
            let ops: Vec<&'static str> = raw
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| match part {
                    "average" => Ok("average"),
                    "total" => Ok("total"),
                    _ => Err(V2Error::param(
                        "aggregate must be average, total or both, comma separated.",
                        "aggregate",
                    )),
                })
                .collect::<Result<_, _>>()?;
            if ops.is_empty() {
                return Err(V2Error::param(
                    "aggregate must be average, total or both, comma separated.",
                    "aggregate",
                ));
            }
            Some(ops)
        }
    };

    let realtime = query_bool("realtime", q("realtime"), true)?;
    let annotations = query_bool("include_annotations", q("include_annotations"), false)?;
    let expand = query_bool("expand_periods", q("expand_periods"), false)?;

    Ok(Parsed {
        realtime,
        def,
        filters,
        segment,
        limit,
        currency,
        sandbox,
        aggregate,
        annotations,
        range_start,
        last_day,
        req: ChartRequest {
            resolution,
            range_start,
            range_end,
            expand,
            selectors,
            week_start: Some(week_start),
        },
    })
}

fn add_periods_safe(start: i64, resolution: Resolution) -> i64 {
    match resolution {
        Resolution::Day => start + DAY,
        Resolution::Week => start + 7 * DAY,
        Resolution::Month => add_months(start, 1),
        Resolution::Quarter => add_months(start, 3),
        Resolution::Year => add_months(start, 12),
    }
}

/// `String(value)` for the filter/selector value conversion (`values.map(String)`, `String(v)`).
fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn attribute_keys_of(parsed: &Parsed) -> Vec<String> {
    let mut keys: Vec<String> = parsed
        .filters
        .iter()
        .map(|filter| filter.name.clone())
        .chain(parsed.segment.iter().cloned())
        .filter(|name| is_custom_attribute_dim(name))
        .map(|name| name["custom_attribute:".len()..].to_owned())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

// ---- Chart data -----------------------------------------------------------------------------

async fn chart_data(
    State(state): State<AppState>,
    Path((project_id, chart_name)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match chart_data_answer(&state, &project_id, &chart_name, &headers, &query).await {
        Ok((body, source)) => {
            let mut response = (StatusCode::OK, Json(body)).into_response();
            response.headers_mut().insert(
                "x-fullrevenue-chart-source",
                HeaderValue::from_static(source),
            );
            response
        }
        Err(error) => error.into_response(),
    }
}

async fn chart_data_answer(
    state: &AppState,
    project_id: &str,
    chart_name: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<(Value, &'static str), V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let mut chart_query = vec![("chart_name".to_owned(), chart_name.to_owned())];
    chart_query.extend_from_slice(query);
    let parsed = parse_chart(&chart_query, now)?;

    let rolled = if parsed.realtime {
        None
    } else {
        chart_from_rollups(
            &client,
            project_id,
            parsed.sandbox,
            parsed.def,
            &parsed.req,
            now,
            &parsed.currency,
            !parsed.filters.is_empty(),
            parsed.segment.is_some(),
        )
        .await
        // Rollups only make charts faster: when reading them fails, the chart is computed live
        // (revenuedot/revenuedot#146).
        .unwrap_or_else(|error| {
            eprintln!("rollups: read failed: {error}");
            None
        })
    };

    let (output, segments, source, computed_at) = match rolled {
        Some(rolled) => (rolled.output, None, "rollups", rolled.computed_at),
        None => {
            let mut sources = chart_sources(
                &parsed.def.name,
                Some((
                    floor_to(
                        parsed.range_start,
                        parsed.req.resolution,
                        parsed.req.week_start.unwrap_or(DEFAULT_WEEK_START),
                    ),
                    parsed.req.range_end,
                )),
            );
            sources.attribute_keys = attribute_keys_of(&parsed);
            let input = fr_db::charts::load(
                &client,
                &ChartLoadOptions {
                    project_id: project_id.to_owned(),
                    sandbox: parsed.sandbox,
                    now,
                    currency: parsed.currency.clone(),
                    as_of: None,
                    sources,
                },
            )
            .await?;
            let run = run_chart(
                parsed.def,
                input,
                &parsed.req,
                &RunOptions {
                    filters: parsed.filters.clone(),
                    segment: parsed.segment.clone(),
                    limit: parsed.limit,
                },
            );
            (run.output, run.segments, "live", now.timestamp_millis())
        }
    };

    let labels = match &parsed.segment {
        Some(segment) => Some(dim_labels(&client, project_id, segment).await?),
        None => None,
    };
    let measures: Vec<&fr_charts::MeasureDef> = match &output {
        ChartOutput::Series(series) => series.measures.iter().collect(),
        ChartOutput::Cohort(cohort) => vec![&cohort.measure],
    };
    let aggregate = parsed
        .aggregate
        .clone()
        .unwrap_or_else(|| vec!["average", "total"]);
    let mut body = serde_json::Map::new();
    body.insert("object".to_owned(), json!("chart_data"));
    body.insert("category".to_owned(), json!(parsed.def.group.as_str()));
    body.insert("display_type".to_owned(), json!(display_type(parsed.def)));
    body.insert("display_name".to_owned(), json!(parsed.def.display_name));
    body.insert("description".to_owned(), json!(parsed.def.description));
    body.insert(
        "documentation_link".to_owned(),
        json!(format!("{DOCS}#{}", parsed.def.name)),
    );
    body.insert("last_computed_at".to_owned(), jsnum(computed_at as f64));
    body.insert("start_date".to_owned(), jsnum(parsed.range_start as f64));
    body.insert("end_date".to_owned(), jsnum(parsed.last_day as f64));
    body.insert("yaxis_currency".to_owned(), json!(parsed.currency));
    body.insert(
        "filtering_allowed".to_owned(),
        json!(!parsed.def.dims.is_empty()),
    );
    body.insert(
        "segmenting_allowed".to_owned(),
        json!(parsed.def.segmentable && !parsed.def.dims.is_empty()),
    );
    body.insert(
        "resolution".to_owned(),
        json!(parsed.req.resolution.as_str()),
    );
    body.insert("values".to_owned(), json!([]));
    body.insert("summary".to_owned(), summary_of(&output, &aggregate));
    body.insert(
        "yaxis".to_owned(),
        json!(
            measures
                .first()
                .map_or("#", |measure| measure.unit.as_str())
        ),
    );
    body.insert("segments".to_owned(), Value::Null);
    body.insert(
        "segments_limit".to_owned(),
        match parsed.limit {
            Some(limit) => jsnum(limit as f64),
            None => Value::Null,
        },
    );
    body.insert(
        "measures".to_owned(),
        Value::Array(
            measures
                .iter()
                .map(|measure| {
                    json!({
                        "id": measure.id,
                        "display_name": measure.display_name,
                        "description": measure.description,
                        "unit": measure.unit.as_str(),
                        "decimal_precision": measure.decimal_precision,
                        "chartable": measure.chartable,
                        "tabulable": measure.tabulable,
                    })
                })
                .collect(),
        ),
    );
    body.insert(
        "user_selectors".to_owned(),
        if parsed.def.selectors.is_empty() {
            Value::Null
        } else {
            let mut selections = serde_json::Map::new();
            for selector in &parsed.def.selectors {
                selections.insert(
                    selector.id.clone(),
                    json!(
                        parsed
                            .req
                            .selectors
                            .get(&selector.id)
                            .unwrap_or(&selector.default)
                    ),
                );
            }
            Value::Object(selections)
        },
    );
    if parsed.annotations {
        let rows = fr_db::chart_extras::annotations_between(
            &client,
            project_id,
            Some(&iso_day(parsed.range_start)),
            Some(&iso_day(parsed.last_day)),
        )
        .await?;
        body.insert(
            "annotations".to_owned(),
            Value::Array(
                rows.iter()
                    .map(|row| {
                        json!({
                            "object": "chart_annotation",
                            "id": row.id,
                            "description": row.title,
                            "start_date": row.start_date,
                            "end_date": if row.end_date == row.start_date { Value::Null } else { json!(row.end_date) },
                        })
                    })
                    .collect(),
            ),
        );
    }

    match &output {
        ChartOutput::Cohort(cohort) => {
            body.insert(
                "periods".to_owned(),
                Value::Array(
                    cohort
                        .periods
                        .iter()
                        .map(|period| {
                            json!({
                                "display_name": period.display_name,
                                "description": period.description,
                                "unit": period.unit.as_str(),
                                "decimal_precision": period.decimal_precision,
                                "scale": scale(period.scale),
                                "chartable": true,
                                "tabulable": true,
                                "is_total": false,
                                "is_other": false,
                            })
                        })
                        .collect(),
                ),
            );
            if parsed.aggregate.is_none() {
                let mut values = Vec::new();
                for row in &cohort.rows {
                    for (index, cell) in row.cells.iter().enumerate() {
                        let period = &cohort.periods[index];
                        let mut value = json!({
                            "cohort": jsnum((row.start / 1000) as f64),
                            "period": index,
                            "value": round(cell.value, period.unit, period.decimal_precision),
                            "incomplete": cell.incomplete,
                        });
                        if cell.predicted {
                            value["predicted"] = json!(true);
                        }
                        values.push(value);
                    }
                }
                body.insert("values".to_owned(), Value::Array(values));
            }
            Ok((Value::Object(body), source))
        }
        ChartOutput::Series(series) => {
            let Some(segments) = segments else {
                if parsed.aggregate.is_none() {
                    body.insert("values".to_owned(), Value::Array(series_values(series)));
                }
                return Ok((Value::Object(body), source));
            };
            let segs: Vec<(String, bool, bool, &ChartOutput)> = segments
                .iter()
                .map(|segment| (segment.id.clone(), false, segment.is_other, &segment.output))
                .chain(std::iter::once(("Total".to_owned(), true, false, &output)))
                .collect();
            let nested = if series.measures.len() > 1 {
                Some(
                    series
                        .measures
                        .iter()
                        .map(|measure| series_metadata(&measure.display_name, measure, json!({})))
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            let mut segment_metadata = Vec::new();
            for (id, total, is_other, _) in &segs {
                let label = if *total {
                    "Total".to_owned()
                } else if *is_other {
                    "Other".to_owned()
                } else {
                    labels.as_ref().expect("a segment has its labels").get(id)
                };
                let mut extra = Map::new();
                extra.insert("is_total".to_owned(), json!(total));
                extra.insert("is_other".to_owned(), json!(is_other));
                extra.insert("id".to_owned(), json!(id));
                if let Some(nested) = &nested {
                    extra.insert("nested_measures".to_owned(), Value::Array(nested.clone()));
                }
                segment_metadata.push(series_metadata(
                    &label,
                    series.measures.first().expect("a series has a measure"),
                    Value::Object(extra),
                ));
            }
            body.insert("segments".to_owned(), Value::Array(segment_metadata));
            if parsed.aggregate.is_none() {
                let mut values = Vec::new();
                for (index, (_, _, _, output)) in segs.iter().enumerate() {
                    let ChartOutput::Series(output) = output else {
                        continue;
                    };
                    let own: HashMap<&str, usize> = output
                        .measures
                        .iter()
                        .enumerate()
                        .map(|(position, measure)| (measure.id.as_str(), position))
                        .collect();
                    for point in &output.points {
                        for (position, measure) in series.measures.iter().enumerate() {
                            let value = match own.get(measure.id.as_str()) {
                                Some(&own_index) => round(
                                    point.values.get(own_index).copied().flatten(),
                                    measure.unit,
                                    measure.decimal_precision,
                                ),
                                None if parsed.def.dynamic_measures => jsnum(0.0),
                                None => Value::Null,
                            };
                            values.push(json!({
                                "cohort": jsnum((point.start / 1000) as f64),
                                "segment": index,
                                "measure": position,
                                "value": value,
                                "incomplete": point.incomplete,
                            }));
                        }
                    }
                }
                body.insert("values".to_owned(), Value::Array(values));
            }
            Ok((Value::Object(body), source))
        }
    }
}

fn series_values(series: &SeriesOutput) -> Vec<Value> {
    let mut values = Vec::new();
    for point in &series.points {
        for (index, value) in point.values.iter().enumerate() {
            let measure = &series.measures[index];
            values.push(json!({
                "cohort": jsnum((point.start / 1000) as f64),
                "measure": index,
                "value": round(*value, measure.unit, measure.decimal_precision),
                "incomplete": point.incomplete,
            }));
        }
    }
    values
}

fn display_type(def: &ChartDef) -> &'static str {
    match def.display_type {
        fr_charts::catalog::DisplayType::Line => "line",
        fr_charts::catalog::DisplayType::Bar => "bar",
        fr_charts::catalog::DisplayType::StackedBar => "stacked_bar",
        fr_charts::catalog::DisplayType::Cohort => "cohort",
    }
}

fn scale(scale: fr_charts::compute::Scale) -> &'static str {
    match scale {
        fr_charts::compute::Scale::Absolute => "absolute",
        fr_charts::compute::Scale::Relative => "relative",
    }
}

/// `round(value, measure)`: `Math.round(v * 10^max(2, precision)) / p`, or null for a non-finite
/// value.
fn round(value: Option<f64>, _unit: Unit, precision: i32) -> Value {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return Value::Null;
    };
    let p = 10_f64.powi(precision.max(2));
    jsnum(fr_core::js::js_round(value * p) / p)
}

fn series_metadata(display_name: &str, measure: &fr_charts::MeasureDef, extra: Value) -> Value {
    let mut value = json!({
        "display_name": display_name,
        "description": measure.description,
        "unit": measure.unit.as_str(),
        "decimal_precision": measure.decimal_precision,
        "scale": if measure.unit == Unit::Percent { "relative" } else { "absolute" },
        "chartable": measure.chartable,
        "tabulable": measure.tabulable,
        "is_total": false,
        "is_other": false,
    });
    if let Value::Object(extra) = extra {
        for (key, item) in extra {
            value[key] = item;
        }
    }
    value
}

/// `summaryOf`: the average and total each series reports.
fn summary_of(output: &ChartOutput, ops: &[&str]) -> Value {
    let mut out = Map::new();
    if let ChartOutput::Cohort(cohort) = output {
        if ops.contains(&"average") {
            let mut average = Map::new();
            for (index, period) in cohort.periods.iter().enumerate() {
                let values: Vec<f64> = cohort
                    .rows
                    .iter()
                    .filter_map(|row| row.cells.get(index).and_then(|cell| cell.value))
                    .collect();
                let value = if values.is_empty() {
                    Value::Null
                } else {
                    round(
                        Some(values.iter().sum::<f64>() / values.len() as f64),
                        period.unit,
                        period.decimal_precision,
                    )
                };
                average.insert(period.display_name.clone(), value);
            }
            out.insert("average".to_owned(), Value::Object(average));
        }
        return Value::Object(out);
    }
    let ChartOutput::Series(series) = output else {
        return Value::Object(out);
    };
    for op in ops {
        let mut values = Map::new();
        for (index, measure) in series.measures.iter().enumerate() {
            if *op == "total" && !measure.flow {
                continue;
            }
            let points: Vec<f64> = series
                .points
                .iter()
                .filter_map(|point| point.values.get(index).copied().flatten())
                .collect();
            let value = if points.is_empty() {
                Value::Null
            } else if *op == "total" {
                round(
                    Some(points.iter().sum::<f64>()),
                    measure.unit,
                    measure.decimal_precision,
                )
            } else {
                round(
                    Some(points.iter().sum::<f64>() / points.len() as f64),
                    measure.unit,
                    measure.decimal_precision,
                )
            };
            values.insert(measure.display_name.clone(), value);
        }
        out.insert((*op).to_owned(), Value::Object(values));
    }
    Value::Object(out)
}

// ---- Chart options --------------------------------------------------------------------------

async fn chart_options(
    State(state): State<AppState>,
    Path((project_id, chart_name)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match chart_options_answer(&state, &project_id, &chart_name, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn chart_options_answer(
    state: &AppState,
    project_id: &str,
    chart_name: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let def = chart_of(chart_name)?;
    let environment = first(query, "environment").unwrap_or("production");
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
    let mut sources = chart_sources(&def.name, None);
    sources.activity = None;
    sources.refund_requests = false;
    let input = fr_db::charts::load(
        &client,
        &ChartLoadOptions {
            project_id: project_id.to_owned(),
            sandbox,
            now: request_now(state),
            currency: "USD".to_owned(),
            as_of: None,
            sources,
        },
    )
    .await?;
    let custom = if def.custom_attributes {
        fr_db::charts::custom_attribute_options(&client, project_id).await?
    } else {
        Vec::new()
    };
    let mut options: Vec<Value> = Vec::new();
    for dim in &def.dims {
        let label = dim_labels(&client, project_id, dim.as_str()).await?;
        options.push(Value::Array(
            dim_values(&input, dim.as_str())
                .into_iter()
                .take(200)
                .map(|value| {
                    json!({
                        "id": value,
                        "display_name": label.get(&value),
                    })
                })
                .collect(),
        ));
    }
    let mut dims: Vec<String> = def.dims.iter().map(|dim| dim.as_str().to_owned()).collect();
    for attribute in &custom {
        dims.push(custom_attribute_dim(&attribute.key));
        options.push(Value::Array(
            attribute
                .values
                .iter()
                .map(|value| {
                    json!({
                        "id": value,
                        "display_name": if value.is_empty() { "Not set".to_owned() } else { value.clone() },
                    })
                })
                .collect(),
        ));
    }
    let segments: Vec<Value> = if def.segmentable {
        dims.iter()
            .map(|dim| {
                let (display_name, group) = fr_charts::catalog::dim_label_for(dim);
                json!({
                    "object": "chart_segment_option",
                    "id": dim,
                    "display_name": display_name,
                    "group_display_name": group,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let filters: Vec<Value> = dims
        .iter()
        .enumerate()
        .map(|(index, dim)| {
            let (display_name, group) = fr_charts::catalog::dim_label_for(dim);
            json!({
                "object": "chart_filter_option",
                "id": dim,
                "display_name": display_name,
                "group_display_name": group,
                "options": options[index],
            })
        })
        .collect();
    Ok(json!({
        "object": "chart_options",
        "resolutions": Resolution::ALL.iter().enumerate().map(|(index, resolution)| json!({
            "id": index.to_string(),
            "display_name": resolution.as_str(),
        })).collect::<Vec<_>>(),
        "segments": segments,
        "filters": filters,
        "user_selectors": if def.selectors.is_empty() {
            Value::Null
        } else {
            Value::Object(def.selectors.iter().map(|selector| {
                (selector.id.clone(), json!({
                    "default": selector.default,
                    "display_name": selector.display_name,
                    "options": selector.options.iter().map(|option| json!({
                        "id": option.id,
                        "display_name": option.display_name,
                    })).collect::<Vec<_>>(),
                }))
            }).collect())
        },
    }))
}

// ---- Labels ---------------------------------------------------------------------------------

const STORE_LABELS: [(&str, &str); 11] = [
    ("app_store", "App Store"),
    ("mac_app_store", "Mac App Store"),
    ("play_store", "Google Play"),
    ("amazon", "Amazon"),
    ("stripe", "Stripe"),
    ("rc_billing", "Web"),
    ("test_store", "Test Store"),
    ("paddle", "Paddle"),
    ("roku", "Roku"),
    ("galaxy", "Galaxy Store"),
    ("external", "External"),
];

enum LabelKind {
    Unknown,
    Country,
    Duration,
    Attribution,
    Period(fr_charts::periods::PeriodDim),
    CustomAttribute,
    Plain,
}

/// A dimension's labeler: names the project gave a value, and the rules for everything else.
struct DimLabels {
    names: HashMap<String, String>,
    kind: LabelKind,
}

impl DimLabels {
    fn get(&self, value: &str) -> String {
        if let Some(name) = self.names.get(value) {
            return name.clone();
        }
        match &self.kind {
            LabelKind::Unknown => {
                if value.is_empty() {
                    "Unknown".to_owned()
                } else if value == fr_charts::AD_REVENUE_VALUE {
                    "Ad revenue".to_owned()
                } else {
                    value.to_owned()
                }
            }
            LabelKind::Country => {
                if value.is_empty() {
                    "Unknown".to_owned()
                } else if value == fr_charts::AD_REVENUE_VALUE {
                    "Ad revenue".to_owned()
                } else {
                    country_name(value).unwrap_or_else(|| value.to_owned())
                }
            }
            LabelKind::Duration => {
                if value.is_empty() {
                    "Unknown".to_owned()
                } else if value == fr_charts::AD_REVENUE_VALUE {
                    "Ad revenue".to_owned()
                } else {
                    duration_label(value).unwrap_or_else(|| value.to_owned())
                }
            }
            LabelKind::Attribution => {
                if value.is_empty() {
                    "No attribution".to_owned()
                } else {
                    value.to_owned()
                }
            }
            LabelKind::Period(period) => fr_charts::periods::period_dim_label(*period, value),
            LabelKind::CustomAttribute => {
                if value.is_empty() {
                    "Not set".to_owned()
                } else {
                    value.to_owned()
                }
            }
            LabelKind::Plain => {
                if value.is_empty() {
                    "Unknown".to_owned()
                } else if value == fr_charts::AD_REVENUE_VALUE {
                    "Ad revenue".to_owned()
                } else {
                    value.to_owned()
                }
            }
        }
    }
}

/// Human labels for a dimension's values: app, product, offering and paywall names from the
/// project; countries in English; store, duration, period and attribution labels.
async fn dim_labels(
    client: &fr_db::Client,
    project_id: &str,
    dim: &str,
) -> Result<DimLabels, V2Error> {
    let mut names: HashMap<String, String> = HashMap::new();
    let kind = match dim {
        "app" => {
            for row in client
                .query(
                    "select id, name from apps where project_id = $1",
                    &[&project_id],
                )
                .await
                .map_err(fr_db::models::QueryError::from)?
            {
                names.insert(row.get("id"), row.get("name"));
            }
            LabelKind::Unknown
        }
        "product" => {
            for row in client
                .query(
                    "select store_identifier, display_name from products where project_id = $1",
                    &[&project_id],
                )
                .await
                .map_err(fr_db::models::QueryError::from)?
            {
                let key: String = row.get("store_identifier");
                let name: Option<String> = row.get("display_name");
                names.insert(key.clone(), name.unwrap_or(key));
            }
            LabelKind::Unknown
        }
        "offering" => {
            for row in client
                .query(
                    "select lookup_key, display_name from offerings where project_id = $1",
                    &[&project_id],
                )
                .await
                .map_err(fr_db::models::QueryError::from)?
            {
                names.insert(row.get("lookup_key"), row.get("display_name"));
            }
            LabelKind::Unknown
        }
        "paywall" => {
            for row in client
                .query(
                    "select id, name from paywalls where project_id = $1",
                    &[&project_id],
                )
                .await
                .map_err(fr_db::models::QueryError::from)?
            {
                let key: String = row.get("id");
                let name: Option<String> = row.get("name");
                names.insert(key.clone(), name.unwrap_or(key));
            }
            LabelKind::Unknown
        }
        "store" => {
            for (key, label) in STORE_LABELS {
                names.insert(key.to_owned(), label.to_owned());
            }
            LabelKind::Unknown
        }
        "country" => LabelKind::Country,
        "product_duration" => LabelKind::Duration,
        "media_source" | "campaign" | "ad_group" | "keyword" | "ad" | "creative" => {
            LabelKind::Attribution
        }
        _ if fr_charts::is_period_dim(dim).is_some() => {
            LabelKind::Period(fr_charts::is_period_dim(dim).expect("a period dim"))
        }
        _ if fr_charts::catalog::is_custom_attribute_dim(dim) => LabelKind::CustomAttribute,
        _ => LabelKind::Plain,
    };
    Ok(DimLabels { names, kind })
}

fn duration_label(iso: &str) -> Option<String> {
    let rest = iso.strip_prefix('P')?;
    if rest.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let units = ["year", "month", "week", "day"];
    let markers = [b'Y', b'M', b'W', b'D'];
    let bytes = rest.as_bytes();
    let mut position = 0;
    let mut next_unit = 0;
    while position < bytes.len() {
        let start = position;
        while position < bytes.len() && bytes[position].is_ascii_digit() {
            position += 1;
        }
        if position == start || position >= bytes.len() {
            return None;
        }
        let number: u64 = rest[start..position].parse().ok()?;
        let unit = markers
            .iter()
            .position(|marker| *marker == bytes[position])?;
        if unit < next_unit {
            return None;
        }
        next_unit = unit + 1;
        position += 1;
        if number > 0 {
            parts.push(format!(
                "{number} {}{}",
                units[unit],
                if number > 1 { "s" } else { "" }
            ));
        }
    }
    Some(if parts.is_empty() {
        iso.to_owned()
    } else {
        parts.join(" ")
    })
}

/// `Intl.DisplayNames(["en"], { type: "region" })`: the common English names. Codes outside the
/// table fall back to the code, like `regions?.of(code) ?? code`.
pub(crate) fn country_name(code: &str) -> Option<String> {
    let name = match code {
        "AF" => "Afghanistan",
        "AX" => "Åland Islands",
        "AL" => "Albania",
        "DZ" => "Algeria",
        "AS" => "American Samoa",
        "AD" => "Andorra",
        "AO" => "Angola",
        "AI" => "Anguilla",
        "AQ" => "Antarctica",
        "AG" => "Antigua & Barbuda",
        "AR" => "Argentina",
        "AM" => "Armenia",
        "AW" => "Aruba",
        "AU" => "Australia",
        "AT" => "Austria",
        "AZ" => "Azerbaijan",
        "BS" => "Bahamas",
        "BH" => "Bahrain",
        "BD" => "Bangladesh",
        "BB" => "Barbados",
        "BY" => "Belarus",
        "BE" => "Belgium",
        "BZ" => "Belize",
        "BJ" => "Benin",
        "BM" => "Bermuda",
        "BT" => "Bhutan",
        "BO" => "Bolivia",
        "BA" => "Bosnia & Herzegovina",
        "BW" => "Botswana",
        "BV" => "Bouvet Island",
        "BR" => "Brazil",
        "IO" => "British Indian Ocean Territory",
        "VG" => "British Virgin Islands",
        "BN" => "Brunei",
        "BG" => "Bulgaria",
        "BF" => "Burkina Faso",
        "BI" => "Burundi",
        "KH" => "Cambodia",
        "CM" => "Cameroon",
        "CA" => "Canada",
        "CV" => "Cape Verde",
        "BQ" => "Caribbean Netherlands",
        "KY" => "Cayman Islands",
        "CF" => "Central African Republic",
        "TD" => "Chad",
        "CL" => "Chile",
        "CN" => "China",
        "CX" => "Christmas Island",
        "CC" => "Cocos (Keeling) Islands",
        "CO" => "Colombia",
        "KM" => "Comoros",
        "CG" => "Congo - Brazzaville",
        "CD" => "Congo - Kinshasa",
        "CK" => "Cook Islands",
        "CR" => "Costa Rica",
        "CI" => "Côte d’Ivoire",
        "HR" => "Croatia",
        "CU" => "Cuba",
        "CW" => "Curaçao",
        "CY" => "Cyprus",
        "CZ" => "Czechia",
        "DK" => "Denmark",
        "DJ" => "Djibouti",
        "DM" => "Dominica",
        "DO" => "Dominican Republic",
        "EC" => "Ecuador",
        "EG" => "Egypt",
        "SV" => "El Salvador",
        "GQ" => "Equatorial Guinea",
        "ER" => "Eritrea",
        "EE" => "Estonia",
        "SZ" => "Eswatini",
        "ET" => "Ethiopia",
        "FK" => "Falkland Islands",
        "FO" => "Faroe Islands",
        "FJ" => "Fiji",
        "FI" => "Finland",
        "FR" => "France",
        "GF" => "French Guiana",
        "PF" => "French Polynesia",
        "TF" => "French Southern Territories",
        "GA" => "Gabon",
        "GM" => "Gambia",
        "GE" => "Georgia",
        "DE" => "Germany",
        "GH" => "Ghana",
        "GI" => "Gibraltar",
        "GR" => "Greece",
        "GL" => "Greenland",
        "GD" => "Grenada",
        "GP" => "Guadeloupe",
        "GU" => "Guam",
        "GT" => "Guatemala",
        "GG" => "Guernsey",
        "GN" => "Guinea",
        "GW" => "Guinea-Bissau",
        "GY" => "Guyana",
        "HT" => "Haiti",
        "HM" => "Heard & McDonald Islands",
        "HN" => "Honduras",
        "HK" => "Hong Kong SAR China",
        "HU" => "Hungary",
        "IS" => "Iceland",
        "IN" => "India",
        "ID" => "Indonesia",
        "IR" => "Iran",
        "IQ" => "Iraq",
        "IE" => "Ireland",
        "IM" => "Isle of Man",
        "IL" => "Israel",
        "IT" => "Italy",
        "JM" => "Jamaica",
        "JP" => "Japan",
        "JE" => "Jersey",
        "JO" => "Jordan",
        "KZ" => "Kazakhstan",
        "KE" => "Kenya",
        "KI" => "Kiribati",
        "XK" => "Kosovo",
        "KW" => "Kuwait",
        "KG" => "Kyrgyzstan",
        "LA" => "Laos",
        "LV" => "Latvia",
        "LB" => "Lebanon",
        "LS" => "Lesotho",
        "LR" => "Liberia",
        "LY" => "Libya",
        "LI" => "Liechtenstein",
        "LT" => "Lithuania",
        "LU" => "Luxembourg",
        "MO" => "Macao SAR China",
        "MG" => "Madagascar",
        "MW" => "Malawi",
        "MY" => "Malaysia",
        "MV" => "Maldives",
        "ML" => "Mali",
        "MT" => "Malta",
        "MH" => "Marshall Islands",
        "MQ" => "Martinique",
        "MR" => "Mauritania",
        "MU" => "Mauritius",
        "YT" => "Mayotte",
        "MX" => "Mexico",
        "FM" => "Micronesia",
        "MD" => "Moldova",
        "MC" => "Monaco",
        "MN" => "Mongolia",
        "ME" => "Montenegro",
        "MS" => "Montserrat",
        "MA" => "Morocco",
        "MZ" => "Mozambique",
        "MM" => "Myanmar (Burma)",
        "NA" => "Namibia",
        "NR" => "Nauru",
        "NP" => "Nepal",
        "NL" => "Netherlands",
        "NC" => "New Caledonia",
        "NZ" => "New Zealand",
        "NI" => "Nicaragua",
        "NE" => "Niger",
        "NG" => "Nigeria",
        "NU" => "Niue",
        "NF" => "Norfolk Island",
        "KP" => "North Korea",
        "MK" => "North Macedonia",
        "MP" => "Northern Mariana Islands",
        "NO" => "Norway",
        "OM" => "Oman",
        "PK" => "Pakistan",
        "PW" => "Palau",
        "PS" => "Palestinian Territories",
        "PA" => "Panama",
        "PG" => "Papua New Guinea",
        "PY" => "Paraguay",
        "PE" => "Peru",
        "PH" => "Philippines",
        "PN" => "Pitcairn Islands",
        "PL" => "Poland",
        "PT" => "Portugal",
        "PR" => "Puerto Rico",
        "QA" => "Qatar",
        "RE" => "Réunion",
        "RO" => "Romania",
        "RU" => "Russia",
        "RW" => "Rwanda",
        "WS" => "Samoa",
        "SM" => "San Marino",
        "ST" => "São Tomé & Príncipe",
        "SA" => "Saudi Arabia",
        "SN" => "Senegal",
        "RS" => "Serbia",
        "SC" => "Seychelles",
        "SL" => "Sierra Leone",
        "SG" => "Singapore",
        "SX" => "Sint Maarten",
        "SK" => "Slovakia",
        "SI" => "Slovenia",
        "SB" => "Solomon Islands",
        "SO" => "Somalia",
        "ZA" => "South Africa",
        "GS" => "South Georgia & South Sandwich Islands",
        "KR" => "South Korea",
        "SS" => "South Sudan",
        "ES" => "Spain",
        "LK" => "Sri Lanka",
        "BL" => "St. Barthélemy",
        "SH" => "St. Helena",
        "KN" => "St. Kitts & Nevis",
        "LC" => "St. Lucia",
        "MF" => "St. Martin",
        "PM" => "St. Pierre & Miquelon",
        "VC" => "St. Vincent & Grenadines",
        "SD" => "Sudan",
        "SR" => "Suriname",
        "SJ" => "Svalbard & Jan Mayen",
        "SE" => "Sweden",
        "CH" => "Switzerland",
        "SY" => "Syria",
        "TW" => "Taiwan",
        "TJ" => "Tajikistan",
        "TZ" => "Tanzania",
        "TH" => "Thailand",
        "TL" => "Timor-Leste",
        "TG" => "Togo",
        "TK" => "Tokelau",
        "TO" => "Tonga",
        "TT" => "Trinidad & Tobago",
        "TN" => "Tunisia",
        "TR" => "Türkiye",
        "TM" => "Turkmenistan",
        "TC" => "Turks & Caicos Islands",
        "TV" => "Tuvalu",
        "UM" => "U.S. Outlying Islands",
        "VI" => "U.S. Virgin Islands",
        "UG" => "Uganda",
        "UA" => "Ukraine",
        "AE" => "United Arab Emirates",
        "GB" => "United Kingdom",
        "US" => "United States",
        "UY" => "Uruguay",
        "UZ" => "Uzbekistan",
        "VU" => "Vanuatu",
        "VA" => "Vatican City",
        "VE" => "Venezuela",
        "VN" => "Vietnam",
        "WF" => "Wallis & Futuna",
        "EH" => "Western Sahara",
        "YE" => "Yemen",
        "ZM" => "Zambia",
        "ZW" => "Zimbabwe",
        _ => return None,
    };
    Some(name.to_owned())
}

// ---- Customers behind a chart ----------------------------------------------------------------

const CSV_MAX: usize = 100_000;
const SAMPLE_MAX: usize = 100;

async fn chart_customers(
    State(state): State<AppState>,
    Path((project_id, chart_name)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match chart_customers_answer(&state, &project_id, &chart_name, &headers, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn chart_customers_answer(
    state: &AppState,
    project_id: &str,
    chart_name: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Response, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize_scopes(
        &client,
        state,
        headers,
        project_id,
        &[READ, "customer_information:customers:read"],
    )
    .await?;
    let mut chart_query = vec![("chart_name".to_owned(), chart_name.to_owned())];
    chart_query.extend_from_slice(query);
    let parsed = parse_chart(&chart_query, now)?;
    let format = first(query, "format")
        .filter(|value| !value.is_empty())
        .unwrap_or("json");
    if format != "json" && format != "csv" {
        return Err(V2Error::param("format must be json or csv.", "format"));
    }
    let limit = match first(query, "limit").filter(|value| !value.is_empty()) {
        None => SAMPLE_MAX,
        Some(raw) => match js_number(raw) {
            Some(value) if value.fract() == 0.0 && (1.0..=SAMPLE_MAX as f64).contains(&value) => {
                value as usize
            }
            _ => {
                return Err(V2Error::param(
                    format!("limit must be a whole number from 1 to {SAMPLE_MAX}."),
                    "limit",
                ));
            }
        },
    };

    let mut sources = chart_sources(
        &parsed.def.name,
        Some((
            floor_to(
                parsed.range_start,
                parsed.req.resolution,
                DEFAULT_WEEK_START,
            ),
            parsed.req.range_end,
        )),
    );
    sources.attribute_keys = attribute_keys_of(&parsed);
    let input = fr_db::charts::load(
        &client,
        &ChartLoadOptions {
            project_id: project_id.to_owned(),
            sandbox: parsed.sandbox,
            now,
            currency: parsed.currency.clone(),
            as_of: None,
            sources,
        },
    )
    .await?;
    let result = fr_charts::chart_contributors(
        parsed.def,
        input,
        &parsed.req,
        &RunOptions {
            filters: parsed.filters.clone(),
            segment: parsed.segment.clone(),
            limit: parsed.limit,
        },
    );
    let labels = match &parsed.segment {
        Some(segment) => Some(dim_labels(&client, project_id, segment).await?),
        None => None,
    };
    let segment_of = |contributor: &Contributor| -> Value {
        match &contributor.segment {
            None => Value::Null,
            Some(_) if contributor.segment_other => json!("Other"),
            Some(segment) => json!(
                labels
                    .as_ref()
                    .expect("a segment has its labels")
                    .get(segment)
            ),
        }
    };
    let item = |contributor: &Contributor, info: Option<&fr_db::chart_extras::CustomerInfo>| {
        let ad_revenue = contributor.segment.as_deref() == Some(fr_charts::AD_REVENUE_VALUE);
        json!({
            "object": "chart_customer",
            "customer_id": contributor.customer_id,
            "app_user_id": info.map(|info| info.app_user_id.clone()),
            "status": info.map_or("none", |info| info.status.as_str()),
            "store": if ad_revenue { Value::Null } else {
                contributor.store.clone().or_else(|| info.and_then(|info| info.latest.as_ref().map(|latest| latest.0.clone()))).map_or(Value::Null, |value| json!(value))
            },
            "product_id": if ad_revenue { Value::Null } else {
                contributor.product_id.clone().or_else(|| info.and_then(|info| info.latest.as_ref().map(|latest| latest.1.clone()))).map_or(Value::Null, |value| json!(value))
            },
            "contributed_at": jsnum(contributor.at as f64),
            "first_seen_at": match info {
                Some(info) => jsnum(info.first_seen as f64),
                None => Value::Null,
            },
            "value": jsnum(fr_core::js::js_round(contributor.value * 1e6) / 1e6),
            "segment": segment_of(contributor),
        })
    };

    if format == "json" {
        let page = &result.rows[..result.rows.len().min(limit)];
        let mut ids: Vec<String> = page
            .iter()
            .map(|contributor| contributor.customer_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        let info =
            fr_db::chart_extras::customer_info(&client, project_id, &ids, parsed.sandbox, now)
                .await?;
        let measure = result.measure.as_ref().map(|measure| {
            json!({
                "id": measure.id,
                "display_name": measure.display_name,
                "unit": measure.unit.as_str(),
            })
        });
        let body = json!({
            "object": "chart_customers",
            "chart_name": parsed.def.name,
            "total_count": result.rows.len(),
            "value": measure,
            "sum": match result.sum {
                fr_charts::contributors::Sum::Total => "total",
                fr_charts::contributors::Sum::Last => "last",
            },
            "unattributed_value": jsnum(fr_core::js::js_round(result.unattributed * 1e6) / 1e6),
            "date_label": result.date_label,
            "currency": parsed.currency,
            "segment": parsed.segment,
            "items": page.iter().map(|contributor| item(contributor, info.get(&contributor.customer_id))).collect::<Vec<_>>(),
        });
        return Ok((StatusCode::OK, Json(body)).into_response());
    }

    let rows = &result.rows[..result.rows.len().min(CSV_MAX)];
    let measure = result.measure.as_ref();
    let unit_label = measure.map_or(String::new(), |measure| match measure.unit {
        Unit::Dollar => format!(" ({})", parsed.currency),
        Unit::Percent => " (%)".to_owned(),
        Unit::Count => String::new(),
    });
    let mut head: Vec<String> = vec![
        "App User ID".to_owned(),
        "Customer ID".to_owned(),
        "Status".to_owned(),
        "Store".to_owned(),
        "Product".to_owned(),
        result.date_label.clone(),
        "First seen".to_owned(),
    ];
    if let Some(measure) = measure {
        head.push(format!("{}{unit_label}", measure.display_name));
    }
    if parsed.segment.is_some() {
        head.push("Segment".to_owned());
    }
    let mut csv = head
        .iter()
        .map(|cell| csv_cell(cell))
        .collect::<Vec<_>>()
        .join(",");
    csv.push_str("\r\n");
    for chunk in rows.chunks(500) {
        let mut ids: Vec<String> = chunk
            .iter()
            .map(|contributor| contributor.customer_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        let info =
            fr_db::chart_extras::customer_info(&client, project_id, &ids, parsed.sandbox, now)
                .await?;
        for contributor in chunk {
            let info = info.get(&contributor.customer_id);
            let ad_revenue = contributor.segment.as_deref() == Some(fr_charts::AD_REVENUE_VALUE);
            let store = if ad_revenue {
                None
            } else {
                contributor.store.clone().or_else(|| {
                    info.and_then(|info| info.latest.as_ref().map(|latest| latest.0.clone()))
                })
            };
            let product = if ad_revenue {
                None
            } else {
                contributor.product_id.clone().or_else(|| {
                    info.and_then(|info| info.latest.as_ref().map(|latest| latest.1.clone()))
                })
            };
            let mut row: Vec<String> = vec![
                info.map(|info| info.app_user_id.clone())
                    .unwrap_or_default(),
                contributor.customer_id.clone(),
                info.map_or(fr_db::chart_extras::CustomerStatus::None, |info| {
                    info.status
                })
                .label()
                .to_owned(),
                store.unwrap_or_default(),
                product.unwrap_or_default(),
                iso_cell(Some(contributor.at)),
                info.map(|info| iso_cell(Some(info.first_seen)))
                    .unwrap_or_default(),
            ];
            if measure.is_some() {
                row.push(number_string(
                    fr_core::js::js_round(contributor.value * 1e6) / 1e6,
                ));
            }
            if parsed.segment.is_some() {
                row.push(match segment_of(contributor) {
                    Value::Null => String::new(),
                    Value::String(text) => text,
                    other => other.to_string(),
                });
            }
            csv.push_str(
                &row.iter()
                    .map(|cell| csv_cell(cell))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            csv.push_str("\r\n");
        }
    }
    if result.rows.len() > rows.len() {
        csv.push_str(&csv_cell(&format!(
            "Export cut at {} of {} customers.",
            thousands(CSV_MAX),
            thousands(result.rows.len())
        )));
        csv.push_str("\r\n");
    }
    let day = now.date_naive().format("%Y-%m-%d");
    let disposition = format!(
        "attachment; filename=\"{}-customers-{day}.csv\"",
        parsed.def.name
    );
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-fullrevenue-total-count", result.rows.len().to_string());
    if result.rows.len() > rows.len() {
        builder = builder.header("x-fullrevenue-truncated", "true");
    }
    Ok(builder.body(Body::from(csv)).expect("a valid CSV response"))
}

fn iso_cell(value: Option<i64>) -> String {
    value
        .and_then(DateTime::from_timestamp_millis)
        .map(|date| date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

fn number_string(value: f64) -> String {
    match jsnum(value) {
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// `n.toLocaleString("en-US")`.
fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

// ---- Saved charts ---------------------------------------------------------------------------

fn saved_chart_json(row: &fr_db::chart_extras::SavedChartRow) -> Value {
    json!({
        "object": "saved_chart",
        "id": row.id,
        "name": row.name,
        "chart_name": row.chart_name,
        "view": row.view,
        "created_at": jsnum(row.created_at.timestamp_millis() as f64),
        "updated_at": jsnum(row.updated_at.timestamp_millis() as f64),
    })
}

fn user_id(principal: &crate::v2::Principal) -> Option<String> {
    match principal {
        crate::v2::Principal::User { user_id, .. } => Some(user_id.clone()),
        crate::v2::Principal::Key { .. } => None,
    }
}

async fn saved_charts_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: axum::http::Uri,
) -> Response {
    match saved_charts_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn saved_charts_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &axum::http::Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let rows = fr_db::chart_extras::saved_charts(&client, project_id).await?;
    drop(client);
    paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        saved_chart_json,
    )
}

async fn saved_chart_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match saved_chart_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn saved_chart_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = v2::authorize_principal(&client, state, headers, project_id, WRITE).await?;
    let input = parse_saved_chart_create(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    if chart_def(&input.chart_name).is_none() {
        return Err(V2Error::param(
            format!("chart_name is not a chart. Charts: see {DOCS}."),
            "chart_name",
        ));
    }
    if fr_db::chart_extras::count_saved_charts(&client, project_id).await? >= 200 {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "A project can save 200 charts.",
        ));
    }
    let now = request_now(state);
    let view = input.view.unwrap_or_else(|| json!({}));
    let row = fr_db::chart_extras::insert_saved_chart(
        &client,
        &fr_db::chart_extras::NewSavedChart {
            id: &fr_core::ids::new_id("sc", 14, &crate::apps::random_bytes()?),
            project_id,
            name: &input.name,
            chart_name: &input.chart_name,
            view: &view,
            created_by: user_id(&principal).as_deref(),
            now,
        },
    )
    .await?;
    Ok(saved_chart_json(&row))
}

async fn saved_chart_detail(
    State(state): State<AppState>,
    Path((project_id, saved_chart_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match saved_chart_detail_answer(&state, &project_id, &saved_chart_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn saved_chart_detail_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let row = fr_db::chart_extras::saved_chart(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Saved chart"))?;
    Ok(saved_chart_json(&row))
}

async fn saved_chart_update(
    State(state): State<AppState>,
    Path((project_id, saved_chart_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match saved_chart_update_answer(&state, &project_id, &saved_chart_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn saved_chart_update_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE).await?;
    let row = fr_db::chart_extras::saved_chart(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Saved chart"))?;
    let input = parse_saved_chart_update(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let row = fr_db::chart_extras::update_saved_chart(
        &client,
        &row.id,
        input.name.as_deref(),
        input.view.as_ref(),
        request_now(state),
    )
    .await?;
    Ok(saved_chart_json(&row))
}

async fn saved_chart_delete(
    State(state): State<AppState>,
    Path((project_id, saved_chart_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match saved_chart_delete_answer(&state, &project_id, &saved_chart_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn saved_chart_delete_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE).await?;
    let row = fr_db::chart_extras::saved_chart(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Saved chart"))?;
    fr_db::chart_extras::delete_saved_chart(&client, &row.id).await?;
    Ok(json!({
        "object": "saved_chart",
        "id": row.id,
        "deleted_at": jsnum(request_now(state).timestamp_millis() as f64),
    }))
}

// ---- Annotations ----------------------------------------------------------------------------

fn annotation_json(
    row: &fr_db::chart_extras::AnnotationRow,
    who: &HashMap<String, fr_db::chart_extras::Author>,
) -> Value {
    let created_by = row.created_by.as_ref().map(|id| match who.get(id) {
        Some(author) => json!({
            "id": author.id,
            "email": author.email,
            "name": author.name,
        }),
        None => json!({ "id": id, "email": null, "name": null }),
    });
    json!({
        "object": "chart_annotation",
        "id": row.id,
        "title": row.title,
        "description": row.description,
        "start_date": row.start_date,
        "end_date": row.end_date,
        "created_by": created_by,
        "created_at": jsnum(row.created_at.timestamp_millis() as f64),
        "updated_at": jsnum(row.updated_at.timestamp_millis() as f64),
    })
}

fn annotation_day(name: &str, value: Option<&str>) -> Result<Option<String>, V2Error> {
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
    let real = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok();
    if !real {
        return Err(invalid());
    }
    Ok(Some(value.to_owned()))
}

async fn annotations_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: axum::http::Uri,
) -> Response {
    match annotations_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn annotations_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &axum::http::Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let from = annotation_day("start_date", first(query, "start_date"))?;
    let to = annotation_day("end_date", first(query, "end_date"))?;
    if let (Some(from), Some(to)) = (&from, &to)
        && to < from
    {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            "end_date",
        ));
    }
    let rows = fr_db::chart_extras::annotations_between(
        &client,
        project_id,
        from.as_deref(),
        to.as_deref(),
    )
    .await?;
    let who = fr_db::chart_extras::authors(
        &client,
        &rows
            .iter()
            .map(|row| row.created_by.clone())
            .collect::<Vec<_>>(),
    )
    .await?;
    drop(client);
    Ok(list_of(
        uri,
        query,
        rows.iter().map(|row| annotation_json(row, &who)).collect(),
        None,
    ))
}

async fn annotation_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match annotation_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn annotation_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = v2::authorize_principal(&client, state, headers, project_id, WRITE).await?;
    let input = parse_annotation_create(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let end = input
        .end_date
        .clone()
        .unwrap_or_else(|| input.start_date.clone());
    if end < input.start_date {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            "end_date",
        ));
    }
    if fr_db::chart_extras::count_annotations(&client, project_id).await? >= 1000 {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "A project can have 1000 chart annotations.",
        ));
    }
    let now = request_now(state);
    let created_by = user_id(&principal);
    let row = fr_db::chart_extras::insert_annotation(
        &client,
        &fr_db::chart_extras::NewAnnotation {
            id: &fr_core::ids::new_id("chartannot", 12, &crate::apps::random_bytes()?),
            project_id,
            start_date: &input.start_date,
            end_date: &end,
            title: &input.title,
            description: input.description.as_deref(),
            created_by: created_by.as_deref(),
            now,
        },
    )
    .await?;
    let who = fr_db::chart_extras::authors(&client, std::slice::from_ref(&row.created_by)).await?;
    Ok(annotation_json(&row, &who))
}

async fn annotation_detail(
    State(state): State<AppState>,
    Path((project_id, annotation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match annotation_detail_answer(&state, &project_id, &annotation_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn annotation_detail_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let row = fr_db::chart_extras::annotation(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Chart annotation"))?;
    let who = fr_db::chart_extras::authors(&client, std::slice::from_ref(&row.created_by)).await?;
    Ok(annotation_json(&row, &who))
}

async fn annotation_update(
    State(state): State<AppState>,
    Path((project_id, annotation_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match annotation_update_answer(&state, &project_id, &annotation_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn annotation_update_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE).await?;
    let row = fr_db::chart_extras::annotation(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Chart annotation"))?;
    let input = parse_annotation_update(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let start = input
        .start_date
        .clone()
        .unwrap_or_else(|| row.start_date.clone());
    let end = match &input.end_date {
        Some(None) => start.clone(),
        Some(Some(end)) => end.clone(),
        None if input.start_date.is_some() && row.end_date == row.start_date => start.clone(),
        None => row.end_date.clone(),
    };
    if end < start {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            if input.end_date.is_some() {
                "end_date"
            } else {
                "start_date"
            },
        ));
    }
    let title = input.title.clone().unwrap_or_else(|| row.title.clone());
    let description = match &input.description {
        Some(value) => value.clone(),
        None => row.description.clone(),
    };
    let row = fr_db::chart_extras::update_annotation(
        &client,
        &row.id,
        &fr_db::chart_extras::AnnotationValues {
            start_date: &start,
            end_date: &end,
            title: &title,
            description: description.as_deref(),
            now: request_now(state),
        },
    )
    .await?;
    let who = fr_db::chart_extras::authors(&client, std::slice::from_ref(&row.created_by)).await?;
    Ok(annotation_json(&row, &who))
}

async fn annotation_delete(
    State(state): State<AppState>,
    Path((project_id, annotation_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match annotation_delete_answer(&state, &project_id, &annotation_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn annotation_delete_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE).await?;
    let row = fr_db::chart_extras::annotation(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Chart annotation"))?;
    fr_db::chart_extras::delete_annotation(&client, &row.id).await?;
    Ok(json!({
        "object": "chart_annotation",
        "id": row.id,
        "deleted_at": jsnum(request_now(state).timestamp_millis() as f64),
    }))
}

// ---- Share links ----------------------------------------------------------------------------

/// `MAX_SHARES` in `chart-extras.ts`.
const MAX_SHARES: i64 = 200;

/// The public URL's token: `cs_` and 32 base64url characters (192 random bits). Only its SHA-256
/// is looked up.
fn share_token() -> Result<String, V2Error> {
    use base64::Engine as _;
    let mut bytes = [0_u8; 24];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| V2Error::internal(format!("no randomness: {error}")))?;
    Ok(format!(
        "cs_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    ))
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `shareOrigin(deps, c)`: the API URL, then the public URL, then the request's own origin.
fn share_origin(state: &AppState, uri: &axum::http::Uri, headers: &HeaderMap) -> String {
    let origin = state
        .api_url()
        .or_else(|| state.public_url())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let scheme = headers
                .get("x-forwarded-proto")
                .and_then(|value| value.to_str().ok())
                .or_else(|| uri.scheme_str())
                .unwrap_or("http");
            let host = headers
                .get("x-forwarded-host")
                .or_else(|| headers.get(header::HOST))
                .and_then(|value| value.to_str().ok())
                .or_else(|| uri.authority().map(|authority| authority.as_str()))
                .unwrap_or("localhost");
            format!("{scheme}://{host}")
        });
    origin.trim_end_matches('/').to_owned()
}

fn share_json(
    row: &fr_db::chart_extras::ChartShareRow,
    origin: &str,
    who: &HashMap<String, fr_db::chart_extras::Author>,
) -> Value {
    let snapshot: fr_charts::share::ChartSnapshot = serde_json::from_value(row.snapshot.clone())
        .unwrap_or_else(|_| {
            serde_json::from_value(serde_json::json!({
                "v": 1,
                "chart": row.chart_name,
                "title": "",
                "description": "",
                "project": "",
                "type": "line",
                "resolution": "day",
                "start_date": "1970-01-01",
                "end_date": "1970-01-01",
                "currency": "USD",
                "environment": "production",
                "computed_at": 0,
                "context": [],
                "measure": {"name": "", "unit": "#", "precision": 0},
                "periods": [],
                "series": [],
                "stats": []
            }))
            .expect("the fallback snapshot is valid")
        });
    let created_by = row.created_by.as_ref().map(|id| match who.get(id) {
        Some(author) => json!({ "id": author.id, "email": author.email, "name": author.name }),
        None => json!({ "id": id, "email": null, "name": null }),
    });
    json!({
        "object": "chart_share",
        "id": row.id,
        "chart_name": row.chart_name,
        "title": snapshot.title,
        "url": format!("{origin}/share/charts/{}", row.token),
        "image_url": format!("{origin}/share/charts/{}/og.png", row.token),
        "view": row.view,
        "start_date": snapshot.start_date,
        "end_date": snapshot.end_date,
        "created_by": created_by,
        "created_at": jsnum(row.created_at.timestamp_millis() as f64),
        "revoked_at": row
            .revoked_at
            .map(|at| json!(jsnum(at.timestamp_millis() as f64)))
            .unwrap_or(Value::Null),
    })
}

/// `chartAnswer`: runs the chart endpoints in process, so a share holds exactly what the chart
/// API answers for that view (same parameters, checks and labels).
async fn chart_answer(
    state: &AppState,
    project_id: &str,
    chart_name: &str,
    headers: &HeaderMap,
    path: &str,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    match path {
        "data" => match chart_data_answer(state, project_id, chart_name, headers, query).await {
            Ok((body, _)) => Ok(body),
            Err(error) => Err(chart_view_error(error)),
        },
        _ => match chart_options_answer(state, project_id, chart_name, headers, query).await {
            Ok(body) => Ok(body),
            Err(error) => Err(chart_view_error(error)),
        },
    }
}

/// `new V2Error(status, type, \`The chart view is not valid: ${message}\`, \`view.${param}\`)`.
fn chart_view_error(error: V2Error) -> V2Error {
    let param = error
        .param
        .as_ref()
        .map(|param| format!("view.{param}"))
        .unwrap_or_else(|| "view".to_owned());
    V2Error {
        status: error.status,
        kind: error.kind,
        message: format!("The chart view is not valid: {}", error.message),
        param: Some(param),
        retryable: error.retryable,
    }
}

fn chart_view_of(value: &Value) -> fr_charts::ChartView {
    let object = value.as_object();
    let text = |key: &str| {
        object
            .and_then(|object| object.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    fr_charts::ChartView {
        range: text("range"),
        start: text("start"),
        end: text("end"),
        res: text("res"),
        segment: text("segment"),
        filters: text("filters"),
        sel: text("sel"),
        env: match text("env").as_deref() {
            Some("sandbox") => Some(fr_charts::Environment::Sandbox),
            Some("production") => Some(fr_charts::Environment::Production),
            _ => None,
        },
        compare: object
            .and_then(|object| object.get("compare"))
            .and_then(Value::as_bool),
        type_: text("type"),
        m: text("m"),
    }
}

async fn chart_shares_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: axum::http::Uri,
) -> Response {
    match chart_shares_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn chart_shares_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &axum::http::Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ).await?;
    let chart_name = first(query, "chart_name");
    let rows = fr_db::chart_extras::chart_shares(&client, project_id, chart_name).await?;
    let who = fr_db::chart_extras::authors(
        &client,
        &rows
            .iter()
            .map(|row| row.created_by.clone())
            .collect::<Vec<_>>(),
    )
    .await?;
    let origin = share_origin(state, uri, headers);
    let items = rows
        .iter()
        .map(|row| share_json(row, &origin, &who))
        .collect();
    Ok(list_of(uri, query, items, None))
}

async fn chart_share_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> Response {
    match chart_share_create_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn chart_share_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = v2::authorize_principal(&client, state, headers, project_id, WRITE).await?;
    let input = parse_share_create(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let Some(def) = chart_def(&input.chart_name) else {
        return Err(V2Error::param(
            format!("chart_name is not a chart. Charts: see {DOCS}."),
            "chart_name",
        ));
    };
    if fr_db::chart_extras::count_active_chart_shares(&client, project_id).await? >= MAX_SHARES {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            format!("A project can have {MAX_SHARES} active share links. Revoke one first."),
        ));
    }
    let view = input.view.as_ref().map(chart_view_of).unwrap_or_default();
    let now = request_now(state);
    let query = fr_charts::view_query(def, &view, now.timestamp_millis());
    let environment = query
        .iter()
        .find(|(key, _)| key == "environment")
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| "production".to_owned());
    let options_query = vec![("environment".to_owned(), environment)];
    let project = async {
        Ok::<_, V2Error>(fr_db::chart_extras::share_project_name(&client, project_id).await?)
    };
    let (chart, options, project) = futures::future::try_join3(
        chart_answer(state, project_id, &def.name, headers, "data", &query),
        chart_answer(
            state,
            project_id,
            &def.name,
            headers,
            "options",
            &options_query,
        ),
        project,
    )
    .await?;
    let chart: fr_charts::share::ChartBody = serde_json::from_value(chart)
        .map_err(|error| V2Error::internal(format!("chart answer: {error}")))?;
    let options: fr_charts::share::ChartOptionsBody = serde_json::from_value(options)
        .map_err(|error| V2Error::internal(format!("chart options: {error}")))?;
    let snapshot = fr_charts::share::build_snapshot(
        def,
        &chart,
        &options,
        &view,
        project.as_deref().unwrap_or(""),
        now.timestamp_millis(),
    );
    // The PNG preview is drawn once, here: the public og.png then serves it without drawing.
    let image = crate::pay::public_pages::card_png_base64(&snapshot);
    let token = share_token()?;
    let view_json = input.view.clone().unwrap_or_else(|| json!({}));
    let row = fr_db::chart_extras::insert_chart_share(
        &client,
        &fr_db::chart_extras::NewChartShare {
            id: &fr_core::ids::new_id("chartshare", 12, &crate::apps::random_bytes()?),
            project_id,
            token: &token,
            token_hash: &sha256_hex(&token),
            chart_name: &def.name,
            view: &view_json,
            snapshot: &serde_json::to_value(&snapshot)
                .map_err(|error| V2Error::internal(format!("snapshot: {error}")))?,
            image: &image,
            created_by: user_id(&principal).as_deref(),
            now,
        },
    )
    .await?;
    let who = fr_db::chart_extras::authors(&client, std::slice::from_ref(&row.created_by)).await?;
    Ok(share_json(&row, &share_origin(state, uri, headers), &who))
}

async fn chart_share_delete(
    State(state): State<AppState>,
    Path((project_id, share_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match chart_share_delete_answer(&state, &project_id, &share_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn chart_share_delete_answer(
    state: &AppState,
    project_id: &str,
    id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE).await?;
    let row = fr_db::chart_extras::active_chart_share(&client, project_id, id)
        .await?
        .ok_or_else(|| not_found("Share link"))?;
    let now = request_now(state);
    fr_db::chart_extras::revoke_chart_share(&client, &row.id, now).await?;
    Ok(json!({
        "object": "chart_share",
        "id": row.id,
        "deleted_at": jsnum(now.timestamp_millis() as f64),
    }))
}

struct ShareCreate {
    chart_name: String,
    view: Option<Value>,
}

fn parse_share_create(value: &Value) -> Result<ShareCreate, Issue> {
    let object = object_of(value, "")?;
    let chart_name = required_string(object, "chart_name", "")?;
    if chart_name.is_empty() {
        return Err(Issue::dirty(
            "chart_name",
            "String must contain at least 1 character(s)",
        ));
    }
    check_max(&chart_name, 80, "", "chart_name")?;
    let view = match object.get("view") {
        None => None,
        Some(value) => Some(view_of(value)?),
    };
    if let Some(issue) = fr_db::zod::unknown_keys(object, &["chart_name", "view"], "") {
        return Err(issue);
    }
    Ok(ShareCreate { chart_name, view })
}

// ---- Body schemas ---------------------------------------------------------------------------

use fr_db::Executor;
use fr_db::zod::Issue;

struct SavedChartCreate {
    name: String,
    chart_name: String,
    view: Option<Value>,
}

struct SavedChartUpdate {
    name: Option<String>,
    view: Option<Value>,
}

struct AnnotationCreate {
    title: String,
    description: Option<String>,
    start_date: String,
    end_date: Option<String>,
}

struct AnnotationUpdate {
    title: Option<String>,
    /// `Some(None)` is an explicit `null`.
    description: Option<Option<String>>,
    start_date: Option<String>,
    /// `Some(None)` is an explicit `null`.
    end_date: Option<Option<String>>,
}

fn object_of<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, Issue> {
    match value {
        Value::Object(object) => Ok(object),
        other => Err(Issue::new(
            path,
            format!("Expected object, received {}", fr_db::zod::zod_type(other)),
        )),
    }
}

fn required_string(object: &Map<String, Value>, key: &str, path: &str) -> Result<String, Issue> {
    match object.get(key) {
        None => Err(Issue::new(&fr_db::zod::child(path, key), "Required")),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(other) => Err(fr_db::zod::expected(
            other,
            "string",
            &fr_db::zod::child(path, key),
        )),
    }
}

fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<String>, Issue> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(other) => Err(fr_db::zod::expected(
            other,
            "string",
            &fr_db::zod::child(path, key),
        )),
    }
}

fn check_max(value: &str, max: usize, path: &str, key: &str) -> Result<(), Issue> {
    if fr_db::zod::utf16_len(value) > max {
        return Err(Issue::dirty(
            &fr_db::zod::child(path, key),
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(())
}

/// `Day` in `saved-charts.ts`: `^\d{4}-\d{2}-\d{2}$` with a custom message.
fn day_string(value: &str, path: &str) -> Result<(), Issue> {
    let bytes = value.as_bytes();
    let matches = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
    if matches {
        Ok(())
    } else {
        Err(Issue::dirty(path, "must be a date such as 2026-01-31"))
    }
}

/// `Day` in `chart-extras.ts`: the regex then a real calendar day.
fn real_day_string(value: &str, path: &str) -> Result<(), Issue> {
    day_string(value, path)?;
    if chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
        Ok(())
    } else {
        Err(Issue::dirty(path, "is not a real day"))
    }
}

fn view_of(value: &Value) -> Result<Value, Issue> {
    let object = object_of(value, "view")?;
    let at = |key: &str| fr_db::zod::child("view", key);
    let string = |key: &str, max: usize| -> Result<(), Issue> {
        if let Some(text) = optional_string(object, key, "view")? {
            check_max(&text, max, "view", key)?;
        }
        Ok(())
    };
    string("range", 20)?;
    if let Some(day) = optional_string(object, "start", "view")? {
        day_string(&day, &at("start"))?;
    }
    if let Some(day) = optional_string(object, "end", "view")? {
        day_string(&day, &at("end"))?;
    }
    string("res", 20)?;
    string("segment", 60)?;
    string("filters", 4000)?;
    string("sel", 2000)?;
    if let Some(environment) = optional_string(object, "env", "view")?
        && environment != "production"
        && environment != "sandbox"
    {
        return Err(Issue::dirty(
            &at("env"),
            format!(
                "Invalid enum value. Expected 'production' | 'sandbox', received '{environment}'"
            ),
        ));
    }
    if let Some(compare) = object.get("compare")
        && !matches!(compare, Value::Bool(_))
    {
        return Err(fr_db::zod::expected(compare, "boolean", &at("compare")));
    }
    if let Some(chart_type) = optional_string(object, "type", "view")? {
        let allowed = [
            "line",
            "stacked_area",
            "column",
            "stacked_column",
            "percent_column",
        ];
        if !allowed.contains(&chart_type.as_str()) {
            let list = allowed
                .iter()
                .map(|value| format!("'{value}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(Issue::dirty(
                &at("type"),
                format!("Invalid enum value. Expected {list}, received '{chart_type}'"),
            ));
        }
    }
    if let Some(m) = optional_string(object, "m", "view")?
        && (!(1..=2).contains(&m.len()) || !m.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(Issue::dirty(&at("m"), "Invalid"));
    }
    if let Some(issue) = fr_db::zod::unknown_keys(
        object,
        &[
            "range", "start", "end", "res", "segment", "filters", "sel", "env", "compare", "type",
            "m",
        ],
        "view",
    ) {
        return Err(issue);
    }
    Ok(Value::Object(object.clone()))
}

fn parse_saved_chart_create(value: &Value) -> Result<SavedChartCreate, Issue> {
    let object = object_of(value, "")?;
    let name = required_string(object, "name", "")?;
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err(Issue::dirty(
            "name",
            "String must contain at least 1 character(s)",
        ));
    }
    check_max(&name, 120, "", "name")?;
    let chart_name = required_string(object, "chart_name", "")?;
    if chart_name.is_empty() {
        return Err(Issue::dirty(
            "chart_name",
            "String must contain at least 1 character(s)",
        ));
    }
    check_max(&chart_name, 80, "", "chart_name")?;
    let view = match object.get("view") {
        None => None,
        Some(value) => Some(view_of(value)?),
    };
    if let Some(issue) = fr_db::zod::unknown_keys(object, &["name", "chart_name", "view"], "") {
        return Err(issue);
    }
    Ok(SavedChartCreate {
        name,
        chart_name,
        view,
    })
}

fn parse_saved_chart_update(value: &Value) -> Result<SavedChartUpdate, Issue> {
    let object = object_of(value, "")?;
    let name = match optional_string(object, "name", "")? {
        None => None,
        Some(name) => {
            let name = name.trim().to_owned();
            if name.is_empty() {
                return Err(Issue::dirty(
                    "name",
                    "String must contain at least 1 character(s)",
                ));
            }
            check_max(&name, 120, "", "name")?;
            Some(name)
        }
    };
    let view = match object.get("view") {
        None => None,
        Some(value) => Some(view_of(value)?),
    };
    if let Some(issue) = fr_db::zod::unknown_keys(object, &["name", "view"], "") {
        return Err(issue);
    }
    Ok(SavedChartUpdate { name, view })
}

fn description_of(
    object: &Map<String, Value>,
    path: &str,
) -> Result<Option<Option<String>>, Issue> {
    match object.get("description") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => {
            let text = text.trim().to_owned();
            check_max(&text, 1000, path, "description")?;
            Ok(Some((!text.is_empty()).then_some(text)))
        }
        Some(other) => Err(fr_db::zod::expected(
            other,
            "string",
            &fr_db::zod::child(path, "description"),
        )),
    }
}

fn parse_annotation_create(value: &Value) -> Result<AnnotationCreate, Issue> {
    let object = object_of(value, "")?;
    let title = required_string(object, "title", "")?.trim().to_owned();
    if title.is_empty() {
        return Err(Issue::dirty(
            "title",
            "String must contain at least 1 character(s)",
        ));
    }
    check_max(&title, 120, "", "title")?;
    let description = description_of(object, "")?.flatten();
    let start_date = required_string(object, "start_date", "")?;
    real_day_string(&start_date, "start_date")?;
    let end_date = match object.get("end_date") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            real_day_string(text, "end_date")?;
            Some(text.clone())
        }
        Some(other) => {
            return Err(fr_db::zod::expected(other, "string", "end_date"));
        }
    };
    if let Some(issue) = fr_db::zod::unknown_keys(
        object,
        &["title", "description", "start_date", "end_date"],
        "",
    ) {
        return Err(issue);
    }
    Ok(AnnotationCreate {
        title,
        description,
        start_date,
        end_date,
    })
}

fn parse_annotation_update(value: &Value) -> Result<AnnotationUpdate, Issue> {
    let object = object_of(value, "")?;
    let title = match optional_string(object, "title", "")? {
        None => None,
        Some(title) => {
            let title = title.trim().to_owned();
            if title.is_empty() {
                return Err(Issue::dirty(
                    "title",
                    "String must contain at least 1 character(s)",
                ));
            }
            check_max(&title, 120, "", "title")?;
            Some(title)
        }
    };
    let description = description_of(object, "")?;
    let start_date = match optional_string(object, "start_date", "")? {
        None => None,
        Some(value) => {
            real_day_string(&value, "start_date")?;
            Some(value)
        }
    };
    let end_date = match object.get("end_date") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => {
            real_day_string(text, "end_date")?;
            Some(Some(text.clone()))
        }
        Some(other) => {
            return Err(fr_db::zod::expected(other, "string", "end_date"));
        }
    };
    if let Some(issue) = fr_db::zod::unknown_keys(
        object,
        &["title", "description", "start_date", "end_date"],
        "",
    ) {
        return Err(issue);
    }
    Ok(AnnotationUpdate {
        title,
        description,
        start_date,
        end_date,
    })
}
