//! The Brand tab, ported from `apps/dashboard/src/pages/settings/Brand.tsx`: colour presets,
//! gradient presets and uploaded fonts. Data: `GET/POST …/brand` and `GET …/fonts`.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState, Menu, MenuItem};
use crate::pages::settings_lib::{
    self, css_color, font_style_name, gradient_css, key_of, save_brand, upload_font, Brand,
    ColorPreset, Font, GradientPoint, GradientPreset,
};
use crate::pages::settings_ui::ConfirmDialog;

fn valid_hex(value: &str) -> bool {
    let bytes = value.as_bytes();
    if !(value.starts_with('#') && (bytes.len() == 7 || bytes.len() == 9)) {
        return false;
    }
    value[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

fn six(value: &str) -> String {
    if value.len() >= 7 {
        value[..7].to_string()
    } else {
        "#000000".to_string()
    }
}

fn with_alpha(picked: &str, previous: &str) -> String {
    let alpha = if valid_hex(previous) && previous.len() == 9 {
        previous[7..].to_uppercase()
    } else {
        String::new()
    };
    format!("{}{alpha}", picked.to_uppercase())
}

fn taken_keys(colors: &[ColorPreset], gradients: &[GradientPreset]) -> Vec<String> {
    colors
        .iter()
        .map(|color| color.key.clone())
        .chain(gradients.iter().map(|gradient| gradient.key.clone()))
        .collect()
}

#[derive(Clone)]
enum ColorEdit {
    New,
    Edit(ColorPreset),
}

#[derive(Clone)]
enum GradientEdit {
    New,
    Edit(GradientPreset),
}

#[component]
pub fn BrandTab(project_id: String) -> impl IntoView {
    let brand = RwSignal::new(None::<Brand>);
    let brand_error = RwSignal::new(None::<String>);
    let fonts = RwSignal::new(None::<Vec<Font>>);
    let fonts_reload = RwSignal::new(0_u32);
    let edit_color = RwSignal::new(None::<ColorEdit>);
    let edit_gradient = RwSignal::new(None::<GradientEdit>);
    let delete_color = RwSignal::new(None::<ColorPreset>);
    let delete_gradient = RwSignal::new(None::<GradientPreset>);
    let delete_font = RwSignal::new(None::<Font>);
    let file_input = NodeRef::<html::Input>::new();

    let project_for_brand = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_brand.clone();
        spawn_local(async move {
            match settings_lib::brand(&path).await {
                Ok(answer) => brand.set(Some(answer)),
                Err(failure) => brand_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_fonts = project_id.clone();
    Effect::new(move |_| {
        let _ = fonts_reload.get();
        let path = project_for_fonts.clone();
        spawn_local(async move {
            if let Ok(answer) = settings_lib::fonts(&path).await {
                fonts.set(Some(answer));
            }
        });
    });

    let colors = move || {
        brand
            .get()
            .map(|brand| brand.color_presets)
            .unwrap_or_default()
    };
    let gradients = move || {
        brand
            .get()
            .map(|brand| brand.gradient_presets)
            .unwrap_or_default()
    };
    let families = move || {
        let mut grouped: Vec<(String, Vec<Font>)> = Vec::new();
        for font in fonts.get().unwrap_or_default() {
            if let Some((_, list)) = grouped
                .iter_mut()
                .find(|(family, _)| *family == font.family_name)
            {
                list.push(font);
            } else {
                grouped.push((font.family_name.clone(), vec![font]));
            }
        }
        for (_, list) in &mut grouped {
            list.sort_by(|a, b| {
                a.weight
                    .partial_cmp(&b.weight)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        grouped
    };

    let project_for_upload = project_id.clone();
    let upload = move |_| {
        if let Some(input) = file_input.get_untracked() {
            input.click();
        }
    };
    let project_for_file = project_for_upload.clone();
    let on_file = move |event: web_sys::Event| {
        let Some(input) = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|files| files.get(0)) else {
            return;
        };
        let filename = file.name();
        let lower = filename.to_lowercase();
        if !(lower.ends_with(".ttf") || lower.ends_with(".otf")) || file.size() > 5_000_000.0 {
            return;
        }
        let content_type = if lower.ends_with(".otf") {
            "font/otf"
        } else {
            "font/ttf"
        };
        let Ok(reader) = web_sys::FileReader::new() else {
            return;
        };
        let reader_for_load = reader.clone();
        let path = project_for_file.clone();
        let callback = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let Some(text) = reader_for_load
                .result()
                .ok()
                .and_then(|value| value.as_string())
            else {
                return;
            };
            let base64 = text.split(',').nth(1).unwrap_or("").to_string();
            let path = path.clone();
            let filename = filename.clone();
            spawn_local(async move {
                if upload_font(&path, &filename, content_type, &base64)
                    .await
                    .is_ok()
                {
                    fonts_reload.update(|value| *value += 1);
                }
            });
        });
        reader.set_onload(Some(callback.as_ref().unchecked_ref()));
        callback.forget();
        let _ = reader.read_as_data_url(&file);
        input.set_value("");
    };

    let project_for_color_save = project_id.clone();
    let pid_for_gradient_dialog = project_id.clone();
    let pid_for_delete_color = project_id.clone();
    let pid_for_delete_gradient = project_id.clone();
    let pid_for_delete_font = project_id.clone();
    let colors_for_dialog = colors;
    let gradients_for_dialog = gradients;
    view! {
        {move || brand_error.get().map(|message| view! {
            <div class="banner err" role="alert">"The brand settings could not be loaded: "{message}</div>
        })}
        <div class="stack">
            <section class="panel">
                <div class="ph">
                    <b>"Colour presets"</b>
                    <button type="button" class="btn btn-line" on:click=move |_| edit_color.set(Some(ColorEdit::New))><Icon name="plus" />"Add colour"</button>
                </div>
                <div class="pb stack">
                    <p class="section-sub">"Your app's colours, one click away in every colour picker of the paywall editor. Apps receive them as named colours too."</p>
                    {move || match brand.get() {
                        None => view! { <div class="subtle">"Loading…"</div> }.into_any(),
                        Some(brand) if brand.color_presets.is_empty() => view! { <p class="subtle">"No colour presets yet."</p> }.into_any(),
                        Some(brand) => view! {
                            <ul class="br-grid" aria-label="Colour presets">
                                {brand.color_presets.into_iter().map(|color| {
                                    let label = format!("Actions for {}", color.name);
                                    let light = css_color(&color.light);
                                    let dark = color.dark.as_ref().map(|dark| css_color(dark));
                                    let hex = format!("{}{}", color.light[..7.min(color.light.len())].to_uppercase(), color.dark.as_ref().map(|dark| format!(" / {}", dark[..7.min(dark.len())].to_uppercase())).unwrap_or_default());
                                    let for_edit = color.clone();
                                    let for_delete = color.clone();
                                    view! {
                                        <li class="br-item">
                                            <span class="br-sw" aria-hidden="true">
                                                <span style=format!("background:{light}")></span>
                                                {dark.map(|dark| view! { <span style=format!("background:{dark}")></span> })}
                                            </span>
                                            <span class="br-meta"><b>{color.name.clone()}</b><code>{hex}</code></span>
                                            <Menu label=label items=vec![
                                                MenuItem::action("Edit", "edit", Callback::new(move |_| edit_color.set(Some(ColorEdit::Edit(for_edit.clone()))))),
                                                MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| delete_color.set(Some(for_delete.clone())))) },
                                            ] />
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                    }}
                </div>
            </section>
            <section class="panel">
                <div class="ph">
                    <b>"Gradient presets"</b>
                    <button type="button" class="btn btn-line" on:click=move |_| edit_gradient.set(Some(GradientEdit::New))><Icon name="plus" />"Add gradient"</button>
                </div>
                <div class="pb stack">
                    {move || match brand.get() {
                        None => view! { <div class="subtle">"Loading…"</div> }.into_any(),
                        Some(brand) if brand.gradient_presets.is_empty() => view! { <p class="subtle">"No gradient presets yet. They show up in background pickers."</p> }.into_any(),
                        Some(brand) => view! {
                            <ul class="br-grid" aria-label="Gradient presets">
                                {brand.gradient_presets.into_iter().map(|gradient| {
                                    let label = format!("Actions for {}", gradient.name);
                                    let background = gradient_css(&gradient.kind, gradient.degrees, &gradient.points);
                                    let meta = if gradient.kind == "linear" {
                                        format!("Linear {}° · {} stops", gradient.degrees.unwrap_or(180), gradient.points.len())
                                    } else {
                                        format!("Radial · {} stops", gradient.points.len())
                                    };
                                    let for_edit = gradient.clone();
                                    let for_delete = gradient.clone();
                                    view! {
                                        <li class="br-item">
                                            <span class="br-sw br-gr" aria-hidden="true" style=format!("background:{background}")></span>
                                            <span class="br-meta"><b>{gradient.name.clone()}</b><code>{meta}</code></span>
                                            <Menu label=label items=vec![
                                                MenuItem::action("Edit", "edit", Callback::new(move |_| edit_gradient.set(Some(GradientEdit::Edit(for_edit.clone()))))),
                                                MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| delete_gradient.set(Some(for_delete.clone())))) },
                                            ] />
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                    }}
                </div>
            </section>
            <section class="panel">
                <div class="ph">
                    <b>"Fonts"</b>
                    <button type="button" class="btn btn-line" on:click=upload><Icon name="plus" />"Upload font"</button>
                    <input node_ref=file_input type="file" accept=".ttf,.otf,font/ttf,font/otf" hidden aria-label="Font file" on:change=on_file />
                </div>
                {move || match fonts.get() {
                    None => view! { <div class="pb subtle">"Loading…"</div> }.into_any(),
                    Some(items) if items.is_empty() => view! {
                        <div class="pb">
                            <EmptyState title="No custom fonts" text="Upload TrueType or OpenType files up to 5 MB. Each weight and style is its own file. The paywall editor's font picker lists them, and apps download them with the paywall." />
                        </div>
                    }.into_any(),
                    Some(_) => view! {
                        <div class="tbl">
                            <table>
                                <thead><tr><th>"Family"</th><th>"Style"</th><th class="hide-sm">"Font name"</th><th aria-label="Actions" /></tr></thead>
                                <tbody>{families().into_iter().flat_map(|(family, list)| list.into_iter().enumerate().map(move |(index, font)| {
                                    let label = format!("Actions for {}", font.name);
                                    let for_delete = font.clone();
                                    view! {
                                        <tr>
                                            <td>{if index == 0 { view! { <b>{family.clone()}</b> }.into_any() } else { view! { <span class="subtle">{family.clone()}</span> }.into_any() }}</td>
                                            <td>{font_style_name(&font)}" "<span class="subtle mono">{format!("{:.0}", font.weight)}</span></td>
                                            <td class="hide-sm"><code>{font.name.clone()}</code></td>
                                            <td class="actions-cell">
                                                <Menu label=label items=vec![MenuItem { danger: true, ..MenuItem::action("Delete font", "trash", Callback::new(move |_| delete_font.set(Some(for_delete.clone())))) }] />
                                            </td>
                                        </tr>
                                    }
                                })).collect_view()}</tbody>
                            </table>
                        </div>
                    }.into_any(),
                }}
            </section>
        </div>
        {move || edit_color.get().map(|edit| {
            let initial = match &edit { ColorEdit::New => None, ColorEdit::Edit(color) => Some(color.clone()) };
            let taken = taken_keys(&colors_for_dialog(), &gradients_for_dialog());
            view! {
                <ColorDialog
                    project_id=project_for_color_save.clone()
                    initial=initial
                    taken=taken
                    colors=colors_for_dialog()
                    on_done=Callback::new(move |answer: Brand| { brand.set(Some(answer)); edit_color.set(None); })
                    on_close=Callback::new(move |_| edit_color.set(None))
                />
            }
        })}
        {move || edit_gradient.get().map(|edit| {
            let initial = match &edit { GradientEdit::New => None, GradientEdit::Edit(gradient) => Some(gradient.clone()) };
            let taken = taken_keys(&colors_for_dialog(), &gradients_for_dialog());
            view! {
                <GradientDialog
                    project_id=pid_for_gradient_dialog.clone()
                    initial=initial
                    taken=taken
                    gradients=gradients_for_dialog()
                    on_done=Callback::new(move |answer: Brand| { brand.set(Some(answer)); edit_gradient.set(None); })
                    on_close=Callback::new(move |_| edit_gradient.set(None))
                />
            }
        })}
        {move || delete_color.get().map(|color| {
            let project = pid_for_delete_color.clone();
            let colors_now = colors_for_dialog();
            let key = color.key.clone();
            let title = format!("Delete {}?", color.name);
            view! {
                <ConfirmDialog
                    title=title
                    confirm_label="Delete".to_string()
                    danger=true
                    on_confirm=Callback::new(move |_| {
                        let body = serde_json::json!({ "color_presets": colors_now.iter().filter(|preset| preset.key != key).cloned().collect::<Vec<_>>() });
                        let path = project.clone();
                        spawn_local(async move {
                            if let Ok(answer) = save_brand(&path, &body).await {
                                brand.set(Some(answer));
                            }
                        });
                        delete_color.set(None);
                    })
                    on_close=Callback::new(move |_| delete_color.set(None))
                >
                    "Paywalls keep the colour they already use. Paywalls that refer to it by name fall back to the app's default colour."
                </ConfirmDialog>
            }
        })}
        {move || delete_gradient.get().map(|gradient| {
            let project = pid_for_delete_gradient.clone();
            let gradients_now = gradients_for_dialog();
            let key = gradient.key.clone();
            let title = format!("Delete {}?", gradient.name);
            view! {
                <ConfirmDialog
                    title=title
                    confirm_label="Delete".to_string()
                    danger=true
                    on_confirm=Callback::new(move |_| {
                        let body = serde_json::json!({ "gradient_presets": gradients_now.iter().filter(|preset| preset.key != key).cloned().collect::<Vec<_>>() });
                        let path = project.clone();
                        spawn_local(async move {
                            if let Ok(answer) = save_brand(&path, &body).await {
                                brand.set(Some(answer));
                            }
                        });
                        delete_gradient.set(None);
                    })
                    on_close=Callback::new(move |_| delete_gradient.set(None))
                >
                    "Paywalls keep the gradient they already use."
                </ConfirmDialog>
            }
        })}
        {move || delete_font.get().map(|font| {
            let project = pid_for_delete_font.clone();
            let font_id = font.id.clone();
            let title = format!("Delete {}?", font.name);
            view! {
                <ConfirmDialog
                    title=title
                    confirm_label="Delete".to_string()
                    danger=true
                    on_confirm=Callback::new(move |_| {
                        let path = project.clone();
                        let id = font_id.clone();
                        spawn_local(async move {
                            if settings_lib::delete_font(&path, &id).await.is_ok() {
                                fonts_reload.update(|value| *value += 1);
                            }
                        });
                        delete_font.set(None);
                    })
                    on_close=Callback::new(move |_| delete_font.set(None))
                >
                    "Paywalls that use this font show the system font instead."
                </ConfirmDialog>
            }
        })}
    }
}

#[component]
fn ColorDialog(
    project_id: String,
    initial: Option<ColorPreset>,
    taken: Vec<String>,
    colors: Vec<ColorPreset>,
    on_done: Callback<Brand>,
    on_close: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(
        initial
            .as_ref()
            .map(|color| color.name.clone())
            .unwrap_or_default(),
    );
    let light = RwSignal::new(
        initial
            .as_ref()
            .map(|color| color.light.to_uppercase())
            .unwrap_or_else(|| "#0A0A0A".to_string()),
    );
    let dark_on = RwSignal::new(
        initial
            .as_ref()
            .and_then(|color| color.dark.as_ref())
            .is_some(),
    );
    let dark = RwSignal::new(
        initial
            .as_ref()
            .and_then(|color| color.dark.clone())
            .map(|dark| dark.to_uppercase())
            .unwrap_or_else(|| "#FAFAFA".to_string()),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let title = match &initial {
        Some(color) => format!("Edit {}", color.name),
        None => "Add colour preset".to_string(),
    };
    let initial_for_hint = initial.clone();
    let taken_for_hint = taken.clone();
    let submit = {
        let project = project_id.clone();
        let taken = taken.clone();
        let colors = colors.clone();
        let initial = initial.clone();
        move |_| {
            if name.get_untracked().trim().is_empty() {
                error.set(Some("Give the colour a name.".to_string()));
                return;
            }
            if !valid_hex(&light.get_untracked())
                || (dark_on.get_untracked() && !valid_hex(&dark.get_untracked()))
            {
                error.set(Some("Colours are #RRGGBB or #RRGGBBAA.".to_string()));
                return;
            }
            let key = match &initial {
                Some(color) => color.key.clone(),
                None => key_of(&name.get_untracked(), &taken),
            };
            if initial.is_none() && taken.contains(&key) {
                error.set(Some(format!(
                    "A preset named like this exists ({key}). Pick another name."
                )));
                return;
            }
            busy.set(true);
            error.set(None);
            let preset = ColorPreset {
                key,
                name: name.get_untracked().trim().to_string(),
                light: light.get_untracked(),
                dark: dark_on.get_untracked().then(|| dark.get_untracked()),
            };
            let mut list = colors.clone();
            if initial.is_some() {
                list = list
                    .into_iter()
                    .map(|color| {
                        if color.key == preset.key {
                            preset.clone()
                        } else {
                            color
                        }
                    })
                    .collect();
            } else {
                list.push(preset);
            }
            let path = project.clone();
            spawn_local(async move {
                match save_brand(&path, &serde_json::json!({ "color_presets": list })).await {
                    Ok(answer) => on_done.run(answer),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=submit>{move || if busy.get() { "Saving…" } else { "Save colour" }}</button>
    }.into_any();
    view! {
        <Dialog title=title footer=footer on_close=Callback::new(move |_| { if !busy.get_untracked() { on_close.run(()); } })>
            <div class="stack">
                <div class="field">
                    <label for="br-name">"Name"</label>
                    <input id="br-name" class="input" maxlength="60" prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); error.set(None); } />
                    <span class="hint">"Paywalls can refer to it as "<code>{move || match &initial_for_hint {
                        Some(color) => color.key.clone(),
                        None => key_of(&name.get(), &taken_for_hint),
                    }}</code>"."</span>
                </div>
                <div class="field">
                    <label for="br-light">"Light mode"</label>
                    <div class="br-hex">
                        <input type="color" aria-label="Light mode colour picker" value=move || six(&light.get()) on:input=move |event| light.set(with_alpha(&event_target_value(&event), &light.get_untracked())) />
                        <input id="br-light" class="input mono" maxlength="9" prop:value=move || light.get() on:input=move |event| light.set(event_target_value(&event).trim().to_string()) />
                    </div>
                </div>
                <button type="button" role="switch" aria-checked=move || dark_on.get().to_string() class="sw" on:click=move |_| dark_on.update(|on| *on = !*on)><i></i>"Different colour in dark mode"</button>
                {move || dark_on.get().then(|| view! {
                    <div class="field">
                        <label for="br-dark">"Dark mode"</label>
                        <div class="br-hex">
                            <input type="color" aria-label="Dark mode colour picker" value=move || six(&dark.get()) on:input=move |event| dark.set(with_alpha(&event_target_value(&event), &dark.get_untracked())) />
                            <input id="br-dark" class="input mono" maxlength="9" prop:value=move || dark.get() on:input=move |event| dark.set(event_target_value(&event).trim().to_string()) />
                        </div>
                    </div>
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </div>
        </Dialog>
    }
}

#[component]
fn GradientDialog(
    project_id: String,
    initial: Option<GradientPreset>,
    taken: Vec<String>,
    gradients: Vec<GradientPreset>,
    on_done: Callback<Brand>,
    on_close: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(
        initial
            .as_ref()
            .map(|gradient| gradient.name.clone())
            .unwrap_or_default(),
    );
    let kind = RwSignal::new(
        initial
            .as_ref()
            .map(|gradient| gradient.kind.clone())
            .unwrap_or_else(|| "linear".to_string()),
    );
    let degrees = RwSignal::new(
        initial
            .as_ref()
            .and_then(|gradient| gradient.degrees)
            .unwrap_or(180),
    );
    let points = RwSignal::new(
        initial
            .as_ref()
            .map(|gradient| gradient.points.clone())
            .unwrap_or_else(|| {
                vec![
                    GradientPoint {
                        color: "#0A0A0A".to_string(),
                        percent: 0,
                    },
                    GradientPoint {
                        color: "#525252".to_string(),
                        percent: 100,
                    },
                ]
            }),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let title = match &initial {
        Some(gradient) => format!("Edit {}", gradient.name),
        None => "Add gradient preset".to_string(),
    };
    let initial_for_hint = initial.clone();
    let taken_for_hint = taken.clone();
    let submit = {
        let project = project_id.clone();
        let taken = taken.clone();
        let gradients = gradients.clone();
        let initial = initial.clone();
        move |_| {
            if name.get_untracked().trim().is_empty() {
                error.set(Some("Give the gradient a name.".to_string()));
                return;
            }
            let mut list_points = points.get_untracked();
            if list_points.iter().any(|point| !valid_hex(&point.color)) {
                error.set(Some(
                    "Every stop needs a #RRGGBB or #RRGGBBAA colour.".to_string(),
                ));
                return;
            }
            let key = match &initial {
                Some(color) => color.key.clone(),
                None => key_of(&name.get_untracked(), &taken),
            };
            if initial.is_none() && taken.contains(&key) {
                error.set(Some(format!(
                    "A preset named like this exists ({key}). Pick another name."
                )));
                return;
            }
            list_points.sort_by_key(|point| point.percent);
            let preset = GradientPreset {
                key,
                name: name.get_untracked().trim().to_string(),
                kind: kind.get_untracked(),
                degrees: (kind.get_untracked() == "linear").then(|| degrees.get_untracked()),
                points: list_points,
                dark_points: initial
                    .as_ref()
                    .and_then(|gradient| gradient.dark_points.clone()),
            };
            let mut list = gradients.clone();
            if initial.is_some() {
                list = list
                    .into_iter()
                    .map(|gradient| {
                        if gradient.key == preset.key {
                            preset.clone()
                        } else {
                            gradient
                        }
                    })
                    .collect();
            } else {
                list.push(preset);
            }
            let path = project.clone();
            busy.set(true);
            error.set(None);
            spawn_local(async move {
                match save_brand(&path, &serde_json::json!({ "gradient_presets": list })).await {
                    Ok(answer) => on_done.run(answer),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=submit>{move || if busy.get() { "Saving…" } else { "Save gradient" }}</button>
    }.into_any();
    view! {
        <Dialog title=title footer=footer on_close=Callback::new(move |_| { if !busy.get_untracked() { on_close.run(()); } })>
            <div class="stack">
                <div class="br-preview" style=move || format!("background:{}", gradient_css(&kind.get(), Some(degrees.get()), &points.get())) aria-hidden="true"></div>
                <div class="field">
                    <label for="gr-name">"Name"</label>
                    <input id="gr-name" class="input" maxlength="60" prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); error.set(None); } />
                    <span class="hint">"Paywalls can refer to it as "<code>{move || match &initial_for_hint {
                        Some(gradient) => gradient.key.clone(),
                        None => key_of(&name.get(), &taken_for_hint),
                    }}</code>"."</span>
                </div>
                <div class="hrow">
                    <div class="seg" role="group" aria-label="Gradient type">
                        <button type="button" aria-pressed=move || (kind.get() == "linear").to_string() on:click=move |_| kind.set("linear".to_string())>"Linear"</button>
                        <button type="button" aria-pressed=move || (kind.get() == "radial").to_string() on:click=move |_| kind.set("radial".to_string())>"Radial"</button>
                    </div>
                    {move || (kind.get() == "linear").then(|| view! {
                        <label class="hrow subtle">
                            "Angle "
                            <input aria-label="Angle in degrees" class="input mono br-num" type="number" min="0" max="360" prop:value=move || degrees.get().to_string() on:input=move |event| {
                                let value = event_target_value(&event).parse::<i64>().unwrap_or(0).clamp(0, 360);
                                degrees.set(value);
                            } />
                            "°"
                        </label>
                    })}
                </div>
                <fieldset class="br-stops">
                    <legend class="flabel">"Stops"</legend>
                    {move || points.get().into_iter().enumerate().map(|(index, point)| {
                        let remove_disabled = points.get().len() <= 2;
                        view! {
                            <div class="hrow">
                                <input type="color" aria-label=format!("Stop {} colour", index + 1) value=six(&point.color) on:input=move |event| {
                                    points.update(|list| { if let Some(entry) = list.get_mut(index) { entry.color = with_alpha(&event_target_value(&event), &entry.color.clone()); } });
                                } />
                                <input aria-label=format!("Stop {} hex", index + 1) class="input mono br-hexin" maxlength="9" prop:value=point.color.clone() on:input=move |event| {
                                    points.update(|list| { if let Some(entry) = list.get_mut(index) { entry.color = event_target_value(&event).trim().to_string(); } });
                                } />
                                <input aria-label=format!("Stop {} position", index + 1) class="input mono br-num" type="number" min="0" max="100" prop:value=point.percent.to_string() on:input=move |event| {
                                    let value = event_target_value(&event).parse::<i64>().unwrap_or(0).clamp(0, 100);
                                    points.update(|list| { if let Some(entry) = list.get_mut(index) { entry.percent = value; } });
                                } />
                                <span class="subtle">"%"</span>
                                <button type="button" class="ib" aria-label=format!("Remove stop {}", index + 1) disabled=remove_disabled on:click=move |_| points.update(|list| { if list.len() > 2 { list.remove(index); } })>
                                    <Icon name="close" />
                                </button>
                            </div>
                        }
                    }).collect_view()}
                    {move || (points.get().len() < 10).then(|| view! {
                        <button type="button" class="linkbtn" on:click=move |_| points.update(|list| list.push(GradientPoint { color: "#FFFFFF".to_string(), percent: 100 }))>"+ Add stop"</button>
                    })}
                </fieldset>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </div>
        </Dialog>
    }
}
