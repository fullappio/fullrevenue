//! In-app currencies (/projects/:id/product-catalog/virtual-currencies), ported from
//! `VirtualCurrencies.tsx`: the list (code, name, grants, state), New/Edit, Archive/Unarchive and
//! Delete. The dialog edits product grants (product, amount, trial amount).

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState, Menu, MenuItem, PageHead, Tag};
use crate::pages::catalog::{
    catalog_crumbs, count, list_all, load_error, loading_rows, product_name, v2, Product,
    VirtualCurrency,
};
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;

#[component]
pub fn VirtualCurrenciesPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <VirtualCurrencies project_id=Signal::derive(project) /> }
}

#[component]
fn VirtualCurrencies(project_id: Signal<String>) -> impl IntoView {
    let currencies = RwSignal::new(None::<Vec<VirtualCurrency>>);
    let products = RwSignal::new(Vec::<Product>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let creating = RwSignal::new(false);
    let editing = RwSignal::new(None::<VirtualCurrency>);
    let pending = RwSignal::new(None::<(String, VirtualCurrency)>);

    let project_for_load = project_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.get();
        if project.is_empty() {
            return;
        }
        let project_cur = project.clone();
        spawn_local(async move {
            match list_all::<VirtualCurrency>(&format!("{}/virtual_currencies", v2(&project_cur)))
                .await
            {
                Ok(list) => currencies.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project_products = project;
        spawn_local(async move {
            if let Ok(list) = list_all::<Product>(&format!(
                "{}/products?expand=items.indicative_price&expand=items.store_details",
                v2(&project_products)
            ))
            .await
            {
                products.set(list);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let crumbs = catalog_crumbs(&project_for_shell, "In-app currencies", None, None);
    let project_for_actions = project_for_shell.clone();
    let close_action = Callback::new(move |()| pending.set(None));
    let run_action = Callback::new(move |(action, currency): (String, VirtualCurrency)| {
        let project = project_for_actions.clone();
        spawn_local(async move {
            let url = format!(
                "{}/virtual_currencies/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&currency.code)
            );
            match action.as_str() {
                "archive" => {
                    let _ = api::post::<serde_json::Value, _>(
                        &format!("{url}/actions/archive"),
                        &serde_json::json!({}),
                    )
                    .await;
                }
                "unarchive" => {
                    let _ = api::post::<serde_json::Value, _>(
                        &format!("{url}/actions/unarchive"),
                        &serde_json::json!({}),
                    )
                    .await;
                }
                "delete" => {
                    let _ = api::delete::<serde_json::Value>(&url).await;
                }
                _ => {}
            }
            pending.set(None);
            reload.update(|value| *value += 1);
        });
    });
    let project_for_create_dialog = project_for_shell.clone();
    let project_for_edit_dialog = project_for_shell.clone();
    let project_for_table = project_for_shell.clone();
    view! {
        <Shell title="In-app currencies" project_id=project_for_shell crumbs=crumbs>
            <div class="page">
                <PageHead
                    title="In-app currencies"
                    sub="Coins, gems or credits your app sells or rewards. Products can grant a currency; your backend spends it through the API."
                    actions=view! {
                        <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)><Icon name="plus" />"New currency"</button>
                    }.into_any()
                />
                {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
                {move || (currencies.get().is_none() && error.get().is_none()).then(|| loading_rows(3, "Loading currencies"))}
                {move || currencies.get().filter(|list| list.is_empty()).map(|_| view! {
                    <EmptyState
                        title="No in-app currencies yet"
                        text="Create a currency such as GLD, then choose which products grant it. Balances are per customer."
                        action=view! { <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)>"New currency"</button> }.into_any()
                    />
                })}
                {move || currencies.get().filter(|list| !list.is_empty()).map(|list| {
                    let mut rows = list;
                    rows.sort_by(|a, b| a.created_at.partial_cmp(&b.created_at).unwrap_or(std::cmp::Ordering::Equal));
                    let products_for_names = products.get();
                    view! {
                        <div class="panel tbl">
                            <table>
                                <thead><tr><th>"Code"</th><th>"Name"</th><th>"Granted by"</th><th>"State"</th><th></th></tr></thead>
                                <tbody>{rows.into_iter().map(|currency| {
                                    let code = currency.code.clone();
                                    let edit_currency = currency.clone();
                                    let archive_currency = currency.clone();
                                    let delete_currency = currency.clone();
                                    let items = vec![
                                        MenuItem::action("Edit", "edit", Callback::new(move |_| editing.set(Some(edit_currency.clone())))),
                                        if currency.state == "active" {
                                            MenuItem::action("Archive", "archive", Callback::new(move |_| pending.set(Some(("archive".to_string(), archive_currency.clone())))))
                                        } else {
                                            MenuItem::action("Unarchive", "refresh", Callback::new(move |_| pending.set(Some(("unarchive".to_string(), archive_currency.clone())))))
                                        },
                                        MenuItem::separator(),
                                        MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| pending.set(Some(("delete".to_string(), delete_currency.clone()))))) },
                                    ];
                                    view! {
                                        <tr>
                                            <td><code>{currency.code.clone()}</code></td>
                                            <td>{currency.name.clone()}</td>
                                            <td>{if currency.product_grants.is_empty() {
                                                view! { <span class="subtle">"No product grants"</span> }.into_any()
                                            } else {
                                                currency.product_grants.iter().map(|grant| {
                                                    let names = grant.product_ids.iter().map(|id| products_for_names.iter().find(|product| &product.id == id).map(product_name).unwrap_or_else(|| id.clone())).collect::<Vec<_>>().join(", ");
                                                    view! { <div>{names}": "{fmt_amount(grant.amount)}{(grant.trial_amount > 0.0).then(|| format!(" ({} in trial)", fmt_amount(grant.trial_amount)))}</div> }
                                                }).collect_view().into_any()
                                            }}</td>
                                            <td>{if currency.state == "active" { view! { <Tag tone="up">"Active"</Tag> }.into_any() } else { view! { <Tag>"Archived"</Tag> }.into_any() }}</td>
                                            <td class="amt"><Menu label=format!("Actions for {code}") items=items /></td>
                                        </tr>
                                    }
                                }).collect_view()}</tbody>
                            </table>
                        </div>
                        <p class="subtle" style="margin-top: 12px">
                            {count(rows_for_count(&currencies.get_untracked()), "currency", "currencies")}
                            ". Credit or spend from your backend with "
                            <code>"POST /v2/projects/"{project_for_table.clone()}"/customers/""{id}""/virtual_currencies/transactions"</code>
                            "."
                        </p>
                    }
                })}
            </div>
            {move || creating.get().then(|| view! {
                <CurrencyDialog
                    project_id=project_for_create_dialog.clone()
                    products=products.get()
                    existing=None
                    on_close=Callback::new(move |_| creating.set(false))
                    on_saved=Callback::new(move |_| { creating.set(false); reload.update(|value| *value += 1); })
                />
            })}
            {move || editing.get().map(|currency| view! {
                <CurrencyDialog
                    project_id=project_for_edit_dialog.clone()
                    products=products.get()
                    existing=Some(currency)
                    on_close=Callback::new(move |_| editing.set(None))
                    on_saved=Callback::new(move |_| { editing.set(None); reload.update(|value| *value += 1); })
                />
            })}
            {move || pending.get().map(|(action, currency)| {
                let code = currency.code.clone();
                let title = match action.as_str() {
                    "archive" => "Archive this currency?".to_string(),
                    "unarchive" => "Unarchive this currency?".to_string(),
                    _ => "Delete this currency?".to_string(),
                };
                let label = match action.as_str() {
                    "archive" => "Archive",
                    "unarchive" => "Unarchive",
                    _ => "Delete currency",
                };
                let action_for_confirm = action.clone();
                let currency_for_confirm = currency.clone();
                view! {
                    <ConfirmDialog
                        title=title
                        confirm_label=label.to_string()
                        danger=action == "archive" || action == "delete"
                        on_close=close_action
                        on_confirm=Callback::new(move |_| run_action.run((action_for_confirm.clone(), currency_for_confirm.clone())))
                    >
                        <p>{match action.as_str() {
                            "archive" => "An archived currency stops granting on purchases. Customers keep their balance.",
                            "unarchive" => "Purchases of its products credit balances again.",
                            _ => "This deletes the currency, every customer's balance of it and its ledger. It cannot be undone.",
                        }}</p>
                        {(action == "delete").then(|| view! { <p><code>{code.clone()}</code></p> })}
                    </ConfirmDialog>
                }
            })}
        </Shell>
    }
}

fn rows_for_count(currencies: &Option<Vec<VirtualCurrency>>) -> usize {
    currencies.as_ref().map(Vec::len).unwrap_or(0)
}

fn fmt_amount(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

#[derive(Clone, Debug)]
struct GrantRow {
    product_id: String,
    amount: String,
    trial: String,
}

#[component]
fn CurrencyDialog(
    project_id: String,
    products: Vec<Product>,
    existing: Option<VirtualCurrency>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let code = RwSignal::new(
        existing
            .as_ref()
            .map(|currency| currency.code.clone())
            .unwrap_or_default(),
    );
    let name = RwSignal::new(
        existing
            .as_ref()
            .map(|currency| currency.name.clone())
            .unwrap_or_default(),
    );
    let description = RwSignal::new(
        existing
            .as_ref()
            .and_then(|currency| currency.description.clone())
            .unwrap_or_default(),
    );
    let grants = RwSignal::new(
        existing
            .as_ref()
            .map(|currency| {
                currency
                    .product_grants
                    .iter()
                    .flat_map(|grant| {
                        grant.product_ids.iter().map(|id| GrantRow {
                            product_id: id.clone(),
                            amount: fmt_amount(grant.amount),
                            trial: if grant.trial_amount > 0.0 {
                                fmt_amount(grant.trial_amount)
                            } else {
                                String::new()
                            },
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project = project_id;
    let is_edit = existing.is_some();
    let existing_id = existing.as_ref().map(|currency| currency.code.clone());
    let close = on_close;
    let save = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        let code_value = code.get_untracked();
        if !is_edit
            && (code_value.is_empty()
                || code_value.len() > 10
                || !code_value
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
        {
            error.set(Some(
                "The code is 1 to 10 letters, digits or underscores, such as GLD.".to_string(),
            ));
            return;
        }
        if name.get_untracked().trim().is_empty() {
            error.set(Some("Enter a name.".to_string()));
            return;
        }
        let mut parsed_grants = Vec::new();
        for row in grants.get_untracked() {
            if row.product_id.is_empty() {
                continue;
            }
            let amount = row.amount.trim();
            if amount.is_empty() || !amount.chars().all(|ch| ch.is_ascii_digit()) || amount == "0" {
                error.set(Some(
                    "Each grant needs a whole number of at least 1.".to_string(),
                ));
                return;
            }
            let trial = row.trial.trim();
            if !trial.is_empty() && !trial.chars().all(|ch| ch.is_ascii_digit()) {
                error.set(Some("Trial amounts must be whole numbers.".to_string()));
                return;
            }
            parsed_grants.push(serde_json::json!({
                "product_ids": [row.product_id.clone()],
                "amount": amount.parse::<f64>().unwrap_or(0.0),
                "trial_amount": if trial.is_empty() { 0.0 } else { trial.parse::<f64>().unwrap_or(0.0) },
            }));
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let existing_id = existing_id.clone();
        let name = name.get_untracked().trim().to_string();
        let description = description.get_untracked().trim().to_string();
        spawn_local(async move {
            let mut body = serde_json::json!({
                "name": name,
                "description": if description.is_empty() { serde_json::Value::Null } else { serde_json::json!(description) },
                "product_grants": parsed_grants,
            });
            let path = match existing_id.clone() {
                Some(code) => format!(
                    "{}/virtual_currencies/{}",
                    v2(&project),
                    crate::fmt::encode_uri_component(&code)
                ),
                None => format!("{}/virtual_currencies", v2(&project)),
            };
            if existing_id.is_none() {
                body["code"] = serde_json::json!(code_value);
            }
            match api::post::<VirtualCurrency, _>(&path, &body).await {
                Ok(_) => on_saved.run(()),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let save_button = save;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save_button.run(())>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
    }.into_any();
    view! {
        <Dialog title=if is_edit { "Edit in-app currency".to_string() } else { "New in-app currency".to_string() } footer=footer on_close=on_close>
            <form style="display: flex; flex-direction: column; gap: 14px" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); save.run(()); } novalidate id="currency-form">
                <div class="field">
                    <label for="vc-code">"Code"</label>
                    <input id="vc-code" class="input mono" autofocus=!is_edit prop:value=move || code.get() disabled=is_edit placeholder="GLD" on:input=move |event| code.set(event_target_value(&event)) />
                    <span class="hint">"What your backend uses. It cannot be changed later."</span>
                </div>
                <div class="field">
                    <label for="vc-name">"Name"</label>
                    <input id="vc-name" class="input" autofocus=is_edit prop:value=move || name.get() placeholder="Gold" on:input=move |event| name.set(event_target_value(&event)) />
                </div>
                <div class="field">
                    <label for="vc-desc">"Description"</label>
                    <input id="vc-desc" class="input" prop:value=move || description.get() on:input=move |event| description.set(event_target_value(&event)) />
                    <span class="hint">"Optional."</span>
                </div>
                <div>
                    <div class="label">"Product grants"</div>
                    <p class="subtle" style="margin: 2px 0 8px">"Buying, renewing or starting a trial of a product credits this amount, once per store transaction."</p>
                    {move || grants.get().into_iter().enumerate().map(|(index, row)| {
                        let product_for_select = row.product_id.clone();
                        let amount = row.amount.clone();
                        let trial = row.trial.clone();
                        view! {
                            <div style="display: flex; gap: 8px; margin-bottom: 8px; align-items: center">
                                <select aria-label=format!("Product {}", index + 1) class="select" prop:value=product_for_select on:change=move |event| {
                                    let value = event_target_value(&event);
                                    grants.update(|rows| { if let Some(row) = rows.get_mut(index) { row.product_id = value; } });
                                }>
                                    <option value="">"Choose a product"</option>
                                    {products.iter().filter(|product| product.state == "active").map(|product| view! {
                                        <option value=product.id.clone()>{crate::pages::catalog::product_name(product)}</option>
                                    }).collect_view()}
                                </select>
                                <input aria-label=format!("Amount {}", index + 1) class="input" style="width: 90px" inputmode="numeric" placeholder="Amount" prop:value=amount on:input=move |event| {
                                    let value = event_target_value(&event);
                                    grants.update(|rows| { if let Some(row) = rows.get_mut(index) { row.amount = value; } });
                                } />
                                <input aria-label=format!("Trial amount {}", index + 1) class="input" style="width: 90px" inputmode="numeric" placeholder="Trial" prop:value=trial on:input=move |event| {
                                    let value = event_target_value(&event);
                                    grants.update(|rows| { if let Some(row) = rows.get_mut(index) { row.trial = value; } });
                                } />
                                <button type="button" class="btn btn-line" aria-label=format!("Remove grant {}", index + 1) on:click=move |_| grants.update(|rows| { rows.remove(index); })><Icon name="trash" /></button>
                            </div>
                        }
                    }).collect_view()}
                    <button type="button" class="btn btn-line" on:click=move |_| grants.update(|rows| rows.push(GrantRow { product_id: String::new(), amount: "100".to_string(), trial: String::new() }))><Icon name="plus" />"Add a grant"</button>
                </div>
                {error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
