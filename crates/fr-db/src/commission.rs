//! Store commission with the project's context (`apps/server/src/services/commission.ts`).
//!
//! `programsOfApps` reads each app's Small Business Program (App Store) or Small Business
//! Accelerator (Amazon) dates; `commissionRateFor` is the one-rate form the event writer uses: the
//! app's programs and, for a Google Play one-time purchase, the app's Play sales earlier in the
//! same calendar year and environment (the $1M tier), summed instead of loading the whole history.

use chrono::{DateTime, Datelike, TimeZone, Utc};
use fr_core::commission::{CommissionContext, CommissionSettings, commission_rate, periods_from};
use serde_json::Value;

use crate::models::QueryError;
use crate::{Client, Executor};

/// `programsOfApps`: `(app id, app type, credentials)` → the settings with each enrolled app's
/// program periods. An object with `enrolled: false` is skipped; an object's `periods` or a bare
/// list are the periods.
pub fn programs_of_apps<'a>(
    apps: impl IntoIterator<Item = (&'a str, &'a str, &'a Value)>,
) -> CommissionSettings {
    let mut settings = CommissionSettings::default();
    for (id, app_type, credentials) in apps {
        let raw = match app_type {
            "app_store" | "mac_app_store" => credentials.get("small_business_program"),
            "amazon" => credentials.get("small_business_accelerator"),
            _ => None,
        };
        let Some(raw) = raw else {
            continue;
        };
        let periods = match raw {
            Value::Object(map) => {
                if map.get("enrolled") == Some(&Value::Bool(false)) {
                    continue;
                }
                periods_from(map.get("periods").unwrap_or(&Value::Null))
            }
            other => periods_from(other),
        };
        if !periods.is_empty() {
            settings.programs.insert(id.to_owned(), periods);
        }
    }
    settings
}

/// `RateInput` of `commissionRateFor`.
#[derive(Debug, Clone)]
pub struct RateFor<'a> {
    pub store: &'a str,
    pub app_id: Option<&'a str>,
    pub at: DateTime<Utc>,
    /// `one_time`, `renewal`, `purchase`…
    pub kind: &'a str,
    pub is_sandbox: bool,
    pub country: Option<&'a str>,
    pub first_seen: Option<DateTime<Utc>>,
}

/// `commissionRateFor(db, projectId, r)`: one rate without loading the project's whole Google Play
/// history.
pub async fn commission_rate_for(
    client: &Client,
    project_id: &str,
    rate: &RateFor<'_>,
) -> Result<f64, QueryError> {
    let mut apps = Vec::new();
    if let Some(app_id) = rate.app_id {
        let rows = client
            .query(
                "select id, type, credentials from apps where id = $1",
                &[&app_id],
            )
            .await?;
        for row in &rows {
            let id: String = row.get("id");
            let app_type: String = row.get("type");
            let credentials: Value = row.get("credentials");
            apps.push((id, app_type, credentials));
        }
    }
    let settings = programs_of_apps(
        apps.iter()
            .map(|(id, app_type, credentials)| (id.as_str(), app_type.as_str(), credentials)),
    );
    let mut ytd = 0.0;
    if rate.store == "play_store"
        && rate.kind == "one_time"
        && let Some(app_id) = rate.app_id
    {
        let year_start = Utc
            .with_ymd_and_hms(rate.at.year(), 1, 1, 0, 0, 0)
            .single()
            .unwrap_or(rate.at);
        let rows = client
            .query(
                "select revenue_usd, kind from transactions where project_id = $1 and app_id = $2 \
                 and store = 'play_store' and is_sandbox = $3 and purchased_at >= $4 \
                 and purchased_at < $5",
                &[
                    &project_id,
                    &app_id,
                    &rate.is_sandbox,
                    &year_start,
                    &rate.at,
                ],
            )
            .await?;
        for row in &rows {
            let usd: f64 = row.get("revenue_usd");
            let kind: String = row.get("kind");
            if matches!(kind.as_str(), "purchase" | "renewal" | "one_time") && usd > 0.0 {
                ytd += usd;
            }
        }
    }
    Ok(commission_rate(
        &CommissionContext {
            store: rate.store,
            app_id: rate.app_id,
            at: rate.at.timestamp_millis(),
            kind: rate.kind,
            country: rate.country,
            first_seen: rate.first_seen.map(|date| date.timestamp_millis()),
        },
        &settings,
        ytd,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn programs_follow_the_app_type_and_the_enrolled_flag() {
        let enrolled = json!({ "small_business_program": [{ "entry_date": "2024-01-01" }] });
        let object =
            json!({ "small_business_program": { "periods": [{ "entry_date": "2024-01-01" }] } });
        let left = json!({ "small_business_program": { "enrolled": false, "periods": [{ "entry_date": "2024-01-01" }] } });
        let amazon = json!({ "small_business_accelerator": [{ "entry_date": "2024-01-01" }] });
        let play = json!({ "small_business_program": [{ "entry_date": "2024-01-01" }] });
        let settings = programs_of_apps([
            ("a", "app_store", &enrolled),
            ("b", "mac_app_store", &object),
            ("c", "app_store", &left),
            ("d", "amazon", &amazon),
            ("e", "play_store", &play),
        ]);
        let ids: Vec<&str> = settings.programs.keys().map(String::as_str).collect();
        assert_eq!(ids, vec!["a", "b", "d"]);
    }
}
