//! Sign in and sign up, byte-for-byte the markup of `apps/dashboard/src/pages/Auth.tsx`:
//! `form.auth-card`, the Mark, the fields and hints, the banners, the SSO button when the server
//! offers it, and the closed sign-up card of a self-hosted server.
//!
//! `POST /auth/login` sends `{email, password}` with the session cookie (same-origin); `/auth/config`
//! decides whether the form is shown at all, so a signed-out browser never asks the 401 of
//! `/auth/me`. Two-factor accounts get the second step (`POST /auth/login/2fa`).

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_query_map};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError, AuthConfig, LoginResponse, Me};
use crate::components::icons::Mark;
use crate::fmt::encode_uri_component;
use crate::pages::shell::set_document_title;
use crate::session::{home_path, Session};

/// What a failed single sign-on says (`SSO_ERRORS` in `pages/Auth.tsx`); only these texts are shown,
/// so a link cannot put words of its choosing on the sign-in page.
const SSO_ERRORS: &[(&str, &str)] = &[
    (
        "failed",
        "Single sign-on failed. Try again, or ask your administrator to check the connection.",
    ),
    (
        "connection_off",
        "This single sign-on connection is turned off.",
    ),
    (
        "rate_limited",
        "Too many sign-in attempts. Try again in a minute.",
    ),
    (
        "not_set_up",
        "Single sign-on is not set up for this email address.",
    ),
    (
        "domain_not_verified",
        "Your email address is not on a domain this organization verified.",
    ),
    (
        "access_removed",
        "Your access to this organization was removed. Ask your administrator.",
    ),
    (
        "not_a_member",
        "Ask your administrator to add you to the organization before you sign in with SSO.",
    ),
    (
        "other_browser",
        "This sign-in was started in another browser or has expired. Start it again here.",
    ),
    (
        "idp_error",
        "Your identity provider did not complete the sign-in.",
    ),
];

/// The text of an `?sso_error=` code, `failed` for an unknown one.
fn sso_error_text(code: &str) -> &'static str {
    SSO_ERRORS
        .iter()
        .find(|(key, _)| *key == code)
        .map(|(_, text)| *text)
        .unwrap_or(SSO_ERRORS[0].1)
}

/// Where to go after signing in. Only paths on this site: browsers read `//host` and `/\host` as
/// another site, so those are refused, like `sameSitePath` in `pages/Auth.tsx`.
fn same_site_path(raw: &str) -> Option<String> {
    if raw.starts_with('/') && !raw.starts_with("//") && !raw.starts_with("/\\") {
        Some(raw.to_string())
    } else {
        None
    }
}

/// Keeps the destination when people switch between sign in, sign up and forgot password.
fn with_next(path: &str, next: Option<&str>) -> String {
    match next {
        Some(next) => format!(
            "{path}{}next={}",
            if path.contains('?') { "&" } else { "?" },
            encode_uri_component(next)
        ),
        None => path.to_string(),
    }
}

fn looks_like_email(value: &str) -> bool {
    let value = value.trim();
    !value.chars().any(char::is_whitespace)
        && match value.split_once('@') {
            Some((before, after)) => {
                !before.is_empty()
                    && after.contains('.')
                    && !after.starts_with('.')
                    && !after.ends_with('.')
            }
            None => false,
        }
}

fn focus(id: &str) {
    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
    {
        if let Ok(element) = element.dyn_into::<web_sys::HtmlElement>() {
            let _ = element.focus();
        }
    }
}

/// A full page load to the identity provider, which answers with redirects.
fn start_sso(url: Option<String>, email: &str, next: Option<&str>) -> Result<(), ()> {
    let mut target = match url {
        Some(url) => url,
        None => {
            if !looks_like_email(email) {
                return Err(());
            }
            format!("/sso/start?email={}", encode_uri_component(email.trim()))
        }
    };
    if let Some(next) = next {
        target.push_str(if target.contains('?') { "&" } else { "?" });
        target.push_str("next=");
        target.push_str(&encode_uri_component(next));
    }
    if let Some(window) = web_sys::window() {
        let _ = window.location().set_href(&target);
    }
    Ok(())
}

/// `POST /auth/login` answered: fetch the account, then open its first project.
async fn finish_login(session: Session, next: Option<String>) -> Result<String, ApiError> {
    let me = api::get::<Me>("/auth/me").await?;
    let target = next.unwrap_or_else(|| home_path(&me));
    session.set_me(me);
    Ok(target)
}

/// The sign-in page's signals. Every field is `Copy`, so the handlers and the small view closures
/// can share it without moving anything out of the page.
#[derive(Clone, Copy)]
struct AuthState {
    signup: bool,
    next: RwSignal<Option<String>>,
    deleted: bool,
    sso_error: Option<&'static str>,
    config: RwSignal<Option<AuthConfig>>,
    email: RwSignal<String>,
    password: RwSignal<String>,
    name: RwSignal<String>,
    project_name: RwSignal<String>,
    referral: RwSignal<Option<String>>,
    error: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
    sso_url: RwSignal<Option<String>>,
    challenge: RwSignal<Option<String>>,
    code: RwSignal<String>,
    recovery: RwSignal<bool>,
    code_error: RwSignal<Option<String>>,
    code_busy: RwSignal<bool>,
    /// Set by a form, read by one navigation effect: the router's `navigate` closure stays in one
    /// place instead of being captured by every handler.
    goto: RwSignal<Option<String>>,
}

impl AuthState {
    fn next_value(self) -> Option<String> {
        self.next.get_untracked()
    }

    fn closed(self) -> bool {
        self.config
            .get()
            .map(|config| config.signup == "closed")
            .unwrap_or(false)
    }

    fn cloud(self) -> bool {
        self.config
            .get()
            .map(|config| config.edition == "cloud")
            .unwrap_or(false)
    }

    fn sso_offered(self) -> bool {
        self.config
            .get()
            .and_then(|config| config.sso)
            .unwrap_or(false)
    }
}

#[component]
pub fn LoginPage(#[prop(default = false)] signup: bool) -> impl IntoView {
    let session = expect_context::<Session>();
    let query = use_query_map();
    let params = query.get_untracked();

    let state = AuthState {
        signup,
        next: RwSignal::new(params.get("next").as_deref().and_then(same_site_path)),
        deleted: params.get("deleted").as_deref() == Some("1"),
        sso_error: params.get("sso_error").map(|code| sso_error_text(&code)),
        config: session.config,
        email: RwSignal::new(params.get("email").unwrap_or_default()),
        password: RwSignal::new(String::new()),
        name: RwSignal::new(String::new()),
        project_name: RwSignal::new(String::new()),
        referral: RwSignal::new(params.get("ref")),
        error: RwSignal::new(None),
        busy: RwSignal::new(false),
        sso_url: RwSignal::new(None),
        challenge: RwSignal::new(None),
        code: RwSignal::new(String::new()),
        recovery: RwSignal::new(false),
        code_error: RwSignal::new(None),
        code_busy: RwSignal::new(false),
        goto: RwSignal::new(None),
    };

    Effect::new(move |_| {
        set_document_title(&format!(
            "{} · FullRevenue",
            if signup {
                "Create your account"
            } else {
                "Sign in"
            }
        ))
    });

    let navigate = use_navigate();
    Effect::new(move |_| {
        if let Some(path) = state.goto.get() {
            navigate(
                &path,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });

    // Already signed in: go where they were headed instead of showing the form again.
    Effect::new(move |_| {
        if session.signed_in() {
            session.ensure_me();
            if let Some(me) = session.me.get() {
                let target = state.next_value().unwrap_or_else(|| home_path(&me));
                state.goto.set(Some(target));
            }
        }
    });

    view! {
        {move || {
            if state.challenge.get().is_some() {
                view! { <ChallengeCard state=state /> }.into_any()
            } else if signup && state.closed() {
                view! { <ClosedCard state=state /> }.into_any()
            } else {
                view! { <PasswordCard state=state /> }.into_any()
            }
        }}
    }
}

/// The form (sign in and sign up), `form.auth-card` exactly as `pages/Auth.tsx` renders it.
#[component]
fn PasswordCard(state: AuthState) -> impl IntoView {
    let session = expect_context::<Session>();

    let submit = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        if state.busy.get_untracked() {
            return;
        }
        state.error.set(None);
        state.busy.set(true);
        let body = if state.signup {
            serde_json::json!({
                "email": state.email.get_untracked(),
                "password": state.password.get_untracked(),
                "name": state.name.get_untracked(),
                "project_name": state.project_name.get_untracked(),
                "ref": state.referral.get_untracked(),
            })
        } else {
            serde_json::json!({
                "email": state.email.get_untracked(),
                "password": state.password.get_untracked(),
            })
        };
        let path = if state.signup {
            "/auth/signup"
        } else {
            "/auth/login"
        };
        spawn_local(async move {
            match api::post::<LoginResponse, _>(path, &body).await {
                Ok(response) => {
                    if response.two_factor_required.unwrap_or(false) {
                        if let Some(challenge) = response.challenge {
                            state.challenge.set(Some(challenge));
                            state.busy.set(false);
                            return;
                        }
                    }
                    match finish_login(session, state.next_value()).await {
                        Ok(target) => state.goto.set(Some(target)),
                        Err(failure) => {
                            state.error.set(Some(failure.message));
                            state.busy.set(false);
                        }
                    }
                }
                Err(failure) => {
                    if failure.error_type() == Some("sso_required") {
                        if let Some(url) =
                            failure.body.get("sso_url").and_then(|value| value.as_str())
                        {
                            if url.starts_with('/') {
                                state.sso_url.set(Some(url.to_string()));
                            }
                        }
                    }
                    state.error.set(Some(failure.message));
                    state.busy.set(false);
                }
            }
        });
    };

    let start_sso_password = move |_| {
        if start_sso(
            None,
            &state.email.get_untracked(),
            state.next_value().as_deref(),
        )
        .is_err()
        {
            state.error.set(Some(
                "Enter your work email, then continue with SSO.".to_string(),
            ));
            focus("email");
        }
    };
    let start_sso_with_url = move |_| {
        let _ = start_sso(
            state.sso_url.get_untracked(),
            "",
            state.next_value().as_deref(),
        );
    };

    let login_link = move || with_next("/login", state.next_value().as_deref());
    let signup_link = move || with_next("/signup", state.next_value().as_deref());
    let forgot_password = move || {
        let path = if state.email.get().is_empty() {
            "/forgot-password".to_string()
        } else {
            format!(
                "/forgot-password?email={}",
                encode_uri_component(&state.email.get())
            )
        };
        with_next(&path, state.next_value().as_deref())
    };

    view! {
        <main class="auth">
            <form class="auth-card" on:submit=submit novalidate=true>
                <Mark size=36 />
                <div>
                    <h1>{if state.signup { "Create your account" } else { "Sign in to FullRevenue" }}</h1>
                    <p>
                        {move || {
                            if state.signup {
                                if state.cloud() {
                                    "Building and testing are free. Pro is $0 until your apps make $10,000 a month."
                                } else {
                                    "Subscriptions and in-app purchases for your apps."
                                }
                            } else {
                                "Welcome back."
                            }
                        }}
                    </p>
                </div>
                {state
                    .signup
                    .then(|| {
                        view! {
                            <div class="field">
                                <label for="name">"Your name"</label>
                                <input id="name" class="input" autocomplete="name" prop:value=move || state.name.get() on:input=move |ev| state.name.set(event_target_value(&ev)) />
                            </div>
                        }
                    })}
                <div class="field">
                    <label for="email">"Email"</label>
                    <input
                        id="email"
                        class="input"
                        type="email"
                        autocomplete="email"
                        required=true
                        prop:value=move || state.email.get()
                        on:input=move |ev| state.email.set(event_target_value(&ev))
                    />
                </div>
                <div class="field">
                    {move || {
                        if state.signup {
                            view! { <div class="label-row"><label for="password">"Password"</label></div> }.into_any()
                        } else {
                            view! {
                                <div class="label-row">
                                    <label for="password">"Password"</label>
                                    <a class="label-link" href=forgot_password()>"Forgot password?"</a>
                                </div>
                            }
                            .into_any()
                        }
                    }}
                    <input
                        id="password"
                        class="input"
                        type="password"
                        autocomplete=if state.signup { "new-password" } else { "current-password" }
                        required=true
                        minlength="8"
                        prop:value=move || state.password.get()
                        on:input=move |ev| state.password.set(event_target_value(&ev))
                    />
                    {state.signup.then(|| view! { <span class="hint">"At least 8 characters."</span> })}
                </div>
                {state
                    .signup
                    .then(|| {
                        view! {
                            <div class="field">
                                <label for="project">"First project"</label>
                                <input id="project" class="input" placeholder="e.g. Scanner" prop:value=move || state.project_name.get() on:input=move |ev| state.project_name.set(event_target_value(&ev)) />
                                <span class="hint">"A project holds your apps, products and customers."</span>
                            </div>
                        }
                    })}
                {move || {
                    (state.deleted && state.error.get().is_none())
                        .then(|| view! { <div class="banner ok" role="status">"Your account was deleted. We emailed you a confirmation."</div> })
                }}
                {move || {
                    state
                        .error
                        .get()
                        .or_else(|| state.sso_error.map(str::to_string))
                        .map(|message| view! { <div class="banner err" role="alert">{message}</div> })
                }}
                {move || state.sso_url.get().map(|_| view! {
                    <button class="btn btn-line btn-lg" type="button" on:click=start_sso_with_url>"Continue with SSO"</button>
                })}
                {move || {
                    (state.signup && state.cloud())
                        .then(|| view! {
                            <p class="hint">
                                "We email you a link to confirm the address. By creating an account you agree to the "
                                <a href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noopener" style="text-decoration:underline">"Terms"</a>
                                " and "
                                <a href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noopener" style="text-decoration:underline">"Privacy Policy"</a>
                                "."
                            </p>
                        })
                }}
                <button class="btn btn-dark btn-lg" type="submit" disabled=move || state.busy.get()>
                    {move || if state.busy.get() { "Please wait…" } else if state.signup { "Create account" } else { "Sign in" }}
                </button>
                {move || {
                    (!state.signup && state.sso_offered() && state.sso_url.get().is_none())
                        .then(|| view! {
                            <button class="btn btn-line btn-lg" type="button" on:click=start_sso_password>"Continue with SSO"</button>
                        })
                }}
                {move || {
                    if state.signup {
                        view! {
                            <p>
                                "Already have an account? "
                                <a href=login_link() style="text-decoration:underline">"Sign in"</a>
                            </p>
                        }
                        .into_any()
                    } else if state.closed() {
                        view! { <p>"Sign-up is closed on this server."</p> }.into_any()
                    } else {
                        view! {
                            <p>
                                "New to FullRevenue? "
                                <a href=signup_link() style="text-decoration:underline">"Create an account"</a>
                            </p>
                        }
                        .into_any()
                    }
                }}
            </form>
        </main>
    }
}

/// A self-hosted server that already has its owner account answers `/auth/config` with
/// `signup: "closed"` (`signup && closed` in `pages/Auth.tsx`).
#[component]
fn ClosedCard(state: AuthState) -> impl IntoView {
    let login_link = move || with_next("/login", state.next_value().as_deref());
    view! {
        <main class="auth">
            <section class="auth-card" aria-labelledby="closed-h">
                <Mark size=36 />
                <div>
                    <h1 id="closed-h">"Sign-up is closed"</h1>
                    <p>"This FullRevenue server already has its owner account, and it only lets the owner in."</p>
                </div>
                <p class="section-sub">
                    "Ask the owner for access. To let anyone who can reach this page create an account, the owner sets "
                    <code class="mono">"FULLREVENUE_ALLOW_SIGNUP=true"</code>
                    " in the server's "
                    <code class="mono">".env"</code>
                    " and restarts it."
                </p>
                <a class="btn btn-dark btn-lg" href=login_link()>"Sign in"</a>
            </section>
        </main>
    }
}

/// Sign-in, step 2: the code from the authenticator app, or a recovery code
/// (`components/TwoFactorStep.tsx`).
#[component]
fn ChallengeCard(state: AuthState) -> impl IntoView {
    let session = expect_context::<Session>();

    let submit = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        if state.code_busy.get_untracked() {
            return;
        }
        let Some(challenge) = state.challenge.get_untracked() else {
            return;
        };
        state.code_error.set(None);
        state.code_busy.set(true);
        let value = state.code.get_untracked();
        let body = if state.recovery.get_untracked() {
            serde_json::json!({ "challenge": challenge, "recovery_code": value.trim() })
        } else {
            serde_json::json!({
                "challenge": challenge,
                "code": value.chars().filter(|c| !c.is_whitespace()).collect::<String>(),
            })
        };
        spawn_local(async move {
            match api::post::<LoginResponse, _>("/auth/login/2fa", &body).await {
                Ok(_) => match finish_login(session, state.next_value()).await {
                    Ok(target) => state.goto.set(Some(target)),
                    Err(failure) => {
                        state.code_error.set(Some(failure.message));
                        state.code_busy.set(false);
                    }
                },
                Err(failure) => {
                    // The challenge is used up, expired or locked after too many tries: back to the password.
                    if failure.status == 400
                        || (failure.status == 429 && failure.message.contains("password again"))
                    {
                        state.challenge.set(None);
                        state.password.set(String::new());
                        state.error.set(Some(failure.message));
                    } else {
                        state.code_error.set(Some(failure.message));
                    }
                    state.code_busy.set(false);
                }
            }
        });
    };

    let ready = move || {
        let value = state.code.get();
        if state.recovery.get() {
            value.trim().chars().count() >= 10
        } else {
            value.chars().filter(|c| !c.is_whitespace()).count() == 6
        }
    };
    let toggle = move |_| {
        state.recovery.update(|mode| *mode = !*mode);
        state.code.set(String::new());
        state.code_error.set(None);
    };

    view! {
        <main class="auth">
            <form class="auth-card" on:submit=submit novalidate=true aria-label="Two-factor authentication">
                <Mark size=36 />
                <div>
                    <h1>"Two-factor authentication"</h1>
                    <p>
                        {move || {
                            if state.recovery.get() {
                                "Enter one of the recovery codes you saved when you turned on two-factor authentication. Each works once."
                            } else {
                                "Enter the 6-digit code from your authenticator app."
                            }
                        }}
                    </p>
                </div>
                {move || {
                    if state.recovery.get() {
                        view! {
                            <div class="field">
                                <label for="recovery-code">"Recovery code"</label>
                                <input
                                    id="recovery-code"
                                    class="input mono"
                                    autocomplete="one-time-code"
                                    placeholder="abcde-fghjk"
                                    maxlength="20"
                                    prop:value=move || state.code.get()
                                    on:input=move |ev| {
                                        state.code.set(event_target_value(&ev));
                                        state.code_error.set(None);
                                    }
                                />
                            </div>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="field">
                                <label for="totp-code">"Authentication code"</label>
                                <input
                                    id="totp-code"
                                    class="input mono code-input"
                                    inputmode="numeric"
                                    autocomplete="one-time-code"
                                    placeholder="123456"
                                    maxlength="7"
                                    prop:value=move || state.code.get()
                                    on:input=move |ev| {
                                        state
                                            .code
                                            .set(event_target_value(&ev).chars().filter(|c| c.is_ascii_digit() || *c == ' ').collect::<String>());
                                        state.code_error.set(None);
                                    }
                                />
                            </div>
                        }
                        .into_any()
                    }
                }}
                {move || state.code_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                <button class="btn btn-dark btn-lg" type="submit" disabled=move || state.code_busy.get() || !ready()>
                    {move || if state.code_busy.get() { "Checking…" } else { "Verify" }}
                </button>
                <p>
                    <button type="button" class="link-u" on:click=toggle>
                        {move || {
                            if state.recovery.get() {
                                "Use your authenticator app instead"
                            } else {
                                "Lost your phone? Use a recovery code"
                            }
                        }}
                    </button>
                </p>
            </form>
        </main>
    }
}
