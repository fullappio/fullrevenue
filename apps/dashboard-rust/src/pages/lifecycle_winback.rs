//! Lifecycle / Win-back, ported from the list in
//! `apps/dashboard/src/pages/lifecycle/Winback.tsx`. The campaign editor is a later block.

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate, use_params_map};
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{EmptyState, Tag};
use crate::fmt;
use crate::pages::lifecycle_lib::{campaign_status, money, WinbackCampaign};
use crate::pages::shell::Shell;

#[component]
pub fn WinbackListPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let campaign = read.get("campaign_id");
            drop(read);
            let pathname = use_location().pathname.get_untracked();
            let is_new = pathname.ends_with("/new");
            if campaign.is_some() || is_new {
                view! { <WinbackEditorFallback project_id=project is_new=is_new /> }.into_any()
            } else {
                view! { <WinbackList project_id=project /> }.into_any()
            }
        }}
    }
}

#[component]
fn WinbackList(project_id: String) -> impl IntoView {
    let campaigns = RwSignal::new(None::<Vec<WinbackCampaign>>);
    let error = RwSignal::new(None::<String>);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            match crate::api::get::<crate::pages::catalog::Page<WinbackCampaign>>(&format!(
                "/v2/projects/{project}/winback_campaigns"
            ))
            .await
            {
                Ok(page) => campaigns.set(Some(page.items)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let navigate = use_navigate();
    let project_for_shell = project_id.clone();
    let project_for_new = project_id.clone();
    let project_for_rows = project_id.clone();
    view! {
        <Shell title="Win-back" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div><h1>"Win-back campaigns"<span class="beta">"BETA"</span></h1><p>"Bring churned subscribers back by emailing them an offer."</p></div>
                    {move || campaigns.get().map(|rows| (!rows.is_empty()).then(|| view! {
                        <div class="actions"><a class="btn btn-dark" href=format!("/projects/{project_for_new}/lifecycle/winback/new")><Icon name="plus" />"Create campaign"</a></div>
                    }))}
                </div>
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert" style="align-items: center"><span style="flex: 1">"Campaigns could not be loaded: "{message}</span></div>
                })}
                {move || (campaigns.get().is_none() && error.get().is_none()).then(|| view! {
                    <div class="panel pb" aria-busy="true"><span class="sk line"></span></div>
                })}
                {move || campaigns.get().map(|rows| {
                    if rows.is_empty() {
                        return view! {
                            <EmptyState
                                title="Create your first win-back campaign"
                                text="Start re-engaging churned subscribers and recovering revenue. FullRevenue emails each customer once per campaign, with an unsubscribe link, and counts who comes back."
                                action=view! { <a class="btn btn-dark" href=format!("/projects/{project_for_rows}/lifecycle/winback/new")><Icon name="plus" />"Create campaign"</a> }.into_any()
                            />
                        }.into_any();
                    }
                    let navigate = navigate.clone();
                    view! {
                        <div class="panel tbl">
                            <table>
                                <thead><tr><th>"Campaign"</th><th>"Status"</th><th class="amt">"Sent"</th><th class="amt">"Opened"</th><th class="amt">"Clicked"</th><th class="amt">"Reactivated"</th><th class="amt">"Revenue"</th></tr></thead>
                                <tbody>
                                    {rows.into_iter().map(|campaign| {
                                        let path = format!("/projects/{project_for_rows}/lifecycle/winback/{}", crate::fmt::encode_uri_component(&campaign.id));
                                        let navigate = navigate.clone();
                                        let path_click = path.clone();
                                        let (label, tone) = campaign_status(&campaign.status);
                                        let stats = campaign.stats.clone().unwrap_or_default();
                                        view! {
                                            <tr class="row" tabindex="0" on:click=move |_| navigate(&path_click, Default::default())>
                                                <td><a href=format!("/projects/{project_for_rows}/lifecycle/winback/{}", crate::fmt::encode_uri_component(&campaign.id)) style="font-weight: 600">{campaign.name.clone()}</a><span class="cellsub">"Churned "{campaign.audience.churned_min_days}"–"{campaign.audience.churned_max_days}" days ago · "{format!("{:02}", campaign.send_hour_utc as i64)}":00 UTC"</span></td>
                                                <td><Tag tone=tone>{label}</Tag></td>
                                                <td class="amt">{fmt::int(stats.sent)}</td>
                                                <td class="amt">{if campaign.track_opens { fmt::int(stats.opened) } else { "—".to_string() }}</td>
                                                <td class="amt">{fmt::int(stats.clicked)}</td>
                                                <td class="amt">{fmt::int(stats.reactivated)}</td>
                                                <td class="amt">{money(Some(stats.reactivated_revenue_in_usd))}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

#[component]
fn WinbackEditorFallback(project_id: String, is_new: bool) -> impl IntoView {
    let project_for_shell = project_id.clone();
    view! {
        <Shell title=if is_new { "New campaign" } else { "Win-back campaign" } project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div><h1>{if is_new { "New win-back campaign" } else { "Win-back campaign" }}<span class="beta">"BETA"</span></h1><p>"Bring churned subscribers back by emailing them an offer."</p></div>
                </div>
                <div class="empty">
                    <h3>"The campaign editor is a later block"</h3>
                    <p>"The campaign list is ready. Editing the audience, email and schedule comes next."</p>
                    <a class="btn btn-line" href=format!("/projects/{project_id}/lifecycle/winback")>"Back to campaigns"</a>
                </div>
            </div>
        </Shell>
    }
}
