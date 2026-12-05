//! Ads Rewards, ported from `apps/dashboard/src/pages/ads/Rewards.tsx`: the AdMob callback URL and
//! SDK snippets, the ordered reward rules, and the verification ledger. The rule editor and test
//! reward dialog are later blocks; toggling, ordering and deleting rules are wired.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::Tag;
use crate::fmt;
use crate::pages::ads_lib::{
    reward_text, rule_grant_text, AdMobConnection, RewardRule, RewardVerification,
};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::settings_bits::{CodeBlock, CopyField};
use crate::pages::settings_ui::Switch;
use crate::pages::setup_lib::{self, App};
use crate::pages::shell::Shell;

const GUIDE: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/ads.md#rewarded-ads";
const SWIFT: &str = "// After the rewarded ad loads\nlet token = Purchases.shared.generateRewardVerificationToken(impressionId: impressionId)\nlet options = ServerSideVerificationOptions()\noptions.userIdentifier = token.appUserID\noptions.customRewardString = token.customData\nrewardedAd.serverSideVerificationOptions = options\n\n// When the ad's reward callback fires\nlet result = await Purchases.shared.pollRewardVerification(clientTransactionID: token.clientTransactionID)";
const KOTLIN: &str = "// After the rewarded ad loads\nval token = Purchases.sharedInstance.generateRewardVerificationToken(impressionId)\nrewardedAd.setServerSideVerificationOptions(\n    ServerSideVerificationOptions.Builder()\n        .setUserId(token.appUserID)\n        .setCustomData(token.customData)\n        .build()\n)\n\n// When the ad's reward callback fires (in a coroutine)\nval result = Purchases.sharedInstance.awaitPollRewardVerification(token.clientTransactionId)";

#[component]
pub fn RewardsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Rewards project_id=id /> }
        }}
    }
}

#[component]
fn Rewards(project_id: String) -> impl IntoView {
    let admob = RwSignal::new(None::<AdMobConnection>);
    let rules = RwSignal::new(Vec::<RewardRule>::new());
    let rules_loaded = RwSignal::new(false);
    let apps = RwSignal::new(Vec::<App>::new());
    let rules_reload = RwSignal::new(0_u32);
    let status = RwSignal::new("all".to_string());
    let ledger = RwSignal::new(Vec::<RewardVerification>::new());
    let ledger_loaded = RwSignal::new(false);
    let language = RwSignal::new("swift".to_string());
    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) =
                crate::api::get::<AdMobConnection>(&format!("/v2/projects/{project}/ads/admob"))
                    .await
            {
                admob.set(Some(answer));
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = setup_lib::apps(&project).await {
                apps.set(items);
            }
        });
    });
    let project_for_rules = project_id.clone();
    Effect::new(move |_| {
        let _ = rules_reload.get();
        let project = project_for_rules.clone();
        rules_loaded.set(false);
        spawn_local(async move {
            if let Ok(page) = crate::api::get::<crate::pages::catalog::Page<RewardRule>>(&format!(
                "/v2/projects/{project}/ads/reward_rules"
            ))
            .await
            {
                let mut items = page.items;
                items.sort_by(|a, b| {
                    a.position
                        .partial_cmp(&b.position)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                rules.set(items);
                rules_loaded.set(true);
            }
        });
    });
    let project_for_ledger = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_ledger.clone();
        let current = status.get();
        ledger_loaded.set(false);
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{project}/ads/reward_verifications?limit=25{}",
                if current == "all" {
                    String::new()
                } else {
                    format!("&status={current}")
                }
            );
            if let Ok(page) =
                crate::api::get::<crate::pages::catalog::Page<RewardVerification>>(&path).await
            {
                ledger.set(page.items);
                ledger_loaded.set(true);
            }
        });
    });
    let project_for_toggle = project_id.clone();
    let project_for_move = project_id.clone();
    let project_for_delete = project_id.clone();
    let project_for_rules_view = project_id.clone();
    let project_for_rewards = project_id.clone();
    view! {
        <Shell title="Rewards" project_id=project_for_shell crumbs=view! {
            <>
                <a href=format!("/projects/{project_for_crumbs}/ads")>"Ads"</a>
                <span>"/"</span>
                <b>"Rewards"</b>
            </>
        }.into_any()>
            <div class="page">
                <div class="head">
                    <div><h1>"Rewards"</h1><p>"Rewarded ads verified on the server: the ad network tells FullRevenue, the reward rule grants currency or access, and your app only asks whether it went through."</p></div>
                    <div class="actions"><button type="button" class="btn btn-line"><Icon name="send" />"Send a test reward"</button></div>
                </div>
                <section class="panel">
                    <div class="ph"><b>"Server-side verification"</b><span class="link"><a class="link" href=GUIDE target="_blank" rel="noreferrer">"Setup guide →"</a></span></div>
                    <div class="pb"><div class="stack">
                        <ol class="steps"><li>"In AdMob, open each rewarded ad unit, turn on "<b>"Server-side verification"</b>" and paste this callback URL. AdMob signs every callback; FullRevenue checks the signature with Google's published keys and accepts only your ad units: "<a class="link" href=format!("/projects/{project_for_rewards}/integrations/admob")>"connect AdMob"</a>", or name the ad unit on a reward rule."</li></ol>
                        {move || admob.get().map(|admob| view! { <CopyField value=admob.ssv_callback_url.clone() label="AdMob callback URL".to_string() /> }.into_any()).unwrap_or_else(|| view! { <span class="sk line"></span> }.into_any())}
                        <ol class="steps" start="2"><li>"In your app, pass the SDK's reward verification token to the ad's server-side verification options, then poll when the reward callback fires."</li></ol>
                        <div class="hrow"><Segmented label="Language".to_string() value=Signal::derive(move || language.get()) options=vec![("swift".to_string(),"Swift".to_string()),("kotlin".to_string(),"Kotlin".to_string())] on_change=Callback::new(move |value| language.set(value)) /></div>
                        <CodeBlock label=if language.get() == "swift" { "Swift".to_string() } else { "Kotlin".to_string() } code=if language.get() == "swift" { SWIFT.to_string() } else { KOTLIN.to_string() } />
                    </div></div>
                </section>
                <section class="panel">
                    <div class="ph wrap"><b>"Reward rules"</b><button type="button" class="btn btn-dark"><Icon name="plus" />"New rule"</button></div>
                    <div class="pb section-sub" style="padding-bottom: 0">"Checked from top to bottom; the first rule that matches a verified reward decides what the customer gets. No match: the reward is verified with nothing granted."</div>
                    {move || (rules_loaded.get() && rules.get().is_empty()).then(|| view! {
                        <div class="empty" style="border: 0"><h3>"No reward rules yet"</h3><p>"Add a rule to grant in-app currency or a day of access when an ad network verifies a reward."</p><button type="button" class="btn btn-dark">"Add your first rule"</button></div>
                    })}
                    {move || (!rules.get().is_empty()).then(|| view! {
                        <ol class="rule-list" aria-label="Reward rules in priority order">
                            {rules.get().into_iter().enumerate().map(|(index, rule)| {
                                let name = rule.name.clone();
                                let app_name = rule.app_id.clone().and_then(|id| apps.get().into_iter().find(|app| app.id == id).map(|app| app.name));
                                let conditions = [(app_name.clone()), rule.ad_unit_id.clone().map(|unit| format!("ad unit {unit}")), rule.reward_item.clone().map(|item| format!("reward item \"{item}\""))].into_iter().flatten().collect::<Vec<_>>();
                                let grant = format!("Grants {}{}", rule_grant_text(&rule), if conditions.is_empty() { " · every rewarded ad".to_string() } else { format!(" · when {}", conditions.join(", ")) });
                                let id_toggle = rule.id.clone();
                                let id_delete = rule.id.clone();
                                let project_toggle = project_for_toggle.clone();
                                let project_move_up = project_for_move.clone();
                                let project_move_down = project_for_move.clone();
                                let rules_up = rules.get();
                                let rules_down = rules.get();
                                let project_delete = project_for_delete.clone();
                                view! {
                                    <li class=if rule.enabled { "" } else { "off" }>
                                        <span class="pos mono">{index + 1}</span>
                                        <div class="rule-main"><b>{name.clone()}</b><span class="sub">{grant}</span></div>
                                        <Switch label=if rule.enabled { "On" } else { "Off" }.to_string() checked=Signal::derive({ let enabled = rule.enabled; move || enabled }) on_click=Callback::new(move |value| {
                                            let project = project_toggle.clone();
                                            let id = id_toggle.clone();
                                            spawn_local(async move {
                                                let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/ads/reward_rules/{}", crate::fmt::encode_uri_component(&id)), &serde_json::json!({ "enabled": value })).await;
                                                rules_reload.update(|value| *value += 1);
                                            });
                                        }) />
                                        <button type="button" class="ib" aria-label=format!("Move {name} up") disabled=index == 0 on:click=move |_| {
                                            let mut list = rules_up.clone();
                                            if index > 0 { list.swap(index, index - 1); }
                                            let ids = list.iter().map(|rule| rule.id.clone()).collect::<Vec<_>>();
                                            let project = project_move_up.clone();
                                            spawn_local(async move {
                                                let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/ads/reward_rules/actions/reorder"), &serde_json::json!({ "rule_ids": ids })).await;
                                                rules_reload.update(|value| *value += 1);
                                            });
                                        }><Icon name="up" /></button>
                                        <button type="button" class="ib" aria-label=format!("Move {name} down") disabled=index + 1 == rules.get().len() on:click=move |_| {
                                            let mut list = rules_down.clone();
                                            if index + 1 < list.len() { list.swap(index, index + 1); }
                                            let ids = list.iter().map(|rule| rule.id.clone()).collect::<Vec<_>>();
                                            let project = project_move_down.clone();
                                            spawn_local(async move {
                                                let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/ads/reward_rules/actions/reorder"), &serde_json::json!({ "rule_ids": ids })).await;
                                                rules_reload.update(|value| *value += 1);
                                            });
                                        }><Icon name="down" /></button>
                                        <button type="button" class="ib" aria-label=format!("Edit {name}")><Icon name="edit" /></button>
                                        <button type="button" class="ib" aria-label=format!("Delete {name}") on:click=move |_| {
                                            let project = project_delete.clone();
                                            let id = id_delete.clone();
                                            spawn_local(async move {
                                                let _ = crate::api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/ads/reward_rules/{}", crate::fmt::encode_uri_component(&id))).await;
                                                rules_reload.update(|value| *value += 1);
                                            });
                                        }><Icon name="trash" /></button>
                                    </li>
                                }
                            }).collect_view()}
                        </ol>
                    })}
                </section>
                <section class="panel">
                    <div class="ph wrap"><b>"Ledger"</b><Segmented label="Verification status".to_string() value=Signal::derive(move || status.get()) options=vec![("all".to_string(),"All".to_string()),("verified".to_string(),"Verified".to_string()),("failed".to_string(),"Failed".to_string())] on_change=Callback::new(move |value| status.set(value)) /></div>
                    {move || (ledger_loaded.get() && ledger.get().is_empty()).then(|| view! { <div class="pb section-sub">"No verified rewards yet. They appear here seconds after AdMob calls the callback URL, or after a test reward."</div> })}
                    {move || (!ledger.get().is_empty()).then(|| view! {
                        <div class="tbl"><table><thead><tr><th>"Customer"</th><th>"Network and ad unit"</th><th>"Reward"</th><th>"Status"</th><th>"Granted"</th><th>"When"</th></tr></thead><tbody>
                            {ledger.get().into_iter().map(|verification| {
                                let tone = if verification.status == "verified" { "up" } else if verification.status == "failed" { "down" } else { "info" };
                                let network_label = if verification.network == "admob" { "AdMob".to_string() } else if verification.network == "test" { "Test".to_string() } else { verification.network.clone() };
                                view! {
                                    <tr attr:data-id=verification.id.clone()>
                                        <td class="w2"><a class="mono" href=format!("/projects/{project_for_rules_view}/customers/{}", crate::fmt::encode_uri_component(&verification.app_user_id))>{verification.app_user_id.clone()}</a>{verification.is_sandbox.then(|| view! { <span class="soon" style="margin-left: 6px">"SANDBOX"</span> })}</td>
                                        <td class="w2">{network_label}<span class="cellsub mono" title=format!("Transaction {}", verification.network_transaction_id)>{verification.ad_unit_id.clone().unwrap_or_else(|| "No ad unit".to_string())}</span></td>
                                        <td class="mono">{verification.reward_item.clone().map(|item| format!("{} {}", verification.reward_amount.map(fmt::int).unwrap_or_default(), item).trim().to_string()).unwrap_or_else(|| verification.reward_amount.map(fmt::int).unwrap_or_else(|| "—".to_string()))}</td>
                                        <td class="w2"><Tag tone=tone>{verification.status.clone()}</Tag>{verification.failure_message.clone().map(|message| view! { <span class="cellsub">{message}</span> })}</td>
                                        <td class="w2">{if verification.rewards.is_empty() { view! { <span class="subtle">"Nothing"</span> }.into_any() } else { verification.rewards.iter().map(reward_text).collect::<Vec<_>>().join(", ").into_any() }}</td>
                                        <td title=fmt::date_time(verification.created_at)>{fmt::ago(verification.created_at, js_sys::Date::now())}</td>
                                    </tr>
                                }
                            }).collect_view()}
                        </tbody></table></div>
                    })}
                </section>
            </div>
        </Shell>
    }
}
