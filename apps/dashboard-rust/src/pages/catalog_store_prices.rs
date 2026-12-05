//! "Prices by territory" on an App Store or Google Play product page, ported from
//! `StorePrices.tsx`: the cached territory prices, where they came from, Refresh and the Product
//! editor link.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::Panel;
use crate::fmt;
use crate::pages::catalog::{price_label, v2, App, Product, StorePrices};
use crate::session::Session;

#[component]
pub fn StorePricesPanel(
    project_id: String,
    app: App,
    product: Product,
    prices: Option<StorePrices>,
    on_refresh: Callback<()>,
) -> impl IntoView {
    let session = expect_context::<Session>();
    let project_for_role = project_id.clone();
    let can_edit = move || {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .into_iter()
                    .find(|project| project.id == project_for_role)
                    .map(|project| project.role != "viewer")
            })
            .unwrap_or(true)
    };
    let project_for_refresh = project_id.clone();
    let app_for_refresh = app.clone();
    let refresh = Callback::new(move |()| {
        let project = project_for_refresh.clone();
        let app_id = app_for_refresh.id.clone();
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                &format!(
                    "{}/apps/{}/store_prices/actions/refresh",
                    v2(&project),
                    app_id
                ),
                &serde_json::json!({}),
            )
            .await;
            on_refresh.run(());
        });
    });
    let listing = prices.as_ref().and_then(|prices| {
        prices
            .items
            .iter()
            .find(|listing| {
                listing.app_id == app.id && listing.store_identifier == product.store_identifier
            })
            .cloned()
    });
    let sync = prices.as_ref().and_then(|prices| {
        prices
            .apps
            .iter()
            .find(|sync| sync.app_id == app.id)
            .cloned()
    });
    let rows = listing
        .as_ref()
        .map(|listing| {
            let mut rows = listing.prices.clone();
            rows.sort_by(|a, b| {
                let base = listing
                    .price
                    .as_ref()
                    .and_then(|price| price.territory.as_deref());
                if Some(a.territory.as_str()) == base {
                    std::cmp::Ordering::Less
                } else if Some(b.territory.as_str()) == base {
                    std::cmp::Ordering::Greater
                } else {
                    a.territory.cmp(&b.territory)
                }
            });
            rows
        })
        .unwrap_or_default();
    let editor = format!(
        "/projects/{project_id}/product-catalog/product-editor?app={}&products={}",
        crate::fmt::encode_uri_component(&app.id),
        crate::fmt::encode_uri_component(&product.store_identifier)
    );
    let show_all = RwSignal::new(false);
    let store = if app.kind == "play_store" {
        "Google Play"
    } else {
        "App Store Connect"
    };
    let source = match sync.clone() {
        None => None,
        Some(sync) if !sync.can_read_prices => Some(view! {
            <Icon name="warn" /><span>{sync.reason.clone().unwrap_or_default()}" "<a class="cat-lnk" href=format!("/projects/{project_id}/apps/{}", app.id)>"App settings"</a></span>
        }.into_any()),
        Some(sync) if sync.status == "never" => Some(view! { <span>"Prices and status have not been read from "{store}" yet."</span> }.into_any()),
        Some(sync) if sync.status == "failing" => Some(view! {
            <Icon name="warn" /><span class="cat-err">"The last read from "{store}" failed "{fmt::ago(sync.refreshed_at.unwrap_or(0.0), js_sys::Date::now())}": "{sync.error.clone().unwrap_or_default()}</span>
        }.into_any()),
        Some(sync) => Some(view! { <span>"Prices and status from "{store}" · read "{fmt::ago(sync.refreshed_at.unwrap_or(0.0), js_sys::Date::now())}</span> }.into_any()),
    };
    let link = listing
        .as_ref()
        .filter(|listing| {
            listing.editable
                && sync
                    .as_ref()
                    .map(|sync| sync.can_read_prices)
                    .unwrap_or(false)
        })
        .map(|_| {
            view! { <a class="btn btn-ghost" href=editor.clone()>"Edit in Product editor →"</a> }
                .into_any()
        });
    let total_rows = rows.len();
    let first_rows = rows.iter().take(12).cloned().collect::<Vec<_>>();
    view! {
        <Panel flush=true title="Prices by territory".to_string() link=link.unwrap_or_else(|| view! { <span class="sr"></span> }.into_any())>
            <div class="cat-pricesrc" data-testid=format!("price-source-{}", app.id)>
                {source}
                {(sync.as_ref().map(|sync| sync.can_read_prices).unwrap_or(false) && can_edit()).then(|| view! {
                    <button type="button" class="btn btn-ghost" on:click=move |_| refresh.run(()) aria-label=format!("Refresh prices of {}", app.name)><Icon name="refresh" />"Refresh prices"</button>
                })}
            </div>
            {match listing.clone() {
                None => {
                    if sync.as_ref().map(|sync| sync.can_read_prices).unwrap_or(false) && sync.as_ref().map(|sync| sync.status != "never").unwrap_or(false) {
                        view! {
                            <div class="pb cat-note">{format!("{} is not in {} for this app. Check the identifier, or create it there.", product.store_identifier, if app.kind == "play_store" { "Google Play" } else { "App Store Connect" })}</div>
                        }.into_any()
                    } else {
                        ().into_any()
                    }
                }
                Some(listing) if rows.is_empty() => view! {
                    <div class="pb cat-note">"This product has no price in the store yet."{listing.note.clone().map(|note| format!(" {note}"))}</div>
                }.into_any(),
                Some(listing) => {
                    let base = listing.price.as_ref().and_then(|price| price.territory.clone());
                    view! {
                        <>
                            <div class="tbl"><table class="cat-terr" aria-label=format!("Prices of {} by territory", product.store_identifier)>
                                <thead><tr><th>"Territory"</th><th>"Currency"</th><th class="amt">"Price"</th></tr></thead>
                                <tbody>{if show_all.get() { rows.clone() } else { first_rows.clone() }.into_iter().map(|price| {
                                    let territory = price.territory.clone();
                                    let is_base = base.as_deref() == Some(territory.as_str());
                                    view! {
                                        <tr>
                                            <td class="mono">{territory}{is_base.then(|| view! { <span class="subtle">" · base"</span> })}</td>
                                            <td class="mono">{price.currency.clone()}</td>
                                            <td class="amt mono">{price_label(price.amount_micros, &price.currency)}</td>
                                        </tr>
                                    }
                                }).collect_view()}</tbody>
                            </table></div>
                            {(total_rows > 12).then(|| view! {
                                <div class="pb"><button type="button" class="btn btn-ghost" on:click=move |_| show_all.update(|value| *value = !*value)>{move || if show_all.get() { "Show fewer".to_string() } else { format!("Show all {total_rows} territories") }}</button></div>
                            })}
                        </>
                    }.into_any()
                }
            }}
        </Panel>
    }
}
