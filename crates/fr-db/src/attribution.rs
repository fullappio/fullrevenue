//! SQL behind `GET /v2/projects/{project_id}/attribution/report`: the attribution rows the report
//! reads live in the chart loader (`crate::charts`); this is the media-source picker.

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// `selectDistinct media_source … is not null limit 200`: the media sources the filter offers.
pub async fn media_sources(client: &Client, project_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select distinct media_source from customer_attribution \
             where project_id = $1 and media_source is not null limit 200",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| row.get::<_, Option<String>>("media_source"))
        .collect())
}
