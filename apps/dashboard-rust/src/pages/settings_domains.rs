//! Domains tab, ported from `apps/dashboard/src/pages/web/Domains.tsx`: `GET …/web_domain`,
//! `PUT …/web_domain` for the project address and custom domain, and
//! `POST …/web_domain/actions/verify`; the two DNS records and their copy buttons.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::fmt;
use crate::pages::settings_bits::{CopyButton, CopyField, StatusLine};
use crate::pages::settings_lib::base;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct DnsRecord {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Domain {
    #[serde(default)]
    slug: String,
    #[serde(default)]
    pay_base: String,
    #[serde(default)]
    base: String,
    #[serde(default)]
    custom_domain: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    verified_at: Option<f64>,
    #[serde(default)]
    checked_at: Option<f64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    dns: Vec<DnsRecord>,
    #[serde(default)]
    cloud_note: Option<String>,
}

#[component]
pub fn DomainsTab(project_id: String) -> impl IntoView {
    let domain = RwSignal::new(None::<Domain>);
    let load_error = RwSignal::new(None::<String>);
    let slug = RwSignal::new(String::new());
    let custom = RwSignal::new(String::new());
    let busy = RwSignal::new(None::<String>);
    let slug_error = RwSignal::new(None::<String>);
    let custom_error = RwSignal::new(None::<String>);
    let verify_error = RwSignal::new(None::<String>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            match api::get::<Domain>(&format!("{}/web_domain", base(&path))).await {
                Ok(answer) => {
                    slug.set(answer.slug.clone());
                    custom.set(answer.custom_domain.clone().unwrap_or_default());
                    domain.set(Some(answer));
                }
                Err(failure) => load_error.set(Some(failure.message)),
            }
        });
    });

    let project_for_slug = project_id.clone();
    let save_slug = Callback::new(move |()| {
        let value = slug.get_untracked().trim().to_lowercase();
        let Some(current) = domain.get_untracked() else {
            return;
        };
        if value.is_empty() || value == current.slug {
            return;
        }
        busy.set(Some("slug".to_string()));
        slug_error.set(None);
        let path = project_for_slug.clone();
        spawn_local(async move {
            match api::put::<Domain, _>(
                &format!("{}/web_domain", base(&path)),
                &serde_json::json!({ "slug": value }),
            )
            .await
            {
                Ok(answer) => {
                    slug.set(answer.slug.clone());
                    custom.set(answer.custom_domain.clone().unwrap_or_default());
                    domain.set(Some(answer));
                }
                Err(failure) => slug_error.set(Some(failure.message)),
            }
            busy.set(None);
        });
    });
    let project_for_custom = project_id.clone();
    let save_custom = Callback::new(move |()| {
        let value = custom.get_untracked().trim().to_lowercase();
        let Some(current) = domain.get_untracked() else {
            return;
        };
        if value.is_empty() || Some(value.clone()) == current.custom_domain {
            return;
        }
        busy.set(Some("custom".to_string()));
        custom_error.set(None);
        let path = project_for_custom.clone();
        spawn_local(async move {
            match api::put::<Domain, _>(
                &format!("{}/web_domain", base(&path)),
                &serde_json::json!({ "custom_domain": value }),
            )
            .await
            {
                Ok(answer) => {
                    custom.set(answer.custom_domain.clone().unwrap_or_default());
                    domain.set(Some(answer));
                }
                Err(failure) => custom_error.set(Some(failure.message)),
            }
            busy.set(None);
        });
    });
    let project_for_remove = project_id.clone();
    let remove_custom = Callback::new(move |()| {
        busy.set(Some("remove".to_string()));
        let path = project_for_remove.clone();
        spawn_local(async move {
            if let Ok(answer) = api::put::<Domain, _>(
                &format!("{}/web_domain", base(&path)),
                &serde_json::json!({ "custom_domain": null }),
            )
            .await
            {
                custom.set(String::new());
                domain.set(Some(answer));
            }
            busy.set(None);
        });
    });
    let project_for_verify = project_id.clone();
    let verify = Callback::new(move |()| {
        busy.set(Some("verify".to_string()));
        verify_error.set(None);
        let path = project_for_verify.clone();
        spawn_local(async move {
            match api::post_empty::<Domain>(&format!("{}/web_domain/actions/verify", base(&path)))
                .await
            {
                Ok(answer) => domain.set(Some(answer)),
                Err(failure) => verify_error.set(Some(failure.message)),
            }
            busy.set(None);
        });
    });

    view! {
        {move || load_error.get().map(|message| view! {
            <div class="banner err" role="alert">"The domain settings could not be loaded: "{message}</div>
        })}
        {move || domain.get().is_none().then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
        {move || domain.get().map(|d| {
            let saving_slug = busy.get().as_deref() == Some("slug");
            let saving_custom = busy.get().as_deref() == Some("custom");
            let verifying = busy.get().as_deref() == Some("verify");
            let slug_same = slug.get().trim().is_empty() || slug.get().trim() == d.slug;
            let custom_same = custom.get().trim().is_empty() || Some(custom.get().trim().to_lowercase()) == d.custom_domain;
            let tone = if d.status == "verified" { "ok" } else if d.status == "failed" { "bad" } else { "idle" };
            let cd = d.custom_domain.clone();
            view! {
                <div class="stack">
                    <section class="panel" aria-labelledby="dm-fr-h">
                        <div class="ph"><b id="dm-fr-h">"FullRevenue domain"</b></div>
                        <form class="pb stack" on:submit=move |event| { event.prevent_default(); save_slug.run(()); }>
                            <p class="section-sub">"Purchase links and funnels live under this address until you verify a custom domain."</p>
                            <div class="field">
                                <label for="dm-slug">"Project address"</label>
                                <div class="hrow wb-slug">
                                    <span class="subtle mono">{format!("{}/", d.pay_base)}</span>
                                    <input id="dm-slug" class="input mono" spellcheck="false" autocapitalize="off" aria-invalid=move || slug_error.get().is_some().to_string() prop:value=move || slug.get() on:input=move |event| slug.set(event_target_value(&event)) />
                                    <button type="submit" class="btn btn-line" disabled=move || saving_slug || slug_same>
                                        {if saving_slug { "Saving…" } else { "Save" }}
                                    </button>
                                </div>
                                <span class="hint">"3 to 40 lower-case letters, digits or dashes. Changing it changes every link you shared."</span>
                                {move || slug_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                            <div class="field">
                                <span class="flabel">"Base URL in use"</span>
                                <CopyField value=d.base.clone() label="base URL".to_string() />
                            </div>
                        </form>
                    </section>
                    <section class="panel" aria-labelledby="dm-custom-h">
                        <div class="ph">
                            <b id="dm-custom-h">"Custom domain"</b>
                            {cd.clone().map(|_| view! {
                                <span class="link">{if d.status == "verified" { "Verified" } else if d.status == "failed" { "Not verified" } else { "Pending" }}</span>
                            })}
                        </div>
                        <div class="pb stack">
                            <form class="stack" on:submit=move |event| { event.prevent_default(); save_custom.run(()); }>
                                <div class="field">
                                    <label for="dm-custom">"Domain"</label>
                                    <div class="hrow wb-slug">
                                        <input id="dm-custom" class="input mono" spellcheck="false" autocapitalize="off" placeholder="pay.yourapp.com" aria-invalid=move || custom_error.get().is_some().to_string() prop:value=move || custom.get() on:input=move |event| custom.set(event_target_value(&event)) />
                                        <button type="submit" class="btn btn-dark" disabled=move || saving_custom || custom_same>
                                            {if saving_custom { "Saving…" } else { "Save domain" }}
                                        </button>
                                        {cd.clone().map(|_| view! {
                                            <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=move |_| remove_custom.run(())>"Remove"</button>
                                        })}
                                    </div>
                                    <span class="hint">"A subdomain you own, such as pay.yourapp.com. Pages then live at https://pay.yourapp.com/<page>."</span>
                                    {move || custom_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                </div>
                            </form>
                            {cd.clone().map(|_| view! {
                                <>
                                    <p class="section-sub">"Add these two records at your DNS provider, then press Verify. DNS changes can take a few minutes to show."</p>
                                    <div class="tbl wb-dns">
                                        <table aria-label="DNS records">
                                            <thead><tr><th>"Type"</th><th>"Name"</th><th>"Value"</th></tr></thead>
                                            <tbody>{d.dns.iter().map(|record| {
                                                let kind = record.kind.clone();
                                                view! {
                                                    <tr>
                                                        <td class="mono">{record.kind.clone()}</td>
                                                        <td class="id"><span class="hrow">{record.name.clone()}<CopyButton value=record.name.clone() label=format!("Copy {kind} name") /></span></td>
                                                        <td class="id"><span class="hrow"><span class="wb-url" title=record.value.clone()>{record.value.clone()}</span><CopyButton value=record.value.clone() label=format!("Copy {kind} value") /></span></td>
                                                    </tr>
                                                }
                                            }).collect_view()}</tbody>
                                        </table>
                                    </div>
                                    <div class="hrow between">
                                        <StatusLine tone=tone>
                                            {if d.status == "verified" {
                                                format!("Verified {}. Pages answer on {}.", d.verified_at.map(|at| fmt::ago(at, js_sys::Date::now())).unwrap_or_default(), d.custom_domain.clone().unwrap_or_default())
                                            } else if d.status == "failed" {
                                                format!("Not verified{}: {}", d.checked_at.map(|at| format!(" (checked {})", fmt::ago(at, js_sys::Date::now()))).unwrap_or_default(), d.error.clone().unwrap_or_else(|| "the records were not found.".to_string()))
                                            } else {
                                                "Pending: add the records, then verify.".to_string()
                                            }}
                                        </StatusLine>
                                        <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=move |_| verify.run(())>{if verifying { "Checking DNS…" } else { "Verify" }}</button>
                                    </div>
                                    {move || verify_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                                </>
                            })}
                            {d.cloud_note.clone().map(|note| view! { <div class="banner warn" role="note">{note}</div> })}
                        </div>
                    </section>
                </div>
            }.into_any()
        })}
    }
}
