//! Small pieces shared by the Lifecycle pages: the tab bar and the segmented control.

use leptos::prelude::*;

#[component]
pub fn Tabs(
    label: String,
    id_base: String,
    value: Signal<String>,
    tabs: Vec<(String, String)>,
    on_change: Callback<String>,
    #[prop(optional)] right: Option<AnyView>,
) -> impl IntoView {
    let base = id_base.clone();
    view! {
        <div class="tabs">
            <div role="tablist" aria-label=label>
                {tabs.into_iter().map(|(tab_value, tab_label)| {
                    let selected_value = tab_value.clone();
                    let tabindex_value = tab_value.clone();
                    let button_id = format!("{base}-{tab_value}");
                    let controls = format!("{base}-{tab_value}-panel");
                    let click_value = tab_value.clone();
                    view! {
                        <button
                            id=button_id
                            type="button"
                            role="tab"
                            aria-selected=move || (value.get() == selected_value.clone()).to_string()
                            aria-controls=controls
                            tabindex=move || if value.get() == tabindex_value.clone() { "0" } else { "-1" }
                            on:click=move |_| on_change.run(click_value.clone())
                        >{tab_label}</button>
                    }
                }).collect_view()}
            </div>
            {right.map(|right| view! { <div class="tabs-r">{right}</div> })}
        </div>
    }
}

#[component]
pub fn Segmented(
    label: String,
    value: Signal<String>,
    options: Vec<(String, String)>,
    on_change: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="seg" role="group" aria-label=label>
            {options.into_iter().map(|(option_value, option_label)| {
                let pressed_value = option_value.clone();
                let click_value = option_value.clone();
                view! {
                    <button type="button" aria-pressed=move || (value.get() == pressed_value).to_string() on:click=move |_| on_change.run(click_value.clone())>{option_label}</button>
                }
            }).collect_view()}
        </div>
    }
}
