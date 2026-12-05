//! The App Store Connect API: the app's product list and its prices, read with the app's App Store
//! Connect team key.
//!
//! Ported from `apps/server/src/stores/apple/connect.ts`. This is a different key from the In-App
//! Purchase key the App Store Server API uses: it needs the App Manager role, and every call carries
//! the ES256 JWT Apple documents (`kid`, `iss`, `aud=appstoreconnect-v1`, 19 minutes).
//!
//! Every call is built here as a plain [`ConnectRequest`] and handed to a [`ConnectTransport`], so
//! a deployment (the Worker's `worker::Fetch`, the self-host binary's `reqwest`) and tests (a fake)
//! differ only in that adapter. The ES256 signer is [`Es256Signer`]; the default reads the `.p8`.
//!
//! What is ported: `connectCredentials`, `ConnectError`, `Resource`/`relId`, `ascToday`, the app
//! lookup by bundle id, subscription groups and their subscriptions, in-app purchases, the price
//! schedules (`subscriptionPrices`, `inAppPurchaseSchedule`, `currentPrices`), the paged reads, and
//! the product editor's writes (`subscriptionGroup`, `createSubscription`,
//! `createInAppPurchase`, the price points, `createSubscriptionPrice` and
//! `setInAppPurchaseSchedule`), with the TypeScript's request bodies.
//!
//! The paging link of an answer must stay on `api.appstoreconnect.apple.com`: it gets the bearer
//! token, so any other host is refused rather than followed ([`ConnectErrorKind::Invalid`]).

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;

use base64::Engine as _;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::apple::api::{APPSTORE_AUDIENCE, Es256Signer, P256Signer};

/// `ASC_HOST`: the App Store Connect API.
pub const ASC_HOST: &str = "https://api.appstoreconnect.apple.com";
/// App Store Connect accepts tokens of up to twenty minutes; the TypeScript signs nineteen.
pub const CONNECT_TOKEN_LIFETIME_SECONDS: i64 = 19 * 60;
/// `listAll`'s page cap when a caller names none.
pub const DEFAULT_MAX_PAGES: usize = 25;

/// Why App Store Connect refused: our key (`credentials`), the product already exists (`conflict`),
/// bad input (`invalid`) or Apple is down (`unavailable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectErrorKind {
    Credentials,
    Conflict,
    Invalid,
    Unavailable,
}

/// `ConnectError`: the kind, Apple's message, the HTTP status (`0` when nothing answered) and its
/// own error code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ConnectError {
    pub kind: ConnectErrorKind,
    pub message: String,
    pub status: u16,
    pub code: Option<String>,
}

impl ConnectError {
    pub fn new(
        kind: ConnectErrorKind,
        message: impl Into<String>,
        status: u16,
        code: Option<String>,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            status,
            code,
        }
    }
}

/// The App Store Connect API key: the `.p8`, its key id and the issuer id.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectCredentials {
    pub key_id: String,
    pub issuer_id: String,
    pub private_key: String,
}

impl fmt::Debug for ConnectCredentials {
    /// Never prints the private key.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConnectCredentials")
            .field("key_id", &self.key_id)
            .field("issuer_id", &self.issuer_id)
            .field("private_key", &"[redacted]")
            .finish()
    }
}

/// `connectCredentials`: the key, or `None` when any of its three fields is missing (an empty one
/// counts as missing, exactly like the TypeScript's `trim()`).
pub fn connect_credentials(credentials: &Value) -> Option<ConnectCredentials> {
    let text = |key: &str| {
        credentials
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let private_key = text("app_store_connect_api_key")?.replace("\\n", "\n");
    let key_id = text("app_store_connect_api_key_id")?.to_owned();
    let issuer_id = text("app_store_connect_api_key_issuer")?.to_owned();
    Some(ConnectCredentials {
        key_id,
        issuer_id,
        private_key,
    })
}

/// `ascToday`: today's date as App Store Connect counts it, in US Pacific time (price `startDate`s
/// are days there, so between midnight UTC and midnight in California a price starting on the UTC
/// date has not started yet).
pub fn asc_today(now: DateTime<Utc>) -> String {
    let year = now.year();
    // US Pacific time: PST (UTC-8), or PDT (UTC-7) from 02:00 local on the second Sunday of March to
    // 02:00 local on the first Sunday of November.
    let dst_start = nth_sunday(year, 3, 2)
        .and_hms_opt(10, 0, 0)
        .map(|at| DateTime::<Utc>::from_naive_utc_and_offset(at, Utc));
    let dst_end = nth_sunday(year, 11, 1)
        .and_hms_opt(9, 0, 0)
        .map(|at| DateTime::<Utc>::from_naive_utc_and_offset(at, Utc));
    let offset = match (dst_start, dst_end) {
        (Some(start), Some(end)) if now >= start && now < end => -7,
        _ => -8,
    };
    (now + Duration::hours(offset))
        .format("%Y-%m-%d")
        .to_string()
}

/// The date of the `nth` Sunday of a month (`DateTime` timezone's rules do not need to be linked in).
fn nth_sunday(year: i32, month: u32, nth: u32) -> NaiveDate {
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("a real month");
    let weekday = first.weekday().num_days_from_sunday();
    let day = 1 + (7 - weekday) % 7 + (nth - 1) * 7;
    NaiveDate::from_ymd_opt(year, month, day).expect("a real day")
}

/// The JWT header (`alg=ES256`, `kid`, `typ=JWT`) and claims (`iss`, `iat`, `exp`, `aud`) App Store
/// Connect accepts.
#[derive(Debug, serde::Serialize)]
struct ConnectJwtHeader<'a> {
    alg: &'static str,
    kid: &'a str,
    typ: &'static str,
}

#[derive(Debug, serde::Serialize)]
struct ConnectJwtClaims<'a> {
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: &'static str,
}

/// The compact App Store Connect JWT `connect.ts` signs: nineteen minutes from `now`.
pub fn connect_jwt<S: Es256Signer>(
    credentials: &ConnectCredentials,
    now: DateTime<Utc>,
    signer: &S,
) -> Result<String, ConnectError> {
    let issued_at = now.timestamp();
    let encoded = |bytes: Vec<u8>| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let header = serde_json::to_vec(&ConnectJwtHeader {
        alg: "ES256",
        kid: &credentials.key_id,
        typ: "JWT",
    })
    .map_err(|_| invalid_key())?;
    let claims = serde_json::to_vec(&ConnectJwtClaims {
        iss: &credentials.issuer_id,
        iat: issued_at,
        exp: issued_at + CONNECT_TOKEN_LIFETIME_SECONDS,
        aud: APPSTORE_AUDIENCE,
    })
    .map_err(|_| invalid_key())?;
    let signing_input = format!("{}.{}", encoded(header), encoded(claims));
    let signature = signer
        .sign_es256(&credentials.private_key, signing_input.as_bytes())
        .map_err(|_| invalid_key())?;
    Ok(format!(
        "{signing_input}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature)
    ))
}

fn invalid_key() -> ConnectError {
    ConnectError::new(
        ConnectErrorKind::Credentials,
        "The App Store Connect API key is not a valid .p8 private key.",
        0,
        None,
    )
}

// ---- Transport ---------------------------------------------------------------------------------

/// The HTTP method of a call. Listing only reads; the write calls are not ported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectMethod {
    Get,
    Post,
    Patch,
}

impl ConnectMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
        }
    }
}

/// One App Store Connect call, fully shaped, for a [`ConnectTransport`] to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest {
    pub method: ConnectMethod,
    /// The full URL, `https://api.appstoreconnect.apple.com/...`.
    pub url: String,
    /// The App Store Connect JWT. The transport sets `Authorization: Bearer …`.
    pub bearer_token: String,
    /// The JSON body, when the call has one.
    pub body: Option<String>,
}

/// The HTTP answer: the status and the whole body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectResponse {
    pub status: u16,
    pub body: String,
}

impl ConnectResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }
}

/// The network seam: the Worker adapts `worker::Fetch`, the self-host binary `reqwest`, and tests a
/// fake. A transport error is classified transient, like the TypeScript's network failure.
pub trait ConnectTransport {
    fn send(
        &self,
        request: ConnectRequest,
    ) -> impl Future<Output = Result<ConnectResponse, String>>;
}

// ---- Resources ---------------------------------------------------------------------------------

/// One JSON:API resource of an answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Resource {
    pub id: String,
    #[serde(rename = "type", default)]
    pub resource_type: String,
    #[serde(default)]
    pub attributes: Value,
    #[serde(default)]
    pub relationships: Value,
}

impl Resource {
    /// `str(attributes[key])`: a trimmed non-empty string, else `None`.
    pub fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    /// `relId`: the id of a to-one relationship.
    pub fn relationship_id(&self, name: &str) -> Option<&str> {
        self.relationships
            .get(name)?
            .get("data")?
            .get("id")?
            .as_str()
    }
}

/// A page-through result: the resources and whether the page cap was reached first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    pub data: Vec<Resource>,
    pub truncated: bool,
}

impl Listed {
    /// Sort by the `groupLevel` attribute, lowest first (Apple's display order, as `listAppStore`).
    pub fn sorted_by_group_level(&self) -> Vec<&Resource> {
        let mut data: Vec<&Resource> = self.data.iter().collect();
        data.sort_by_key(|resource| {
            resource
                .attributes
                .get("groupLevel")
                .and_then(js_number)
                .unwrap_or(0.0) as i64
        });
        data
    }
}

/// A list answer that also kept its `included` resources (price points, territories).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedIncluded {
    pub data: Vec<Resource>,
    pub included: Vec<Resource>,
    pub truncated: bool,
}

/// `Number(value)` for a JSON number or numeric string.
fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if !text.trim().is_empty() => text.trim().parse().ok(),
        _ => None,
    }
}

/// One territory's price as App Store Connect reports it: the price point's customer price in the
/// territory's currency.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AscPrice {
    pub territory: String,
    pub currency: Option<String>,
    pub customer_price: String,
    pub price_point_id: Option<String>,
    pub start_date: Option<String>,
    pub manual: bool,
}

/// An in-app purchase's price schedule: its base territory and the current manual and automatic
/// (equalised) prices. `None` when the product has no price yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IapSchedule {
    pub id: String,
    pub base_territory: Option<String>,
    pub manual: Vec<AscPrice>,
    pub automatic: Vec<AscPrice>,
    /// Territories with a manual price change scheduled after today.
    pub scheduled: Vec<String>,
    pub truncated: bool,
}

// ---- Client ------------------------------------------------------------------------------------

/// The App Store Connect API over an injected transport and clock.
pub struct AppStoreConnectApi<T> {
    credentials: ConnectCredentials,
    transport: T,
    now: DateTime<Utc>,
}

impl<T: ConnectTransport> AppStoreConnectApi<T> {
    pub fn new(credentials: ConnectCredentials, transport: T, now: DateTime<Utc>) -> Self {
        Self {
            credentials,
            transport,
            now,
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// `send`: one GET, classified. `path` is a path on App Store Connect, or a full URL there (the
    /// `links.next` of a list).
    pub async fn send(&self, path: &str) -> Result<Value, ConnectError> {
        self.send_method(ConnectMethod::Get, path, None).await
    }

    /// One call of any method, classified, with an optional JSON body (the write calls).
    pub async fn send_method(
        &self,
        method: ConnectMethod,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, ConnectError> {
        let url = if path.starts_with('/') {
            format!("{ASC_HOST}{path}")
        } else {
            path.to_owned()
        };
        // A paging link comes from Apple's answer: it must stay on App Store Connect, which gets the
        // bearer token.
        if !url.starts_with(&format!("{ASC_HOST}/")) {
            return Err(ConnectError::new(
                ConnectErrorKind::Invalid,
                "App Store Connect answered with a link to another host, which is not followed.",
                0,
                None,
            ));
        }
        let bearer_token = connect_jwt(&self.credentials, self.now, &P256Signer)?;
        let body = body.map(|value| value.to_string());
        let response = self
            .transport
            .send(ConnectRequest {
                method,
                url,
                bearer_token,
                body,
            })
            .await
            .map_err(|_| {
                ConnectError::new(
                    ConnectErrorKind::Unavailable,
                    "App Store Connect could not be reached. Try again later.",
                    0,
                    None,
                )
            })?;
        let json: Value = if response.body.trim().is_empty() {
            Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_str(&response.body)
                .unwrap_or_else(|_| Value::Object(serde_json::Map::new()))
        };
        if (200..300).contains(&response.status) {
            return Ok(json);
        }
        Err(classify(response.status, &json))
    }

    /// `appByBundleId`: the app record for a bundle id, or `None`.
    pub async fn app_by_bundle_id(
        &self,
        bundle_id: &str,
    ) -> Result<Option<Resource>, ConnectError> {
        let query = query_string(&[
            ("filter[bundleId]", bundle_id.to_owned()),
            ("fields[apps]", "bundleId,name".to_owned()),
        ]);
        let answer = self.send(&format!("/v1/apps?{query}")).await?;
        Ok(resources(&answer)
            .into_iter()
            .find(|app| app.attribute("bundleId") == Some(bundle_id)))
    }

    /// `subscriptionGroups`: the app's subscription groups.
    pub async fn subscription_groups(&self, app_id: &str) -> Result<Listed, ConnectError> {
        let query = query_string(&[
            ("limit", "200".to_owned()),
            ("fields[subscriptionGroups]", "referenceName".to_owned()),
        ]);
        self.list_all(
            &format!(
                "/v1/apps/{}/subscriptionGroups?{query}",
                encode_uri_component(app_id)
            ),
            DEFAULT_MAX_PAGES,
        )
        .await
    }

    /// `subscriptions`: the auto-renewable subscriptions in one group.
    pub async fn subscriptions(&self, group_id: &str) -> Result<Listed, ConnectError> {
        let query = query_string(&[
            ("limit", "200".to_owned()),
            (
                "fields[subscriptions]",
                "name,productId,subscriptionPeriod,state,groupLevel".to_owned(),
            ),
        ]);
        self.list_all(
            &format!(
                "/v1/subscriptionGroups/{}/subscriptions?{query}",
                encode_uri_component(group_id)
            ),
            DEFAULT_MAX_PAGES,
        )
        .await
    }

    /// `inAppPurchases`: the app's in-app purchases (consumable, non-consumable, non-renewing),
    /// from the in-app purchases v2 API.
    pub async fn in_app_purchases(&self, app_id: &str) -> Result<Listed, ConnectError> {
        let query = query_string(&[
            ("limit", "200".to_owned()),
            (
                "fields[inAppPurchases]",
                "name,productId,inAppPurchaseType,state".to_owned(),
            ),
        ]);
        self.list_all(
            &format!(
                "/v1/apps/{}/inAppPurchasesV2?{query}",
                encode_uri_component(app_id)
            ),
            DEFAULT_MAX_PAGES,
        )
        .await
    }

    /// `listAll`: every page of a list (`limit=200`, following `links.next`), up to `max_pages`.
    pub async fn list_all(&self, path: &str, max_pages: usize) -> Result<Listed, ConnectError> {
        let mut data = Vec::new();
        let mut next = Some(path.to_owned());
        for _ in 0..max_pages {
            let Some(path) = next else {
                return Ok(Listed {
                    data,
                    truncated: false,
                });
            };
            let answer = self.send(&path).await?;
            data.extend(resources(&answer));
            next = answer
                .pointer("/links/next")
                .and_then(Value::as_str)
                .filter(|link| !link.is_empty())
                .map(str::to_owned);
        }
        // The TypeScript checks the page count before reading: a `next` already fetched would count
        // as one page too many.
        let truncated = next.is_some();
        Ok(Listed { data, truncated })
    }

    /// `listAllIncluded`: like [`Self::list_all`], and keeps the `included` resources of every page.
    async fn list_all_included(
        &self,
        path: &str,
        max_pages: usize,
    ) -> Result<ListedIncluded, ConnectError> {
        let mut data = Vec::new();
        let mut included = Vec::new();
        let mut next = Some(path.to_owned());
        for _ in 0..max_pages {
            let Some(path) = next else {
                return Ok(ListedIncluded {
                    data,
                    included,
                    truncated: false,
                });
            };
            let answer = self.send(&path).await?;
            data.extend(resources(&answer));
            if let Some(items) = answer.get("included").and_then(Value::as_array) {
                included.extend(
                    items
                        .iter()
                        .filter_map(|item| serde_json::from_value(item.clone()).ok()),
                );
            }
            next = answer
                .pointer("/links/next")
                .and_then(Value::as_str)
                .filter(|link| !link.is_empty())
                .map(str::to_owned);
        }
        Ok(ListedIncluded {
            data,
            included,
            truncated: next.is_some(),
        })
    }

    /// `subscriptionPrices`: a subscription's current price in every territory.
    pub async fn subscription_prices(
        &self,
        subscription_id: &str,
        today: &str,
    ) -> Result<Vec<AscPrice>, ConnectError> {
        Ok(self
            .subscription_price_schedule(subscription_id, today)
            .await?
            .current)
    }

    /// `subscriptionPriceSchedule`: the current prices and the territories with a price change
    /// scheduled after today.
    pub async fn subscription_price_schedule(
        &self,
        subscription_id: &str,
        today: &str,
    ) -> Result<SubscriptionPriceSchedule, ConnectError> {
        let query = query_string(&[
            ("include", "territory,subscriptionPricePoint".to_owned()),
            ("limit", "200".to_owned()),
            (
                "fields[subscriptionPrices]",
                "startDate,preserved,planType,territory,subscriptionPricePoint".to_owned(),
            ),
            (
                "fields[subscriptionPricePoints]",
                "customerPrice,territory".to_owned(),
            ),
            ("fields[territories]", "currency".to_owned()),
        ]);
        let answer = self
            .list_all_included(
                &format!(
                    "/v1/subscriptions/{}/prices?{query}",
                    encode_uri_component(subscription_id)
                ),
                50,
            )
            .await?;
        let mut scheduled: Vec<String> = answer
            .data
            .iter()
            .filter(|resource| starts_after(resource, today))
            .map(|resource| {
                resource
                    .relationship_id("territory")
                    .unwrap_or("?")
                    .to_owned()
            })
            .collect();
        scheduled.sort();
        scheduled.dedup();
        Ok(SubscriptionPriceSchedule {
            current: current_prices(
                &answer.data,
                &answer.included,
                "subscriptionPricePoint",
                today,
            ),
            scheduled,
            truncated: answer.truncated,
        })
    }

    /// `inAppPurchaseSchedule`: an in-app purchase's base territory and current prices; `None` when
    /// the product has no price yet.
    pub async fn in_app_purchase_schedule(
        &self,
        iap_id: &str,
        today: &str,
    ) -> Result<Option<IapSchedule>, ConnectError> {
        let schedule = match self
            .send(&format!(
                "/v2/inAppPurchases/{}/iapPriceSchedule",
                encode_uri_component(iap_id)
            ))
            .await
        {
            Ok(schedule) => schedule,
            Err(error) if error.status == 404 => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(id) = schedule
            .get("data")
            .and_then(|data| data.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return Ok(None);
        };
        let base = match self
            .send(&format!(
                "/v1/inAppPurchasePriceSchedules/{}/baseTerritory?fields[territories]=currency",
                encode_uri_component(id)
            ))
            .await
        {
            Ok(base) => base,
            Err(error) if error.status == 404 => Value::Object(serde_json::Map::new()),
            Err(error) => return Err(error),
        };
        let query = query_string(&[
            ("include", "inAppPurchasePricePoint,territory".to_owned()),
            ("limit", "200".to_owned()),
            (
                "fields[inAppPurchasePrices]",
                "startDate,endDate,manual,inAppPurchasePricePoint,territory".to_owned(),
            ),
            (
                "fields[inAppPurchasePricePoints]",
                "customerPrice,territory".to_owned(),
            ),
            ("fields[territories]", "currency".to_owned()),
        ]);
        let manual = self
            .list_all_included(
                &format!(
                    "/v1/inAppPurchasePriceSchedules/{}/manualPrices?{query}",
                    encode_uri_component(id)
                ),
                25,
            )
            .await?;
        let automatic = self
            .list_all_included(
                &format!(
                    "/v1/inAppPurchasePriceSchedules/{}/automaticPrices?{query}",
                    encode_uri_component(id)
                ),
                25,
            )
            .await?;
        let mut scheduled: Vec<String> = manual
            .data
            .iter()
            .filter(|resource| starts_after(resource, today))
            .map(|resource| {
                resource
                    .relationship_id("territory")
                    .unwrap_or("?")
                    .to_owned()
            })
            .collect();
        scheduled.sort();
        scheduled.dedup();
        Ok(Some(IapSchedule {
            id: id.to_owned(),
            base_territory: base
                .get("data")
                .and_then(|data| data.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            manual: current_prices(
                &manual.data,
                &manual.included,
                "inAppPurchasePricePoint",
                today,
            )
            .into_iter()
            .map(|mut price| {
                price.manual = true;
                price
            })
            .collect(),
            automatic: current_prices(
                &automatic.data,
                &automatic.included,
                "inAppPurchasePricePoint",
                today,
            ),
            scheduled,
            truncated: manual.truncated,
        }))
    }

    // ---- Writes (the product editor's commit) ------------------------------------------------

    /// `subscriptionGroup`: the app's subscription group with this reference name, created when
    /// there is none.
    pub async fn subscription_group(
        &self,
        app_id: &str,
        reference_name: &str,
    ) -> Result<String, ConnectError> {
        let query = query_string(&[
            ("filter[referenceName]", reference_name.to_owned()),
            ("limit", "200".to_owned()),
        ]);
        let answer = self
            .send(&format!(
                "/v1/apps/{}/subscriptionGroups?{query}",
                encode_uri_component(app_id)
            ))
            .await?;
        if let Some(found) = resources(&answer)
            .into_iter()
            .find(|group| group.attribute("referenceName") == Some(reference_name))
        {
            return Ok(found.id);
        }
        let created = self
            .send_method(
                ConnectMethod::Post,
                "/v1/subscriptionGroups",
                Some(json!({
                    "data": {
                        "type": "subscriptionGroups",
                        "attributes": { "referenceName": reference_name },
                        "relationships": { "app": { "data": { "type": "apps", "id": app_id } } },
                    },
                })),
            )
            .await?;
        created
            .pointer("/data/id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                ConnectError::new(
                    ConnectErrorKind::Invalid,
                    "App Store Connect did not return the new subscription group.",
                    0,
                    None,
                )
            })
    }

    /// `createSubscription`: a new auto-renewable subscription in a group.
    pub async fn create_subscription(
        &self,
        group_id: &str,
        attributes: &SubscriptionAttributes<'_>,
    ) -> Result<Resource, ConnectError> {
        let answer = self
            .send_method(
                ConnectMethod::Post,
                "/v1/subscriptions",
                Some(json!({
                    "data": {
                        "type": "subscriptions",
                        "attributes": {
                            "name": attributes.name,
                            "productId": attributes.product_id,
                            "subscriptionPeriod": attributes.subscription_period,
                        },
                        "relationships": {
                            "group": { "data": { "type": "subscriptionGroups", "id": group_id } },
                        },
                    },
                })),
            )
            .await?;
        created_resource(&answer, "subscription")
    }

    /// `createInAppPurchase`: a new consumable, non-consumable or non-renewing purchase.
    pub async fn create_in_app_purchase(
        &self,
        app_id: &str,
        attributes: &InAppPurchaseAttributes<'_>,
    ) -> Result<Resource, ConnectError> {
        let answer = self
            .send_method(
                ConnectMethod::Post,
                "/v2/inAppPurchases",
                Some(json!({
                    "data": {
                        "type": "inAppPurchases",
                        "attributes": {
                            "name": attributes.name,
                            "productId": attributes.product_id,
                            "inAppPurchaseType": attributes.in_app_purchase_type,
                        },
                        "relationships": {
                            "app": { "data": { "type": "apps", "id": app_id } },
                        },
                    },
                })),
            )
            .await?;
        created_resource(&answer, "in-app purchase")
    }

    /// `subscriptionPricePoints`: the price points of some territories, by territory.
    pub async fn subscription_price_points(
        &self,
        subscription_id: &str,
        territories: &[String],
    ) -> Result<BTreeMap<String, Vec<PricePoint>>, ConnectError> {
        self.price_points_of(
            &format!(
                "/v1/subscriptions/{}/pricePoints",
                encode_uri_component(subscription_id)
            ),
            "subscriptionPricePoints",
            territories,
        )
        .await
    }

    /// `inAppPurchasePricePoints`: the price points of some territories, by territory.
    pub async fn in_app_purchase_price_points(
        &self,
        iap_id: &str,
        territories: &[String],
    ) -> Result<BTreeMap<String, Vec<PricePoint>>, ConnectError> {
        self.price_points_of(
            &format!(
                "/v2/inAppPurchases/{}/pricePoints",
                encode_uri_component(iap_id)
            ),
            "inAppPurchasePricePoints",
            territories,
        )
        .await
    }

    /// `pricePointsOf`: every price point of `territories`, by territory. A list longer than the
    /// page cap is refused rather than matched against part of it.
    async fn price_points_of(
        &self,
        path: &str,
        resource_type: &str,
        territories: &[String],
    ) -> Result<BTreeMap<String, Vec<PricePoint>>, ConnectError> {
        let query = query_string(&[
            ("filter[territory]", territories.join(",")),
            ("include", "territory".to_owned()),
            ("limit", "8000".to_owned()),
            (
                &format!("fields[{resource_type}]"),
                "customerPrice,territory".to_owned(),
            ),
        ]);
        let answer = self
            .list_all(&format!("{path}?{query}"), DEFAULT_MAX_PAGES)
            .await?;
        if answer.truncated {
            return Err(ConnectError::new(
                ConnectErrorKind::Unavailable,
                "App Store Connect has more price points than FullRevenue reads at once. Change fewer territories in one file.",
                0,
                None,
            ));
        }
        let mut out: BTreeMap<String, Vec<PricePoint>> = territories
            .iter()
            .map(|territory| (territory.clone(), Vec::new()))
            .collect();
        for point in &answer.data {
            let territory = point
                .relationship_id("territory")
                .map(str::to_owned)
                .or_else(|| {
                    if territories.len() == 1 {
                        territories.first().cloned()
                    } else {
                        None
                    }
                });
            let Some(territory) = territory else {
                continue;
            };
            let customer_price = match point.attributes.get("customerPrice") {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Number(number)) => number.to_string(),
                _ => String::new(),
            };
            out.entry(territory).or_default().push(PricePoint {
                id: point.id.clone(),
                customer_price,
            });
        }
        Ok(out)
    }

    /// `createSubscriptionPrice`: schedules a subscription price in one territory (no start date:
    /// as soon as Apple allows).
    pub async fn create_subscription_price(
        &self,
        subscription_id: &str,
        territory: &str,
        price_point_id: &str,
        preserve_current_price: bool,
    ) -> Result<Resource, ConnectError> {
        let answer = self
            .send_method(
                ConnectMethod::Post,
                "/v1/subscriptionPrices",
                Some(json!({
                    "data": {
                        "type": "subscriptionPrices",
                        "attributes": { "preserveCurrentPrice": preserve_current_price },
                        "relationships": {
                            "subscription": { "data": { "type": "subscriptions", "id": subscription_id } },
                            "subscriptionPricePoint": { "data": { "type": "subscriptionPricePoints", "id": price_point_id } },
                            "territory": { "data": { "type": "territories", "id": territory } },
                        },
                    },
                })),
            )
            .await?;
        created_resource(&answer, "subscription price")
    }

    /// `setInAppPurchaseSchedule`: replaces an in-app purchase's price schedule with the base
    /// territory and its manual prices (the base territory's price among them).
    pub async fn set_in_app_purchase_schedule(
        &self,
        iap_id: &str,
        base_territory: &str,
        manual: &[String],
    ) -> Result<Resource, ConnectError> {
        let included: Vec<Value> = manual
            .iter()
            .enumerate()
            .map(|(index, price_point_id)| {
                json!({
                    "type": "inAppPurchasePrices",
                    "id": format!("${{price{index}}}"),
                    "attributes": { "startDate": null },
                    "relationships": {
                        "inAppPurchaseV2": { "data": { "type": "inAppPurchases", "id": iap_id } },
                        "inAppPurchasePricePoint": { "data": { "type": "inAppPurchasePricePoints", "id": price_point_id } },
                    },
                })
            })
            .collect();
        let ids: Vec<Value> = included
            .iter()
            .filter_map(|item| item.get("id").cloned())
            .map(|id| json!({ "type": "inAppPurchasePrices", "id": id }))
            .collect();
        let answer = self
            .send_method(
                ConnectMethod::Post,
                "/v1/inAppPurchasePriceSchedules",
                Some(json!({
                    "data": {
                        "type": "inAppPurchasePriceSchedules",
                        "relationships": {
                            "inAppPurchase": { "data": { "type": "inAppPurchases", "id": iap_id } },
                            "baseTerritory": { "data": { "type": "territories", "id": base_territory } },
                            "manualPrices": { "data": ids },
                        },
                    },
                    "included": included,
                })),
            )
            .await?;
        created_resource(&answer, "in-app purchase price schedule")
    }
}

/// `createSubscription`'s attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscriptionAttributes<'a> {
    pub name: &'a str,
    pub product_id: &'a str,
    pub subscription_period: &'a str,
}

/// `createInAppPurchase`'s attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InAppPurchaseAttributes<'a> {
    pub name: &'a str,
    pub product_id: &'a str,
    pub in_app_purchase_type: &'a str,
}

/// One App Store price point: its id and the customer price as Apple prints it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PricePoint {
    pub id: String,
    pub customer_price: String,
}

/// The `data` resource of a create answer.
fn created_resource(answer: &Value, what: &str) -> Result<Resource, ConnectError> {
    answer
        .get("data")
        .and_then(|data| serde_json::from_value(data.clone()).ok())
        .ok_or_else(|| {
            ConnectError::new(
                ConnectErrorKind::Invalid,
                format!("App Store Connect did not return the new {what}."),
                0,
                None,
            )
        })
}

/// `subscriptionPriceSchedule`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionPriceSchedule {
    pub current: Vec<AscPrice>,
    pub scheduled: Vec<String>,
    pub truncated: bool,
}

/// A priced `startDate` after today (a scheduled change).
fn starts_after(resource: &Resource, today: &str) -> bool {
    resource
        .attributes
        .get("startDate")
        .and_then(Value::as_str)
        .is_some_and(|start| start > today)
}

/// `currentPrices`: the current price per territory from price resources and their included price
/// points and territories. Past and scheduled prices are dropped; the latest started one wins.
fn current_prices(
    data: &[Resource],
    included: &[Resource],
    point_rel: &str,
    today: &str,
) -> Vec<AscPrice> {
    let plural = if point_rel == "subscriptionPricePoint" {
        "subscriptionPricePoints"
    } else {
        "inAppPurchasePricePoints"
    };
    let by_key = |resource: &Resource| format!("{}:{}", resource.resource_type, resource.id);
    let included_by_key: std::collections::BTreeMap<String, &Resource> =
        included.iter().map(|item| (by_key(item), item)).collect();
    // territory -> (start date, resource)
    let mut best: std::collections::BTreeMap<String, (Option<String>, &Resource)> =
        std::collections::BTreeMap::new();
    for resource in data {
        let a = &resource.attributes;
        if a.get("planType").and_then(Value::as_str) == Some("MONTHLY") {
            continue;
        }
        let start = a.get("startDate").and_then(Value::as_str);
        let end = a.get("endDate").and_then(Value::as_str);
        if start.is_some_and(|start| start > today) || end.is_some_and(|end| end <= today) {
            continue;
        }
        let point = resource
            .relationship_id(point_rel)
            .and_then(|id| included_by_key.get(&format!("{plural}:{id}")));
        let territory = resource
            .relationship_id("territory")
            .or_else(|| point.and_then(|point| point.relationship_id("territory")));
        let Some(territory) = territory else {
            continue;
        };
        let previous = best.get(territory);
        if previous.is_none_or(|(previous_start, _)| {
            previous_start.as_deref().unwrap_or("") <= start.unwrap_or("")
        }) {
            best.insert(territory.to_owned(), (start.map(str::to_owned), resource));
        }
    }
    let mut out: Vec<AscPrice> = Vec::new();
    for (territory, (start, resource)) in best {
        let point_id = resource.relationship_id(point_rel);
        let point = point_id.and_then(|id| included_by_key.get(&format!("{plural}:{id}")));
        let price = point.and_then(|point| point.attributes.get("customerPrice"));
        let Some(price) = price.filter(|price| price.is_string() || price.is_number()) else {
            continue;
        };
        let currency = included_by_key
            .get(&format!("territories:{territory}"))
            .and_then(|territory| territory.attributes.get("currency"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.push(AscPrice {
            territory,
            currency,
            customer_price: match price {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
            price_point_id: point_id.map(str::to_owned),
            start_date: start,
            manual: false,
        });
    }
    out.sort_by(|a, b| a.territory.cmp(&b.territory));
    out
}

/// `classify`: Apple's errors array into the vocabulary the store operations use.
fn classify(status: u16, body: &Value) -> ConnectError {
    let first = body
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .cloned()
        .unwrap_or(Value::Null);
    let title = first
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let detail = first.get("detail").and_then(Value::as_str).unwrap_or("");
    let joined = if !title.is_empty() && !detail.is_empty() {
        let separator = if title.ends_with(['.', '!', '?']) {
            " "
        } else {
            ": "
        };
        format!("{title}{separator}{detail}")
    } else if !title.is_empty() {
        title.to_owned()
    } else if !detail.is_empty() {
        detail.to_owned()
    } else {
        format!("App Store Connect answered {status}")
    };
    let code = first.get("code").and_then(Value::as_str).map(str::to_owned);
    if status == 401 || status == 403 {
        return ConnectError::new(
            ConnectErrorKind::Credentials,
            format!(
                "App Store Connect refused the API key ({joined}). It needs the App Manager role."
            ),
            status,
            code,
        );
    }
    if status == 429 || status >= 500 {
        return ConnectError::new(
            ConnectErrorKind::Unavailable,
            format!("App Store Connect is not responding ({joined}). Try again later."),
            status,
            code,
        );
    }
    // 409 is App Store Connect's answer for any entity rule, a duplicate product id among them.
    if status == 409 {
        let haystack = format!(
            "{} {joined}",
            first.get("code").and_then(Value::as_str).unwrap_or("")
        );
        let lower = haystack.to_lowercase();
        if lower.contains("duplicate")
            || lower.contains("already")
            || lower.contains("in use")
            || lower.contains("unique")
        {
            return ConnectError::new(ConnectErrorKind::Conflict, joined, status, code);
        }
    }
    ConnectError::new(ConnectErrorKind::Invalid, joined, status, code)
}

/// The `data` array of an answer.
fn resources(answer: &Value) -> Vec<Resource> {
    answer
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `URLSearchParams.toString()`: `+` for a space, `A-Za-z0-9*-._` kept as they are.
fn query_string(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", form_encode(key), form_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `encodeURIComponent` (JS): every byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is percent-encoded.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::future::Future;

    use chrono::TimeZone;
    use p256::ecdsa::signature::Verifier as _;
    use serde_json::json;

    const KEY_ID: &str = "ABC1234567";
    const ISSUER: &str = "69a6de70-79a7-47e3-e053-5b8c7c11a4d1";

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap()
    }

    fn key() -> (String, p256::ecdsa::VerifyingKey) {
        use p256::pkcs8::EncodePrivateKey as _;
        let key = p256::SecretKey::random(&mut rand::rngs::OsRng);
        let signing = p256::ecdsa::SigningKey::from(key.clone());
        let verifying = *signing.verifying_key();
        let pem = key
            .to_pkcs8_pem(Default::default())
            .expect("PKCS#8 PEM")
            .to_string();
        (pem, verifying)
    }

    fn credentials() -> ConnectCredentials {
        ConnectCredentials {
            key_id: KEY_ID.to_owned(),
            issuer_id: ISSUER.to_owned(),
            private_key: key().0,
        }
    }

    #[derive(Default)]
    struct FakeTransport {
        answers: RefCell<Vec<Result<ConnectResponse, String>>>,
        requests: RefCell<Vec<ConnectRequest>>,
    }

    impl FakeTransport {
        fn new(answers: Vec<ConnectResponse>) -> Self {
            Self {
                answers: RefCell::new(answers.into_iter().map(Ok).collect()),
                requests: RefCell::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<ConnectRequest> {
            self.requests.borrow().clone()
        }
    }

    impl ConnectTransport for FakeTransport {
        fn send(
            &self,
            request: ConnectRequest,
        ) -> impl Future<Output = Result<ConnectResponse, String>> {
            self.requests.borrow_mut().push(request);
            let answer = self.answers.borrow_mut().remove(0);
            async move { answer }
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("the test future should be ready at once"),
        }
    }

    fn test_api(answers: Vec<ConnectResponse>) -> AppStoreConnectApi<FakeTransport> {
        AppStoreConnectApi::new(credentials(), FakeTransport::new(answers), now())
    }

    fn decode_part(part: &str) -> Value {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(part)
            .expect("base64url");
        serde_json::from_slice(&bytes).expect("JSON")
    }

    #[test]
    fn the_app_store_connect_jwt_carries_its_claims() {
        let (private_key, public_key) = key();
        let credentials = ConnectCredentials {
            key_id: KEY_ID.to_owned(),
            issuer_id: ISSUER.to_owned(),
            private_key,
        };
        let jwt = connect_jwt(&credentials, now(), &P256Signer).expect("a JWT");
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header = decode_part(parts[0]);
        assert_eq!(header["alg"], json!("ES256"));
        assert_eq!(header["kid"], json!(KEY_ID));
        assert_eq!(header["typ"], json!("JWT"));
        let claims = decode_part(parts[1]);
        assert_eq!(claims["iss"], json!(ISSUER));
        assert_eq!(claims["aud"], json!(APPSTORE_AUDIENCE));
        assert_eq!(claims["iat"], json!(now().timestamp()));
        assert_eq!(
            claims["exp"],
            json!(now().timestamp() + CONNECT_TOKEN_LIFETIME_SECONDS)
        );
        assert_eq!(
            claims.get("bid"),
            None,
            "the API key is not tied to a bundle"
        );

        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(parts[2])
            .expect("signature");
        let signature = p256::ecdsa::Signature::from_slice(&signature).expect("raw signature");
        public_key
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .expect("the signature verifies");
    }

    #[test]
    fn connect_credentials_need_all_three_fields_and_accept_escaped_newlines() {
        assert_eq!(connect_credentials(&json!({})), None);
        assert_eq!(
            connect_credentials(&json!({
                "app_store_connect_api_key": "pk",
                "app_store_connect_api_key_id": "K",
            })),
            None
        );
        let parsed = connect_credentials(&json!({
            "app_store_connect_api_key": "-----BEGIN\\nabc",
            "app_store_connect_api_key_id": " K ",
            "app_store_connect_api_key_issuer": "I",
        }))
        .expect("a key");
        assert_eq!(parsed.key_id, "K");
        assert!(parsed.private_key.contains('\n'));
        assert!(!format!("{parsed:?}").contains("BEGIN"));
    }

    #[test]
    fn asc_today_is_the_pacific_day() {
        // 2026-09-01T12:00Z is 05:00 in California (PDT).
        assert_eq!(asc_today(now()), "2026-09-01");
        // 2026-09-02T02:00Z is still 2026-09-01 in California.
        assert_eq!(
            asc_today(Utc.with_ymd_and_hms(2026, 9, 2, 2, 0, 0).unwrap()),
            "2026-09-01"
        );
        // January is PST (UTC-8): 2026-01-01T04:00Z is 2025-12-31 there.
        assert_eq!(
            asc_today(Utc.with_ymd_and_hms(2026, 1, 1, 4, 0, 0).unwrap()),
            "2025-12-31"
        );
    }

    #[test]
    fn the_app_lookup_filters_by_bundle_id() {
        let api = test_api(vec![ConnectResponse::json(
            200,
            json!({
                "data": [
                    {"id": "other", "type": "apps", "attributes": {"bundleId": "com.other"}},
                    {"id": "asc_app", "type": "apps", "attributes": {"bundleId": "com.example.scanner"}}
                ]
            })
            .to_string(),
        )]);
        let found = block_on(api.app_by_bundle_id("com.example.scanner"))
            .expect("lookup")
            .expect("an app");
        assert_eq!(found.id, "asc_app");
        let requests = api.transport().requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].url.starts_with(ASC_HOST));
        assert!(
            requests[0]
                .url
                .contains("filter%5BbundleId%5D=com.example.scanner")
        );
        assert_eq!(requests[0].bearer_token.split('.').count(), 3);
    }

    #[test]
    fn listing_pages_are_followed_and_a_left_page_is_truncated() {
        let page = |ids: &[&str], next: Option<&str>| {
            let data: Vec<Value> = ids
                .iter()
                .map(|id| json!({"id": id, "type": "inAppPurchases", "attributes": {"productId": id}}))
                .collect();
            let mut body = json!({"data": data});
            if let Some(next) = next {
                body["links"] = json!({"next": next});
            }
            ConnectResponse::json(200, body.to_string())
        };
        let api = test_api(vec![
            page(
                &["a"],
                Some(&format!(
                    "{ASC_HOST}/v1/apps/asc_app/inAppPurchasesV2?cursor=2"
                )),
            ),
            page(&[], None),
        ]);
        let listed = block_on(api.list_all(
            &format!("{ASC_HOST}/v1/apps/asc_app/inAppPurchasesV2?cursor=1"),
            5,
        ))
        .expect("list");
        drop(api);
        assert_eq!(listed.data.len(), 1, "{listed:?}");
        assert!(!listed.truncated, "{listed:?}");

        // A link to another host is refused: it would carry the bearer token.
        let refused = test_api(vec![page(&["a"], Some("https://evil.example/v1/apps"))]);
        let error = block_on(refused.list_all("/v1/apps/asc_app/inAppPurchasesV2?cursor=1", 5))
            .expect_err("refused");
        assert_eq!(error.kind, ConnectErrorKind::Invalid);
        assert!(error.message.contains("another host"), "{}", error.message);
    }

    #[test]
    fn a_page_cap_reports_the_answer_as_truncated() {
        let page = ConnectResponse::json(
            200,
            json!({
                "data": [{"id": "g1", "type": "subscriptionGroups"}],
                "links": {"next": format!("{ASC_HOST}/next-page")}
            })
            .to_string(),
        );
        let api = test_api(vec![page]);
        let listed =
            block_on(api.list_all("/v1/apps/asc_app/subscriptionGroups", 1)).expect("one page");
        assert_eq!(listed.data.len(), 1);
        assert!(listed.truncated);
    }

    #[test]
    fn subscription_prices_keep_the_current_price_per_territory() {
        let api = test_api(vec![ConnectResponse::json(
            200,
            json!({
                "data": [
                    {
                        "id": "p_old", "type": "subscriptionPrices",
                        "attributes": {"startDate": "2025-01-01"},
                        "relationships": {
                            "territory": {"data": {"id": "USA", "type": "territories"}},
                            "subscriptionPricePoint": {"data": {"id": "pp_usd_old", "type": "subscriptionPricePoints"}}
                        }
                    },
                    {
                        "id": "p_new", "type": "subscriptionPrices",
                        "attributes": {"startDate": "2026-08-01"},
                        "relationships": {
                            "territory": {"data": {"id": "USA", "type": "territories"}},
                            "subscriptionPricePoint": {"data": {"id": "pp_usd_new", "type": "subscriptionPricePoints"}}
                        }
                    },
                    {
                        "id": "p_future", "type": "subscriptionPrices",
                        "attributes": {"startDate": "2026-12-01"},
                        "relationships": {
                            "territory": {"data": {"id": "GBR", "type": "territories"}},
                            "subscriptionPricePoint": {"data": {"id": "pp_gbp", "type": "subscriptionPricePoints"}}
                        }
                    },
                    {
                        "id": "p_monthly", "type": "subscriptionPrices",
                        "attributes": {"startDate": "2026-01-01", "planType": "MONTHLY"},
                        "relationships": {
                            "territory": {"data": {"id": "JPN", "type": "territories"}},
                            "subscriptionPricePoint": {"data": {"id": "pp_jpy", "type": "subscriptionPricePoints"}}
                        }
                    }
                ],
                "included": [
                    {"id": "pp_usd_old", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "9.99"}},
                    {"id": "pp_usd_new", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "10.99"}},
                    {"id": "pp_gbp", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "8.99"}},
                    {"id": "pp_jpy", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "1500"}},
                    {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}},
                    {"id": "GBR", "type": "territories", "attributes": {"currency": "GBP"}},
                    {"id": "JPN", "type": "territories", "attributes": {"currency": "JPY"}}
                ]
            })
            .to_string(),
        )]);
        let prices = block_on(api.subscription_prices("sub_1", "2026-09-01")).expect("prices");
        assert_eq!(
            prices,
            vec![AscPrice {
                territory: "USA".to_owned(),
                currency: Some("USD".to_owned()),
                customer_price: "10.99".to_owned(),
                price_point_id: Some("pp_usd_new".to_owned()),
                start_date: Some("2026-08-01".to_owned()),
                manual: false,
            }]
        );
    }

    #[test]
    fn an_iap_schedule_reads_the_base_territory_and_both_price_lists() {
        let api = test_api(vec![
            ConnectResponse::json(
                200,
                json!({"data": {"id": "sched_1", "type": "inAppPurchasePriceSchedules"}}).to_string(),
            ),
            ConnectResponse::json(
                200,
                json!({"data": {"id": "USA", "type": "territories"}}).to_string(),
            ),
            ConnectResponse::json(
                200,
                json!({
                    "data": [
                        {
                            "id": "m1", "type": "inAppPurchasePrices",
                            "relationships": {
                                "territory": {"data": {"id": "USA", "type": "territories"}},
                                "inAppPurchasePricePoint": {"data": {"id": "pp1", "type": "inAppPurchasePricePoints"}}
                            }
                        }
                    ],
                    "included": [
                        {"id": "pp1", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "4.99"}},
                        {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}}
                    ]
                })
                .to_string(),
            ),
            ConnectResponse::json(
                200,
                json!({
                    "data": [
                        {
                            "id": "a1", "type": "inAppPurchasePrices",
                            "relationships": {
                                "territory": {"data": {"id": "GBR", "type": "territories"}},
                                "inAppPurchasePricePoint": {"data": {"id": "pp2", "type": "inAppPurchasePricePoints"}}
                            }
                        }
                    ],
                    "included": [
                        {"id": "pp2", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "3.99"}},
                        {"id": "GBR", "type": "territories", "attributes": {"currency": "GBP"}}
                    ]
                })
                .to_string(),
            ),
        ]);
        let schedule = block_on(api.in_app_purchase_schedule("iap_1", "2026-09-01"))
            .expect("schedule")
            .expect("a schedule");
        assert_eq!(schedule.base_territory.as_deref(), Some("USA"));
        assert_eq!(schedule.manual.len(), 1);
        assert!(schedule.manual[0].manual);
        assert_eq!(schedule.manual[0].customer_price, "4.99");
        assert_eq!(schedule.automatic[0].territory, "GBR");
        assert!(!schedule.automatic[0].manual);
    }

    #[test]
    fn a_product_without_a_price_schedule_is_none() {
        let api = test_api(vec![ConnectResponse::json(
            404,
            json!({"errors": [{"title": "Not Found"}]}).to_string(),
        )]);
        assert_eq!(
            block_on(api.in_app_purchase_schedule("iap_none", "2026-09-01")),
            Ok(None)
        );
    }

    #[test]
    fn apple_errors_are_classified() {
        let refused = test_api(vec![ConnectResponse::json(
            401,
            json!({"errors": [{"title": "Unauthorized", "detail": "The token is invalid.", "code": "NOT_AUTHORIZED"}]})
                .to_string(),
        )]);
        let error = block_on(refused.app_by_bundle_id("com.example.scanner")).expect_err("refused");
        assert_eq!(error.kind, ConnectErrorKind::Credentials);
        assert_eq!(error.status, 401);
        assert_eq!(error.code.as_deref(), Some("NOT_AUTHORIZED"));
        assert_eq!(
            error.message,
            "App Store Connect refused the API key (Unauthorized: The token is invalid.). It needs the App Manager role."
        );

        let down = test_api(vec![ConnectResponse::json(503, String::new())]);
        let error = block_on(down.app_by_bundle_id("com.example.scanner")).expect_err("down");
        assert_eq!(error.kind, ConnectErrorKind::Unavailable);
        assert_eq!(
            error.message,
            "App Store Connect is not responding (App Store Connect answered 503). Try again later."
        );

        let duplicate = test_api(vec![ConnectResponse::json(
            409,
            json!({"errors": [{"title": "Duplicate", "detail": "The product id is not unique.", "code": "ENTITY_ERROR"}]})
                .to_string(),
        )]);
        let error = block_on(duplicate.app_by_bundle_id("com.example.scanner")).expect_err("409");
        assert_eq!(error.kind, ConnectErrorKind::Conflict);
    }
}
