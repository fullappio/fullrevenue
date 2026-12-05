//! Small shared pieces of the Project settings tabs: the tab rail (`Tabs` in `components/ui.tsx`),
//! the switch, and a confirmation dialog with React's `.confirm` body and busy/error handling.

use leptos::prelude::*;

use crate::components::ui::Dialog;

#[derive(Clone, Copy)]
pub struct TabDef {
    pub value: &'static str,
    pub label: &'static str,
}

#[component]
pub fn SettingsTabs(
    active: Signal<String>,
    tabs: Vec<TabDef>,
    on_change: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="tabs">
            <div role="tablist" aria-label="Project settings">
                {tabs.into_iter().map(|tab| {
                    let value = tab.value;
                    let selected = move || active.get() == value;
                    view! {
                        <button
                            id=format!("settings-{value}")
                            type="button"
                            role="tab"
                            aria-selected=move || selected().to_string()
                            aria-controls=format!("settings-{value}-panel")
                            tabindex=move || if selected() { "0" } else { "-1" }
                            on:click=move |_| on_change.run(value.to_string())
                        >{tab.label}</button>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

#[component]
pub fn Switch(
    checked: Signal<bool>,
    label: String,
    on_click: Callback<bool>,
    #[prop(optional)] disabled: bool,
    #[prop(optional)] hide_label: bool,
) -> impl IntoView {
    let aria_label = hide_label.then(|| label.clone());
    view! {
        <button
            type="button"
            role="switch"
            aria-checked=move || checked.get().to_string()
            class="sw"
            disabled=disabled
            aria-label=aria_label
            on:click=move |_| on_click.run(!checked.get_untracked())
        >
            <i></i>
            {(!hide_label).then_some(label)}
        </button>
    }
}

#[component]
pub fn ConfirmDialog(
    title: String,
    confirm_label: String,
    #[prop(default = false)] danger: bool,
    on_confirm: Callback<()>,
    on_close: Callback<()>,
    children: Children,
) -> impl IntoView {
    let close = on_close;
    let run = on_confirm;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button
            type="button"
            class=if danger { "btn btn-danger" } else { "btn btn-dark" }
            on:click=move |_| run.run(())
        >{confirm_label}</button>
    }
    .into_any();
    view! {
        <Dialog title=title footer=footer on_close=close>
            <div class="confirm">{children()}</div>
        </Dialog>
    }
}
