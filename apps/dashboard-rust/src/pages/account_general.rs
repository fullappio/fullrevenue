//! Account → General, ported from `apps/dashboard/src/pages/account/General.tsx`: the profile
//! (name, email and its change), Stripe accounts, sign out and the danger zone.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, Me};
use crate::components::ui::{Dialog, Field, Tag};
use crate::fmt;
use crate::pages::account_lib::{error_text, update_me, StripeAccounts as StripeAccountList};
use crate::pages::account_ui::{AccountLayout, Row, Section};
use crate::session::Session;

#[component]
pub fn AccountGeneralPage() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <AccountLayout section="general">
            {move || {
                session
                    .me
                    .get()
                    .map(|me| {
                        view! {
                            <Profile me=me.clone() />
                            {me
                                .account
                                .as_ref()
                                .and_then(|account| account.features.as_ref())
                                .and_then(|features| features.stripe_connect)
                                .unwrap_or(false)
                                .then(|| view! { <StripeAccounts /> })}
                            <SignOut />
                            <DangerZone />
                        }
                    })
            }}
        </AccountLayout>
    }
}

#[component]
fn Profile(me: Me) -> impl IntoView {
    let session = expect_context::<Session>();
    let user = me.user.clone();
    let original = user.name.clone().unwrap_or_default();
    let name = RwSignal::new(original.clone());
    let busy = RwSignal::new(false);
    let changing = RwSignal::new(false);
    let account = me.account.clone();
    let pending = user.pending_email.clone();

    let original_for_save = original.clone();
    let save = move || {
        let value = name.get_untracked().trim().to_string();
        if busy.get_untracked() || value == original_for_save {
            return;
        }
        busy.set(true);
        let patch = serde_json::json!({ "name": if value.is_empty() { serde_json::Value::Null } else { serde_json::Value::from(value) } });
        update_me(
            session,
            patch,
            Some(Callback::new(move |_| busy.set(false))),
        );
    };
    let save = Callback::new(move |_| save());
    let cancel_change = Callback::new(move |_| {
        spawn_local(async move {
            if api::delete::<serde_json::Value>("/auth/email/change")
                .await
                .is_ok()
            {
                if let Ok(me) = api::get::<Me>("/auth/me").await {
                    session.set_me(me);
                }
            }
        });
    });

    view! {
        <Section title="Profile" id="profile">
            <Row
                label="Your name"
                help=view! { <span class="hint">"Shown to your teammates and in invites you send."</span> }.into_any()
                html_for="account-name"
            >
                <div class="acct-inline">
                    <input
                        id="account-name"
                        class="input"
                        autocomplete="name"
                        maxlength="100"
                        prop:value=move || name.get()
                        on:input=move |event| name.set(event_target_value(&event))
                        on:keydown=move |event| {
                            if event.key() == "Enter" {
                                save.run(());
                            }
                        }
                    />
                    <button
                        type="button"
                        class="btn btn-line"
                        disabled=move || busy.get() || name.get().trim() == original
                        on:click=move |_| save.run(())
                    >
                        "Save"
                    </button>
                </div>
            </Row>
            <Row
                label="Email"
                help=view! {
                    <span class="hint">"Where sign-in links, alerts and summaries go. A change takes effect when you confirm it from the new address."</span>
                }
                .into_any()
            >
                <div class="acct-inline">
                    <span class="acct-value" data-email=true>
                        {user.email.clone()}
                    </span>
                    {if user.email_verified {
                        Some(view! { <Tag tone="up">"Verified"</Tag> }.into_any())
                    } else if account
                        .as_ref()
                        .map(|account| account.email_verification_required)
                        .unwrap_or(false)
                    {
                        Some(view! { <Tag tone="down">"Not confirmed"</Tag> }.into_any())
                    } else {
                        None
                    }}
                </div>
                {pending
                    .clone()
                    .map(|pending| {
                        view! {
                            <div class="banner warn" role="status" data-pending-email=true>
                                <span>
                                    "Waiting for confirmation: we sent a link to "<b>{pending.email.clone()}</b>
                                    ". It expires "
                                    {fmt::date_time(pending.expires_at)}
                                    "."
                                </span>
                                <button type="button" class="btn btn-line" on:click=move |_| cancel_change.run(())>
                                    "Cancel change"
                                </button>
                            </div>
                        }
                    })}
                <div class="acct-actions">
                    <button type="button" class="btn btn-line" on:click=move |_| changing.set(true)>
                        "Change email"
                    </button>
                </div>
            </Row>
            {move || {
                changing
                    .get()
                    .then(|| view! { <ChangeEmail me=me.clone() on_close=Callback::new(move |_| changing.set(false)) /> })
            }}
        </Section>
    }
}

#[component]
fn ChangeEmail(me: Me, on_close: Callback<()>) -> impl IntoView {
    let session = expect_context::<Session>();
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let tfa = me
        .user
        .two_factor
        .as_ref()
        .map(|two_factor| two_factor.enabled)
        .unwrap_or(false);
    let password_required = me.user.has_password.unwrap_or(true);
    let close = on_close;
    let send = move || {
        if busy.get_untracked() {
            return;
        }
        let value = email.get_untracked().trim().to_string();
        if !value.contains('@') || !value.split('@').nth(1).unwrap_or("").contains('.') {
            error.set(Some("Enter a valid email address.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let body = serde_json::json!({
            "new_email": value,
            "password": password.get_untracked(),
            "code": if tfa { serde_json::Value::from(code.get_untracked()) } else { serde_json::Value::Null },
        });
        let close = close;
        spawn_local(async move {
            match api::post::<serde_json::Value, _>("/auth/email/change", &body).await {
                Ok(_) => {
                    if let Ok(me) = api::get::<Me>("/auth/me").await {
                        session.set_me(me);
                    }
                    close.run(());
                }
                Err(failure) => {
                    error.set(Some(error_text(&failure)));
                    busy.set(false);
                }
            }
        });
    };
    let send = Callback::new(move |_| send());
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| close.run(())>
            "Cancel"
        </button>
        <button
            type="button"
            class="btn btn-dark"
            disabled=move || {
                busy.get() || email.get().is_empty()
                    || (password_required && password.get().is_empty())
                    || (tfa && code.get().is_empty())
            }
            on:click=move |_| send.run(())
        >
            {move || if busy.get() { "Sending…" } else { "Send confirmation link" }}
        </button>
    }
    .into_any();
    view! {
        <Dialog title="Change email" footer=footer on_close=move |_| close.run(())>
            <form class="stack" on:submit=move |event| { event.prevent_default(); send.run(()); }>
                <p class="section-sub">
                    "We email a link to the new address. Your account keeps "<b>{me.user.email.clone()}</b>
                    " until you open it, and we tell "{me.user.email.clone()}" about the change."
                </p>
                <Field label="New email" html_for="new-email">
                    <input id="new-email" class="input" type="email" autocomplete="email" autofocus prop:value=move || email.get() on:input=move |event| { email.set(event_target_value(&event)); error.set(None); } />
                </Field>
                {password_required.then(|| view! {
                    <Field label="Current password" html_for="ce-password">
                        <input id="ce-password" class="input" type="password" autocomplete="current-password" prop:value=move || password.get() on:input=move |event| { password.set(event_target_value(&event)); error.set(None); } />
                    </Field>
                })}
                {tfa.then(|| view! {
                    <Field label="Two-factor code" html_for="ce-code" hint="From your authenticator app.">
                        <input id="ce-code" class="input mono" inputmode="numeric" autocomplete="one-time-code" maxlength="11" prop:value=move || code.get() on:input=move |event| { code.set(event_target_value(&event)); error.set(None); } />
                    </Field>
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                <button type="submit" hidden></button>
            </form>
        </Dialog>
    }
}

#[component]
fn StripeAccounts() -> impl IntoView {
    let data = RwSignal::new(None::<StripeAccountList>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        spawn_local(async move {
            match api::get::<StripeAccountList>("/auth/stripe_accounts").await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(error_text(&failure))),
            }
        });
    });
    view! {
        <Section
            title="Stripe accounts"
            id="stripe-accounts"
            sub="Stripe accounts connected to apps in your projects with Connect with Stripe."
        >
            {move || {
                error
                    .get()
                    .map(|message| {
                        view! {
                            <div class="acct-pad">
                                <div class="banner err" role="alert">{message}</div>
                            </div>
                        }
                        .into_any()
                    })
                    .or_else(|| {
                        data.get()
                            .map(|data| {
                                if data.items.is_empty() {
                                    let message = if data.available {
                                        if data.connectable_apps.is_empty() {
                                            "No Stripe account is connected. Add a Stripe app to a project (Apps → Add app → Stripe), then connect it.".to_string()
                                        } else {
                                            "No Stripe account is connected yet. Connect Stripe opens a Stripe app's page, where you sign in to Stripe.".to_string()
                                        }
                                    } else {
                                        data.unavailable_reason.clone().unwrap_or_default()
                                    };
                                    view! { <div class="acct-empty">{message}</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl">
                                            <table>
                                                <thead>
                                                    <tr>
                                                        <th>"Account"</th><th>"App"</th><th>"Mode"</th><th>"Status"</th><th>"Connected"</th><th aria-label="Actions"></th>
                                                    </tr>
                                                </thead>
                                                <tbody>
                                                    {data.items.into_iter().map(|account| {
                                                        let ready = account.charges_enabled != Some(false) && account.details_submitted != Some(false);
                                                        view! {
                                                            <tr data-stripe-account=account.app.id.clone()>
                                                                <td class="id">{account.account.clone().unwrap_or_else(|| "—".to_string())}</td>
                                                                <td>{account.app.name.clone()}" "<span class="subtle">"· "{account.project.name.clone()}</span></td>
                                                                <td>{if account.mode == "live" { view! { <Tag tone="up">"Live"</Tag> }.into_any() } else { view! { <Tag tone="info">"Test"</Tag> }.into_any() }}</td>
                                                                <td>
                                                                    {if ready { "Ready" } else { "Onboarding unfinished" }}
                                                                    {account.method.as_deref().map(|method| method == "account_link").unwrap_or(false).then(|| view! { <span class="subtle">" · created through FullRevenue"</span> })}
                                                                </td>
                                                                <td>{account.connected_at.map(fmt::date).unwrap_or_else(|| "—".to_string())}</td>
                                                                <td class="actions-cell"><a class="btn btn-line" href=format!("/projects/{}/apps/{}", account.project.id, account.app.id)>"Manage"</a></td>
                                                            </tr>
                                                        }
                                                    }).collect_view()}
                                                </tbody>
                                            </table>
                                        </div>
                                    }.into_any()
                                }
                            })
                    })
                    .unwrap_or_else(|| view! { <div class="acct-empty">"Loading…"</div> }.into_any())
            }}
        </Section>
    }
}

#[component]
fn SignOut() -> impl IntoView {
    let session = expect_context::<Session>();
    let busy = RwSignal::new(None::<&'static str>);
    let one = move |_| {
        busy.set(Some("one"));
        session.sign_out();
    };
    let all = move |_| {
        busy.set(Some("all"));
        spawn_local(async move {
            let _ = api::post_empty::<serde_json::Value>("/auth/logout/all").await;
            if let Some(window) = web_sys::window() {
                let _ = window.location().set_href("/login");
            }
        });
    };
    view! {
        <Section title="Sign out" id="sign-out">
            <Row
                label="This browser"
                help=view! { <span class="hint">"Sign out here. Other browsers stay signed in."</span> }.into_any()
            >
                <div class="acct-actions">
                    <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=one>
                        {move || if busy.get() == Some("one") { "Signing out…" } else { "Log out" }}
                    </button>
                </div>
            </Row>
            <Row
                label="Every browser"
                help=view! {
                    <span class="hint">
                        "Signs out every session, this one included. To pick sessions one by one, use "<a class="link-u" href="/account/security">"Security"</a>"."
                    </span>
                }
                .into_any()
            >
                <div class="acct-actions">
                    <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=all>
                        {move || if busy.get() == Some("all") { "Signing out…" } else { "Log out of all sessions" }}
                    </button>
                </div>
            </Row>
        </Section>
    }
}

#[component]
fn DangerZone() -> impl IntoView {
    view! {
        <Section title="Danger zone" id="danger" danger=true>
            <Row
                label="Delete account"
                help=view! {
                    <span class="hint">"Deletes your account, its sessions and keys, and the projects only you are in. Projects that other people use stay with them."</span>
                }
                .into_any()
            >
                <div class="acct-actions">
                    <button type="button" class="btn btn-danger">"Delete account"</button>
                </div>
            </Row>
        </Section>
    }
}
