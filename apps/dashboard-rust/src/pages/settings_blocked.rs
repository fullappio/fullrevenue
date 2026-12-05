//! The Blocked customers tab, ported from `apps/dashboard/src/pages/settings/BlockedCustomers.tsx`:
//! `GET …/blocked_customers?limit=50[&search=…][&starting_after=…]`, the block dialog
//! (`POST …/blocked_customers`) and unblocking (`DELETE …/blocked_customers/{app_user_id}`).

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState};
use crate::fmt;
use crate::pages::settings_lib::{self, Blocked};
use crate::pages::settings_ui::ConfirmDialog;

#[component]
pub fn BlockedCustomersTab(project_id: String) -> impl IntoView {
    let search = RwSignal::new(String::new());
    let rows = RwSignal::new(Vec::<Blocked>::new());
    let next = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    let loading_more = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let blocking = RwSignal::new(false);
    let unblock = RwSignal::new(None::<Blocked>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let needle = search.get();
        loading.set(true);
        error.set(None);
        next.set(None);
        let path = project_for_load.clone();
        spawn_local(async move {
            match settings_lib::blocked(&path, &needle, None).await {
                Ok(page) => {
                    rows.set(page.items);
                    next.set(page.next_page.as_deref().and_then(starting_after));
                    error.set(None);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });

    let project_for_more = project_id.clone();
    let load_more = Callback::new(move |()| {
        if loading_more.get_untracked() {
            return;
        }
        let Some(after) = next.get_untracked() else {
            return;
        };
        loading_more.set(true);
        let needle = search.get_untracked();
        let path = project_for_more.clone();
        spawn_local(async move {
            match settings_lib::blocked(&path, &needle, Some(&after)).await {
                Ok(page) => {
                    rows.update(|rows| rows.extend(page.items));
                    next.set(page.next_page.as_deref().and_then(starting_after));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading_more.set(false);
        });
    });

    let project_for_block = project_id.clone();
    let project_for_unblock = project_id.clone();
    let has_rows = move || !rows.get().is_empty();
    view! {
        <div class="stack">
            <section class="panel">
                <div class="ph">
                    <b>"Blocked customers"</b>
                    <button type="button" class="btn btn-dark" on:click=move |_| blocking.set(true)><Icon name="plus" />"Block customer"</button>
                </div>
                <div class="pb stack">
                    <p class="section-sub">"A blocked app user ID loses access to paid features across all platforms. Use it for fraud, chargeback abuse or shared accounts. Unblocking restores access at once."</p>
                    <div class="hrow">
                        <input
                            class="input"
                            type="search"
                            aria-label="Search blocked app user IDs"
                            placeholder="Search app user IDs"
                            style="max-width: 320px;"
                            prop:value=move || search.get()
                            on:input=move |event| search.set(event_target_value(&event))
                        />
                    </div>
                </div>
                {move || match (error.get(), loading.get()) {
                    (Some(message), _) => view! {
                        <div class="pb"><div class="banner err" role="alert">"The block list could not be loaded: "{message}</div></div>
                    }.into_any(),
                    (None, true) => view! { <div class="pb subtle">"Loading…"</div> }.into_any(),
                    (None, false) if !has_rows() => view! {
                        <div class="pb">
                            {if search.get().trim().is_empty() {
                                view! { <EmptyState title="No blocked customers" text="Blocked app user IDs appear here with when and by whom they were blocked." /> }.into_any()
                            } else {
                                view! { <EmptyState title="No blocked app user ID matches" /> }.into_any()
                            }}
                        </div>
                    }.into_any(),
                    (None, false) => view! {
                        <div class="tbl">
                            <table>
                                <thead><tr><th>"App user ID"</th><th>"Blocked at"</th><th class="hide-sm">"Blocked by"</th><th class="hide-sm">"Note"</th><th aria-label="Actions" /></tr></thead>
                                <tbody>{rows.get().into_iter().map(|row| {
                                    let blocked_by = match &row.blocked_by {
                                        Some(by) if by.kind == "user" => by.email.clone().unwrap_or_else(|| "A collaborator".to_string()),
                                        Some(by) => format!("API key {}", by.id),
                                        None => "—".to_string(),
                                    };
                                    view! {
                                        <tr>
                                            <td class="mono">
                                                {if row.customer_exists {
                                                    view! { <a href=format!("/projects/{project_id}/customers/{}", crate::fmt::encode_uri_component(&row.app_user_id))>{row.app_user_id.clone()}</a> }.into_any()
                                                } else {
                                                    view! { <span title="No customer with this ID yet">{row.app_user_id.clone()}</span> }.into_any()
                                                }}
                                            </td>
                                            <td><span title=fmt::date_time(row.blocked_at)>{fmt::date_time(row.blocked_at)}</span></td>
                                            <td class="hide-sm">{blocked_by}</td>
                                            <td class="hide-sm subtle">{row.note.clone().unwrap_or_default()}</td>
                                            <td class="actions-cell"><button type="button" class="btn btn-line" on:click=move |_| unblock.set(Some(row.clone()))>"Unblock"</button></td>
                                        </tr>
                                    }
                                }).collect_view()}</tbody>
                            </table>
                        </div>
                    }.into_any(),
                }}
                {move || next.get().map(|_| view! {
                    <div class="pb">
                        <button type="button" class="btn btn-line" disabled=move || loading_more.get() on:click=move |_| load_more.run(())>
                            {move || if loading_more.get() { "Loading…" } else { "Load more" }}
                        </button>
                    </div>
                })}
            </section>
            {move || blocking.get().then(|| view! {
                <BlockDialog project_id=project_for_block.clone() on_done=Callback::new(move |_| { blocking.set(false); reload.update(|value| *value += 1); }) />
            })}
            {move || unblock.get().map(|row| {
                let project = project_for_unblock.clone();
                let id = row.app_user_id.clone();
                let title = format!("Unblock {}?", row.app_user_id);
                view! {
                    <ConfirmDialog
                        title=title
                        confirm_label="Unblock".to_string()
                        on_confirm=Callback::new(move |_| {
                            let path = project.clone();
                            let id = id.clone();
                            spawn_local(async move {
                                let _ = settings_lib::unblock(&path, &id).await;
                                reload.update(|value| *value += 1);
                            });
                            unblock.set(None);
                        })
                        on_close=Callback::new(move |_| unblock.set(None))
                    >
                        "The customer gets their entitlements back right away, on every platform."
                    </ConfirmDialog>
                }
            })}
        </div>
    }
}

fn starting_after(url: &str) -> Option<String> {
    url.split("starting_after=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .map(|value| {
            js_sys::decode_uri_component(value)
                .ok()
                .and_then(|decoded| decoded.as_string())
                .unwrap_or_else(|| value.to_string())
        })
}

#[component]
fn BlockDialog(project_id: String, on_done: Callback<()>) -> impl IntoView {
    let id = RwSignal::new(String::new());
    let note = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_send = project_id.clone();
    let send = move |_| {
        let value = id.get_untracked().trim().to_string();
        if value.is_empty() {
            error.set(Some("Enter the app user ID to block.".to_string()));
            return;
        }
        if value.len() > 100 {
            error.set(Some("App user IDs are at most 100 characters.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let path = project_for_send.clone();
        let note = note.get_untracked();
        spawn_local(async move {
            match settings_lib::block(&path, &value, &note).await {
                Ok(_) => on_done.run(()),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_done.run(())>"Cancel"</button>
        <button type="button" class="btn btn-danger" disabled=move || busy.get() on:click=send>{move || if busy.get() { "Blocking…" } else { "Block customer" }}</button>
    }.into_any();
    view! {
        <Dialog title="Block a customer" footer=footer on_close=Callback::new(move |_| { if !busy.get_untracked() { on_done.run(()); } })>
            <div class="stack">
                <p class="section-sub">"The customer loses access to paid features across all platforms at once: customer info shows no entitlements and purchases credit no in-app currency. Their purchases are still recorded, and webhooks keep arriving."</p>
                <div class="field">
                    <label for="block-id">"App user ID"</label>
                    <input id="block-id" class="input mono" autocomplete="off" maxlength="100" prop:value=move || id.get() on:input=move |event| { id.set(event_target_value(&event)); error.set(None); } />
                    <span class="hint">"Any of the customer's app user IDs blocks the whole customer. It does not need to exist yet."</span>
                    {move || error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                </div>
                <div class="field">
                    <label for="block-note">"Note (optional)"</label>
                    <input id="block-note" class="input" maxlength="500" prop:value=move || note.get() on:input=move |event| note.set(event_target_value(&event)) />
                    <span class="hint">"Why, for your team. Only collaborators see it."</span>
                </div>
            </div>
        </Dialog>
    }
}
