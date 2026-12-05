//! `POST /v1/receipts` for App Store and Mac App Store apps: `appleStore.verify`.
//!
//! Source of truth: `apps/server/src/stores/apple/index.ts` (`verify`, `verifyTransactionJws`,
//! `verifyRenewalJws`, `fromServerApi`, `verifySignedTransaction`, `verifyXcodeReceipt`,
//! `verifyAppReceipt`, `fromReceipt`), `stores/apple/api.ts` (`AppStoreServerApi.history`,
//! `subscriptionStatuses` and the status classification of `call`) and `stores/apple/receipt.ts`.
//!
//! `fetch_token` is one of:
//!
//! - a StoreKit 2 signed transaction (JWS). It is verified against Apple's roots (or the app's Xcode
//!   StoreKit test certificate) and the app's bundle id. With the app's In-App Purchase key, the App
//!   Store Server API supplies the customer's whole history and renewal state (production first, a
//!   404 retries the sandbox); a transaction Apple does not know yet is granted from the signed
//!   transaction alone. Xcode/LocalTesting transactions never call Apple.
//! - an Xcode StoreKit testing receipt (base64 JSON of local JWS and renewal infos).
//! - a StoreKit 1 app receipt (base64 PKCS#7). With the key, the receipt only names its latest
//!   transaction and Apple's API is the source of truth; without one it is refused with 500 `7234`
//!   unless `credentials.allow_unsigned_receipts` is true (development only: the PKCS#7 signature is
//!   not checked, so anyone could forge one).
//!
//! Answers: what the device posted and cannot be proved is 400 `7103`; an unverifiable payload from
//! Apple, an outage, a timeout or a rate limit is 503 `7101` (never 4xx, so the SDK keeps the
//! transaction and retries); a missing, incomplete or refused key is 500 `7234` and marks the app's
//! credentials failing (`withCredentialHealth`, done by the caller).
//!
//! The App Store Server API calls are shaped here over the deployment's [`AppleGateway`] instead of
//! `fr_stores::apple::AppStoreServerApi`: that client's future is not `Send` on wasm32 (its JWT cache
//! sits behind a `RefCell`), which a route handler cannot hold. The requests, the JWT and the error
//! classification are the client's.
//!
//! Not ported: `chainTransactionIds` (every transaction id of a chain, used only to adopt an
//! imported chain, which the Rust pipeline does not do yet), and the "keep the stored billing plan
//! and offer" rule for an unsigned StoreKit 1 receipt (the TypeScript leaves those fields
//! undefined; the Rust purchase shape has no "unstated" for them, so such a re-post clears them).

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use fr_core::types::{OwnershipType, PeriodType, Price, Store};
use fr_stores::apple::receipt::{AppReceipt, base64_to_bytes, parse_app_receipt};
use fr_stores::apple::{
    AppleApiError, AppleCredentials, AppleEnv, AppleErrorKind, AppleJwsOptions, AppleMethod,
    AppleRenewalInfo, AppleRequest, AppleTransaction, HistoryResponse, MapOptions, MapOverrides,
    P256Signer, Reported, StatusesResponse, VerifiedOneTime, VerifiedPurchase,
    VerifiedSubscription, alpha2, app_store_jwt, apple_credentials, from_transaction, history_url,
    latest_per_chain, looks_like_jws, subscription_statuses_url, verify_apple_jws,
};
use serde_json::{Map, Value};

use crate::AppState;
use crate::apple_client::AppleGateway;
use crate::error::SdkError;
use crate::receipts::{Catalog, ReceiptInput};

const NOT_A_RECEIPT: &str = "The receipt is not a valid App Store receipt.";

/// Where a signed payload came from: a device (bad data is the client's fault, 400) or Apple's API
/// (bad data is our problem, 503).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Device,
    Apple,
}

/// `Ctx` of the TypeScript adapter.
struct Ctx {
    store: Store,
    bundle_id: Option<String>,
    credentials: Option<AppleCredentials>,
    allow_unsigned_receipts: bool,
    options: AppleJwsOptions,
    gateway: Option<Arc<dyn AppleGateway>>,
    now: DateTime<Utc>,
}

fn invalid(message: impl Into<String>) -> SdkError {
    SdkError::InvalidReceipt(message.into())
}

/// `appleStore.verify`. `app` is the app with its sealed key opened, or without it when it could
/// not be opened (`withStoreSecretsOrNone`).
pub(crate) async fn verify_apple(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    input: &ReceiptInput,
    catalog: &Catalog,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let token = input
        .fetch_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return Err(invalid("fetch_token is required."));
    };
    // `appleCredentials(app)`: an incomplete key is 500 `7234` before anything is read.
    let credentials = apple_credentials(&app.credentials, app.bundle_id.as_deref())
        .map_err(|error| SdkError::AppleKeyProblem(error.message))?;
    let ctx = Ctx {
        store: crate::notifications::apple_store_of(&app.app_type),
        bundle_id: crate::notifications::expected_bundle(app),
        credentials,
        allow_unsigned_receipts: app.credentials.get("allow_unsigned_receipts")
            == Some(&Value::Bool(true)),
        options: crate::notifications::jws_options(state, app, now),
        gateway: state.apple_gateway().cloned(),
        now,
    };
    if looks_like_jws(token) {
        return verify_signed_transaction(&ctx, token).await;
    }
    let bytes = base64_to_bytes(token).map_err(|_| invalid(NOT_A_RECEIPT))?;
    if bytes.first() == Some(&b'{') {
        return verify_xcode_receipt(&ctx, &bytes);
    }
    verify_app_receipt(&ctx, &bytes, input, catalog).await
}

// ---- Signed payloads ---------------------------------------------------------------------------

/// `verifyTransactionJws`: the verified transaction with its two defaults filled, for this app's
/// bundle id.
fn verify_transaction(ctx: &Ctx, jws: &str, source: Source) -> Result<AppleTransaction, SdkError> {
    let fail = |message: String| match source {
        Source::Device => invalid(message),
        Source::Apple => SdkError::StoreProblem(format!(
            "The App Store returned an unverifiable transaction: {message}"
        )),
    };
    let payload: Value = verify_apple_jws(jws, &ctx.options)
        .map_err(|error| fail(format!("The App Store transaction is not valid: {error}.")))?;
    let transaction = serde_json::from_value::<AppleTransaction>(payload)
        .ok()
        .and_then(|transaction| transaction.normalized().ok())
        .ok_or_else(|| fail("The JWS is not an App Store transaction.".to_owned()))?;
    if let Some(expected) = &ctx.bundle_id
        && transaction.bundle_id.as_deref() != Some(expected.as_str())
    {
        let found = transaction.bundle_id.as_deref().unwrap_or("undefined");
        return Err(fail(format!(
            "The transaction is for bundle id {found}, not {expected}."
        )));
    }
    Ok(transaction)
}

/// `verifyRenewalJws`.
fn verify_renewal(ctx: &Ctx, jws: &str, source: Source) -> Result<AppleRenewalInfo, SdkError> {
    verify_apple_jws::<AppleRenewalInfo>(jws, &ctx.options).map_err(|error| match source {
        Source::Device => invalid(format!("The App Store renewal info is not valid: {error}.")),
        Source::Apple => SdkError::StoreProblem(format!(
            "The App Store returned unverifiable renewal info: {error}."
        )),
    })
}

/// `fromTransaction(tx, { store, renewal, detectedAt: now, billingIssue })`.
fn map_transaction(
    ctx: &Ctx,
    transaction: &AppleTransaction,
    renewal: Option<&AppleRenewalInfo>,
    billing_issue: Option<bool>,
) -> Result<VerifiedPurchase, SdkError> {
    from_transaction(
        transaction,
        &MapOptions {
            store: ctx.store,
            renewal,
            detected_at: ctx.now,
            previous: None,
            overrides: MapOverrides {
                billing_issue,
                ..MapOverrides::default()
            },
        },
    )
    .map_err(|error| SdkError::Internal(format!("mapping the App Store purchase failed: {error}")))
}

/// The latest transaction of each chain and every one-time purchase, mapped without renewal info.
fn plain(ctx: &Ctx, known: &[AppleTransaction]) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let out = latest_per_chain(known)
        .iter()
        .map(|transaction| map_transaction(ctx, transaction, None, None))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(with_chain_ids(out, known))
}

/// `withChainIds`: every transaction id Apple proved for each chain, so a chain imported under
/// another of its ids is adopted.
fn with_chain_ids(
    mut out: Vec<VerifiedPurchase>,
    transactions: &[AppleTransaction],
) -> Vec<VerifiedPurchase> {
    for purchase in &mut out {
        let VerifiedPurchase::Subscription(subscription) = purchase else {
            continue;
        };
        let mut ids: Vec<String> = Vec::new();
        for transaction in transactions {
            if transaction.original_transaction_id() == subscription.store_key
                && !ids.iter().any(|id| id == transaction.transaction_id())
            {
                ids.push(transaction.transaction_id().to_owned());
            }
        }
        subscription.chain_transaction_ids = ids;
    }
    out
}

// ---- StoreKit 2 --------------------------------------------------------------------------------

/// `verifySignedTransaction`: the SDK posts the transaction's JWS.
async fn verify_signed_transaction(
    ctx: &Ctx,
    jws: &str,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let transaction = verify_transaction(ctx, jws, Source::Device)?;
    let local = matches!(
        transaction.environment.as_deref(),
        Some("Xcode" | "LocalTesting")
    );
    if ctx.credentials.is_none() || local {
        let out = vec![map_transaction(ctx, &transaction, None, None)?];
        return Ok(with_chain_ids(out, std::slice::from_ref(&transaction)));
    }
    let env = if transaction.environment.as_deref() == Some("Production") {
        AppleEnv::Production
    } else {
        AppleEnv::Sandbox
    };
    let transaction_id = transaction.transaction_id().to_owned();
    from_server_api(ctx, &transaction_id, env, vec![transaction]).await
}

/// `verifyXcodeReceipt`: StoreKit 2 in Xcode posts base64 JSON holding the local transactions and
/// subscription statuses.
fn verify_xcode_receipt(ctx: &Ctx, bytes: &[u8]) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let json: Value = serde_json::from_str(&String::from_utf8_lossy(bytes))
        .map_err(|_| invalid(NOT_A_RECEIPT))?;
    let Some(transactions) = json.get("transactions").and_then(Value::as_array) else {
        return Err(invalid(NOT_A_RECEIPT));
    };
    if let Some(expected) = &ctx.bundle_id
        && let Some(found) = json.get("bundle_id").filter(|value| js_truthy(value))
        && found.as_str() != Some(expected.as_str())
    {
        return Err(invalid(format!(
            "The receipt is for bundle id {}, not {expected}.",
            crate::sdk::js_string(found)
        )));
    }
    let mut verified = Vec::new();
    for transaction in transactions {
        if let Some(jws) = transaction.as_str() {
            verified.push(verify_transaction(ctx, jws, Source::Device)?);
        }
    }
    let mut renewals: HashMap<Option<String>, AppleRenewalInfo> = HashMap::new();
    let groups: Vec<&Value> = match json.get("subscription_status") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(items)) => items.iter().collect(),
        _ => Vec::new(),
    };
    for group in groups {
        let Some(statuses) = group.as_array() else {
            continue;
        };
        for status in statuses {
            let Some(jws) = status.get("renewal_info").and_then(Value::as_str) else {
                continue;
            };
            let renewal = verify_renewal(ctx, jws, Source::Device)?;
            renewals.insert(renewal.original_transaction_id.clone(), renewal);
        }
    }
    let out = latest_per_chain(&verified)
        .iter()
        .map(|transaction| {
            let renewal = renewals.get(&Some(transaction.original_transaction_id().to_owned()));
            map_transaction(ctx, transaction, renewal, None)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(with_chain_ids(out, &verified))
}

/// JavaScript truthiness of a JSON value.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

// ---- StoreKit 1 --------------------------------------------------------------------------------

/// `verifyAppReceipt`: the SDK posts the base64 app receipt (PKCS#7).
async fn verify_app_receipt(
    ctx: &Ctx,
    bytes: &[u8],
    input: &ReceiptInput,
    catalog: &Catalog,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let receipt = parse_app_receipt(bytes).map_err(|_| invalid(NOT_A_RECEIPT))?;
    if let Some(expected) = &ctx.bundle_id
        && receipt.bundle_id != *expected
    {
        return Err(invalid(format!(
            "The receipt is for bundle id {}, not {expected}.",
            receipt.bundle_id
        )));
    }
    if let Some(environment) = receipt
        .environment
        .as_deref()
        .filter(|environment| !matches!(*environment, "Production" | "ProductionSandbox"))
    {
        return Err(invalid(format!(
            "{environment} receipts are not signed by the App Store."
        )));
    }
    // `receipt.inApp.reduce((a, b) => (b.purchaseDate > a.purchaseDate ? b : a))`
    let Some(latest) = receipt.in_app.iter().reduce(|latest, item| {
        if item.purchase_date > latest.purchase_date {
            item
        } else {
            latest
        }
    }) else {
        return Ok(Vec::new());
    };
    if ctx.credentials.is_some() {
        let env = if receipt.environment.as_deref() == Some("ProductionSandbox") {
            AppleEnv::Sandbox
        } else {
            AppleEnv::Production
        };
        let transaction_id = latest.transaction_id.clone();
        return from_server_api(ctx, &transaction_id, env, Vec::new()).await;
    }
    // Nothing proves the PKCS#7 receipt is genuine, so anyone could forge one and unlock paid
    // features. Refuse unless the operator opted in explicitly (development only).
    if !ctx.allow_unsigned_receipts {
        return Err(SdkError::AppleKeyProblem(
            "StoreKit 1 receipts need the App Store in-app purchase key. Add the key in the app's settings (or set allow_unsigned_receipts for development), then the app will retry.".to_owned(),
        ));
    }
    Ok(from_receipt(ctx, &receipt, input, catalog))
}

/// `fromReceipt`: an unsigned receipt's latest period of each chain and its one-time purchases.
fn from_receipt(
    ctx: &Ctx,
    receipt: &AppReceipt,
    input: &ReceiptInput,
    catalog: &Catalog,
) -> Vec<VerifiedPurchase> {
    let is_sandbox = match receipt.environment.as_deref() {
        None => input.is_sandbox_header,
        Some(environment) => environment != "Production",
    };
    let country_code = alpha2(input.store_country.as_deref());
    // The receipt has no prices; the SDK sends the price of the product being bought.
    let price_for = |product_id: &str| match (input.price, input.currency.as_deref()) {
        (Some(amount), Some(currency))
            if !currency.is_empty()
                && input.product_ids.first().map(String::as_str) == Some(product_id) =>
        {
            Some(Price {
                amount,
                currency: currency.to_owned(),
                tax: None,
            })
        }
        _ => None,
    };
    let mut chains: Vec<(String, Vec<&fr_stores::apple::receipt::ReceiptInApp>)> = Vec::new();
    let mut one_time = Vec::new();
    for item in &receipt.in_app {
        if item.expires_date.is_some() {
            match chains
                .iter_mut()
                .find(|(key, _)| *key == item.original_transaction_id)
            {
                Some((_, items)) => items.push(item),
                None => chains.push((item.original_transaction_id.clone(), vec![item])),
            }
        } else {
            one_time.push(VerifiedPurchase::NonSubscription(VerifiedOneTime {
                store: ctx.store,
                product_identifier: item.product_id.clone(),
                store_transaction_id: item.transaction_id.clone(),
                is_sandbox,
                is_consumable: catalog.product_type(&item.product_id) == Some("consumable"),
                purchase_date: item.purchase_date,
                refunded_at: item.cancellation_date,
                price: price_for(&item.product_id),
                country_code: country_code.clone(),
                app_account_token: None,
                revocation_reason: None,
            }));
        }
    }
    // `out.unshift(...)` per chain: the chains come first, the last one seen first.
    let mut out = Vec::with_capacity(chains.len() + one_time.len());
    for (original_transaction_id, items) in chains.iter().rev() {
        let latest = items
            .iter()
            .copied()
            .reduce(|a, b| {
                if b.purchase_date > a.purchase_date {
                    b
                } else {
                    a
                }
            })
            .expect("a chain has an item");
        let first = items
            .iter()
            .copied()
            .reduce(|a, b| {
                if b.purchase_date < a.purchase_date {
                    b
                } else {
                    a
                }
            })
            .expect("a chain has an item");
        out.push(VerifiedPurchase::Subscription(VerifiedSubscription {
            store: ctx.store,
            store_key: original_transaction_id.clone(),
            product_identifier: latest.product_id.clone(),
            product_plan_identifier: None,
            is_sandbox,
            purchase_date: latest.purchase_date,
            original_purchase_date: latest.original_purchase_date.unwrap_or(first.purchase_date),
            expires_date: latest.expires_date,
            period_type: if latest.is_trial_period {
                PeriodType::Trial
            } else if latest.is_in_intro_offer_period {
                PeriodType::Intro
            } else {
                PeriodType::Normal
            },
            ownership_type: OwnershipType::Purchased,
            unsubscribe_detected_at: None,
            billing_issues_detected_at: None,
            grace_period_expires_date: None,
            refunded_at: latest.cancellation_date,
            store_transaction_id: latest.transaction_id.clone(),
            original_transaction_id: original_transaction_id.clone(),
            price: price_for(&latest.product_id),
            country_code: country_code.clone(),
            auto_renew_product_id: None,
            price_increase_status: Reported::Unstated,
            cancel_reason: Reported::Unstated,
            offer_type: None,
            offer_id: None,
            eligible_win_back_offer_ids: Reported::Unstated,
            app_account_token: None,
            revocation_reason: None,
            replaces_store_key: None,
            replaced_expires_date: None,
            auto_resume_date: None,
            chain_transaction_ids: Vec::new(),
            replaced_order_ids: Vec::new(),
            // An unsigned receipt carries no billing plan and no offer: the stored ones stay.
            plan_and_offer_unstated: true,
        }));
    }
    out.extend(one_time);
    out
}

// ---- App Store Server API ----------------------------------------------------------------------

/// `AppStoreServerApi` for one key, over the deployment's gateway.
struct ServerApi<'a> {
    gateway: &'a Arc<dyn AppleGateway>,
    credentials: &'a AppleCredentials,
    now: DateTime<Utc>,
}

impl ServerApi<'_> {
    /// `call`: the parsed body, `None` on 404. 401 is the key (500 `7234`), 429 and 5xx and network
    /// failures are retryable, other 4xx keep Apple's error.
    async fn get(&self, url: String) -> Result<Option<Value>, AppleApiError> {
        let token = app_store_jwt(self.credentials, self.now, &P256Signer)?;
        let response = self
            .gateway
            .send(AppleRequest {
                method: AppleMethod::Get,
                url,
                bearer_token: token,
                body: None,
            })
            .await
            .map_err(|reason| {
                AppleApiError::store_problem(format!(
                    "The App Store could not be reached ({reason}). Try again later."
                ))
            })?;
        match response.status {
            429 => Err(AppleApiError::rate_limited(
                fr_stores::apple::api::retry_after_ms(
                    response.retry_after.as_deref(),
                    self.now.timestamp_millis(),
                ),
            )),
            404 => Ok(None),
            401 => Err(AppleApiError::invalid_key(
                "The App Store rejected the in-app purchase key (key_id, issuer_id or private_key is wrong).",
            )),
            status if status >= 500 => Err(AppleApiError {
                status,
                ..AppleApiError::store_problem(format!(
                    "The App Store answered HTTP {status}. Try again later."
                ))
            }),
            status if !(200..300).contains(&status) => {
                let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                let message = body
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .filter(|message| !message.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("App Store Server API answered {status}"));
                Err(AppleApiError::client(
                    status,
                    body.get("errorCode").and_then(Value::as_i64),
                    message,
                ))
            }
            _ if response.body.trim().is_empty() => Ok(Some(Value::Object(Map::new()))),
            _ => serde_json::from_str(&response.body)
                .map(Some)
                .map_err(|_| unreadable()),
        }
    }

    /// `history`: every signed transaction of the customer, following pagination. `None` when the
    /// transaction is unknown in this environment.
    async fn history(
        &self,
        env: AppleEnv,
        transaction_id: &str,
    ) -> Result<Option<Vec<String>>, AppleApiError> {
        let mut out = Vec::new();
        let mut revision: Option<String> = None;
        for page in 0..fr_stores::apple::api::MAX_HISTORY_PAGES {
            let url = history_url(env, transaction_id, revision.as_deref());
            let Some(value) = self.get(url).await? else {
                return Ok((page > 0).then_some(out));
            };
            let body: HistoryResponse = serde_json::from_value(value).map_err(|_| unreadable())?;
            out.extend(body.signed_transactions.unwrap_or_default());
            let next = body.revision.filter(|revision| !revision.is_empty());
            if body.has_more != Some(true) || next.is_none() {
                break;
            }
            revision = next;
        }
        Ok(Some(out))
    }

    /// `subscriptionStatuses`: Get All Subscription Statuses.
    async fn subscription_statuses(
        &self,
        env: AppleEnv,
        transaction_id: &str,
    ) -> Result<Option<StatusesResponse>, AppleApiError> {
        match self
            .get(subscription_statuses_url(env, transaction_id))
            .await?
        {
            Some(value) => serde_json::from_value(value)
                .map(Some)
                .map_err(|_| unreadable()),
            None => Ok(None),
        }
    }
}

fn unreadable() -> AppleApiError {
    AppleApiError::store_problem("The App Store returned an unreadable response. Try again later.")
}

/// An App Store Server API failure as the SDK's answer: a key problem is 500 `7234`, anything that
/// may work later 503 `7101`, Apple refusing the request 400 `7103`.
fn api_failure(error: AppleApiError) -> SdkError {
    match error.kind {
        AppleErrorKind::InvalidKey => SdkError::AppleKeyProblem(error.message),
        AppleErrorKind::StoreProblem | AppleErrorKind::RateLimited => {
            SdkError::StoreProblem(error.message)
        }
        AppleErrorKind::Client => invalid(error.message),
    }
}

/// `fromServerApi`: the customer's full history and renewal state from any of their transactions.
/// Production is tried first for production data; a 404 there retries the sandbox. `known` are
/// transactions the device already proved; they are used alone when Apple does not know the
/// transaction yet.
async fn from_server_api(
    ctx: &Ctx,
    transaction_id: &str,
    env: AppleEnv,
    known: Vec<AppleTransaction>,
) -> Result<Vec<VerifiedPurchase>, SdkError> {
    let Some(credentials) = &ctx.credentials else {
        return plain(ctx, &known);
    };
    let Some(gateway) = &ctx.gateway else {
        return Err(SdkError::StoreProblem(
            "The App Store could not be reached: no App Store transport is configured.".to_owned(),
        ));
    };
    let api = ServerApi {
        gateway,
        credentials,
        now: ctx.now,
    };
    let (used_env, signed) = match api.history(env, transaction_id).await {
        Ok(None) if env == AppleEnv::Production => (
            AppleEnv::Sandbox,
            api.history(AppleEnv::Sandbox, transaction_id).await,
        ),
        other => (env, other),
    };
    let signed = match signed {
        Ok(signed) => signed,
        Err(error) if error.kind == AppleErrorKind::Client => {
            if !known.is_empty() {
                return plain(ctx, &known);
            }
            return Err(invalid(format!(
                "The App Store did not accept the receipt's transaction: {}.",
                error.message
            )));
        }
        Err(error) => return Err(api_failure(error)),
    };
    let Some(signed) = signed else {
        if !known.is_empty() {
            return plain(ctx, &known);
        }
        return Err(invalid(
            "The App Store has no record of the receipt's transactions.",
        ));
    };
    let mut transactions = known;
    for jws in &signed {
        transactions.push(verify_transaction(ctx, jws, Source::Apple)?);
    }

    let mut renewals: HashMap<String, (Option<AppleRenewalInfo>, i64)> = HashMap::new();
    let any_subscription = latest_per_chain(&transactions)
        .into_iter()
        .find(AppleTransaction::is_subscription);
    if let Some(any_subscription) = any_subscription {
        let statuses = match api
            .subscription_statuses(used_env, any_subscription.transaction_id())
            .await
        {
            Ok(statuses) => statuses,
            Err(error) if error.kind == AppleErrorKind::Client => None,
            Err(error) => return Err(api_failure(error)),
        };
        for group in statuses.iter().flat_map(StatusesResponse::groups) {
            for last in group.transactions() {
                transactions.push(verify_transaction(
                    ctx,
                    &last.signed_transaction_info,
                    Source::Apple,
                )?);
                let renewal = match last
                    .signed_renewal_info
                    .as_deref()
                    .filter(|jws| !jws.is_empty())
                {
                    Some(jws) => Some(verify_renewal(ctx, jws, Source::Apple)?),
                    None => None,
                };
                renewals.insert(last.original_transaction_id.clone(), (renewal, last.status));
            }
        }
    }
    let out = latest_per_chain(&transactions)
        .iter()
        .map(|transaction| {
            let found = renewals.get(transaction.original_transaction_id());
            // Status 3 is billing retry and 4 grace period; both mean the last renewal failed.
            let billing_issue =
                found.and_then(|(_, status)| matches!(status, 3 | 4).then_some(true));
            map_transaction(
                ctx,
                transaction,
                found.and_then(|(renewal, _)| renewal.as_ref()),
                billing_issue,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(with_chain_ids(out, &transactions))
}
