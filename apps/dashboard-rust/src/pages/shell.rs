//! The app shell: sidebar (brand, project switcher, RevenueCat's navigation in order), top bar
//! (breadcrumb, search, AI, docs, theme), the email-verification banner and the page's scroll area.
//!
//! Markup and class names are those of `apps/dashboard/src/components/Shell.tsx`; the navigation is
//! RevenueCat's information architecture in the same order. The Rust dashboard only has the Overview
//! so far, so every link opens it (a link to a page that does not exist yet falls back to the first
//! project's Overview).

use leptos::html;
use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::{Icon, Mark};
use crate::fmt::encode_uri_component;
use crate::session::Session;

/// One sidebar entry: a page link, or a group whose children open under it.
#[derive(Clone, Copy)]
pub enum Entry {
    Link(NavLink),
    Group(GroupNav),
}

#[derive(Clone, Copy)]
pub struct NavLink {
    pub label: &'static str,
    pub to: &'static str,
    pub icon: &'static str,
    pub badge: Option<&'static str>,
    /// The link is active only on its own page (React's `<NavLink end>`), not on its children.
    pub end: bool,
    /// Cloud-only items (Benchmarks) are hidden unless the account has the feature.
    pub feature: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct GroupNav {
    pub label: &'static str,
    pub icon: &'static str,
    pub children: &'static [Entry],
}

const fn link(
    label: &'static str,
    to: &'static str,
    icon: &'static str,
    badge: Option<&'static str>,
    end: bool,
    feature: Option<&'static str>,
) -> Entry {
    Entry::Link(NavLink {
        label,
        to,
        icon,
        badge,
        end,
        feature,
    })
}

const fn group(label: &'static str, icon: &'static str, children: &'static [Entry]) -> Entry {
    Entry::Group(GroupNav {
        label,
        icon,
        children,
    })
}

/// RevenueCat's sidebar information architecture, in order (`NAV` in `components/Shell.tsx`).
const NAV: &[Entry] = &[
    link("Overview", "overview", "overview", None, true, None),
    group(
        "Analytics",
        "analytics",
        &[
            link("Charts", "charts", "", None, false, None),
            link("Attribution", "attribution", "", None, false, None),
            link(
                "Benchmarks",
                "benchmarks",
                "",
                None,
                false,
                Some("benchmarks"),
            ),
        ],
    ),
    link("Customers", "customers", "customers", None, false, None),
    group(
        "Product catalog",
        "catalog",
        &[
            link(
                "Offerings",
                "product-catalog/offerings",
                "",
                None,
                false,
                None,
            ),
            link(
                "Products",
                "product-catalog/products",
                "",
                None,
                false,
                None,
            ),
            link(
                "Entitlements",
                "product-catalog/entitlements",
                "",
                None,
                false,
                None,
            ),
            link(
                "In-app currencies",
                "product-catalog/virtual-currencies",
                "",
                None,
                false,
                None,
            ),
            link("Web discounts", "web-discounts", "", None, false, None),
        ],
    ),
    link("Paywalls", "paywalls", "paywalls", None, false, None),
    link("Onboardings", "onboardings", "funnels", None, false, None),
    link("Deep links", "deep-links", "web", None, false, None),
    link("Targeting", "targeting", "targeting", None, false, None),
    link(
        "Experiments",
        "experiments",
        "experiments",
        None,
        false,
        None,
    ),
    link("Funnels", "funnels", "funnels", None, false, None),
    group(
        "Ads",
        "ads",
        &[
            link("Overview", "ads", "", None, true, None),
            link("Rewards", "ads/rewards", "", None, false, None),
        ],
    ),
    group(
        "Lifecycle",
        "lifecycle",
        &[
            link(
                "Customer Center",
                "lifecycle/customer-center",
                "",
                None,
                false,
                None,
            ),
            link("Support", "lifecycle/support", "", None, false, None),
            link("Retention", "lifecycle/retention", "", None, false, None),
            link(
                "Refund control",
                "lifecycle/refund-control",
                "",
                None,
                false,
                None,
            ),
            link(
                "Payment recovery",
                "lifecycle/payment-recovery",
                "",
                None,
                false,
                None,
            ),
            link("Win-back", "lifecycle/winback", "", None, false, None),
        ],
    ),
    link("Auth", "auth", "auth", Some("BETA"), false, None),
];

/// The second sidebar block (`FOOT` in `components/Shell.tsx`).
const FOOT: &[Entry] = &[
    link("Apps", "apps", "apps", None, false, None),
    link("Web", "web", "web", None, false, None),
    link("API keys", "api-keys", "key", None, false, None),
    link(
        "Integrations",
        "integrations",
        "integrations",
        None,
        false,
        None,
    ),
    link(
        "Project settings",
        "settings",
        "settings",
        None,
        false,
        None,
    ),
];

/// Whether a link is the current page: exact for `end` links, a path prefix for the others
/// (React Router's `NavLink` rules).
fn is_active(path: &str, href: &str, end: bool) -> bool {
    if path == href {
        true
    } else if end {
        false
    } else {
        path.starts_with(&format!("{href}/"))
    }
}

fn any_child_active(children: &'static [Entry], base: &str, path: &str) -> bool {
    children.iter().any(|child| match child {
        Entry::Link(link) => is_active(path, &format!("{base}/{}", link.to), link.end),
        Entry::Group(group) => any_child_active(group.children, base, path),
    })
}

fn feature_on(entry: &Entry, session: Session) -> bool {
    let feature = match entry {
        Entry::Link(link) => link.feature,
        Entry::Group(_) => None,
    };
    match feature {
        None => true,
        Some("benchmarks") => session
            .me
            .get()
            .and_then(|me| me.account)
            .and_then(|account| account.features)
            .and_then(|features| features.benchmarks)
            .unwrap_or(false),
        Some(_) => false,
    }
}

#[component]
fn NavItem(entry: &'static Entry, base: String) -> AnyView {
    let location = use_location();
    let session = expect_context::<Session>();
    match entry {
        Entry::Link(link) => {
            let NavLink {
                label,
                to,
                icon,
                badge,
                end,
                ..
            } = *link;
            let href = format!("{base}/{to}");
            let path = location.pathname;
            let active_class = {
                let href = href.clone();
                move || {
                    if is_active(&path.get(), &href, end) {
                        "it active"
                    } else {
                        "it"
                    }
                }
            };
            let icon = (!icon.is_empty()).then(|| view! { <Icon name=icon /> });
            let badge = badge.map(|badge| view! { <span class="soon">{badge}</span> });
            let current = {
                let href = href.clone();
                move || is_active(&path.get(), &href, end).then_some("page")
            };
            view! {
                <a href=href class=active_class aria-current=current>
                    {icon}
                    {label}
                    {badge}
                </a>
            }
            .into_any()
        }
        Entry::Group(GroupNav {
            label,
            icon,
            children,
        }) => {
            let base_for_state = base.clone();
            let path = location.pathname;
            let initially_open = any_child_active(children, &base, &path.get_untracked())
                || *label == "Product catalog";
            let open = RwSignal::new(initially_open);
            let base_for_effect = base_for_state.clone();
            Effect::new(move |_| {
                if any_child_active(children, &base_for_effect, &path.get()) {
                    open.set(true);
                }
            });
            let base_for_children = base.clone();
            let session_for_children = session;
            let children_view = move || {
                open.get().then(|| {
                    view! {
                        <div class="sub">
                            {children
                                .iter()
                                .filter(|child| feature_on(child, session_for_children))
                                .map(|child| view! { <NavItem entry=child base=base_for_children.clone() /> })
                                .collect_view()}
                        </div>
                    }
                })
            };
            view! {
                <button class="it" type="button" aria-expanded=move || open.get().to_string() on:click=move |_| open.set(!open.get_untracked())>
                    <Icon name=icon />
                    {*label}
                    <Icon name="chev" class="i chev" />
                </button>
                {children_view}
            }
            .into_any()
        }
    }
}

/// Below 900px the sidebar is a sheet opened from the top bar; it closes whenever the page changes.
#[component]
pub fn Shell(
    #[prop(into)] title: String,
    project_id: String,
    #[prop(optional)] crumbs: Option<AnyView>,
    /// Replaces the project navigation (Account settings' own sections).
    #[prop(optional)]
    sidebar: Option<AnyView>,
    /// The first breadcrumb instead of the project's name ("Account").
    #[prop(optional, into)]
    root: Option<String>,
    children: Children,
) -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let location = use_location();
    let base = format!("/projects/{project_id}");
    let home = if project_id.is_empty() {
        "/".to_string()
    } else {
        format!("{base}/overview")
    };
    let has_sidebar = sidebar.is_some();
    let menu = RwSignal::new(false);

    // The account (project names, email banner). `/auth/me` is only asked for a signed-in session,
    // so a signed-out browser never sees a 401 in its console.
    Effect::new(move |_| {
        if session.signed_in() {
            session.ensure_me();
        }
    });

    // Account settings → Interface: the saved theme and tint apply to every page, like
    // `PrefsProvider` in `main.tsx`.
    Effect::new(move |_| {
        if let Some(me) = session.me.get() {
            if let Some(preferences) = me.user.preferences {
                crate::pages::account_lib::apply_theme(&preferences.theme);
                crate::pages::account_lib::apply_tint(preferences.tint.as_deref());
            }
        }
    });

    // Signed out (an old bookmark): sign in, then come back to this exact page.
    let navigate_for_auth = navigate.clone();
    let location_for_redirect = location.clone();
    let redirected = RwSignal::new(false);
    Effect::new(move |_| {
        if redirected.get_untracked() {
            return;
        }
        if let Some(error) = session.me_error.get() {
            if error.unauthorized() {
                redirected.set(true);
                let next = current_path(&location_for_redirect);
                navigate_for_auth(
                    &format!("/login?next={}", encode_uri_component(&next)),
                    NavigateOptions {
                        replace: true,
                        ..Default::default()
                    },
                );
            }
        }
    });

    let document_title = title.clone();
    Effect::new(move |_| set_document_title(&format!("{document_title} · FullRevenue")));

    // The page changed: close the mobile sheet.
    let menu_for_location = menu;
    Effect::new(move |_| {
        let _ = location.pathname.get();
        menu_for_location.set(false);
    });

    let project_name = {
        let project_id = project_id.clone();
        move || {
            session
                .me
                .get()
                .and_then(|me| {
                    me.projects
                        .into_iter()
                        .find(|project| project.id == project_id)
                })
                .map(|project| project.name)
                .unwrap_or_else(|| "Project".to_string())
        }
    };
    let project_name_for_title = project_name.clone();
    let root_for_crumb = root.clone();
    let crumb_name = move || match root_for_crumb.clone() {
        Some(root) => root,
        None => project_name_for_title(),
    };
    let crumb_title = crumb_name.clone();
    let crumb_project = crumb_name.clone();

    let base_for_nav = base.clone();
    let base_for_ai = base.clone();
    view! {
        <div class="shell">
            {move || menu.get().then(|| view! { <button type="button" class="side-scrim" aria-label="Close menu" on:click=move |_| menu.set(false)></button> })}
            <aside class=move || if menu.get() { "side open" } else { "side" } aria-label="Sidebar" id="sidebar">
                <div class="brand">
                    <a href=home.clone() aria-label="FullRevenue home">
                        <Mark />
                    </a>
                    {move || (session.me.get().is_some()).then(|| view! { <ProjectSwitcher project_id=project_id.clone() /> })}
                </div>
                {sidebar.or_else(|| Some(view! {
                    <nav class="nav" aria-label="Project">
                        {NAV.iter().map(|entry| view! { <NavItem entry=entry base=base_for_nav.clone() /> }).collect_view()}
                    </nav>
                    <div class="nav-foot">
                        {FOOT.iter().map(|entry| view! { <NavItem entry=entry base=base.clone() /> }).collect_view()}
                    </div>
                }.into_any()))}
            </aside>
            <div class="main">
                <header class="top">
                    <style inner_html=CRUMB_CSS></style>
                    <button
                        type="button"
                        class="ib menu-btn"
                        aria-label="Menu"
                        aria-controls="sidebar"
                        aria-expanded=move || menu.get().to_string()
                        on:click=move |_| menu.set(!menu.get_untracked())
                    >
                        <Icon name="menu" />
                    </button>
                    <nav class="crumb" aria-label="Breadcrumb">
                        <span class="crumb-project" title=crumb_title>{crumb_project}</span>
                        <span class="crumb-sep">"/"</span>
                        {crumbs.unwrap_or_else(|| view! { <b>{title.clone()}</b> }.into_any())}
                    </nav>
                    <div class="top-r">
                        {(!has_sidebar).then(|| view! {
                            <SearchForm base=base.clone() />
                            <a class=move || if location.pathname.get().starts_with(&format!("{base_for_ai}/ai")) { "ib ai-top on" } else { "ib ai-top" } href=format!("{base}/ai") aria-label="FullRevenue AI" title="FullRevenue AI">
                                <Icon name="spark" />
                            </a>
                        })}
                        <a class="ib" href="https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md" target="_blank" rel="noreferrer" aria-label="Docs">
                            <Icon name="docs" />
                        </a>
                        <button class="ib" type="button" aria-label="Toggle light and dark" on:click=toggle_theme>
                            <Icon name="moon" />
                        </button>
                    </div>
                </header>
                {move || {
                    session
                        .me
                        .get()
                        .and_then(|me| me.account)
                        .filter(|account| account.email_verification_required)
                        .map(|_| view! { <VerifyBanner /> })
                }}
                <div class="scroll">{children()}</div>
            </div>
        </div>
    }
}

/// Breadcrumbs never run under the top-bar icons (`CRUMB_CSS` in `components/Shell.tsx`).
const CRUMB_CSS: &str = "
.top .crumb{flex:1 1 auto;min-width:0;overflow:hidden;white-space:nowrap}
.top .top-r{flex:none}
.top .crumb>*{flex:0 3 auto;min-width:1.6em;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.top .crumb>.crumb-project{min-width:2.5em}
.top .crumb>.crumb-sep,.top .crumb>span:not(.crumb-project){flex:none;min-width:0;overflow:visible}
.top .crumb>b:last-child{flex-shrink:1;min-width:3em}
";

#[component]
fn SearchForm(base: String) -> impl IntoView {
    let navigate = use_navigate();
    let query = RwSignal::new(String::new());
    let submit = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        let q = query.get_untracked().trim().to_string();
        if !q.is_empty() {
            navigate(
                &format!("{base}/customers?q={}", encode_uri_component(&q)),
                NavigateOptions::default(),
            );
        }
    };
    view! {
        <form class="search" role="search" on:submit=submit>
            <Icon name="search" />
            <input
                aria-label="Search customers"
                placeholder="Search customers, transactions, IDs"
                prop:value=move || query.get()
                on:input=move |ev| query.set(event_target_value(&ev))
            />
            <kbd>"⌘K"</kbd>
        </form>
    }
}

/// The project switcher: the current project, then every project, then the account actions
/// (`ProjectSwitcher` in `components/Shell.tsx`).
#[component]
fn ProjectSwitcher(project_id: String) -> impl IntoView {
    let session = expect_context::<Session>();
    let open = RwSignal::new(false);
    // Set by a menu item, read by one navigation effect: the router's `navigate` closure stays here
    // instead of being moved into every item.
    let goto = RwSignal::new(None::<String>);
    let container = NodeRef::<html::Div>::new();

    let navigate = use_navigate();
    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            open.set(false);
            navigate(&path, NavigateOptions::default());
        }
    });

    let handle = window_event_listener(leptos::ev::mousedown, move |ev: web_sys::MouseEvent| {
        if !open.get_untracked() {
            return;
        }
        let inside = container
            .get_untracked()
            .zip(ev.target())
            .map(|(element, target)| {
                element.contains(Some(target.unchecked_ref::<web_sys::Node>()))
            })
            .unwrap_or(false);
        if !inside {
            open.set(false);
        }
    });
    on_cleanup(move || handle.remove());

    let current = {
        let project_id = project_id.clone();
        move || {
            session
                .me
                .get()
                .and_then(|me| {
                    me.projects
                        .into_iter()
                        .find(|project| project.id == project_id)
                })
                .map(|project| project.name)
        }
    };
    let projects = move || session.me.get().map(|me| me.projects).unwrap_or_default();
    let current_for_initial = current.clone();
    let current_for_name = current.clone();

    view! {
        <div node_ref=container style="flex:1;min-width:0;position:relative">
            <button class="proj" type="button" aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=move |_| open.set(!open.get_untracked()) style="width:100%">
                <span class="ic">{move || current_for_initial().map(|name| name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()).unwrap_or_else(|| "?".to_string())}</span>
                <b>{move || current_for_name().unwrap_or_else(|| "Select a project".to_string())}</b>
                <Icon name="updown" />
            </button>
            {move || {
                open.get().then(|| {
                    view! {
                        <div class="menu" role="menu">
                            {projects()
                                .into_iter()
                                .map(|project| {
                                    let id = project.id.clone();
                                    view! {
                                        <button role="menuitem" type="button" on:click=move |_| goto.set(Some(format!("/projects/{id}/overview")))>
                                            {project.name}
                                        </button>
                                    }
                                })
                                .collect_view()}
                            <hr />
                            <button role="menuitem" type="button" on:click=move |_| goto.set(Some("/projects/new".to_string()))>
                                <Icon name="plus" />
                                "New project"
                            </button>
                            <button role="menuitem" type="button" on:click=move |_| goto.set(Some("/projects/receive".to_string()))>
                                <Icon name="arrow" />
                                "Receive a project"
                            </button>
                            <button role="menuitem" type="button" on:click=move |_| goto.set(Some("/account".to_string()))>
                                <Icon name="settings" />
                                "Account settings"
                            </button>
                            <button role="menuitem" type="button" on:click=move |_| session.sign_out()>
                                <Icon name="logout" />
                                "Sign out"
                            </button>
                        </div>
                    }
                })
            }}
        </div>
    }
}

/// FullRevenue Cloud: shown until the account's email is confirmed.
#[component]
fn VerifyBanner() -> impl IntoView {
    let session = expect_context::<Session>();
    let state = RwSignal::new(VerifyState::Idle);
    let email = move || session.me.get().map(|me| me.user.email).unwrap_or_default();
    let send = move |_| {
        state.set(VerifyState::Sending);
        spawn_local(async move {
            match api::post_empty::<serde_json::Value>("/auth/email/verify/resend").await {
                Ok(_) => state.set(VerifyState::Sent),
                Err(error) => state.set(VerifyState::Failed(error.message)),
            }
        });
    };
    view! {
        <div class="verify-banner" role="status">
            <span>
                "Confirm your email address. We sent a link to " <b>{email}</b>
                "; you need it to create secret API keys and invite people."
            </span>
            {move || match state.get() {
                VerifyState::Sent => view! { <span class="subtle">"Sent. Check your inbox."</span> }.into_any(),
                VerifyState::Sending => view! { <button type="button" class="btn btn-line" disabled=true>"Sending…"</button> }.into_any(),
                _ => view! { <button type="button" class="btn btn-line" on:click=send>"Send a new link"</button> }.into_any(),
            }}
            {move || match state.get() {
                VerifyState::Failed(message) => Some(view! { <span class="err" role="alert">{message}</span> }),
                _ => None,
            }}
        </div>
    }
}

#[derive(Clone, PartialEq, Eq)]
enum VerifyState {
    Idle,
    Sending,
    Sent,
    Failed(String),
}

pub fn set_document_title(title: &str) {
    if let Some(document) = web_sys::window().and_then(|window| window.document()) {
        document.set_title(title);
    }
}

/// The current path and its query string. `Location::search` has no leading `?`, unlike the
/// browser's `location.search`, so it is added here before it travels as `?next=`.
pub fn current_path(location: &leptos_router::location::Location) -> String {
    let pathname = location.pathname.get_untracked();
    let search = location.search.get_untracked();
    if search.is_empty() {
        pathname
    } else {
        format!("{pathname}?{search}")
    }
}

/// `/auth/config` could not be reached (the API is down). Every page that waits for the session
/// shows this instead of an empty screen.
#[component]
pub fn ServerUnavailable() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <main class="auth">
            <section class="auth-card" role="alert">
                <Mark size=36 />
                <div>
                    <h1>"The server could not be reached"</h1>
                    <p>{move || session.config_error.get().unwrap_or_else(|| "Check that the API is running, then try again.".to_string())}</p>
                </div>
                <button class="btn btn-dark btn-lg" type="button" on:click=move |_| session.reload_config()>"Try again"</button>
            </section>
        </main>
    }
}

/// The theme the page shows (Account settings → Interface): the `data-theme` attribute when the
/// person chose one, else the system preference.
fn dark_now() -> bool {
    if let Some(root) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
    {
        if let Some(theme) = root.get_attribute("data-theme") {
            return theme == "dark";
        }
        return web_sys::window()
            .and_then(|window| {
                window
                    .match_media("(prefers-color-scheme: dark)")
                    .ok()
                    .flatten()
            })
            .map(|query| query.matches())
            .unwrap_or(false);
    }
    false
}

fn toggle_theme(_: web_sys::MouseEvent) {
    let dark = !dark_now();
    if let Some(root) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
    {
        let _ = root.set_attribute("data-theme", if dark { "dark" } else { "light" });
    }
}
