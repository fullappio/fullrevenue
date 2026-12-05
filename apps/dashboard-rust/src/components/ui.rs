//! Small building blocks shared by the customer pages, ported from `components/ui.tsx` and
//! `components/Shell.tsx`: panels, tags, page heads, empty states, the copy button, dialogs,
//! fields and the "…" menu.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};

use crate::components::icons::Icon;

/// A hairline tag: `span.tag` plus its tone (`up`, `down`, `info`, `gold`, `muted`).
#[component]
pub fn Tag(#[prop(default = "muted")] tone: &'static str, children: Children) -> impl IntoView {
    let class = format!("tag {tone}");
    view! { <span class=class>{children()}</span> }
}

/// A bordered panel with an optional header (title and a right-hand link).
#[component]
pub fn Panel(
    #[prop(optional, into)] title: Option<String>,
    #[prop(optional)] link: Option<AnyView>,
    #[prop(default = false)] flush: bool,
    children: Children,
) -> impl IntoView {
    let body = if flush {
        children().into_any()
    } else {
        view! { <div class="pb">{children()}</div> }.into_any()
    };
    view! {
        <section class="panel">
            {title.map(|title| view! { <div class="ph"><b>{title}</b><span class="link">{link}</span></div> })}
            {body}
        </section>
    }
}

/// The page title block (`PageHead` in `components/ui.tsx`).
#[component]
pub fn PageHead(
    #[prop(into)] title: String,
    #[prop(into)] sub: String,
    #[prop(optional)] actions: Option<AnyView>,
) -> impl IntoView {
    view! {
        <div class="head">
            <div>
                <h1>{title}</h1>
                {(!sub.is_empty()).then(|| view! { <p>{sub.clone()}</p> })}
            </div>
            {actions.map(|actions| view! { <div class="actions">{actions}</div> })}
        </div>
    }
}

/// A centred empty state with a title, an explanation and an optional action.
#[component]
pub fn EmptyState(
    #[prop(into)] title: String,
    #[prop(optional, into)] text: Option<String>,
    #[prop(optional)] action: Option<AnyView>,
) -> impl IntoView {
    view! {
        <div class="empty">
            <h3>{title}</h3>
            {text.map(|text| view! { <p>{text}</p> })}
            {action}
        </div>
    }
}

/// `Copy` from `components/Shell.tsx`: the value and a button that copies it.
#[component]
pub fn Copy(
    #[prop(into)] value: String,
    #[prop(optional, into)] label: Option<String>,
) -> impl IntoView {
    let done = RwSignal::new(false);
    let shown = label.unwrap_or_else(|| value.clone());
    let aria = format!("Copy {value}");
    let copy_value = value;
    let click = move |_| {
        let text = copy_value.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&text);
            spawn_local(async move {
                if JsFuture::from(promise).await.is_ok() {
                    done.set(true);
                }
            });
        }
    };
    view! {
        <span class="copy">
            <span>{shown}</span>
            <button type="button" aria-label=aria on:click=click>
                {move || {
                    if done.get() {
                        view! { <Icon name="check" /> }.into_any()
                    } else {
                        view! { <Icon name="copy" /> }.into_any()
                    }
                }}
            </button>
        </span>
    }
}

/// `Dialog` in `components/ui.tsx`: a scrim, the dialog, the title bar and an optional footer.
#[component]
pub fn Dialog(
    #[prop(into)] title: String,
    #[prop(optional)] footer: Option<AnyView>,
    #[prop(into)] on_close: Callback<()>,
    children: Children,
) -> impl IntoView {
    let close = on_close;
    let handle =
        window_event_listener(leptos::ev::keydown, move |event: web_sys::KeyboardEvent| {
            if event.key() == "Escape" {
                close.run(());
            }
        });
    on_cleanup(move || handle.remove());

    let on_scrim = move |event: web_sys::MouseEvent| {
        let same = event
            .target()
            .zip(event.current_target())
            .map(|(target, current)| target == current)
            .unwrap_or(false);
        if same {
            close.run(());
        }
    };
    let label = title.clone();
    view! {
        <div class="scrim" on:mousedown=on_scrim>
            <div class="dialog" role="dialog" aria-modal="true" aria-label=label>
                <div class="dh">
                    <h2>{title}</h2>
                    <button class="ib" type="button" aria-label="Close" on:click=move |_| close.run(())>
                        <Icon name="close" />
                    </button>
                </div>
                <div class="db">{children()}</div>
                {footer.map(|footer| view! { <div class="df">{footer}</div> })}
            </div>
        </div>
    }
}

/// A labelled field with an optional hint and error (`Field` in `components/ui.tsx`).
#[component]
pub fn Field(
    #[prop(into)] label: String,
    #[prop(into)] html_for: String,
    #[prop(optional, into)] hint: Option<String>,
    #[prop(optional)] error: Option<String>,
    /// A reactive error (an `AnyView` so the message can live in a signal).
    #[prop(optional)]
    error_view: Option<AnyView>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="field">
            <label for=html_for>{label}</label>
            {children()}
            {hint.map(|hint| view! { <span class="hint">{hint}</span> })}
            {error.map(|error| view! { <span class="err" role="alert">{error}</span> })}
            {error_view}
        </div>
    }
}

/// One entry of a [`Menu`]; `on_select` runs after the menu closes.
#[derive(Clone)]
pub struct MenuItem {
    pub label: &'static str,
    pub icon: &'static str,
    pub danger: bool,
    /// A hairline instead of a button (React passes `"-"` in the items array).
    pub separator: bool,
    pub disabled: bool,
    /// Shown under a disabled item: why it is disabled.
    pub hint: Option<&'static str>,
    /// The same hint when it is built at runtime (a server's reason, for example).
    pub hint_text: Option<String>,
    pub on_select: Callback<()>,
}

impl MenuItem {
    pub fn separator() -> Self {
        Self {
            label: "",
            icon: "",
            danger: false,
            separator: true,
            disabled: false,
            hint: None,
            hint_text: None,
            on_select: Callback::new(|_| ()),
        }
    }

    pub fn action(label: &'static str, icon: &'static str, on_select: Callback<()>) -> Self {
        Self {
            label,
            icon,
            danger: false,
            separator: false,
            disabled: false,
            hint: None,
            hint_text: None,
            on_select,
        }
    }
}

/// The "…" row-actions menu (`Menu` in `components/ui.tsx`): a floating `menu.float` below the
/// button, closing on Escape or a click outside.
#[component]
pub fn Menu(
    label: String,
    items: Vec<MenuItem>,
    /// A text button (`New offering`) instead of the "…" icon.
    #[prop(optional)]
    text: Option<String>,
    /// The text button's style: `line` (hairline, default) or `dark` (primary).
    #[prop(default = "line")]
    variant: &'static str,
    #[prop(default = "plus")] icon: &'static str,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let position = RwSignal::new((0.0_f64, 0.0_f64));
    let button = NodeRef::<html::Button>::new();
    let container = NodeRef::<html::Span>::new();
    let button_items = items.clone();
    let item_count = items.len();
    let button_label = label.clone();
    let button_text = text.clone();

    let toggle = move |_| {
        if open.get_untracked() {
            open.set(false);
            return;
        }
        if let Some(element) = button.get_untracked() {
            let rect = element.get_bounding_client_rect();
            let height = item_count as f64 * 34.0 + 12.0;
            let window_height = web_sys::window()
                .and_then(|window| window.inner_height().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(800.0);
            let window_width = web_sys::window()
                .and_then(|window| window.inner_width().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(1280.0);
            let top = if rect.bottom() + height + 8.0 > window_height {
                (rect.top() - height - 4.0).max(8.0)
            } else {
                rect.bottom() + 4.0
            };
            let left = if text.is_some() {
                if variant == "dark" {
                    (rect.right() - 232.0).max(8.0).min(window_width - 240.0)
                } else {
                    rect.left().max(8.0).min(window_width - 240.0)
                }
            } else {
                (rect.right() - 232.0).max(8.0).min(window_width - 240.0)
            };
            position.set((top, left));
        }
        open.set(true);
    };

    let outside = move |event: web_sys::MouseEvent| {
        if !open.get_untracked() {
            return;
        }
        let inside = container
            .get_untracked()
            .zip(event.target())
            .map(|(element, target)| {
                element.contains(Some(target.unchecked_ref::<web_sys::Node>()))
            })
            .unwrap_or(false);
        if !inside {
            open.set(false);
        }
    };
    let handle = window_event_listener(leptos::ev::mousedown, outside);
    on_cleanup(move || handle.remove());

    view! {
        <span class="rmenu" node_ref=container on:click=move |event: web_sys::MouseEvent| event.stop_propagation()>
            {match button_text {
                Some(text) => view! {
                    <button node_ref=button type="button" class=format!("btn btn-{variant}") aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=toggle>
                        <Icon name=icon />
                        {text}
                    </button>
                }.into_any(),
                None => view! {
                    <button node_ref=button type="button" class="ib" aria-label=button_label aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=toggle>
                        <Icon name="more" />
                    </button>
                }.into_any(),
            }}
            {move || {
                open.get()
                    .then(|| {
                        let (top, left) = position.get();
                        let entries = button_items
                            .iter()
                            .map(|item| {
                                let item = item.clone();
                                if item.separator {
                                    return view! { <hr /> }.into_any();
                                }
                                let label = item.label;
                                let icon = item.icon;
                                let select = item.on_select;
                                let class = if item.danger { "danger" } else { "" };
                                let hint = item.hint.filter(|_| item.disabled);
                                let hint_text = item.hint_text.clone().filter(|_| item.disabled && item.hint.is_none());
                                let title = hint.map(str::to_string).or(hint_text.clone());
                                view! {
                                    <button
                                        type="button"
                                        role="menuitem"
                                        class=class
                                        disabled=item.disabled
                                        title=title
                                        on:click=move |_| {
                                            if item.disabled {
                                                return;
                                            }
                                            open.set(false);
                                            select.run(());
                                        }
                                    >
                                        <Icon name=icon />
                                        <span>{label}</span>
                                        {hint.map(|hint| view! { <small>{hint}</small> })}
                                        {hint_text.map(|hint| view! { <small>{hint}</small> })}
                                    </button>
                                }
                                .into_any()
                            })
                            .collect_view();
                        view! {
                            <div class="menu float" role="menu" aria-label=label.clone() style=format!("top:{top}px;left:{left}px")>
                                {entries}
                            </div>
                        }
                    })
            }}
        </span>
    }
}
