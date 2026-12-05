//! The Account settings shell and its two row primitives, ported from
//! `apps/dashboard/src/pages/account/AccountLayout.tsx`. The project sidebar is replaced by the
//! account sections; the project switcher and top bar stay so people can go back.

use leptos::prelude::*;
use leptos_router::hooks::use_location;

use crate::api::{Me, Project};
use crate::components::icons::Icon;
use crate::pages::shell::Shell;
use crate::session::Session;

pub const SECTIONS: [(&str, &str, &str); 6] = [
    ("general", "General", "user"),
    ("billing", "Billing", "dollar"),
    ("security", "Security", "shield"),
    ("notifications", "Notifications", "bell"),
    ("interface", "Interface", "palette"),
    ("date-and-region", "Date and region", "globe"),
];

/// The project the dashboard showed last, for the switcher and the way back.
pub fn last_project(me: &Me) -> Option<Project> {
    let last = web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item("fr-last-project").ok().flatten())
        .unwrap_or_default();
    me.projects
        .iter()
        .find(|project| project.id == last)
        .or_else(|| me.projects.first())
        .cloned()
}

fn account_nav(back: Option<Project>) -> AnyView {
    let path = use_location().pathname;
    let sections = SECTIONS
        .iter()
        .map(|(id, label, icon)| {
            let href = format!("/account/{id}");
            let href_for_class = href.clone();
            let href_for_current = href.clone();
            let active_path = path;
            view! {
                <a
                    class=move || {
                        if active_path.get() == href_for_class {
                            "it active"
                        } else {
                            "it"
                        }
                    }
                    href=href.clone()
                    aria-current=move || (active_path.get() == href_for_current).then_some("page")
                >
                    <Icon name=*icon />
                    {*label}
                </a>
            }
        })
        .collect_view();
    view! {
        <nav class="nav" aria-label="Account settings">
            {back
                .map(|project| {
                    view! {
                        <a class="it acct-back" href=format!("/projects/{}/overview", project.id)>
                            <Icon name="back" />
                            <span>"Back to "{project.name}</span>
                        </a>
                    }
                })}
            <div class="acct-nav-h">"Account settings"</div>
            {sections}
        </nav>
        <div class="nav-foot">
            <a class="it" href="https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/account-settings.md" target="_blank" rel="noreferrer">
                <Icon name="docs" />
                "Account settings guide"
            </a>
        </div>
    }
    .into_any()
}

/// The account page shell: the title, the account email as its subtitle, and the section content.
#[component]
pub fn AccountLayout(
    section: &'static str,
    #[prop(optional, into)] sub: Option<String>,
    /// A leading word before the email ("Self-hosted", "FullRevenue Cloud").
    #[prop(optional)]
    sub_prefix: Option<Signal<String>>,
    children: ChildrenFn,
) -> impl IntoView {
    let session = expect_context::<Session>();
    let label = SECTIONS
        .iter()
        .find(|(id, _, _)| *id == section)
        .map(|(_, label, _)| *label)
        .unwrap_or("Account");
    let back = Memo::new(move |_| session.me.get().and_then(|me| last_project(&me)));
    let project_id = Memo::new(move |_| back.get().map(|project| project.id).unwrap_or_default());
    let subtitle_text = Memo::new(move |_| {
        session
            .me
            .get()
            .map(|me| match (sub.clone(), sub_prefix) {
                (Some(sub), None) => sub,
                (_, Some(prefix)) => format!("{} · {}", prefix.get(), me.user.email),
                (None, None) => me.user.email,
            })
            .unwrap_or_default()
    });
    let content = children;
    view! {
        {move || {
            let project = project_id.get();
            let content_for_shell = content.clone();
            view! {
                <Shell
                    title=label.to_string()
                    project_id=project
                    root="Account".to_string()
                    sidebar=account_nav(back.get())
                    crumbs=view! { <b>{label}</b> }.into_any()
                >
                    <div class="page narrow acct" data-section=section>
                        <div class="head">
                            <div>
                                <h1>{label}</h1>
                                <p>{move || subtitle_text.get()}</p>
                            </div>
                        </div>
                        {content_for_shell()}
                    </div>
                </Shell>
            }
            .into_any()
        }}
    }
}

/// A section panel: title, an optional muted line, then rows.
#[component]
pub fn Section(
    #[prop(into)] title: String,
    #[prop(optional, into)] sub: Option<String>,
    /// A sub line with its own text nodes (React's JSX interpolation splits them).
    #[prop(optional)]
    sub_view: Option<AnyView>,
    #[prop(optional, into)] id: Option<String>,
    #[prop(default = false)] danger: bool,
    #[prop(optional)] action: Option<AnyView>,
    children: Children,
) -> impl IntoView {
    let class = if danger {
        "panel acct-sec danger"
    } else {
        "panel acct-sec"
    };
    let labelled = id.as_ref().map(|id| format!("{id}-h"));
    let heading = labelled.clone();
    view! {
        <section class=class id=id aria-labelledby=labelled>
            <div class="ph">
                <b id=heading>{title}</b>
                {action}
            </div>
            {sub_view.or_else(|| sub.map(|sub| view! { <p class="acct-sub">{sub}</p> }.into_any()))}
            <div class="acct-body">{children()}</div>
        </section>
    }
}

/// One labelled row: label and help on the left, the control on the right.
#[component]
pub fn Row(
    #[prop(into)] label: String,
    #[prop(optional)] help: Option<AnyView>,
    #[prop(optional, into)] html_for: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="acct-row">
            <div class="acct-row-l">
                {match html_for {
                    Some(html_for) => view! { <label for=html_for>{label}</label> }.into_any(),
                    None => view! { <span class="acct-label">{label}</span> }.into_any(),
                }}
                {help}
            </div>
            <div class="acct-row-r">{children()}</div>
        </div>
    }
}
