//! Small shared building blocks for the remaining Project settings tabs: the status line, the
//! copyable field and value, and the labelled code block.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;

#[component]
pub fn StatusLine(tone: &'static str, children: Children) -> impl IntoView {
    let class = format!("status s-{tone}");
    view! {
        <p class=class role="status">
            {if tone == "live" {
                view! { <span class="live"></span> }.into_any()
            } else {
                view! { <i class=format!("dot {tone}")></i> }.into_any()
            }}
            <span>{children()}</span>
        </p>
    }
}

#[component]
pub fn CopyField(value: String, label: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let copy_value = value.clone();
    let copy = move |_| {
        let text = copy_value.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&text);
            spawn_local(async move {
                if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    copied.set(true);
                }
            });
        }
    };
    let aria = format!("Copy {label}");
    view! {
        <div class="copyfield">
            <code title=value.clone()>{value.clone()}</code>
            <button type="button" class="ib" aria-label=aria.clone() title=aria on:click=copy>
                {move || if copied.get() { view! { <Icon name="check" /> }.into_any() } else { view! { <Icon name="copy" /> }.into_any() }}
            </button>
        </div>
    }
}

#[component]
pub fn CopyButton(value: String, label: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let copy_value = value.clone();
    let copy = move |_| {
        let text = copy_value.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&text);
            spawn_local(async move {
                if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    copied.set(true);
                }
            });
        }
    };
    let aria = format!("Copy {label}");
    view! {
        <button type="button" class="ib" aria-label=aria.clone() title=aria on:click=copy>
            {move || if copied.get() { view! { <Icon name="check" /> }.into_any() } else { view! { <Icon name="copy" /> }.into_any() }}
        </button>
    }
}

#[component]
pub fn CodeBlock(label: String, code: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let value = code.clone();
    let copy = move |_| {
        let value = value.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&value);
            spawn_local(async move {
                if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    copied.set(true);
                }
            });
        }
    };
    let aria = format!("Copy {label} code");
    view! {
        <div class="codeblock">
            <div class="codeblock-h">
                <span>{label.clone()}</span>
                <button type="button" class="ib" aria-label=aria.clone() title=aria on:click=copy>
                    {move || if copied.get() { view! { <Icon name="check" /> }.into_any() } else { view! { <Icon name="copy" /> }.into_any() }}
                </button>
            </div>
            <pre><code>{code}</code></pre>
        </div>
    }
}
