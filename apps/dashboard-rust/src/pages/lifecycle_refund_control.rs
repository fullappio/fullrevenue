//! Lifecycle / Refund Control, ported from
//! `apps/dashboard/src/pages/lifecycle/RefundControl.tsx`: the 28-day cards, the four policy
//! templates, the ordered policies with their conditions, the default policy, consent and the
//! recent requests. Editing conditions is a later block.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{PageHead, Tag};
use crate::fmt;
use crate::pages::lifecycle_lib::{
    money, pct, preference_label, RefundControl, RefundRequest, RefundStats, PREFERENCES,
};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::setup_ui::Check;
use crate::pages::shell::Shell;

const TEMPLATES: &[(&str, &str, &str, &str)] = &[
    ("first_purchase_date", "First purchase date", "Set refund policies based on how long someone has been a customer.", "hourglass"),
    ("platform", "Platform", "Set policies based on the platform where the purchase was made.", "apps"),
    ("recent_renewal", "Recent renewal", "Set policies for customers who renewed or converted from a free trial in the last 24 hours.", "refresh"),
    ("custom", "Create your own", "Build a custom policy using any customer condition.", "edit"),
];

const FIELDS: &[(&str, &str)] = &[
    ("country", "Country"),
    ("platform", "Platform"),
    ("customerId", "App user ID"),
    ("appVersion", "App version"),
    ("sdkVersion", "SDK version"),
    ("locale", "Locale"),
    ("status", "Subscription status"),
    ("activeEntitlements", "Active entitlements"),
    ("hasActiveEntitlement", "Has an active entitlement"),
    ("totalSpent", "Total spent (USD)"),
    ("firstSeenAt", "First seen"),
    ("lastSeenAt", "Last seen"),
    ("firstPurchaseAt", "First purchase"),
    ("lastRenewalAt", "Last renewal"),
    ("latestProduct", "Latest product"),
    ("latestStore", "Latest store"),
    ("isCurrentlyTrialing", "In a trial"),
    ("hasMadeSandboxPurchase", "Made a sandbox purchase"),
    ("hasMadeNonSubscriptionPurchase", "Made a one-time purchase"),
    ("email", "Email"),
    ("mediaSource", "Media source"),
    ("campaign", "Campaign"),
    ("adGroup", "Ad group"),
    ("keyword", "Keyword"),
    ("ad", "Ad"),
    ("creative", "Creative"),
    ("custom", "Custom attribute…"),
];

const OPERATORS: &[(&str, &str)] = &[
    ("is", "is"),
    ("isNot", "is not"),
    ("isAnyOf", "is any of"),
    ("isNotAnyOf", "is none of"),
    ("contains", "contains"),
    ("greaterThan", "greater than"),
    ("lessThan", "less than"),
    ("within", "within the last"),
    ("before", "before"),
    ("after", "after"),
    ("isEmpty", "is empty"),
    ("isNotEmpty", "is set"),
];

#[component]
pub fn RefundControlPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <RefundControlPageInner project_id=id /> }
        }}
    }
}

#[component]
fn RefundControlPageInner(project_id: String) -> impl IntoView {
    let control = RwSignal::new(None::<RefundControl>);
    let stats = RwSignal::new(None::<RefundStats>);
    let requests = RwSignal::new(None::<Vec<RefundRequest>>);
    let amount_side = RwSignal::new("declined".to_string());
    let count_side = RwSignal::new("declined".to_string());
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) =
                crate::api::get::<RefundControl>(&format!("/v2/projects/{project}/refund_control"))
                    .await
            {
                control.set(Some(answer));
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = crate::api::get::<RefundStats>(&format!(
                "/v2/projects/{project}/refund_control/stats?days=28&environment=production"
            ))
            .await
            {
                stats.set(Some(answer));
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(page) = crate::api::get::<crate::pages::catalog::Page<RefundRequest>>(
                &format!("/v2/projects/{project}/refund_requests?limit=20"),
            )
            .await
            {
                requests.set(Some(page.items));
            }
        });
    });
    let project_for_shell = project_id.clone();
    view! {
        <Shell title="Refund Control" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Refund Control" sub="Set policies for how FullRevenue answers Apple refund requests and records Google Play chargebacks. Pick a default answer, then tailor it for specific groups of customers." />
                <section class="kpis n3" aria-label="Refunds in the last 28 days">
                    <div class="kpi">
                        <div class="lab">"Refund rate"</div>
                        {move || match stats.get() { Some(stats) => view! { <div class="v">{pct(stats.refund_rate)}</div> }.into_any(), None => view! { <span class="sk num"></span> }.into_any() }}
                        <div class="meta">"Last 28 days"{move || stats.get().map(|stats| format!(" · {} of {} decided requests refunded", fmt::int(stats.requests.approved), fmt::int(stats.requests.approved + stats.requests.declined))).unwrap_or_default()}</div>
                    </div>
                    <div class="kpi">
                        <div class="lab">"Refund request amount"<Segmented label="Refund request amount".to_string() value=Signal::derive(move || amount_side.get()) options=vec![("declined".to_string(),"Declined".to_string()),("approved".to_string(),"Approved".to_string())] on_change=Callback::new(move |value| amount_side.set(value)) /></div>
                        {move || match stats.get() { Some(stats) => view! { <div class="v" data-testid="refund-amount">{money(Some(if amount_side.get() == "declined" { stats.amount_in_usd.declined } else { stats.amount_in_usd.approved }))}</div> }.into_any(), None => view! { <span class="sk num"></span> }.into_any() }}
                        <div class="meta">"Last 28 days"</div>
                    </div>
                    <div class="kpi">
                        <div class="lab">"Refund requests"<Segmented label="Refund requests".to_string() value=Signal::derive(move || count_side.get()) options=vec![("declined".to_string(),"Declined".to_string()),("approved".to_string(),"Approved".to_string())] on_change=Callback::new(move |value| count_side.set(value)) /></div>
                        {move || match stats.get() { Some(stats) => view! { <div class="v" data-testid="refund-count">{fmt::int(if count_side.get() == "declined" { stats.requests.declined } else { stats.requests.approved })}</div> }.into_any(), None => view! { <span class="sk num"></span> }.into_any() }}
                        <div class="meta">"Last 28 days"{move || stats.get().map(|stats| if stats.requests.pending > 0.0 { format!(" · {} waiting for Apple", fmt::int(stats.requests.pending)) } else { String::new() }).unwrap_or_default()}</div>
                    </div>
                </section>
                <div class="group-h"><h2>"Refund policies"</h2><p>"Policies are checked from top to bottom; the first one a customer matches decides the answer. Drag a policy by its handle, or use the arrows, to change the order."</p></div>
                <div class="tpls">
                    {TEMPLATES.iter().map(|(id, title, text, icon)| view! {
                        <div class="card">
                            <div class="card-h"><span class="mono-tile"><Icon name=*icon /></span><b>{*title}</b></div>
                            <p>{*text}</p>
                            <button type="button" class=if *id == "custom" { "btn btn-dark" } else { "btn btn-line" } aria-label=format!("Add policy: {title}")>"Add policy"</button>
                        </div>
                    }).collect_view()}
                </div>
                {move || control.get().map(|control| {
                    view! {
                        <>
                            {(!control.policies.is_empty()).then(|| view! {
                                <ol class="policy-list" aria-label="Policies in priority order" style="list-style: none; margin: 0; padding: 0">
                                    {control.policies.iter().enumerate().map(|(index, policy)| {
                                        let label = if policy.name.is_empty() { format!("Policy {}", index + 1) } else { policy.name.clone() };
                                        view! {
                                            <li class="policy" aria-label=label.clone()>
                                                <div class="policy-h">
                                                    <span class="ib grip" draggable="true" title="Drag to reorder" aria-hidden="true"><Icon name="grip" /></span>
                                                    <span class="pos">{index + 1}</span>
                                                    <input id=format!("policy-name-{}", policy.id) class="input pname" aria-label=format!("Policy {} name", index + 1) value=policy.name.clone() />
                                                    <span class="count"><Icon name="customers" />{format!("{} customer{}", fmt::int(policy.customer_count), if policy.customer_count == 1.0 { "" } else { "s" })}</span>
                                                    <select class="select pref" aria-label=format!("Refund preference for {label}") prop:value=policy.preference.clone()>
                                                        {PREFERENCES.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                                    </select>
                                                    <button type="button" class="ib" aria-label=format!("Move {label} up") disabled=index == 0><Icon name="up" /></button>
                                                    <button type="button" class="ib" aria-label=format!("Move {label} down") disabled=index + 1 == control.policies.len()><Icon name="down" /></button>
                                                    <button type="button" class="ib" aria-label=format!("Delete {label}")><Icon name="trash" /></button>
                                                </div>
                                                <div class="policy-b"><ConditionBuilder label_prefix=format!("Policy {}", index + 1) rules=policy.rules.clone() /></div>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ol>
                            })}
                            <section class="policy default" aria-label="Default policy">
                                <div class="policy-h">
                                    <span><b>"Default policy"</b>" "<span class="subtle">"(applied if a customer matches no other policy)"</span><br /><span class="count"><Icon name="customers" />{count_label(control.default_policy.customer_count, control.counts_are_counting)}</span></span>
                                    <label class="field" style="flex: 0 1 300px; min-width: 200px">
                                        <span class="label">"Refund preference"</span>
                                        <select class="select" aria-label="Default refund preference" prop:value=control.settings.default_preference.clone()>
                                            {PREFERENCES.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                        </select>
                                    </label>
                                </div>
                            </section>
                            <section class="panel">
                                <div class="ph"><b>"Consumption data consent"</b></div>
                                <div class="pb"><div class="stack tight">
                                    <Check checked=control.settings.customer_consented label="Customers agreed to share consumption data with Apple".to_string() hint="Apple requires this confirmation (customerConsented) with every answer. Without it FullRevenue sends nothing to Apple and records each request as skipped.".to_string() />
                                    {(!control.settings.customer_consented).then(|| view! { <p class="subtle" style="margin: 0; font-size: 12px">"Add the consent to your terms or privacy policy before you tick this box."</p> })}
                                </div></div>
                            </section>
                        </>
                    }
                })}
                <section class="panel">
                    <div class="ph"><b>"Recent refund requests"</b></div>
                    {move || requests.get().map(|items| {
                        if items.is_empty() {
                            return view! { <div class="pb"><div class="empty"><h3>"No refund requests yet"</h3><p>"Requests appear when Apple asks for consumption information or a store refunds a purchase. Answers go out within Apple's 12-hour window."</p></div></div> }.into_any();
                        }
                        view! {
                            <div class="tbl"><table>
                                <thead><tr><th>"Customer"</th><th>"Product"</th><th class="amt">"Amount"</th><th>"Policy"</th><th>"Answer"</th><th>"Outcome"</th><th>"Requested"</th></tr></thead>
                                <tbody>{items.into_iter().map(|request| {
                                    let answer = answer_label(&request.consumption_status);
                                    let outcome = outcome_label(&request.outcome);
                                    view! {
                                        <tr>
                                            <td class="w2">{request.app_user_id.clone().map(|id| { let link = id.clone(); view! { <span class="idcell"><a class="mono" style="font-size: 12px" href=format!("/projects/{project_id}/customers/{}", crate::fmt::encode_uri_component(&link))>{id}</a></span> }.into_any() }).unwrap_or_else(|| view! { <span class="subtle">"Unknown"</span> }.into_any())}</td>
                                            <td class="w2 rq-prod"><span><span class="mono" style="font-size: 12px">{request.product_id.clone().unwrap_or_else(|| "—".to_string())}</span><span class="cellsub">{store_name(&request.store)}{if request.environment == "sandbox" { " · Sandbox" } else { "" }}</span></span></td>
                                            <td class="amt">{money(request.amount_in_usd)}</td>
                                            <td class="w2 rq-pol"><span>{request.policy_name.clone().unwrap_or_else(|| "—".to_string())}<span class="cellsub">{preference_label(request.preference.as_deref())}</span></span></td>
                                            <td><span title=request.last_error.clone().unwrap_or_default()><Tag tone=answer.1>{answer.0}</Tag></span></td>
                                            <td><Tag tone=outcome.1>{outcome.0}</Tag></td>
                                            <td><span class="subtle" title=crate::fmt::date_time(request.requested_at)>{crate::fmt::relative(request.requested_at, js_sys::Date::now())}</span></td>
                                        </tr>
                                    }
                                }).collect_view()}</tbody>
                            </table></div>
                        }.into_any()
                    })}
                </section>
            </div>
        </Shell>
    }
}

fn count_label(count: f64, counting: bool) -> String {
    if counting {
        "Counting…".to_string()
    } else {
        format!(
            "{} customer{}",
            fmt::int(count),
            if count == 1.0 { "" } else { "s" }
        )
    }
}

fn answer_label(status: &str) -> (&'static str, &'static str) {
    match status {
        "sent" => ("Sent", "up"),
        "pending" => ("Pending", "info"),
        "skipped" => ("Skipped", "muted"),
        "failed" => ("Failed", "down"),
        "expired" => ("Expired", "down"),
        "not_applicable" => ("No answer needed", "muted"),
        _ => ("Not asked", "muted"),
    }
}

fn outcome_label(outcome: &str) -> (&'static str, &'static str) {
    match outcome {
        "approved" => ("Refunded", "down"),
        "declined" => ("Declined", "up"),
        _ => ("Waiting", "muted"),
    }
}

fn store_name(store: &str) -> String {
    crate::pages::lifecycle_lib::store_label(store)
}

#[component]
fn ConditionBuilder(label_prefix: String, rules: serde_json::Value) -> impl IntoView {
    let groups = rules
        .get("groups")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    view! {
        <div class="cond">
            {groups.iter().enumerate().map(|(group_index, group)| {
                let conditions = group.get("conditions").and_then(|value| value.as_array()).cloned().unwrap_or_default();
                view! {
                    <fieldset class="cond-g">
                        <legend>{if groups.len() > 1 { format!("Customers where group {} matches all of these", group_index + 1) } else { "Customers where all of these are true".to_string() }}</legend>
                        {conditions.iter().enumerate().map(|(condition_index, condition)| {
                            let field = condition.get("field").and_then(|value| value.as_str()).unwrap_or("");
                            let operator = condition.get("operator").and_then(|value| value.as_str()).unwrap_or("");
                            let value = condition.get("value").and_then(|value| value.as_str()).unwrap_or("").to_string();
                            let label = format!("{label_prefix} field {}.{}", group_index + 1, condition_index + 1);
                            view! {
                                <div class="cond-r">
                                    <select aria-label=label class="select" prop:value=field.to_string()>{FIELDS.iter().map(|(id, label)| view! { <option value=*id>{*label}</option> }).collect_view()}</select>
                                    <select aria-label=format!("{label_prefix} operator {}.{}", group_index + 1, condition_index + 1) class="select" prop:value=operator.to_string()>{OPERATORS.iter().map(|(id, label)| view! { <option value=*id>{*label}</option> }).collect_view()}</select>
                                    <input aria-label=format!("{label_prefix} value {}.{}", group_index + 1, condition_index + 1) class="input cond-v" placeholder=if operator == "within" { "within: 24h; before/after: a date" } else { "value" } value=value />
                                    <button type="button" class="ib" aria-label=format!("{label_prefix} remove condition {}.{}", group_index + 1, condition_index + 1)><Icon name="trash" /></button>
                                </div>
                            }
                        }).collect_view()}
                        <button type="button" class="btn btn-ghost" aria-label=format!("{label_prefix} and (group {})", group_index + 1)><Icon name="plus" />"And"</button>
                    </fieldset>
                }
            }).collect_view()}
            <div><button type="button" class="btn btn-line" aria-label=format!("{label_prefix} or another group")><Icon name="plus" />"Or another group"</button></div>
        </div>
    }
}
