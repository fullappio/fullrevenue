//! Customers list, ported from `apps/dashboard/src/pages/Customers.tsx`: the rail of built-in lists
//! and saved audiences, the four summary cards, the search and filter bar, the condition builder,
//! the sortable table with the hide-ids toggle, the pager, CSV export and the Save audience dialog.
//! Data: `GET /v2/projects/{id}/customer_lists` (+ `/export`), `GET/POST /audiences`.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError};
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState, Field, PageHead};
use crate::fmt::{self, encode_uri_component};
use crate::pages::shell::Shell;

const LIMIT: usize = 25;
const HIDE_KEY: &str = "fr-hide-customer-ids";
const SORTABLE: [&str; 6] = [
    "id",
    "subscription_status",
    "auto_renewal_status",
    "first_seen_at",
    "last_seen_at",
    "spent_in_usd",
];
const DEFAULT_SORT: (&str, &str) = ("last_seen_at", "desc");
const MAX_GROUPS: usize = 20;

/// A customer row of `GET /v2/projects/{id}/customer_lists`.
#[derive(Clone, Debug, Deserialize)]
struct Row {
    #[serde(default)]
    id: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    subscription_status: String,
    #[serde(default)]
    auto_renewal_status: Option<String>,
    #[serde(default)]
    first_seen_at: f64,
    #[serde(default)]
    last_seen_at: f64,
    #[serde(default)]
    spent_in_usd: f64,
    #[serde(default)]
    latest_purchase: Option<LatestPurchase>,
}

#[derive(Clone, Debug, Deserialize)]
struct LatestPurchase {
    #[serde(default)]
    product_id: String,
    #[serde(default)]
    store: String,
    #[serde(default)]
    purchased_at: f64,
    #[serde(default)]
    environment: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Summary {
    #[serde(default)]
    customers: i64,
    #[serde(default)]
    trialing_subscribers: i64,
    #[serde(default)]
    paid_subscribers: i64,
    #[serde(default)]
    total_revenue_in_usd: f64,
    #[serde(default)]
    is_counting: bool,
    #[serde(default)]
    counted_at: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
struct CustomerList {
    #[serde(default)]
    items: Vec<Row>,
    #[serde(default)]
    next_page: Option<String>,
    #[serde(default)]
    summary: Option<Summary>,
}

#[derive(Clone, Debug, Deserialize)]
struct ExactCustomer {
    #[serde(default)]
    id: String,
}

#[derive(Clone, Debug, Deserialize)]
struct ExactList {
    #[serde(default)]
    items: Vec<ExactCustomer>,
}

/// A condition of an audience (`Condition` in `components/conditions.tsx`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    #[serde(default)]
    field: String,
    #[serde(default)]
    operator: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleGroup {
    #[serde(default)]
    conditions: Vec<Condition>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    #[serde(default)]
    groups: Vec<RuleGroup>,
}

#[derive(Clone, Debug, Deserialize)]
struct Audience {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    rules: Rules,
}

#[derive(Clone, Debug, Deserialize)]
struct AudienceList {
    #[serde(default)]
    items: Vec<Audience>,
}

#[derive(Clone, Debug, Deserialize)]
struct SuggestionItem {
    #[serde(default)]
    field: String,
    #[serde(default)]
    options: Vec<SuggestionOption>,
}

#[derive(Clone, Debug, Deserialize)]
struct SuggestionOption {
    #[serde(default)]
    id: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Suggestions {
    #[serde(default)]
    items: Vec<SuggestionItem>,
}

const FIELDS: &[(&str, &str, &str)] = &[
    ("country", "Country", "Two-letter code, e.g. US"),
    ("platform", "Platform", "ios, android, web"),
    ("customerId", "App user ID", ""),
    ("appVersion", "App version", "e.g. 2.4.0"),
    ("sdkVersion", "SDK version", ""),
    ("locale", "Locale", "e.g. en_US"),
    (
        "status",
        "Subscription status",
        "active, trialing, expired, never",
    ),
    (
        "activeEntitlements",
        "Active entitlements",
        "Lookup key, e.g. pro",
    ),
    (
        "hasActiveEntitlement",
        "Has an active entitlement",
        "true or false",
    ),
    ("totalSpent", "Total spent (USD)", ""),
    (
        "firstSeenAt",
        "First seen",
        "within: 7d; before/after: a date",
    ),
    (
        "lastSeenAt",
        "Last seen",
        "within: 7d; before/after: a date",
    ),
    (
        "firstPurchaseAt",
        "First purchase",
        "within: 7d; before/after: a date",
    ),
    (
        "lastRenewalAt",
        "Last renewal",
        "within: 24h; before/after: a date",
    ),
    ("latestProduct", "Latest product", "Store product id"),
    (
        "latestStore",
        "Latest store",
        "app_store, play_store, stripe …",
    ),
    ("isCurrentlyTrialing", "In a trial", "true or false"),
    (
        "hasMadeSandboxPurchase",
        "Made a sandbox purchase",
        "true or false",
    ),
    (
        "hasMadeNonSubscriptionPurchase",
        "Made a one-time purchase",
        "true or false",
    ),
    ("email", "Email", ""),
    ("mediaSource", "Media source", "e.g. Apple Search Ads"),
    ("campaign", "Campaign", ""),
    ("adGroup", "Ad group", ""),
    ("keyword", "Keyword", ""),
    ("ad", "Ad", ""),
    ("creative", "Creative", ""),
];

const SUGGESTED_FIELDS: &str = "mediaSource,campaign,adGroup,keyword,ad,creative";

const OPS: &[(&str, &str)] = &[
    ("is", "is"),
    ("isNot", "is not"),
    ("isAnyOf", "is any of"),
    ("isNotAnyOf", "is none of"),
    ("contains", "contains"),
    ("greaterThan", "greater than"),
    ("lessThan", "less than"),
    ("within", "within the last"),
    ("before", "before"),
    ("after", "after"),
    ("isEmpty", "is empty"),
    ("isNotEmpty", "is set"),
];

const NO_VALUE: [&str; 2] = ["isEmpty", "isNotEmpty"];

fn field_label(field: &str) -> String {
    if let Some(name) = field.strip_prefix("customAttribute:") {
        return format!("Attribute {name}");
    }
    FIELDS
        .iter()
        .find(|(value, _, _)| *value == field)
        .map(|(_, label, _)| (*label).to_string())
        .unwrap_or_else(|| field.to_string())
}

fn op_label(operator: &str) -> String {
    OPS.iter()
        .find(|(value, _)| *value == operator)
        .map(|(_, label)| (*label).to_string())
        .unwrap_or_else(|| operator.to_string())
}

pub fn describe_rules(rules: &Rules) -> String {
    let groups = rules
        .groups
        .iter()
        .filter(|group| !group.conditions.is_empty())
        .map(|group| {
            group
                .conditions
                .iter()
                .map(|condition| {
                    let value = condition.value.clone().unwrap_or_default();
                    format!(
                        "{} {}{}",
                        field_label(&condition.field),
                        op_label(&condition.operator),
                        if value.is_empty() {
                            String::new()
                        } else {
                            format!(" {value}")
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join(" and ")
        })
        .collect::<Vec<_>>()
        .join(" — or — ");
    if groups.is_empty() {
        "Everyone".to_string()
    } else {
        groups
    }
}

pub fn to_rules(groups: &[Vec<Condition>]) -> Rules {
    Rules {
        groups: groups
            .iter()
            .filter(|group| !group.is_empty())
            .map(|group| RuleGroup {
                conditions: group
                    .iter()
                    .map(|condition| Condition {
                        field: condition.field.clone(),
                        operator: condition.operator.clone(),
                        value: if NO_VALUE.contains(&condition.operator.as_str()) {
                            None
                        } else {
                            Some(condition.value.clone().unwrap_or_default())
                        },
                    })
                    .collect(),
            })
            .collect(),
    }
}

pub fn from_rules(rules: &Rules) -> Vec<Vec<Condition>> {
    rules
        .groups
        .iter()
        .map(|group| group.conditions.clone())
        .collect()
}

pub fn incomplete(groups: &[Vec<Condition>]) -> bool {
    groups.iter().any(|group| {
        group.iter().any(|condition| {
            condition.field == "customAttribute:"
                || (!NO_VALUE.contains(&condition.operator.as_str())
                    && condition
                        .value
                        .clone()
                        .unwrap_or_default()
                        .trim()
                        .is_empty())
        })
    })
}

pub fn blank_condition() -> Condition {
    Condition {
        field: "country".to_string(),
        operator: "is".to_string(),
        value: Some(String::new()),
    }
}

fn status_of(status: &str) -> (&'static str, &'static str) {
    match status {
        "active" => ("Active", "up"),
        "trialing" => ("Trial", "info"),
        "grace_period" => ("Grace period", "down"),
        "billing_issue" => ("Billing issue", "down"),
        "expired" => ("Expired", "muted"),
        _ => ("None", "muted"),
    }
}

fn is_anonymous(id: &str) -> bool {
    id.starts_with("$RCAnonymousID:")
}

fn local_storage(key: &str) -> Option<String> {
    web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(key).ok().flatten())
}

fn set_local_storage(key: &str, value: Option<&str>) {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    {
        match value {
            Some(value) => {
                let _ = storage.set_item(key, value);
            }
            None => {
                let _ = storage.remove_item(key);
            }
        }
    }
}

/// `/projects/:id/customers`; the project id comes from the route.
#[component]
pub fn CustomersPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Customers project_id=id /> }
        }}
    }
}

#[component]
fn Customers(project_id: String) -> impl IntoView {
    let query = use_query_map();
    let navigate = use_navigate();
    let goto = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            navigate(&path, NavigateOptions::default());
        }
    });

    let project = Signal::derive({
        let project_id = project_id.clone();
        move || project_id.clone()
    });
    let list = Signal::derive(move || {
        query
            .with(|q| q.get("list"))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "all".to_string())
    });
    let search = Signal::derive(move || {
        query
            .with(|q| q.get("q"))
            .map(|value| value.trim().to_string())
            .unwrap_or_default()
    });
    let after = Signal::derive(move || query.with(|q| q.get("after")));
    let sort_key = Signal::derive(move || {
        query
            .with(|q| q.get("sort"))
            .filter(|value| SORTABLE.contains(&value.as_str()))
    });
    let direction = Signal::derive(move || {
        query.with(|q| {
            if q.get("direction").as_deref() == Some("desc") {
                "desc".to_string()
            } else {
                "asc".to_string()
            }
        })
    });
    let sandbox = Signal::derive(move || list.get() == "sandbox");
    let shown = Signal::derive(move || match sort_key.get() {
        Some(key) => (key, direction.get()),
        None => (DEFAULT_SORT.0.to_string(), DEFAULT_SORT.1.to_string()),
    });

    // URL changes, like React's setParams: keep the known parameters, patch, drop the page cursor.
    let go = move |patch: &[(&str, Option<String>)]| {
        let mut pairs: Vec<(String, String)> = Vec::new();
        query.with_untracked(|q| {
            for key in ["list", "q", "sort", "direction", "after", "filter"] {
                if let Some(value) = q.get(key) {
                    pairs.push((key.to_string(), value));
                }
            }
        });
        for (key, value) in patch {
            pairs.retain(|(existing, _)| existing != key);
            if let Some(value) = value {
                if !value.is_empty() {
                    pairs.push(((*key).to_string(), value.clone()));
                }
            }
        }
        let mut url = format!("/projects/{}/customers", project.get_untracked());
        if !pairs.is_empty() {
            url.push('?');
            url.push_str(
                &pairs
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "{}={}",
                            encode_uri_component(key),
                            encode_uri_component(value)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        goto.set(Some(url));
    };

    let initial_filter = query
        .get_untracked()
        .get("filter")
        .and_then(|raw| serde_json::from_str::<Rules>(&raw).ok())
        .filter(|rules| !rules.groups.is_empty());
    let applied = RwSignal::new(initial_filter.clone().unwrap_or_default());
    let groups = RwSignal::new(initial_filter.as_ref().map(from_rules).unwrap_or_default());
    let filter_open = RwSignal::new(query.get_untracked().get("filter").is_some());
    let filter_error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let draft = RwSignal::new(search.get_untracked());
    let hide_ids = RwSignal::new(local_storage(HIDE_KEY).as_deref() == Some("1"));
    let exporting = RwSignal::new(false);
    let export_error = RwSignal::new(None::<String>);
    let trail = RwSignal::new(Vec::<Option<String>>::new());
    let audiences_reload = RwSignal::new(0_u32);

    // The box follows the URL when the search changes elsewhere, but not the typing itself (the URL
    // only changes on submit).
    Effect::new(move |_| draft.set(search.get()));

    let suggestions = RwSignal::new(std::collections::HashMap::<String, Vec<String>>::new());
    Effect::new(move |_| {
        let path = format!(
            "/v2/projects/{}/audiences/filter_options",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) =
                api::get_query::<Suggestions>(&path, &[("fields", SUGGESTED_FIELDS)]).await
            {
                suggestions.set(
                    answer
                        .items
                        .into_iter()
                        .map(|item| {
                            (
                                item.field,
                                item.options.into_iter().map(|option| option.id).collect(),
                            )
                        })
                        .collect(),
                );
            }
        });
    });

    let audiences = RwSignal::new(Vec::<Audience>::new());
    Effect::new(move |_| {
        let sandbox = sandbox.get();
        let _ = audiences_reload.get();
        let path = format!("/v2/projects/{}/audiences", project.get_untracked());
        spawn_local(async move {
            let query: Vec<(&str, &str)> = if sandbox {
                vec![("environment", "sandbox")]
            } else {
                Vec::new()
            };
            if let Ok(answer) = api::get_query::<AudienceList>(&path, &query).await {
                audiences.set(answer.items);
            }
        });
    });

    let data = RwSignal::new(None::<CustomerList>);
    let error = RwSignal::new(None::<ApiError>);
    let exact = RwSignal::new(None::<ExactCustomer>);
    let reload = RwSignal::new(0_u32);

    Effect::new(move |_| {
        let _ = reload.get();
        let list_value = list.get();
        let search_value = search.get();
        let after_value = after.get();
        let (sort, sort_direction) = shown.get();
        let applied_value = applied.get();
        let project_value = project.get_untracked();
        let sandbox_value = list_value == "sandbox";

        let mut params: Vec<(String, String)> = vec![("list".to_string(), list_value)];
        if sandbox_value {
            params.push(("environment".to_string(), "sandbox".to_string()));
        }
        if !applied_value.groups.is_empty() {
            if let Ok(rules) = serde_json::to_string(&applied_value) {
                params.push(("rules".to_string(), rules));
            }
        }
        if !search_value.is_empty() {
            params.push(("search".to_string(), search_value.clone()));
        }
        if sort_key.get().is_some() {
            params.push(("sort".to_string(), sort));
            params.push(("direction".to_string(), sort_direction));
        }
        params.push(("limit".to_string(), LIMIT.to_string()));
        if let Some(cursor) = after_value.clone() {
            params.push(("starting_after".to_string(), cursor));
        }

        data.set(None);
        error.set(None);
        exact.set(None);

        let path = format!("/v2/projects/{project_value}/customer_lists");
        spawn_local(async move {
            let pairs: Vec<(&str, &str)> = params
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            match api::get_query::<CustomerList>(&path, &pairs).await {
                Ok(answer) => {
                    let empty = answer.items.is_empty();
                    data.set(Some(answer));
                    if empty && !search_value.is_empty() && after_value.is_none() {
                        let exact_path = format!("/v2/projects/{project_value}/customers");
                        let params = [("search", search_value.as_str()), ("limit", "1")];
                        if let Ok(found) = api::get_query::<ExactList>(&exact_path, &params).await {
                            exact.set(found.items.into_iter().next());
                        }
                    }
                }
                Err(failure) => error.set(Some(failure)),
            }
        });
    });

    let toggle_hide = move |_| {
        let next = !hide_ids.get_untracked();
        hide_ids.set(next);
        set_local_storage(HIDE_KEY, next.then_some("1"));
    };

    let search_submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let text = draft.get_untracked().trim().to_string();
        go(&[("q", (!text.is_empty()).then_some(text))]);
    };
    let clear_search = move |_| go(&[("q", None)]);

    let sort_by = move |key: &'static str| {
        let first = if ["id", "subscription_status", "auto_renewal_status"].contains(&key) {
            "asc"
        } else {
            "desc"
        };
        let (current_key, current_direction) = shown.get_untracked();
        let next = if current_key == key {
            if current_direction == "asc" {
                "desc".to_string()
            } else {
                "asc".to_string()
            }
        } else {
            first.to_string()
        };
        if key == DEFAULT_SORT.0 && next == DEFAULT_SORT.1 {
            go(&[("sort", None), ("direction", None)]);
        } else {
            go(&[("sort", Some(key.to_string())), ("direction", Some(next))]);
        }
    };

    let toggle_filter = move |_| filter_open.update(|open| *open = !*open);
    let apply_filter = move |_| {
        let current = groups.get_untracked();
        if incomplete(&current) {
            filter_error.set(Some(
                "Fill in every condition's value, or remove the condition.".to_string(),
            ));
            return;
        }
        filter_error.set(None);
        applied.set(to_rules(&current));
        go(&[("after", None)]);
    };
    let clear_filter = move |_| {
        groups.set(Vec::new());
        applied.set(Rules::default());
        filter_error.set(None);
    };
    let new_audience = move |_| {
        filter_open.set(true);
        if groups.get_untracked().is_empty() {
            groups.set(vec![vec![blank_condition()]]);
        }
    };

    let export_csv = move |_| {
        if exporting.get_untracked() {
            return;
        }
        exporting.set(true);
        export_error.set(None);
        let url = format!(
            "/v2/projects/{}/customer_lists/export",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Err(message) = download_export(&url).await {
                export_error.set(Some(message));
            }
            exporting.set(false);
        });
    };

    let list_name = move || {
        built_in()
            .iter()
            .find(|(id, _, _)| *id == list.get())
            .map(|(_, label, _)| (*label).to_string())
            .unwrap_or_else(|| {
                audiences
                    .get()
                    .into_iter()
                    .find(|audience| audience.id == list.get())
                    .map(|audience| audience.name)
                    .unwrap_or_else(|| "Audience".to_string())
            })
    };

    let project_for_shell = project_id.clone();
    let pid = project_id.clone();

    view! {
        <Shell title="Customers" project_id=project_for_shell>
            <div class="page">
                <PageHead
                    title="Customers"
                    sub="Everyone who has opened your app with the SDK, most recently seen first. Click a column to sort by it. Pick a list, filter it, save it as an audience or export it."
                />
                <div class="integ cust">
                    <nav class="rail" aria-label="Customer lists">
                        {built_in()
                            .iter()
                            .map(|(id, label, _)| {
                                let id = *id;
                                let label = *label;
                                view! {
                                    <button type="button" aria-pressed=move || (list.get() == id).to_string() on:click=move |_| {
                                        go(&[("list", (id != "all").then(|| id.to_string())), ("after", None)]);
                                    }>{label}</button>
                                }
                            })
                            .collect_view()}
                        <span class="label">"Audiences"</span>
                        {move || {
                            audiences
                                .get()
                                .into_iter()
                                .map(|audience| {
                                    let id = audience.id.clone();
                                    let name = audience.name.clone();
                                    let title = describe_rules(&audience.rules);
                                    let pressed = id.clone();
                                    let select = id.clone();
                                    view! {
                                        <button
                                            type="button"
                                            aria-pressed=move || (list.get() == pressed).to_string()
                                            title=title
                                            on:click=move |_| {
                                                let chosen = select.clone();
                                                go(&[("list", Some(chosen)), ("after", None)]);
                                            }
                                        >
                                            <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">{name}</span>
                                        </button>
                                    }
                                })
                                .collect_view()
                        }}
                        <button type="button" class="rail-new" on:click=new_audience>
                            <Icon name="plus" />
                            "New audience"
                        </button>
                    </nav>

                    <div class="stack" style="min-width:0">
                        <section class="kpis" aria-label=move || format!("{} summary", list_name())>
                            {move || {
                                let summary = data.get().and_then(|answer| answer.summary);
                                let counting = summary.as_ref().map(|summary| summary.is_counting).unwrap_or(false);
                                let cards = [
                                    ("Customers", summary.as_ref().map(|summary| fmt::int(summary.customers as f64))),
                                    ("Trialing subscribers", summary.as_ref().map(|summary| fmt::int(summary.trialing_subscribers as f64))),
                                    ("Paid subscribers", summary.as_ref().map(|summary| fmt::int(summary.paid_subscribers as f64))),
                                    ("Total revenue", summary.as_ref().map(|summary| fmt::usd(summary.total_revenue_in_usd))),
                                ];
                                cards
                                    .into_iter()
                                    .map(|(label, value)| {
                                        view! {
                                            <div class="kpi" data-kpi=label>
                                                <div class="lab">{label}</div>
                                                {match value {
                                                    None => view! { <span class="sk num"></span> }.into_any(),
                                                    Some(_value) if counting => {
                                                        view! { <div class="v subtle" style="font-size:20px;line-height:36px">"Counting…"</div> }.into_any()
                                                    }
                                                    Some(value) => {
                                                        view! { <div class="v" style="font-size:28px;line-height:36px">{value}</div> }.into_any()
                                                    }
                                                }}
                                            </div>
                                        }
                                    })
                                    .collect_view()
                            }}
                        </section>
                        {move || {
                            data.get()
                                .and_then(|answer| answer.summary)
                                .and_then(|summary| fmt::count_note(summary.is_counting, summary.counted_at, fmt::now_ms()))
                                .map(|note| view! {
                                    <p class="subtle" style="margin:-8px 0 0;font-size:12px" data-testid="count-note">{note}</p>
                                })
                        }}

                        <div class="filterbar">
                            <form role="search" on:submit=search_submit>
                                <label class="isearch">
                                    <Icon name="search" />
                                    <span class="sr">"Search customers"</span>
                                    <input
                                        placeholder="App user ID, email or store transaction ID"
                                        prop:value=move || draft.get()
                                        on:input=move |event| draft.set(event_target_value(&event))
                                    />
                                </label>
                                <button type="submit" class="btn btn-dark">"Search"</button>
                                {move || (!search.get().is_empty()).then(|| view! {
                                    <button type="button" class="btn btn-ghost" on:click=clear_search>"Clear"</button>
                                })}
                            </form>
                            <button type="button" class="btn btn-line" aria-expanded=move || filter_open.get().to_string() aria-controls="cust-filter" on:click=toggle_filter>
                                <Icon name="funnels" />
                                "Filter"
                                {move || {
                                    let count = applied.get().groups.iter().map(|group| group.conditions.len()).sum::<usize>();
                                    (count > 0).then(|| view! {
                                        <span class="soon" style="margin-left:0" aria-hidden="true" data-testid="filter-count">{count}</span>
                                    })
                                }}
                            </button>
                            <button type="button" class="btn btn-line" on:click=move |_| saving.set(true)>"Save audience"</button>
                            <button type="button" class="btn btn-line" disabled=move || exporting.get() on:click=export_csv>
                                <Icon name="docs" />
                                {move || if exporting.get() { "Exporting…" } else { "Export all" }}
                            </button>
                        </div>
                        {move || export_error.get().map(|message| view! {
                            <div class="banner err" role="alert">{message}</div>
                        })}

                        {move || filter_open.get().then(|| view! {
                            <div id="cust-filter" class="panel pb filter-panel stack tight">
                                <ConditionBuilder groups=groups suggestions=suggestions empty_text="No conditions yet. Add one to narrow the list." />
                                {move || filter_error.get().map(|message| view! {
                                    <div class="banner err" role="alert">{message}</div>
                                })}
                                <div class="hrow">
                                    <button type="button" class="btn btn-dark" on:click=apply_filter>"Apply filter"</button>
                                    {move || {
                                        let has = !groups.get().is_empty() || !applied.get().groups.is_empty();
                                        has.then(|| view! {
                                            <button type="button" class="btn btn-ghost" on:click=clear_filter>"Clear filter"</button>
                                        })
                                    }}
                                    {move || {
                                        (!applied.get().groups.is_empty()).then(|| {
                                            let description = describe_rules(&applied.get());
                                            view! { <span class="subtle" style="font-size:12px">"Showing: " {description}</span> }
                                        })
                                    }}
                                </div>
                            </div>
                        })}

                        {move || {
                            if error.get().is_some_and(|failure| failure.status == 404) {
                                return view! {
                                    <EmptyState
                                        title="This audience no longer exists"
                                        text="It may have been deleted in Targeting."
                                        action=view! {
                                            <button type="button" class="btn btn-line" on:click=move |_| go(&[("list", None)])>"Show all customers"</button>
                                        }.into_any()
                                    />
                                }.into_any();
                            }
                            if let Some(failure) = error.get() {
                                let message = failure.message;
                                return view! {
                                    <div class="banner err" role="alert" style="align-items:center">
                                        <span style="flex:1">"Could not load customers: " {message}</span>
                                        <button type="button" class="btn btn-line" on:click=move |_| reload.update(|n| *n += 1)>"Retry"</button>
                                    </div>
                                }.into_any();
                            }
                            let Some(answer) = data.get() else {
                                return view! {
                                    <div class="panel" aria-busy="true">
                                        <div class="pb" style="display:grid;gap:18px">
                                            {(0..6)
                                                .map(|index| view! {
                                                    <span class="sk line" style=format!("width:{}%", 95 - index * 7)></span>
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>
                                }.into_any();
                            };
                            let project_id_value = project.get_untracked();
                            let items = answer.items;
                            if items.is_empty() {
                                let list_value = list.get();
                                let search_value = search.get();
                                let after_value = after.get();
                                let rules = applied.get();
                                if !search_value.is_empty() {
                                    if let Some(customer) = exact.get() {
                                        let hidden = hide_ids.get();
                                        let id = customer.id.clone();
                                        let detail_url = format!("/projects/{project_id_value}/customers/{}", encode_uri_component(&id));
                                        let action = if hidden {
                                            let detail_url = detail_url.clone();
                                            view! {
                                                <button type="button" class="btn btn-dark" on:click=move |_| goto.set(Some(detail_url.clone()))>"Open customer"</button>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <a class="btn btn-dark" href=format!("/projects/{project_id_value}/customers/{}", encode_uri_component(&id))>"Open customer"</a>
                                            }.into_any()
                                        };
                                        let title = if hidden { format!("\"{search_value}\" belongs to a customer") } else { format!("\"{search_value}\" belongs to {id}") };
                                        return view! {
                                            <EmptyState
                                                title=title
                                                text="This customer is not in the current list, but the search matches their app user ID, an alias, their email or a whole store transaction ID."
                                                action=action
                                            />
                                        }.into_any();
                                    }
                                    return view! {
                                        <EmptyState
                                            title=format!("No customer matches \"{search_value}\"")
                                            text="Search matches part of an app user ID or an email saved as $email, or a whole store transaction ID."
                                            action=view! {
                                                <button type="button" class="btn btn-line" on:click=clear_search>"Clear search"</button>
                                            }.into_any()
                                        />
                                    }.into_any();
                                }
                                if after_value.is_some() {
                                    return view! {
                                        <EmptyState
                                            title="No more customers"
                                            text="You reached the end of the list."
                                            action=view! {
                                                <button type="button" class="btn btn-line" on:click=move |_| go(&[("after", None)])>"Back to the first page"</button>
                                            }.into_any()
                                        />
                                    }.into_any();
                                }
                                if !rules.groups.is_empty() || list_value != "all" {
                                    let text = if !rules.groups.is_empty() {
                                        "No customer matches the filter. Change or clear it."
                                    } else if list_value == "active" || list_value == "expired" || list_value == "non_subscription" {
                                        "This list counts production purchases only. Test Store and other sandbox buyers are in the Sandbox list."
                                    } else {
                                        "No customer matches this list yet."
                                    };
                                    return view! { <EmptyState title="Nobody in this list" text=text /> }.into_any();
                                }
                                return view! {
                                    <EmptyState
                                        title="No customers yet"
                                        text="A customer appears the first time your app calls FullRevenue through the SDK, or when you make a test purchase from the Overview."
                                        action=view! {
                                            <a class="btn btn-dark" href=format!("/projects/{project_id_value}/overview")>"Open the setup checklist"</a>
                                        }.into_any()
                                    />
                                }.into_any();
                            }
                            let now = fmt::now_ms();
                            let project = project.get_untracked();
                            let (sort, sort_direction) = shown.get();
                            let sort_state = (sort.clone(), sort_direction.clone());
                            let header = |label: &'static str, key: &'static str, class: &'static str, extra: Option<AnyView>| -> AnyView {
                                let is_sorted = sort_state.0 == key;
                                let ascending = sort_state.1 == "asc";
                                let arrow = if is_sorted && !ascending { "down" } else { "up" };
                                let sort_class = if is_sorted { "th-sort on" } else { "th-sort" };
                                let aria = if is_sorted {
                                    Some(if ascending { "ascending" } else { "descending" })
                                } else {
                                    None
                                };
                                let title = format!("Sort by {}", label.to_lowercase());
                                let th_class = class.to_string();
                                let body = view! {
                                    <th class=th_class aria-sort=aria>
                                        <span class="th-in">
                                            <button type="button" class=sort_class title=title on:click=move |_| sort_by(key)>
                                                {label}
                                                <Icon name=arrow class="i th-arrow" />
                                            </button>
                                            {extra}
                                        </span>
                                    </th>
                                };
                                body.into_any()
                            };
                            let eye = view! {
                                <button
                                    type="button"
                                    class="th-toggle"
                                    aria-pressed=move || hide_ids.get().to_string()
                                    on:click=toggle_hide
                                    title="Hide app user IDs"
                                    aria-label="Hide app user IDs"
                                >
                                    {move || {
                                        if hide_ids.get() {
                                            view! { <Icon name="eyeoff" /> }.into_any()
                                        } else {
                                            view! { <Icon name="eye" /> }.into_any()
                                        }
                                    }}
                                </button>
                            }.into_any();
                            let rows = items
                                .into_iter()
                                .map(|row| {
                                    let id = row.id.clone();
                                    let anon = is_anonymous(&id);
                                    let shown_id = if anon { fmt::short_id(&id) } else { id.clone() };
                                    let href = format!("/projects/{project}/customers/{}", encode_uri_component(&id));
                                    let title = id.clone();
                                    let email = row.email.clone();
                                    let (status_label, status_tone) = status_of(&row.subscription_status);
                                    let auto = row.auto_renewal_status.clone();
                                    let first = row.first_seen_at;
                                    let last = row.last_seen_at;
                                    let spent = fmt::usd(row.spent_in_usd);
                                    let latest = row.latest_purchase.clone();
                                    let detail_url = format!("/projects/{project}/customers/{}", encode_uri_component(&id));
                                    let open_url = detail_url.clone();
                                    let open = move |_| goto.set(Some(open_url.clone()));
                                    let open_key_url = detail_url.clone();
                                    let open_key = move |event: web_sys::KeyboardEvent| {
                                        if event.key() == "Enter" && event.target() == event.current_target() {
                                            goto.set(Some(open_key_url.clone()));
                                        }
                                    };
                                    let _ = (&anon, &email);
                                    view! {
                                        <tr class="row" tabindex="0" on:click=open on:keydown=open_key>
                                            <td>
                                                {move || {
                                                    let url = href.clone();
                                                    if hide_ids.get() {
                                                        view! {
                                                            <span class="idcell" style="max-width:220px">
                                                                <button type="button" class="masked" aria-label="Open customer (ID hidden)" on:click=move |_| goto.set(Some(url.clone()))>"••••••••••"</button>
                                                            </span>
                                                        }
                                                        .into_any()
                                                    } else {
                                                        view! {
                                                            <span class="idcell" style="max-width:220px;flex-direction:column;align-items:flex-start">
                                                                <span class="hrow" style="flex-wrap:nowrap;max-width:100%">
                                                                    <a
                                                                        href=href.clone()
                                                                        title=title.clone()
                                                                        class="mono"
                                                                        style="font-size:12px;overflow:hidden;text-overflow:ellipsis"
                                                                        on:click=move |event| event.stop_propagation()
                                                                    >{shown_id.clone()}</a>
                                                                    {anon.then(|| view! {
                                                                        <span class="soon" title="Anonymous ID created by the SDK before log in">"ANON"</span>
                                                                    })}
                                                                </span>
                                                                {row.email.clone().map(|email| view! {
                                                                    <span class="cellsub" style="max-width:100%;overflow:hidden;text-overflow:ellipsis">{email}</span>
                                                                })}
                                                            </span>
                                                        }
                                                        .into_any()
                                                    }
                                                }}
                                            </td>
                                            <td class="w2">
                                                <span class=format!("tag {status_tone}")>{status_label}</span>
                                                {auto.clone().map(|auto| view! {
                                                    <span class="cellsub c-narrow">
                                                        "Auto-renewal " {auto}
                                                    </span>
                                                })}
                                            </td>
                                            <td class="c-wide">
                                                {match auto.as_deref() {
                                                    Some("on") => view! { "On" }.into_any(),
                                                    Some("off") => view! { <span class="down">"Off"</span> }.into_any(),
                                                    _ => view! { <span class="subtle">"—"</span> }.into_any(),
                                                }}
                                            </td>
                                            <td class="c-wide">
                                                <span class="subtle" title=fmt::date_time(first)>{fmt::date(first)}</span>
                                            </td>
                                            <td class="w2">
                                                <span class="subtle" title=fmt::date_time(last)>{fmt::relative(last, now)}</span>
                                                <span class="cellsub c-narrow" title=fmt::date_time(first)>"First " {fmt::date(first)}</span>
                                            </td>
                                            <td class="amt">{spent}</td>
                                            <td class="w2">
                                                {match latest {
                                                    Some(purchase) => {
                                                        let sandbox = purchase.environment == "sandbox";
                                                        view! {
                                                            <span>
                                                                <span class="mono" style="font-size:12px">{purchase.product_id}</span>
                                                                <span class="cellsub">
                                                                    {fmt::relative(purchase.purchased_at, now)} " · " {fmt::store_label(&purchase.store)}
                                                                    {sandbox.then(|| view! { <span class="sbx" style="margin-left:4px">"Sandbox"</span> })}
                                                                </span>
                                                            </span>
                                                        }
                                                        .into_any()
                                                    }
                                                    None => view! { <span class="subtle">"—"</span> }.into_any(),
                                                }}
                                            </td>
                                        </tr>
                                    }
                                })
                                .collect_view();
                            view! {
                                <div aria-busy="false">
                                    <div class="panel tbl">
                                        <table>
                                            <thead>
                                                <tr>
                                                    {header("Customer", "id", "", Some(eye))}
                                                    {header("Subscription status", "subscription_status", "w2", None)}
                                                    {header("Auto-renewal", "auto_renewal_status", "c-wide", None)}
                                                    {header("First seen", "first_seen_at", "c-wide", None)}
                                                    {header("Last seen", "last_seen_at", "w2", None)}
                                                    {header("Spent", "spent_in_usd", "amt", None)}
                                                    <th class="w2">"Latest purchase"</th>
                                                </tr>
                                            </thead>
                                            <tbody>{rows}</tbody>
                                        </table>
                                    </div>
                                </div>
                            }
                            .into_any()
                        }}

                        {move || {
                            let page = trail.get().len() + 1;
                            let next = data.get().and_then(|answer| answer.next_page).and_then(|url| starting_after(&url));
                            let visible = data.get().map(|answer| !answer.items.is_empty()).unwrap_or(false) && (page > 1 || next.is_some());
                            visible.then(|| view! {
                                <nav class="pager" aria-label="Pages">
                                    <button
                                        type="button"
                                        class="btn btn-line"
                                        disabled=move || after.get().is_none()
                                        on:click=move |_| {
                                            let back = trail.get_untracked().last().cloned().flatten();
                                            trail.update(|items| { items.pop(); });
                                            go(&[("after", back)]);
                                        }
                                    >"← Previous"</button>
                                    <span class="subtle mono" style="font-size:12px" aria-live="polite">
                                        {if after.get().is_some() && trail.get().is_empty() { String::new() } else { format!("Page {page}") }}
                                    </span>
                                    <button
                                        type="button"
                                        class="btn btn-line"
                                        disabled=next.is_none()
                                        on:click=move |_| {
                                            let current = after.get_untracked();
                                            let next = data.get().and_then(|answer| answer.next_page).and_then(|url| starting_after(&url));
                                            trail.update(|items| items.push(current));
                                            go(&[("after", next)]);
                                        }
                                    >"Next →"</button>
                                </nav>
                            })
                        }}
                    </div>
                </div>
            </div>
            {move || saving.get().then(|| view! {
                <SaveAudienceDialog
                    project_id=pid.clone()
                    rules=combined(&list.get(), audiences.get(), applied.get())
                    list_note=built_in().iter().find(|(id, _, _)| *id == list.get()).and_then(|(_, _, note)| note.map(str::to_string)).unwrap_or_default()
                    has_search=!search.get().is_empty()
                    on_close=Callback::new(move |_| saving.set(false))
                    on_saved=Callback::new(move |audience: Audience| {
                        saving.set(false);
                        groups.set(Vec::new());
                        applied.set(Rules::default());
                        filter_open.set(false);
                        audiences_reload.update(|n| *n += 1);
                        go(&[("list", Some(audience.id)), ("after", None)]);
                    })
                />
            })}
        </Shell>
    }
}

/// The built-in lists (`BUILT_IN` in `pages/Customers.tsx`): id, label and the note the Save
/// audience dialog shows.
fn built_in() -> Vec<(&'static str, &'static str, Option<&'static str>)> {
    vec![
        ("all", "All customers", None),
        (
            "active",
            "Active subscribers",
            Some("Subscription status is active or trialing (sandbox purchases count too)"),
        ),
        ("sandbox", "Sandbox", None),
        ("non_subscription", "Non-subscription", None),
        ("expired", "Expired", None),
    ]
}

/// The current list's rules combined with the filter: `(A1 or A2) and (F1 or F2)`.
fn combined(list: &str, audiences: Vec<Audience>, filter: Rules) -> Rules {
    let built_in_rules = match list {
        "active" => Some(Rules {
            groups: vec![RuleGroup {
                conditions: vec![Condition {
                    field: "status".into(),
                    operator: "isAnyOf".into(),
                    value: Some("active,trialing".into()),
                }],
            }],
        }),
        "sandbox" => Some(Rules {
            groups: vec![RuleGroup {
                conditions: vec![Condition {
                    field: "hasMadeSandboxPurchase".into(),
                    operator: "is".into(),
                    value: Some("true".into()),
                }],
            }],
        }),
        "non_subscription" => Some(Rules {
            groups: vec![RuleGroup {
                conditions: vec![Condition {
                    field: "hasMadeNonSubscriptionPurchase".into(),
                    operator: "is".into(),
                    value: Some("true".into()),
                }],
            }],
        }),
        "expired" => Some(Rules {
            groups: vec![RuleGroup {
                conditions: vec![Condition {
                    field: "status".into(),
                    operator: "is".into(),
                    value: Some("expired".into()),
                }],
            }],
        }),
        _ => None,
    };
    let base = built_in_rules.unwrap_or_else(|| {
        audiences
            .into_iter()
            .find(|audience| audience.id == list)
            .map(|audience| audience.rules)
            .unwrap_or_default()
    });
    let filter_groups = filter.groups;
    if base.groups.is_empty() {
        return Rules {
            groups: filter_groups,
        };
    }
    if filter_groups.is_empty() {
        return base;
    }
    Rules {
        groups: base
            .groups
            .iter()
            .flat_map(|base_group| {
                filter_groups.iter().map(move |filter_group| RuleGroup {
                    conditions: base_group
                        .conditions
                        .iter()
                        .chain(filter_group.conditions.iter())
                        .cloned()
                        .collect(),
                })
            })
            .collect(),
    }
}

fn starting_after(url: &str) -> Option<String> {
    let query = url.split_once('?').map(|(_, query)| query)?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "starting_after").then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                if let Ok(byte) = u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    out.push(byte);
                    index += 3;
                    continue;
                }
                out.push(b'%');
                index += 1;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// The condition builder (`ConditionBuilder` in `components/conditions.tsx`).
#[component]
pub fn ConditionBuilder(
    groups: RwSignal<Vec<Vec<Condition>>>,
    suggestions: RwSignal<std::collections::HashMap<String, Vec<String>>>,
    #[prop(optional, into)] empty_text: Option<String>,
) -> impl IntoView {
    let update_condition = move |group: usize,
                                 condition: usize,
                                 field: Option<String>,
                                 operator: Option<String>,
                                 value: Option<String>| {
        groups.update(|groups| {
            if let Some(row) = groups.get_mut(group) {
                if let Some(existing) = row.get_mut(condition) {
                    if let Some(field) = field {
                        existing.field = field;
                    }
                    if let Some(operator) = operator {
                        existing.operator = operator;
                    }
                    if let Some(value) = value {
                        existing.value = Some(value);
                    }
                }
            }
        });
    };
    view! {
        <div class="cond">
            {move || {
                groups.get().is_empty().then(|| {
                    empty_text.clone().map(|text| view! { <p class="cond-empty">{text}</p> })
                }).flatten()
            }}
            {move || {
                groups
                    .get()
                    .into_iter()
                    .enumerate()
                    .map(|(group_index, group)| {
                        let legend = if group_index == 0 { "Customers where all of these are true" } else { "Or where all of these are true" };
                        let conditions = group
                            .iter()
                            .enumerate()
                            .map(|(condition_index, condition)| {
                                let field = condition.field.clone();
                                let custom = field.starts_with("customAttribute:");
                                let select_field = if custom { "custom".to_string() } else { field.clone() };
                                let operator = condition.operator.clone();
                                let value = condition.value.clone().unwrap_or_default();
                                let hint = FIELDS
                                    .iter()
                                    .find(|(key, _, _)| *key == field)
                                    .map(|(_, _, hint)| *hint)
                                    .unwrap_or("value");
                                let list_id = format!("cond-sugg-{}", field.replace(|c: char| !c.is_alphanumeric(), "-"));
                                let has_suggestions = suggestions.get().get(&field).map(|values| !values.is_empty()).unwrap_or(false);
                                let field_options = FIELDS
                                    .iter()
                                    .map(|(key, label, _)| view! { <option value=*key>{*label}</option> })
                                    .collect_view();
                                let operator_options = OPS
                                    .iter()
                                    .map(|(key, label)| view! { <option value=*key>{*label}</option> })
                                    .collect_view();
                                let remove = move |_| {
                                    groups.update(|groups| {
                                        if let Some(row) = groups.get_mut(group_index) {
                                            row.remove(condition_index);
                                        }
                                        groups.retain(|row| !row.is_empty());
                                    });
                                };
                                view! {
                                    <div class="cond-r">
                                        <select
                                            aria-label=format!("Field {}.{}", group_index + 1, condition_index + 1)
                                            class="select"
                                            prop:value=select_field
                                            on:change=move |event| {
                                                let chosen = event_target_value(&event);
                                                let field = if chosen == "custom" { "customAttribute:" } else { chosen.as_str() };
                                                update_condition(group_index, condition_index, Some(field.to_string()), None, None);
                                            }
                                        >
                                            {custom.then(|| view! { <option value="customAttribute:">{field.clone()}</option> })}
                                            {field_options}
                                            <option value="custom">"Custom attribute…"</option>
                                        </select>
                                        {custom.then(|| view! {
                                            <input
                                                aria-label=format!("Attribute {}.{}", group_index + 1, condition_index + 1)
                                                class="input mono cond-key"
                                                placeholder="key"
                                                prop:value=field.trim_start_matches("customAttribute:").to_string()
                                                on:input=move |event| {
                                                    let key = event_target_value(&event);
                                                    update_condition(group_index, condition_index, Some(format!("customAttribute:{key}")), None, None);
                                                }
                                            />
                                        })}
                                        <select
                                            aria-label=format!("Operator {}.{}", group_index + 1, condition_index + 1)
                                            class="select"
                                            prop:value=operator.clone()
                                            on:change=move |event| {
                                                let chosen = event_target_value(&event);
                                                update_condition(group_index, condition_index, None, Some(chosen), None);
                                            }
                                        >
                                            {operator_options}
                                        </select>
                                        {(!NO_VALUE.contains(&operator.as_str())).then(|| {
                                            view! {
                                                <input
                                                    aria-label=format!("Value {}.{}", group_index + 1, condition_index + 1)
                                                    class="input cond-v"
                                                    placeholder=hint
                                                    prop:value=value.clone()
                                                    list=has_suggestions.then_some(list_id.clone())
                                                    on:input=move |event| {
                                                        let text = event_target_value(&event);
                                                        update_condition(group_index, condition_index, None, None, Some(text));
                                                    }
                                                />
                                            }
                                        })}
                                        <button type="button" class="ib" aria-label=format!("Remove condition {}.{}", group_index + 1, condition_index + 1) on:click=remove>
                                            <Icon name="trash" />
                                        </button>
                                    </div>
                                }
                            })
                            .collect_view();
                        let add_and = move |_| {
                            groups.update(|groups| {
                                if let Some(row) = groups.get_mut(group_index) {
                                    row.push(blank_condition());
                                }
                            });
                        };
                        view! {
                            <fieldset class="cond-g">
                                <legend>{legend}</legend>
                                {conditions}
                                <button type="button" class="btn btn-ghost" on:click=add_and>
                                    <Icon name="plus" />
                                    "And"
                                </button>
                            </fieldset>
                        }
                    })
                    .collect_view()
            }}
            {move || {
                suggestions
                    .get()
                    .into_iter()
                    .map(|(field, values)| {
                        let id = format!("cond-sugg-{}", field.replace(|c: char| !c.is_alphanumeric(), "-"));
                        view! {
                            <datalist id=id>
                                {values.into_iter().map(|value| view! { <option value=value></option> }).collect_view()}
                            </datalist>
                        }
                    })
                    .collect_view()
            }}
            <div>
                <button
                    type="button"
                    class="btn btn-line"
                    on:click=move |_| groups.update(|groups| groups.push(vec![blank_condition()]))
                >
                    <Icon name="plus" />
                    {move || if groups.get().is_empty() { "Add a condition" } else { "Or another group" }}
                </button>
            </div>
        </div>
    }
}

/// The Save audience dialog (`SaveAudienceDialog` in `pages/Customers.tsx`).
#[component]
fn SaveAudienceDialog(
    project_id: String,
    rules: Rules,
    #[prop(into)] list_note: String,
    has_search: bool,
    on_close: Callback<()>,
    on_saved: Callback<Audience>,
) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let too_many = rules.groups.len() > MAX_GROUPS;
    let group_count = rules.groups.len();
    let description = describe_rules(&rules);
    let submit = {
        let rules = rules.clone();
        let project_id = project_id.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if too_many || busy.get_untracked() {
                return;
            }
            let trimmed = name.get_untracked().trim().to_string();
            if trimmed.is_empty() {
                error.set(Some("Name the audience.".to_string()));
                return;
            }
            busy.set(true);
            error.set(None);
            let rules = rules.clone();
            let project_id = project_id.clone();
            spawn_local(async move {
                let path = format!("/v2/projects/{project_id}/audiences");
                match api::post::<Audience, _>(
                    &path,
                    &serde_json::json!({ "name": trimmed, "rules": rules }),
                )
                .await
                {
                    Ok(audience) => on_saved.run(audience),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let close = move |_| on_close.run(());
    view! {
        <Dialog
            title="Save audience"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="save-aud" class="btn btn-dark" disabled=move || busy.get() || too_many>
                        {move || if busy.get() { "Saving…" } else { "Save audience" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="save-aud" on:submit=submit novalidate=true class="stack tight">
                <Field label="Name" html_for="save-aud-name">
                    <input id="save-aud-name" class="input" autofocus=true placeholder="Lapsed in the US" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                </Field>
                <div>
                    <div class="label">"Conditions"</div>
                    <p style="margin:4px 0 0;font-size:13px">{description}</p>
                </div>
                {(!list_note.is_empty()).then(|| view! {
                    <p class="subtle" style="margin:0;font-size:12px">"The list is saved as a condition: " {list_note.clone()} "."</p>
                })}
                {has_search.then(|| view! {
                    <p class="subtle" style="margin:0;font-size:12px">"The search text is not part of the audience."</p>
                })}
                <p class="subtle" style="margin:0;font-size:12px">"Audiences also work in Targeting, Experiments and Win-back."</p>
                {too_many.then(|| view! {
                    <div class="banner err" role="alert">
                        "This list and filter combine into " {group_count} " groups of conditions; an audience holds at most " {MAX_GROUPS} ". Use fewer \"or\" groups."
                    </div>
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

/// Fetch the CSV and save it with the name the server chose.
pub(crate) async fn download_export(url: &str) -> Result<(), String> {
    let window =
        web_sys::window().ok_or_else(|| "The browser refused the download.".to_string())?;
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let response = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(|_| "The export could not be fetched.".to_string())?
        .dyn_into::<web_sys::Response>()
        .map_err(|_| "The export could not be read.".to_string())?;
    if !response.ok() {
        let status = response.status();
        let body = match response.text() {
            Ok(promise) => wasm_bindgen_futures::JsFuture::from(promise)
                .await
                .ok()
                .and_then(|value| value.as_string()),
            Err(_) => None,
        };
        let message = body
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(|message| message.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("Export failed ({status})"));
        return Err(message);
    }
    let disposition = response
        .headers()
        .get("content-disposition")
        .ok()
        .flatten()
        .unwrap_or_default();
    let name = disposition
        .split("filename=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("customers.csv")
        .to_string();
    let blob = match response.blob() {
        Ok(promise) => wasm_bindgen_futures::JsFuture::from(promise).await.ok(),
        Err(_) => None,
    }
    .and_then(|value| value.dyn_into::<web_sys::Blob>().ok())
    .ok_or_else(|| "The export could not be read.".to_string())?;
    let object_url = web_sys::Url::create_object_url_with_blob(&blob)
        .map_err(|_| "The export could not be saved.".to_string())?;
    let document = window
        .document()
        .ok_or_else(|| "The export could not be saved.".to_string())?;
    let anchor = document
        .create_element("a")
        .map_err(|_| "The export could not be saved.".to_string())?
        .dyn_into::<web_sys::HtmlAnchorElement>()
        .map_err(|_| "The export could not be saved.".to_string())?;
    anchor.set_href(&object_url);
    anchor.set_download(&name);
    if let Some(body) = document.body() {
        let _ = body.append_child(&anchor);
    }
    anchor.click();
    anchor.remove();
    let _ = web_sys::Url::revoke_object_url(&object_url);
    Ok(())
}
