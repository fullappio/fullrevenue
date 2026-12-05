//! App configuration, read-only first slice, ported from
//! `apps/dashboard/src/pages/setup/AppConfig.tsx`: the header, the setup checklist, the app details,
//! the store credentials and notification status, the public key, the SDK setup tabs and the sample
//! apps. The write form (saving, checking credentials, test purchases, import and delete) is a later
//! block; the controls keep React's markup and are inert.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::Field;
use crate::fmt;
use crate::pages::catalog::{price_label, Product};
use crate::pages::settings_bits::{CopyButton, CopyField, StatusLine};
use crate::pages::setup_lib::{self, api_origin, store, App, PublicKey, SampleApp, StoreSettings};
use crate::pages::setup_ui::{Check, Disclosure, FileDrop, KeyValue, SdkSetup, SecretText};
use crate::pages::shell::Shell;

#[component]
pub fn AppDetailPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let app = read.get("app_id").unwrap_or_default();
            drop(read);
            view! { <AppDetailRoute project_id=project app_id=app /> }
        }}
    }
}

#[component]
fn AppDetailRoute(project_id: String, app_id: String) -> impl IntoView {
    let app = RwSignal::new(None::<App>);
    let app_error = RwSignal::new(None::<String>);
    let settings = RwSignal::new(None::<StoreSettings>);
    let settings_error = RwSignal::new(None::<String>);
    let key = RwSignal::new(None::<Option<PublicKey>>);
    let products = RwSignal::new(Vec::<Product>::new());

    let project_for_app = project_id.clone();
    let app_for_load = app_id.clone();
    Effect::new(move |_| {
        let project = project_for_app.clone();
        let app_id_for_load = app_for_load.clone();
        spawn_local(async move {
            match setup_lib::app(&project, &app_id_for_load).await {
                Ok(found) => app.set(Some(found)),
                Err(failure) => app_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_settings = project_id.clone();
    let app_for_settings = app_id.clone();
    Effect::new(move |_| {
        let project = project_for_settings.clone();
        let app = app_for_settings.clone();
        spawn_local(async move {
            match setup_lib::store_settings(&project, &app).await {
                Ok(found) => settings.set(Some(found)),
                Err(failure) => settings_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_key = project_id.clone();
    let app_for_key = app_id.clone();
    Effect::new(move |_| {
        let project = project_for_key.clone();
        let app = app_for_key.clone();
        spawn_local(async move {
            match setup_lib::public_key(&project, &app).await {
                Ok(found) => key.set(Some(found)),
                Err(_) => key.set(Some(None)),
            }
        });
    });
    let project_for_products = project_id.clone();
    let app_for_products = app_id.clone();
    Effect::new(move |_| {
        let project = project_for_products.clone();
        let app = app_for_products.clone();
        spawn_local(async move {
            if let Ok(found) = setup_lib::products(&project, &app).await {
                products.set(found);
            }
        });
    });

    Effect::new(move |_| {
        if let Some(app) = app.get() {
            if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                document.set_title(&format!("{} · FullRevenue", app.name));
            }
        }
    });

    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_crumbs}/apps")>"Apps"</a>
            <span>"/"</span>
            <b class="cat-crumb">{move || app.get().map(|app| app.name).unwrap_or_else(|| "App".to_string())}</b>
        </>
    }
    .into_any();
    view! {
        <Shell title="App" project_id=project_for_shell crumbs=crumbs>
            {move || {
                if app_error.get().is_some() {
                    return view! {
                        <div class="page narrow">
                            <div class="empty">
                                <h3>"This app does not exist"</h3>
                                <p>"It may have been deleted, or it belongs to another project."</p>
                                <a class="btn btn-line" href=format!("/projects/{project_id}/apps")>"Back to apps"</a>
                            </div>
                        </div>
                    }.into_any();
                }
                let app_now = app.get();
                let settings_now = settings.get();
                if app_now.is_none() || (settings_now.is_none() && settings_error.get().is_none()) {
                    return view! { <div class="page narrow"><div class="panel pb subtle">"Loading app…"</div></div> }.into_any();
                }
                if let Some(message) = settings_error.get() {
                    return view! {
                        <div class="page narrow"><div class="banner err" role="alert">"The store settings could not be loaded: "{message}</div></div>
                    }.into_any();
                }
                let app_now = app_now.unwrap();
                let settings_now = settings_now.unwrap();
                let products_now = products.get();
                let key_now = key.get().flatten();
                view! { <AppView app=app_now settings=settings_now key=key_now products=products_now /> }.into_any()
            }}
        </Shell>
    }
}

#[component]
fn Section(
    id: String,
    title: String,
    #[prop(optional)] tag: Option<AnyView>,
    children: Children,
) -> impl IntoView {
    view! {
        <section class="panel" id=id.clone() aria-labelledby=format!("{id}-h")>
            <div class="ph"><b id=format!("{id}-h")>{title}</b>{tag}</div>
            <div class="pb stack">{children()}</div>
        </section>
    }
}

fn store_name(kind: &str) -> &'static str {
    match kind {
        "play_store" => "Google",
        "amazon" => "Amazon",
        "stripe" => "Stripe",
        "paddle" => "Paddle",
        "roku" => "Roku",
        "galaxy" => "Samsung",
        _ => "Apple",
    }
}

fn credential_name(kind: &str) -> &'static str {
    match kind {
        "app_store" | "mac_app_store" => "In-app purchase key",
        "play_store" | "galaxy" => "Service account",
        "amazon" => "Shared key",
        "paddle" => "Paddle API key",
        "roku" => "Roku Pay API key",
        _ => "Stripe account",
    }
}

fn notification_name(kind: &str) -> &'static str {
    match kind {
        "app_store" | "mac_app_store" => "Server notifications",
        "play_store" => "Real-time developer notifications",
        "amazon" => "Real-time Notifications",
        "paddle" => "Paddle notifications",
        "roku" => "Roku push notifications",
        "galaxy" => "Server notifications",
        _ => "Stripe webhooks",
    }
}

fn credentials_ok(kind: &str, settings: &StoreSettings) -> bool {
    let c = &settings.credentials;
    match kind {
        "app_store" | "mac_app_store" => c.subscription_key.configured,
        "play_store" => c.play_service_account.configured,
        "amazon" => c.amazon_shared_secret.configured,
        "stripe" => {
            c.stripe_secret_key.configured
                || settings
                    .stripe
                    .as_ref()
                    .and_then(|stripe| stripe.connection.as_deref())
                    == Some("stripe_connect")
        }
        "paddle" => c.paddle_api_key.configured,
        "roku" => c.roku_api_key.configured,
        "galaxy" => c.galaxy_service_account.configured,
        _ => false,
    }
}

fn importable(kind: &str) -> bool {
    matches!(
        kind,
        "app_store" | "mac_app_store" | "play_store" | "stripe" | "paddle" | "galaxy"
    )
}

fn random_test_user() -> String {
    let mut value = js_sys::Math::random().fract();
    let alphabet = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut digits = String::new();
    for _ in 0..8 {
        value *= 36.0;
        let digit = value.floor() as usize;
        digits.push(alphabet[digit.min(35)] as char);
        value -= digit as f64;
    }
    format!("test_user_{}", &digits[..6])
}

#[component]
fn AppView(
    app: App,
    settings: StoreSettings,
    key: Option<PublicKey>,
    products: Vec<Product>,
) -> impl IntoView {
    let kind = app.kind.clone();
    let apple = kind == "app_store" || kind == "mac_app_store";
    let google = kind == "play_store";
    let amazon = kind == "amazon";
    let stripe = kind == "stripe";
    let paddle = kind == "paddle";
    let roku = kind == "roku";
    let galaxy = kind == "galaxy";
    let test = kind == "test_store";
    let server = stripe || paddle;
    let info = store(&kind);
    let origin = if settings.api_origin.is_empty() {
        api_origin()
    } else {
        settings.api_origin.clone()
    };
    let key_value = key.as_ref().map(|key| key.key.clone()).unwrap_or_default();
    let creds_ok = credentials_ok(&kind, &settings);
    let program_enrolled = settings
        .small_business_program
        .as_ref()
        .and_then(|program| program.get("enrolled"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let connected = settings
        .stripe
        .as_ref()
        .and_then(|stripe| stripe.connection.as_deref())
        == Some("stripe_connect");
    let app_for_head = app.clone();
    let kind_for_head = kind.clone();
    let settings_for_details = settings.clone();
    let settings_for_checklist = settings.clone();
    let key_for_more = key_value.clone();
    let kind_for_sdk = kind.clone();
    let kind_for_other = kind.clone();
    let kind_for_notifications = kind.clone();
    let app_for_url = app.clone();
    let import = importable(&kind);
    let has_store_id = matches!(
        kind.as_str(),
        "app_store" | "mac_app_store" | "play_store" | "amazon" | "galaxy"
    );
    let sdk_intro = sdk_intro(&kind);

    view! {
        <div class="page narrow">
            <div class="head">
                <div>
                    <h1>{app_for_head.name.clone()}</h1>
                    <p class="hrow">
                        {store(&kind_for_head).label}" · "
                        <span class="copy">
                            <span>{app_for_head.id.clone()}</span>
                            <CopyButton value=app_for_head.id.clone() label="Copy app ID".to_string() />
                        </span>
                    </p>
                </div>
                {import.then(|| view! {
                    <div class="actions">
                        <button type="button" class="btn btn-line"><Icon name="download" />"Import products"</button>
                    </div>
                })}
            </div>
            {(!test).then(|| {
                let verified = [creds_ok, settings_for_checklist.last_notification_at.is_some()].iter().filter(|value| **value).count();
                let credentials_label = credential_name(&kind);
                let notif_label = notification_name(&kind);
                let credentials_text = if creds_ok {
                    if connected { "is connected with Stripe Connect.".to_string() } else { "is saved.".to_string() }
                } else if stripe {
                    "is not connected yet. Connect with Stripe, or add a restricted key. FullRevenue needs it to check purchases with Stripe.".to_string()
                } else {
                    format!("is missing. FullRevenue needs it to check purchases with {}.", store_name(&kind))
                };
                let sdk_text = if server {
                    format!(": post each new {} to /v1/receipts with this app's key.", if paddle { "subscription or transaction" } else { "subscription or Checkout Session" })
                } else {
                    ": set the proxy URL and this app's key in your app, then make a sandbox purchase.".to_string()
                };
                view! {
                    <section class="panel" aria-label="Setup checklist">
                        <div class="ph"><b>"Setup checklist"</b><span class="link">{format!("{verified} of 2 verified")}</span></div>
                        <div class="pb stack tight">
                            <StatusLine tone=if creds_ok { "ok" } else { "bad" }>
                                <a class="linkish" href="#credentials">{credentials_label}</a>" "{credentials_text}
                            </StatusLine>
                            <StatusLine tone=if settings_for_checklist.last_notification_at.is_some() { "ok" } else { "idle" }>
                                <a class="linkish" href=if connected { "#credentials" } else { "#notifications" }>{notif_label}</a>
                                {if settings_for_checklist.last_notification_at.is_some() {
                                    format!(" arrive (last {}).", fmt::ago(settings_for_checklist.last_notification_at.unwrap_or(0.0), js_sys::Date::now()))
                                } else {
                                    " have not arrived yet.".to_string()
                                }}
                            </StatusLine>
                            <StatusLine tone="idle">
                                {if server {
                                    view! { <a class="linkish" href="#sdk">"Your backend"</a> }.into_any()
                                } else {
                                    view! { <a class="linkish" href="#sdk">"SDK"</a> }.into_any()
                                }}
                                {sdk_text}
                            </StatusLine>
                        </div>
                    </section>
                }
            })}
            <Section id="details".to_string() title="App details".to_string()>
                <div class="cols">
                    <div class="field">
                        <label for="app-name">"App name"</label>
                        <input id="app-name" class="input" maxlength="255" value=app.name.clone() />
                    </div>
                    {has_store_id.then(|| {
                        let store_id = setup_lib::store_id(&app).unwrap_or_default();
                        let hint = if apple {
                            "In Xcode: your target → General → Bundle Identifier."
                        } else if amazon {
                            "Your app's package name in the Amazon Appstore Console."
                        } else if galaxy {
                            "Your app's package name in Samsung Seller Portal."
                        } else {
                            "Shown under your app's name in Play Console."
                        };
                        view! {
                            <div class="field">
                                <label for="f-storeId">{info.id_label.unwrap_or("Store ID")}</label>
                                <input id="f-storeId" class="input mono" spellcheck="false" value=store_id />
                                <span class="hint">{hint}</span>
                            </div>
                        }
                    })}
                </div>
                {apple.then(|| app.custom_url_scheme.clone()).flatten().map(|scheme| view! {
                    <div class="field">
                        <label for="url-scheme">"Custom URL scheme"</label>
                        <CopyField value=scheme label="URL scheme".to_string() />
                        <span class="hint">"Register this URL scheme in your app so paywall previews and purchase links can open it."</span>
                    </div>
                })}
            </Section>
            {test.then(|| view! {
                <>
                    <Section id="test-store".to_string() title="Nothing to configure".to_string()>
                        <p class="section-sub">"Test Store purchases never reach Apple or Google and never charge anyone. They count as sandbox data, so they stay out of your production numbers. Put this app's key in a debug build, or send a purchase from here."</p>
                    </Section>
                    <Section id="test-purchase".to_string() title="Send a test purchase".to_string()>
                        <TestPurchase products=products.clone() />
                    </Section>
                </>
            })}
            {apple.then(|| view! {
                <AppleCredentials settings=settings_for_details.clone() />
            })}
            {google.then(|| view! {
                <GoogleCredentials settings=settings_for_details.clone() />
            })}
            {amazon.then(|| view! {
                <AmazonCredentials settings=settings_for_details.clone() />
            })}
            {(stripe || paddle || roku || galaxy).then(|| view! {
                <OtherCredentials kind=kind_for_other.clone() settings=settings_for_details.clone() />
            })}
            {(!test).then(|| settings.notification_url.clone()).flatten().map(|url| view! {
                <Notifications kind=kind_for_notifications.clone() settings=settings.clone() url=url />
            })}
            <section class="panel" aria-label="More settings">
                <div class="ph"><b>"More settings"</b></div>
                {apple.then(|| view! {
                    <>
                        <Disclosure title="Refund request handling".to_string() sub="Lifecycle › Refund control".to_string()>
                            <p>"When a customer asks Apple for a refund, Apple asks the developer for usage data. FullRevenue answers these consumption requests with your policies. "<a href="/lifecycle/refund-control">"Set up Refund control"</a>"."</p>
                        </Disclosure>
                        <Disclosure title="Apple Retention Messaging API".to_string() sub="Lifecycle › Retention".to_string()>
                            <p>"Show a retention message or offer inside Apple's cancellation sheet. "<a href="/lifecycle/retention">"Set up retention messages"</a>"."</p>
                        </Disclosure>
                        <Disclosure title="StoreKit subscription offer key".to_string() sub="Uses the In-App Purchase key".to_string()>
                            <p>"Promotional offers are signed on the server with the In-App Purchase key above, so the SDK's promotional offers work without your own backend."</p>
                        </Disclosure>
                        <Disclosure title="StoreKit testing in Xcode".to_string() sub=if settings.credentials.xcode_certificate.configured { "Certificate saved" } else { "For purchases made in the simulator" }.to_string()>
                            <p>"Purchases made with a StoreKit Configuration file in Xcode are signed by Xcode, not Apple. To accept them, export the certificate in Xcode (Debug → StoreKit → Manage Transactions → Editor → Save Public Certificate) and paste it here as PEM text."</p>
                            <div class="field">
                                <label for="f-xcodeCert">"StoreKit test certificate"</label>
                                <textarea id="f-xcodeCert" class="textarea" rows="4" placeholder="-----BEGIN CERTIFICATE-----"></textarea>
                            </div>
                            <Check checked=settings.allow_unsigned_receipts label="Allow unsigned receipts (development only)".to_string() />
                        </Disclosure>
                        <Disclosure title="Apple Small Business Program".to_string() sub=if program_enrolled { "Enrolled: 15% commission in these dates" } else { "Not enrolled: 30% commission" }.to_string()>
                            <p>"Dates are edited with the write form in a later block."</p>
                        </Disclosure>
                        <Disclosure title="App-specific shared secret (legacy)".to_string() sub=if settings.credentials.shared_secret.configured { "Saved" } else { "Only for old StoreKit 1 receipts" }.to_string()>
                            <p>"Only needed for StoreKit 1 receipts from old app versions. Find it in App Store Connect → your app → App Information → App-Specific Shared Secret → Manage."</p>
                            {if settings.credentials.shared_secret.configured {
                                view! { <Saved>{"A shared secret is saved."}</Saved> }.into_any()
                            } else {
                                view! {
                                    <div class="field">
                                        <label for="f-sharedSecret">"Shared secret"</label>
                                        <input id="f-sharedSecret" class="input mono" type="password" autocomplete="off" />
                                    </div>
                                }.into_any()
                            }}
                        </Disclosure>
                    </>
                })}
                {amazon.then(|| view! {
                    <Disclosure title="Amazon Small Business Accelerator Program".to_string() sub="Not enrolled: 30% commission".to_string()>
                        <p>"Dates are edited with the write form in a later block."</p>
                    </Disclosure>
                })}
                {google.then(|| view! {
                    <Disclosure title="Google Play service fee".to_string() sub="15% subscriptions · 15% on the first $1M a year".to_string()>
                        <p>"Proceeds use Google Play's reduced service fee, as RevenueCat assumes: 15% on every subscription, and 15% on one-time purchases until this app's sales reach $1M in a calendar year, then 30% for the rest of that year. Under Google's 2026 fees, a one-time purchase above $1M from a customer who first installed the app after the new fees started in their region is 25%. Nothing to set up; to get the 15% tier from Google, link your account group in Play Console."</p>
                    </Disclosure>
                })}
                <Disclosure title="Public API key".to_string() sub="The key your app passes to the SDK".to_string() default_open=test>
                    {if key_for_more.is_empty() {
                        view! { <span class="subtle">"Loading…"</span> }.into_any()
                    } else {
                        view! { <SecretText value=key_for_more.clone() label="public SDK key".to_string() /> }.into_any()
                    }}
                    <p>{if server { "Use this key in your backend's posts to /v1/receipts. It can only read and post purchases for this app's customers." } else { "Public keys are safe to ship in your app. They can only read and post purchases for this app's customers." }}</p>
                </Disclosure>
            </section>
            <Section id="sdk".to_string() title=if server { "Send purchases from your backend".to_string() } else { "SDK setup".to_string() }>
                <p class="section-sub">{sdk_intro}</p>
                {(!key_value.is_empty()).then(|| view! {
                    <SdkSetup kind=kind_for_sdk.clone() origin=origin.clone() public_key=key_value.clone() />
                })}
            </Section>
            {(!settings.sample_apps.is_empty()).then(|| view! {
                <Section id="sample-app".to_string() title="Test your setup with the sample app".to_string()>
                    <p class="section-sub">{if test {
                        "A small paywall app with this Test Store key and this server already filled in. Run a debug build and buy: no store account needed, and the purchase shows up under Customers as sandbox data."
                    } else {
                        "A small paywall app with this app's key and this server already filled in. Set your bundle ID or package name, run it on a sandbox account and buy: the purchase shows up under Customers."
                    }}</p>
                    <SampleApps list=settings.sample_apps.clone() />
                </Section>
            })}
            <KeyValue rows=vec![(
                "REST API identifier".to_string(),
                view! {
                    <span class="copy">
                        <span>{app_for_url.id.clone()}</span>
                        <CopyButton value=app_for_url.id.clone() label="Copy REST API identifier".to_string() />
                    </span>
                }.into_any(),
            )] />
            <section class="panel danger">
                <div class="ph"><b>"Delete app"</b></div>
                <div class="pb hrow between">
                    <p class="section-sub">"Deletes this app, its products and its SDK key. Apps using the key stop working. Purchases already recorded stay in customer history."</p>
                    <button type="button" class="btn btn-danger"><Icon name="trash" />"Delete app"</button>
                </div>
            </section>
        </div>
    }
}

#[component]
fn Saved(children: Children) -> impl IntoView {
    view! {
        <div class="saved">
            <span><i class="dot ok"></i>{children()}</span>
            <button type="button" class="btn btn-line">"Replace"</button>
        </div>
    }
}

#[component]
fn TestPurchase(products: Vec<Product>) -> impl IntoView {
    let user = RwSignal::new(random_test_user());
    let chosen = RwSignal::new(
        products
            .first()
            .map(|product| product.id.clone())
            .unwrap_or_default(),
    );
    let products_for_options = products.clone();
    let chosen_product = move || {
        let chosen = chosen.get();
        products
            .iter()
            .find(|product| product.id == chosen)
            .cloned()
    };
    view! {
        <div class="stack">
            <div class="cols">
                <div class="field">
                    <label for="tp-user">"App user ID"</label>
                    <input id="tp-user" class="input mono" prop:value=move || user.get() on:input=move |event| user.set(event_target_value(&event)) />
                    <span class="hint">"Who buys. A new ID creates a new customer."</span>
                </div>
                <div class="field">
                    <label for="tp-product">"Product"</label>
                    <select id="tp-product" class="select" prop:value=move || chosen.get() on:change=move |event| chosen.set(event_target_value(&event))>
                        {products_for_options.iter().map(|product| {
                            let label = product_option_label(product);
                            view! { <option value=product.id.clone()>{label}</option> }
                        }).collect_view()}
                    </select>
                    {move || chosen_product().map(|product| view! {
                        <span class="hint">{match product.indicative_price.as_ref() {
                            Some(price) => format!("The purchase records {}, the product's Test Store price.", price_label(price.amount_micros, &price.currency)),
                            None => "This product has no Test Store price, so the purchase records $0.00.".to_string(),
                        }}</span>
                    })}
                </div>
            </div>
            <div><button type="button" class="btn btn-dark"><Icon name="send" />"Send a test purchase"</button></div>
        </div>
    }
}

fn product_option_label(product: &Product) -> String {
    let name = match product.display_name.as_deref() {
        Some(display) if !display.is_empty() && display != product.store_identifier => {
            format!("{display} ({})", product.store_identifier)
        }
        _ => product.store_identifier.clone(),
    };
    match product.indicative_price.as_ref() {
        Some(price) => format!(
            "{name} · {}",
            price_label(price.amount_micros, &price.currency)
        ),
        None => format!("{name} · no price"),
    }
}

#[component]
fn AppleCredentials(settings: StoreSettings) -> impl IntoView {
    let key = settings.credentials.subscription_key.clone();
    let asc = settings.credentials.app_store_connect_api_key.clone();
    let replace_key = key.configured;
    view! {
        <>
            <Section id="credentials".to_string() title="In-app purchase key".to_string() tag=view! { <span class="tag gold">"Required"</span> }.into_any()>
                <p class="section-sub">"FullRevenue uses this key to ask Apple for each customer's purchases, renewals and refunds. StoreKit 2 purchases cannot be checked without it."</p>
                <ol class="steps">
                    <li>"Open "<a href="https://appstoreconnect.apple.com/access/integrations/api/subs" target="_blank" rel="noreferrer">"App Store Connect → Users and Access → Integrations → In-App Purchase"</a>"."</li>
                    <li>"Click "<b>"+"</b>", name the key (for example FullRevenue), and click "<b>"Generate"</b>"."</li>
                    <li>"Click "<b>"Download"</b>" next to the key. Apple lets you download the .p8 file only once, so keep a copy."</li>
                    <li>"Drop the file below. The key ID fills in from the file name. Copy the "<b>"Issuer ID"</b>" shown above the keys list."</li>
                </ol>
                {if replace_key {
                    view! {
                        <div class="saved">
                            <span><i class="dot ok"></i>"Key "<span class="mono">{key.key_id.clone().unwrap_or_default()}</span>" is saved. The private key is never shown again."</span>
                            <button type="button" class="btn btn-line">"Replace key"</button>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <Field label="P8 key file" html_for="f-p8">
                            <FileDrop id="f-p8".to_string() accept=".p8,.pem,.txt".to_string() prompt="Drop the .p8 file from App Store Connect here.".to_string() />
                        </Field>
                    }.into_any()
                }}
                <div class="cols">
                    <div class="field">
                        <label for="f-keyId">"Key ID"</label>
                        <input id="f-keyId" class="input mono" maxlength="10" placeholder="4F7XK7KYF8" spellcheck="false" value=key.key_id.clone().unwrap_or_default() />
                        <span class="hint">"10 characters, next to the key's name."</span>
                    </div>
                    <div class="field">
                        <label for="f-issuerId">"Issuer ID"</label>
                        <input id="f-issuerId" class="input mono" placeholder="69a6de94-014f-47e3-e053-5b8c7c11a4d1" spellcheck="false" value=key.issuer_id.clone().unwrap_or_default() />
                        <span class="hint">"Above the keys list in App Store Connect."</span>
                    </div>
                </div>
                <div class="hrow">
                    <button type="button" class="btn btn-line" disabled=!replace_key><Icon name="refresh" />"Check credentials"</button>
                </div>
            </Section>
            <Section id="asc".to_string() title="App Store Connect API key".to_string() tag=view! { <span class="tag muted">"Optional"</span> }.into_any()>
                <p class="section-sub">"A separate key with the App Manager role. FullRevenue uses it to import your products from App Store Connect (Import products, above), to create products there and to change their prices. Create it in "<a class="linkish" href="https://appstoreconnect.apple.com/access/integrations/api" target="_blank" rel="noreferrer">"Users and Access → Integrations → App Store Connect API"</a>"."</p>
                {if asc.configured {
                    view! {
                        <div class="saved">
                            <span><i class="dot ok"></i>"Key "<span class="mono">{asc.key_id.clone().unwrap_or_default()}</span>" is saved."</span>
                            <button type="button" class="btn btn-line">"Replace key"</button>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <Field label="P8 key file" html_for="f-ascP8">
                            <FileDrop id="f-ascP8".to_string() accept=".p8,.pem,.txt".to_string() prompt="Drop the App Store Connect API .p8 file here.".to_string() />
                        </Field>
                    }.into_any()
                }}
                <div class="cols">
                    <div class="field">
                        <label for="f-ascKeyId">"Key ID"</label>
                        <input id="f-ascKeyId" class="input mono" maxlength="10" value=asc.key_id.clone().unwrap_or_default() />
                    </div>
                    <div class="field">
                        <label for="f-ascIssuerId">"Issuer ID"</label>
                        <input id="f-ascIssuerId" class="input mono" value=asc.issuer_id.clone().unwrap_or_default() />
                    </div>
                </div>
                <div class="field">
                    <label for="f-vendor">"Vendor number"</label>
                    <input id="f-vendor" class="input mono" inputmode="numeric" value=asc.vendor_number.clone().unwrap_or_default() />
                    <span class="hint">"Top left of Payments and Financial Reports in App Store Connect."</span>
                </div>
                <div class="hrow">
                    <button type="button" class="btn btn-line" disabled=true><Icon name="refresh" />"Check credentials"</button>
                </div>
            </Section>
        </>
    }
}

#[component]
fn GoogleCredentials(settings: StoreSettings) -> impl IntoView {
    let account = settings.credentials.play_service_account.clone();
    view! {
        <Section id="credentials".to_string() title="Service account credentials".to_string() tag=view! { <span class="tag gold">"Required"</span> }.into_any()>
            <p class="section-sub">"FullRevenue uses a Google Cloud service account to check purchases, acknowledge them (Google refunds purchases left unacknowledged for 3 days) and read refunds."</p>
            <ol class="steps">
                <li>"In "<a href="https://console.cloud.google.com/apis/library/androidpublisher.googleapis.com" target="_blank" rel="noreferrer">"Google Cloud"</a>", enable the "<b>"Google Play Android Developer API"</b>" for your project."</li>
                <li>"Under IAM → "<b>"Service accounts"</b>", create a service account. Open it, go to "<b>"Keys → Add key → JSON"</b>", and download the file."</li>
                <li>"In "<a href="https://play.google.com/console/developers/users-and-permissions" target="_blank" rel="noreferrer">"Play Console → Users and permissions"</a>", invite the service account's email with "<b>"View app information"</b>", "<b>"View financial data"</b>" and "<b>"Manage orders and subscriptions"</b>"."</li>
                <li>"Drop the JSON file below and check it. New Play Console permissions can take up to 36 hours to apply."</li>
            </ol>
            {if account.configured {
                view! {
                    <div class="saved">
                        <span><i class="dot ok"></i>"Service account "<span class="mono">{account.client_email.clone().unwrap_or_default()}</span>" is saved."</span>
                        <button type="button" class="btn btn-line">"Replace file"</button>
                    </div>
                }.into_any()
            } else {
                view! {
                    <Field label="Service account JSON" html_for="f-sa">
                        <FileDrop id="f-sa".to_string() accept=".json,application/json".to_string() prompt="Drop the service account .json key file here.".to_string() />
                    </Field>
                }.into_any()
            }}
            <div class="hrow">
                <button type="button" class="btn btn-line" disabled=!account.configured><Icon name="refresh" />"Check credentials"</button>
            </div>
        </Section>
    }
}

#[component]
fn AmazonCredentials(settings: StoreSettings) -> impl IntoView {
    view! {
        <Section id="credentials".to_string() title="Amazon shared key".to_string() tag=view! { <span class="tag gold">"Required"</span> }.into_any()>
            <p class="section-sub">"FullRevenue sends every Amazon receipt to Amazon's Receipt Verification Service with this key, to check the purchase and read renewals and cancellations."</p>
            <ol class="steps">
                <li>"Sign in to the "<a href="https://developer.amazon.com/settings/console/sdk/shared-key" target="_blank" rel="noreferrer">"Amazon Developer Console → Settings → Identity"</a>"."</li>
                <li>"Copy the "<b>"Shared Key"</b>" and paste it below."</li>
                <li>"Check it. Amazon answers right away; a wrong key is reported here, never on a customer's purchase."</li>
            </ol>
            {if settings.credentials.amazon_shared_secret.configured {
                view! {
                    <div class="saved">
                        <span><i class="dot ok"></i>"A shared key is saved. It is never shown again."</span>
                        <button type="button" class="btn btn-line">"Replace key"</button>
                    </div>
                }.into_any()
            } else {
                view! {
                    <div class="field">
                        <label for="f-amazonSecret">"Shared key"</label>
                        <input id="f-amazonSecret" class="input mono" type="password" autocomplete="off" spellcheck="false" />
                    </div>
                }.into_any()
            }}
            <div class="hrow">
                <button type="button" class="btn btn-line" disabled=true><Icon name="refresh" />"Check credentials"</button>
            </div>
        </Section>
    }
}

#[component]
fn OtherCredentials(kind: String, settings: StoreSettings) -> impl IntoView {
    let title = credential_name(&kind);
    let description = match kind.as_str() {
        "stripe" => "FullRevenue reads subscriptions, invoices and Checkout Sessions from your own Stripe account with a restricted key. It never charges, refunds or changes anything in Stripe.",
        "paddle" => "FullRevenue reads subscriptions, transactions and refunds from your own Paddle account with a server-side API key. It never charges, refunds or changes anything in Paddle.",
        "roku" => "FullRevenue checks every Roku purchase with Roku Pay's web services, so nobody can unlock your channel with a made-up transaction.",
        _ => "FullRevenue reads subscriptions from Samsung with a Seller Portal service account, to check renewals, cancellations and refunds. One-time items are checked without it.",
    };
    let ok = credentials_ok(&kind, &settings);
    view! {
        <Section id="credentials".to_string() title=title.to_string() tag=view! { <span class="tag gold">"Required"</span> }.into_any()>
            <p class="section-sub">{description}</p>
            {if ok {
                view! {
                    <div class="saved">
                        <span><i class="dot ok"></i>"Credentials are saved. They are never shown again."</span>
                        <button type="button" class="btn btn-line">"Replace"</button>
                    </div>
                }.into_any()
            } else {
                view! {
                    <div class="field">
                        <label for="f-credential">"Credential"</label>
                        <input id="f-credential" class="input mono" type="password" autocomplete="off" spellcheck="false" />
                    </div>
                }.into_any()
            }}
            <div class="hrow">
                <button type="button" class="btn btn-line" disabled=!ok><Icon name="refresh" />"Check credentials"</button>
            </div>
        </Section>
    }
}

#[component]
fn Notifications(kind: String, settings: StoreSettings, url: String) -> impl IntoView {
    let name = store_name(&kind);
    let title = match kind.as_str() {
        "app_store" | "mac_app_store" => "Apple server-to-server notifications",
        "play_store" => "Real-time developer notifications",
        "amazon" => "Amazon Real-time Notifications",
        "stripe" => "Stripe webhooks",
        "paddle" => "Paddle notifications",
        "roku" => "Roku push notifications",
        _ => "Galaxy Store server notifications",
    };
    let description = match kind.as_str() {
        "app_store" | "mac_app_store" => "Apple tells FullRevenue about renewals, cancellations, billing problems and refunds as they happen. Without this, changes show up only when the app next opens.",
        "play_store" => "Google Play tells FullRevenue about renewals, cancellations, refunds and one-time purchases through a Pub/Sub push subscription.",
        "amazon" => "Amazon tells FullRevenue about renewals, cancellations and refunds of one-time purchases as they happen, through Amazon SNS. Every message's SNS signature is checked.",
        "stripe" => "Stripe tells FullRevenue about renewals, failed payments, cancellations and refunds. Every event's Stripe-Signature is checked with the signing secret.",
        "paddle" => "Paddle tells FullRevenue about renewals, failed payments, cancellations, pauses and refunds. Every notification's Paddle-Signature is checked with the destination's secret key. Notifications are needed for refunds of one-time purchases.",
        "roku" => "Roku tells FullRevenue about renewals, failed payments, cancellations, refunds and plan changes. Every push is signed by Roku and checked with Roku's published keys.",
        _ => "Samsung tells FullRevenue about renewals, cancellations, grace periods, plan changes and refunds as they happen. Notifications are needed for refunds of one-time items.",
    };
    let label = match kind.as_str() {
        "app_store" | "mac_app_store" => "Apple Server Notification URL",
        "play_store" => "Pub/Sub push endpoint URL",
        "amazon" => "Real-time Notifications URL",
        "stripe" => "Webhook endpoint URL",
        "paddle" => "Notification URL",
        "roku" => "Push notification URL",
        _ => "Instant Server Notification URL",
    };
    let forward_name = match kind.as_str() {
        "app_store" | "mac_app_store" => "Apple Server Notification URL",
        "play_store" => "Google real-time notification URL",
        "amazon" => "Amazon Real-time Notifications URL",
        "stripe" => "Stripe webhook endpoint URL",
        "paddle" => "Paddle notification URL",
        "roku" => "Roku push notification URL",
        _ => "Galaxy Store server notification URL",
    };
    let server = matches!(kind.as_str(), "stripe" | "paddle");
    let settings_for_forward = settings.clone();
    let settings_for_track = settings.clone();
    view! {
        <Section id="notifications".to_string() title=title.to_string()>
            <p class="section-sub">{description}</p>
            <div class="field">
                <label for="notif-url">{label}</label>
                <CopyField value=url label=format!("{}", if kind == "app_store" || kind == "mac_app_store" { "notification URL" } else if kind == "play_store" { "push endpoint URL" } else if kind == "stripe" { "webhook endpoint URL" } else if kind == "roku" { "push notification URL" } else if kind == "galaxy" { "server notification URL" } else { "notification URL" }) />
            </div>
            <NotificationStatus settings=settings.clone() store=name.to_string() />
            {match kind.as_str() {
                "app_store" | "mac_app_store" => view! {
                    <ol class="steps">
                        <li>"In App Store Connect, open your app → "<b>"App Information"</b>" → "<b>"App Store Server Notifications"</b>"."</li>
                        <li>"Paste the URL above as both the "<b>"Production Server URL"</b>" and the "<b>"Sandbox Server URL"</b>", and choose "<b>"Version 2"</b>"."</li>
                        <li>"Make a sandbox purchase. The status above turns green when the first notification arrives."</li>
                    </ol>
                }.into_any(),
                "play_store" => view! {
                    <ol class="steps">
                        <li>"In "<a href="https://console.cloud.google.com/cloudpubsub/topic/list" target="_blank" rel="noreferrer">"Google Cloud → Pub/Sub"</a>", create a topic. Give "<span class="mono">"google-play-developer-notifications@system.gserviceaccount.com"</span>" the "<b>"Pub/Sub Publisher"</b>" role on it."</li>
                        <li>"Add a subscription to the topic with delivery type "<b>"Push"</b>" and the endpoint URL above."</li>
                        <li>"In Play Console → "<b>"Monetize with Play → Monetization setup"</b>", paste the full topic name, and turn on subscriptions, voided purchases and all one-time products."</li>
                        <li>"Click "<b>"Send test notification"</b>" there. The status above turns green when it arrives."</li>
                    </ol>
                }.into_any(),
                "amazon" => view! {
                    <ol class="steps">
                        <li>"In the "<a href="https://developer.amazon.com/apps-and-games/console/apps/list.html" target="_blank" rel="noreferrer">"Amazon Appstore Console"</a>", open your app → "<b>"App Services"</b>" → "<b>"Real-time Notifications"</b>"."</li>
                        <li>"Expand "<b>"Add an Endpoint"</b>", paste the URL above and click "<b>"Submit"</b>"."</li>
                        <li>"FullRevenue confirms the subscription by itself. Amazon shows "<b>"Verified"</b>" within seconds, and the status above turns green."</li>
                    </ol>
                }.into_any(),
                "stripe" => view! {
                    <ol class="steps">
                        <li>"In the "<a href="https://dashboard.stripe.com/webhooks/create" target="_blank" rel="noreferrer">"Stripe Dashboard → Developers → Webhooks"</a>", add an endpoint with the URL above."</li>
                        <li>"Select these events: "<span class="mono">"customer.subscription.created, customer.subscription.updated, customer.subscription.deleted, customer.subscription.paused, customer.subscription.resumed, invoice.paid, invoice.payment_failed, invoice.updated, charge.refunded, checkout.session.completed"</span>". Other events are accepted and ignored."</li>
                        <li>"Reveal the endpoint's "<b>"Signing secret"</b>" and paste it below."</li>
                    </ol>
                }.into_any(),
                "paddle" => view! {
                    <ol class="steps">
                        <li>"In "<a href="https://vendors.paddle.com/notifications-v2" target="_blank" rel="noreferrer">"Paddle → Developer tools → Notifications"</a>", click "<b>"New destination"</b>" with the URL above."</li>
                        <li>"Select these events: "<span class="mono">{settings.paddle.as_ref().map(|paddle| paddle.events.join(", ")).unwrap_or_default()}</span>"."</li>
                        <li>"Open the destination, copy its "<b>"secret key"</b>" and paste it below."</li>
                    </ol>
                }.into_any(),
                "roku" => view! {
                    <ol class="steps">
                        <li>"In the "<a href="https://developer.roku.com/rpay-web-services" target="_blank" rel="noreferrer">"Roku developer dashboard → Roku Pay web services"</a>", set the "<b>"Push notification URL"</b>" to the URL above."</li>
                        <li>"Roku sends pushes for every channel of your account to this one URL; FullRevenue gives each to the Roku app with its channel ID."</li>
                        <li>"Make a test purchase. The status above turns green when the first push arrives."</li>
                    </ol>
                }.into_any(),
                _ => view! {
                    <ol class="steps">
                        <li>"In Seller Portal, open your app → "<b>"In App Purchase"</b>" and paste the URL above as the server notification URL."</li>
                        <li>"Send Samsung's test notification. The status above turns green when it arrives."</li>
                    </ol>
                }.into_any(),
            }}
            <div class="field">
                <label for="forward-url">"Forward notifications to RevenueCat or your own server"</label>
                <input id="forward-url" class="input mono" inputmode="url" placeholder="https://api.revenuecat.com/v1/incoming-webhooks/…" value=settings_for_forward.notification_forward_url.clone().unwrap_or_default() />
                <span class="hint">"Optional. FullRevenue sends every "{name}" notification, unchanged, to this URL as well. Running side by side with RevenueCat? Paste the "{forward_name}" from your RevenueCat app settings here, so both stay up to date while you switch."</span>
            </div>
            <Check checked=settings_for_track.track_new_purchases label="Track new purchases from server-to-server notifications".to_string() hint=match name {
                "Apple" => "Record purchases FullRevenue first hears about from Apple, for example one made before your app sent its receipt. The customer is matched by the purchase's appAccountToken, or gets an anonymous ID.",
                "Google" => "Record purchases FullRevenue first hears about from Google. The customer is matched by the obfuscated account ID set at purchase, or gets an anonymous ID.",
                "Amazon" => "Record purchases FullRevenue first hears about from Amazon. Amazon's notifications carry no app user ID, so the customer gets an anonymous ID until the app posts the receipt.",
                "Stripe" => "Record subscriptions and Checkout purchases FullRevenue first hears about from Stripe, even if your backend never posts them. The customer is found as set below.",
                "Paddle" => "Record subscriptions and transactions FullRevenue first hears about from Paddle, even if your backend never posts them. The customer is found as set below.",
                "Roku" => "Record purchases FullRevenue first hears about from Roku. Roku's notifications carry no app user ID, so the customer gets an anonymous ID until the channel posts the purchase.",
                _ => "Record purchases FullRevenue first hears about from Samsung. Samsung's notifications carry no app user ID, so the customer gets an anonymous ID until the app posts the purchase.",
            }.to_string() />
            {server.then(|| view! {
                <p class="subtle">"Purchases first seen in a notification are matched by the app user ID settings, which the write form edits."</p>
            })}
        </Section>
    }
}

#[component]
fn NotificationStatus(settings: StoreSettings, store: String) -> impl IntoView {
    let now = js_sys::Date::now();
    view! {
        <>
            {if let Some(error) = settings.last_notification_error.clone() {
                view! { <StatusLine tone="bad">"The last notification from "{store.clone()}" could not be processed: "{error}</StatusLine> }.into_any()
            } else if let Some(at) = settings.last_notification_at {
                view! {
                    <StatusLine tone="ok">{store.clone()}" notifications are configured correctly. Last received "{fmt::ago(at, now)}" ("{fmt::date_time(at)}")."</StatusLine>
                }.into_any()
            } else {
                view! {
                    <StatusLine tone="live">"Waiting for the first notification from "{store.clone()}". This updates by itself once "{store.clone()}" sends one."</StatusLine>
                }.into_any()
            }}
            {settings.rejected_requests.as_ref().filter(|requests| requests.last_24h > 0).map(|requests| {
                let last = requests.last.as_ref().map(|last| {
                    view! { " The latest, "{fmt::ago(last.at, now)}": "{last.message.trim_start_matches("rejected: ").to_string()} }
                });
                view! {
                    <p class="subtle" data-testid="rejected-requests">
                        {if requests.last_24h == 1 { "1 rejected request".to_string() } else { format!("{} rejected requests", requests.last_24h) }}
                        " in the last 24 hours. FullRevenue could not confirm the store sent them, so they do not change the status above."
                        {last}
                    </p>
                }
            })}
        </>
    }
}

#[component]
fn SampleApps(list: Vec<SampleApp>) -> impl IntoView {
    view! {
        <div class="stack tight">
            <div class="hrow">
                {list.iter().map(|sample| view! {
                    <button type="button" class="btn btn-line" data-platform=sample.platform.clone()>
                        <Icon name="download" />{sample.name.clone()}
                    </button>
                }).collect_view()}
            </div>
            <p class="subtle">"The code comes from "<a class="linkish" href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noreferrer">"fullappio/fullrevenue"</a>". Only public values are filled in: this app's key, the server URL and your first entitlement."</p>
        </div>
    }
}

fn sdk_intro(kind: &str) -> AnyView {
    match kind {
        "stripe" => view! {
            <p class="section-sub">"After Stripe confirms a purchase ("<span class="mono">"customer.subscription.created"</span>" or "<span class="mono">"checkout.session.completed"</span>"), post its subscription or Checkout Session id with the customer's app user ID. Your apps then see the same entitlements."</p>
        }.into_any(),
        "paddle" => view! {
            <p class="section-sub">"After Paddle confirms a purchase ("<span class="mono">"transaction.completed"</span>"), post its subscription id ("<span class="mono">"sub_…"</span>") or transaction id ("<span class="mono">"txn_…"</span>") with the customer's app user ID. Put the app user ID in the checkout's "<span class="mono">"customData"</span>" too, so notifications can find the customer."</p>
        }.into_any(),
        "roku" => view! {
            <p class="section-sub">"Your channel uses RevenueCat's open-source Roku SDK. Set "<span class="mono">"proxyUrl"</span>" to this server (ending in "<span class="mono">"/v1/"</span>") and use this app's key. Sideloaded builds record sandbox purchases."</p>
        }.into_any(),
        "galaxy" => view! {
            <p class="section-sub">"Build your Galaxy Store app with the RevenueCat SDK's Galaxy module ("<span class="mono">"purchases-store-galaxy"</span>", or "<span class="mono">"react-native-purchases-store-galaxy"</span>"), point it at this server and use this app's "<span class="mono">"galx_"</span>" key."</p>
        }.into_any(),
        _ => view! {
            <p class="section-sub">"Install the "<a class="ul" href="https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/sdks.md" target="_blank" rel="noreferrer">"FullRevenue SDK"</a>" for your platform and configure it with this app's key. The proxy line points it at this server; on FullRevenue Cloud the SDK already does. Switching from RevenueCat? Keep your SDK and add the same line before "<span class="mono">"configure"</span>"."</p>
        }.into_any(),
    }
}
