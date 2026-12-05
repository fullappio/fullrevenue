//! Account → Billing, ported from `apps/dashboard/src/pages/Billing.tsx`: the self-hosted note,
//! the Cloud state card, plans, tracked revenue, invoices and the account's owned/member projects.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::Tag;
use crate::fmt;
use crate::pages::account_ui::AccountLayout;
use crate::pages::billing_lib::{AccountProject, AccountProjects, Billing, ROLE};
use crate::session::Session;

const CONTACT_SALES: &str = "https://github.com/fullappio/fullrevenue/issues";
const CARD_NOTE: &str = "$0 today. Card required.";
const DAY: f64 = 86_400_000.0;

fn status_label(status: &str) -> (&'static str, &'static str) {
    match status {
        "active" | "trialing" => ("Active", "up"),
        "past_due" => ("Payment failed", "down"),
        "unpaid" => ("Unpaid", "down"),
        "canceled" => ("Cancelled", "muted"),
        "incomplete" => ("Checkout not finished", "muted"),
        "paused" => ("Paused", "muted"),
        _ => ("No plan", "muted"),
    }
}

fn utc_date(ms: Option<f64>) -> String {
    match ms {
        Some(ms) if ms != 0.0 => {
            let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
            let months = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!(
                "{} {}, {}",
                months
                    .get(date.get_utc_month() as usize)
                    .copied()
                    .unwrap_or(""),
                date.get_utc_date(),
                date.get_utc_full_year()
            )
        }
        _ => "—".to_string(),
    }
}

fn month_name(month: &str) -> String {
    let parts = month.split('-').collect::<Vec<_>>();
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let index = parts
        .get(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1);
    format!(
        "{} {}",
        months.get(index).copied().unwrap_or(""),
        parts.first().copied().unwrap_or("")
    )
}

#[component]
pub fn BillingPage() -> impl IntoView {
    let session = expect_context::<Session>();
    let prefix = Signal::derive(move || {
        session
            .me
            .get()
            .map(|me| {
                if me
                    .account
                    .as_ref()
                    .map(|a| a.edition == "cloud")
                    .unwrap_or(false)
                {
                    "FullRevenue Cloud".to_string()
                } else {
                    "Self-hosted".to_string()
                }
            })
            .unwrap_or_default()
    });
    view! {
        <AccountLayout section="billing" sub_prefix=prefix>
            {move || {
                session
                    .me
                    .get()
                    .map(|me| {
                        let cloud = me
                            .account
                            .as_ref()
                            .map(|account| account.edition == "cloud")
                            .unwrap_or(false);
                        let ready = me
                            .account
                            .as_ref()
                            .map(|account| account.billing_ready.unwrap_or(false))
                            .unwrap_or(false);
                        view! { <BillingBody cloud=cloud ready=ready /> }
                    })
            }}
        </AccountLayout>
    }
}

#[component]
fn BillingBody(cloud: bool, ready: bool) -> impl IntoView {
    let data = RwSignal::new(None::<Billing>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    Effect::new(move |_| {
        if !cloud || !ready {
            return;
        }
        spawn_local(async move {
            match api::get::<Billing>("/v2/billing").await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let checkout = Callback::new(move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                "/v2/billing/checkout",
                &serde_json::json!({ "plan": "pro" }),
            )
            .await
            {
                Ok(answer) => {
                    if let Some(url) = answer.get("url").and_then(|value| value.as_str()) {
                        if let Some(window) = web_sys::window() {
                            let _ = window.location().assign(url);
                        }
                    }
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let portal = Callback::new(move |_| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<serde_json::Value, _>("/v2/billing/portal", &serde_json::json!({}))
                .await
            {
                Ok(answer) => {
                    if let Some(url) = answer.get("url").and_then(|value| value.as_str()) {
                        if let Some(window) = web_sys::window() {
                            let _ = window.location().assign(url);
                        }
                    }
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    view! {
        <>
            {(!cloud).then(|| view! {
                <div class="banner" role="status">
                    "Billing is only on FullRevenue Cloud. This server is self-hosted, so it has no billing."
                </div>
            })}
            {cloud.then(|| view! {
                {(!ready).then(|| view! {
                    <div class="banner" role="status">"Billing is not switched on yet, so nothing is billed."</div>
                })}
            })}
            {move || error.get().map(|message| view! {
                <div class="banner err" role="alert">"Billing could not be loaded: "{message}</div>
            })}
            {move || {
                data.get()
                    .map(|billing| view! {
                        <BillingDetails billing=billing busy=busy checkout=checkout portal=portal />
                    })
            }}
            <OwnedProjects />
        </>
    }
}

#[component]
fn BillingDetails(
    billing: Billing,
    busy: RwSignal<bool>,
    checkout: Callback<()>,
    portal: Callback<()>,
) -> impl IntoView {
    let stage = if billing.account.plan == "enterprise" {
        "enterprise"
    } else if billing.account.plan == "pro" {
        "pro"
    } else if billing.gate.stage == "grace" {
        "grace"
    } else if billing.gate.stage == "paused" {
        "paused"
    } else {
        "building"
    };
    let flags = billing.flags.clone();
    let plans = billing.plans.clone();
    let usage = billing.usage.clone();
    let invoices = billing.invoices.clone();
    let account = billing.account.clone();
    let stripe_ready = billing.stripe_ready;
    let billing_for_state = billing.clone();
    let billing_for_plans = billing;
    let portal_for_flags = portal;
    view! {
        <div class="stack">
            {flags.iter().any(|flag| flag == "past_due").then(|| view! {
                <div class="banner err" role="alert">
                    "Your last payment failed. Stripe tries again over the next days; your apps keep working. "
                    <button type="button" class="link-u" on:click=move |_| portal_for_flags.run(())>"Update your card"</button>
                    "."
                </div>
            })}
            {flags.iter().any(|flag| flag == "unpaid").then(|| view! {
                <div class="banner err" role="alert">
                    "We could not collect your payment, so Pro has ended. Your apps keep working. Start Pro again below."
                </div>
            })}
            {flags.iter().any(|flag| flag == "over_pro_limit").then(|| view! {
                <div class="banner warn" role="status">
                    "Your apps tracked more than "{fmt::usd_locale(usage.ceiling_usd, false)}
                    " this month, above what Pro is for. "
                    <a class="link-u" href=CONTACT_SALES target="_blank" rel="noreferrer">"Talk to sales about Enterprise"</a>"."
                </div>
            })}
            {(!stripe_ready).then(|| view! {
                <div class="banner" role="status">"Billing is not switched on yet, so nothing is billed."</div>
            })}
            <StateCard billing=billing_for_state stage=stage busy=busy checkout=checkout portal=portal />
            <section class="bl-plans" aria-label="Plans">
                {plans.into_iter().map(|plan| {
                    let is_current = plan.id == billing_for_plans.account.plan;
                    let pro = plan.id == "pro";
                    let action = if pro && !is_current && billing_for_plans.account.plan != "enterprise" {
                        view! { <StartPro disabled=!stripe_ready busy=busy on_click=checkout /> }.into_any()
                    } else if pro && is_current {
                        view! {
                            <button type="button" class="btn btn-line" disabled=!stripe_ready || busy.get() on:click=move |_| portal.run(())>
                                {move || if busy.get() { "Opening Stripe…" } else { "Manage billing" }}
                            </button>
                        }.into_any()
                    } else if !pro && !is_current {
                        view! {
                            <a class="btn btn-line" href=CONTACT_SALES target="_blank" rel="noreferrer">"Contact sales"</a>
                        }.into_any()
                    } else {
                        ().into_any()
                    };
                    view! {
                        <div class=format!("bl-plan{}", if is_current { " current" } else { "" }) data-plan=plan.id.clone()>
                            <span class="l">{plan.name.clone()}{is_current.then(|| view! { <Tag tone="gold">"Current"</Tag> })}</span>
                            <span class="v">{if pro { "Start for free" } else { "Custom pricing" }}</span>
                            <p>{if pro { plan.description.clone() } else { "From $50,000 a year, for apps above $1M a month or with security, legal or support requirements.".to_string() }}</p>
                            {plan.includes.clone().filter(|includes| !includes.is_empty()).map(|includes| view! {
                                <ul class="bl-includes">
                                    {includes.into_iter().map(|item| view! { <li>{item}</li> }).collect_view()}
                                </ul>
                            })}
                            <div class="bl-plan-a">{action}</div>
                        </div>
                    }
                }).collect_view()}
            </section>
            <section class="panel" aria-labelledby="bl-projects">
                <div class="ph"><b id="bl-projects">"Tracked revenue by project"</b></div>
                <div class="pb">
                    <p class="section-sub">
                        "Production purchases and renewals in "{month_name(&usage.month)}
                        ", in USD at the purchase-date rate. Sandbox purchases, trials and refunds do not count; refunds are not subtracted."
                    </p>
                </div>
                <div class="tbl">
                    <table>
                        <thead><tr><th>"Project"</th><th class="num">"Transactions"</th><th class="num">"Tracked revenue"</th></tr></thead>
                        <tbody>
                            {usage.projects.into_iter().map(|project| view! {
                                <tr>
                                    <td><a href=format!("/projects/{}/overview", project.project_id)>{project.name.unwrap_or_else(|| project.project_id.clone())}</a></td>
                                    <td class="num mono">{fmt::int(project.transactions)}</td>
                                    <td class="num mono">{fmt::usd_locale(project.tracked_revenue_usd, true)}</td>
                                </tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </section>
            <section class="panel" aria-labelledby="bl-invoices">
                <div class="ph">
                    <b id="bl-invoices">"Invoices"</b>
                    {account.has_payment_method.then(|| view! {
                        <button type="button" class="btn btn-line" disabled=!stripe_ready || busy.get() on:click=move |_| portal.run(())>"Payment methods"</button>
                    })}
                </div>
                {if invoices.is_empty() {
                    view! {
                        <div class="pb subtle">
                            "No invoices yet. Pro invoices arrive at the start of each month, and they are $0 until your apps make $10,000 in a month."
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <div class="tbl">
                            <table>
                                <thead><tr><th>"Date"</th><th>"Number"</th><th>"Status"</th><th class="num">"Amount"</th><th aria-label="Links"></th></tr></thead>
                                <tbody>
                                    {invoices.into_iter().map(|invoice| view! {
                                        <tr>
                                            <td>{fmt::date(invoice.created_at)}</td>
                                            <td class="mono">{invoice.number.clone().unwrap_or_else(|| "—".to_string())}</td>
                                            <td>{invoice_tag(invoice.status.clone())}</td>
                                            <td class="num mono">{fmt::usd_locale(invoice.amount_due, true)}</td>
                                            <td class="actions-cell">
                                                {invoice.hosted_invoice_url.clone().map(|url| view! {
                                                    <a class="btn btn-line" href=url target="_blank" rel="noreferrer">"View"</a>
                                                })}
                                                {invoice.invoice_pdf.clone().map(|url| view! {
                                                    <a class="btn btn-line" href=url target="_blank" rel="noreferrer">"PDF"</a>
                                                })}
                                            </td>
                                        </tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }.into_any()
                }}
            </section>
            <p class="subtle">
                "Amounts are in USD, the currency FullRevenue Cloud bills in. Prices: "
                <a class="link-u" href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noreferrer">"github.com/fullappio/fullrevenue"</a>"."
            </p>
        </div>
    }
}

fn invoice_tag(status: String) -> AnyView {
    if status == "paid" {
        view! { <Tag tone="up">"Paid"</Tag> }.into_any()
    } else if status == "open" {
        view! { <Tag tone="down">"Open"</Tag> }.into_any()
    } else {
        view! { <Tag>{status}</Tag> }.into_any()
    }
}

#[component]
fn StartPro(disabled: bool, busy: RwSignal<bool>, on_click: Callback<()>) -> impl IntoView {
    view! {
        <span class="start-pro">
            <button
                type="button"
                class="btn btn-dark"
                disabled=disabled || busy.get()
                data-start-pro=true
                on:click=move |_| on_click.run(())
            >
                {move || if busy.get() { "Opening Stripe…" } else { "Start Pro" }}
            </button>
            <small>{CARD_NOTE}</small>
        </span>
    }
}

#[component]
fn StateCard(
    billing: Billing,
    stage: &'static str,
    busy: RwSignal<bool>,
    checkout: Callback<()>,
    portal: Callback<()>,
) -> impl IntoView {
    let usage = billing.usage.clone();
    let account = billing.account.clone();
    let gate = billing.gate.clone();
    let plans = billing.plans.clone();
    let stripe_ready = billing.stripe_ready;
    let pro_rate = plans
        .iter()
        .find(|plan| plan.id == "pro")
        .and_then(|plan| plan.rate)
        .unwrap_or(0.005);
    let (status_label, status_tone) = status_label(&account.status);
    let left = gate
        .grace_ends_at
        .map(|end| ((end - js_sys::Date::now()) / DAY).ceil().max(0.0) as i64);
    let on_pro = stage == "pro";
    let stage_label: AnyView = match stage {
        "grace" => view! {
            "Live"{left.map(|left| view! { " · "{left}" day"{if left == 1 { "" } else { "s" }}" left" })}
        }.into_any(),
        "paused" => view! { "Paused" }.into_any(),
        "pro" => view! {
            "Pro "<Tag tone=status_tone>{status_label}</Tag>
            {account.cancel_at.map(|at| view! { <span class="subtle">" Ends "{utc_date(Some(at))}</span> })}
        }.into_any(),
        "enterprise" => view! { "Enterprise" }.into_any(),
        _ => {
            if usage.projects.is_empty() {
                view! { "No projects of your own" }.into_any()
            } else {
                view! { "Building" }.into_any()
            }
        }
    };
    let title = match stage {
        "grace" => "Your app is live",
        "paused" => "Live data and webhooks are paused",
        "pro" => "You are on Pro",
        "enterprise" => "You are on Enterprise",
        "building" if usage.projects.is_empty() => "Building and testing are free",
        _ => "Building and testing are free",
    };
    let text: AnyView = match stage {
        "grace" => view! {
            "Start Pro by "<b>{fmt::date(gate.grace_ends_at.unwrap_or_default())}</b>
            " to keep live charts, customer data and webhooks running. It costs $0 until your apps make $10,000 a month."
        }.into_any(),
        "paused" => view! {
            "Your app still works and every purchase still unlocks. Start Pro to see your live charts and customers again and to send the held webhooks. It costs $0 until your apps make $10,000 a month."
        }.into_any(),
        "pro" => view! {
            "$0 until your apps make $10,000 a month, then 0.5% of revenue above $10,000, never more than $999 a month. The card on file pays each month's bill."
        }.into_any(),
        "enterprise" => view! {
            "Your price and invoices follow your contract. To change them, talk to sales."
        }.into_any(),
        _ if usage.projects.is_empty() => view! {
            "Pro is started by the owner of each project. The projects you work on follow their owner's plan; projects you create are billed here."
        }.into_any(),
        _ => view! {
            "Start Pro before you release your app: it costs $0 until your apps make $10,000 a month. Sandbox and Test Store purchases never count."
        }.into_any(),
    };
    let action: AnyView = match stage {
        "pro" => view! {
            <button type="button" class="btn btn-line" disabled=!stripe_ready || busy.get() on:click=move |_| portal.run(())>
                {move || if busy.get() { "Opening Stripe…" } else { "Manage billing" }}
            </button>
        }.into_any(),
        "enterprise" => view! {
            <a class="btn btn-line" href=CONTACT_SALES target="_blank" rel="noreferrer">"Contact sales"</a>
        }.into_any(),
        _ if usage.projects.is_empty() => ().into_any(),
        _ => view! { <StartPro disabled=!stripe_ready busy=busy on_click=checkout /> }.into_any(),
    };
    let month = month_name(&usage.month);
    let bill = if on_pro {
        usage.bill_usd
    } else {
        usage.pro_bill_usd
    };
    let bill_label = if on_pro {
        "Bill so far"
    } else if stage == "enterprise" {
        "Bill"
    } else {
        "Pro would cost"
    };
    view! {
        <section class=format!("bl-state {stage}") aria-labelledby="bl-state-h" data-stage=stage>
            <div class="bl-state-m">
                <span class="label"><i class="sq" aria-hidden=true></i>{stage_label}</span>
                <h2 id="bl-state-h">{title}</h2>
                <p>{text}</p>
                <div class="bl-state-a">{action}</div>
            </div>
            <div class="bl-nums" aria-label="This month">
                <div>
                    <span class="l">"Tracked revenue, "{month}</span>
                    <span class="v" data-tracked=true>{fmt::usd_locale(usage.tracked_revenue_usd, true)}</span>
                    <span class="d">"Production purchases and renewals"</span>
                </div>
                <div>
                    <span class="l">{bill_label}</span>
                    <span class="v" data-bill=true>
                        {if stage == "enterprise" { "By contract".to_string() } else { fmt::usd_locale(bill, true) }}
                    </span>
                    <span class="d">
                        {if stage == "enterprise" {
                            "Invoiced under your contract".to_string()
                        } else if on_pro {
                            format!(
                                "0.5% above {}, at most {}",
                                fmt::usd_locale(usage.free_up_to_usd, false),
                                fmt::usd_locale(usage.cap_usd, false)
                            )
                        } else {
                            "You pay nothing without a plan".to_string()
                        }}
                    </span>
                </div>
                <div>
                    <span class="l">"Month ends"</span>
                    <span class="v">{utc_date(Some(usage.period_end - 1.0))}</span>
                    <span class="d">
                        {usage.computed_at.map(|at| format!("Updated {}", fmt::ago(at, js_sys::Date::now()))).unwrap_or_else(|| "Measured hourly".to_string())}
                    </span>
                </div>
            </div>
            {(stage != "enterprise").then(|| view! {
                <div class="bl-state-s">
                    <ProMeter
                        tracked=usage.tracked_revenue_usd
                        free=usage.free_up_to_usd
                        cap=usage.cap_usd
                        rate=pro_rate
                        bill=if on_pro { usage.bill_usd } else { usage.pro_bill_usd }
                    />
                </div>
            })}
        </section>
    }
}

#[component]
fn ProMeter(tracked: f64, free: f64, cap: f64, rate: f64, bill: f64) -> impl IntoView {
    let cap_at = free + cap / if rate == 0.0 { 0.005 } else { rate };
    let split = 40.0;
    let percent = if tracked <= free {
        (tracked / if free == 0.0 { 1.0 } else { free }) * split
    } else {
        split + ((tracked - free) / (cap_at - free)).min(1.0) * (100.0 - split)
    };
    let caption: AnyView = if tracked < free {
        view! {
            <b class="mono">{fmt::usd_locale(free - tracked, true)}</b>
            " to go before Pro costs anything this month."
        }
        .into_any()
    } else if tracked >= cap_at {
        view! {
            "Capped: this month costs "<b class="mono">{fmt::usd_locale(cap, false)}</b>
            ", however much more your apps make."
        }
        .into_any()
    } else {
        view! {
            "0.5% of the "<b class="mono">{fmt::usd_locale(tracked - free, true)}</b>
            " above "{fmt::usd_locale(free, false)}": "<b class="mono">{fmt::usd_locale(bill, true)}</b>
            " so far."
        }.into_any()
    };
    view! {
        <div class="bl-scale">
            <p class="bl-scale-c">{caption}</p>
            <div
                class="bl-meter2"
                role="meter"
                aria-label=format!(
                    "Tracked revenue against the {} that costs nothing and the {} cap",
                    fmt::usd_locale(free, false),
                    fmt::usd_locale(cap, false),
                )
                aria-valuemin="0"
                aria-valuemax=cap_at.round().to_string()
                aria-valuenow=tracked.round().to_string()
            >
                <span class="fill" style=format!("width: {percent}%")></span>
                <span class="tick" style=format!("left: {split}%")></span>
            </div>
            <div class="bl-scale-l mono" aria-hidden=true>
                <span style=format!("width: {split}%")>"$0"<em>"Costs nothing"</em></span>
                <span>{fmt::usd_locale(free, false)}<em>"0.5% above it"</em></span>
                <span class="r">{fmt::usd_locale(cap_at, false)}<em>{fmt::usd_locale(cap, false)}" cap"</em></span>
            </div>
        </div>
    }
}

#[component]
fn OwnedProjects() -> impl IntoView {
    let data = RwSignal::new(None::<AccountProjects>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        spawn_local(async move {
            match api::get::<AccountProjects>("/auth/account/projects").await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    view! {
        <>
            <section class="panel" aria-labelledby="owned-h">
                <div class="ph">
                    <b id="owned-h">"Owned projects"</b>
                    <a class="btn btn-line" href="/projects/new">"New project"</a>
                </div>
                {move || {
                    error
                        .get()
                        .map(|message| view! {
                            <div class="pb"><div class="banner err" role="alert">{message}</div></div>
                        }.into_any())
                        .or_else(|| {
                            data.get().map(|data| {
                                let owned = data.items.iter().filter(|project| project.is_owner).cloned().collect::<Vec<_>>();
                                if owned.is_empty() {
                                    view! {
                                        <div class="pb subtle">"You do not own a project. Projects you create, or that are transferred to you, appear here."</div>
                                    }.into_any()
                                } else {
                                    project_table(owned, false)
                                }
                            })
                        })
                        .unwrap_or_else(|| view! { <div class="pb subtle">"Loading…"</div> }.into_any())
                }}
            </section>
            {move || {
                data.get()
                    .map(|data| data.items.into_iter().filter(|project| !project.is_owner).collect::<Vec<_>>())
                    .filter(|member| !member.is_empty())
                    .map(|member| view! {
                        <section class="panel" aria-labelledby="member-h">
                            <div class="ph"><b id="member-h">"Projects you are a member of"</b></div>
                            {project_table(member, true)}
                        </section>
                    })
            }}
        </>
    }
}

fn project_table(rows: Vec<AccountProject>, owner_col: bool) -> AnyView {
    view! {
        <div class="tbl">
            <table>
                <thead>
                    <tr>
                        <th>"Project"</th><th>"Your role"</th>
                        {owner_col.then(|| view! { <th>"Owner"</th> })}
                        <th>"Members"</th><th>"Plan"</th>
                    </tr>
                </thead>
                <tbody>
                    {rows.into_iter().map(|project| {
                        let role = ROLE.iter().find(|(key, _)| *key == project.role).map(|(_, label)| *label).unwrap_or(&project.role);
                        view! {
                            <tr data-account-project=project.id.clone()>
                                <td><a href=format!("/projects/{}/overview", project.id)>{project.name.clone()}</a></td>
                                <td>{role.to_string()}</td>
                                {owner_col.then(|| view! {
                                    <td>{project.owner.as_ref().map(|owner| owner.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| owner.email.clone())).unwrap_or_else(|| "—".to_string())}</td>
                                })}
                                <td class="num mono">{fmt::int(project.members)}</td>
                                <td>{project.plan.name.clone()}</td>
                            </tr>
                        }
                    }).collect_view()}
                </tbody>
            </table>
        </div>
    }.into_any()
}
