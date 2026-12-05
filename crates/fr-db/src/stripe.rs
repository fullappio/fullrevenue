//! Database rows the Stripe notification endpoints read and write.
//!
//! Sources: `apps/server/src/stores/stripe/{notifications,connect-notifications}.ts`,
//! `apps/server/src/services/stripe-connect.ts` (`appsForAccount`, `deauthorizedInStripe`,
//! `accountUpdated`), `apps/server/src/stores/rejected.ts` and
//! `apps/server/src/services/web/checkout.ts` (`completeWebCheckout`'s row writes).
//!
//! Everything here is the database half of those services. The decisions (signature, routing,
//! mapping, statuses) live in `fr-stores` and `fr-api`.
//!
//! Gap: `disconnect_accounts` does not have the sealing key here, so it cannot remove the sealed
//! `stripe_connect_account_id` (the TypeScript's `dropConnection` reseals the credentials). It
//! clears the visible connection state and the connection row instead.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;
use crate::notifications::{NotificationAppRow, Recorded};

use crate::db::Executor;
use crate::db::Row;
/// `stripeConnected`: a connect account id is sealed (`secret_hints`) or saved plainly in
/// `credentials` by an older row.
fn stripe_connected(credentials: &Value, hints: &Value) -> bool {
    hints.get("stripe_connect_account_id").is_some()
        || credentials
            .get("stripe_connect_account_id")
            .and_then(Value::as_str)
            .is_some_and(|account| !account.trim().is_empty())
}

/// `appsForAccount`: the connected apps of an account id (hashed, as `stripe_connections` stores
/// it), connected and still using the platform key.
pub async fn apps_for_account(
    client: &Client,
    account: &str,
) -> Result<Vec<NotificationAppRow>, QueryError> {
    let hash = crate::models::sha256_hex(account);
    let rows = client
        .query(
            "select a.id, a.project_id, a.type, a.bundle_id, a.credentials, a.secrets, \
             a.secret_hints, a.notification_forward_url, a.last_notification_at \
             from stripe_connections c join apps a on a.id = c.app_id \
             where c.account_hash = $1 and c.status = 'connected' order by a.id",
            &[&hash],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| NotificationAppRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            app_type: row.get("type"),
            bundle_id: row.get("bundle_id"),
            credentials: row
                .get::<_, Option<Value>>("credentials")
                .unwrap_or_else(|| Value::Object(Default::default())),
            secrets: row.get("secrets"),
            secret_hints: row
                .get::<_, Option<Value>>("secret_hints")
                .unwrap_or_else(|| Value::Object(Default::default())),
            notification_forward_url: row.get("notification_forward_url"),
            last_notification_at: row.get("last_notification_at"),
        })
        .filter(|app| stripe_connected(&app.credentials, &app.secret_hints))
        .collect())
}

/// `dropConnection`: the connection row says why it ended, and the visible credential settings are
/// cleared. The sealed account id (in `apps.secrets`) is a documented gap.
pub async fn disconnect_accounts(
    client: &Client,
    app_ids: &[String],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    if app_ids.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = app_ids.to_vec();
    client
        .execute(
            "update stripe_connections set status = 'disconnected', account_hash = null, \
             disconnected_at = $2, disconnect_reason = 'Disconnected in Stripe', \
             charges_enabled = null, details_submitted = null, updated_at = $2 \
             where app_id = any($1)",
            &[&ids, &now],
        )
        .await?;
    client
        .execute(
            "update apps set credentials = coalesce(credentials, '{}'::jsonb) - 'stripe_connect_mode', \
             credentials_status = null, credentials_error = null, credentials_checked_at = null \
             where id = any($1)",
            &[&ids],
        )
        .await?;
    Ok(())
}

/// `accountUpdated`: the onboarding progress Stripe reports for a connected account.
pub async fn account_updated(
    client: &Client,
    app_ids: &[String],
    charges_enabled: Option<bool>,
    details_submitted: Option<bool>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    if app_ids.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = app_ids.to_vec();
    client
        .execute(
            "update stripe_connections set charges_enabled = coalesce($2, charges_enabled), \
             details_submitted = coalesce($3, details_submitted), updated_at = $4 \
             where app_id = any($1)",
            &[&ids, &charges_enabled, &details_submitted, &now],
        )
        .await?;
    Ok(())
}

/// `recordCredentialFailure`: the app's key was refused; the dashboard shows the alert.
pub async fn record_credential_failure(
    client: &Client,
    app_id: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let message: String = message.chars().take(500).collect();
    client
        .execute(
            "update apps set credentials_status = 'failing', credentials_error = $2, \
             credentials_checked_at = $3 where id = $1",
            &[&app_id, &message, &now],
        )
        .await?;
    Ok(())
}

// ---- store_notifications rows ----------------------------------------------------------------

/// One Stripe event as `processStripeEvent` inserts it (type and subtype included).
pub struct NewStripeNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    pub event_type: &'a str,
    pub subtype: Option<&'a str>,
    pub body: &'a str,
    pub received_at: DateTime<Utc>,
}

/// Inserts the event once. A redelivery of a row that was processed (even as `invalid`) is a
/// duplicate; a redelivery of a row left failed is processed again (its `forward_status` kept).
pub async fn record_stripe(
    client: &Client,
    n: &NewStripeNotification<'_>,
) -> Result<Recorded, QueryError> {
    let inserted = client
        .query(
            "insert into store_notifications (id, project_id, app_id, store, type, subtype, body, \
             created_at) values ($1, $2, $3, $4, $5, $6, $7, $8) \
             on conflict (id) do nothing returning id",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.event_type,
                &n.subtype,
                &n.body,
                &n.received_at,
            ],
        )
        .await?;
    if !inserted.is_empty() {
        return Ok(Recorded::Inserted);
    }
    let row = client
        .query_opt(
            "select processed_at from store_notifications where id = $1",
            &[&n.id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(Recorded::Retried);
    };
    let processed: Option<DateTime<Utc>> = row.get("processed_at");
    if processed.is_some() {
        return Ok(Recorded::AlreadyProcessed);
    }
    client
        .execute(
            "update store_notifications set body = $2, type = $3, subtype = $4, created_at = $5, \
             environment = null, processed_at = null, error = null, rejected = false \
             where id = $1",
            &[&n.id, &n.body, &n.event_type, &n.subtype, &n.received_at],
        )
        .await?;
    Ok(Recorded::Retried)
}

/// `finish({ processedAt, error: null, environment })`.
pub async fn finish_stripe(
    client: &Client,
    id: &str,
    processed_at: DateTime<Utc>,
    environment: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set processed_at = $2, error = null, environment = $3 \
             where id = $1",
            &[&id, &processed_at, &environment],
        )
        .await?;
    Ok(())
}

/// A signed body that is not an event: its own row, with the TypeScript's error and no processed
/// time. The random suffix keeps it from ever taking a real event's id.
pub struct InvalidStripeNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    pub body: &'a str,
    pub error: &'a str,
    pub received_at: DateTime<Utc>,
}

pub async fn insert_invalid_stripe(
    client: &Client,
    n: &InvalidStripeNotification<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, error, \
             created_at) values ($1, $2, $3, $4, $5, $6, $7) on conflict (id) do nothing",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.body,
                &n.error,
                &n.received_at,
            ],
        )
        .await?;
    Ok(())
}

/// One `recordConnectEvent` row: an account-level Connect event, processed for each app.
pub struct NewConnectNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    pub event_type: &'a str,
    pub body: &'a str,
    pub received_at: DateTime<Utc>,
    pub environment: &'a str,
}

pub async fn record_connect(
    client: &Client,
    n: &NewConnectNotification<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, type, body, \
             created_at, processed_at, environment) \
             values ($1, $2, $3, $4, $5, $6, $7, $7, $8) on conflict (id) do nothing",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.event_type,
                &n.body,
                &n.received_at,
                &n.environment,
            ],
        )
        .await?;
    Ok(())
}

// ---- Hosted Checkout completion ----------------------------------------------------------------

/// The `web_checkouts` row the hosted checkout reads and writes.
#[derive(Debug, Clone, PartialEq)]
pub struct WebCheckoutRow {
    pub id: String,
    pub project_id: String,
    pub app_id: String,
    pub source_type: String,
    pub source_id: Option<String>,
    pub offering_id: Option<String>,
    pub package_id: Option<String>,
    pub product_id: Option<String>,
    pub app_user_id: String,
    pub anonymous: bool,
    pub email: Option<String>,
    pub discount_id: Option<String>,
    pub discount_code: Option<String>,
    pub funnel_session_id: Option<String>,
    pub stripe_session_id: Option<String>,
    pub status: String,
    pub completed_at: Option<DateTime<Utc>>,
    pub is_sandbox: bool,
    pub amount_usd: Option<f64>,
    pub attributes: Value,
    pub redemption_seed: Option<String>,
    pub redemption_generation: i32,
    pub redemption_token_hash: Option<String>,
    pub previous_token_hashes: Value,
    pub redemption_expires_at: Option<DateTime<Utc>>,
    pub redemption_sent_at: Option<DateTime<Utc>>,
    pub redeemed_at: Option<DateTime<Utc>>,
    pub redeemed_customer_id: Option<String>,
    pub redeemed_app_user_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub(crate) const WEB_CHECKOUT_COLUMNS: &str = "id, project_id, app_id, source_type, source_id, \
     offering_id, package_id, product_id, app_user_id, anonymous, email, discount_id, \
     discount_code, funnel_session_id, stripe_session_id, status, completed_at, is_sandbox, \
     amount_usd, attributes, redemption_seed, redemption_generation, redemption_token_hash, \
     previous_token_hashes, redemption_expires_at, redemption_sent_at, redeemed_at, \
     redeemed_customer_id, redeemed_app_user_id, created_at";

pub(crate) fn web_checkout_from_row(row: &Row) -> WebCheckoutRow {
    WebCheckoutRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        source_type: row.get("source_type"),
        source_id: row.get("source_id"),
        offering_id: row.get("offering_id"),
        package_id: row.get("package_id"),
        product_id: row.get("product_id"),
        app_user_id: row.get("app_user_id"),
        anonymous: row.get("anonymous"),
        email: row.get("email"),
        discount_id: row.get("discount_id"),
        discount_code: row.get("discount_code"),
        funnel_session_id: row.get("funnel_session_id"),
        stripe_session_id: row.get("stripe_session_id"),
        status: row.get("status"),
        completed_at: row.get("completed_at"),
        is_sandbox: row.get("is_sandbox"),
        amount_usd: row.get("amount_usd"),
        attributes: row
            .get::<_, Option<Value>>("attributes")
            .unwrap_or_else(|| Value::Object(Default::default())),
        redemption_seed: row.get("redemption_seed"),
        redemption_generation: row.get("redemption_generation"),
        redemption_token_hash: row.get("redemption_token_hash"),
        previous_token_hashes: row
            .get::<_, Option<Value>>("previous_token_hashes")
            .unwrap_or_else(|| Value::Array(Vec::new())),
        redemption_expires_at: row.get("redemption_expires_at"),
        redemption_sent_at: row.get("redemption_sent_at"),
        redeemed_at: row.get("redeemed_at"),
        redeemed_customer_id: row.get("redeemed_customer_id"),
        redeemed_app_user_id: row.get("redeemed_app_user_id"),
        created_at: row.get("created_at"),
    }
}

/// The checkout a Stripe session belongs to (unique index on `stripe_session_id`).
pub async fn web_checkout_by_session(
    client: &Client,
    session_id: &str,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {WEB_CHECKOUT_COLUMNS} from web_checkouts \
                 where stripe_session_id = $1 limit 1"
            ),
            &[&session_id],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// One checkout by id.
pub async fn web_checkout_by_id(
    client: &Client,
    id: &str,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {WEB_CHECKOUT_COLUMNS} from web_checkouts where id = $1 limit 1"),
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// The `completed` flip, once: the row that changes is the winner that does the one-time work. The
/// discount use (and its code's) is counted in the same transaction, so a held use never looks free
/// in between.
#[allow(clippy::too_many_arguments)]
pub async fn complete_web_checkout(
    client: &mut Client,
    id: &str,
    now: DateTime<Utc>,
    email: Option<&str>,
    is_sandbox: bool,
    amount_usd: Option<f64>,
    redemption_seed: Option<&str>,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let transaction = client.transaction().await?;
    let row = transaction
        .query_opt(
            &format!(
                "update web_checkouts set status = 'completed', completed_at = $2, email = $3, \
                 is_sandbox = $4, amount_usd = $5, \
                 redemption_seed = case when anonymous and redemption_seed is null then $6 \
                 else redemption_seed end \
                 where id = $1 and status <> 'completed' returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[
                &id,
                &now,
                &email,
                &is_sandbox,
                &amount_usd,
                &redemption_seed,
            ],
        )
        .await?;
    if let Some(won) = row.as_ref().map(web_checkout_from_row)
        && let Some(discount_id) = won.discount_id.as_deref()
    {
        transaction
            .execute(
                "update discounts set times_redeemed = times_redeemed + 1 where id = $1",
                &[&discount_id],
            )
            .await?;
        if let Some(code_key) = won.discount_code.as_deref() {
            transaction
                .execute(
                    "update discount_codes set times_redeemed = times_redeemed + 1 \
                     where project_id = $1 and code_key = $2",
                    &[&won.project_id, &code_key],
                )
                .await?;
        }
    }
    transaction.commit().await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// `completeWebCheckout`'s expired branch: a session Stripe says expired, unless a completion won.
pub async fn expire_web_checkout(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update web_checkouts set status = 'expired' where id = $1 and status <> 'completed'",
            &[&id],
        )
        .await?;
    Ok(())
}

/// An offering's lookup key (what a presented offering is recorded as).
pub async fn offering_lookup_key(
    client: &Client,
    offering_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select lookup_key from offerings where id = $1 limit 1",
            &[&offering_id],
        )
        .await?;
    Ok(row.map(|row| row.get("lookup_key")))
}

/// The revenue a purchase recorded, for the checkout's `amount_usd`.
pub async fn transaction_revenue_usd(
    client: &Client,
    project_id: &str,
    store: &str,
    store_transaction_id: &str,
) -> Result<Option<f64>, QueryError> {
    let row = client
        .query_opt(
            "select revenue_usd from transactions where project_id = $1 and store = $2 \
             and store_transaction_id = $3 limit 1",
            &[&project_id, &store, &store_transaction_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get("revenue_usd")))
}
