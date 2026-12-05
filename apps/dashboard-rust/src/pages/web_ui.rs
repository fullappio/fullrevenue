//! Small pieces shared by the Web, Web discounts and Funnels pages: the empty-state pictogram,
//! the numbered step marker and the theme editor.

use leptos::prelude::*;

use crate::components::icons::Icon;
use crate::pages::web_lib::Theme;

#[component]
pub fn Pictogram(kind: &'static str) -> impl IntoView {
    let funnel = kind == "funnel";
    let link = kind == "link";
    view! {
        <svg width="132" height="84" viewBox="0 0 132 84" aria-hidden="true" class="wb-pict">
            <g fill="var(--panel)" stroke="var(--fg-3)" stroke-width="1.25">
                {if funnel {
                    view! {
                        <>
                            <rect x="22" y="8" width="34" height="68"></rect>
                            <rect x="76" y="8" width="34" height="68"></rect>
                            <path d="M28 22h22M28 32h22M28 42h22M82 22h22M82 30h14" fill="none"></path>
                        </>
                    }.into_any()
                } else if link {
                    view! {
                        <>
                            <rect x="14" y="20" width="66" height="50"></rect>
                            <path d="M14 30h66M22 42h30M22 50h20" fill="none"></path>
                            <rect x="88" y="8" width="32" height="64"></rect>
                        </>
                    }.into_any()
                } else {
                    view! {
                        <>
                            <rect x="30" y="14" width="72" height="56"></rect>
                            <path d="M40 28h32M40 38h52M40 48h24" fill="none"></path>
                        </>
                    }.into_any()
                }}
            </g>
            {funnel.then(|| view! { <path d="M56 42h20" stroke="var(--fg-3)" stroke-width="1.25"></path> })}
            <rect x=if funnel { "63" } else if link { "101" } else { "86" } y=if funnel { "39" } else { "54" } width="6" height="6" fill="var(--accent)"></rect>
        </svg>
    }
}

#[component]
pub fn StepMark(n: usize, done: bool) -> impl IntoView {
    let label = if done {
        format!("Step {n}, done")
    } else {
        format!("Step {n}")
    };
    view! {
        <span class="n" aria-label=label>
            {if done { view! { <Icon name="check" /> }.into_any() } else { n.to_string().into_any() }}
        </span>
    }
}

const THEME_KEYS: &[(&str, &str)] = &[
    ("background", "Background"),
    ("text", "Text"),
    ("accent", "Accent"),
    ("button_text", "Button text"),
];

fn theme_value(theme: &Theme, key: &str) -> String {
    match key {
        "background" => theme.background.clone(),
        "text" => theme.text.clone(),
        "accent" => theme.accent.clone(),
        "button_text" => theme.button_text.clone(),
        _ => String::new(),
    }
}

#[component]
pub fn ThemeEditor(
    theme: Theme,
    presets: Vec<crate::pages::web_lib::Preset>,
    id_base: String,
    on_change: Callback<Theme>,
) -> impl IntoView {
    let current = theme.clone();
    view! {
        <div class="wb-theme">
            <div class="wb-presets" role="group" aria-label="Colour presets">
                {presets.iter().map(|preset| {
                    let preset_theme = preset.theme.clone();
                    let same = THEME_KEYS.iter().all(|(key, _)| {
                        theme_value(&preset_theme, key).to_lowercase() == theme_value(&current, key).to_lowercase()
                    }) && preset_theme.corner_radius == current.corner_radius;
                    let onclick_theme = preset_theme.clone();
                    view! {
                        <button type="button" class="wb-preset" aria-pressed=same.to_string() title=format!("{} preset", preset.name) on:click=move |_| on_change.run(onclick_theme.clone())>
                            <span class="wb-sw" aria-hidden="true">
                                {THEME_KEYS.iter().map(|(key, _)| {
                                    let color = theme_value(&preset.theme, key);
                                    view! { <i style=format!("background: {color}")></i> }
                                }).collect_view()}
                            </span>
                            <small>{preset.name.clone()}</small>
                        </button>
                    }
                }).collect_view()}
            </div>
            <div class="wb-colors">
                {THEME_KEYS.iter().map(|(key, label)| {
                    let key = *key;
                    let label = *label;
                    let id = format!("{id_base}-{key}");
                    let input_theme = theme.clone();
                    let color = theme_value(&theme, key).to_lowercase();
                    let id_input = id.clone();
                    view! {
                        <label class="wb-color" for=id.clone()>
                            <input id=id_input type="color" value=color on:change=move |event| {
                                let mut next = input_theme.clone();
                                let value = event_target_value(&event).to_uppercase();
                                match key {
                                    "background" => next.background = value,
                                    "text" => next.text = value,
                                    "accent" => next.accent = value,
                                    _ => next.button_text = value,
                                }
                                on_change.run(next);
                            } />
                            <span>{label}</span><code>{theme_value(&theme, key).to_uppercase()}</code>
                        </label>
                    }
                }).collect_view()}
            </div>
            <div class="wb-radius">
                <label for=format!("{id_base}-radius")>"Corner radius"</label>
                <input id=format!("{id_base}-radius") type="range" min="0" max="24" step="1" value=theme.corner_radius.to_string() on:change={
                    let theme = theme.clone();
                    move |event| {
                    let mut next = theme.clone();
                    if let Ok(value) = event_target_value(&event).parse::<i64>() {
                        next.corner_radius = value;
                        on_change.run(next);
                    }
                } } />
                <span class="mono">{theme.corner_radius}"px"</span>
            </div>
        </div>
    }
}
