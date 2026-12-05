//! Setup building blocks shared by Apps, API keys and the app page, ported from
//! `components/ui.tsx` and `pages/setup/sdk.tsx`: the masked secret value, the disclosure, the
//! checkbox with its hint, the file drop and the SDK setup tabs with their snippets.

use leptos::prelude::*;

use crate::components::icons::Icon;
use crate::pages::settings_bits::{CodeBlock, CopyButton};

/// `SecretText` in `components/ui.tsx`: the store prefix stays visible, the rest is masked until
/// the eye is pressed; the copy button copies the real value.
#[component]
pub fn SecretText(
    #[prop(into)] value: String,
    #[prop(default = "key".to_string())] label: String,
) -> impl IntoView {
    let shown = RwSignal::new(false);
    let cut = value.find('_').filter(|cut| *cut > 0 && *cut < 6);
    let masked = format!(
        "{}••••••••••••",
        cut.map(|cut| &value[..=cut]).unwrap_or("")
    );
    let shown_value = value.clone();
    let hidden_label = format!("{label} hidden");
    let show_label = format!("Show {label}");
    let hide_label = format!("Hide {label}");
    let copy_label = format!("Copy {label}");
    view! {
        <span class="secret">
            <code aria-label=move || (!shown.get()).then(|| hidden_label.clone())>
                {move || if shown.get() { shown_value.clone() } else { masked.clone() }}
            </code>
            <button
                type="button"
                class="ib"
                aria-label=move || if shown.get() { hide_label.clone() } else { show_label.clone() }
                aria-pressed=move || shown.get().to_string()
                on:click=move |event| {
                    event.stop_propagation();
                    shown.update(|shown| *shown = !*shown);
                }
            >
                {move || if shown.get() { view! { <Icon name="eyeoff" /> }.into_any() } else { view! { <Icon name="eye" /> }.into_any() }}
            </button>
            <span on:click=move |event| event.stop_propagation()>
                <CopyButton value=value.clone() label=copy_label />
            </span>
        </span>
    }
}

/// `Disclosure` in `components/ui.tsx`: a collapsible section with a chevron and an optional sub.
#[component]
pub fn Disclosure(
    #[prop(into)] title: String,
    #[prop(optional, into)] sub: Option<String>,
    #[prop(default = false)] default_open: bool,
    children: Children,
) -> impl IntoView {
    let open = RwSignal::new(default_open);
    view! {
        <section class="disc">
            <button type="button" class="disc-h" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|open| *open = !*open)>
                <Icon name="chev" class="i chev" />
                <span><b>{title}</b>{sub.map(|sub| view! { <small>{sub}</small> })}</span>
            </button>
            <div class="disc-b" style=move || if open.get() { "" } else { "display:none" }>{children()}</div>
        </section>
    }
}

/// `Check` in `components/ui.tsx`: a checkbox with its label and a muted hint.
#[component]
pub fn Check(
    checked: bool,
    label: String,
    #[prop(optional, into)] hint: Option<String>,
    #[prop(optional)] disabled: bool,
    #[prop(optional)] on_change: Option<Callback<bool>>,
) -> impl IntoView {
    view! {
        <label class=if disabled { "check off" } else { "check" }>
            <input type="checkbox" prop:checked=checked disabled=disabled on:change=move |event| {
                if let Some(on_change) = on_change {
                    on_change.run(event_target_checked(&event));
                }
            } />
            <span><b>{label}</b>{hint.map(|hint| view! { <small>{hint}</small> })}</span>
        </label>
    }
}

/// `FileDrop` in `components/ui.tsx`: the dashed drop zone with the icon, prompt, button and file
/// input. Reading the file is part of the write form, which this read view does not have.
#[component]
pub fn FileDrop(id: String, accept: String, #[prop(into)] prompt: String) -> impl IntoView {
    view! {
        <div class="drop">
            <Icon name="docs" />
            <span>{prompt}</span>
            <label for=id.clone() class="btn btn-line">"Choose file"</label>
            <input id=id class="sr" type="file" accept=accept />
        </div>
    }
}

/// `KeyValue` in `components/ui.tsx`.
#[component]
pub fn KeyValue(rows: Vec<(String, AnyView)>) -> impl IntoView {
    view! {
        <div class="kv">
            {rows.into_iter().map(|(key, value)| view! { <div>{key}</div><div>{value}</div> }).collect_view()}
        </div>
    }
}

/// `snippet()` in `sdk.tsx`: the configure code for one platform.
pub fn snippet(platform: &str, origin: &str, key: &str, kind: &str) -> String {
    let amazon = kind == "amazon";
    let galaxy = kind == "galaxy";
    let paddle = kind == "paddle";
    match platform {
        "ios" => format!(
            "import RevenueCat\n\n// In your App init or application(_:didFinishLaunchingWithOptions:)\nPurchases.proxyURL = URL(string: \"{origin}\")!   // before configure\nPurchases.configure(withAPIKey: \"{key}\")"
        ),
        "android" if galaxy => format!(
            "// build.gradle: implementation(\"com.revenuecat.purchases:purchases-store-galaxy:<version>\")\nimport com.revenuecat.purchases.Purchases\nimport com.revenuecat.purchases.galaxy.GalaxyConfiguration\nimport java.net.URL\n\n// In Application.onCreate() of your Galaxy Store build\nPurchases.proxyURL = URL(\"{origin}\")   // before configure\nPurchases.configure(GalaxyConfiguration.Builder(this, \"{key}\").build())"
        ),
        "android" if amazon => format!(
            "import com.revenuecat.purchases.AmazonConfiguration\nimport com.revenuecat.purchases.Purchases\nimport java.net.URL\n\n// In Application.onCreate() of your Amazon build\nPurchases.proxyURL = URL(\"{origin}\")   // before configure\nPurchases.configure(AmazonConfiguration.Builder(this, \"{key}\").build())"
        ),
        "android" => format!(
            "import com.revenuecat.purchases.Purchases\nimport com.revenuecat.purchases.PurchasesConfiguration\nimport java.net.URL\n\n// In Application.onCreate()\nPurchases.proxyURL = URL(\"{origin}\")   // before configure\nPurchases.configure(PurchasesConfiguration.Builder(this, \"{key}\").build())"
        ),
        "react-native" if galaxy => format!(
            "import Purchases from \"react-native-purchases\";\n// npm install react-native-purchases-store-galaxy\n\n// Once, when your app starts\nawait Purchases.setProxyURL(\"{origin}\");   // before configure\nPurchases.configure({{ apiKey: \"{key}\", store: \"GALAXY\" }});"
        ),
        "react-native" => format!(
            "import Purchases from \"react-native-purchases\";\n\n// Once, when your app starts\nawait Purchases.setProxyURL(\"{origin}\");   // before configure\nPurchases.configure({{ apiKey: \"{key}\"{} }});",
            if amazon { ", useAmazon: true" } else { "" }
        ),
        "flutter" => format!(
            "import 'package:purchases_flutter/purchases_flutter.dart';\n\n// Once, in main() before runApp\nawait Purchases.setProxyURL(\"{origin}\");   // before configure\nawait Purchases.configure({}(\"{key}\"));",
            if amazon { "AmazonConfiguration" } else { "PurchasesConfiguration" }
        ),
        "brightscript" => format!(
            "' RevenueCat's Roku SDK (purchases-roku), in your channel's main scene\nPurchases().configure({{\n    apiKey: \"{key}\",\n    proxyUrl: \"{origin}/v1/\"   ' before any other call\n}})\n' Purchases().purchase({{ code: \"your_product_code\" }}, sub(result) ... end sub)"
        ),
        "curl" if paddle => format!(
            "# From your backend, after Paddle's transaction.completed (or subscription.created)\ncurl -X POST \"{origin}/v1/receipts\" \\\n  -H \"Authorization: Bearer {key}\" \\\n  -H \"X-Platform: paddle\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{ \"app_user_id\": \"user_123\", \"fetch_token\": \"sub_01h...\" }}'   # or a transaction id (txn_...)"
        ),
        "curl" => format!(
            "# From your backend, after customer.subscription.created or checkout.session.completed\ncurl -X POST \"{origin}/v1/receipts\" \\\n  -H \"Authorization: Bearer {key}\" \\\n  -H \"X-Platform: stripe\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{ \"app_user_id\": \"user_123\", \"fetch_token\": \"sub_1Abc...\" }}'   # or a Checkout Session id (cs_...)"
        ),
        "node" if paddle => format!(
            "// From your Paddle webhook handler or checkout success route\nawait fetch(\"{origin}/v1/receipts\", {{\n  method: \"POST\",\n  headers: {{ Authorization: \"Bearer {key}\", \"X-Platform\": \"paddle\", \"Content-Type\": \"application/json\" }},\n  body: JSON.stringify({{ app_user_id: userId, fetch_token: transaction.subscriptionId ?? transaction.id }}), // sub_... or txn_...\n}});"
        ),
        "node" => format!(
            "// From your Stripe webhook handler or checkout success route\nawait fetch(\"{origin}/v1/receipts\", {{\n  method: \"POST\",\n  headers: {{ Authorization: \"Bearer {key}\", \"X-Platform\": \"stripe\", \"Content-Type\": \"application/json\" }},\n  body: JSON.stringify({{ app_user_id: userId, fetch_token: subscription.id }}), // or session.id (cs_...)\n}});"
        ),
        _ => String::new(),
    }
}

fn tabs_for(kind: &str) -> Vec<(&'static str, &'static str)> {
    match kind {
        "stripe" | "paddle" => vec![("curl", "curl"), ("node", "Node.js")],
        "amazon" => vec![
            ("android", "Android"),
            ("react-native", "React Native"),
            ("flutter", "Flutter"),
        ],
        "galaxy" => vec![("android", "Android"), ("react-native", "React Native")],
        "roku" => vec![("brightscript", "BrightScript")],
        _ => vec![
            ("ios", "iOS"),
            ("android", "Android"),
            ("react-native", "React Native"),
            ("flutter", "Flutter"),
        ],
    }
}

/// `SdkSetup` in `sdk.tsx`: the platform tabs and the selected snippet.
#[component]
pub fn SdkSetup(
    #[prop(into)] kind: String,
    #[prop(into)] origin: String,
    #[prop(into)] public_key: String,
) -> impl IntoView {
    let tabs = tabs_for(&kind);
    let initial = if (kind == "play_store" || kind == "amazon")
        && tabs.iter().any(|(value, _)| *value == "android")
    {
        "android"
    } else {
        tabs[0].0
    };
    let active = RwSignal::new(initial.to_string());
    let kind_for_snippet = kind.clone();
    let origin_for_snippet = origin.clone();
    let key_for_snippet = public_key.clone();
    view! {
        <div class="stack tight">
            <div class="tabs">
                <div role="tablist" aria-label="Platform">
                    {tabs.iter().map(|(value, label)| {
                        let value = *value;
                        let selected = move || active.get() == value;
                        view! {
                            <button
                                id=format!("sdk-{value}")
                                type="button"
                                role="tab"
                                aria-selected=move || selected().to_string()
                                aria-controls=format!("sdk-{value}-panel")
                                tabindex=move || if selected() { "0" } else { "-1" }
                                on:click=move |_| active.set(value.to_string())
                            >{*label}</button>
                        }
                    }).collect_view()}
                </div>
            </div>
            {move || {
                let platform = active.get();
                let label = tabs.iter().find(|(value, _)| *value == platform).map(|(_, label)| *label).unwrap_or("");
                let code = snippet(&platform, &origin_for_snippet, &key_for_snippet, &kind_for_snippet);
                view! {
                    <div role="tabpanel" id=format!("sdk-{platform}-panel") aria-labelledby=format!("sdk-{platform}")>
                        <CodeBlock label=label.to_string() code=code />
                    </div>
                }
            }}
        </div>
    }
}
