//! Account → Interface and Date and region, ported from
//! `apps/dashboard/src/pages/account/Appearance.tsx`.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, Me, Preferences};
use crate::components::icons::Icon;
use crate::components::ui::Tag;
use crate::pages::account_lib::{
    apply_theme, apply_tint, contrast, format_usd, preferences, tint_tokens, update_me, FxRate,
    CURRENCIES, PAGE_DARK, PAGE_LIGHT, WEEKDAYS,
};
use crate::pages::account_ui::{AccountLayout, Row, Section};
use crate::pages::settings_audit::DateField;
use crate::session::Session;

const THEMES: [(&str, &str, &str, [&str; 3]); 3] = [
    (
        "system",
        "System",
        "monitor",
        ["#FAFAFA", "#FFFFFF", "#FFFFFF"],
    ),
    ("light", "Light", "sun", ["#FAFAFA", "#E5E5E5", "#FFFFFF"]),
    ("dark", "Dark", "moon", ["#0D0D0D", "#262626", "#0A0A0A"]),
];

const TINTS: [(Option<&str>, &str, &str); 6] = [
    (None, "Gold (default)", "#F7B500"),
    (Some("#2A78D6"), "Blue", "#2A78D6"),
    (Some("#1BAF7A"), "Green", "#1BAF7A"),
    (Some("#4A3AA7"), "Violet", "#4A3AA7"),
    (Some("#EB6834"), "Orange", "#EB6834"),
    (Some("#E87BA4"), "Pink", "#E87BA4"),
];

fn save_pref(session: Session, patch: serde_json::Value) {
    update_me(session, patch, None);
}

#[component]
pub fn AccountInterfacePage() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <AccountLayout section="interface">
            {move || {
                session
                    .me
                    .get()
                    .map(|me| view! { <InterfaceInner me=me /> })
            }}
        </AccountLayout>
    }
}

#[component]
fn InterfaceInner(me: Me) -> impl IntoView {
    let session = expect_context::<Session>();
    let prefs = preferences(&me);
    let theme = RwSignal::new(prefs.theme.clone());
    let tint = RwSignal::new(prefs.tint.clone());
    let custom = RwSignal::new(None::<String>);

    let set_theme = Callback::new(move |value: String| {
        apply_theme(&value);
        theme.set(value.clone());
        save_pref(session, serde_json::json!({ "theme": value }));
    });
    let set_tint = Callback::new(move |value: Option<String>| {
        apply_tint(value.as_deref());
        tint.set(value.clone());
        save_pref(session, serde_json::json!({ "tint": value }));
    });
    let custom_tint = move || {
        custom
            .get()
            .map(|value| value.to_uppercase())
            .filter(|value| Some(value.clone()) != tint.get())
    };
    let tokens = move || tint.get().map(|value| tint_tokens(&value));
    let ink_light = move || {
        tokens()
            .map(|tokens| tokens.light_ink)
            .unwrap_or_else(|| "#8A5A00".to_string())
    };
    let ink_dark = move || {
        tokens()
            .map(|tokens| tokens.dark_ink)
            .unwrap_or_else(|| "#FFD35C".to_string())
    };
    view! {
        <Section title="Theme" id="theme">
            <Row
                label="Appearance"
                help=view! {
                    <span class="hint">"System follows your computer's light or dark setting. Saved on your account, so it follows you to other browsers."</span>
                }
                .into_any()
            >
                <div class="theme-opts" role="radiogroup" aria-label="Theme">
                    {THEMES
                        .iter()
                        .map(|(value, label, icon, colors)| {
                            let value_for_click = value.to_string();
                            let checked = move || (theme.get() == *value).to_string();
                            view! {
                                <button
                                    type="button"
                                    role="radio"
                                    aria-checked=checked
                                    class="theme-opt"
                                    on:click=move |_| set_theme.run(value_for_click.clone())
                                >
                                    <span class="sw-prev" aria-hidden="true">
                                        <i style=format!("background: {}; border-right: 1px solid {}", colors[0], colors[1])></i>
                                        {if *value == "system" {
                                            view! {
                                                <i style="display: grid; grid-template-columns: 1fr 1fr;">
                                                    <span style="background: #FFFFFF;"></span>
                                                    <span style="background: #0A0A0A;"></span>
                                                </i>
                                            }.into_any()
                                        } else {
                                            view! { <i style=format!("background: {};", colors[2])></i> }.into_any()
                                        }}
                                    </span>
                                    <b><Icon name=*icon />{*label}</b>
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </Row>
        </Section>
        <Section
            title="Tint colour"
            id="tint"
            sub="Replaces the gold accent: the live dot, focus rings, the current period in charts and highlighted text. Pages stay white and grey (dark in dark mode)."
        >
            <Row
                label="Accent"
                help=view! {
                    <span class="hint">"Text in the accent is darkened or lightened until it reads at 4.5:1 or better on both themes."</span>
                }
                .into_any()
            >
                <div class="tints" role="radiogroup" aria-label="Tint colour">
                    {TINTS
                        .iter()
                        .map(|(value, label, color)| {
                            let value_for_click = value.map(str::to_string);
                            let checked = move || (tint.get().as_deref() == *value).to_string();
                            view! {
                                <button
                                    type="button"
                                    role="radio"
                                    aria-checked=checked
                                    class="tint"
                                    title=*label
                                    aria-label=*label
                                    on:click=move |_| set_tint.run(value_for_click.clone())
                                >
                                    <span style=format!("background: {color};")></span>
                                </button>
                            }
                        })
                        .collect_view()}
                    <label class=move || {
                        let custom_value = tint
                            .get()
                            .map(|value| !TINTS.iter().any(|(slot, _, _)| slot == &Some(value.as_str())))
                            .unwrap_or(false);
                        if custom_value {
                            "btn btn-line tint-custom on"
                        } else {
                            "btn btn-line tint-custom"
                        }
                    }>
                        <input
                            type="color"
                            aria-label="Custom tint colour"
                            prop:value=move || custom.get().or_else(|| tint.get()).unwrap_or_else(|| "#F7B500".to_string())
                            on:input=move |event| custom.set(Some(event_target_value(&event)))
                        />
                        "Custom"
                    </label>
                    {move || {
                        custom_tint()
                            .map(|value| {
                                let value_for_click = value.clone();
                                view! {
                                    <button type="button" class="btn btn-dark" on:click=move |_| set_tint.run(Some(value_for_click.clone()))>
                                        "Use "{value}
                                    </button>
                                }
                            })
                    }}
                    <button type="button" class="btn btn-ghost" disabled=move || tint.get().is_none() on:click=move |_| {
                        custom.set(None);
                        set_tint.run(None);
                    }>
                        "Reset"
                    </button>
                </div>
                <div class="tint-preview" data-tint=move || tint.get().unwrap_or_else(|| "default".to_string())>
                    <span class="acct-pill"><span class="live"></span>" Live"</span>
                    <Tag tone="gold">"Current"</Tag>
                    <span class="ink">"Accent text"</span>
                    <span class="ring">"Focus ring"</span>
                </div>
                <p class="acct-note">
                    "Accent text contrast: "
                    <span
                        class=move || { if contrast(&ink_light(), PAGE_LIGHT) >= 4.5 { "ratio ok" } else { "ratio" } }
                        data-ratio-light="true"
                    >
                        {move || format!("{:.1}", contrast(&ink_light(), PAGE_LIGHT))}
                        ":1 light"
                    </span>
                    " · "
                    <span
                        class=move || { if contrast(&ink_dark(), PAGE_DARK) >= 4.5 { "ratio ok" } else { "ratio" } }
                        data-ratio-dark="true"
                    >
                        {move || format!("{:.1}", contrast(&ink_dark(), PAGE_DARK))}
                        ":1 dark"
                    </span>
                    {move || {
                        tint.get()
                            .map(|value| format!(" · accent {value}"))
                            .unwrap_or_else(|| " · the default gold".to_string())
                    }}
                </p>
            </Row>
        </Section>
    }
}

#[component]
pub fn AccountDateRegionPage() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <AccountLayout section="date-and-region">
            {move || {
                session
                    .me
                    .get()
                    .map(|me| view! { <DateRegionInner me=me /> })
            }}
        </AccountLayout>
    }
}

#[component]
fn DateRegionInner(me: Me) -> impl IntoView {
    let session = expect_context::<Session>();
    let prefs: Preferences = preferences(&me);
    let week_start = RwSignal::new(prefs.week_start.clamp(0, 6));
    let currency = RwSignal::new(prefs.display_currency.clone());
    let sample = RwSignal::new(
        js_sys::Date::new_0()
            .to_iso_string()
            .as_string()
            .unwrap_or_default()
            .chars()
            .take(10)
            .collect::<String>(),
    );
    let fx = RwSignal::new(None::<Result<FxRate, String>>);
    Effect::new(move |_| {
        let current = currency.get();
        if current == "USD" {
            fx.set(None);
            return;
        }
        fx.set(None);
        spawn_local(async move {
            match api::get_query::<FxRate>("/auth/fx", &[("currency", current.as_str())]).await {
                Ok(rate) => fx.set(Some(Ok(rate))),
                Err(failure) => fx.set(Some(Err(failure.message))),
            }
        });
    });
    let week_days = move || {
        (0..7)
            .map(|index| WEEKDAYS[((week_start.get() + index) % 7) as usize])
            .collect::<Vec<_>>()
    };
    let display = move || {
        let current = currency.get();
        if current == "USD" {
            return ("USD".to_string(), 1.0);
        }
        match fx.get() {
            Some(Ok(rate)) => (rate.currency, rate.rate),
            _ => ("USD".to_string(), 1.0),
        }
    };
    view! {
        <Section title="Calendar" id="calendar">
            <Row
                label="Start week on"
                help=view! { <span class="hint">"Charts with weekly buckets, the date pickers and your weekly summary email start their weeks on this day."</span> }.into_any()
                html_for="week-start"
            >
                <select
                    id="week-start"
                    class="select"
                    prop:value=move || week_start.get().to_string()
                    on:change=move |event| {
                        let value = event_target_value(&event).parse::<i32>().unwrap_or(1);
                        week_start.set(value);
                        save_pref(session, serde_json::json!({ "week_start": value }));
                    }
                >
                    {WEEKDAYS.iter().enumerate().map(|(index, day)| view! { <option value=index.to_string()>{*day}</option> }).collect_view()}
                </select>
                <div class="week-prev" aria-hidden="true">
                    {move || week_days().into_iter().enumerate().map(|(index, day)| view! {
                        <span class=if index == 0 { "first" } else { "" }>{&day[..3]}</span>
                    }).collect_view()}
                </div>
                <div class="acct-inline">
                    <span class="acct-note">"Try it:"</span>
                    <DateField id="df-sample".to_string() label="Sample date".to_string() value=sample />
                </div>
            </Row>
        </Section>
        <Section title="Currency" id="currency">
            <Row
                label="Display currency"
                help=view! {
                    <span class="hint">"Every amount in the dashboard is shown in this currency. Charts convert each day at that day's rate; other figures use the latest rate. The API and Cloud bills stay in USD."</span>
                }
                .into_any()
                html_for="display-currency"
            >
                <select
                    id="display-currency"
                    class="select"
                    prop:value=move || currency.get()
                    on:change=move |event| {
                        let value = event_target_value(&event);
                        currency.set(value.clone());
                        save_pref(session, serde_json::json!({ "display_currency": value }));
                    }
                >
                    {CURRENCIES.iter().map(|(code, name)| view! {
                        <option value=*code>{*code}" · "{*name}</option>
                    }).collect_view()}
                </select>
                {move || (currency.get() != "USD").then(|| view! {
                    <p class="fx-line" data-fx=true>
                        {move || match fx.get() {
                            Some(Err(_)) => "The exchange rate could not be loaded; amounts stay in USD until it can.".to_string(),
                            Some(Ok(rate)) => format!(
                                "1 USD = {} {} · {} reference rate of {}",
                                rate.rate,
                                rate.currency,
                                if rate.source == "ecb" { "European Central Bank" } else { "currency-api" },
                                rate.date
                            ),
                            None => "Loading the exchange rate…".to_string(),
                        }}
                    </p>
                })}
                <p class="acct-note" data-sample-amount=true>
                    "Example: $1,234.56 shows as "<b>{move || {
                        let (display_currency, rate) = display();
                        format_usd(1234.56, true, &display_currency, rate)
                    }}</b>"."
                </p>
            </Row>
        </Section>
    }
}
