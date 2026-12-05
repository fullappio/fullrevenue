//! New/edit offering (/product-catalog/offerings/new and /:offeringId/edit), ported from
//! `apps/dashboard/src/pages/catalog/OfferingEditor.tsx`: identifier and display name, package
//! cards with one product per app, the metadata editor and the pinned save bar. Packages move by
//! dragging their grip or with the up and down arrow keys, and "New product" opens the shared
//! dialog and selects the product it creates.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::EmptyState;
use crate::pages::catalog::AppName;
use crate::pages::catalog::{
    count, list_all, load_error, loading_rows, v2, App, MetadataEditor, NewProductDialog, Offering,
    Package, PackageProduct, Product,
};
use crate::pages::lifecycle_ui::Tabs;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;

const PACKAGE_TYPES: [(&str, &str); 7] = [
    ("$rc_monthly", "Monthly"),
    ("$rc_annual", "Annual"),
    ("$rc_six_month", "Six Months"),
    ("$rc_three_month", "Three Months"),
    ("$rc_two_month", "Two Months"),
    ("$rc_weekly", "Weekly"),
    ("$rc_lifetime", "Lifetime"),
];

#[derive(Clone, Default)]
struct Orig {
    description: String,
    position: f64,
    products: HashMap<String, String>,
}

#[derive(Clone, Default)]
struct Draft {
    uid: usize,
    id: Option<String>,
    ident: String,
    custom: String,
    description: String,
    products: HashMap<String, String>,
    locked: HashMap<String, Vec<PackageProduct>>,
    orig: Option<Orig>,
}

fn key_of(draft: &Draft) -> String {
    if draft.ident == "custom" {
        draft.custom.trim().to_string()
    } else {
        draft.ident.clone()
    }
}

fn draft_from(package: &Package, uid: usize) -> Draft {
    let items = package
        .products
        .as_ref()
        .map(|page| page.items.clone())
        .unwrap_or_default();
    let mut by_app: HashMap<String, Vec<PackageProduct>> = HashMap::new();
    for item in items {
        by_app
            .entry(item.product.app_id.clone())
            .or_default()
            .push(item);
    }
    let mut products = HashMap::new();
    let mut locked = HashMap::new();
    for (app, list) in by_app {
        if list.len() == 1 {
            products.insert(app, list[0].product.id.clone());
        } else {
            locked.insert(app, list);
        }
    }
    let preset = PACKAGE_TYPES
        .iter()
        .any(|(key, _)| *key == package.lookup_key);
    Draft {
        uid,
        id: Some(package.id.clone()),
        ident: if preset {
            package.lookup_key.clone()
        } else {
            "custom".to_string()
        },
        custom: if preset {
            String::new()
        } else {
            package.lookup_key.clone()
        },
        description: package.display_name.clone(),
        products: products.clone(),
        locked,
        orig: Some(Orig {
            description: package.display_name.clone(),
            position: package.position,
            products,
        }),
    }
}

#[component]
pub fn OfferingEditorPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let offering = move || params.read().get("offering_id").unwrap_or_default();
    view! {
        <OfferingEditor
            project_id=Signal::derive(project)
            offering_id=Signal::derive(offering)
        />
    }
}

#[component]
fn OfferingEditor(project_id: Signal<String>, offering_id: Signal<String>) -> impl IntoView {
    let editing = move || !offering_id.get().is_empty();
    let existing = RwSignal::new(None::<Offering>);
    let apps = RwSignal::new(None::<Vec<App>>);
    let products = RwSignal::new(None::<Vec<Product>>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);

    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_id.get();
        let id = offering_id.get();
        if project.is_empty() {
            return;
        }
        let project_apps = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{}/apps", v2(&project_apps))).await {
                apps.set(Some(list));
            }
        });
        let project_products = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Product>(&format!(
                "{}/products?expand=items.indicative_price&expand=items.store_details",
                v2(&project_products)
            ))
            .await
            {
                products.set(Some(list));
            }
        });
        if !id.is_empty() {
            let url = format!(
                "{}/offerings/{}?expand=package.product",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            );
            spawn_local(async move {
                match api::get::<Offering>(&url).await {
                    Ok(answer) => existing.set(Some(answer)),
                    Err(failure) => error.set(Some(failure.message)),
                }
            });
        }
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let crumb_view = {
        let project = project_for_crumbs;
        let current = move || {
            if !editing() {
                "New offering".to_string()
            } else {
                existing
                    .get()
                    .map(|offering| offering.lookup_key)
                    .unwrap_or_else(|| "…".to_string())
            }
        };
        view! {
            <>
                <a class="cat-crumb-up" href=format!("/projects/{project}/product-catalog/offerings")>"Product catalog"</a>
                <span class="cat-crumb-up">"/"</span>
                " "
                <a class="cat-crumb" href=format!("/projects/{project}/product-catalog/offerings")>"Offerings"</a>
                <span>"/"</span>
                <b class="cat-crumb-cur" title=current>{current}</b>
            </>
        }
        .into_any()
    };
    let title = move || {
        if !editing() {
            "New offering".to_string()
        } else {
            existing
                .get()
                .map(|offering| format!("Edit {}", offering.lookup_key))
                .unwrap_or_else(|| "Edit offering".to_string())
        }
    };
    let project_for_form = project_id;
    view! {
        <Shell title="Offering" project_id=project_for_shell crumbs=crumb_view>
            {move || error.get().map(|message| view! {
                <div class="page cat-detail">{load_error(message, Callback::new(move |_| reload.update(|value| *value += 1)))}</div>
            })}
            {move || (error.get().is_none() && (apps.get().is_none() || products.get().is_none())).then(|| view! {
                <div class="page cat-detail">{loading_rows(4, "Loading offering")}</div>
            })}
            {move || {
                if let (Some(apps), Some(products)) = (apps.get(), products.get()) {
                    let existing = existing.get();
                    if editing() && existing.is_none() {
                        return ().into_any();
                    }
                    view! {
                        <EditorForm
                            project_id=project_for_form.get_untracked()
                            initial=existing
                            apps=apps
                            products=products
                            title=title()
                        />
                    }.into_any()
                } else {
                    ().into_any()
                }
            }}
        </Shell>
    }
}

#[component]
fn EditorForm(
    project_id: String,
    initial: Option<Offering>,
    apps: Vec<App>,
    products: Vec<Product>,
    title: String,
) -> impl IntoView {
    let navigate = use_navigate();
    let startup = initial.clone();
    let offering_id = RwSignal::new(initial.as_ref().map(|offering| offering.id.clone()));
    let key = RwSignal::new(
        initial
            .as_ref()
            .map(|offering| offering.lookup_key.clone())
            .unwrap_or_default(),
    );
    let name = RwSignal::new(
        initial
            .as_ref()
            .map(|offering| offering.display_name.clone())
            .unwrap_or_default(),
    );
    let meta = RwSignal::new(crate::pages::catalog::metadata_text(
        initial
            .as_ref()
            .and_then(|offering| offering.metadata.as_ref()),
    ));
    let mut seed_drafts = initial
        .as_ref()
        .and_then(|offering| offering.packages.as_ref())
        .map(|page| page.items.clone())
        .unwrap_or_default();
    seed_drafts.sort_by(|a, b| {
        a.position
            .partial_cmp(&b.position)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let drafts = RwSignal::new(
        seed_drafts
            .iter()
            .enumerate()
            .map(|(index, package)| draft_from(package, index + 1))
            .collect::<Vec<_>>(),
    );
    let next_uid = RwSignal::new(seed_drafts.len() + 1);
    let created_products = RwSignal::new(Vec::<Product>::new());
    let new_for = RwSignal::new(None::<(usize, String)>);
    let drag = RwSignal::new(None::<(usize, Option<usize>)>);
    let removed = RwSignal::new(Vec::<String>::new());
    let structure = RwSignal::new(0_u32);
    let tab = RwSignal::new("packages".to_string());
    let errors = RwSignal::new(HashMap::<String, String>::new());
    let form_error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let confirm_leave = RwSignal::new(false);
    let initial_key = initial
        .as_ref()
        .map(|offering| offering.lookup_key.clone())
        .unwrap_or_default();
    let initial_name = initial
        .as_ref()
        .map(|offering| offering.display_name.clone())
        .unwrap_or_default();
    let initial_meta = crate::pages::catalog::metadata_text(
        initial
            .as_ref()
            .and_then(|offering| offering.metadata.as_ref()),
    );
    let clean = RwSignal::new(format!(
        "{initial_key}|{initial_name}|{initial_meta}|{}|0",
        seed_drafts.len()
    ));
    let dirty = move || {
        let _ = structure.get();
        let current = format!(
            "{}|{}|{}|{}|{}",
            key.get(),
            name.get(),
            meta.get(),
            drafts.get().len(),
            removed.get().len()
        );
        current != clean.get()
    };
    let product_count = move || {
        let _ = structure.get();
        drafts
            .get()
            .iter()
            .map(|draft| {
                draft
                    .products
                    .values()
                    .filter(|value| !value.is_empty())
                    .count()
            })
            .sum::<usize>()
    };
    let summary = move || {
        format!(
            "{} · {}",
            count(drafts.get().len(), "package", "packages"),
            count(product_count(), "product", "products")
        )
    };
    let by_app = {
        let mut map = HashMap::<String, Vec<Product>>::new();
        let mut sorted = products.clone();
        sorted.sort_by(|a, b| {
            a.created_at
                .partial_cmp(&b.created_at)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for product in sorted {
            map.entry(product.app_id.clone()).or_default().push(product);
        }
        map
    };
    let by_app = std::sync::Arc::new(by_app);
    let project_for_save = project_id.clone();
    let navigate_for_save = navigate.clone();
    let apps_for_save = apps.clone();
    let save = std::rc::Rc::new(move || {
        if saving.get_untracked() {
            return;
        }
        let mut error_map = HashMap::new();
        if offering_id.get_untracked().is_none() {
            let key_value = key.get_untracked().trim().to_string();
            if key_value.is_empty() {
                error_map.insert(
                    "key".to_string(),
                    "Enter an identifier for the offering.".to_string(),
                );
            } else if key_value.chars().any(char::is_whitespace) {
                error_map.insert("key".to_string(), "Identifiers cannot contain spaces. Use underscores instead, e.g. black_friday.".to_string());
            } else if key_value.len() > 200 {
                error_map.insert(
                    "key".to_string(),
                    "Use 200 characters or fewer.".to_string(),
                );
            }
        }
        if name.get_untracked().trim().is_empty() {
            error_map.insert("name".to_string(), "Enter a display name.".to_string());
        }
        if let Err(message) = crate::pages::catalog::parse_metadata(&meta.get_untracked()) {
            error_map.insert("meta".to_string(), message);
        }
        let drafts_now = drafts.get_untracked();
        let mut seen = std::collections::HashSet::new();
        for draft in &drafts_now {
            if draft.ident.is_empty() {
                error_map.insert(
                    format!("{}:ident", draft.uid),
                    "Choose an identifier.".to_string(),
                );
            }
            if draft.ident == "custom" && draft.id.is_none() {
                let custom = draft.custom.trim();
                if custom.is_empty() {
                    error_map.insert(
                        format!("{}:ident", draft.uid),
                        "Enter an identifier for the custom package.".to_string(),
                    );
                } else if custom.starts_with("$rc_") {
                    error_map.insert(format!("{}:ident", draft.uid), "Identifiers starting with $rc_ are reserved. Pick one of the preset identifiers or drop the prefix.".to_string());
                } else if !custom
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
                {
                    error_map.insert(
                        format!("{}:ident", draft.uid),
                        "Use letters, digits, underscores, dots or dashes only.".to_string(),
                    );
                }
            }
            let package_key = key_of(draft);
            if !package_key.is_empty() && !seen.insert(package_key) {
                error_map.insert(
                    format!("{}:ident", draft.uid),
                    "Another package in this offering already uses this identifier.".to_string(),
                );
            }
            if draft.description.trim().is_empty() {
                error_map.insert(
                    format!("{}:desc", draft.uid),
                    "Enter a description.".to_string(),
                );
            }
        }
        errors.set(error_map.clone());
        if !error_map.is_empty() {
            form_error.set(Some(
                "Fix the highlighted fields, then save again.".to_string(),
            ));
            if error_map.contains_key("key") || error_map.contains_key("name") {
                if let Some(input) = web_sys::window()
                    .and_then(|window| window.document())
                    .and_then(|document| document.get_element_by_id("of-key"))
                {
                    if let Ok(input) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(input)
                    {
                        let _ = input.focus();
                    }
                }
            } else if error_map.contains_key("meta")
                && !error_map.keys().any(|key| key.contains(':'))
            {
                tab.set("metadata".to_string());
            } else {
                tab.set("packages".to_string());
            }
            return;
        }
        saving.set(true);
        form_error.set(None);
        let project = project_for_save.clone();
        let navigate = navigate_for_save.clone();
        let key_value = key.get_untracked().trim().to_string();
        let name_value = name.get_untracked().trim().to_string();
        let metadata = crate::pages::catalog::parse_metadata(&meta.get_untracked())
            .ok()
            .unwrap_or(serde_json::Value::Null);
        let removed_now = removed.get_untracked();
        let apps_for_async = apps_for_save.clone();
        spawn_local(async move {
            let mut current_id = offering_id.get_untracked();
            let result = async {
                if current_id.is_none() {
                    let body = serde_json::json!({ "lookup_key": key_value, "display_name": name_value, "metadata": metadata });
                    let created = api::post::<Offering, _>(&format!("{}/offerings", v2(&project)), &body).await?;
                    current_id = Some(created.id.clone());
                    offering_id.set(Some(created.id));
                } else {
                    let id = current_id.clone().unwrap_or_default();
                    let body = serde_json::json!({ "display_name": name_value, "metadata": metadata });
                    api::post::<Offering, _>(&format!("{}/offerings/{}", v2(&project), id), &body).await?;
                }
                for id in &removed_now {
                    let _ = api::delete::<serde_json::Value>(&format!("{}/packages/{}", v2(&project), id)).await;
                }
                let drafts_now = drafts.get_untracked();
                for (index, draft) in drafts_now.iter().enumerate() {
                    let desc = draft.description.trim().to_string();
                    let package_id = if let Some(id) = &draft.id {
                        let orig = draft.orig.clone().unwrap_or_default();
                        if orig.description != desc || (orig.position - index as f64).abs() > 0.01 {
                            let body = serde_json::json!({ "display_name": desc, "position": index });
                            api::post::<Package, _>(&format!("{}/packages/{}", v2(&project), id), &body).await?;
                        }
                        id.clone()
                    } else {
                        let body = serde_json::json!({ "lookup_key": key_of(draft), "display_name": desc, "position": index });
                        let created = api::post::<Package, _>(&format!("{}/offerings/{}/packages", v2(&project), current_id.clone().unwrap_or_default()), &body).await?;
                        created.id
                    };
                    let orig = draft.orig.clone().unwrap_or_default();
                    let mut detach = Vec::new();
                    let mut attach = Vec::new();
                    for app in &apps_for_async {
                        let want = draft.products.get(&app.id).cloned().unwrap_or_default();
                        let had = orig.products.get(&app.id).cloned().unwrap_or_default();
                        if want != had {
                            if !had.is_empty() {
                                detach.push(had);
                            }
                            if !want.is_empty() {
                                attach.push(want);
                            }
                        }
                    }
                    if !detach.is_empty() {
                        let body = serde_json::json!({ "product_ids": detach });
                        api::post::<serde_json::Value, _>(&format!("{}/packages/{}/actions/detach_products", v2(&project), package_id), &body).await?;
                    }
                    if !attach.is_empty() {
                        let products = attach.into_iter().map(|product_id| serde_json::json!({ "product_id": product_id, "eligibility_criteria": "all" })).collect::<Vec<_>>();
                        let body = serde_json::json!({ "products": products });
                        api::post::<serde_json::Value, _>(&format!("{}/packages/{}/actions/attach_products", v2(&project), package_id), &body).await?;
                    }
                }
                Ok::<(), crate::api::ApiError>(())
            }
            .await;
            match result {
                Ok(()) => {
                    if let Some(id) = current_id {
                        navigate(
                            &format!("/projects/{project}/product-catalog/offerings/{id}"),
                            NavigateOptions::default(),
                        );
                    }
                }
                Err(failure) => {
                    form_error.set(Some(format!("Not saved: {}", failure.message)));
                    saving.set(false);
                }
            }
        });
    });
    let cancel = {
        let navigate = navigate.clone();
        let project = project_id.clone();
        let initial_id = initial.as_ref().map(|offering| offering.id.clone());
        move || {
            if dirty() {
                confirm_leave.set(true);
            } else if let Some(id) = initial_id.clone() {
                navigate(
                    &format!("/projects/{project}/product-catalog/offerings/{id}"),
                    NavigateOptions::default(),
                );
            } else {
                navigate(
                    &format!("/projects/{project}/product-catalog/offerings"),
                    NavigateOptions::default(),
                );
            }
        }
    };
    let add_package = move || {
        let uid = next_uid.get_untracked();
        next_uid.update(|value| *value += 1);
        drafts.update(|drafts| {
            drafts.push(Draft {
                uid,
                ..Default::default()
            })
        });
        structure.update(|value| *value += 1);
        tab.set("packages".to_string());
    };
    let remove_package = Callback::new(move |draft: Draft| {
        if let Some(id) = draft.id.clone() {
            removed.update(|removed| removed.push(id));
        }
        drafts.update(|drafts| drafts.retain(|item| item.uid != draft.uid));
        structure.update(|value| *value += 1);
    });
    let move_package = Callback::new(move |(uid, to): (usize, i32)| {
        let mut list = drafts.get_untracked();
        let Some(index) = list.iter().position(|draft| draft.uid == uid) else {
            return;
        };
        if to < 0 || to as usize >= list.len() || index == to as usize {
            return;
        }
        let item = list.remove(index);
        let target = (to as usize).min(list.len());
        list.insert(target, item);
        drafts.set(list);
        structure.update(|value| *value += 1);
    });
    let error_for = move |suffix: String| {
        errors
            .get()
            .get(&suffix)
            .cloned()
            .map(|message| view! { <span class="err" role="alert">{message}</span> })
    };
    let project_for_view = project_id.clone();
    let project_for_new = project_id.clone();
    let navigate_for_cancel = navigate.clone();
    let initial_for_cancel = startup.clone();
    let key_for_input = key;
    let name_for_input = name;
    let meta_for_input = meta;
    let drafts_for_view = drafts;
    let structure_for_view = structure;
    let apps_for_view = apps.clone();
    let apps_for_dialog = apps_for_view.clone();
    let by_app_for_view = by_app.clone();
    let error_for_view = error_for;
    let remove_for_view = remove_package;
    let cancel_for_view = cancel;
    let save_for_view = save.clone();
    view! {
        <div class="cat-editor">
            <div class="page cat-detail">
                <div class="cat-titlerow"><h1>{title}</h1></div>
                <form style="display: flex; flex-direction: column; gap: 16px" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); (*save_for_view)(); } novalidate id="offering-form">
                    <div class="field">
                        <label for="of-key">"Identifier"</label>
                        <input id="of-key" class="input mono" autofocus=offering_id.get_untracked().is_none() spellcheck="false" autocomplete="off" placeholder="e.g. default or sale" prop:value=move || key_for_input.get() disabled=offering_id.get_untracked().is_some() on:input=move |event| key_for_input.set(event_target_value(&event)) aria-invalid=move || errors.get().contains_key("key").to_string() />
                        <span class="hint">{if offering_id.get_untracked().is_some() { "Identifiers cannot be changed. Duplicate the offering to use a new one." } else { "Used to access the offering via the SDK. It cannot be changed later." }}</span>
                        {error_for("key".to_string())}
                    </div>
                    <div class="field">
                        <label for="of-name">"Display name"</label>
                        <input id="of-name" class="input" placeholder="e.g. The standard set of packages" prop:value=move || name_for_input.get() on:input=move |event| name_for_input.set(event_target_value(&event)) aria-invalid=move || errors.get().contains_key("name").to_string() />
                        <span class="hint">"A name for this offering. The SDK exposes it as the offering's description."</span>
                        {error_for("name".to_string())}
                    </div>
                </form>
                <Tabs
                    label="Offering sections".to_string()
                    id_base="of".to_string()
                    value=Signal::derive(move || tab.get())
                    tabs=vec![("packages".to_string(), "Packages".to_string()), ("metadata".to_string(), "Metadata".to_string())]
                    on_change=Callback::new(move |value| tab.set(value))
                    right=view! {
                        <button type="button" class="btn btn-ghost" on:click=move |_| add_package() aria-label="New package"><Icon name="plus" /><span class="cat-hide-sm">"New package"</span></button>
                    }.into_any()
                />
                {move || if tab.get() == "packages" {
                    let drafts_now = {
                        let _ = structure_for_view.get();
                        drafts_for_view.get_untracked()
                    };
                    view! {
                        <div role="tabpanel" id="of-packages-panel" aria-labelledby="of-packages" class="cat-pkgs">
                            <p class="cat-lead">"A package is a set of equivalent products across your apps, such as the monthly plan on iOS and on Android. Choose one product per app; the SDK only shows an app the packages that have a product for it."</p>
                            {if drafts_now.is_empty() {
                                view! {
                                    <EmptyState
                                        title="No packages"
                                        text="Add a package for each plan you sell, such as Monthly and Annual."
                                        action=view! { <button type="button" class="btn btn-dark" on:click=move |_| add_package()><Icon name="plus" />"Add package"</button> }.into_any()
                                    />
                                }.into_any()
                            } else {
                                drafts_now.into_iter().enumerate().map(|(index, draft)| {
                                    let uid = draft.uid;
                                    let error_ident = error_for_view(format!("{uid}:ident"));
                                    let error_desc = error_for_view(format!("{uid}:desc"));
                                    let current_ident = draft.ident.clone();
                                    let current_ident_for_value = current_ident.clone();
                                    let custom = draft.custom.clone();
                                    let disabled = draft.id.is_some();
                                    let apps_now = apps_for_view.clone();
                                    let by_app_now = by_app_for_view.clone();
                                    let products_now = draft.products.clone();
                                    let locked_now = draft.locked.clone();
                                    let remove = remove_for_view;
                                    let uid_for_ident = uid;
                                    let uid_for_custom = uid;
                                    let uid_for_desc = uid;
                                    let uid_for_product = uid;
                                    let description = draft.description.clone();
                                    let product_selects = apps_now.iter().map(|app| {
                                        let app_id = app.id.clone();
                                        let app_name = app.name.clone();
                                        let list = {
                                            let mut list = by_app_now.get(&app_id).cloned().unwrap_or_default();
                                            for product in created_products.get_untracked() {
                                                if product.app_id == app_id
                                                    && !list.iter().any(|existing| existing.id == product.id)
                                                {
                                                    list.push(product.clone());
                                                }
                                            }
                                            list
                                        };
                                        let selected = products_now.get(&app_id).cloned().unwrap_or_default();
                                        let locked = locked_now.get(&app_id).cloned();
                                        let app_id_for_select = app_id.clone();
                                        let app_id_for_new = app_id.clone();
                                        let uid_for_select = uid_for_product;
                                        view! {
                                            <div class="cat-prow">
                                                <AppName app=app.clone() />
                                                {if let Some(locked) = locked {
                                                    view! {
                                                        <span class="cat-none">{locked.iter().map(|item| format!("{} ({})", crate::pages::catalog::product_name(&item.product), item.eligibility_criteria)).collect::<Vec<_>>().join(", ")}". Set through the API."</span>
                                                    }.into_any()
                                                } else {
                                                    view! {
                                                        <span class="cat-pick">
                                                            {(!list.is_empty()).then(|| view! {
                                                                <select class="select" aria-label=format!("Product for {app_name}") prop:value=move || selected.clone() on:change=move |event| {
                                                                    let value = event_target_value(&event);
                                                                    drafts_for_view.update(|drafts| {
                                                                        if let Some(draft) = drafts.iter_mut().find(|draft| draft.uid == uid_for_select) {
                                                                            draft.products.insert(app_id_for_select.clone(), value);
                                                                        }
                                                                    });
                                                                }>
                                                                    <option value="">"No product"</option>
                                                                    {list.iter().map(|product| {
                                                                        let label = if product.display_name.clone().filter(|name| *name != product.store_identifier).is_some() {
                                                                            format!("{} · {}", product.display_name.clone().unwrap_or_default(), product.store_identifier)
                                                                        } else {
                                                                            product.store_identifier.clone()
                                                                        };
                                                                        view! { <option value=product.id.clone()>{label}{if product.state == "inactive" { " (inactive)" } else { "" }}</option> }
                                                                    }).collect_view()}
                                                                </select>
                                                            })}
                                                            <button type="button" class="btn btn-ghost" on:click=move |_| new_for.set(Some((uid_for_product, app_id_for_new.clone())))><Icon name="plus" />"New product"</button>
                                                        </span>
                                                    }.into_any()
                                                }}
                                            </div>
                                        }
                                    }).collect_view();
                                    view! {
                                        <section class=move || {
                                            let dragging = drag.get();
                                            let from = dragging.map(|(from, _)| from);
                                            let over = dragging.and_then(|(_, over)| over);
                                            format!(
                                                "cat-pkg{}{}",
                                                if from == Some(uid) { " cat-drag" } else { "" },
                                                if over == Some(uid) && from != Some(uid) { " cat-over" } else { "" }
                                            )
                                        } aria-label=format!("Package {}", index + 1)
                                            on:dragover=move |event: web_sys::DragEvent| {
                                                if let Some((from, over)) = drag.get_untracked() {
                                                    event.prevent_default();
                                                    if over != Some(uid) {
                                                        drag.set(Some((from, Some(uid))));
                                                    }
                                                }
                                            }
                                            on:drop=move |event: web_sys::DragEvent| {
                                                event.prevent_default();
                                                if let Some((from, _)) = drag.get_untracked() {
                                                    move_package.run((from, index as i32));
                                                }
                                                drag.set(None);
                                            }>
                                            <div class="cat-pkg-h">
                                                <button type="button" class="cat-grip" draggable="true" aria-label=format!("Reorder package {}. Use the up and down arrow keys.", index + 1) title="Drag to reorder"
                                                    data-grip=uid.to_string()
                                                    on:dragstart=move |event: web_sys::DragEvent| {
                                                        if let Some(data) = event.data_transfer() {
                                                            data.set_effect_allowed("move");
                                                            let _ = data.set_data("text/plain", &uid.to_string());
                                                        }
                                                        drag.set(Some((uid, None)));
                                                    }
                                                    on:dragend=move |_| drag.set(None)
                                                    on:keydown=move |event: web_sys::KeyboardEvent| {
                                                        if event.key() == "ArrowUp" || event.key() == "ArrowDown" {
                                                            event.prevent_default();
                                                            let to = index as i32 + if event.key() == "ArrowUp" { -1 } else { 1 };
                                                            move_package.run((uid, to));
                                                            focus_grip(uid);
                                                        }
                                                    }><Icon name="grip" /></button>
                                                <div class="cat-pkg-fields">
                                                    <div class="field">
                                                        <label for=format!("pk-{uid}-id")>"Identifier *"</label>
                                                        <select id=format!("pk-{uid}-id") class="select" prop:value=move || current_ident_for_value.clone() disabled=disabled on:change=move |event| {
                                                            let value = event_target_value(&event);
                                                            drafts_for_view.update(|drafts| {
                                                                if let Some(draft) = drafts.iter_mut().find(|draft| draft.uid == uid_for_ident) {
                                                                    draft.ident = value.clone();
                                                                    if let Some((_, label)) = PACKAGE_TYPES.iter().find(|(key, _)| *key == value) {
                                                                        if draft.description.trim().is_empty() {
                                                                            draft.description = label.to_string();
                                                                        }
                                                                    }
                                                                }
                                                            });
                                                            structure_for_view.update(|value| *value += 1);
                                                        }>
                                                            <option value="" disabled>"Select an option"</option>
                                                            {PACKAGE_TYPES.iter().map(|(key, label)| view! {
                                                                <option value=*key>{*label}</option>
                                                            }).collect_view()}
                                                            <option value="custom">"Custom"</option>
                                                        </select>
                                                        {(current_ident == "custom").then(|| view! {
                                                            <input class="input mono" aria-label="Custom package identifier" placeholder="e.g. annual_intro" prop:value=move || custom.clone() disabled=disabled style="margin-top: 6px" on:input=move |event| {
                                                                let value = event_target_value(&event);
                                                                drafts_for_view.update(|drafts| {
                                                                    if let Some(draft) = drafts.iter_mut().find(|draft| draft.uid == uid_for_custom) {
                                                                        draft.custom = value;
                                                                    }
                                                                });
                                                            } />
                                                        })}
                                                        {if disabled {
                                                            view! { <span class="hint">"Package identifiers cannot be changed."</span> }.into_any()
                                                        } else if !current_ident.is_empty() && current_ident != "custom" {
                                                            view! { <span class="hint"><code>{current_ident.clone()}</code></span> }.into_any()
                                                        } else {
                                                            ().into_any()
                                                        }}
                                                        {error_ident}
                                                    </div>
                                                    <div class="field">
                                                        <label for=format!("pk-{uid}-desc")>"Description *"</label>
                                                        <input id=format!("pk-{uid}-desc") class="input" placeholder="Package description" prop:value=move || description.clone() on:input=move |event| {
                                                            let value = event_target_value(&event);
                                                            drafts_for_view.update(|drafts| {
                                                                if let Some(draft) = drafts.iter_mut().find(|draft| draft.uid == uid_for_desc) {
                                                                    draft.description = value;
                                                                }
                                                            });
                                                        } />
                                                        {error_desc}
                                                    </div>
                                                </div>
                                                <button type="button" class="ib" aria-label=format!("Remove package {}", index + 1) title="Remove package" on:click=move |_| remove.run(draft.clone())><Icon name="trash" /></button>
                                            </div>
                                            <div class="cat-pkg-prods">
                                                <div class="cat-lab"><span>"Products"</span><span>"One per app"</span></div>
                                                {product_selects}
                                            </div>
                                        </section>
                                    }
                                }).collect_view().into_any()
                            }}
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <div role="tabpanel" id="of-metadata-panel" aria-labelledby="of-metadata">
                            <MetadataEditor id="of-meta".to_string() value=Signal::derive(move || meta_for_input.get()) error=Signal::derive(move || errors.get().get("meta").cloned()) on_change=Callback::new(move |value| { meta_for_input.set(value); errors.update(|errors| { errors.remove("meta"); }); }) />
                        </div>
                    }.into_any()
                }}
            </div>
            <div class="cat-savebar">
                <div class="cat-in">
                    <span class=move || if form_error.get().is_some() { "cat-msg cat-err" } else { "cat-msg" } role=move || if form_error.get().is_some() { "alert" } else { "status" }>
                        {move || form_error.get().clone().unwrap_or_else(|| if dirty() { format!("Unsaved changes · {}", summary()) } else { summary() })}
                    </span>
                    <button type="button" class="btn btn-line" on:click=move |_| cancel_for_view.clone()() disabled=move || saving.get()>"Cancel"</button>
                    <button type="submit" form="offering-form" class="btn btn-dark" disabled=move || saving.get()>{move || if saving.get() { "Saving…" } else { "Save" }}</button>
                </div>
            </div>
            {move || {
                let project_for_view = project_for_view.clone();
                let initial_for_cancel = initial_for_cancel.clone();
                let navigate_for_cancel = navigate_for_cancel.clone();
                confirm_leave.get().then(|| view! {
                <ConfirmDialog
                    title="Discard changes?".to_string()
                    confirm_label="Discard changes".to_string()
                    danger=true
                    on_close=Callback::new(move |_| confirm_leave.set(false))
                    on_confirm=Callback::new(move |_| {
                        confirm_leave.set(false);
                        let project = project_for_view.clone();
                        let initial_id = initial_for_cancel.as_ref().map(|offering| offering.id.clone());
                        if let Some(id) = initial_id {
                            navigate_for_cancel(&format!("/projects/{project}/product-catalog/offerings/{id}"), NavigateOptions::default());
                        } else {
                            navigate_for_cancel(&format!("/projects/{project}/product-catalog/offerings"), NavigateOptions::default());
                        }
                    })
                >
                    <p>"Your changes to this offering are not saved."</p>
                </ConfirmDialog>
            })}}
            {move || new_for.get().map(|(uid, app_id)| {
                let app_for_dialog = app_id.clone();
                let app_for_created = StoredValue::new(app_id.clone());
                view! {
                    <NewProductDialog
                        project_id=project_for_new.clone()
                        apps=apps_for_dialog.clone()
                        app_id=app_for_dialog
                        on_close=Callback::new(move |_| new_for.set(None))
                        on_created=Callback::new(move |product: Product| {
                            let app_id = app_for_created.get_value();
                            let product_id = product.id.clone();
                            drafts.update(|drafts| {
                                if let Some(draft) = drafts.iter_mut().find(|draft| draft.uid == uid) {
                                    draft.products.insert(app_id, product_id);
                                }
                            });
                            created_products.update(|list| list.push(product));
                            structure.update(|value| *value += 1);
                        })
                    />
                }
            })}
        </div>
    }
}

fn focus_grip(uid: usize) {
    if let Some(document) = web_sys::window().and_then(|window| window.document()) {
        if let Ok(Some(element)) = document.query_selector(&format!("[data-grip=\"{uid}\"]")) {
            if let Ok(element) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(element) {
                let _ = element.focus();
            }
        }
    }
}
