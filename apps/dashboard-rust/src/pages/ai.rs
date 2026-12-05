//! FullRevenue AI (/projects/:id/ai[/:conversation_id]), ported from
//! `apps/dashboard/src/pages/ai/Assistant.tsx`, `ChatView.tsx` and `Composer.tsx`. The history rail,
//! welcome composer, conversation messages, Markdown answers and tool cards are read from the
//! existing `/v2/projects/:id/ai` API. Answers paint from the self-host SSE stream token by token,
//! Stop aborts it, Retry asks again, and approvals are sent back as an assistant message.

use leptos::html;
use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::pages::ai_lib::{
    describe_read, describe_write, greeting, tool_is_write, tool_status_label, tool_title, AiFile,
    AiMessage, AiStatus, ComposerSubmit, Conversation, ConversationDetail, ConversationList,
    FilePart, Mention, Mentions, MessagePart, StoreKitConfig, StoreKitFile, EXAMPLES,
};
use crate::pages::markdown::Markdown;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;

thread_local! {
    /// The message the empty page hands to the conversation it just created. Router state survives
    /// the navigation in React; a thread-local does here because the whole dashboard is one thread.
    static PENDING: std::cell::RefCell<Option<(String, ComposerSubmit)>> =
        const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// StoreKit cards that already asked the assistant to import, so a re-render keeps "Asked".
    static ASKED_STOREKIT: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn storekit_asked(url: &str) -> bool {
    ASKED_STOREKIT.with(|asked| asked.borrow().contains(url))
}

fn mark_storekit_asked(url: &str) {
    ASKED_STOREKIT.with(|asked| {
        asked.borrow_mut().insert(url.to_string());
    });
}

fn set_pending(conversation: String, message: ComposerSubmit) {
    PENDING.with(|pending| *pending.borrow_mut() = Some((conversation, message)));
}

/// Takes the handed-over message once, for the conversation it was meant for.
fn take_pending(conversation: &str) -> Option<ComposerSubmit> {
    PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        if pending.as_ref().is_some_and(|(id, _)| id == conversation) {
            pending.take().map(|(_, message)| message)
        } else {
            None
        }
    })
}

#[component]
pub fn AssistantPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let conversation = move || params.read().get("conversation_id").unwrap_or_default();
    view! {
        <Assistant
            project_id=Signal::derive(project)
            conversation_id=Signal::derive(conversation)
        />
    }
}

#[component]
fn Assistant(project_id: Signal<String>, conversation_id: Signal<String>) -> impl IntoView {
    let status = RwSignal::new(None::<AiStatus>);
    let status_error = RwSignal::new(false);
    let navigate = use_navigate();
    Effect::new(move |_| {
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::get::<AiStatus>(&format!("/v2/projects/{project}/ai")).await {
                Ok(answer) => status.set(Some(answer)),
                Err(_) => status_error.set(true),
            }
        });
    });
    let project_for_shell = project_id.get_untracked();
    let rail_reload = RwSignal::new(0_u32);
    let current = move || conversation_id.get();
    view! {
        <Shell
            title="FullRevenue AI"
            project_id=project_for_shell
            crumbs=view! { <b>"FullRevenue AI"</b> }.into_any()
        >
            <div class="ai-page fr-ai">
                {move || {
                    status
                        .get()
                        .filter(|status| status.available)
                        .map(|status| view! {
                            <HistoryRail project_id=project_id.get_untracked() current=current() status=status external_reload=rail_reload />
                        })
                }}
                <section class="ai-main">
                    {move || {
                        if status_error.get() {
                            return view! {
                                <div class="ai-off"><p class="banner err" role="alert">"FullRevenue AI could not be loaded."</p></div>
                            }.into_any();
                        }
                        let Some(status) = status.get() else {
                            return ().into_any();
                        };
                        if !status.available {
                            return view! { <Unavailable project_id=project_id.get_untracked() status=status /> }.into_any();
                        }
                        let current = conversation_id.get();
                        if current.is_empty() {
                            view! {
                                <Welcome
                                    project_id=project_id.get_untracked()
                                    status=status
                                    on_started=Callback::new({
                                        let navigate = navigate.clone();
                                        move |(id, message): (String, ComposerSubmit)| {
                                            let project = project_id.get_untracked();
                                            set_pending(id.clone(), message);
                                            rail_reload.update(|value| *value += 1);
                                            navigate(&format!("/projects/{project}/ai/{id}"), NavigateOptions::default());
                                        }
                                    })
                                />
                            }.into_any()
                        } else {
                            view! {
                                <ConversationView
                                    project_id=project_id.get_untracked()
                                    conversation_id=current
                                    status=status
                                    rail_reload=rail_reload
                                />
                            }.into_any()
                        }
                    }}
                </section>
            </div>
        </Shell>
    }
}

#[component]
fn Unavailable(project_id: String, status: AiStatus) -> impl IntoView {
    view! {
        <div class="ai-off" data-testid="ai-unavailable">
            <h1><Icon name="spark" class="i gold" />"FullRevenue AI"</h1>
            {if !status.configured {
                view! {
                    <>
                        <p>"No model is configured on this server."</p>
                        <p class="subtle">"Self-hosted: set "<code>"ANTHROPIC_API_KEY"</code>" (Claude Opus 5.5) or "<code>"OPENAI_API_KEY"</code>" (GPT-6 Astra) and restart. FullRevenue Cloud uses Workers AI."</p>
                    </>
                }.into_any()
            } else {
                view! { <p>{status.reason.unwrap_or_default()}</p> }.into_any()
            }}
            {(status.role == "admin").then(|| view! {
                <p><a class="btn btn-line" href=format!("/projects/{project_id}/settings/ai")>"AI features settings"</a></p>
            })}
        </div>
    }
}

#[component]
fn HistoryRail(
    project_id: String,
    current: String,
    status: AiStatus,
    external_reload: RwSignal<u32>,
) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let list = RwSignal::new(None::<Vec<Conversation>>);
    let reload = RwSignal::new(0_u32);
    let renaming = RwSignal::new(None::<String>);
    let title = RwSignal::new(String::new());
    let menu = RwSignal::new(None::<String>);
    let deleting = RwSignal::new(None::<Conversation>);
    let navigate = use_navigate();
    let project_for_list = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let _ = external_reload.get();
        let project = project_for_list.clone();
        let q = query.get().trim().to_string();
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{project}/ai/conversations{}",
                if q.is_empty() {
                    String::new()
                } else {
                    format!("?q={}", crate::fmt::encode_uri_component(&q))
                }
            );
            if let Ok(answer) = api::get::<ConversationList>(&path).await {
                list.set(Some(answer.items));
            }
        });
    });
    let project_for_new = project_id.clone();
    let project_for_rename = project_id.clone();
    let project_for_delete = project_id.clone();
    let project_for_settings = project_id.clone();
    let current_for_items = current.clone();
    let _ = status;
    view! {
        <aside class="ai-rail" aria-label="Conversations">
            <div class="ai-rail-h"><span class="label">"Chat history"</span></div>
            <div class="ai-rail-search">
                <Icon name="search" />
                <input aria-label="Search chats" placeholder="Search chats…" prop:value=move || query.get() on:input=move |event| query.set(event_target_value(&event)) />
            </div>
            <button type="button" class="ai-new" on:click={
                let navigate = navigate.clone();
                let project = project_for_new.clone();
                move |_| navigate(&format!("/projects/{project}/ai"), NavigateOptions::default())
            }><Icon name="plus" />"New conversation"</button>
            <nav class="ai-list">
                {move || {
                    list.get().map(|items| {
                        if items.is_empty() {
                            view! { <p class="subtle ai-empty">{if query.get().trim().is_empty() { "Your conversations show up here." } else { "No conversation matches." }}</p> }.into_any()
                        } else {
                            items.into_iter().map(|conversation| {
                                let id = conversation.id.clone();
                                let active = id == current_for_items;
                                if renaming.get().as_deref() == Some(id.as_str()) {
                                    let project = project_for_rename.clone();
                                    let conversation_for_rename = conversation.clone();
                                    view! {
                                        <form class="ai-item editing" on:submit={
                                            let project = project.clone();
                                            let id = id.clone();
                                            move |event| {
                                                event.prevent_default();
                                                let value = title.get_untracked().trim().to_string();
                                                let id = id.clone();
                                                let project = project.clone();
                                                spawn_local(async move {
                                                    if !value.is_empty() {
                                                        let _ = api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/ai/conversations/{id}"), &serde_json::json!({ "title": value })).await;
                                                    }
                                                    renaming.set(None);
                                                    reload.update(|value| *value += 1);
                                                });
                                            }
                                        }>
                                            <input class="input" autofocus aria-label="Conversation title" prop:value=move || title.get() on:input=move |event| title.set(event_target_value(&event)) on:blur={
                                                let id = id.clone();
                                                let project = project.clone();
                                                let conversation = conversation_for_rename.clone();
                                                move |_| {
                                                    let value = title.get_untracked().trim().to_string();
                                                    let id = id.clone();
                                                    let project = project.clone();
                                                    let conversation = conversation.clone();
                                                    spawn_local(async move {
                                                        if !value.is_empty() {
                                                            let _ = api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/ai/conversations/{id}"), &serde_json::json!({ "title": value })).await;
                                                        }
                                                        let _ = conversation;
                                                        renaming.set(None);
                                                        reload.update(|value| *value += 1);
                                                    });
                                                }
                                            } />
                                        </form>
                                    }.into_any()
                                } else {
                                    let project = project_id.clone();
                                    let id_for_link = id.clone();
                                    let id_for_menu = id.clone();
                                    let id_for_expanded = id.clone();
                                    let id_for_render = id.clone();
                                    let menu_title = conversation.title.clone();
                                    let active_class = if active { "ai-item active" } else { "ai-item" };
                                    view! {
                                        <div class=active_class>
                                            <a title=conversation.title.clone() href=format!("/projects/{project}/ai/{id_for_link}")>{conversation.title.clone()}</a>
                                            <button type="button" class="ai-more" aria-label=format!("More for {}", menu_title) aria-expanded=move || (menu.get().as_deref() == Some(id_for_expanded.as_str())).to_string() on:click={
                                                let id = id_for_menu.clone();
                                                move |_| menu.set(if menu.get_untracked().as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) })
                                            }><Icon name="more" /></button>
                                            {move || (menu.get().as_deref() == Some(id_for_render.as_str())).then(|| {
                                                let id_rename = id_for_render.clone();
                                                let conversation_title = conversation.title.clone();
                                                let conversation_for_delete = conversation.clone();
                                                view! {
                                                    <div class="menu ai-item-menu" role="menu">
                                                        <button role="menuitem" type="button" on:click=move |_| { menu.set(None); title.set(conversation_title.clone()); renaming.set(Some(id_rename.clone())); }><Icon name="edit" />"Rename"</button>
                                                        <button role="menuitem" type="button" on:click=move |_| { menu.set(None); deleting.set(Some(conversation_for_delete.clone())); }><Icon name="trash" />"Delete"</button>
                                                    </div>
                                                }
                                            })}
                                        </div>
                                    }.into_any()
                                }
                            }).collect_view().into_any()
                        }
                    })
                }}
            </nav>
            <div class="ai-rail-f">
                <span class="label">"Configuration"</span>
                <a class="ai-cfg" href=format!("/projects/{project_for_settings}/settings/ai")><Icon name="settings" />"Settings"</a>
            </div>
            {move || deleting.get().map(|conversation| {
                let project = project_for_delete.clone();
                let id = conversation.id.clone();
                let navigate = navigate.clone();
                let is_current = id == current;
                view! {
                    <ConfirmDialog
                        title=format!("Delete \"{}\"?", conversation.title)
                        confirm_label="Delete conversation".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            let project = project.clone();
                            let id = id.clone();
                            let navigate = navigate.clone();
                            spawn_local(async move {
                                let _ = api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/ai/conversations/{id}")).await;
                                deleting.set(None);
                                reload.update(|value| *value += 1);
                                if is_current {
                                    navigate(&format!("/projects/{project}/ai"), NavigateOptions::default());
                                }
                            });
                        })
                        on_close=Callback::new(move |_| deleting.set(None))
                    >
                        <p>"The conversation and its messages are deleted. Changes the assistant made stay, and stay in the audit log."</p>
                    </ConfirmDialog>
                }
            })}
        </aside>
    }
}

#[component]
fn Welcome(
    project_id: String,
    status: AiStatus,
    on_started: Callback<(String, ComposerSubmit)>,
) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_send = project_id.clone();
    let submit = Callback::new(move |message: ComposerSubmit| {
        if (message.text.trim().is_empty() && message.files.is_empty()) || busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_send.clone();
        let on_started = on_started;
        spawn_local(async move {
            match api::post::<Conversation, _>(
                &format!("/v2/projects/{project}/ai/conversations"),
                &serde_json::json!({}),
            )
            .await
            {
                Ok(conversation) => {
                    text.set(String::new());
                    busy.set(false);
                    on_started.run((conversation.id, message));
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let submit_for_example = submit;
    let can_write_reason = status.reason.clone();
    view! {
        <div class="ai-welcome">
            <h1><Icon name="spark" class="i gold" />{greeting(status.greeting_name.as_deref())}</h1>
            <p>"I'm FullRevenue AI. I read your revenue, customers and catalog, and I change things only after you approve."</p>
            <Composer project_id=project_id.clone() value=text disabled=Signal::derive(move || busy.get()) busy=busy on_submit=submit auto_focus=true />
            <div class="ai-examples">
                {EXAMPLES.iter().map(|example| view! {
                    <button type="button" on:click={
                        let example = example.to_string();
                        move |_| submit_for_example.run(ComposerSubmit { text: example.clone(), mentions: Vec::new(), files: Vec::new() })
                    }>{*example}</button>
                }).collect_view()}
            </div>
            {(!status.can_write).then(|| can_write_reason.map(|reason| view! { <p class="ai-note">{reason}</p> }))}
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </div>
    }
}

#[derive(Clone)]
struct ChatState {
    project: String,
    conversation: String,
    messages: RwSignal<Vec<AiMessage>>,
    busy: RwSignal<bool>,
    waiting: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    interrupted: RwSignal<Option<String>>,
    reload: RwSignal<u32>,
    controller: StoredValue<Option<web_sys::AbortController>>,
    last_sent: RwSignal<Option<ComposerSubmit>>,
    last_user_id: RwSignal<Option<String>>,
    generation: RwSignal<u64>,
    rail_reload: RwSignal<u32>,
}

enum Turn {
    Chat(serde_json::Value),
    Regenerate,
    Resume,
}

impl ChatState {
    fn stop(&self) {
        self.generation.update(|generation| *generation += 1);
        if let Some(controller) = self.controller.get_value() {
            controller.abort();
        }
        self.controller.set_value(None);
        self.busy.set(false);
        self.waiting.set(false);
        self.messages.update(|messages| {
            if let Some(last) = messages.last_mut() {
                if last.role == "assistant" {
                    last.stopped = true;
                }
            }
        });
        self.interrupted.set(Some(
            "The last answer stopped before it finished.".to_string(),
        ));
        self.rail_reload.update(|value| *value += 1);
        let project = self.project.clone();
        let conversation = self.conversation.clone();
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/ai/conversations/{conversation}/stop"),
                &serde_json::json!({}),
            )
            .await;
        });
    }

    fn send(&self, submit: ComposerSubmit) {
        if self.busy.get_untracked() || (submit.text.trim().is_empty() && submit.files.is_empty()) {
            return;
        }
        let id = new_message_id("msg");
        let parts = submit_parts(&submit);
        self.messages.update(|messages| {
            messages.push(AiMessage {
                id: id.clone(),
                role: "user".to_string(),
                parts: parts.clone(),
                stopped: false,
            });
        });
        self.last_user_id.set(Some(id.clone()));
        self.last_sent.set(Some(submit.clone()));
        let mut message = serde_json::json!({
            "id": id,
            "role": "user",
            "parts": parts_json(&parts),
        });
        if !submit.mentions.is_empty() {
            message["metadata"] = serde_json::json!({
                "mentions": submit.mentions.iter().map(mention_json).collect::<Vec<_>>(),
            });
        }
        let body = serde_json::json!({
            "trigger": "submit-message",
            "messageId": id,
            "message": message,
        });
        self.run(Turn::Chat(body));
    }

    fn approve(&self, message_id: &str, approval_id: &str, approved: bool) {
        if self.busy.get_untracked() {
            return;
        }
        let Some(mut message) = self
            .messages
            .get_untracked()
            .into_iter()
            .rev()
            .find(|message| message.id == message_id && message.role == "assistant")
        else {
            return;
        };
        let mut found = false;
        for part in message.parts.iter_mut() {
            let Some(approval) = part.approval.as_mut() else {
                continue;
            };
            if approval.id != approval_id {
                continue;
            }
            approval.approved = Some(approved);
            part.state = Some("approval-responded".to_string());
            found = true;
        }
        if !found {
            return;
        }
        let parts = message.parts.clone();
        self.messages.update(|messages| {
            if let Some(current) = messages.iter_mut().rev().find(|item| item.id == message_id) {
                current.parts = parts.clone();
            }
        });
        let body = serde_json::json!({
            "trigger": "submit-message",
            "messageId": message_id,
            "message": { "id": message_id, "role": "assistant", "parts": parts_json(&parts) },
        });
        self.run(Turn::Chat(body));
    }

    fn regenerate(&self) {
        if self.busy.get_untracked() {
            return;
        }
        self.messages.update(|messages| {
            while messages
                .last()
                .is_some_and(|message| message.role == "assistant")
            {
                messages.pop();
            }
        });
        self.run(Turn::Regenerate);
    }

    fn run(&self, turn: Turn) {
        if self.busy.get_untracked() {
            return;
        }
        self.error.set(None);
        self.interrupted.set(None);
        self.waiting.set(true);
        self.busy.set(true);
        if let Some(previous) = self.controller.get_value() {
            previous.abort();
        }
        let controller = match web_sys::AbortController::new() {
            Ok(controller) => controller,
            Err(_) => {
                self.busy.set(false);
                self.waiting.set(false);
                self.error
                    .set(Some("The answer could not be started.".to_string()));
                return;
            }
        };
        let signal = controller.signal();
        self.controller.set_value(Some(controller));
        let generation = self.generation.get_untracked() + 1;
        self.generation.set(generation);
        let state = self.clone();
        spawn_local(async move { state.drive(turn, signal, generation).await });
    }

    async fn drive(&self, turn: Turn, signal: web_sys::AbortSignal, generation: u64) {
        let base = format!(
            "/v2/projects/{}/ai/conversations/{}",
            self.project, self.conversation
        );
        let response = match &turn {
            Turn::Chat(body) => {
                crate::pages::ai_lib::chat_request(&format!("{base}/chat"), body, &signal).await
            }
            Turn::Regenerate => {
                crate::pages::ai_lib::chat_request(
                    &format!("{base}/chat"),
                    &serde_json::json!({ "trigger": "regenerate-message" }),
                    &signal,
                )
                .await
            }
            Turn::Resume => {
                crate::pages::ai_lib::resume_request(&format!("{base}/stream"), &signal).await
            }
        };
        let mut saw_error = false;
        let result = match response {
            Ok(Some(response)) => {
                let mut active = None;
                crate::pages::ai_lib::read_stream(response, &signal, &mut |chunk| {
                    if self.apply_chunk(&mut active, &chunk) {
                        saw_error = true;
                    }
                })
                .await
            }
            Ok(None) => Ok(()),
            Err(failure) => Err(failure),
        };
        if self.generation.get_untracked() != generation {
            return;
        }
        let aborted = signal.aborted();
        self.controller.set_value(None);
        self.busy.set(false);
        self.waiting.set(false);
        self.rail_reload.update(|value| *value += 1);
        if aborted {
            return;
        }
        match result {
            Ok(()) => {
                if !saw_error {
                    self.reload.update(|value| *value += 1);
                }
            }
            Err(failure) => {
                if matches!(turn, Turn::Regenerate)
                    && failure.status == 400
                    && failure.message.contains("nothing to regenerate")
                {
                    if let Some(submit) = self.last_sent.get_untracked() {
                        self.remove_last_user();
                        self.send(submit);
                        return;
                    }
                }
                self.fail(failure);
            }
        }
    }

    fn fail(&self, failure: crate::pages::ai_lib::StreamFailure) {
        if failure.status == 409 {
            self.error
                .set(Some("This approval was already handled.".to_string()));
            self.reload.update(|value| *value += 1);
        } else if failure.status == 423
            || (failure.status == 400 && failure.message.contains("waiting for approval"))
        {
            self.error.set(Some(failure.message));
            self.reload.update(|value| *value += 1);
        } else {
            self.error.set(Some(failure.message));
        }
    }

    fn remove_last_user(&self) {
        let Some(id) = self.last_user_id.get_untracked() else {
            return;
        };
        self.messages
            .update(|messages| messages.retain(|message| message.id != id));
        self.last_user_id.set(None);
    }

    fn ensure_assistant(&self, active: &mut Option<String>) -> String {
        if let Some(id) = active.clone() {
            return id;
        }
        let id = new_message_id("msg");
        *active = Some(id.clone());
        self.messages.update(|messages| {
            messages.push(AiMessage {
                id: id.clone(),
                role: "assistant".to_string(),
                parts: Vec::new(),
                stopped: false,
            });
        });
        id
    }

    fn update_message(&self, id: &str, update: impl FnOnce(&mut AiMessage)) {
        self.messages.update(|messages| {
            if let Some(message) = messages.iter_mut().rev().find(|message| message.id == id) {
                update(message);
            }
        });
    }

    fn apply_chunk(&self, active: &mut Option<String>, chunk: &serde_json::Value) -> bool {
        let kind = chunk
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        match kind {
            "start" => {
                if let Some(id) = chunk
                    .get("messageId")
                    .and_then(|value| value.as_str())
                    .filter(|id| !id.is_empty())
                {
                    *active = Some(id.to_string());
                    self.messages.update(|messages| {
                        if !messages.iter().any(|message| message.id == id) {
                            messages.push(AiMessage {
                                id: id.to_string(),
                                role: "assistant".to_string(),
                                parts: Vec::new(),
                                stopped: false,
                            });
                        }
                    });
                }
            }
            "text-start" => {
                let id = self.ensure_assistant(active);
                let part_id = chunk
                    .get("id")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
                self.update_message(&id, |message| {
                    let reuse = message.parts.last().is_some_and(|part| {
                        part.kind == "text"
                            && part.id == part_id
                            && part.text.as_deref().unwrap_or("").is_empty()
                    });
                    if !reuse {
                        message.parts.push(MessagePart {
                            kind: "text".to_string(),
                            id: part_id,
                            text: Some(String::new()),
                            ..Default::default()
                        });
                    }
                });
                self.waiting.set(false);
            }
            "text-delta" => {
                let id = self.ensure_assistant(active);
                let part_id = chunk
                    .get("id")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
                let delta = chunk
                    .get("delta")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                self.update_message(&id, |message| {
                    let found = message
                        .parts
                        .iter_mut()
                        .rev()
                        .find(|part| {
                            part.kind == "text" && (part_id.is_none() || part.id == part_id)
                        })
                        .map(|part| {
                            part.text.get_or_insert_with(String::new).push_str(&delta);
                        });
                    if found.is_none() {
                        message.parts.push(MessagePart {
                            kind: "text".to_string(),
                            id: part_id,
                            text: Some(delta),
                            ..Default::default()
                        });
                    }
                });
                self.waiting.set(false);
            }
            "tool-input-start" => {
                let id = self.ensure_assistant(active);
                let Some(call_id) = chunk
                    .get("toolCallId")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                else {
                    return false;
                };
                let name = chunk
                    .get("toolName")
                    .and_then(|value| value.as_str())
                    .unwrap_or("tool")
                    .to_string();
                self.update_message(&id, |message| {
                    if !message
                        .parts
                        .iter()
                        .any(|part| part.tool_call_id.as_deref() == Some(call_id.as_str()))
                    {
                        message.parts.push(MessagePart {
                            kind: format!("tool-{name}"),
                            tool_call_id: Some(call_id),
                            state: Some("input-streaming".to_string()),
                            ..Default::default()
                        });
                    }
                });
                self.waiting.set(false);
            }
            "tool-input-available" => {
                let id = self.ensure_assistant(active);
                let Some(call_id) = chunk
                    .get("toolCallId")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                else {
                    return false;
                };
                let name = chunk
                    .get("toolName")
                    .and_then(|value| value.as_str())
                    .unwrap_or("tool")
                    .to_string();
                let input = chunk.get("input").cloned();
                self.update_message(&id, |message| {
                    match message
                        .parts
                        .iter_mut()
                        .find(|part| part.tool_call_id.as_deref() == Some(call_id.as_str()))
                    {
                        Some(part) => {
                            part.input = input;
                            part.state = Some("input-available".to_string());
                        }
                        None => message.parts.push(MessagePart {
                            kind: format!("tool-{name}"),
                            tool_call_id: Some(call_id),
                            state: Some("input-available".to_string()),
                            input,
                            ..Default::default()
                        }),
                    }
                });
                self.waiting.set(false);
            }
            "tool-output-available" => {
                let Some(call_id) = chunk.get("toolCallId").and_then(|value| value.as_str()) else {
                    return false;
                };
                let id = self.ensure_assistant(active);
                let output = chunk.get("output").cloned();
                self.update_message(&id, |message| {
                    if let Some(part) = message
                        .parts
                        .iter_mut()
                        .find(|part| part.tool_call_id.as_deref() == Some(call_id))
                    {
                        part.output = output;
                        part.state = Some("output-available".to_string());
                    }
                });
                self.waiting.set(false);
            }
            "tool-output-error" => {
                let Some(call_id) = chunk.get("toolCallId").and_then(|value| value.as_str()) else {
                    return false;
                };
                let id = self.ensure_assistant(active);
                let error = chunk
                    .get("errorText")
                    .and_then(|value| value.as_str())
                    .unwrap_or("The tool failed.")
                    .to_string();
                self.update_message(&id, |message| {
                    if let Some(part) = message
                        .parts
                        .iter_mut()
                        .find(|part| part.tool_call_id.as_deref() == Some(call_id))
                    {
                        part.error_text = Some(error);
                        part.state = Some("output-error".to_string());
                    }
                });
            }
            "tool-output-denied" => {
                let Some(call_id) = chunk.get("toolCallId").and_then(|value| value.as_str()) else {
                    return false;
                };
                let id = self.ensure_assistant(active);
                self.update_message(&id, |message| {
                    if let Some(part) = message
                        .parts
                        .iter_mut()
                        .find(|part| part.tool_call_id.as_deref() == Some(call_id))
                    {
                        part.state = Some("output-denied".to_string());
                    }
                });
            }
            "tool-approval-request" => {
                let Some(call_id) = chunk.get("toolCallId").and_then(|value| value.as_str()) else {
                    return false;
                };
                let approval_id = chunk
                    .get("approvalId")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                let signature = chunk
                    .get("signature")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
                let id = self.ensure_assistant(active);
                self.update_message(&id, |message| {
                    if let Some(part) = message
                        .parts
                        .iter_mut()
                        .find(|part| part.tool_call_id.as_deref() == Some(call_id))
                    {
                        part.state = Some("approval-requested".to_string());
                        part.approval = Some(crate::pages::ai_lib::Approval {
                            id: approval_id,
                            approved: None,
                            reason: None,
                            signature,
                        });
                    }
                });
                self.waiting.set(false);
            }
            "error" => {
                let message = chunk
                    .get("errorText")
                    .and_then(|value| value.as_str())
                    .unwrap_or("Something went wrong.")
                    .to_string();
                self.error.set(Some(message));
                return true;
            }
            "finish" => {
                self.waiting.set(false);
            }
            _ => {}
        }
        false
    }
}

fn new_message_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{}{}", js_sys::Date::now() as u64, count)
}

fn submit_parts(submit: &ComposerSubmit) -> Vec<MessagePart> {
    let mut parts = Vec::new();
    if !submit.text.trim().is_empty() || submit.files.is_empty() {
        parts.push(MessagePart {
            kind: "text".to_string(),
            text: Some(submit.text.clone()),
            ..Default::default()
        });
    }
    for file in &submit.files {
        parts.push(MessagePart {
            kind: "file".to_string(),
            url: Some(file.url.clone()),
            media_type: Some(file.media_type.clone()),
            filename: Some(file.filename.clone()),
            ..Default::default()
        });
    }
    parts
}

fn parts_json(parts: &[MessagePart]) -> Vec<serde_json::Value> {
    parts
        .iter()
        .map(|part| {
            if part.kind == "text" {
                return serde_json::json!({
                    "type": "text",
                    "text": part.text.clone().unwrap_or_default(),
                });
            }
            if part.kind == "file" {
                let mut value = serde_json::json!({
                    "type": "file",
                    "url": part.url.clone().unwrap_or_default(),
                    "mediaType": part.media_type.clone().unwrap_or_default(),
                });
                if let Some(filename) = &part.filename {
                    value["filename"] = serde_json::json!(filename);
                }
                return value;
            }
            let mut value = serde_json::json!({
                "type": part.kind,
                "state": part.state.clone().unwrap_or_default(),
                "input": part.input.clone().unwrap_or(serde_json::json!({})),
            });
            if let Some(call_id) = &part.tool_call_id {
                value["toolCallId"] = serde_json::json!(call_id);
            }
            if let Some(approval) = &part.approval {
                let mut object = serde_json::json!({ "id": approval.id });
                if let Some(approved) = approval.approved {
                    object["approved"] = serde_json::json!(approved);
                }
                if let Some(reason) = &approval.reason {
                    object["reason"] = serde_json::json!(reason);
                }
                if let Some(signature) = &approval.signature {
                    object["signature"] = serde_json::json!(signature);
                }
                value["approval"] = object;
            }
            value
        })
        .collect()
}

fn mention_json(mention: &Mention) -> serde_json::Value {
    let mut value = serde_json::json!({
        "type": mention.kind,
        "id": mention.id,
        "label": mention.label,
    });
    if let Some(params) = &mention.params {
        value["params"] = params.clone();
    }
    value
}

#[component]
fn ConversationView(
    project_id: String,
    conversation_id: String,
    status: AiStatus,
    rail_reload: RwSignal<u32>,
) -> impl IntoView {
    let messages = RwSignal::new(Vec::<AiMessage>::new());
    let busy = RwSignal::new(false);
    let waiting = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let interrupted = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let loaded = RwSignal::new(false);
    let missing = RwSignal::new(false);
    let text = RwSignal::new(String::new());
    let state = ChatState {
        project: project_id.clone(),
        conversation: conversation_id.clone(),
        messages,
        busy,
        waiting,
        error,
        interrupted,
        reload,
        controller: StoredValue::new(None::<web_sys::AbortController>),
        last_sent: RwSignal::new(None::<ComposerSubmit>),
        last_user_id: RwSignal::new(None::<String>),
        generation: RwSignal::new(0_u64),
        rail_reload,
    };
    let state_for_cleanup = state.clone();
    on_cleanup(move || {
        state_for_cleanup
            .generation
            .update(|generation| *generation += 1);
        if let Some(controller) = state_for_cleanup.controller.get_value() {
            controller.abort();
        }
    });
    let state_for_load = state.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let state = state_for_load.clone();
        missing.set(false);
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{}/ai/conversations/{}",
                state.project, state.conversation
            );
            match api::get::<ConversationDetail>(&path).await {
                Ok(answer) => {
                    let resume = answer.streaming && !state.busy.get_untracked();
                    if !state.busy.get_untracked() {
                        state.messages.set(answer.messages.clone());
                    }
                    loaded.set(true);
                    if resume {
                        state.run(Turn::Resume);
                    } else if !state.busy.get_untracked() {
                        let last = answer
                            .last_stream
                            .as_ref()
                            .map(|stream| stream.status.as_str())
                            .unwrap_or("");
                        if matches!(last, "interrupted" | "error" | "stopped")
                            && state.error.get_untracked().is_none()
                        {
                            state.interrupted.set(Some(
                                "The last answer stopped before it finished.".to_string(),
                            ));
                        } else if last == "done" {
                            state.interrupted.set(None);
                        }
                    }
                }
                Err(_) => missing.set(true),
            }
        });
    });
    let state_for_pending = state.clone();
    let conversation_for_pending = conversation_id.clone();
    Effect::new(move |_| {
        if !loaded.get() {
            return;
        }
        if let Some(message) = take_pending(&conversation_for_pending) {
            state_for_pending.send(message);
        }
    });
    let state_for_submit = state.clone();
    let submit = Callback::new(move |message: ComposerSubmit| state_for_submit.send(message));
    let state_for_stop = state.clone();
    let on_stop = Callback::new(move |_| state_for_stop.stop());
    let state_for_retry = state.clone();
    let retry = Callback::new(move |_| state_for_retry.regenerate());
    let state_for_approve = state.clone();
    let on_approve = Callback::new(
        move |(message_id, approval_id, approved): (String, String, bool)| {
            state_for_approve.approve(&message_id, &approval_id, approved)
        },
    );
    let can_write = status.can_write;
    let busy_signal = Signal::derive(move || busy.get());
    let project_for_error = project_id.clone();
    view! {
        <div class="ai-chat">
            {move || missing.get().then(|| view! {
                <div class="ai-off">
                    <p>"This conversation was not found. It may have been deleted."</p>
                    <p><a class="btn btn-line" href=format!("/projects/{}/ai", project_for_error)>"New conversation"</a></p>
                </div>
            })}
            {move || (!missing.get() && loaded.get()).then(|| view! {
                <>
                    <div class="ai-scroll" role="log">
                        <div class="ai-messages">
                            {move || messages.get().into_iter().map(|message| view! {
                                <ChatMessage message=message can_write=can_write busy=busy_signal on_send=submit on_approve=on_approve />
                            }).collect_view()}
                            {move || waiting.get().then(|| view! {
                                <div class="ai-msg assistant"><div class="ai-msg-bubble"><span class="ai-thinking">"Thinking…"</span></div></div>
                            })}
                            {move || if let Some(message) = error.get() {
                                view! {
                                    <div class="banner err ai-error" role="alert">
                                        <span>{message}</span>
                                        <button type="button" class="btn btn-line" on:click=move |_| retry.run(())>"Retry"</button>
                                    </div>
                                }.into_any()
                            } else if let Some(message) = interrupted.get() {
                                view! {
                                    <div class="banner ai-error" role="status">
                                        <span>{message}</span>
                                        <button type="button" class="btn btn-line" on:click=move |_| retry.run(())>"Retry"</button>
                                    </div>
                                }.into_any()
                            } else {
                                ().into_any()
                            }}
                        </div>
                    </div>
                    <div class="ai-dock">
                        <Composer project_id=project_id.clone() value=text disabled=Signal::derive(|| false) busy=busy on_submit=submit auto_focus=true on_stop=on_stop />
                    </div>
                </>
            })}
        </div>
    }
}

#[component]
fn ChatMessage(
    message: AiMessage,
    can_write: bool,
    busy: Signal<bool>,
    on_send: Callback<ComposerSubmit>,
    on_approve: Callback<(String, String, bool)>,
) -> impl IntoView {
    let user = message.role == "user";
    let message_id = message.id.clone();
    let stopped = message.stopped;
    view! {
        <div
            class=if user { "ai-msg user" } else { "ai-msg assistant" }
            data-role=message.role.clone()
            data-stopped=stopped.then_some("true")
        >
            <div class="ai-msg-bubble">
                {message.parts.into_iter().map(|part| view! {
                    <MessagePartView part=part user=user message_id=message_id.clone() can_write=can_write busy=busy on_send=on_send on_approve=on_approve />
                }).collect_view()}
            </div>
        </div>
    }
}

#[component]
fn MessagePartView(
    part: MessagePart,
    user: bool,
    message_id: String,
    can_write: bool,
    busy: Signal<bool>,
    on_send: Callback<ComposerSubmit>,
    on_approve: Callback<(String, String, bool)>,
) -> impl IntoView {
    if part.kind == "text" {
        if user {
            return view! { <p class="ai-user-text">{part.text.unwrap_or_default()}</p> }
                .into_any();
        }
        return view! { <Markdown text=part.text.unwrap_or_default() /> }.into_any();
    }
    if part.kind == "file" {
        if is_storekit(part.media_type.as_deref(), part.filename.as_deref()) {
            return view! { <StoreKitCard part=part can_write=can_write busy=busy on_send=on_send /> }
                .into_any();
        }
        if part
            .media_type
            .as_deref()
            .map(|kind| kind.starts_with("image/"))
            .unwrap_or(false)
        {
            let url = part.url.clone().unwrap_or_default();
            let href = url.clone();
            return view! {
                <a class="ai-image" href=href target="_blank" rel="noreferrer">
                    <img src=url alt=part.filename.unwrap_or_else(|| "Attached image".to_string()) />
                </a>
            }.into_any();
        }
        return ().into_any();
    }
    let Some(name) = part.kind.strip_prefix("tool-").map(str::to_string) else {
        return ().into_any();
    };
    let title = tool_title(&name);
    let input = part.input.clone().unwrap_or(serde_json::json!({}));
    let description = describe_read(&name, &input);
    let state = part.state.clone().unwrap_or_default();
    let approval = tool_is_write(&name)
        .then(|| part.approval.clone())
        .flatten();
    let badge_svg = match state.as_str() {
        "output-available" => view! { <svg class="tool-badge-ico up" viewBox="0 0 24 24" aria-hidden="true"><path d="M21.801 10A10 10 0 1 1 17 3.335"></path><path d="m9 11 3 3L22 4"></path></svg> }.into_any(),
        "output-error" => view! { <svg class="tool-badge-ico down" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><path d="m15 9-6 6"></path><path d="m9 9 6 6"></path></svg> }.into_any(),
        "output-denied" => view! { <svg class="tool-badge-ico" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><path d="m15 9-6 6"></path><path d="m9 9 6 6"></path></svg> }.into_any(),
        _ => view! { <svg class="tool-badge-ico" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><path d="M12 6v6l4 2"></path></svg> }.into_any(),
    };
    let details = view! {
        <details class="ai-tool" data-tool=name.clone() open=state == "output-error">
            <summary>
                <span class="tool-head">
                    <svg class="tool-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z"></path></svg>
                    <span class="tool-name">{title.clone()}{(!description.is_empty()).then(|| format!(" · {description}"))}</span>
                    <span class="tool-badge">{badge_svg}{tool_status_label(&state)}</span>
                </span>
                <svg class="tool-chevron" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6"></path></svg>
            </summary>
            <div class="tool-body">
                {(!input.is_null() && input.as_object().map(|object| !object.is_empty()).unwrap_or(false)).then(|| view! {
                    <pre class="tool-json">{serde_json::to_string_pretty(&input).unwrap_or_default()}</pre>
                })}
                {part.output.map(|output| view! { <pre class="tool-json">{serde_json::to_string_pretty(&output).unwrap_or_default()}</pre> })}
                {part.error_text.map(|error| view! { <div class="banner err" role="alert">{error}</div> })}
            </div>
        </details>
    };
    let Some(approval) = approval else {
        return view! { <>{details}</> }.into_any();
    };
    let requested = state == "approval-requested" && approval.approved.is_none();
    let answered = matches!(
        state.as_str(),
        "approval-responded" | "output-denied" | "output-available"
    );
    let accepted = answered && approval.approved == Some(true);
    let rejected = answered && approval.approved == Some(false);
    let show_details = matches!(state.as_str(), "output-available" | "output-error");
    let deny_id = approval.id.clone();
    let approve_id = approval.id.clone();
    let deny_message = message_id.clone();
    let approve_message = message_id.clone();
    view! {
        <div class="ai-approval-wrap">
            <div class="ai-approval" data-testid="approval-card" data-approval=approval.id.clone()>
                <span class="lab">{tool_title(&name)}</span>
                <span class="q">{format!("{}?", describe_write(&name, &input))}</span>
                {requested.then(|| view! {
                    <>
                        <dl class="ai-args">
                            {input.as_object().map(|object| object.iter().filter(|(_, value)| !value.is_null() && value.as_str() != Some("")).map(|(key, value)| view! {
                                <div><dt>{key.clone()}</dt><dd>{arg_text(value)}</dd></div>
                            }).collect_view())}
                        </dl>
                        <span class="ai-sub">"Nothing changes until you approve. The change is recorded in the audit log as FullRevenue AI on your behalf."</span>
                    </>
                })}
                {accepted.then(|| view! { <p class="done"><Icon name="check" class="i up" />"Approved"</p> })}
                {rejected.then(|| view! { <p class="done"><Icon name="close" class="i" />"Denied. Nothing changed."</p> })}
                {requested.then(|| view! {
                    <div class="hrow">
                        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_approve.run((deny_message.clone(), deny_id.clone(), false))>"Deny"</button>
                        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| on_approve.run((approve_message.clone(), approve_id.clone(), true))>"Approve"</button>
                    </div>
                })}
            </div>
            {show_details.then_some(details)}
        </div>
    }.into_any()
}

fn is_storekit(media_type: Option<&str>, filename: Option<&str>) -> bool {
    media_type == Some("application/x-storekit+json")
        || filename.is_some_and(|name| name.to_ascii_lowercase().ends_with(".storekit"))
}

/// The `.storekit` viewer (`StoreKitCard` in ChatView.tsx): the products in the file, warnings, and
/// "Import into catalog" which asks the assistant before it writes.
#[component]
fn StoreKitCard(
    part: MessagePart,
    can_write: bool,
    busy: Signal<bool>,
    on_send: Callback<ComposerSubmit>,
) -> impl IntoView {
    let url = part.url.clone().unwrap_or_default();
    let filename = part
        .filename
        .clone()
        .unwrap_or_else(|| "StoreKit configuration".to_string());
    let config = RwSignal::new(None::<StoreKitConfig>);
    let error = RwSignal::new(None::<String>);
    let asked = RwSignal::new(storekit_asked(&url));
    let url_for_load = url.clone();
    Effect::new(move |_| {
        let url = url_for_load.clone();
        spawn_local(async move {
            match api::get::<StoreKitFile>(&format!("{url}?format=storekit")).await {
                Ok(file) => config.set(Some(file.storekit)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let file_id = url
        .rsplit('/')
        .next()
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let file_id_for_send = file_id.clone();
    let file_id_for_button = file_id.clone();
    let filename_for_send = filename.clone();
    let url_for_send = url.clone();
    let send = Callback::new(move |_| {
        if asked.get_untracked() {
            return;
        }
        let Some(id) = file_id_for_send.clone() else {
            return;
        };
        let Some(config) = config.get_untracked() else {
            return;
        };
        if config.products.is_empty() {
            return;
        }
        asked.set(true);
        mark_storekit_asked(&url_for_send);
        on_send.run(ComposerSubmit {
            text: format!(
                "Import the products from {filename_for_send} (file_id {id}) into the App Store app's catalog. Skip ones that already exist."
            ),
            mentions: Vec::new(),
            files: Vec::new(),
        });
    });
    let header_filename = filename.clone();
    view! {
        <div class="ai-storekit" data-testid="storekit-card">
            <div class="h">
                <b>{header_filename}</b>
                <span class="subtle">{move || match config.get() {
                    Some(config) => format!(
                        "{} products{}",
                        config.products.len(),
                        config.storefront.map(|storefront| format!(" · {storefront}")).unwrap_or_default()
                    ),
                    None => "Reading…".to_string(),
                }}</span>
            </div>
            {move || config.get().map(|config| {
                let warnings = config.warnings.join(" ");
                view! {
                    <>
                        <table class="tbl">
                            <thead><tr><th>"Product ID"</th><th>"Type"</th><th>"Price"</th><th>"Period"</th><th>"Intro offer"</th></tr></thead>
                            <tbody>
                                {config.products.iter().map(|product| view! {
                                    <tr>
                                        <td class="mono">{product.product_id.clone()}</td>
                                        <td>{product.kind.replace('_', " ")}</td>
                                        <td class="num">{product.price.map(|price| price.to_string()).unwrap_or_else(|| "—".to_string())}</td>
                                        <td class="mono">{product.duration.clone().unwrap_or_else(|| "—".to_string())}</td>
                                        <td>{product.intro_offer.as_ref().map(|offer| {
                                            let mode = offer.mode.replace('_', " ");
                                            match &offer.period { Some(period) => format!("{mode} · {period}"), None => mode }
                                        }).unwrap_or_else(|| "—".to_string())}</td>
                                    </tr>
                                }).collect_view()}
                            </tbody>
                        </table>
                        {(!warnings.is_empty()).then(|| view! { <p class="subtle">{warnings}</p> })}
                    </>
                }
            })}
            {move || error.get().map(|message| view! { <p class="subtle">{message}</p> })}
            {move || {
                let Some(config) = config.get() else {
                    return ().into_any();
                };
                if can_write && !config.products.is_empty() && file_id_for_button.is_some() {
                    view! {
                        <div class="f">
                            <button type="button" class="btn" disabled=move || asked.get() || busy.get() on:click=move |_| send.run(())>
                                {move || if asked.get() { "Asked" } else { "Import into catalog" }}
                            </button>
                        </div>
                    }.into_any()
                } else {
                    ().into_any()
                }
            }}
        </div>
    }
}

fn arg_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::Bool(flag) => flag.to_string(),
        serde_json::Value::Null => "—".to_string(),
        serde_json::Value::Array(values) => {
            values.iter().map(arg_text).collect::<Vec<_>>().join(", ")
        }
        serde_json::Value::Object(object) => {
            if let (Some(amount), Some(currency)) = (
                object.get("amount").and_then(|value| value.as_f64()),
                object.get("currency").and_then(|value| value.as_str()),
            ) {
                format!("{amount} {currency}")
            } else {
                object
                    .iter()
                    .map(|(key, value)| format!("{key}: {}", arg_text(value)))
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
        }
    }
}

#[component]
fn Composer(
    project_id: String,
    value: RwSignal<String>,
    disabled: Signal<bool>,
    busy: RwSignal<bool>,
    on_submit: Callback<ComposerSubmit>,
    auto_focus: bool,
    #[prop(optional)] on_stop: Option<Callback<()>>,
) -> impl IntoView {
    let textarea = NodeRef::<html::Textarea>::new();
    let file_input = NodeRef::<html::Input>::new();
    let mentions = RwSignal::new(Vec::<Mention>::new());
    let files = RwSignal::new(Vec::<FilePart>::new());
    let options = RwSignal::new(Vec::<Mention>::new());
    let options_query = RwSignal::new(String::new());
    let options_request = RwSignal::new(0_u32);
    let active = RwSignal::new(0_usize);
    let query = RwSignal::new(None::<String>);
    let dismissed = RwSignal::new(None::<String>);
    let uploading = RwSignal::new(0_u32);
    let upload_error = RwSignal::new(None::<String>);
    let project = project_id.clone();
    Effect::new(move |_| {
        if auto_focus {
            if let Some(textarea) = textarea.get_untracked() {
                let _ = textarea.focus();
            }
        }
    });
    let project_for_mentions = project.clone();
    Effect::new(move |_| {
        let Some(q) = query.get() else {
            options.set(Vec::new());
            return;
        };
        if dismissed.get_untracked().as_deref() == Some(value.get_untracked().as_str()) {
            options.set(Vec::new());
            return;
        }
        let project = project_for_mentions.clone();
        let request = options_request.get_untracked() + 1;
        options_request.set(request);
        spawn_local(async move {
            if let Ok(answer) = api::get::<Mentions>(&format!(
                "/v2/projects/{project}/ai/mentions?q={}",
                crate::fmt::encode_uri_component(&q)
            ))
            .await
            {
                if options_request.get_untracked() == request {
                    options.set(answer.items);
                    options_query.set(q);
                    active.set(0);
                }
            }
        });
    });
    let pick = Callback::new(move |mention: Mention| {
        let label = format!("@{} ", mention.label);
        let mut text = value.get_untracked();
        if let Some(textarea) = textarea.get_untracked() {
            let caret = textarea
                .selection_start()
                .ok()
                .flatten()
                .unwrap_or(text.len() as u32) as usize;
            let before = &text[..caret.min(text.len())];
            if let Some(at) = before.rfind('@') {
                text.replace_range(at..caret.min(text.len()), &label);
            } else {
                text.push_str(&label);
            }
        } else {
            text.push_str(&label);
        }
        value.set(text);
        mentions.update(|mentions| {
            if !mentions
                .iter()
                .any(|item| item.kind == mention.kind && item.id == mention.id)
            {
                mentions.push(mention);
            }
        });
        query.set(None);
        dismissed.set(None);
        if let Some(textarea) = textarea.get_untracked() {
            let _ = textarea.focus();
        }
    });
    let upload = Callback::new(move |file: web_sys::File| {
        let project = project.clone();
        uploading.update(|count| *count += 1);
        upload_error.set(None);
        spawn_local(async move {
            let name = file.name();
            let media_type = if file.type_().is_empty() {
                "application/octet-stream".to_string()
            } else {
                file.type_()
            };
            let allowed =
                media_type.starts_with("image/") || name.to_lowercase().ends_with(".storekit");
            if !allowed {
                upload_error.set(Some(format!(
                    "{name} is not a PNG, JPEG, WebP or GIF image or a .storekit file."
                )));
                uploading.update(|count| *count = count.saturating_sub(1));
                return;
            }
            let path = format!(
                "/v2/projects/{project}/ai/files?name={}",
                crate::fmt::encode_uri_component(&name)
            );
            let request = gloo_net::http::Request::post(&path)
                .credentials(web_sys::RequestCredentials::SameOrigin)
                .header("content-type", &media_type)
                .body(file.clone());
            let result = match request {
                Ok(request) => request.send().await,
                Err(error) => {
                    upload_error.set(Some(error.to_string()));
                    uploading.update(|count| *count = count.saturating_sub(1));
                    return;
                }
            };
            match result {
                Ok(response) if response.ok() => match response.json::<AiFile>().await {
                    Ok(file) => {
                        files.update(|files| {
                            files.push(FilePart {
                                url: file.url,
                                media_type: file.media_type,
                                filename: file.filename.or(file.name).unwrap_or(name),
                            })
                        });
                        upload_error.set(None);
                    }
                    Err(error) => upload_error.set(Some(error.to_string())),
                },
                Ok(response) => {
                    let message = response
                        .text()
                        .await
                        .ok()
                        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                        .and_then(|value| {
                            value
                                .get("message")
                                .and_then(|value| value.as_str())
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| format!("Upload failed ({}).", response.status()));
                    upload_error.set(Some(message));
                }
                Err(error) => upload_error.set(Some(error.to_string())),
            }
            uploading.update(|count| *count = count.saturating_sub(1));
        });
    });
    let send = move || {
        if disabled.get_untracked() || busy.get_untracked() {
            return;
        }
        let text = value.get_untracked();
        let used = mentions
            .get_untracked()
            .into_iter()
            .filter(|mention| text.contains(&format!("@{}", mention.label)))
            .collect::<Vec<_>>();
        let files_now = files.get_untracked();
        if text.trim().is_empty() && files_now.is_empty() {
            return;
        }
        on_submit.run(ComposerSubmit {
            text,
            mentions: used,
            files: files_now,
        });
        value.set(String::new());
        mentions.set(Vec::new());
        files.set(Vec::new());
        query.set(None);
    };
    let submit_disabled = Signal::derive(move || {
        disabled.get()
            || uploading.get() > 0
            || (value.get().trim().is_empty() && files.get().is_empty())
    });
    let shown = move || {
        let Some(q) = query.get() else {
            return Vec::new();
        };
        if dismissed.get_untracked() == Some(value.get()) || !q.starts_with(&options_query.get()) {
            return Vec::new();
        }
        options.get()
    };
    let textarea_for_key = textarea;
    view! {
        <div class="ai-composer">
            {move || {
                let list = shown();
                (!list.is_empty()).then(|| view! {
                    <div class="ai-mentions" role="listbox" aria-label="Mention">
                        {list.into_iter().enumerate().map(|(index, option)| {
                            let selected = active.get() == index;
                            let option_for_pick = option.clone();
                            view! {
                                <button type="button" role="option" aria-selected=selected.to_string() class=if selected { "on" } else { "" } on:mousedown=move |event| { event.prevent_default(); pick.run(option_for_pick.clone()); }>
                                    <span class="t">{option.kind.clone()}</span><b>"@"{option.label.clone()}</b><span class="d">{option.detail.clone().unwrap_or_default()}</span>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                })
            }}
            <input node_ref=file_input aria-label="Upload files" type="file" multiple=true accept="image/png,image/jpeg,image/webp,image/gif,.storekit" title="Upload files" style="display:none" on:change=move |event| {
                if let Some(input) = event.target().and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok()) {
                    if let Some(list) = input.files() {
                        let room = 4usize.saturating_sub(files.get_untracked().len());
                        if list.length() as usize > room {
                            upload_error.set(Some("Attach at most 4 files to one message.".to_string()));
                        }
                        for index in 0..list.length().min(room as u32) {
                            if let Some(file) = list.get(index) {
                                upload.run(file);
                            }
                        }
                    }
                    input.set_value("");
                }
            } />
            <form class="ai-input" on:submit=move |event| { event.prevent_default(); send(); }>
                <div data-slot="input-group" role="group">
                    {move || {
                        let files_now = files.get();
                        (!files_now.is_empty()).then(|| view! {
                            <div class="ai-chips">
                                {files_now.into_iter().enumerate().map(|(index, file)| {
                                    let name = file.filename.clone();
                                    let image = file.media_type.starts_with("image/");
                                    view! {
                                        <span class="ai-chip">
                                            {if image {
                                                view! { <img src=file.url.clone() alt="" /> }.into_any()
                                            } else {
                                                view! { <Icon name="code" /> }.into_any()
                                            }}
                                            <span class="n">{name.clone()}</span>
                                            <button type="button" aria-label=format!("Remove {name}") on:click=move |_| {
                                                files.update(|list| {
                                                    if index < list.len() {
                                                        list.remove(index);
                                                    }
                                                });
                                            }><Icon name="close" /></button>
                                        </span>
                                    }
                                }).collect_view()}
                            </div>
                        })
                    }}
                    <div class="contents">
                        <textarea
                            node_ref=textarea_for_key
                            data-slot="input-group-control"
                            name="message"
                            placeholder="Ask about insights or growth opportunities for your apps"
                            aria-label="Ask FullRevenue AI"
                            prop:value=move || value.get()
                            disabled=move || disabled.get()
                            on:input=move |event| {
                                let target = event.target().and_then(|target| target.dyn_into::<web_sys::HtmlTextAreaElement>().ok());
                                let caret = target.as_ref().and_then(|target| target.selection_start().ok().flatten()).unwrap_or(0) as usize;
                                let text = event_target_value(&event);
                                value.set(text.clone());
                                query.set(mention_query(&text, caret));
                                dismissed.set(None);
                            }
                            on:keydown=move |event: web_sys::KeyboardEvent| {
                                let list = shown();
                                if !list.is_empty() {
                                    match event.key().as_str() {
                                        "ArrowDown" => { event.prevent_default(); active.update(|index| *index = (*index + 1) % list.len()); return; }
                                        "ArrowUp" => { event.prevent_default(); active.update(|index| *index = (*index + list.len() - 1) % list.len()); return; }
                                        "Enter" | "Tab" => { event.prevent_default(); if let Some(mention) = list.get(active.get().min(list.len() - 1)).cloned() { pick.run(mention); } return; }
                                        "Escape" => { event.prevent_default(); dismissed.set(Some(value.get_untracked())); query.set(None); return; }
                                        _ => {}
                                    }
                                }
                                if event.key() == "Enter" && !event.shift_key() {
                                    event.prevent_default();
                                    send();
                                }
                            }
                        ></textarea>
                    </div>
                    <div role="group" data-slot="input-group-addon" data-align="block-end" class="ai-addon">
                        <div class="ai-tools">
                            <button type="button" data-slot="button" class="ai-attach" aria-label="Attach image" on:click=move |_| {
                                if let Some(input) = file_input.get_untracked() {
                                    input.click();
                                }
                            }>
                                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"></path></svg>
                                <span>"Attach image"</span>
                            </button>
                            <span class="ai-hint">"Type @ to mention a customer, offering or chart"</span>
                        </div>
                        {move || {
                            if busy.get() {
                                if let Some(on_stop) = on_stop {
                                    view! { <button type="button" data-slot="button" class="ai-send" aria-label="Stop" on:click=move |_| on_stop.run(())><svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="7" y="7" width="10" height="10" rx="1"></rect></svg></button> }.into_any()
                                } else {
                                    view! { <button type="submit" data-slot="button" class="ai-send" aria-label="Submit" disabled=true><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 4v7a4 4 0 0 1-4 4H4"></path><path d="m9 10-5 5 5 5"></path></svg></button> }.into_any()
                                }
                            } else {
                                view! { <button type="submit" data-slot="button" class="ai-send" aria-label="Submit" disabled=submit_disabled><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 4v7a4 4 0 0 1-4 4H4"></path><path d="m9 10-5 5 5 5"></path></svg></button> }.into_any()
                            }
                        }}
                    </div>
                </div>
            </form>
            {move || (uploading.get() > 0 || upload_error.get().is_some()).then(|| view! {
                <div class="banner err" role="alert">
                    {upload_error.get().unwrap_or_else(|| "Uploading…".to_string())}
                </div>
            })}
        </div>
    }
}

fn mention_query(value: &str, caret: usize) -> Option<String> {
    let prefix = &value[..caret.min(value.len())];
    let at = prefix.rfind('@')?;
    if at > 0 && !prefix[..at].chars().last()?.is_whitespace() {
        return None;
    }
    let query = &prefix[at + 1..];
    if query.chars().count() > 40
        || query
            .chars()
            .any(|ch| !(ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':' | '@' | '-')))
    {
        return None;
    }
    Some(query.to_string())
}
/// Starts a conversation from the Overview Ask bar and stores its first answer, then returns the id.
pub async fn start_conversation(project: &str, text: &str) -> Result<String, String> {
    let conversation = api::post::<Conversation, _>(
        &format!("/v2/projects/{project}/ai/conversations"),
        &serde_json::json!({}),
    )
    .await
    .map_err(|failure| failure.message)?;
    send_chat(project, &conversation.id, text).await?;
    Ok(conversation.id)
}

async fn send_chat(project: &str, conversation: &str, text: &str) -> Result<(), String> {
    let id = format!("msg{}", js_sys::Date::now() as i64);
    let body = serde_json::json!({
        "trigger": "submit-message",
        "messageId": id,
        "message": { "id": id, "role": "user", "parts": [{ "type": "text", "text": text }] },
    });
    let request = gloo_net::http::Request::post(&format!(
        "/v2/projects/{project}/ai/conversations/{conversation}/chat"
    ))
    .credentials(web_sys::RequestCredentials::SameOrigin)
    .header("content-type", "application/json")
    .body(body.to_string())
    .map_err(|error| error.to_string())?;
    let response = request.send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        let message = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("The assistant could not answer ({status})."));
        return Err(message);
    }
    Ok(())
}
