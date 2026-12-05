//! `GET /v2/projects/{project_id}/transactions`: the Overview's "Recent transactions" feed.
//!
//! Source: `apps/server/src/routes/v2/extensions.ts`. The dashboard sends
//! `?limit=8&environment=production` (or `sandbox`) and follows `next_page` with "Show more".
//!
//! Wire rules kept exactly:
//! - `limit` clamped to 1..100 by `Number()` rules (default 20); `starting_after` is the last id of
//!   the previous page and an unknown one is a 400 `parameter_error`;
//! - the cursor is looked up in the whole project, then the keyset `(purchased_at, id) < cursor`
//!   pages newest first, so a cursor from another environment or customer still pages;
//! - `environment` accepts `sandbox`/`production` (an empty value means no filter) and anything else
//!   is the TypeScript's 400;
//! - `customer` resolves through the customer aliases like `findCustomer`; an unknown app user id
//!   answers an empty page, not a 404;
//! - every item is the TypeScript's `transaction` object: the customer's **original app user id** as
//!   `customer_id`, `price` only when both amount and currency are present, `country` as stored.
//!
//! Scope is RevenueCat's `customer_information:purchases:read`.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fr_db::transactions::TransactionFeedRow;
use serde_json::{Value, json};

use crate::AppState;
use crate::customers::environment_param;
use crate::v2::{V2Error, authorize, database, first, list_of, page_limit};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/v2/projects/{project_id}/transactions",
        get(transactions_list),
    )
}

async fn transactions_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match transactions_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn transactions_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:purchases:read",
    )
    .await?;
    let limit = page_limit(query);
    let environment = environment_param(query)?;
    let customer_id = match first(query, "customer").filter(|value| !value.is_empty()) {
        None => None,
        Some(app_user_id) => {
            match fr_db::customers::find_customer(&client, project_id, app_user_id).await? {
                Some(customer) => Some(customer.id),
                // `findCustomer` returning null is an empty page, not an error.
                None => return Ok(list_of(uri, query, Vec::new(), None)),
            }
        }
    };
    let after = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => None,
        Some(id) => Some(
            fr_db::transactions::cursor(&client, project_id, id)
                .await?
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a transaction in this project.",
                        "starting_after",
                    )
                })?,
        ),
    };
    let rows = fr_db::transactions::list(
        &client,
        project_id,
        environment,
        customer_id.as_deref(),
        after,
        (limit + 1) as i64,
    )
    .await?;
    let page = &rows[..limit.min(rows.len())];
    let next = if rows.len() > limit {
        page.last().map(|row| row.id.clone())
    } else {
        None
    };
    let items = page.iter().map(transaction_json).collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

/// The TypeScript's `transaction` object for one row.
fn transaction_json(row: &TransactionFeedRow) -> Value {
    json!({
        "object": "transaction",
        "id": row.id,
        "customer_id": row.app_user_id,
        "app_id": row.app_id,
        "store": row.store,
        "store_transaction_id": row.store_transaction_id,
        "product_identifier": row.product_identifier,
        "kind": row.kind,
        "environment": if row.is_sandbox { "sandbox" } else { "production" },
        "purchased_at": row.purchased_at.timestamp_millis(),
        "expires_at": match row.expires_at {
            Some(at) => json!(at.timestamp_millis()),
            None => Value::Null,
        },
        "revenue_in_usd": row.revenue_usd,
        // `t.priceAmount !== null && t.priceCurrency ? {amount, currency} : null`: a zero amount is
        // still a price; a missing currency is not.
        "price": match (&row.price_amount, &row.price_currency) {
            (Some(amount), Some(currency)) => json!({"amount": amount, "currency": currency}),
            _ => Value::Null,
        },
        "country": row.country_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn row() -> TransactionFeedRow {
        TransactionFeedRow {
            id: "txn_1".to_owned(),
            customer_id: "cus_1".to_owned(),
            app_user_id: "user_1".to_owned(),
            app_id: None,
            store: "app_store".to_owned(),
            store_transaction_id: "2000000000000001".to_owned(),
            product_identifier: "pro_monthly".to_owned(),
            kind: "purchase".to_owned(),
            is_sandbox: false,
            purchased_at: DateTime::from_timestamp_millis(1_700_000_000_000).unwrap(),
            expires_at: None,
            revenue_usd: 9.99,
            price_amount: Some(0.0),
            price_currency: Some("USD".to_owned()),
            country_code: None,
        }
    }

    #[test]
    fn item_matches_the_typescript_transaction_object() {
        let json = transaction_json(&row());
        assert_eq!(
            json,
            serde_json::json!({
                "object": "transaction",
                "id": "txn_1",
                "customer_id": "user_1",
                "app_id": null,
                "store": "app_store",
                "store_transaction_id": "2000000000000001",
                "product_identifier": "pro_monthly",
                "kind": "purchase",
                "environment": "production",
                "purchased_at": 1_700_000_000_000_i64,
                "expires_at": null,
                "revenue_in_usd": 9.99,
                "price": {"amount": 0.0, "currency": "USD"},
                "country": null,
            })
        );
    }

    #[test]
    fn price_needs_both_an_amount_and_a_currency() {
        let missing_currency = TransactionFeedRow {
            price_currency: None,
            ..row()
        };
        assert_eq!(transaction_json(&missing_currency)["price"], Value::Null);
        let missing_amount = TransactionFeedRow {
            price_amount: None,
            ..row()
        };
        assert_eq!(transaction_json(&missing_amount)["price"], Value::Null);
        let sandbox = TransactionFeedRow {
            is_sandbox: true,
            expires_at: Some(DateTime::from_timestamp_millis(1_700_086_400_000).unwrap()),
            ..row()
        };
        let json = transaction_json(&sandbox);
        assert_eq!(json["environment"], json!("sandbox"));
        assert_eq!(json["expires_at"], json!(1_700_086_400_000_i64));
    }
}
