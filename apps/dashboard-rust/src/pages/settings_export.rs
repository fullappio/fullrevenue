//! Export and move tab, ported from `apps/dashboard/src/pages/settings/ExportMove.tsx`:
//! `GET/POST …/exports` with the archive list, and `GET …/move` with the destination form for
//! moving the project to Cloud or another server.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Field, Tag};
use crate::fmt;
use crate::pages::catalog::Page;
use crate::pages::settings_bits::CodeBlock;
use crate::pages::settings_lib::base;
use crate::session::Session;

const CLOUD_API: &str = "https://up.vocostar.com";

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Export {
    #[serde(default)]
    id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    include_secrets: bool,
    #[serde(default)]
    rows: f64,
    #[serde(default)]
    bytes: f64,
    #[serde(default)]
    tables_done: i64,
    #[serde(default)]
    tables_total: i64,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    created_at: f64,
    #[serde(default)]
    download_url: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct MoveState {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    moved_to_url: Option<String>,
}

fn size(bytes: f64) -> String {
    if bytes < 1024.0 {
        format!("{bytes:.0} B")
    } else if bytes < 1_048_576.0 {
        format!("{:.0} KB", bytes / 1024.0)
    } else {
        format!("{:.1} MB", bytes / 1_048_576.0)
    }
}

#[component]
pub fn ExportMoveTab(project_id: String) -> impl IntoView {
    let session = expect_context::<Session>();
    let exports = RwSignal::new(Vec::<Export>::new());
    let move_state = RwSignal::new(None::<MoveState>);
    let move_error = RwSignal::new(None::<String>);
    let secrets = RwSignal::new(false);
    let pass = RwSignal::new(String::new());
    let pass2 = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let export_error = RwSignal::new(None::<String>);
    let destination = RwSignal::new(
        if session
            .me
            .get()
            .and_then(|me| me.account)
            .map(|account| account.edition == "cloud")
            .unwrap_or(false)
        {
            "other"
        } else {
            "cloud"
        }
        .to_string(),
    );
    let server_url = RwSignal::new(String::new());
    let token = RwSignal::new(String::new());
    let disclosure = RwSignal::new(false);
    let reload_exports = RwSignal::new(0_u32);

    let project_for_exports = project_id.clone();
    Effect::new(move |_| {
        let _ = reload_exports.get();
        let path = project_for_exports.clone();
        spawn_local(async move {
            if let Ok(page) = api::get::<Page<Export>>(&format!("{}/exports", base(&path))).await {
                exports.set(page.items);
            }
        });
    });
    let project_for_move = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_move.clone();
        spawn_local(async move {
            match api::get::<MoveState>(&format!("{}/move", base(&path))).await {
                Ok(answer) => move_state.set(Some(answer)),
                Err(failure) => move_error.set(Some(failure.message)),
            }
        });
    });

    let project_for_start = project_id.clone();
    let start = move |_| {
        if busy.get_untracked() {
            return;
        }
        let include = secrets.get_untracked();
        if include && pass.get_untracked().len() < 12 {
            export_error.set(Some(
                "Use a passphrase of at least 12 characters.".to_string(),
            ));
            return;
        }
        if include && pass.get_untracked() != pass2.get_untracked() {
            export_error.set(Some("The two passphrases differ.".to_string()));
            return;
        }
        busy.set(true);
        export_error.set(None);
        let path = project_for_start.clone();
        let body = if include {
            serde_json::json!({ "include_secrets": true, "passphrase": pass.get_untracked() })
        } else {
            serde_json::json!({})
        };
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(&format!("{}/exports", base(&path)), &body)
                .await
            {
                Ok(_) => {
                    pass.set(String::new());
                    pass2.set(String::new());
                    reload_exports.update(|value| *value += 1);
                }
                Err(failure) => export_error.set(Some(failure.message)),
            }
            busy.set(false);
        });
    };

    let self_origin = web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .unwrap_or_default();
    let target = move || {
        if destination.get() == "cloud" {
            CLOUD_API.to_string()
        } else {
            server_url.get()
        }
    };
    let cli = Memo::new(move |_| {
        let target = target();
        format!("fullrevenue-cli move --from {self_origin} --to {target} --dry-run\nfullrevenue-cli move --from {self_origin} --to {target}\nfullrevenue-cli move --from {self_origin} --to {target} --finish")
    });
    view! {
        <div class="stack">
            <section class="panel" aria-labelledby="export-h">
                <div class="ph"><b id="export-h">"Export project"</b></div>
                <div class="pb stack">
                    <p class="section-sub">"Everything this project owns, in one archive you can read: apps, catalog, customers, aliases and attributes, subscriptions, transactions, events, webhooks and integrations, paywalls and their images, targeting and experiments, lifecycle settings, in-app currencies and the audit log. One JSON Lines file per table plus a manifest with row counts and checksums. Kept for 7 days."</p>
                    <label class="check">
                        <input type="checkbox" prop:checked=move || secrets.get() on:change=move |event| secrets.set(event_target_checked(&event)) />
                        <span><b>"Include secrets, encrypted with a passphrase"</b><small>"Store keys, webhook signing secrets and integration keys. Without them the archive holds everything else."</small></span>
                    </label>
                    {move || secrets.get().then(|| view! {
                        <div class="hrow" style="flex-wrap: wrap;">
                            <Field label="Passphrase" html_for="export-pass" hint="At least 12 characters. Nobody can read the secrets without it, not even FullRevenue.">
                                <input id="export-pass" class="input" type="password" autocomplete="new-password" prop:value=move || pass.get() on:input=move |event| pass.set(event_target_value(&event)) />
                            </Field>
                            <Field label="Passphrase again" html_for="export-pass2">
                                <input id="export-pass2" class="input" type="password" autocomplete="new-password" prop:value=move || pass2.get() on:input=move |event| pass2.set(event_target_value(&event)) />
                            </Field>
                        </div>
                    })}
                    {move || export_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                    <div class="hrow">
                        <button type="button" class="btn btn-dark" disabled=move || busy.get() || exports.get().iter().any(|export| export.status == "queued" || export.status == "running") on:click=start>
                            {move || if busy.get() || exports.get().iter().any(|export| export.status == "queued" || export.status == "running") { "Exporting…" } else { "Export project" }}
                        </button>
                    </div>
                </div>
                {move || (!exports.get().is_empty()).then(|| {
                    let rows = exports.get().into_iter().map(|export| {
                        let status = match export.status.as_str() {
                            "succeeded" => view! { <Tag tone="up">"Ready"</Tag> }.into_any(),
                            "failed" => view! { <Tag tone="down">"Failed"</Tag> }.into_any(),
                            "expired" => view! { <Tag>"Expired"</Tag> }.into_any(),
                            _ => view! { <span class="mono" role="status">{format!("Table {} of {}", (export.tables_done + 1).min(export.tables_total), export.tables_total)}</span> }.into_any(),
                        };
                        view! {
                            <tr data-export=export.id.clone()>
                                <td>{fmt::date_time(export.created_at)}</td>
                                <td>{status}{export.error.clone().map(|error| view! { <div class="subtle">{error}</div> })}</td>
                                <td class="num mono">{if export.status == "succeeded" { fmt::int(export.rows) } else { "—".to_string() }}</td>
                                <td class="num mono hide-sm">{if export.status == "succeeded" { size(export.bytes) } else { "—".to_string() }}</td>
                                <td class="hide-sm">{if export.include_secrets { "Encrypted" } else { "Left out" }}</td>
                                <td class="actions-cell">{export.download_url.map(|url| view! { <a class="btn btn-line" href=url download>"Download"</a> })}</td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <div class="tbl">
                            <table>
                                <thead><tr><th>"Started"</th><th>"Status"</th><th class="num">"Rows"</th><th class="num hide-sm">"Size"</th><th class="hide-sm">"Secrets"</th><th aria-label="Download" /></tr></thead>
                                <tbody>{rows}</tbody>
                            </table>
                        </div>
                    }
                })}
            </section>
            {move || move_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            {move || match move_state.get() {
                None => view! { <div class="panel pb subtle">"Loading…"</div> }.into_any(),
                Some(state) => view! {
                    <section class="panel" aria-labelledby="move-h">
                        <div class="ph"><b id="move-h">"Move this project"</b></div>
                        <div class="pb stack">
                            <p class="section-sub">"Copy this project to another FullRevenue server with its ids, SDK keys, secret API keys and webhook signing secrets, so your apps and webhooks keep working. Nothing changes here until you finish; then this server forwards every SDK call, REST call and store notification to the new one."</p>
                            {if state.state.as_deref() == Some("forwarded") {
                                view! { <div class="banner ok" role="status">"This project moved to "<b>{state.moved_to_url.clone().unwrap_or_default()}</b>". Requests that still arrive here are forwarded there."</div> }.into_any()
                            } else {
                                view! {
                                    <>
                                        <div role="radiogroup" aria-label="Destination" class="stack">
                                            <label class="check">
                                                <input type="radio" name="dest" checked=move || destination.get() == "cloud" on:change=move |_| destination.set("cloud".to_string()) />
                                                <span><b>"FullRevenue Cloud"</b><small>"https://up.vocostar.com: hosted for you. Building and testing are free; Pro is $0 until your apps make $10,000 a month."</small></span>
                                            </label>
                                            <label class="check">
                                                <input type="radio" name="dest" checked=move || destination.get() == "other" on:change=move |_| destination.set("other".to_string()) />
                                                <span><b>"Another FullRevenue server"</b><small>"Another self-hosted FullRevenue."</small></span>
                                            </label>
                                        </div>
                                        {move || (destination.get() == "other").then(|| view! {
                                            <Field label="Server URL" html_for="move-url" hint="The address your apps would use as the SDK proxy URL, e.g. https://fullrevenue.example.com.">
                                                <input id="move-url" class="input mono" placeholder="https://fullrevenue.example.com" prop:value=move || server_url.get() on:input=move |event| server_url.set(event_target_value(&event)) />
                                            </Field>
                                        })}
                                        <div class="field">
                                            <label for="move-token">"Import token"</label>
                                            <input id="move-token" class="input mono" autocomplete="off" type="password" prop:value=move || token.get() on:input=move |event| token.set(event_target_value(&event)) />
                                            <span class="hint">"On the destination, sign in and open "<b>"Receive a project"</b>" to create one. It starts with fri_ and lasts 24 hours. "<a href="https://up.vocostar.com/signup" target="_blank" rel="noreferrer">"Create a Cloud account"</a>"."</span>
                                        </div>
                                        <div class="hrow">
                                            <button type="button" class="btn btn-line">"Check"</button>
                                            <button type="button" class="btn btn-dark">"Copy data"</button>
                                        </div>
                                    </>
                                }.into_any()
                            }}
                            <section class="disc">
                                <button type="button" class="disc-h" aria-expanded=move || disclosure.get().to_string() aria-controls="move-cli" on:click=move |_| disclosure.update(|open| *open = !*open)>
                                    <Icon name="chev" class="i chev" />
                                    <span><b>"Prefer the command line?"</b><small>"It runs on your machine, so it also works when a server is behind a firewall."</small></span>
                                </button>
                                {move || disclosure.get().then(|| view! {
                                    <div id="move-cli" class="disc-b">
                                        <CodeBlock label="Move with the CLI".to_string() code=cli.get() />
                                    </div>
                                })}
                            </section>
                            <p class="section-sub">"Moving a project to this server instead? "<a href="/projects/receive">"Receive a project"</a>"."</p>
                        </div>
                    </section>
                }.into_any(),
            }}
        </div>
    }
}
