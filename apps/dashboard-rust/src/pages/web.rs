//! Web billing, ported from `apps/dashboard/src/pages/web/Web.tsx`: the project's Stripe apps as
//! web providers, where the hosted pages live, the "Start selling on the web" checklist and the
//! web products. Add web provider reuses the Apps dialog; the web config and web product dialogs
//! are ported with their forms.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::pages::apps::AddAppDialog;
use crate::pages::shell::Shell;
use crate::pages::web_lib::{self, api_error, web_price, WebConfig, WebOverview, WebProduct};
use crate::pages::web_ui::{StepMark, ThemeEditor};

const STRIPE_WRITE: &str = "Products, Prices, Checkout Sessions, Coupons and Promotion Codes";

#[component]
pub fn WebPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Web project_id=id /> }
        }}
    }
}

#[component]
fn Web(project_id: String) -> impl IntoView {
    let web = RwSignal::new(None::<WebOverview>);
    let error = RwSignal::new(None::<String>);
    let products = RwSignal::new(None::<Vec<WebProduct>>);
    let reload = RwSignal::new(0_u32);
    let adding = RwSignal::new(false);
    let config_for = RwSignal::new(None::<String>);
    let product_for = RwSignal::new(None::<String>);
    let navigate = use_navigate();

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        web.set(None);
        error.set(None);
        products.set(None);
        spawn_local(async move {
            match web_lib::overview(&project).await {
                Ok(answer) => {
                    let app_ids = answer
                        .providers
                        .iter()
                        .map(|provider| provider.id.clone())
                        .collect::<Vec<_>>();
                    web.set(Some(answer));
                    if app_ids.is_empty() {
                        products.set(Some(Vec::new()));
                    } else {
                        let project = project.clone();
                        spawn_local(async move {
                            match web_lib::web_products(&project, &app_ids).await {
                                Ok(items) => products.set(Some(items)),
                                Err(failure) => error.set(Some(failure.message)),
                            }
                        });
                    }
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_add = project_id.clone();
    let project_for_domains = project_id.clone();
    let project_for_rows = project_id.clone();
    let project_for_config_dialogs = project_id.clone();
    let project_for_product_dialogs = project_id.clone();
    let project_for_products = project_id.clone();

    let actions = view! {
        <div class="actions">
            <button type="button" class="btn btn-dark" on:click=move |_| adding.set(true)><Icon name="plus" />"Add web provider"</button>
        </div>
    }.into_any();

    view! {
        <Shell title="Web" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Web" sub="Configure web payment providers to sell subscriptions on the web." actions=actions />
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert">
                        "The web setup could not be loaded: "{message}{" "}
                        <button type="button" class="linkish" on:click=move |_| reload.update(|value| *value += 1)>"Try again"</button>
                    </div>
                })}
                {move || (web.get().is_none() && error.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading…"</div>
                })}
                {move || web.get().map(|overview| {
                    let providers = overview.providers.clone();
                    let main = providers.iter().find(|provider| provider.connection.is_some()).or_else(|| providers.first()).cloned();
                    let checklist = overview.checklist.clone();
                    let products_now = products.get();
                    view! {
                        <>
                            {if providers.is_empty() {
                                view! {
                                    <div class="empty">
                                        <h3>"No web provider yet"</h3>
                                        <p>"Connect your Stripe account to sell your app's subscriptions on the web. Customers pay on a hosted checkout and get access in the app."</p>
                                        <button type="button" class="btn btn-dark" on:click=move |_| adding.set(true)><Icon name="plus" />"Add web provider"</button>
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="panel tbl">
                                        <table aria-label="Web providers">
                                            <thead><tr><th>"Name"</th><th>"App ID"</th><th>"Public API key"</th><th>"Stripe"</th><th>"Web config"</th><th aria-label="Actions"></th></tr></thead>
                                            <tbody>
                                                {providers.iter().map(|provider| {
                                                    let provider = provider.clone();
                                                    let path = format!("/projects/{project_for_rows}/apps/{}", crate::fmt::encode_uri_component(&provider.id));
                                                    let navigate = navigate.clone();
                                                    let navigate_row = navigate.clone();
                                                    let navigate_settings = navigate.clone();
                                                    let path_click = path.clone();
                                                    let path_key = path.clone();
                                                    let id = provider.id.clone();
                                                    let name = provider.name.clone();
                                                    let config_id = id.clone();
                                                    let product_id = id.clone();
                                                    let config_label = if provider.web_config { "Edit web config" } else { "Add web config" };
                                                    let items = vec![
                                                        MenuItem::action(config_label, "edit", Callback::new(move |_| config_for.set(Some(config_id.clone())))),
                                                        MenuItem { disabled: provider.connection.is_none(), hint: provider.connection.is_none().then_some("Connect Stripe first"), ..MenuItem::action("Create web product", "plus", Callback::new(move |_| product_for.set(Some(product_id.clone())))) },
                                                        MenuItem::action("Stripe app settings", "settings", Callback::new(move |_| navigate_settings(&path_click.clone(), Default::default()))),
                                                    ];
                                                    let connect = provider.connection.clone();
                                                    let mode = provider.mode.clone();
                                                    let connected_account = provider.connected_account.clone();
                                                    let web_config = provider.web_config;
                                                    let public_key = provider.public_key.clone();
                                                    let id_for_link = id.clone();
                                                    view! {
                                                        <tr class="row" tabindex="0" on:click=move |_| navigate_row(&path_key.clone(), Default::default())>
                                                            <td><span class="appcell"><span class="tile"><Icon name="dollar" /></span><span><b>{name.clone()}</b><small>"Stripe"</small></span></span></td>
                                                            <td class="id"><span class="hrow" on:click=move |event| event.stop_propagation()>{id.clone()}<crate::pages::settings_bits::CopyButton value=id.clone() label="Copy app ID".to_string() /></span></td>
                                                            <td><crate::pages::setup_ui::SecretText value=public_key label="public API key".to_string() /></td>
                                                            <td>{connect.clone().map(|connection| {
                                                                let test = mode.as_deref() == Some("test");
                                                                view! {
                                                                    <span class="hrow">
                                                                        <Tag tone=if test { "info" } else { "up" }>{if test { "Test" } else { "Live" }}</Tag>
                                                                        <span class="subtle" style="font-size: 12px">
                                                                            {if connection == "stripe_connect" {
                                                                                format!("Connect · {}", connected_account.clone().unwrap_or_default())
                                                                            } else {
                                                                                "Restricted key".to_string()
                                                                            }}
                                                                        </span>
                                                                    </span>
                                                                }.into_any()
                                                            }).unwrap_or_else(|| view! {
                                                                <a class="ul subtle" href=format!("/projects/{project_for_rows}/apps/{id_for_link}#credentials") on:click=move |event| event.stop_propagation()>"Connect Stripe"</a>
                                                            }.into_any())}</td>
                                                            <td>{if web_config { view! { <Tag tone="up">"Saved"</Tag> }.into_any() } else { view! { <span class="subtle">"Not set"</span> }.into_any() }}</td>
                                                            <td class="amt"><Menu label=format!("Actions for {name}") items=items /></td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            }}
                            <div class="wb-base">
                                <span class="label">"Pages live at"</span>
                                <code title=overview.project_base.clone()>{overview.project_base.clone()}"/…"</code>
                                <crate::pages::settings_bits::CopyButton value=overview.project_base.clone() label="Copy page address".to_string() />
                                <a class="linkbtn" href=format!("/projects/{project_for_domains}/settings/domains")>"Domains →"</a>
                            </div>
                            <section class="setup" aria-label="Start selling on the web">
                                <div class="setup-h">
                                    <div><h2>"Start selling on the web"</h2><p>"A few steps to your first web sale. Each one is checked against your project's real setup."</p></div>
                                    <span class="meter" aria-label=format!("{} of 4 steps done", [checklist.connect_stripe, checklist.web_config, checklist.web_products, checklist.offering].iter().filter(|value| **value).count())>
                                        <i>{[checklist.connect_stripe, checklist.web_config, checklist.web_products, checklist.offering].iter().map(|done| view! { <b class=if *done { "on" } else { "" }></b> }).collect_view()}</i>
                                        {[checklist.connect_stripe, checklist.web_config, checklist.web_products, checklist.offering].iter().filter(|value| **value).count()}"/4"
                                    </span>
                                </div>
                                {web_steps(&project_id, &main, &checklist, adding, config_for, product_for).into_iter().collect_view()}
                                {(checklist.connect_stripe && checklist.web_config && checklist.web_products && checklist.offering).then(|| view! {
                                    <div class="wb-ready">
                                        <Icon name="check" /><span>"You can sell on the web. Share a purchase link or publish a funnel."</span>
                                        <a class="btn btn-line" href=format!("/projects/{project_id}/funnels")>"Funnels and purchase links"</a>
                                    </div>
                                })}
                            </section>
                            <section class="panel" aria-labelledby="wp-h">
                                <div class="ph"><b id="wp-h">"Web products"</b>{main.clone().filter(|_| checklist.connect_stripe).map(|main| view! {
                                    <button type="button" class="linkbtn" on:click=move |_| product_for.set(Some(main.id.clone()))>"+ Create web product"</button>
                                })}</div>
                                {match products_now {
                                    None => view! { <div class="pb"><p class="section-sub">"Loading…"</p></div> }.into_any(),
                                    Some(items) if items.is_empty() => view! {
                                        <div class="pb"><p class="section-sub">"No web products yet. Each one is a product and a price in your Stripe account, and a product in your catalog."</p></div>
                                    }.into_any(),
                                    Some(items) => view! {
                                        <div class="tbl">
                                            <table>
                                                <thead><tr><th>"Name"</th><th>"Price"</th><th>"Free trial"</th><th>"Stripe price"</th><th>"Product ID"</th></tr></thead>
                                                <tbody>
                                                    {items.into_iter().map(|product| {
                                                        let name = product.product.display_name.clone().unwrap_or_else(|| product.product.store_identifier.clone());
                                                        let kind = if product.product.kind == "subscription" { "Subscription" } else if product.product.kind == "consumable" { "Consumable" } else { "One-time" };
                                                        let trial = product.trial_days.map(|days| format!("{days} days"));
                                                        let id = product.product.id.clone();
                                                        view! {
                                                            <tr>
                                                                <td><b>{name}</b><span class="cellsub">{kind}</span></td>
                                                                <td class="mono">{web_price(&product)}</td>
                                                                <td>{trial.unwrap_or_else(|| "—".to_string())}</td>
                                                                <td class="id"><span class="hrow">{product.stripe_price_id.clone()}<crate::pages::settings_bits::CopyButton value=product.stripe_price_id.clone() label="Copy Stripe price ID".to_string() /></span></td>
                                                                <td class="id"><a class="ul" href=format!("/projects/{project_for_products}/product-catalog/products/{id}")>{product.product.id.clone()}</a></td>
                                                            </tr>
                                                        }
                                                    }).collect_view()}
                                                </tbody>
                                            </table>
                                        </div>
                                    }.into_any(),
                                }}
                            </section>
                        </>
                    }
                })}
            </div>
            {move || adding.get().then(|| view! {
                <AddAppDialog project_id=project_for_add.clone() initial="stripe".to_string() on_close=Callback::new(move |_| adding.set(false)) />
            })}
            {move || config_for.get().map(|app_id| view! {
                <WebConfigDialog project_id=project_for_config_dialogs.clone() app_id=app_id providers=web.get().map(|web| web.providers).unwrap_or_default() on_saved=Callback::new(move |_| reload.update(|value| *value += 1)) on_close=Callback::new(move |_| config_for.set(None)) />
            })}
            {move || product_for.get().map(|app_id| view! {
                <WebProductDialog project_id=project_for_product_dialogs.clone() app_id=app_id providers=web.get().map(|web| web.providers).unwrap_or_default() on_saved=Callback::new(move |_| reload.update(|value| *value += 1)) on_close=Callback::new(move |_| product_for.set(None)) />
            })}
        </Shell>
    }
}

fn web_steps(
    project_id: &str,
    main: &Option<web_lib::Provider>,
    checklist: &web_lib::Checklist,
    adding: RwSignal<bool>,
    config_for: RwSignal<Option<String>>,
    product_for: RwSignal<Option<String>>,
) -> Vec<AnyView> {
    let current = [
        checklist.connect_stripe,
        checklist.web_config,
        checklist.web_products,
        checklist.offering,
    ]
    .iter()
    .position(|done| !done)
    .map(|index| index as i64)
    .unwrap_or(-1);
    let steps = [
        ("stripe", "Connect Stripe", checklist.connect_stripe),
        ("config", "Add a web config", checklist.web_config),
        (
            "products",
            "Create web products and prices",
            checklist.web_products,
        ),
        ("offering", "Create an offering", checklist.offering),
    ];
    steps
        .iter()
        .enumerate()
        .map(|(index, (key, title, done))| {
            let next = current == index as i64;
            let main_id = main.as_ref().map(|main| main.id.clone());
            let action: AnyView = match *key {
                "stripe" => match main_id {
                    Some(id) => view! { <a class="btn btn-dark" href=format!("/projects/{project_id}/apps/{id}#credentials")>"Connect Stripe"</a> }.into_any(),
                    None => view! { <button type="button" class="btn btn-dark" on:click=move |_| adding.set(true)>"Add Stripe app"</button> }.into_any(),
                },
                "config" => {
                    let disabled = main_id.is_none();
                    let main_id = main_id.clone();
                    let label = if *done { "Edit web config" } else { "Add web config" };
                    view! {
                        <button type="button" class="btn btn-dark" disabled=disabled on:click=move |_| {
                            if let Some(id) = main_id.clone() {
                                config_for.set(Some(id));
                            }
                        }>{label}</button>
                    }.into_any()
                }
                "products" => {
                    let enabled = main.as_ref().map(|main| main.connection.is_some()).unwrap_or(false);
                    let main_id = main_id.clone();
                    view! {
                        <button type="button" class="btn btn-dark" disabled=!enabled on:click=move |_| {
                            if let Some(id) = main_id.clone() {
                                product_for.set(Some(id));
                            }
                        }>"Create web product"</button>
                    }.into_any()
                }
                _ => view! { <a class="btn btn-dark" href=format!("/projects/{project_id}/product-catalog/offerings/new")>"Create offering"</a> }.into_any(),
            };
            let text: AnyView = match *key {
                "stripe" => view! {
                    <p>"Web payments run on your own Stripe account. Add a Stripe app, then on its page paste a restricted key with "<b>"write"</b>" access to "{STRIPE_WRITE}", plus the read permissions listed there. Then add the webhook endpoint shown there in your Stripe Dashboard and paste its signing secret. Connect with Stripe is not available on FullRevenue Cloud yet; a self-hosted server can turn it on."</p>
                }.into_any(),
                "config" => view! { <p>"Set how checkout looks, your legal links, what happens after payment, and the deep link that opens your app with the purchase."</p> }.into_any(),
                "products" => view! { <p>"Name a plan, set its price, period and free trial. FullRevenue creates the product and its price in your Stripe account and attaches it to your entitlements."</p> }.into_any(),
                _ => view! { <p>"Add a web product to an offering's package. Purchase links and funnels sell an offering's packages."</p> }.into_any(),
            };
            let trailing: AnyView = if next {
                view! { <div class="go">{action}</div> }.into_any()
            } else if *done && *key == "config" {
                let main_id = main.as_ref().map(|main| main.id.clone());
                view! {
                    <button type="button" class="linkbtn go" on:click=move |_| {
                        if let Some(id) = main_id.clone() {
                            config_for.set(Some(id));
                        }
                    }>"Edit"</button>
                }.into_any()
            } else {
                view! { <span></span> }.into_any()
            };
            view! {
                <div class=format!("step{}{}", if *done { " done" } else { "" }, if next { " next" } else { "" }) data-step=*key>
                    <StepMark n=index + 1 done=*done />
                    <div><h3>{*title}</h3>{next.then_some(text)}</div>
                    {trailing}
                </div>
            }.into_any()
        })
        .collect()
}

#[component]
fn WebConfigDialog(
    project_id: String,
    app_id: String,
    providers: Vec<web_lib::Provider>,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let config = RwSignal::new(None::<WebConfig>);
    let error = RwSignal::new(None::<String>);
    let app = RwSignal::new(app_id);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        let app_id = app.get();
        spawn_local(async move {
            match web_lib::web_config(&project, &app_id).await {
                Ok(found) => config.set(Some(found)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let form = RwSignal::new(WebConfigForm::default());
    Effect::new(move |_| {
        if let Some(found) = config.get() {
            form.set(WebConfigForm::from(&found));
        }
    });
    let project_for_save = project_id.clone();
    let saving = RwSignal::new(false);
    let save_error = RwSignal::new(None::<String>);
    let app_for_save = app;
    let save = Callback::new(move |_| {
        let form = form.get_untracked();
        let path = format!(
            "/v2/projects/{project_for_save}/apps/{}/web_config",
            crate::fmt::encode_uri_component(&app_for_save.get_untracked())
        );
        saving.set(true);
        save_error.set(None);
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            let body = form.body();
            match api::put::<serde_json::Value, _>(&path, &body).await {
                Ok(_) => {
                    on_saved.run(());
                    on_close.run(());
                }
                Err(failure) => {
                    save_error.set(Some(api_error(&failure).0));
                    saving.set(false);
                }
            }
        });
    });
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || saving.get() on:click=move |_| save.run(())>{move || if saving.get() { "Saving…" } else { "Save web config" }}</button>
    }.into_any();
    view! {
        <crate::components::ui::Dialog title="Web config" footer=footer on_close=on_close>
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            {move || (config.get().is_none() && error.get().is_none()).then(|| view! { <p class="subtle">"Loading…"</p> })}
            {move || config.get().map(|_| {
                let f = form.get();
                let current_theme = f.theme.clone();
                let presets = config.get().map(|config| config.presets).unwrap_or_default();
                view! {
                    <form class="stack wc-form" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                        {(providers.len() > 1).then(|| view! {
                            <div class="field">
                                <label for="wc-app">"Stripe app"</label>
                                <select id="wc-app" class="select" prop:value=move || app.get() on:change=move |event| app.set(event_target_value(&event))>
                                    {providers.iter().map(|provider| view! { <option value=provider.id.clone()>{provider.name.clone()}</option> }).collect_view()}
                                </select>
                            </div>
                        })}
                        <fieldset class="wc-sec"><legend class="label">"Checkout look"</legend>
                            <div class="cols">
                                <ConfigInput label="App name".to_string() id="wc-app_name".to_string() value=f.app_name.clone() on_input=Callback::new(move |value| form.update(|form| form.app_name = value)) />
                                <ConfigInput label="Logo URL".to_string() id="wc-logo_url".to_string() value=f.logo_url.clone() placeholder="https://yourapp.com/logo.png".to_string() hint="Optional. An https image, shown instead of the name.".to_string() on_input=Callback::new(move |value| form.update(|form| form.logo_url = value)) />
                            </div>
                            <ThemeEditor theme=current_theme presets=presets id_base="wc-theme".to_string() on_change=Callback::new(move |theme| form.update(|form| form.theme = theme)) />
                        </fieldset>
                        <fieldset class="wc-sec"><legend class="label">"Legal and support"</legend>
                            <div class="cols">
                                <ConfigInput label="Terms URL".to_string() id="wc-terms_url".to_string() value=f.terms_url.clone() placeholder="https://yourapp.com/terms".to_string() on_input=Callback::new(move |value| form.update(|form| form.terms_url = value)) />
                                <ConfigInput label="Privacy URL".to_string() id="wc-privacy_url".to_string() value=f.privacy_url.clone() placeholder="https://yourapp.com/privacy".to_string() on_input=Callback::new(move |value| form.update(|form| form.privacy_url = value)) />
                                <ConfigInput label="Support email".to_string() id="wc-support_email".to_string() value=f.support_email.clone() placeholder="help@yourapp.com".to_string() on_input=Callback::new(move |value| form.update(|form| form.support_email = value)) />
                                <ConfigInput label="Cancel URL".to_string() id="wc-cancel_url".to_string() value=f.cancel_url.clone() placeholder="https://yourapp.com".to_string() hint="Optional. Where Stripe's back link goes; without it, back to the page.".to_string() on_input=Callback::new(move |value| form.update(|form| form.cancel_url = value)) />
                            </div>
                        </fieldset>
                        <fieldset class="wc-sec"><legend class="label">"After payment"</legend>
                            <div class="seg" role="group" aria-label="After payment">
                                <button type="button" aria-pressed=(f.success_mode == "show_redemption").to_string() on:click=move |_| form.update(|form| form.success_mode = "show_redemption".to_string())>"Show the redemption page"</button>
                                <button type="button" aria-pressed=(f.success_mode == "redirect").to_string() on:click=move |_| form.update(|form| form.success_mode = "redirect".to_string())>"Redirect to my URL"</button>
                            </div>
                            {if f.success_mode == "redirect" {
                                view! { <ConfigInput label="Redirect URL".to_string() id="wc-success_redirect_url".to_string() value=f.success_redirect_url.clone() placeholder="https://yourapp.com/welcome".to_string() hint="FullRevenue adds ?redemption_url=… so your page can show the link that opens the app.".to_string() on_input=Callback::new(move |value| form.update(|form| form.success_redirect_url = value)) /> }.into_any()
                            } else {
                                view! {
                                    <div class="cols">
                                        <ConfigInput label="Success title".to_string() id="wc-success_title".to_string() value=f.success_title.clone() hint="Optional. Default: Thank you for your purchase.".to_string() on_input=Callback::new(move |value| form.update(|form| form.success_title = value)) />
                                        <ConfigInput label="Success text".to_string() id="wc-success_body".to_string() value=f.success_body.clone() hint="Optional. A line under the title.".to_string() on_input=Callback::new(move |value| form.update(|form| form.success_body = value)) />
                                    </div>
                                }.into_any()
                            }}
                        </fieldset>
                        <fieldset class="wc-sec"><legend class="label">"Open the app"</legend>
                            <ConfigInput label="Deep link scheme".to_string() id="wc-app_scheme".to_string() value=f.app_scheme.clone() hint="Your app must register this URL scheme and pass the link to the SDK's redeemWebPurchase. Customers who paid without signing in get the purchase when the app opens it.".to_string() on_input=Callback::new(move |value: String| form.update(|form| form.app_scheme = value.to_lowercase())) />
                            <div class="field"><span class="flabel">"Redemption link"</span><crate::pages::settings_bits::CopyField value=format!("{}://redeem_web_purchase?redemption_token=…", if f.app_scheme.trim().is_empty() { "yourapp" } else { f.app_scheme.trim() }) label="redemption link format".to_string() /></div>
                            <div class="cols">
                                <ConfigInput label="App Store URL".to_string() id="wc-app_store_url".to_string() value=f.app_store_url.clone() placeholder="https://apps.apple.com/app/id…".to_string() hint="Shown on the success page for people without the app.".to_string() on_input=Callback::new(move |value| form.update(|form| form.app_store_url = value)) />
                                <ConfigInput label="Google Play URL".to_string() id="wc-play_store_url".to_string() value=f.play_store_url.clone() placeholder="https://play.google.com/store/apps/details?id=…".to_string() on_input=Callback::new(move |value| form.update(|form| form.play_store_url = value)) />
                                <ConfigInput label="Redemption link lifetime (hours)".to_string() id="wc-hours".to_string() value=f.redemption_link_hours.clone() hint="After this the link expires and the SDK asks for a new one, which is emailed.".to_string() on_input=Callback::new(move |value| form.update(|form| form.redemption_link_hours = value)) />
                            </div>
                        </fieldset>
                        {move || save_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                    </form>
                }
            })}
        </crate::components::ui::Dialog>
    }
}

#[derive(Clone, Default)]
struct WebConfigForm {
    app_name: String,
    logo_url: String,
    theme: web_lib::Theme,
    terms_url: String,
    privacy_url: String,
    support_email: String,
    success_mode: String,
    success_redirect_url: String,
    success_title: String,
    success_body: String,
    cancel_url: String,
    app_scheme: String,
    app_store_url: String,
    play_store_url: String,
    redemption_link_hours: String,
}

impl WebConfigForm {
    fn from(config: &WebConfig) -> Self {
        Self {
            app_name: config.app_name.clone(),
            logo_url: config.logo_url.clone().unwrap_or_default(),
            theme: config.theme.clone(),
            terms_url: config.terms_url.clone().unwrap_or_default(),
            privacy_url: config.privacy_url.clone().unwrap_or_default(),
            support_email: config.support_email.clone().unwrap_or_default(),
            success_mode: config
                .success_mode
                .clone()
                .unwrap_or_else(|| "show_redemption".to_string()),
            success_redirect_url: config.success_redirect_url.clone().unwrap_or_default(),
            success_title: config.success_title.clone().unwrap_or_default(),
            success_body: config.success_body.clone().unwrap_or_default(),
            cancel_url: config.cancel_url.clone().unwrap_or_default(),
            app_scheme: config.app_scheme.clone(),
            app_store_url: config.app_store_url.clone().unwrap_or_default(),
            play_store_url: config.play_store_url.clone().unwrap_or_default(),
            redemption_link_hours: config.redemption_link_hours.to_string(),
        }
    }

    fn body(&self) -> serde_json::Value {
        let opt = |value: &str| (!value.trim().is_empty()).then(|| value.trim().to_string());
        serde_json::json!({
            "app_name": opt(&self.app_name),
            "logo_url": opt(&self.logo_url),
            "theme": self.theme,
            "terms_url": opt(&self.terms_url),
            "privacy_url": opt(&self.privacy_url),
            "support_email": opt(&self.support_email),
            "success_mode": self.success_mode,
            "success_redirect_url": opt(&self.success_redirect_url),
            "success_title": opt(&self.success_title),
            "success_body": opt(&self.success_body),
            "cancel_url": opt(&self.cancel_url),
            "app_scheme": opt(&self.app_scheme),
            "app_store_url": opt(&self.app_store_url),
            "play_store_url": opt(&self.play_store_url),
            "redemption_link_hours": self.redemption_link_hours.parse::<i64>().unwrap_or(24),
        })
    }
}

#[component]
fn ConfigInput(
    label: String,
    id: String,
    value: String,
    #[prop(optional, into)] placeholder: Option<String>,
    #[prop(optional, into)] hint: Option<String>,
    on_input: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="field">
            <label for=id.clone()>{label}</label>
            <input id=id class="input" placeholder=placeholder.unwrap_or_default() value=value on:input=move |event| on_input.run(event_target_value(&event)) />
            {hint.map(|hint| view! { <span class="hint">{hint}</span> })}
        </div>
    }
}

#[component]
fn WebProductDialog(
    project_id: String,
    app_id: String,
    providers: Vec<web_lib::Provider>,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let app = RwSignal::new(app_id);
    let name = RwSignal::new(String::new());
    let kind = RwSignal::new("subscription".to_string());
    let amount = RwSignal::new(String::new());
    let currency = RwSignal::new("USD".to_string());
    let duration = RwSignal::new("P1M".to_string());
    let trial = RwSignal::new(String::new());
    let mode = RwSignal::new("create".to_string());
    let price_id = RwSignal::new(String::new());
    let entitlements = RwSignal::new(Vec::<web_lib::Entitlement>::new());
    let selected = RwSignal::new(Vec::<String>::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_fetch = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_fetch.clone();
        spawn_local(async move {
            if let Ok(items) = web_lib::entitlements(&project).await {
                if items.len() == 1 {
                    selected.set(vec![items[0].id.clone()]);
                }
                entitlements.set(items);
            }
        });
    });
    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        if name.get_untracked().trim().is_empty() {
            error.set(Some(
                "Give the product a name, for example Pro monthly.".to_string(),
            ));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let app_id = app.get_untracked();
        let path = format!(
            "/v2/projects/{project}/apps/{}/web_products",
            crate::fmt::encode_uri_component(&app_id)
        );
        let body = serde_json::json!({
            "display_name": name.get_untracked().trim(),
            "type": kind.get_untracked(),
            "entitlement_ids": selected.get_untracked(),
            "stripe_price_id": (mode.get_untracked() == "link").then(|| price_id.get_untracked().trim().to_string()),
            "price": (mode.get_untracked() == "create").then(|| serde_json::json!({ "amount": amount.get_untracked().parse::<f64>().unwrap_or(0.0), "currency": currency.get_untracked() })),
            "duration": (mode.get_untracked() == "create" && kind.get_untracked() == "subscription").then(|| duration.get_untracked()),
            "trial_days": trial.get_untracked().trim().parse::<i64>().ok(),
        });
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(&path, &body).await {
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
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Creating in Stripe…" } else { "Create product" }}</button>
    }.into_any();
    view! {
        <crate::components::ui::Dialog title="Create web product" footer=footer on_close=on_close>
            <form class="stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                {(providers.len() > 1).then(|| view! {
                    <div class="field">
                        <label for="wp-app">"Stripe app"</label>
                        <select id="wp-app" class="select" prop:value=move || app.get() on:change=move |event| app.set(event_target_value(&event))>
                            {providers.iter().map(|provider| view! { <option value=provider.id.clone()>{provider.name.clone()}</option> }).collect_view()}
                        </select>
                    </div>
                })}
                <div class="seg" role="group" aria-label="Price source">
                    <button type="button" aria-pressed=move || (mode.get() == "create").to_string() on:click=move |_| mode.set("create".to_string())>"Create in Stripe"</button>
                    <button type="button" aria-pressed=move || (mode.get() == "link").to_string() on:click=move |_| mode.set("link".to_string())>"Link an existing Stripe price"</button>
                </div>
                <div class="field"><label for="wp-name">"Name"</label><input id="wp-name" class="input" maxlength="120" placeholder="Pro monthly" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) /><span class="hint">"Customers see it on the checkout and in Stripe receipts."</span></div>
                <div class="field"><label for="wp-type">"Type"</label><select id="wp-type" class="select" prop:value=move || kind.get() on:change=move |event| kind.set(event_target_value(&event))><option value="subscription">"Subscription (renews every period)"</option><option value="non_consumable">"One-time (owned forever)"</option><option value="consumable">"Consumable (bought again and again)"</option></select></div>
                {move || if mode.get() == "create" {
                    view! {
                        <div class="cols">
                            <div class="field"><label for="wp-amount">"Price"</label><input id="wp-amount" class="input mono" placeholder="9.99" prop:value=move || amount.get() on:input=move |event| amount.set(event_target_value(&event)) /></div>
                            <div class="field"><label for="wp-currency">"Currency"</label><select id="wp-currency" class="select" prop:value=move || currency.get() on:change=move |event| currency.set(event_target_value(&event))>{["USD","EUR","GBP","CAD","AUD","JPY","CHF","SEK","BRL","INR"].into_iter().map(|code| view! { <option value=code>{code}</option> }).collect_view()}</select></div>
                        </div>
                        {move || (kind.get() == "subscription").then(|| view! {
                            <div class="field"><label for="wp-period">"Billing period"</label><select id="wp-period" class="select" prop:value=move || duration.get() on:change=move |event| duration.set(event_target_value(&event))>{web_lib::WEB_DURATIONS.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}</select></div>
                        })}
                    }.into_any()
                } else {
                    view! { <div class="field"><label for="wp-price-id">"Stripe price ID"</label><input id="wp-price-id" class="input mono" placeholder="price_…" prop:value=move || price_id.get() on:input=move |event| price_id.set(event_target_value(&event)) /></div> }.into_any()
                }}
                {move || (kind.get() == "subscription").then(|| view! {
                    <div class="field"><label for="wp-trial">"Free trial (days)"</label><input id="wp-trial" class="input mono" placeholder="7" prop:value=move || trial.get() on:input=move |event| trial.set(event_target_value(&event)) /><span class="hint">"Optional. Leave empty for no trial."</span></div>
                })}
                <fieldset class="wc-sec"><legend class="flabel">"Entitlements"</legend>
                    <div class="wb-checks">
                        {entitlements.get().into_iter().map(|entitlement| {
                            let id = entitlement.id.clone();
                            view! {
                                <label class="check">
                                    <input type="checkbox" prop:checked=selected.get().contains(&id) on:change=move |event| {
                                        let id = entitlement.id.clone();
                                        if event_target_checked(&event) {
                                            selected.update(|ids| ids.push(id));
                                        } else {
                                            selected.update(|ids| ids.retain(|item| item != &id));
                                        }
                                    } />
                                    <span><b>{entitlement.display_name.clone()}</b><small class="mono">{entitlement.lookup_key.clone()}</small></span>
                                </label>
                            }
                        }).collect_view()}
                    </div>
                </fieldset>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </crate::components::ui::Dialog>
    }
}
