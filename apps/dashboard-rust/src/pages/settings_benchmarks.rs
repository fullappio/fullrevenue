//! Benchmarks settings tab, ported from `BenchmarkSharing` in
//! `apps/dashboard/src/pages/analytics/Benchmarks.tsx`: `GET …/benchmarks/settings` (sharing and
//! category), `GET …/benchmarks` (the categories) and `POST …/benchmarks/settings`.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::Tag;
use crate::pages::settings_lib::base;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Settings {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    share: bool,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Category {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Benchmarks {
    #[serde(default)]
    categories: Vec<Category>,
}

#[component]
pub fn BenchmarksTab(project_id: String) -> impl IntoView {
    let settings = RwSignal::new(None::<Settings>);
    let categories = RwSignal::new(Vec::<Category>::new());
    let error = RwSignal::new(None::<String>);
    let category = RwSignal::new(String::new());
    let saving = RwSignal::new(false);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            match api::get::<Settings>(&format!("{}/benchmarks/settings", base(&path))).await {
                Ok(answer) => {
                    category.set(answer.category.clone().unwrap_or_default());
                    settings.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            if let Ok(answer) = api::get::<Benchmarks>(&format!("{}/benchmarks", base(&path))).await
            {
                categories.set(answer.categories);
            }
        });
    });
    let project_for_save = project_id.clone();
    let save = Callback::new(move |share: bool| {
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        let path = project_for_save.clone();
        let category = category.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({ "share": share, "category": (!category.is_empty()).then_some(category) });
            if api::post::<serde_json::Value, _>(
                &format!("{}/benchmarks/settings", base(&path)),
                &body,
            )
            .await
            .is_ok()
            {
                if let Ok(answer) =
                    api::get::<Settings>(&format!("{}/benchmarks/settings", base(&path))).await
                {
                    settings.set(Some(answer));
                }
            }
            saving.set(false);
        });
    });
    view! {
        {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        {move || settings.get().is_none().then(|| view! {
            <div class="panel pb" aria-busy="true"><span class="sk line"></span></div>
        })}
        {move || settings.get().map(|s| {
            if !s.available {
                return view! {
                    <div class="banner" role="status">"Benchmarks are a FullRevenue Cloud feature. A self-hosted server shares nothing."</div>
                }.into_any();
            }
            let current = category.get();
            let on = s.share;
            view! {
                <section class="panel" aria-label="Benchmark sharing">
                    <div class="ph">
                        <b>"Share anonymized benchmarks"</b>
                        {if on { view! { <Tag tone="up">"On"</Tag> }.into_any() } else { view! { <Tag>"Off"</Tag> }.into_any() }}
                    </div>
                    <div class="pb" style="display: flex; flex-direction: column; gap: 14px;">
                        <p style="margin: 0; font-size: 13px; color: var(--fg-2);">"Compare trial conversion, churn, refunds, LTV, ARPU and prices with apps like yours. Only projects that share see peer numbers."</p>
                        <ul style="margin: 0; padding-left: 18px; font-size: 13px; line-height: 22px; color: var(--fg-2);">
                            <li>"Off by default. Nothing about this project is shared until an admin turns this on."</li>
                            <li>"FullRevenue shares only percentiles of groups with at least 10 apps from 10 different accounts. No app, customer or exact count is ever shown to anyone."</li>
                            <li>"Turning it off removes this project's values from every group at once."</li>
                            <li>"Only FullRevenue Cloud computes benchmarks; self-hosted servers never share."</li>
                        </ul>
                        <div class="bm-share">
                            <label style="display: flex; flex-direction: column; gap: 6px;">
                                <span class="label">"App category"</span>
                                <select class="select" aria-label="App category" prop:value=move || category.get() on:change=move |event| category.set(event_target_value(&event))>
                                    <option value="">"Pick a category…"</option>
                                    {categories.get().into_iter().map(|category| view! {
                                        <option value=category.id.clone()>{category.display_name}</option>
                                    }).collect_view()}
                                </select>
                            </label>
                            <div style="display: flex; gap: 8px; justify-content: flex-end; flex-wrap: wrap;">
                                {on.then(|| view! {
                                    <button type="button" class="btn btn-line" disabled=move || saving.get() on:click=move |_| save.run(false)>"Stop sharing"</button>
                                })}
                                <button type="button" class="btn btn-dark" disabled=move || saving.get() || (on && current == s.category.clone().unwrap_or_default()) on:click=move |_| save.run(true)>
                                    {if on { "Save category" } else { "Share and compare" }}
                                </button>
                            </div>
                        </div>
                    </div>
                </section>
            }.into_any()
        })}
    }
}
