//! Apple AdServices attribution tokens: `adServicesToAttributes` and `resolveAdServicesToken`
//! (`apps/server/src/services/attribution.ts`).
//!
//! iOS posts the token (`POST /v1/subscribers/{id}/adservices_attribution`, or
//! `aad_attribution_token` on a receipt). After the answer, the token is sent to Apple's public
//! attribution API through the outbound transport. Apple answers 404 until its record is ready, so
//! a 404, a 5xx or a network failure is tried again, up to four attempts five seconds apart. The
//! record becomes the reserved Apple Search Ads attributes, written once (a value the customer
//! already has is kept), and the `customer_attribution` row is rebuilt. A failure is logged and
//! dropped: the SDK does not post a token twice.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::AppState;
use crate::deferred::Deferred;
use crate::webhook_delivery::HttpRequest;

pub(crate) const ADSERVICES_URL: &str = "https://api-adservices.apple.com/api/v1/";
const ATTEMPTS: usize = 4;
const RETRY_DELAY_MS: u64 = 5_000;

/// `adServicesToAttributes`: Apple's record as the reserved Apple Search Ads attributes; nothing
/// when Apple says the install was not attributed.
pub(crate) fn ad_services_to_attributes(
    record: &Value,
    now_ms: i64,
) -> Vec<fr_db::sdk_surface::AttributeWrite> {
    if record.get("attribution") != Some(&Value::Bool(true)) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut put = |key: &str, value: Option<&Value>| {
        let text = match value {
            None | Some(Value::Null) => return,
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        if !text.is_empty() {
            out.push((key.to_owned(), Some(text), now_ms));
        }
    };
    let field = |name: &str| record.get(name);
    put(
        "$mediaSource",
        Some(&Value::String("Apple Search Ads".to_owned())),
    );
    put("$campaign", field("campaignId"));
    put("$adGroup", field("adGroupId"));
    put("$keyword", field("keywordId"));
    put("$ad", field("adId"));
    put("$appleAdsCampaignId", field("campaignId"));
    put("$appleAdsAdGroupId", field("adGroupId"));
    put("$appleAdsKeywordId", field("keywordId"));
    put("$appleAdsAdId", field("adId"));
    put("$appleAdsOrgId", field("orgId"));
    put("$appleAdsCountryOrRegion", field("countryOrRegion"));
    put("$claimType", field("claimType"));
    put("$conversionType", field("conversionType"));
    out
}

/// `setAttributionOnce`: keys the customer already has are kept (advertising identifiers and
/// `$ip` are device facts, so the newest wins); then `customer_attribution` is rebuilt.
pub(crate) async fn set_attribution_once(
    client: &fr_db::Client,
    customer_id: &str,
    attributes: Vec<fr_db::sdk_surface::AttributeWrite>,
    now: DateTime<Utc>,
) -> Result<(), fr_db::models::QueryError> {
    if attributes.is_empty() {
        return Ok(());
    }
    let stored = fr_db::models::attributes_for(client, customer_id).await?;
    let taken: std::collections::HashSet<&str> = stored
        .iter()
        .filter(|attribute| {
            !["$idfa", "$idfv", "$gpsAdId", "$ip"].contains(&attribute.key.as_str())
        })
        .map(|attribute| attribute.key.as_str())
        .collect();
    let fresh: Vec<fr_db::sdk_surface::AttributeWrite> = attributes
        .into_iter()
        .filter(|(key, _, _)| !taken.contains(key.as_str()))
        .collect();
    if fresh.is_empty() {
        return Ok(());
    }
    fr_db::sdk_surface::set_attributes(client, customer_id, &fresh, false).await?;
    fr_db::customers::sync_attribution_after_write(
        client,
        customer_id,
        fresh.iter().map(|(key, _, _)| key.as_str()),
        now,
    )
    .await
}

/// `inBackground(deps, () => resolveAdServicesToken(deps, customerId, token))`: queues the
/// resolution after the answer. Without a database URL or an outbound transport nothing is
/// queued (logged).
pub(crate) fn resolve_in_background(
    state: &AppState,
    deferred: &Deferred,
    customer_id: &str,
    token: &str,
) {
    let (Some(database_url), Some(transport)) = (
        state.database_url().map(str::to_owned),
        state.export_transport().cloned(),
    ) else {
        eprintln!("AdServices attribution: no outbound transport; the token is dropped");
        return;
    };
    let state = state.clone();
    let customer_id = customer_id.to_owned();
    let token = token.to_owned();
    deferred.push(async move {
        let record = match fetch_record(transport.as_ref(), &token).await {
            Some(record) => record,
            None => return,
        };
        let client = match fr_db::connect(&database_url).await {
            Ok(client) => client,
            Err(error) => {
                eprintln!("AdServices attribution: the database could not be opened: {error}");
                return;
            }
        };
        let now = state.now();
        let attributes = ad_services_to_attributes(&record, now.timestamp_millis());
        if let Err(error) = set_attribution_once(&client, &customer_id, attributes, now).await {
            eprintln!("AdServices attribution: the attributes could not be stored: {error}");
        }
    });
}

/// `resolveAdServicesToken`'s request loop: Apple's record, or `None` (logged) when Apple refused
/// the token or had no record after four attempts.
pub(crate) async fn fetch_record(
    transport: &dyn crate::webhook_delivery::ExportTransport,
    token: &str,
) -> Option<Value> {
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            transport.sleep(RETRY_DELAY_MS).await;
        }
        let response = match transport
            .send(HttpRequest {
                method: "POST".to_owned(),
                url: ADSERVICES_URL.to_owned(),
                headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
                body: token.to_owned(),
            })
            .await
        {
            Ok(response) => response,
            Err(error) => {
                eprintln!(
                    "AdServices attribution: Apple could not be reached: {}",
                    error.message
                );
                continue;
            }
        };
        if response.status == 404 || response.status >= 500 {
            continue;
        }
        if !(200..300).contains(&response.status) {
            eprintln!(
                "AdServices attribution: Apple refused the token ({})",
                response.status
            );
            return None;
        }
        return Some(serde_json::from_str(&response.body).unwrap_or(Value::Null));
    }
    eprintln!("AdServices attribution: no record from Apple after 4 attempts");
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_attributed_record_becomes_the_reserved_attributes() {
        let attributes = ad_services_to_attributes(
            &json!({
                "attribution": true, "orgId": 40669820, "campaignId": 542370539,
                "adGroupId": 542317095, "keywordId": 87675432, "adId": 542317136,
                "countryOrRegion": "US", "conversionType": "Download", "claimType": "Click"
            }),
            7,
        );
        let get = |key: &str| {
            attributes
                .iter()
                .find(|(name, _, _)| name == key)
                .and_then(|(_, value, _)| value.clone())
        };
        assert_eq!(get("$mediaSource").as_deref(), Some("Apple Search Ads"));
        assert_eq!(get("$campaign").as_deref(), Some("542370539"));
        assert_eq!(get("$appleAdsOrgId").as_deref(), Some("40669820"));
        assert_eq!(get("$appleAdsCountryOrRegion").as_deref(), Some("US"));
        assert_eq!(get("$claimType").as_deref(), Some("Click"));
        assert_eq!(attributes.len(), 13);
        assert!(ad_services_to_attributes(&json!({"attribution": false}), 7).is_empty());
    }
}
