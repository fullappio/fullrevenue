//! Scheduled data exports (/projects/:id/integrations/exports), ported from
//! `apps/dashboard/src/pages/setup/Exports.tsx`: the list, the create/edit form with the column
//! picker, the export page with Run now / Check bucket / pause / delete and the run history.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::exports_lib::{
    self, bytes_label, dest_label, schedule_text, secret_field, where_text, DataExport,
    ExportColumn, ExportRun, ExportTableColumns,
};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::settings_bits::StatusLine;
use crate::pages::settings_ui::{ConfirmDialog, Switch};
use crate::pages::setup_ui::{Check, KeyValue};
use crate::pages::shell::Shell;

fn crumbs(project_id: &str, last: Option<&str>) -> AnyView {
    let project = project_id.to_string();
    let last = last.map(str::to_string);
    view! {
        <>
            <a href=format!("/projects/{project}/integrations")>"Integrations"</a>
            <span>"/"</span>
            {match last {
                Some(last) => view! {
                    <>
                        <a href=format!("/projects/{project}/integrations/exports")>"Data exports"</a>
                        <span>"/"</span>
                        <b>{last}</b>
                    </>
                }.into_any(),
                None => view! { <b>"Data exports"</b> }.into_any(),
            }}
        </>
    }
    .into_any()
}

#[component]
pub fn ExportsListPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <ExportsList project_id=Signal::derive(project) /> }
}

#[component]
fn ExportsList(project_id: Signal<String>) -> impl IntoView {
    let exports = RwSignal::new(None::<Vec<DataExport>>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        spawn_local(async move {
            match exports_lib::exports(&project).await {
                Ok(items) => exports.set(Some(items)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let project_for_add = project_for_shell.clone();
    let project_for_head = project_for_add.clone();
    let project_for_empty = project_for_add.clone();
    let project_for_nav = project_for_shell.clone();
    let crumb_view = crumbs(&project_for_crumbs, None);
    view! {
        <Shell title="Data exports" project_id=project_for_shell crumbs=crumb_view>
            <div class="page">
                {move || {
                    let has_rows = exports.get().map(|items| !items.is_empty()).unwrap_or(false);
                    view! {
                        <div class="head">
                            <div>
                                <h1>"Scheduled data exports"</h1>
                                <p>"CSV or Parquet files of your transactions, customers, subscriptions, events and paywall events, in your own bucket or inbox every few hours, day or week."</p>
                            </div>
                            {has_rows.then(|| {
                                let project = project_for_head.clone();
                                view! { <div class="actions"><a class="btn btn-dark" href=format!("/projects/{project}/integrations/exports/new")><Icon name="plus" />"New export"</a></div> }
                            })}
                        </div>
                    }
                }}
                {move || (exports.get().is_none() && error.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading exports…"</div>
                })}
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert">{message}</div>
                })}
                {move || exports.get().filter(|items| items.is_empty()).map(|_| view! {
                    <div class="empty">
                        <h3>"No data exports yet"</h3>
                        <p>"Send files to Amazon S3, Cloudflare R2, Google Cloud Storage or Azure Blob Storage, or get download links by email. The transaction columns match RevenueCat's export, so warehouse queries keep working."</p>
                        {let project = project_for_empty.clone(); view! {
                            <a class="btn btn-dark" href=format!("/projects/{project}/integrations/exports/new")><Icon name="plus" />"New export"</a>
                        }}
                    </div>
                })}
                {move || exports.get().filter(|items| !items.is_empty()).map(|items| {
                    let project = project_for_nav.clone();
                    view! {
                        <div class="panel tbl">
                            <table>
                                <thead><tr><th>"Name"</th><th>"Destination"</th><th>"Tables"</th><th>"Schedule"</th><th>"Last run"</th><th>"Status"</th></tr></thead>
                                <tbody>{items.into_iter().map(|export| {
                                    let project = project.clone();
                                    let id = export.id.clone();
                                    let href = format!("/projects/{project}/integrations/exports/{id}");
                                    let go_click = { let href = href.clone(); move || { if let Some(window) = web_sys::window() { let _ = window.location().set_href(&href); } } };
                                    let go_key = { let href = href.clone(); move || { if let Some(window) = web_sys::window() { let _ = window.location().set_href(&href); } } };
                                    let destination = dest_label(&export.destination);
                                    let sub = if export.destination == "email" {
                                        export.config.recipients.clone().unwrap_or_default().join(", ")
                                    } else {
                                        format!("{}{}", export.config.bucket.clone().unwrap_or_default(), export.config.prefix.clone().map(|prefix| format!("/{prefix}")).unwrap_or_default())
                                    };
                                    let status = if !export.enabled {
                                        view! { <StatusLine tone="idle">"Paused"</StatusLine> }.into_any()
                                    } else if export.consecutive_failures > 0.0 {
                                        view! { <StatusLine tone="bad">"Failing"</StatusLine> }.into_any()
                                    } else {
                                        view! { <StatusLine tone="ok">"Next "{fmt::date_time(export.next_run_at.unwrap_or(0.0))}</StatusLine> }.into_any()
                                    };
                                    view! {
                                        <tr class="row" tabindex="0" on:click=move |_| go_click() on:keydown=move |event: web_sys::KeyboardEvent| { if event.key() == "Enter" { go_key(); } }>
                                            <td><b>{export.name.clone()}</b></td>
                                            <td>{destination}<span class="cellsub mono">{sub}</span></td>
                                            <td class="mono">{export.tables.join(", ")}</td>
                                            <td>{schedule_text(&export)}<span class="cellsub">{export.format.to_uppercase()}" · "{if export.mode == "incremental" { "new and changed" } else { "full" }}</span></td>
                                            <td>{fmt::ago(export.last_run_at.unwrap_or(0.0), js_sys::Date::now())}</td>
                                            <td>{status}</td>
                                        </tr>
                                    }
                                }).collect_view()}</tbody>
                            </table>
                        </div>
                    }
                })}
            </div>
        </Shell>
    }
}

#[component]
pub fn ExportNewPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <ExportNew project_id=Signal::derive(project) /> }
}

#[component]
fn ExportNew(project_id: Signal<String>) -> impl IntoView {
    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let crumb_view = crumbs(&project_for_crumbs, Some("New"));
    view! {
        <Shell title="New data export" project_id=project_for_shell.clone() crumbs=crumb_view>
            <div class="page narrow">
                <PageHead title="New data export" sub="FullRevenue writes the files with the credentials you give it, which never leave the server." />
                <ExportForm project_id=project_for_shell.clone() current=None on_saved=None />
            </div>
        </Shell>
    }
}

#[component]
pub fn ExportDetailPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let export_id = move || params.read().get("export_id").unwrap_or_default();
    view! {
        <ExportDetail
            project_id=Signal::derive(project)
            export_id=Signal::derive(export_id)
        />
    }
}

#[component]
fn ExportDetail(project_id: Signal<String>, export_id: Signal<String>) -> impl IntoView {
    let job = RwSignal::new(None::<DataExport>);
    let job_error = RwSignal::new(None::<String>);
    let runs = RwSignal::new(None::<Vec<ExportRun>>);
    let runs_error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let editing = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let busy = RwSignal::new(None::<String>);
    let check = RwSignal::new(None::<exports_lib::ExportCheck>);

    let project_for_job = project_id;
    let export_for_job = export_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_job.get();
        let id = export_for_job.get();
        if project.is_empty() || id.is_empty() {
            return;
        }
        let job_project = project.clone();
        let job_id = id.clone();
        spawn_local(async move {
            match exports_lib::export(&job_project, &job_id).await {
                Ok(answer) => {
                    job_error.set(None);
                    job.set(Some(answer));
                }
                Err(failure) => job_error.set(Some(failure.message)),
            }
        });
        spawn_local(async move {
            match exports_lib::runs(&project, &id).await {
                Ok(items) => {
                    runs_error.set(None);
                    runs.set(Some(items));
                }
                Err(failure) => runs_error.set(Some(failure.message)),
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let project_for_actions = project_for_shell.clone();
    let crumb_view = {
        let project = project_for_crumbs;
        let name = move || {
            job.get()
                .map(|job| job.name)
                .unwrap_or_else(|| "Export".to_string())
        };
        view! {
            <>
                <a href=format!("/projects/{project}/integrations")>"Integrations"</a>
                <span>"/"</span>
                <a href=format!("/projects/{project}/integrations/exports")>"Data exports"</a>
                <span>"/"</span>
                <b>{name}</b>
            </>
        }
        .into_any()
    };

    let project_for_run = project_id;
    let export_for_run = export_id;
    let run_now = Callback::new(move |full: bool| {
        if busy.get_untracked().is_some() {
            return;
        }
        busy.set(Some("run".to_string()));
        let project = project_for_run.get_untracked();
        let id = export_for_run.get_untracked();
        spawn_local(async move {
            let body = if full {
                serde_json::json!({ "mode": "full" })
            } else {
                serde_json::json!({})
            };
            let _ = api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/integrations/exports/{id}/actions/run"),
                &body,
            )
            .await;
            busy.set(None);
            reload.update(|value| *value += 1);
        });
    });
    let project_for_check = project_id;
    let export_for_check = export_id;
    let check_bucket = Callback::new(move |()| {
        if busy.get_untracked().is_some() {
            return;
        }
        busy.set(Some("check".to_string()));
        let project = project_for_check.get_untracked();
        let id = export_for_check.get_untracked();
        spawn_local(async move {
            match exports_lib::check(&project, &id).await {
                Ok(answer) => check.set(Some(answer)),
                Err(failure) => check.set(Some(exports_lib::ExportCheck {
                    ok: false,
                    message: failure.message,
                })),
            }
            busy.set(None);
        });
    });
    let project_for_enabled = project_id;
    let export_for_enabled = export_id;
    let set_enabled = Callback::new(move |enabled: bool| {
        let project = project_for_enabled.get_untracked();
        let id = export_for_enabled.get_untracked();
        spawn_local(async move {
            let _ = api::post::<DataExport, _>(
                &format!("/v2/projects/{project}/integrations/exports/{id}"),
                &serde_json::json!({ "enabled": enabled }),
            )
            .await;
            reload.update(|value| *value += 1);
        });
    });
    let project_for_delete = project_id;
    let export_for_delete = export_id;
    let delete = Callback::new(move |()| {
        let project = project_for_delete.get_untracked();
        let id = export_for_delete.get_untracked();
        spawn_local(async move {
            let _ = api::delete::<serde_json::Value>(&format!(
                "/v2/projects/{project}/integrations/exports/{id}"
            ))
            .await;
            if let Some(window) = web_sys::window() {
                let _ = window
                    .location()
                    .set_href(&format!("/projects/{project}/integrations/exports"));
            }
        });
        deleting.set(false);
    });
    let project_for_refresh = project_id;
    let _ = project_for_actions;
    view! {
        <Shell title="Data export" project_id=project_for_shell crumbs=crumb_view>
            <div class="page narrow">
                {move || job.get().is_none().then(|| {
                    job_error.get().map(|message| view! {
                        <div class="empty">
                            <h3>"This export does not exist"</h3>
                            <a class="btn btn-line" href=format!("/projects/{}/integrations/exports", project_for_refresh.get())>"Back to exports"</a>
                            <span class="sr">{message}</span>
                        </div>
                    })
                })}
                {move || job.get().is_none().then(|| job_error.get().is_none().then(|| view! {
                    <div class="panel pb subtle">"Loading…"</div>
                }))}
                {move || job.get().map(|export| {
                    if editing.get() {
                        return view! {
                            <>
                                <div class="head"><div><h1>{format!("Edit {}", export.name)}</h1></div></div>
                                <ExportForm
                                    project_id=project_for_refresh.get()
                                    current=Some(export)
                                    on_saved=Some(Callback::new(move |_| {
                                        editing.set(false);
                                        reload.update(|value| *value += 1);
                                    }))
                                />
                            </>
                        }.into_any();
                    }
                    let export_for_actions = export.clone();
                    let export_for_rows = export.clone();
                    let check_label = if export.destination == "azure" { "Check container" } else { "Check bucket" };
                    let actions = view! {
                        <div class="actions">
                            <button type="button" class="btn btn-dark" disabled=move || busy.get().as_deref() == Some("run") on:click=move |_| run_now.run(false)><Icon name="send" />{move || if busy.get().as_deref() == Some("run") { "Queuing…" } else { "Run now" }}</button>
                            {(export_for_actions.destination != "email").then(|| view! {
                                <button type="button" class="btn btn-line" disabled=move || busy.get().as_deref() == Some("check") on:click=move |_| check_bucket.run(())>{move || if busy.get().as_deref() == Some("check") { "Checking…" } else { check_label }}</button>
                            })}
                            <button type="button" class="btn btn-line" on:click=move |_| editing.set(true)><Icon name="edit" />"Edit"</button>
                            <Menu label="More actions".to_string() items=vec![
                                MenuItem::action("Run a full export now", "refresh", Callback::new(move |_| run_now.run(true))),
                                MenuItem::separator(),
                                MenuItem { danger: true, ..MenuItem::action("Delete export", "trash", Callback::new(move |_| deleting.set(true))) },
                            ] />
                        </div>
                    }.into_any();
                    let rows = vec![
                        ("Exports".to_string(), view! {
                            <span class="hrow"><Switch checked=Signal::derive(move || export_for_rows.enabled) label=if export_for_rows.enabled { "On".to_string() } else { "Paused".to_string() } on_click=set_enabled /></span>
                        }.into_any()),
                        ("Destination".to_string(), view! { {dest_label(&export_for_rows.destination)} }.into_any()),
                        ("Tables".to_string(), view! { <span class="mono">{export_for_rows.tables.join(", ")}</span> }.into_any()),
                        ("Columns".to_string(), view! {
                            <span>{export_for_rows.tables.iter().map(|table| {
                                let chosen = export_for_rows.columns.get(table).map(Vec::len).unwrap_or(0);
                                format!("{table}: {}", if chosen > 0 { format!("{chosen} chosen") } else { "all".to_string() })
                            }).collect::<Vec<_>>().join(" · ")}</span>
                        }.into_any()),
                        ("Format".to_string(), view! {
                            {if export_for_rows.format == "csv" {
                                format!("CSV{}{} · {}", if export_for_rows.compression == "gzip" { ", gzip" } else { "" }, if export_for_rows.split_files { ", split every 10,000 rows" } else { ", one file per table" }, if export_for_rows.mode == "incremental" { "new and changed rows" } else { "every row, every time" })
                            } else {
                                format!("Parquet, split every 10,000 rows · {}", if export_for_rows.mode == "incremental" { "new and changed rows" } else { "every row, every time" })
                            }}
                        }.into_any()),
                        ("Schedule".to_string(), view! {
                            {format!("{} · next {}", schedule_text(&export_for_rows), fmt::date_time(export_for_rows.next_run_at.unwrap_or(0.0)))}
                        }.into_any()),
                        ("Environment".to_string(), view! {
                            {match export_for_rows.environment.as_deref() {
                                Some("production") => "Production".to_string(),
                                Some("sandbox") => "Sandbox".to_string(),
                                _ => "Production and sandbox".to_string(),
                            }}
                        }.into_any()),
                    ];
                    view! {
                        <>
                            <div class="head">
                                <div>
                                    <h1>{export.name.clone()}</h1>
                                    <p><span class="mono">{where_text(&export)}</span></p>
                                </div>
                                {actions}
                            </div>
                            {move || check.get().map(|check| view! {
                                <div class=if check.ok { "banner ok" } else { "banner err" } role="status">{check.message}</div>
                            })}
                            {export.last_error.clone().map(|error| view! {
                                <div class="banner err" role="alert">"The last run failed: "{error}</div>
                            })}
                            <KeyValue rows=rows />
                            <section class="panel">
                                <div class="ph"><b>"Runs"</b><button type="button" class="ib" aria-label="Refresh runs" on:click=move |_| reload.update(|value| *value += 1)><Icon name="refresh" /></button></div>
                                {move || runs.get().filter(|items| items.is_empty()).map(|_| view! {
                                    <div class="pb section-sub">"No runs yet. Click Run now, or wait for the schedule."</div>
                                })}
                                {move || runs_error.get().map(|message| view! {
                                    <div class="pb"><div class="banner err" role="alert">{message}</div></div>
                                })}
                                {move || runs.get().filter(|items| !items.is_empty()).map(|items| view! {
                                    <div class="tbl">
                                        <table>
                                            <thead><tr><th>"Started"</th><th>"Status"</th><th>"Mode"</th><th>"Rows"</th><th>"Size"</th><th>"Files"</th></tr></thead>
                                            <tbody>{items.into_iter().map(|run| {
                                                let when = run.started_at.unwrap_or(run.created_at);
                                                let trigger = if run.trigger == "manual" { "Run now" } else { "Scheduled" };
                                                let mode = if run.mode == "full" || run.window_start.is_none() { "Full" } else { "Incremental" };
                                                let tone = exports_lib::run_tone(&run.status);
                                                let error = run.error.clone().map(|error| {
                                                    let retry = run.next_attempt_at.map(|at| format!(" Retry {}.", fmt::date_time(at))).unwrap_or_default();
                                                    format!("{error}{retry}")
                                                });
                                                view! {
                                                    <tr>
                                                        <td title=fmt::date_time(when)>{fmt::date_time(when)}<span class="cellsub">{trigger}</span></td>
                                                        <td><Tag tone=tone>{run.status.clone()}</Tag>{error.map(|error| view! { <span class="cellsub">{error}</span> })}</td>
                                                        <td>{mode}</td>
                                                        <td class="num">{fmt::int(run.rows)}</td>
                                                        <td class="num">{bytes_label(run.bytes)}</td>
                                                        <td>{run.files.iter().map(|file| view! {
                                                            <span class="cellsub mono">{file.key.clone()}" · "{fmt::int(file.rows)}" rows"</span>
                                                        }).collect_view()}</td>
                                                    </tr>
                                                }
                                            }).collect_view()}</tbody>
                                        </table>
                                    </div>
                                })}
                            </section>
                            {deleting.get().then(|| view! {
                                <ConfirmDialog
                                    title=format!("Delete {}?", export.name)
                                    confirm_label="Delete export".to_string()
                                    danger=true
                                    on_confirm=delete
                                    on_close=Callback::new(move |_| deleting.set(false))
                                >
                                    <p>"FullRevenue stops writing files and deletes the saved credentials and the run history. Files already in the bucket stay there."</p>
                                </ConfirmDialog>
                            })}
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

#[component]
fn ColumnPicker(
    table: String,
    all: Vec<ExportColumn>,
    chosen: Option<Vec<String>>,
    on_change: Callback<Option<Vec<String>>>,
) -> impl IntoView {
    let custom = RwSignal::new(chosen.is_some());
    let selected = RwSignal::new(
        chosen
            .unwrap_or_default()
            .into_iter()
            .collect::<std::collections::HashSet<_>>(),
    );
    let names = all
        .iter()
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    let total = all.len();
    let table_for_summary = table.clone();
    let table_for_label = table.clone();
    let all_for_check = names.clone();
    let all_for_grid = all.clone();
    view! {
        <details class="cols-pick">
            <summary>
                <span class="mono">{table_for_summary}</span>
                " columns: "
                {move || if custom.get() { format!("{} of {}", selected.get().len(), total) } else { format!("all {total}") }}
            </summary>
            <div class="stack tight" style="padding-top: 8px">
                <Check
                    checked=!custom.get_untracked()
                    label=format!("Every column of {table_for_label}")
                    hint="Columns FullRevenue adds later are included too."
                    on_change=Callback::new(move |value: bool| {
                        if value {
                            custom.set(false);
                            on_change.run(None);
                        } else {
                            custom.set(true);
                            on_change.run(Some(all_for_check.clone()));
                        }
                    })
                />
                {move || custom.get().then(|| {
                    let current = selected.get();
                    view! {
                        <div class="col-grid" role="group" aria-label=format!("{table} columns") style="display: grid; grid-template-columns: repeat(auto-fill, minmax(230px, 1fr)); gap: 4px">
                            {all_for_grid.iter().map(|column| {
                                let name = column.name.clone();
                                let checked = current.contains(&name);
                                let name_for_change = name.clone();
                                let all = names.clone();
                                view! {
                                    <label class="check">
                                        <input type="checkbox" prop:checked=checked on:change=move |event| {
                                            let value = event_target_checked(&event);
                                            selected.update(|selected| {
                                                if value { selected.insert(name_for_change.clone()); } else { selected.remove(&name_for_change); }
                                            });
                                            let current = selected.get_untracked();
                                            on_change.run(Some(all.iter().filter(|name| current.contains(*name)).cloned().collect()));
                                        } />
                                        <span><b><span class="mono">{name.clone()}</span></b><small>{column.kind.clone()}</small></span>
                                    </label>
                                }
                            }).collect_view()}
                        </div>
                    }
                })}
                {move || (custom.get() && selected.get().is_empty()).then(|| view! {
                    <span class="form-err" role="alert">"Pick at least one column."</span>
                })}
            </div>
        </details>
    }
}

fn field_error(error: RwSignal<Option<(Option<String>, String)>>, key: &str) -> Option<String> {
    error
        .get()
        .filter(|(parameter, _)| parameter.as_deref() == Some(key))
        .map(|(_, message)| message)
}

#[component]
fn ExportForm(
    project_id: String,
    current: Option<DataExport>,
    on_saved: Option<Callback<()>>,
) -> impl IntoView {
    let startup = current.clone();
    let name = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.name.clone())
            .unwrap_or_default(),
    );
    let dest = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.destination.clone())
            .unwrap_or_else(|| "s3".to_string()),
    );
    let cfg = RwSignal::new({
        let mut map = HashMap::new();
        if let Some(export) = current.as_ref() {
            for (key, value) in [
                ("bucket", export.config.bucket.clone()),
                ("prefix", export.config.prefix.clone()),
                ("region", export.config.region.clone()),
                ("endpoint", export.config.endpoint.clone()),
                ("account_id", export.config.account_id.clone()),
                ("access_key_id", export.config.access_key_id.clone()),
                ("subject_prefix", export.config.subject_prefix.clone()),
            ] {
                if let Some(value) = value {
                    map.insert(key.to_string(), value);
                }
            }
        }
        map
    });
    let secret = RwSignal::new(String::new());
    let format = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.format.clone())
            .unwrap_or_else(|| "csv".to_string()),
    );
    let gzip = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.compression != "none")
            .unwrap_or(true),
    );
    let split = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.split_files)
            .unwrap_or(false),
    );
    let schedule = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.schedule.clone())
            .unwrap_or_else(|| "daily".to_string()),
    );
    let hour = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.hour_utc)
            .unwrap_or(3.0),
    );
    let weekday = RwSignal::new(
        current
            .as_ref()
            .and_then(|export| export.weekday)
            .unwrap_or(1.0),
    );
    let mode = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.mode.clone())
            .unwrap_or_else(|| "incremental".to_string()),
    );
    let tables = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.tables.clone())
            .unwrap_or_else(|| vec!["transactions".to_string()]),
    );
    let columns = RwSignal::new(
        current
            .as_ref()
            .map(|export| export.columns.clone())
            .unwrap_or_default(),
    );
    let interval = RwSignal::new(
        current
            .as_ref()
            .and_then(|export| export.interval_hours)
            .unwrap_or(6.0),
    );
    let cred_type = RwSignal::new(
        current
            .as_ref()
            .and_then(|export| export.config.credential_type.clone())
            .unwrap_or_else(|| "service_account".to_string()),
    );
    let recipients = RwSignal::new(
        current
            .as_ref()
            .and_then(|export| export.config.recipients.clone())
            .unwrap_or_default()
            .join(", "),
    );
    let environment = RwSignal::new(
        current
            .as_ref()
            .and_then(|export| export.environment.clone())
            .filter(|env| env != "both")
            .unwrap_or_else(|| "both".to_string()),
    );
    let error = RwSignal::new(None::<(Option<String>, String)>);
    let busy = RwSignal::new(false);
    let catalog = RwSignal::new(None::<Vec<ExportTableColumns>>);
    let project_for_columns = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_columns.clone();
        spawn_local(async move {
            if let Ok(items) = exports_lib::columns(&project).await {
                catalog.set(Some(items));
            }
        });
    });

    let general_error = move || {
        error.get().and_then(|(parameter, message)| {
            let known = parameter
                .as_deref()
                .map(|parameter| {
                    parameter.starts_with("config.")
                        || parameter.starts_with("credentials.")
                        || parameter.starts_with("columns.")
                        || parameter == "tables"
                })
                .unwrap_or(false);
            (!known).then_some(message)
        })
    };
    let set_cfg = Callback::new(move |(key, value): (String, String)| {
        cfg.update(|cfg| {
            cfg.insert(key, value);
        });
    });
    let submit = {
        let project = project_id.clone();
        let startup = startup.clone();
        std::rc::Rc::new(move || {
            if busy.get_untracked() {
                return;
            }
            let selected_tables = tables.get_untracked();
            if selected_tables.is_empty() {
                error.set(Some((
                    Some("tables".to_string()),
                    "Pick at least one table.".to_string(),
                )));
                return;
            }
            let columns_now = columns.get_untracked();
            if let Some(empty) = selected_tables.iter().find(|table| {
                columns_now
                    .get(*table)
                    .map(|columns| columns.is_empty())
                    .unwrap_or(false)
            }) {
                error.set(Some((
                    Some(format!("columns.{empty}")),
                    format!("Pick at least one column of {empty}."),
                )));
                return;
            }
            let destination = dest.get_untracked();
            let config_keys: &[&str] = match destination.as_str() {
                "email" => &["prefix", "subject_prefix"],
                "azure" => &["bucket", "prefix"],
                "gcs" if cred_type.get_untracked() != "hmac" => &["bucket", "prefix"],
                "gcs" => &["bucket", "prefix", "access_key_id"],
                "r2" => &["bucket", "prefix", "account_id", "access_key_id"],
                _ => &["bucket", "prefix", "region", "endpoint", "access_key_id"],
            };
            let cfg_now = cfg.get_untracked();
            let mut config = serde_json::Map::new();
            for key in config_keys {
                let value = cfg_now
                    .get(*key)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty());
                config.insert(
                    (*key).to_string(),
                    value
                        .map(serde_json::Value::String)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
            if destination == "gcs" {
                config.insert(
                    "credential_type".to_string(),
                    serde_json::json!(cred_type.get_untracked()),
                );
            }
            if destination == "email" {
                let list = recipients
                    .get_untracked()
                    .split(|character: char| {
                        character.is_whitespace() || character == ',' || character == ';'
                    })
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                config.insert("recipients".to_string(), serde_json::json!(list));
            }
            let mut body = serde_json::Map::new();
            let name_now = name.get_untracked();
            let name_now = name_now.trim();
            if !name_now.is_empty() {
                body.insert("name".to_string(), serde_json::json!(name_now));
            } else {
                body.insert(
                    "name".to_string(),
                    serde_json::json!(format!("{} export", dest_label(&destination))),
                );
            }
            body.insert("destination".to_string(), serde_json::json!(destination));
            body.insert("config".to_string(), serde_json::Value::Object(config));
            let format_now = format.get_untracked();
            body.insert("format".to_string(), serde_json::json!(format_now));
            body.insert(
                "compression".to_string(),
                serde_json::json!(if gzip.get_untracked() { "gzip" } else { "none" }),
            );
            body.insert(
                "split_files".to_string(),
                serde_json::json!(format_now == "csv" && split.get_untracked()),
            );
            let schedule_now = schedule.get_untracked();
            body.insert("schedule".to_string(), serde_json::json!(schedule_now));
            body.insert(
                "hour_utc".to_string(),
                serde_json::json!(hour.get_untracked() as i64),
            );
            body.insert(
                "weekday".to_string(),
                if schedule_now == "weekly" {
                    serde_json::json!(weekday.get_untracked() as i64)
                } else {
                    serde_json::Value::Null
                },
            );
            body.insert(
                "interval_hours".to_string(),
                if schedule_now == "interval" {
                    serde_json::json!(interval.get_untracked() as i64)
                } else {
                    serde_json::Value::Null
                },
            );
            body.insert("mode".to_string(), serde_json::json!(mode.get_untracked()));
            body.insert("tables".to_string(), serde_json::json!(selected_tables));
            let columns_json = columns_now
                .iter()
                .filter(|(table, _)| tables.get_untracked().contains(table))
                .map(|(table, columns)| (table.clone(), serde_json::json!(columns)))
                .collect::<serde_json::Map<_, _>>();
            body.insert(
                "columns".to_string(),
                serde_json::Value::Object(columns_json),
            );
            body.insert(
                "environment".to_string(),
                if environment.get_untracked() == "both" {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(environment.get_untracked())
                },
            );
            let secret_key = secret_field(&destination, Some(&cred_type.get_untracked()));
            let secret_now = secret.get_untracked();
            if let Some(secret_key) = secret_key.filter(|_| !secret_now.trim().is_empty()) {
                body.insert(
                    "credentials".to_string(),
                    serde_json::json!({ secret_key: secret_now.trim() }),
                );
            }
            busy.set(true);
            error.set(None);
            let project = project.clone();
            let path = match &startup {
                Some(export) => {
                    format!("/v2/projects/{project}/integrations/exports/{}", export.id)
                }
                None => format!("/v2/projects/{project}/integrations/exports"),
            };
            spawn_local(async move {
                match api::post::<DataExport, _>(&path, &serde_json::Value::Object(body)).await {
                    Ok(saved) => {
                        if let Some(on_saved) = on_saved {
                            on_saved.run(());
                        } else {
                            let path =
                                format!("/projects/{project}/integrations/exports/{}", saved.id);
                            if let Some(window) = web_sys::window() {
                                let _ = window.location().set_href(&path);
                            }
                        }
                    }
                    Err(failure) => {
                        let parameter = failure
                            .body
                            .get("param")
                            .and_then(|param| param.as_str())
                            .map(str::to_string);
                        error.set(Some((parameter, failure.message)));
                        busy.set(false);
                    }
                }
            });
        })
    };
    let submit_form = submit.clone();
    let project_for_cancel = project_id.clone();
    let cancel_href = match &current {
        Some(export) => format!(
            "/projects/{project_for_cancel}/integrations/exports/{}",
            export.id
        ),
        None => format!("/projects/{project_for_cancel}/integrations/exports"),
    };
    let current_for_secret = current.clone();
    let editing = current.is_some();
    let destination_for_placeholder = dest;
    view! {
        <form class="stack" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); submit_form(); } novalidate aria-label="Data export settings">
            <section class="panel">
                <div class="ph"><b>"Destination"</b><a class="link" href="https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/integrations.md#scheduled-data-exports" target="_blank" rel="noreferrer">"Setup guide →"</a></div>
                <div class="pb stack">
                    <div class="field">
                        <label for="x-name">"Name"</label>
                        <input id="x-name" class="input" placeholder=move || format!("{} export", dest_label(&destination_for_placeholder.get())) prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                    </div>
                    <div class="field">
                        <span class="flabel">"Storage"</span>
                        <select id="x-dest" aria-label="Storage" class="select" prop:value=move || dest.get() on:change=move |event| dest.set(event_target_value(&event))>
                            {exports_lib::DEST_LABELS.iter().map(|(id, label)| view! {
                                <option value=*id>{*label}</option>
                            }).collect_view()}
                        </select>
                    </div>
                    {move || if dest.get() == "email" {
                        view! {
                            <>
                                <div class="field">
                                    <label for="x-recipients">"Recipients"</label>
                                    <input id="x-recipients" class="input mono" placeholder="you@example.com" prop:value=move || recipients.get() on:input=move |event| recipients.set(event_target_value(&event)) />
                                    <span class="hint">"Up to 25 members of this project, separated by commas. Each gets a download link per file; links and files last 7 days."</span>
                                    {field_error(error, "config.recipients").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                </div>
                                <div class="field">
                                    <label for="x-subject">"Subject prefix"</label>
                                    <input id="x-subject" class="input" maxlength="200" placeholder="[Finance]" prop:value=move || cfg.get().get("subject_prefix").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("subject_prefix".to_string(), event_target_value(&event))) />
                                    <span class="hint">"Optional text at the start of the email subject, up to 200 characters."</span>
                                </div>
                            </>
                        }.into_any()
                    } else {
                        view! {
                            <>
                                <div class="field">
                                    <label for="x-bucket">{if dest.get() == "azure" { "Container" } else { "Bucket" }}</label>
                                    <input id="x-bucket" class="input mono" placeholder="acme-revenue-exports" prop:value=move || cfg.get().get("bucket").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("bucket".to_string(), event_target_value(&event))) />
                                    {field_error(error, "config.bucket").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                </div>
                                <div class="field">
                                    <label for="x-prefix">"Path prefix"</label>
                                    <input id="x-prefix" class="input mono" placeholder="fullrevenue" prop:value=move || cfg.get().get("prefix").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("prefix".to_string(), event_target_value(&event))) />
                                    <span class="hint">"Optional folder inside the "{if dest.get() == "azure" { "container" } else { "bucket" }}". Files go to <prefix>/<date>/<table>_<time>.csv.gz."</span>
                                </div>
                            </>
                        }.into_any()
                    }}
                    {move || (dest.get() == "gcs").then(|| view! {
                        <div class="field">
                            <span class="flabel">"Credential type"</span>
                            <Segmented label="Credential type".to_string() value=Signal::derive(move || cred_type.get()) options=vec![("service_account".to_string(),"Service account JSON".to_string()),("hmac".to_string(),"HMAC key".to_string())] on_change=Callback::new(move |value| cred_type.set(value)) />
                        </div>
                    })}
                    {move || (dest.get() == "s3").then(|| {
                        view! {
                        <>
                            <div class="field">
                                <label for="x-region">"Region"</label>
                                <input id="x-region" class="input mono" placeholder="us-east-1" prop:value=move || cfg.get().get("region").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("region".to_string(), event_target_value(&event))) />
                            </div>
                            <div class="field">
                                <label for="x-endpoint">"Endpoint"</label>
                                <input id="x-endpoint" class="input mono" placeholder="https://s3.example.com" prop:value=move || cfg.get().get("endpoint").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("endpoint".to_string(), event_target_value(&event))) />
                                <span class="hint">"Only for S3-compatible storage such as MinIO. Leave empty for Amazon S3."</span>
                                {field_error(error, "config.endpoint").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                        </>
                        }
                    })}
                    {move || (dest.get() == "r2").then(|| {
                        view! {
                        <div class="field">
                            <label for="x-account">"Cloudflare account ID"</label>
                            <input id="x-account" class="input mono" placeholder="32-character account ID" prop:value=move || cfg.get().get("account_id").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("account_id".to_string(), event_target_value(&event))) />
                            {field_error(error, "config.account_id").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                        </div>
                        }
                    })}
                    {move || {
                        let destination = dest.get();
                        let kind = cred_type.get();
                        let key = secret_field(&destination, Some(&kind));
                        (key == Some("secret_access_key")).then(|| {
                            view! {
                            <div class="field">
                                <label for="x-akid">"Access key ID"</label>
                                <input id="x-akid" class="input mono" prop:value=move || cfg.get().get("access_key_id").cloned().unwrap_or_default() on:input=move |event| set_cfg.run(("access_key_id".to_string(), event_target_value(&event))) />
                                {field_error(error, "config.access_key_id").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                            }
                        })
                    }}
                    {move || {
                        let destination = dest.get();
                        let kind = cred_type.get();
                        let Some(key) = secret_field(&destination, Some(&kind)) else {
                            return ().into_any();
                        };
                        let saved = current_for_secret.as_ref().and_then(|export| {
                            let current_key = secret_field(&export.destination, export.config.credential_type.as_deref())?;
                            (current_key == key).then(|| export.credentials.get(key)).flatten().cloned()
                        });
                        let label = if key == "service_account_json" { "Service account key (JSON)" } else if key == "connection_string" { "Connection string" } else if destination == "gcs" { "HMAC secret" } else { "Secret access key" };
                        let hint = if let Some(saved) = saved.clone().filter(|saved| saved.configured) {
                            format!("Saved: {}. Leave empty to keep it.", saved.hint.clone().unwrap_or_default())
                        } else if destination == "azure" {
                            "The storage account's connection string, with an account key or a shared access signature that can write to the container.".to_string()
                        } else if destination == "gcs" {
                            "Needs Storage Object Creator and Storage Legacy Bucket Reader on the bucket.".to_string()
                        } else {
                            "Needs s3:PutObject on the bucket's objects and s3:ListBucket on the bucket.".to_string()
                        };
                        let placeholder = if saved.as_ref().map(|saved| saved.configured).unwrap_or(false) {
                            "Unchanged".to_string()
                        } else if key == "connection_string" {
                            "DefaultEndpointsProtocol=https;AccountName=…;AccountKey=…;EndpointSuffix=core.windows.net".to_string()
                        } else if key == "service_account_json" {
                            "{ \"type\": \"service_account\", … }".to_string()
                        } else {
                            String::new()
                        };
                        view! {
                            <div class="field">
                                <label for="x-secret">{label}</label>
                                {if key == "service_account_json" || key == "connection_string" {
                                    view! {
                                        <textarea id="x-secret" class="input mono" rows=if key == "connection_string" { "3" } else { "4" } placeholder=placeholder prop:value=move || secret.get() on:input=move |event| secret.set(event_target_value(&event))></textarea>
                                    }.into_any()
                                } else {
                                    view! {
                                        <input id="x-secret" class="input mono" type="password" autocomplete="off" placeholder=placeholder prop:value=move || secret.get() on:input=move |event| secret.set(event_target_value(&event)) />
                                    }.into_any()
                                }}
                                <span class="hint">{hint}</span>
                                {field_error(error, &format!("credentials.{key}")).map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                        }.into_any()
                    }}
                </div>
            </section>
            <section class="panel">
                <div class="ph"><b>"What and when"</b></div>
                <div class="pb stack">
                    <fieldset class="stack tight" style="border: 0; padding: 0; margin: 0">
                        <legend class="flabel">"Tables"</legend>
                        {move || {
                            let selected = tables.get();
                            exports_lib::TABLES.iter().map(|(table, text)| {
                                let table_name = table.to_string();
                                let checked = selected.contains(&table_name);
                                let table_for_toggle = table_name.clone();
                                view! {
                                    <label class="check">
                                        <input type="checkbox" prop:checked=checked on:change=move |event| {
                                            let value = event_target_checked(&event);
                                            tables.update(|tables| {
                                                if value {
                                                    if !tables.contains(&table_for_toggle) { tables.push(table_for_toggle.clone()); }
                                                } else {
                                                    tables.retain(|table| table != &table_for_toggle);
                                                }
                                            });
                                        } />
                                        <span><b><span class="mono">{table_name.clone()}</span></b><small>{*text}</small></span>
                                    </label>
                                }
                            }).collect_view()
                        }}
                        {field_error(error, "tables").map(|message| view! { <span class="form-err" role="alert">{message}</span> })}
                    </fieldset>
                    {move || (!tables.get().is_empty()).then(|| {
                        let selected = tables.get();
                        let catalog_now = catalog.get().unwrap_or_default();
                        view! {
                            <div class="field">
                                <span class="flabel">"Columns"</span>
                                {catalog_now.into_iter().filter(|table| selected.contains(&table.table)).map(|table| {
                                    let table_name = table.table.clone();
                                    let chosen = columns.get_untracked().get(&table.table).cloned();
                                    view! {
                                        <ColumnPicker
                                            table=table_name.clone()
                                            all=table.columns
                                            chosen=chosen
                                            on_change=Callback::new(move |value: Option<Vec<String>>| {
                                                columns.update(|columns| {
                                                    match value {
                                                        Some(value) => { columns.insert(table_name.clone(), value); },
                                                        None => { columns.remove(&table_name); },
                                                    }
                                                });
                                            })
                                        />
                                    }
                                }).collect_view()}
                                {error.get().filter(|(parameter, _)| parameter.as_deref().map(|parameter| parameter.starts_with("columns.")).unwrap_or(false)).map(|(_, message)| view! { <span class="form-err" role="alert">{message}</span> })}
                            </div>
                        }
                    })}
                    <div class="field">
                        <span class="flabel">"Format"</span>
                        <Segmented label="Format".to_string() value=Signal::derive(move || format.get()) options=vec![("csv".to_string(),"CSV".to_string()),("parquet".to_string(),"Parquet".to_string())] on_change=Callback::new(move |value| format.set(value)) />
                    </div>
                    {move || (format.get() == "csv").then(|| view! {
                        <Check checked=gzip.get_untracked() label="Compress with gzip (.csv.gz)".to_string() on_change=Callback::new(move |value| gzip.set(value)) />
                    })}
                    {move || (format.get() == "csv").then(|| view! {
                        <Check checked=split.get_untracked() label="Split into files of 10,000 rows".to_string() hint="Off: one file per table, however big. Parquet is always split." on_change=Callback::new(move |value| split.set(value)) />
                    })}
                    <div class="field">
                        <span class="flabel">"Schedule"</span>
                        <Segmented label="Schedule".to_string() value=Signal::derive(move || schedule.get()) options=vec![("interval".to_string(),"Every few hours".to_string()),("daily".to_string(),"Daily".to_string()),("weekly".to_string(),"Weekly".to_string())] on_change=Callback::new(move |value| schedule.set(value)) />
                    </div>
                    <div class="cols">
                        {move || (schedule.get() == "interval").then(|| view! {
                            <div class="field">
                                <label for="x-interval">"Every"</label>
                                <select id="x-interval" class="select" prop:value=move || (interval.get() as i64).to_string() on:change=move |event| interval.set(event_target_value(&event).parse().unwrap_or(6.0))>
                                    {exports_lib::INTERVALS.iter().map(|n| view! {
                                        <option value=(*n as i64).to_string()>{format!("{} hours", *n as i64)}</option>
                                    }).collect_view()}
                                </select>
                            </div>
                        })}
                        {move || (schedule.get() == "weekly").then(|| view! {
                            <div class="field">
                                <label for="x-day">"Day"</label>
                                <select id="x-day" class="select" prop:value=move || (weekday.get() as i64).to_string() on:change=move |event| weekday.set(event_target_value(&event).parse().unwrap_or(1.0))>
                                    {exports_lib::DAYS.iter().enumerate().map(|(index, day)| view! {
                                        <option value=index.to_string()>{*day}</option>
                                    }).collect_view()}
                                </select>
                            </div>
                        })}
                        <div class="field">
                            <label for="x-hour">{if schedule.get() == "interval" { "Starting at (UTC)" } else { "Time (UTC)" }}</label>
                            <select id="x-hour" class="select" prop:value=move || (hour.get() as i64).to_string() on:change=move |event| hour.set(event_target_value(&event).parse().unwrap_or(3.0))>
                                {(0..24).map(|n| view! {
                                    <option value=n.to_string()>{format!("{n:02}:00")}</option>
                                }).collect_view()}
                            </select>
                        </div>
                    </div>
                    <div class="field">
                        <span class="flabel">"Rows"</span>
                        <Segmented label="Rows".to_string() value=Signal::derive(move || mode.get()) options=vec![("incremental".to_string(),"New and changed only".to_string()),("full".to_string(),"Everything, every time".to_string())] on_change=Callback::new(move |value| mode.set(value)) />
                        <span class="hint">"The first export of each table is always complete."</span>
                    </div>
                    <div class="field">
                        <span class="flabel">"Environment"</span>
                        <Segmented label="Environment".to_string() value=Signal::derive(move || environment.get()) options=vec![("both".to_string(),"Both".to_string()),("production".to_string(),"Production".to_string()),("sandbox".to_string(),"Sandbox".to_string())] on_change=Callback::new(move |value| environment.set(value)) />
                    </div>
                </div>
            </section>
            {move || general_error().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            <div class="hrow">
                <button type="submit" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Saving…".to_string() } else if editing { "Save changes".to_string() } else { "Create export".to_string() }}</button>
                {if editing {
                    view! { <button type="button" class="btn btn-line" on:click=move |_| { if let Some(on_saved) = on_saved { on_saved.run(()); } }>"Cancel"</button> }.into_any()
                } else {
                    view! { <a class="btn btn-line" href=cancel_href.clone()>"Cancel"</a> }.into_any()
                }}
            </div>
        </form>
    }
}
