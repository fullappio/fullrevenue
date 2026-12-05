//! The Overview's two bottom panels, ported from `apps/dashboard/src/pages/Overview.tsx`:
//! recent transactions (the same table, tags, flags, relative times and revenue) and setup health
//! (the same rows, severity dots and links). Both read the endpoints React reads.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::fmt::{self, encode_uri_component};

#[derive(Clone, Debug, serde::Deserialize)]
struct Transaction {
    #[serde(default)]
    customer_id: String,
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
    store: String,
    #[serde(default)]
    product_identifier: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    purchased_at: f64,
    #[serde(default)]
    expires_at: Option<f64>,
    #[serde(default)]
    revenue_in_usd: f64,
    #[serde(default)]
    country: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct TransactionList {
    #[serde(default)]
    items: Vec<Transaction>,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct Product {
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    store_identifier: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct ProductList {
    #[serde(default)]
    items: Vec<Product>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct Entitlement {
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct EntitlementList {
    #[serde(default)]
    items: Vec<Entitlement>,
}

/// The tag of a transaction (`TX_TAG` plus the "Granted" tag of a promotional grant).
fn transaction_tag(transaction: &Transaction) -> (String, &'static str) {
    if transaction.store == "promotional" {
        return ("Granted".to_string(), "muted");
    }
    match transaction.kind.as_str() {
        "trial" => ("Trial".to_string(), "info"),
        "purchase" => ("Initial".to_string(), "gold"),
        "renewal" => ("Renewal".to_string(), "up"),
        "refund" => ("Refund".to_string(), "down"),
        "one_time" => ("One-time".to_string(), "gold"),
        other => (other.to_string(), "muted"),
    }
}

/// The product name of a transaction, through the catalog the way `RecentTransactions` does it.
fn product_name(
    transaction: &Transaction,
    products: &[Product],
    entitlements: &[Entitlement],
) -> String {
    if transaction.store == "promotional" {
        // rc_promo_<entitlement>_<suffix> names the entitlement it granted.
        let key = transaction
            .product_identifier
            .strip_prefix("rc_promo_")
            .map(|rest| rest.rsplit_once('_').map(|(key, _)| key).unwrap_or(rest))
            .unwrap_or(&transaction.product_identifier);
        return match entitlements
            .iter()
            .find(|entitlement| entitlement.lookup_key == key)
        {
            Some(entitlement) => entitlement.display_name.clone(),
            None => key.to_string(),
        };
    }
    let app_id = transaction
        .app_id
        .clone()
        .unwrap_or_else(|| "null".to_string());
    if let Some(product) = products.iter().find(|product| {
        product.app_id == app_id && product.store_identifier == transaction.product_identifier
    }) {
        return product
            .display_name
            .clone()
            .unwrap_or_else(|| product.store_identifier.clone());
    }
    if let Some(product) = products
        .iter()
        .find(|product| product.store_identifier == transaction.product_identifier)
    {
        return product
            .display_name
            .clone()
            .unwrap_or_else(|| product.store_identifier.clone());
    }
    transaction.product_identifier.clone()
}

fn error_banner(
    what: &'static str,
    message: String,
    retry: impl Fn(web_sys::MouseEvent) + 'static,
) -> AnyView {
    view! {
        <div class="banner err" role="alert" style="align-items:center">
            <span style="flex:1">"Could not load " {what} ": " {message} "."</span>
            <button type="button" class="btn btn-line" on:click=retry>"Retry"</button>
        </div>
    }
    .into_any()
}

/// Recent transactions: `GET /v2/projects/{id}/transactions?limit=8&environment=…`.
#[component]
pub fn RecentTransactions(project_id: String, sandbox: RwSignal<bool>) -> impl IntoView {
    let transactions = RwSignal::new(None::<Vec<Transaction>>);
    let next_page = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let products = RwSignal::new(Vec::<Product>::new());
    let entitlements = RwSignal::new(Vec::<Entitlement>::new());

    let project = project_id.clone();
    Effect::new(move |_| {
        let environment = if sandbox.get() {
            "sandbox"
        } else {
            "production"
        };
        let _ = reload.get();
        transactions.set(None);
        next_page.set(None);
        error.set(None);
        let path = format!("/v2/projects/{project}/transactions");
        spawn_local(async move {
            match api::get_query::<TransactionList>(
                &path,
                &[("limit", "8"), ("environment", environment)],
            )
            .await
            {
                Ok(list) => {
                    next_page.set(list.next_page);
                    transactions.set(Some(list.items));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    // Product names for the rows: each project's catalog, as React's setup query reads it.
    let project = project_id.clone();
    Effect::new(move |_| {
        let project = project.clone();
        spawn_local(async move {
            let products_path = format!("/v2/projects/{project}/products");
            if let Ok(list) = api::get_query::<ProductList>(
                &products_path,
                &[("limit", "100"), ("expand", "items.indicative_price")],
            )
            .await
            {
                products.set(list.items);
            }
            let entitlements_path = format!("/v2/projects/{project}/entitlements");
            if let Ok(list) = api::get_query::<EntitlementList>(
                &entitlements_path,
                &[("limit", "100"), ("expand", "items.product")],
            )
            .await
            {
                entitlements.set(list.items);
            }
        });
    });

    let load_more = move |_| {
        let Some(cursor) = next_page.get_untracked() else {
            return;
        };
        spawn_local(async move {
            if let Ok(page) = api::get::<TransactionList>(&cursor).await {
                next_page.set(page.next_page);
                transactions.update(|rows| {
                    if let Some(rows) = rows {
                        rows.extend(page.items);
                    }
                });
            }
        });
    };

    let project = project_id.clone();
    let sandbox_header = move || {
        sandbox
            .get()
            .then(|| view! { <span class="tag info">"Sandbox"</span> })
    };
    view! {
        <section class="panel" aria-label="Recent transactions">
            <div class="ph">
                <span class="hrow"><b>"Recent transactions"</b></span>
                {sandbox_header}
            </div>
            {move || {
                if let Some(message) = error.get() {
                    return view! {
                        <div class="pb">{error_banner("transactions", message, move |_| reload.update(|n| *n += 1))}</div>
                    }
                    .into_any();
                }
                let Some(rows) = transactions.get() else {
                    return view! {
                        <div class="pb" style="display:grid;gap:14px">
                            {(0..4)
                                .map(|index| view! {
                                    <span class="sk line" style=format!("width:{}%", 90 - index * 12)></span>
                                })
                                .collect_view()}
                        </div>
                    }
                    .into_any();
                };
                if rows.is_empty() {
                    let message = if sandbox.get() {
                        "No sandbox purchases yet. Make a test purchase with a Test Store key to see it here."
                    } else {
                        "No production purchases yet. They appear here seconds after a store confirms them."
                    };
                    return view! { <div class="pnote">{message}</div> }.into_any();
                }
                let now = fmt::now_ms();
                let products = products.get();
                let entitlements = entitlements.get();
                let project = project.clone();
                let body = rows
                    .iter()
                    .map(|transaction| {
                        let promotional = transaction.store == "promotional";
                        let (label, tone) = transaction_tag(transaction);
                        let country = transaction.country.clone().filter(|country| !country.is_empty());
                        let customer = encode_uri_component(&transaction.customer_id);
                        let customer_href = format!("/projects/{project}/customers/{customer}");
                        let customer_title = transaction.customer_id.clone();
                        let product = product_name(transaction, &products, &entitlements);
                        let store = fmt::store_label(&transaction.store);
                        let when = fmt::relative(transaction.purchased_at, now);
                        let when_title = fmt::date_time(transaction.purchased_at);
                        let expires = if transaction.kind == "refund" {
                            "—".to_string()
                        } else {
                            match transaction.expires_at {
                                Some(at) => fmt::relative(at, now),
                                None => "Never".to_string(),
                            }
                        };
                        let expires_title = transaction.expires_at.map(fmt::date_time);
                        let revenue = if transaction.kind == "trial" || promotional {
                            "—".to_string()
                        } else {
                            fmt::usd(transaction.revenue_in_usd)
                        };
                        let revenue_class = if transaction.revenue_in_usd < 0.0 { "amt down" } else { "amt" };
                        view! {
                            <tr>
                                <td class="id">
                                    <span class="idcell">
                                        {country.map(|country| view! {
                                            <span class="flag" role="img" aria-label=country.clone()>{fmt::flag(&country)}</span>
                                        })}
                                        <a href=customer_href title=customer_title>{fmt::short_id(&transaction.customer_id)}</a>
                                    </span>
                                </td>
                                <td><span class=format!("tag {tone}")>{label}</span></td>
                                <td class="w2">{product}</td>
                                <td class="subtle">{store}</td>
                                <td class="subtle" title=when_title>{when}</td>
                                <td class="subtle" title=expires_title>{expires}</td>
                                <td class=revenue_class>{revenue}</td>
                            </tr>
                        }
                    })
                    .collect_view();
                view! {
                    <>
                        <div class="tbl">
                            <table class="compact">
                                <thead>
                                    <tr>
                                        <th>"Customer"</th>
                                        <th>"Type"</th>
                                        <th>"Product"</th>
                                        <th>"Store"</th>
                                        <th>"When"</th>
                                        <th>"Expires"</th>
                                        <th class="amt">"Revenue"</th>
                                    </tr>
                                </thead>
                                <tbody>{body}</tbody>
                            </table>
                        </div>
                        {next_page
                            .get()
                            .map(|_| {
                                let shown = rows.len();
                                view! {
                                    <div class="pfoot">
                                        <span>{shown} " shown"</span>
                                        <button type="button" class="linkbtn" on:click=load_more>"Show more ↓"</button>
                                    </div>
                                }
                            })}
                    </>
                }
                .into_any()
            }}
        </section>
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct SetupHealth {
    #[serde(default)]
    apps: Vec<HealthApp>,
    #[serde(default)]
    webhooks: HealthWebhooks,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct HealthApp {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    notification_url: Option<String>,
    #[serde(default)]
    last_notification_at: Option<f64>,
    #[serde(default)]
    credentials_configured: bool,
    #[serde(default)]
    notification_status: Option<String>,
    #[serde(default)]
    last_notification_error: Option<NotificationError>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct NotificationError {
    #[serde(default)]
    at: f64,
    #[serde(default)]
    message: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct HealthWebhooks {
    #[serde(default)]
    total: i64,
    #[serde(default)]
    attempted_24h: i64,
    #[serde(default)]
    delivered_24h: i64,
    #[serde(default)]
    pending: i64,
    #[serde(default)]
    delivered_percent_24h: Option<f64>,
    #[serde(default)]
    failing: Vec<HealthWebhook>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct HealthWebhook {
    #[serde(default)]
    id: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    last_status: Option<i64>,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    last_attempt_at: f64,
    #[serde(default)]
    delivery_status: String,
}

/// Where each store's notification URL is set (`NOTIFY_WHERE` in `Overview.tsx`).
fn notify_where(kind: &str) -> &'static str {
    match kind {
        "play_store" => "Google Play Console",
        "amazon" => "the Amazon Appstore Console",
        "stripe" => "the Stripe Dashboard",
        "paddle" => "Paddle (or click Apply in Paddle)",
        "roku" => "the Roku developer dashboard",
        "galaxy" => "Samsung Seller Portal",
        _ => "App Store Connect",
    }
}

/// `new URL(url).host`, keeping the raw URL when it does not parse.
fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.contains('.') || host.contains(':') {
        host.to_string()
    } else {
        url.to_string()
    }
}

struct HealthRow {
    tone: &'static str,
    title: String,
    detail: AnyView,
    right: AnyView,
}

/// Setup health: `GET /v2/projects/{id}/setup_health`.
#[component]
pub fn SetupHealthPanel(project_id: String) -> impl IntoView {
    let health = RwSignal::new(None::<SetupHealth>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);

    let project = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        health.set(None);
        error.set(None);
        let path = format!("/v2/projects/{project}/setup_health");
        spawn_local(async move {
            match api::get::<SetupHealth>(&path).await {
                Ok(answer) => health.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let project = project_id.clone();
    view! {
        <section class="panel health" aria-label="Setup health">
            <div class="ph">
                <b>"Setup health"</b>
                <a class="link" href=format!("/projects/{project}/apps")>"Apps →"</a>
            </div>
            {move || {
                if let Some(message) = error.get() {
                    return view! {
                        <div class="pb">{error_banner("setup health", message, move |_| reload.update(|n| *n += 1))}</div>
                    }
                    .into_any();
                }
                let Some(health) = health.get() else {
                    return view! {
                        <div class="pb" style="display:grid;gap:14px">
                            {(0..3).map(|_| view! { <span class="sk line"></span> }).collect_view()}
                        </div>
                    }
                    .into_any();
                };
                let rows = health_rows(&health, &project);
                view! {
                    {rows
                        .into_iter()
                        .map(|row| {
                            view! {
                                <div class="hrow" data-tone=row.tone>
                                    <i class=format!("dot {}", row.tone) aria-label=dot_label(row.tone) role="img"></i>
                                    <div><b>{row.title}</b><span class="dt">{row.detail}</span></div>
                                    {row.right}
                                </div>
                            }
                        })
                        .collect_view()}
                }
                .into_any()
            }}
        </section>
    }
}

fn dot_label(tone: &str) -> &'static str {
    match tone {
        "ok" => "Healthy",
        "bad" => "Needs attention",
        _ => "Not set up",
    }
}

fn health_rows(health: &SetupHealth, project: &str) -> Vec<HealthRow> {
    let now = fmt::now_ms();
    let mut rows = Vec::new();
    let types = health
        .apps
        .iter()
        .map(|app| app.kind.as_str())
        .collect::<Vec<_>>();

    if health.apps.is_empty() {
        rows.push(HealthRow {
            tone: "idle",
            title: "No apps connected".to_string(),
            detail: view! { "Connect the App Store, Google Play or the Test Store to start." }.into_any(),
            right: view! { <a class="r" href=format!("/projects/{project}/apps?add=app_store")>"Add app →"</a> }.into_any(),
        });
    }

    for app in &health.apps {
        let many = types.iter().filter(|kind| **kind == app.kind).count() > 1;
        let app_link = format!("/projects/{project}/apps/{}", app.id);
        if app.kind == "test_store" {
            rows.push(HealthRow {
                tone: "ok",
                title: if many {
                    format!("Test Store · {}", app.name)
                } else {
                    "Test Store".to_string()
                },
                detail: view! { "Ready for sandbox test purchases" }.into_any(),
                right: view! { <span></span> }.into_any(),
            });
            continue;
        }
        if app.notification_url.is_some() {
            let label = format!(
                "{} notifications{}",
                fmt::store_label(&app.kind),
                if many {
                    format!(" · {}", app.name)
                } else {
                    String::new()
                }
            );
            let at = app.last_notification_at;
            let recent = at.map(|at| now - at < 86_400_000.0).unwrap_or(false);
            let failure = if app.notification_status.as_deref() == Some("failing") {
                app.last_notification_error.clone()
            } else {
                None
            };
            if let Some(failure) = failure {
                rows.push(HealthRow {
                    tone: "bad",
                    title: label,
                    detail: view! {
                        "The last notification failed " {fmt::ago(failure.at, now)} ": " {failure.message}
                    }
                    .into_any(),
                    right: view! { <a class="r" href=app_link.clone()>"Fix →"</a> }.into_any(),
                });
            } else {
                let tone = match at {
                    None => "idle",
                    Some(_) if recent => "ok",
                    _ => "bad",
                };
                let detail = match at {
                    None => view! {
                        "None received yet. Add the notification URL in " {notify_where(&app.kind)} "."
                    }
                    .into_any(),
                    Some(at) => view! {
                        {recent.then(|| view! { <i class="live" aria-hidden="true"></i> })}
                        "Last received " {fmt::ago(at, now).replace(" ago", "")} " ago"
                    }
                    .into_any(),
                };
                rows.push(HealthRow {
                    tone,
                    title: label,
                    detail,
                    right: match at {
                        None => {
                            view! { <a class="r" href=app_link.clone()>"Set up →"</a> }.into_any()
                        }
                        Some(_) => view! { <span></span> }.into_any(),
                    },
                });
            }
        }
        if !app.credentials_configured {
            let what = match app.kind.as_str() {
                "app_store" => "In-app purchase key missing",
                "play_store" | "galaxy" => "Service account credentials missing",
                "paddle" => "Paddle API key missing",
                "roku" => "Roku Pay API key missing",
                _ => "Store credentials missing",
            };
            rows.push(HealthRow {
                tone: "bad",
                title: format!("{}: {what}", app.name),
                detail: view! { "Purchases from this app cannot be verified until you add them." }
                    .into_any(),
                right: view! { <a class="r" href=app_link.clone()>"Fix →"</a> }.into_any(),
            });
        }
    }

    let webhooks = &health.webhooks;
    if webhooks.total == 0 {
        rows.push(HealthRow {
            tone: "idle",
            title: "Webhooks".to_string(),
            detail: view! { "No endpoints yet. Send purchase events to your backend." }.into_any(),
            right: view! { <a class="r" href=format!("/projects/{project}/integrations/webhooks/new")>"Add →"</a> }.into_any(),
        });
    }
    for failing in &webhooks.failing {
        let host = url_host(&failing.url);
        let attempt = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(failing.last_attempt_at));
        let since = format!(
            "{:02}:{:02} UTC",
            attempt.get_utc_hours(),
            attempt.get_utc_minutes()
        );
        let status = match (failing.last_status, &failing.last_error) {
            (Some(status), _) => status.to_string(),
            (None, Some(error)) => error.clone(),
            (None, None) => "Error".to_string(),
        };
        let state = if failing.delivery_status == "pending" {
            "retrying"
        } else {
            "gave up"
        };
        rows.push(HealthRow {
            tone: "bad",
            title: format!("Webhook: {host}"),
            detail: view! { {status} " at " {since} " · " {state} }.into_any(),
            right: view! {
                <a class="r" href=format!("/projects/{project}/integrations/webhooks/{}", failing.id)>{webhooks.pending} " queued"</a>
            }
            .into_any(),
        });
    }
    if webhooks.total > 0 && webhooks.failing.is_empty() {
        let endpoints = if webhooks.total == 1 {
            "endpoint".to_string()
        } else {
            "endpoints".to_string()
        };
        let detail = if webhooks.attempted_24h > 0 {
            format!(
                "{}% delivered in the last 24 hours",
                webhooks.delivered_percent_24h.unwrap_or(0.0)
            )
        } else {
            "No events to deliver in the last 24 hours".to_string()
        };
        rows.push(HealthRow {
            tone: "ok",
            title: format!("Webhooks · {} {endpoints}", webhooks.total),
            detail: detail.into_any_view(),
            right: if webhooks.attempted_24h > 0 {
                view! { <span class="r">{webhooks.delivered_24h} "/" {webhooks.attempted_24h}</span> }.into_any()
            } else {
                view! { <span></span> }.into_any()
            },
        });
    }
    rows
}

/// A plain string as a view (the health rows mix text and markup).
trait IntoAnyView {
    fn into_any_view(self) -> AnyView;
}

impl IntoAnyView for String {
    fn into_any_view(self) -> AnyView {
        self.into_any()
    }
}
