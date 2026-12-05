//! Web discounts, ported from `apps/dashboard/src/pages/web/WebDiscounts.tsx`: the coupon and
//! promotion-code list, the empty state, create (with codes), add/remove codes, enable/disable and
//! delete.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;
use crate::pages::web_lib::{
    self, api_error, split_codes, status_label, status_tone, WebDiscount, WebProduct,
};
use crate::pages::web_ui::Pictogram;

#[component]
pub fn WebDiscountsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <WebDiscounts project_id=id /> }
        }}
    }
}

#[component]
fn WebDiscounts(project_id: String) -> impl IntoView {
    let rows = RwSignal::new(None::<Vec<WebDiscount>>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let creating = RwSignal::new(false);
    let codes_for = RwSignal::new(None::<WebDiscount>);
    let deleting = RwSignal::new(None::<WebDiscount>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        rows.set(None);
        error.set(None);
        spawn_local(async move {
            match web_lib::discounts(&project).await {
                Ok(mut items) => {
                    items.sort_by(|a, b| {
                        b.created_at
                            .partial_cmp(&a.created_at)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    rows.set(Some(items));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_create = project_id.clone();
    let project_for_codes_dialog = project_id.clone();
    let project_for_toggle = project_id.clone();
    let project_for_delete = project_id.clone();

    view! {
        <Shell title="Web discounts" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Web discounts"</h1>
                        <p>"Discounts for web checkout: applied automatically by a purchase link or funnel, or with a code. Each one is a coupon in your Stripe account."</p>
                    </div>
                    {move || rows.get().map(|items| (!items.is_empty()).then(|| view! {
                        <div class="actions"><button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)><Icon name="plus" />"Create discount"</button></div>
                    }))}
                </div>
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert">"Discounts could not be loaded: "{message}</div>
                })}
                {move || (rows.get().is_none() && error.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading…"</div>
                })}
                {move || rows.get().map(|items| {
                    if items.is_empty() {
                        return view! {
                            <section class="panel wb-empty" aria-label="Create a discount">
                                <div class="wb-empty-h">
                                    <Pictogram kind="discount" />
                                    <h3>"No discounts yet"</h3>
                                    <p>"Create discounts to apply automatically or with a code at checkout."</p>
                                    <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)><Icon name="plus" />"Create discount"</button>
                                </div>
                            </section>
                        }.into_any();
                    }
                    view! {
                        <div class="panel tbl">
                            <table aria-label="Discounts">
                                <thead><tr><th>"Name"</th><th>"Discount"</th><th>"Codes"</th><th class="amt">"Redemptions"</th><th>"Expires"</th><th>"Status"</th><th aria-label="Actions"></th></tr></thead>
                                <tbody>
                                    {items.into_iter().map(|discount| {
                                        let name = discount.customer_facing_name.clone();
                                        let toggle_label = if discount.status == "disabled" { "Enable" } else { "Disable" };
                                        let toggle_icon = if discount.status == "disabled" { "play" } else { "archive" };
                                        let discount_for_codes = discount.clone();
                                        let toggle_discount = discount.clone();
                                        let delete_discount = discount.clone();
                                        let project_toggle = project_for_toggle.clone();
                                        let items = vec![
                                            MenuItem::action("Add codes", "plus", Callback::new(move |_| codes_for.set(Some(discount_for_codes.clone())))),
                                            MenuItem::action(toggle_label, toggle_icon, Callback::new(move |_| {
                                                let discount = toggle_discount.clone();
                                                let project = project_toggle.clone();
                                                spawn_local(async move {
                                                    let enable = discount.status == "disabled";
                                                    let _ = api::post_empty::<serde_json::Value>(&format!(
                                                        "/v2/projects/{}/discounts/{}/actions/{}",
                                                        project,
                                                        crate::fmt::encode_uri_component(&discount.id),
                                                        if enable { "enable" } else { "disable" }
                                                    )).await;
                                                    reload.update(|value| *value += 1);
                                                });
                                            })),
                                            MenuItem::separator(),
                                            MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| deleting.set(Some(delete_discount.clone())))) },
                                        ];
                                        view! {
                                            <tr>
                                                <td><b>{name.clone()}</b><span class="cellsub mono">{discount.identifier.clone()}</span></td>
                                                <td>{discount.label.clone()}</td>
                                                <td>
                                                    <span class="wb-codes">
                                                        {if discount.codes.is_empty() {
                                                            view! { <span class="subtle">"Automatic only"</span> }.into_any()
                                                        } else {
                                                            discount.codes.iter().take(4).map(|code| view! { <span class="wb-code mono">{code.code.clone()}</span> }).collect_view().into_any()
                                                        }}
                                                        {(discount.codes.len() > 4).then(|| view! { <span class="subtle">{format!("+{}", discount.codes.len() - 4)}</span> })}
                                                    </span>
                                                </td>
                                                <td class="amt">{discount.times_redeemed}{discount.max_redemptions.map(|max| format!(" / {max}"))}</td>
                                                <td class="subtle">{discount.expires_at.map(fmt::date).unwrap_or_else(|| "Never".to_string())}</td>
                                                <td><Tag tone=status_tone(&discount.status)>{status_label(&discount.status)}</Tag></td>
                                                <td class="amt"><Menu label=format!("Actions for {name}") items=items /></td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }.into_any()
                })}
            </div>
            {move || creating.get().then(|| view! {
                <DiscountDialog project_id=project_for_create.clone() on_saved=Callback::new(move |_| { creating.set(false); reload.update(|value| *value += 1); }) on_close=Callback::new(move |_| creating.set(false)) />
            })}
            {move || codes_for.get().map(|discount| view! {
                <CodesDialog project_id=project_for_codes_dialog.clone() discount=discount on_saved=Callback::new(move |_| { codes_for.set(None); reload.update(|value| *value += 1); }) on_close=Callback::new(move |_| codes_for.set(None)) />
            })}
            {move || deleting.get().map(|discount| {
                let name = discount.customer_facing_name.clone();
                let id = discount.id.clone();
                let project = project_for_delete.clone();
                view! {
                    <ConfirmDialog
                        title=format!("Delete {name}?")
                        confirm_label="Delete discount".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            let project = project.clone();
                            let id = id.clone();
                            spawn_local(async move {
                                let _ = api::delete::<serde_json::Value>(&format!(
                                    "/v2/projects/{}/discounts/{}",
                                    project,
                                    crate::fmt::encode_uri_component(&id)
                                )).await;
                                reload.update(|value| *value += 1);
                            });
                            deleting.set(None);
                        })
                        on_close=Callback::new(move |_| deleting.set(None))
                    >
                        <p>"Its codes stop working and its Stripe coupon is deleted. Subscriptions that already use it keep their discount, as in Stripe."</p>
                    </ConfirmDialog>
                }
            })}
        </Shell>
    }
}

#[component]
fn DiscountDialog(
    project_id: String,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let identifier = RwSignal::new(String::new());
    let identifier_touched = RwSignal::new(false);
    let kind = RwSignal::new("percentage".to_string());
    let percent = RwSignal::new("20".to_string());
    let amount = RwSignal::new(String::new());
    let currency = RwSignal::new("USD".to_string());
    let duration = RwSignal::new("one_time".to_string());
    let months = RwSignal::new("3".to_string());
    let eligibility = RwSignal::new("everyone".to_string());
    let products = RwSignal::new(Vec::<WebProduct>::new());
    let selected = RwSignal::new(Vec::<String>::new());
    let max = RwSignal::new(String::new());
    let expires = RwSignal::new(String::new());
    let codes = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(web) = web_lib::overview(&project).await {
                let ids = web
                    .providers
                    .into_iter()
                    .map(|provider| provider.id)
                    .collect::<Vec<_>>();
                if let Ok(items) = web_lib::web_products(&project, &ids).await {
                    products.set(items);
                }
            }
        });
    });

    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        let name_value = name.get_untracked().trim().to_string();
        if name_value.is_empty() {
            error.set(Some(
                "Give the discount a name customers see, for example Spring sale.".to_string(),
            ));
            return;
        }
        let auto = |value: &str| {
            value
                .to_lowercase()
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect::<String>()
                .trim_matches('_')
                .chars()
                .take(60)
                .collect::<String>()
        };
        let identifier_value = if identifier.get_untracked().trim().is_empty() {
            auto(&name_value)
        } else {
            identifier.get_untracked().trim().to_string()
        };
        if !identifier_value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        {
            error.set(Some(
                "Use letters, digits, _ . or - in the identifier.".to_string(),
            ));
            return;
        }
        let duration_value = duration.get_untracked();
        let mut body = serde_json::json!({
            "identifier": identifier_value,
            "customer_facing_name": name_value,
            "type": kind.get_untracked(),
            "duration_mode": duration_value,
            "eligibility": eligibility.get_untracked(),
        });
        if kind.get_untracked() == "percentage" {
            match percent.get_untracked().parse::<i64>() {
                Ok(value) if (1..=100).contains(&value) => {
                    body["percentage"] = serde_json::json!(value)
                }
                _ => {
                    error.set(Some(
                        "A percentage is a whole number from 1 to 100.".to_string(),
                    ));
                    return;
                }
            }
        } else {
            let amount_value = amount.get_untracked().parse::<f64>().unwrap_or(0.0);
            if amount_value <= 0.0 {
                error.set(Some("Enter an amount above zero, like 5.".to_string()));
                return;
            }
            let currency_value = currency.get_untracked();
            body["fixed_amounts"] = serde_json::json!({ currency_value.clone(): { "currency": currency_value, "amount": amount_value } });
        }
        if duration_value == "time_window" {
            match months.get_untracked().parse::<i64>() {
                Ok(value) if (1..=36).contains(&value) => {
                    body["time_window"] = serde_json::json!(format!("P{value}M"))
                }
                _ => {
                    error.set(Some("Repeat for 1 to 36 months.".to_string()));
                    return;
                }
            }
        }
        if !selected.get_untracked().is_empty() {
            body["product_identifiers"] = serde_json::json!(selected.get_untracked());
        }
        if !max.get_untracked().trim().is_empty() {
            match max.get_untracked().parse::<i64>() {
                Ok(value) if value >= 1 => body["max_redemptions"] = serde_json::json!(value),
                _ => {
                    error.set(Some(
                        "Max redemptions is a whole number of 1 or more.".to_string(),
                    ));
                    return;
                }
            }
        }
        if let Some(expires_at) = web_lib::end_of_day(&expires.get_untracked()) {
            body["expires_at"] = serde_json::json!(expires_at);
        }
        let code_list = split_codes(&codes.get_untracked());
        if code_list.iter().any(|code| {
            !code
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        }) {
            error.set(Some("Codes use letters, digits, _ and - only.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/discounts"),
                &body,
            )
            .await
            {
                Ok(created) => {
                    if !code_list.is_empty() {
                        if let Some(id) = created.get("id").and_then(|value| value.as_str()) {
                            let _ = api::post::<serde_json::Value, _>(
                                &format!(
                                    "/v2/projects/{project}/discounts/{}/discount_codes",
                                    crate::fmt::encode_uri_component(id)
                                ),
                                &serde_json::json!({ "codes": code_list }),
                            )
                            .await;
                        }
                    }
                    on_saved.run(());
                    on_close.run(());
                }
                Err(failure) => {
                    error.set(Some(api_error(&failure).0));
                    busy.set(false);
                }
            }
        });
    });

    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Creating in Stripe…" } else { "Create discount" }}</button>
    }.into_any();

    view! {
        <Dialog title="Create discount" footer=footer on_close=on_close>
            <form class="stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                <div class="cols">
                    <div class="field"><label for="dc-name">"Name"</label><input id="dc-name" class="input" maxlength="255" placeholder="Spring sale" prop:value=move || name.get() on:input=move |event| {
                        let value = event_target_value(&event);
                        name.set(value.clone());
                        if !identifier_touched.get_untracked() {
                            identifier.set(value.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect::<String>().trim_matches('_').chars().take(60).collect());
                        }
                    } /><span class="hint">"Customers see it at checkout."</span></div>
                    <div class="field"><label for="dc-id">"Identifier"</label><input id="dc-id" class="input mono" placeholder="spring_sale" prop:value=move || identifier.get() on:input=move |event| { identifier.set(event_target_value(&event)); identifier_touched.set(true); } /><span class="hint">"For the API. Letters, digits, _ . -"</span></div>
                </div>
                <div class="field"><span class="flabel">"Type"</span>
                    <div class="seg" role="group" aria-label="Discount type">
                        <button type="button" aria-pressed=move || (kind.get() == "percentage").to_string() on:click=move |_| kind.set("percentage".to_string())>"Percentage"</button>
                        <button type="button" aria-pressed=move || (kind.get() == "fixed_amount").to_string() on:click=move |_| kind.set("fixed_amount".to_string())>"Fixed amount"</button>
                    </div>
                </div>
                {move || if kind.get() == "percentage" {
                    view! { <div class="field"><label for="dc-percent">"Percent off"</label><input id="dc-percent" class="input mono" prop:value=move || percent.get() on:input=move |event| percent.set(event_target_value(&event)) /></div> }.into_any()
                } else {
                    view! {
                        <div class="cols">
                            <div class="field"><label for="dc-amount">"Amount off"</label><input id="dc-amount" class="input mono" placeholder="5" prop:value=move || amount.get() on:input=move |event| amount.set(event_target_value(&event)) /></div>
                            <div class="field"><label for="dc-currency">"Currency"</label><select id="dc-currency" class="select" prop:value=move || currency.get() on:change=move |event| currency.set(event_target_value(&event))>{["USD","EUR","GBP","CAD","AUD","JPY"].into_iter().map(|code| view! { <option value=code>{code}</option> }).collect_view()}</select></div>
                        </div>
                    }.into_any()
                }}
                <div class="field"><span class="flabel">"Duration"</span>
                    <div class="seg" role="group" aria-label="Duration">
                        <button type="button" aria-pressed=move || (duration.get() == "one_time").to_string() on:click=move |_| duration.set("one_time".to_string())>"First payment"</button>
                        <button type="button" aria-pressed=move || (duration.get() == "time_window").to_string() on:click=move |_| duration.set("time_window".to_string())>"Several months"</button>
                        <button type="button" aria-pressed=move || (duration.get() == "forever").to_string() on:click=move |_| duration.set("forever".to_string())>"Every payment"</button>
                    </div>
                </div>
                {move || (duration.get() == "time_window").then(|| view! {
                    <div class="field"><label for="dc-months">"Months"</label><input id="dc-months" class="input mono" prop:value=move || months.get() on:input=move |event| months.set(event_target_value(&event)) /><span class="hint">"Subscriptions get the discount on every payment in these months."</span></div>
                })}
                <div class="field"><label for="dc-elig">"Who can use it"</label><select id="dc-elig" class="select" prop:value=move || eligibility.get() on:change=move |event| eligibility.set(event_target_value(&event))>{web_lib::ELIGIBILITY.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}</select></div>
                <fieldset class="wc-sec"><legend class="flabel">"Products"</legend>
                    <div class="wb-checks">
                        {move || products.get().into_iter().map(|product| {
                            let id = product.product.id.clone();
                            let name = product.product.display_name.clone().unwrap_or_else(|| product.product.store_identifier.clone());
                            let price = web_lib::web_price(&product);
                            let id_for_change = id.clone();
                            view! {
                                <label class="check">
                                    <input type="checkbox" prop:checked=selected.get().contains(&id) on:change=move |event| {
                                        if event_target_checked(&event) {
                                            selected.update(|ids| ids.push(id_for_change.clone()));
                                        } else {
                                            selected.update(|ids| ids.retain(|item| item != &id_for_change));
                                        }
                                    } />
                                    <span><b>{name}</b><small class="mono">{price}</small></span>
                                </label>
                            }
                        }).collect_view()}
                    </div>
                    <span class="hint subtle">"Optional. Without a choice it applies to every web product."</span>
                </fieldset>
                <div class="cols">
                    <div class="field"><label for="dc-max">"Max redemptions"</label><input id="dc-max" class="input mono" placeholder="No limit" prop:value=move || max.get() on:input=move |event| max.set(event_target_value(&event)) /><span class="hint">"Optional. Across all codes."</span></div>
                    <div class="field"><label for="dc-expires">"Expires"</label><input id="dc-expires" class="input" type="date" prop:value=move || expires.get() on:input=move |event| expires.set(event_target_value(&event)) /><span class="hint">"Optional. The last day it can be used."</span></div>
                </div>
                <div class="field"><label for="dc-codes">"Codes"</label><textarea id="dc-codes" class="textarea" rows="3" placeholder="SPRING20\nFRIENDS" prop:value=move || codes.get() on:input=move |event| codes.set(event_target_value(&event)) /><span class="hint">"Optional. Separate codes with commas or new lines. Codes are not case sensitive. Leave empty for a discount that only applies automatically."</span></div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

#[component]
fn CodesDialog(
    project_id: String,
    discount: WebDiscount,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let codes = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_save = project_id.clone();
    let id = discount.id.clone();
    let save = Callback::new(move |_| {
        let list = split_codes(&codes.get_untracked());
        if list.is_empty() {
            error.set(Some("Enter at least one code.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let id = id.clone();
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                &format!(
                    "/v2/projects/{}/discounts/{}/discount_codes",
                    project,
                    crate::fmt::encode_uri_component(&id)
                ),
                &serde_json::json!({ "codes": list }),
            )
            .await
            {
                Ok(_) => {
                    on_saved.run(());
                    on_close.run(());
                }
                Err(failure) => {
                    error.set(Some(api_error(&failure).0));
                    busy.set(false);
                }
            }
        });
    });
    let project_for_remove = project_id.clone();
    let id_for_remove = discount.id.clone();
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Close"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Adding…" } else { "Add codes" }}</button>
    }.into_any();
    let existing = discount.codes.clone();
    view! {
        <Dialog title=format!("Codes for {}", discount.customer_facing_name) footer=footer on_close=on_close>
            <form class="stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                {(!existing.is_empty()).then(|| view! {
                    <ul class="wb-codelist">
                        {existing.iter().map(|code| {
                            let value = code.code.clone();
                            let project = project_for_remove.clone();
                            let discount_id = id_for_remove.clone();
                            view! {
                                <li><span class="mono">{value.clone()}</span><span class="subtle">{code.times_redeemed}" redeemed"</span>
                                    <button type="button" class="ib" aria-label=format!("Remove {value}") on:click=move |_| {
                                        let project = project.clone();
                                        let discount_id = discount_id.clone();
                                        let value = value.clone();
                                        spawn_local(async move {
                                            let _ = api::delete::<serde_json::Value>(&format!(
                                                "/v2/projects/{}/discounts/{}/discount_codes/{}",
                                                project,
                                                crate::fmt::encode_uri_component(&discount_id),
                                                crate::fmt::encode_uri_component(&value)
                                            )).await;
                                            on_saved.run(());
                                        });
                                    }><Icon name="trash" /></button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                })}
                <div class="field"><label for="cd-codes">"New codes"</label><textarea id="cd-codes" class="textarea" rows="3" prop:value=move || codes.get() on:input=move |event| codes.set(event_target_value(&event)) /><span class="hint">"Separate codes with commas or new lines."</span></div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
