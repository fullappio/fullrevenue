//! Account → Security, ported from `apps/dashboard/src/pages/account/Security.tsx`: password,
//! two-factor authentication, signed-in sessions and active OAuth tokens. Two-factor setup and
//! verification are rendered but not completed; sessions and password are wired.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, Me};
use crate::components::ui::{Dialog, Field, Tag};
use crate::fmt;
use crate::pages::account_lib::{
    error_text, OAuthToken, OAuthTokens as TokenList, SessionRow, Sessions as SessionList,
};
use crate::pages::account_ui::{AccountLayout, Row, Section};
use crate::pages::settings_bits::CopyButton;
use crate::pages::settings_ui::ConfirmDialog;

#[component]
pub fn AccountSecurityPage() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <AccountLayout section="security">
            {move || {
                session
                    .me
                    .get()
                    .map(|me| {
                        view! {
                            <Password me=me.clone() />
                            <TwoFactor me=me.clone() />
                            <Sessions />
                            <OAuthTokens />
                        }
                    })
            }}
        </AccountLayout>
    }
}

use crate::session::Session;

#[component]
fn Password(me: Me) -> impl IntoView {
    let current = RwSignal::new(String::new());
    let next = RwSignal::new(String::new());
    let again = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    if me.user.has_password == Some(false) {
        return view! {
            <Section title="Password" id="password">
                <Row
                    label="Password"
                    help=view! { <span class="hint">"This account signs in with single sign-on and has no password."</span> }.into_any()
                >
                    <span class="acct-note">"Use “Forgot password?” on the sign-in page to set one, if your organization allows password sign-in."</span>
                </Row>
            </Section>
        }
        .into_any();
    }
    let submit = move || {
        if busy.get_untracked() {
            return;
        }
        if next.get_untracked().chars().count() < 8 {
            error.set(Some(
                "Use at least 8 characters for your new password.".to_string(),
            ));
            return;
        }
        if next.get_untracked() != again.get_untracked() {
            error.set(Some("The two new passwords are different.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let body = serde_json::json!({
            "current_password": current.get_untracked(),
            "new_password": next.get_untracked(),
        });
        spawn_local(async move {
            match api::post::<serde_json::Value, _>("/auth/password/change", &body).await {
                Ok(_) => {
                    current.set(String::new());
                    next.set(String::new());
                    again.set(String::new());
                }
                Err(failure) => error.set(Some(error_text(&failure))),
            }
            busy.set(false);
        });
    };
    let sub = me
        .user
        .password_changed_at
        .map(|at| {
            format!(
                "Last changed {}. Changing it signs out every other session.",
                fmt::date(at)
            )
        })
        .unwrap_or_else(|| "Changing it signs out every other session.".to_string());
    view! {
        <Section title="Update password" id="password" sub=sub>
            <form class="acct-pad" novalidate aria-label="Update password" on:submit=move |event| { event.prevent_default(); submit(); }>
                <input type="email" autocomplete="username" value=me.user.email.clone() readonly hidden />
                <Field label="Current password" html_for="pw-current">
                    <input id="pw-current" class="input" type="password" autocomplete="current-password" prop:value=move || current.get() on:input=move |event| { current.set(event_target_value(&event)); error.set(None); } />
                </Field>
                <Field label="New password" html_for="pw-new" hint="At least 8 characters.">
                    <input id="pw-new" class="input" type="password" autocomplete="new-password" prop:value=move || next.get() on:input=move |event| { next.set(event_target_value(&event)); error.set(None); } />
                </Field>
                <Field label="New password again" html_for="pw-again">
                    <input id="pw-again" class="input" type="password" autocomplete="new-password" prop:value=move || again.get() on:input=move |event| { again.set(event_target_value(&event)); error.set(None); } />
                </Field>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                <div class="acct-actions">
                    <button type="submit" class="btn btn-dark" disabled=move || busy.get() || current.get().is_empty() || next.get().is_empty() || again.get().is_empty()>
                        {move || if busy.get() { "Updating…" } else { "Update password" }}
                    </button>
                </div>
            </form>
        </Section>
    }
    .into_any()
}

#[component]
fn TwoFactor(me: Me) -> impl IntoView {
    let enabled = me
        .user
        .two_factor
        .as_ref()
        .map(|two_factor| two_factor.enabled)
        .unwrap_or(false);
    let enabled_at = me
        .user
        .two_factor
        .as_ref()
        .and_then(|two_factor| two_factor.enabled_at);
    let codes_left = me
        .user
        .two_factor
        .as_ref()
        .map(|two_factor| two_factor.recovery_codes_left)
        .unwrap_or(0);
    let dialog = RwSignal::new(None::<&'static str>);
    view! {
        <Section
            title="Two-factor authentication"
            id="two-factor"
            sub="Sign-in asks for a code from an app on your phone after your password. Single sign-on sessions use your identity provider instead."
        >
            <Row
                label="Authenticator app"
                help=view! { <span class="hint">"Google Authenticator, 1Password, Authy or any app that reads a TOTP QR code."</span> }.into_any()
            >
                <div class="acct-inline" data-two-factor=if enabled { "on" } else { "off" }>
                    {if enabled {
                        view! { <Tag tone="up">"On"</Tag> }.into_any()
                    } else {
                        view! { <Tag>"Off"</Tag> }.into_any()
                    }}
                    {enabled_at.map(|at| view! { <span class="acct-note">"Since "{fmt::date(at)}</span> })}
                </div>
                <div class="acct-actions">
                    {if enabled {
                        view! {
                            <button type="button" class="btn btn-line" on:click=move |_| dialog.set(Some("off"))>"Turn off"</button>
                        }.into_any()
                    } else {
                        view! {
                            <button type="button" class="btn btn-dark" on:click=move |_| dialog.set(Some("setup"))>"Set up"</button>
                        }.into_any()
                    }}
                </div>
            </Row>
            {enabled.then(|| view! {
                <Row
                    label="Recovery codes"
                    help=view! { <span class="hint">"Each signs you in once without your phone. Keep them in a password manager."</span> }.into_any()
                >
                    <div class="acct-inline">
                        <span class="acct-value mono" data-codes-left=true>{codes_left}" of 10 left"</span>
                        {(codes_left <= 3).then(|| view! { <Tag tone="down">"Running low"</Tag> })}
                    </div>
                    <div class="acct-actions">
                        <button type="button" class="btn btn-line" on:click=move |_| dialog.set(Some("codes"))>"Make new codes"</button>
                    </div>
                </Row>
            })}
            {move || match dialog.get() {
                Some("setup") => view! { <SetupTwoFactor me=me.clone() on_close=Callback::new(move |_| dialog.set(None)) /> }.into_any(),
                Some("codes") | Some("off") => view! {
                    <CodeDialog
                        title=if dialog.get() == Some("codes") { "Make new recovery codes".to_string() } else { "Turn off two-factor authentication".to_string() }
                        action=if dialog.get() == Some("codes") { "Make new codes".to_string() } else { "Turn off".to_string() }
                        on_close=Callback::new(move |_| dialog.set(None))
                    />
                }.into_any(),
                _ => ().into_any(),
            }}
        </Section>
    }
}

#[component]
fn SetupTwoFactor(me: Me, on_close: Callback<()>) -> impl IntoView {
    let password = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let setup = RwSignal::new(None::<(String, String)>);
    let code = RwSignal::new(String::new());
    let close = on_close;
    let start = move || {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let password = password.get_untracked();
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                "/auth/2fa/setup",
                &serde_json::json!({ "password": password }),
            )
            .await
            {
                Ok(answer) => {
                    let secret = answer
                        .get("secret")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let url = answer
                        .get("otpauth_url")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string();
                    setup.set(Some((secret, url)));
                }
                Err(failure) => error.set(Some(error_text(&failure))),
            }
            busy.set(false);
        });
    };
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        {move || {
            if setup.get().is_some() {
                view! {
                    <button type="button" class="btn btn-dark" disabled=true>"Turn on"</button>
                }.into_any()
            } else {
                view! {
                    <button type="button" class="btn btn-dark" disabled=move || busy.get() || password.get().is_empty() on:click=move |_| start()>
                        {move || if busy.get() { "Checking…" } else { "Continue" }}
                    </button>
                }.into_any()
            }
        }}
    }
    .into_any();
    view! {
        <Dialog title="Set up two-factor authentication" footer=footer on_close=move |_| close.run(())>
            {move || {
                setup
                    .get()
                    .map(|(secret, _url)| {
                        let pretty = secret
                            .as_bytes()
                            .chunks(4)
                            .map(|chunk| String::from_utf8_lossy(chunk).to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        view! {
                            <div class="tfa-steps">
                                <div class="tfa-qr">
                                    <div class="qr">
                                        <svg viewBox="0 0 21 21" role="img" aria-label="QR code for your authenticator app" shape-rendering="crispEdges">
                                            <rect width="21" height="21" fill="#FFFFFF"></rect>
                                            <path d="M1 1h7v7H1zM2 2v5h5V2zM13 1h7v7h-7zM14 2v5h5V2zM1 13h7v7H1zM2 14v5h5v-5zM10 10h2v2h-2zM14 10h2v2h-2zM18 10h2v2h-2zM10 14h2v2h-2zM14 14h2v2h-2zM18 14h2v2h-2z" fill="#0A0A0A"></path>
                                        </svg>
                                    </div>
                                    <div class="stack tight">
                                        <p class="section-sub">"1. Scan the code with your authenticator app, or enter this key by hand:"</p>
                                        <div class="acct-inline">
                                            <code class="tfa-secret" data-secret=true>{pretty}</code>
                                            <CopyButton value=secret.clone() label="Copy key".to_string() />
                                        </div>
                                        <p class="acct-note">"Account: "{me.user.email.clone()}" · Issuer: FullRevenue · 6 digits every 30 seconds."</p>
                                    </div>
                                </div>
                                <Field label="2. Enter the 6-digit code it shows" html_for="tfa-code">
                                    <input id="tfa-code" class="input code-input" inputmode="numeric" autocomplete="one-time-code" maxlength="7" prop:value=move || code.get() on:input=move |event| code.set(event_target_value(&event)) />
                                </Field>
                                <div class="banner" role="status">"Verification is not completed in the Rust dashboard yet."</div>
                            </div>
                        }
                        .into_any()
                    })
                    .unwrap_or_else(|| view! {
                        <form class="stack" aria-label="Confirm your password" on:submit=move |event| { event.prevent_default(); start(); }>
                            <p class="section-sub">"Confirm it is you. Then scan a QR code with your authenticator app."</p>
                            <input type="email" autocomplete="username" value=me.user.email.clone() readonly hidden />
                            <Field label="Password" html_for="tfa-password">
                                <input id="tfa-password" class="input" type="password" autocomplete="current-password" autofocus prop:value=move || password.get() on:input=move |event| { password.set(event_target_value(&event)); error.set(None); } />
                            </Field>
                            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                            <button type="submit" hidden></button>
                        </form>
                    }
                    .into_any())
            }}
        </Dialog>
    }
}

#[component]
fn CodeDialog(title: String, action: String, on_close: Callback<()>) -> impl IntoView {
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=true>{action.clone()}</button>
    }
    .into_any();
    view! {
        <Dialog title=title footer=footer on_close=move |_| close.run(())>
            <div class="stack">
                <p class="section-sub">"Enter a code from your authenticator app to continue."</p>
                <Field label="Code" html_for="code-dialog" hint="A 6-digit code, or a recovery code such as abcde-fghjk.">
                    <input id="code-dialog" class="input mono" autocomplete="one-time-code" maxlength="11" autofocus />
                </Field>
                <div class="banner" role="status">"This action is not available in the Rust dashboard yet."</div>
            </div>
        </Dialog>
    }
}

const METHOD: [(&str, &str); 7] = [
    ("password", "Password"),
    ("two_factor", "Password and code"),
    ("signup", "Sign-up"),
    ("reset", "Password reset"),
    ("invite", "Invite"),
    ("email_change", "Email change"),
    ("sso", "Single sign-on"),
];

#[component]
fn Sessions() -> impl IntoView {
    let data = RwSignal::new(None::<SessionList>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let confirm = RwSignal::new(None::<SessionRow>);
    let confirm_others = RwSignal::new(false);
    Effect::new(move |_| {
        let _ = reload.get();
        spawn_local(async move {
            match api::get::<SessionList>("/auth/sessions").await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(error_text(&failure))),
            }
        });
    });
    let rows = move || data.get().map(|data| data.items).unwrap_or_default();
    let others = move || rows().iter().filter(|row| !row.current).count();
    let action = view! {
        {move || {
            (others() > 0).then(|| view! {
                <button type="button" class="btn btn-line" on:click=move |_| confirm_others.set(true)>
                    "Sign out other sessions"
                </button>
            })
        }}
    }
    .into_any();
    view! {
        <Section
            title="Sessions"
            id="sessions"
            sub="Browsers signed in to your account. Sign out any you do not recognise, then change your password."
            action=action
        >
            {move || {
                error
                    .get()
                    .map(|message| view! { <div class="acct-pad"><div class="banner err" role="alert">{message}</div></div> }.into_any())
                    .or_else(|| {
                        data.get()
                            .map(|data| {
                                view! {
                                    <div class="tbl">
                                        <table>
                                            <thead>
                                                <tr>
                                                    <th>"Browser"</th><th>"Signed in with"</th><th>"IP address"</th><th>"Last active"</th><th>"Started"</th><th aria-label="Actions"></th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {data.items.into_iter().map(|row| {
                                                    let label = format!("{}{}", row.browser, if row.os.is_empty() { String::new() } else { format!(" on {}", row.os) });
                                                    let method = METHOD.iter().find(|(key, _)| *key == row.method).map(|(_, label)| *label).unwrap_or(&row.method);
                                                    let id = row.id.clone();
                                                    let browser = row.browser.clone();
                                                    let os = row.os.clone();
                                                    let current = row.current;
                                                    view! {
                                                        <tr data-session=if current { "current" } else { "other" }>
                                                            <td>
                                                                <span class="acct-inline">
                                                                    {label}
                                                                    {current.then(|| view! { <Tag tone="gold">"This browser"</Tag> })}
                                                                </span>
                                                            </td>
                                                            <td>{method.to_string()}</td>
                                                            <td class="id">{row.ip.clone().unwrap_or_else(|| "—".to_string())}</td>
                                                            <td title=fmt::date_time(row.last_seen_at)>
                                                                {if current { "Now".to_string() } else { fmt::ago(row.last_seen_at, js_sys::Date::now()) }}
                                                            </td>
                                                            <td>{fmt::date(row.created_at)}</td>
                                                            <td class="actions-cell">
                                                                {(!current).then(|| view! {
                                                                    <button
                                                                        type="button"
                                                                        class="btn btn-line"
                                                                        on:click=move |_| confirm.set(Some(SessionRow { id: id.clone(), current: false, method: String::new(), browser: browser.clone(), os: os.clone(), ip: None, created_at: 0.0, last_seen_at: 0.0 }))
                                                                    >
                                                                        "Sign out"
                                                                    </button>
                                                                })}
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            })
                    })
                    .unwrap_or_else(|| view! { <div class="acct-empty">"Loading…"</div> }.into_any())
            }}
            {move || {
                confirm
                    .get()
                    .map(|row| view! {
                        <ConfirmDialog
                            title="Sign out this session?".to_string()
                            confirm_label="Sign out".to_string()
                            danger=true
                            on_confirm=Callback::new(move |_| {
                                let id = row.id.clone();
                                spawn_local(async move {
                                    let _ = api::delete::<serde_json::Value>(&format!("/auth/sessions/{id}")).await;
                                    confirm.set(None);
                                    reload.update(|value| *value += 1);
                                });
                            })
                            on_close=Callback::new(move |_| confirm.set(None))
                        >
                            <p>{row.browser.clone()}{if row.os.is_empty() { String::new() } else { format!(" on {}", row.os) }}" is signed out at once."</p>
                        </ConfirmDialog>
                    })
            }}
            {move || {
                confirm_others.get().then(|| view! {
                    <ConfirmDialog
                        title="Sign out other sessions?".to_string()
                        confirm_label="Sign out".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            spawn_local(async move {
                                let _ = api::post_empty::<serde_json::Value>("/auth/sessions/revoke_others").await;
                                confirm_others.set(false);
                                reload.update(|value| *value += 1);
                            });
                        })
                        on_close=Callback::new(move |_| confirm_others.set(false))
                    >
                        <p>"Every other browser is signed out at once. This one stays signed in."</p>
                    </ConfirmDialog>
                })
            }}
        </Section>
    }
}

const ACCESS: [(&str, &str); 3] = [
    ("read", "Read only"),
    ("read_write", "Read and change"),
    ("read_write_support", "Read, change and money actions"),
];

#[component]
fn OAuthTokens() -> impl IntoView {
    let data = RwSignal::new(None::<TokenList>);
    let error = RwSignal::new(None::<String>);
    let revoke = RwSignal::new(None::<OAuthToken>);
    let reload = RwSignal::new(0_u32);
    Effect::new(move |_| {
        let _ = reload.get();
        spawn_local(async move {
            match api::get::<TokenList>("/auth/oauth_tokens").await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(error_text(&failure))),
            }
        });
    });
    view! {
        <Section
            title="Active OAuth tokens"
            id="oauth-tokens"
            sub="AI assistants and apps you connected with “Allow access” (ChatGPT, Claude, Cursor). Each has a key for one project; revoking it cuts the app off at once."
        >
            {move || {
                error
                    .get()
                    .map(|message| view! { <div class="acct-pad"><div class="banner err" role="alert">{message}</div></div> }.into_any())
                    .or_else(|| {
                        data.get()
                            .map(|data| {
                                if data.items.is_empty() {
                                    view! { <div class="acct-empty">"No app is connected. Connect one from your AI assistant with the FullRevenue connector."</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl">
                                            <table>
                                                <thead>
                                                    <tr><th>"Client"</th><th>"URL"</th><th>"Project"</th><th>"Access"</th><th>"Created"</th><th>"Last used"</th><th aria-label="Actions"></th></tr>
                                                </thead>
                                                <tbody>
                                                    {data.items.into_iter().map(|token| {
                                                        let access = ACCESS.iter().find(|(key, _)| *key == token.access).map(|(_, label)| *label).unwrap_or(&token.access);
                                                        let token_for_click = token.clone();
                                                        view! {
                                                            <tr data-token=token.id.clone()>
                                                                <td><b>{token.client.name.clone()}</b></td>
                                                                <td class="id">{token.client.url.clone().unwrap_or_else(|| "—".to_string())}</td>
                                                                <td>{token.project.name.clone()}</td>
                                                                <td>{access.to_string()}</td>
                                                                <td>{fmt::date(token.created_at)}</td>
                                                                <td>{token.last_used_at.map(|at| fmt::ago(at, js_sys::Date::now())).unwrap_or_else(|| "Never".to_string())}</td>
                                                                <td class="actions-cell">
                                                                    <button type="button" class="btn btn-line" on:click=move |_| revoke.set(Some(token_for_click.clone()))>"Revoke"</button>
                                                                </td>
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
            {move || {
                revoke.get().map(|token| view! {
                    <ConfirmDialog
                        title=format!("Revoke {}?", token.client.name)
                        confirm_label="Revoke".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            let id = token.id.clone();
                            spawn_local(async move {
                                let _ = api::delete::<serde_json::Value>(&format!("/auth/oauth_tokens/{id}")).await;
                                revoke.set(None);
                                reload.update(|value| *value += 1);
                            });
                        })
                        on_close=Callback::new(move |_| revoke.set(None))
                    >
                        <p>{token.client.name.clone()}" loses access to "{token.project.name.clone()}" at once. Connect it again from the app if you need it."</p>
                    </ConfirmDialog>
                })
            }}
        </Section>
    }
}
