//! The signed-in session, shared by every page: `/auth/config` once at start, `/auth/me` when a page
//! needs the account (it answers 401 when signed out, so it is only asked once the config says
//! `signed_in: true`, exactly like `apps/dashboard/src/main.tsx`).
//!
//! It is a plain `Copy` struct of signals, handed down with `provide_context`, so every component can
//! read the account without prop drilling and without a second `/auth/me`.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError, AuthConfig, Me};

#[derive(Clone, Copy)]
pub struct Session {
    pub config: RwSignal<Option<AuthConfig>>,
    pub config_loading: RwSignal<bool>,
    pub config_error: RwSignal<Option<String>>,
    /// `/auth/config`'s `signed_in`, then true as soon as a sign-in stored `/auth/me`: the config
    /// answer is from before the login and must not send a fresh session back to the sign-in page.
    pub signed_in: RwSignal<bool>,
    pub me: RwSignal<Option<Me>>,
    pub me_loading: RwSignal<bool>,
    pub me_error: RwSignal<Option<ApiError>>,
}

impl Session {
    pub fn new() -> Self {
        let session = Self {
            config: RwSignal::new(None),
            config_loading: RwSignal::new(false),
            config_error: RwSignal::new(None),
            signed_in: RwSignal::new(false),
            me: RwSignal::new(None),
            me_loading: RwSignal::new(false),
            me_error: RwSignal::new(None),
        };
        session.reload_config();
        session
    }

    /// `GET /auth/config`, the first request of every page load.
    pub fn reload_config(self) {
        self.config_loading.set(true);
        spawn_local(async move {
            match api::get::<AuthConfig>("/auth/config").await {
                Ok(config) => {
                    if config.signed_in.unwrap_or(false) {
                        self.signed_in.set(true);
                    }
                    self.config.set(Some(config));
                    self.config_error.set(None);
                }
                Err(error) => self.config_error.set(Some(error.message)),
            }
            self.config_loading.set(false);
        });
    }

    /// `GET /auth/me` once; a second call while it runs or after it answers is a no-op.
    pub fn ensure_me(self) {
        if self.me.get_untracked().is_some() || self.me_loading.get_untracked() {
            return;
        }
        self.me_loading.set(true);
        spawn_local(async move {
            match api::get::<Me>("/auth/me").await {
                Ok(me) => {
                    self.me_error.set(None);
                    self.set_me(me);
                }
                Err(error) => self.me_error.set(Some(error)),
            }
            self.me_loading.set(false);
        });
    }

    pub fn signed_in(self) -> bool {
        self.signed_in.get()
    }

    /// Stores a fresh `/auth/me`: the session is live from now on, whatever `/auth/config` said
    /// before the sign-in.
    pub fn set_me(self, me: Me) {
        self.signed_in.set(true);
        self.me.set(Some(me));
    }

    /// Signs out and reloads the page, so no cached project data stays in memory
    /// (`signOut` in `components/Shell.tsx`).
    pub fn sign_out(self) {
        spawn_local(async move {
            let _ = api::post_empty::<serde_json::Value>("/auth/logout").await;
            self.signed_in.set(false);
            self.me.set(None);
            if let Some(window) = web_sys::window() {
                let _ = window.location().set_href("/login");
            }
        });
    }
}

/// Where a signed-in account lands: its first project's Overview, or New project.
pub fn home_path(me: &Me) -> String {
    match me.projects.first() {
        Some(project) => format!("/projects/{}/overview", project.id),
        None => "/projects/new".to_string(),
    }
}
