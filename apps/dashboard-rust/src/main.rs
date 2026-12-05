//! FullRevenue's dashboard, rewritten in Rust: a Leptos 0.8 client-side WASM app served by Trunk.
//!
//! Routes so far: `/login`, `/signup`, `/` (redirect) and `/projects/:id/overview`; anything else
//! goes back to `/`, as in `apps/dashboard/src/main.tsx`. The markup, class names and CSS are those
//! of the React dashboard (`apps/dashboard`), which stays the reference while this one grows.

mod api;
mod components;
mod fmt;
mod pages;
mod session;

use leptos::prelude::*;
use leptos_router::components::{Redirect, Route, Router, Routes};
use leptos_router::hooks::use_navigate;
use leptos_router::path;
use leptos_router::NavigateOptions;

use crate::pages::account_appearance::{AccountDateRegionPage, AccountInterfacePage};
use crate::pages::account_general::AccountGeneralPage;
use crate::pages::account_notifications::AccountNotificationsPage;
use crate::pages::account_security::AccountSecurityPage;
use crate::pages::ads::AdsOverviewPage;
use crate::pages::ads_admob::{AdMobPage, AppleAdsPage};
use crate::pages::ads_rewards::RewardsPage;
use crate::pages::ai::AssistantPage;
use crate::pages::api_keys::ApiKeysPage;
use crate::pages::app_detail::AppDetailPage;
use crate::pages::apps::AppsPage;
use crate::pages::attribution::AttributionPage;
use crate::pages::auth_page::AuthSettingsPage;
use crate::pages::benchmarks::BenchmarksPage;
use crate::pages::billing::BillingPage;
use crate::pages::catalog_currencies::VirtualCurrenciesPage;
use crate::pages::catalog_entitlement_detail::EntitlementDetailPage;
use crate::pages::catalog_entitlements::EntitlementsPage;
use crate::pages::catalog_offering_detail::OfferingDetailPage;
use crate::pages::catalog_offering_editor::OfferingEditorPage;
use crate::pages::catalog_offerings::OfferingsPage;
use crate::pages::catalog_product_detail::ProductDetailPage;
use crate::pages::catalog_product_editor::ProductEditorPage;
use crate::pages::catalog_products::ProductsPage;
use crate::pages::charts::ChartsPage;
use crate::pages::customer_detail::CustomerDetailPage;
use crate::pages::customers::CustomersPage;
use crate::pages::deep_links::DeepLinksPage;
use crate::pages::experiments::ExperimentsPage;
use crate::pages::exports::{ExportDetailPage, ExportNewPage, ExportsListPage};
use crate::pages::funnels::FunnelsPage;
use crate::pages::integrations::IntegrationsPage;
use crate::pages::lifecycle_customer_center::CustomerCenterPage;
use crate::pages::lifecycle_payment_recovery::PaymentRecoveryPage;
use crate::pages::lifecycle_refund_control::RefundControlPage;
use crate::pages::lifecycle_retention::RetentionPage;
use crate::pages::lifecycle_support::SupportPage;
use crate::pages::lifecycle_winback::WinbackListPage;
use crate::pages::login::LoginPage;
use crate::pages::new_project::NewProjectPage;
use crate::pages::onboardings::OnboardingsPage;
use crate::pages::overview::OverviewPage;
use crate::pages::partner::PartnerIntegrationPage;
use crate::pages::paywall_editor::PaywallEditorPage;
use crate::pages::paywall_gallery::PaywallGalleryPage;
use crate::pages::paywalls::PaywallsPage;
use crate::pages::receive_project::ReceiveProjectPage;
use crate::pages::settings::ProjectSettingsPage;
use crate::pages::shell::ServerUnavailable;
use crate::pages::support_apps::ZendeskPage;
use crate::pages::targeting::TargetingPage;
use crate::pages::web::WebPage;
use crate::pages::web_discounts::WebDiscountsPage;
use crate::pages::webhook_form::{WebhookEditPage, WebhookNewPage};
use crate::pages::webhooks::{WebhookDetailPage, WebhooksPage};
use crate::session::{home_path, Session};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let session = Session::new();
    provide_context(session);
    view! {
        <Router>
            <Routes fallback=|| view! { <NotFound /> }>
                <Route path=path!("/") view=HomeRedirect />
                <Route path=path!("/account") view=|| view! { <Redirect path="/account/general" /> } />
                <Route path=path!("/account/general") view=AccountGeneralPage />
                <Route path=path!("/account/billing") view=BillingPage />
                <Route path=path!("/account/security") view=AccountSecurityPage />
                <Route path=path!("/account/notifications") view=AccountNotificationsPage />
                <Route path=path!("/account/interface") view=AccountInterfacePage />
                <Route path=path!("/account/date-and-region") view=AccountDateRegionPage />
                <Route path=path!("/login") view=|| view! { <LoginPage /> } />
                <Route path=path!("/projects/new") view=NewProjectPage />
                <Route path=path!("/projects/receive") view=ReceiveProjectPage />
                <Route path=path!("/signup") view=|| view! { <LoginPage signup=true /> } />
                <Route path=path!("/projects/:id/overview") view=OverviewPage />
                <Route path=path!("/projects/:id/ai") view=AssistantPage />
                <Route path=path!("/projects/:id/ai/:conversation_id") view=AssistantPage />
                <Route path=path!("/projects/:id/customers") view=CustomersPage />
                <Route path=path!("/projects/:id/customers/:user_id") view=CustomerDetailPage />
                <Route path=path!("/projects/:id/apps") view=AppsPage />
                <Route path=path!("/projects/:id/apps/:app_id") view=AppDetailPage />
                <Route path=path!("/projects/:id/api-keys") view=ApiKeysPage />
                <Route path=path!("/projects/:id/web") view=WebPage />
                <Route path=path!("/projects/:id/web-discounts") view=WebDiscountsPage />
                <Route path=path!("/projects/:id/funnels") view=FunnelsPage />
                <Route path=path!("/projects/:id/funnels/:funnel_id") view=FunnelsPage />
                <Route path=path!("/projects/:id/lifecycle/customer-center") view=CustomerCenterPage />
                <Route path=path!("/projects/:id/lifecycle/support") view=SupportPage />
                <Route path=path!("/projects/:id/lifecycle/retention") view=RetentionPage />
                <Route path=path!("/projects/:id/lifecycle/refund-control") view=RefundControlPage />
                <Route path=path!("/projects/:id/lifecycle/payment-recovery") view=PaymentRecoveryPage />
                <Route path=path!("/projects/:id/lifecycle/winback") view=WinbackListPage />
                <Route path=path!("/projects/:id/lifecycle/winback/new") view=WinbackListPage />
                <Route path=path!("/projects/:id/lifecycle/winback/:campaign_id") view=WinbackListPage />
                <Route path=path!("/projects/:id/attribution") view=AttributionPage />
                <Route path=path!("/projects/:id/benchmarks") view=BenchmarksPage />
                <Route path=path!("/projects/:id/targeting") view=TargetingPage />
                <Route path=path!("/projects/:id/experiments") view=ExperimentsPage />
                <Route path=path!("/projects/:id/experiments/new") view=ExperimentsPage />
                <Route path=path!("/projects/:id/experiments/:experiment_id") view=ExperimentsPage />
                <Route path=path!("/projects/:id/experiments/:experiment_id/edit") view=ExperimentsPage />
                <Route path=path!("/projects/:id/ads") view=AdsOverviewPage />
                <Route path=path!("/projects/:id/ads/rewards") view=RewardsPage />
                <Route path=path!("/projects/:id/integrations/admob") view=AdMobPage />
                <Route path=path!("/projects/:id/integrations/apple_search_ads") view=AppleAdsPage />
                <Route path=path!("/projects/:id/integrations/zendesk") view=ZendeskPage />
                <Route path=path!("/projects/:id/charts") view=ChartsPage />
                <Route path=path!("/projects/:id/charts/:chart") view=ChartsPage />
                <Route path=path!("/projects/:id/auth") view=AuthSettingsPage />
                <Route path=path!("/projects/:id/integrations") view=IntegrationsPage />
                <Route path=path!("/projects/:id/paywalls") view=PaywallsPage />
                <Route path=path!("/projects/:id/paywalls/templates") view=PaywallGalleryPage />
                <Route path=path!("/projects/:id/paywalls/:paywall_id") view=PaywallEditorPage />
                <Route path=path!("/projects/:id/onboardings") view=OnboardingsPage />
                <Route path=path!("/projects/:id/onboardings/:onboarding_id") view=OnboardingsPage />
                <Route path=path!("/projects/:id/deep-links") view=DeepLinksPage />
                <Route path=path!("/projects/:id/settings") view=ProjectSettingsPage />
                <Route path=path!("/projects/:id/settings/:tab") view=ProjectSettingsPage />
                <Route path=path!("/projects/:id/integrations/webhooks") view=WebhooksPage />
                <Route path=path!("/projects/:id/integrations/webhooks/new") view=WebhookNewPage />
                <Route path=path!("/projects/:id/integrations/webhooks/:webhook_id/edit") view=WebhookEditPage />
                <Route path=path!("/projects/:id/integrations/exports") view=ExportsListPage />
                <Route path=path!("/projects/:id/integrations/exports/new") view=ExportNewPage />
                <Route path=path!("/projects/:id/integrations/exports/:export_id") view=ExportDetailPage />
                <Route path=path!("/projects/:id/integrations/webhooks/:webhook_id") view=WebhookDetailPage />
                <Route path=path!("/projects/:id/integrations/:type") view=PartnerIntegrationPage />
                <Route path=path!("/projects/:id/product-catalog/offerings") view=OfferingsPage />
                <Route path=path!("/projects/:id/product-catalog/offerings/new") view=OfferingEditorPage />
                <Route path=path!("/projects/:id/product-catalog/offerings/:offering_id") view=OfferingDetailPage />
                <Route path=path!("/projects/:id/product-catalog/offerings/:offering_id/edit") view=OfferingEditorPage />
                <Route path=path!("/projects/:id/product-catalog/products") view=ProductsPage />
                <Route path=path!("/projects/:id/product-catalog/products/:product_id") view=ProductDetailPage />
                <Route path=path!("/projects/:id/product-catalog/product-editor") view=ProductEditorPage />
                <Route path=path!("/projects/:id/product-catalog/entitlements") view=EntitlementsPage />
                <Route path=path!("/projects/:id/product-catalog/entitlements/:entitlement_id") view=EntitlementDetailPage />
                <Route path=path!("/projects/:id/product-catalog/virtual-currencies") view=VirtualCurrenciesPage />
            </Routes>
        </Router>
    }
}

/// `/`: asks `/auth/config` first, then opens the first project or the sign-in page
/// (`Home` in `apps/dashboard/src/main.tsx`).
#[component]
fn HomeRedirect() -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let moved = RwSignal::new(false);
    Effect::new(move |_| {
        if moved.get_untracked() {
            return;
        }
        let Some(_config) = session.config.get() else {
            return;
        };
        if session.signed_in() {
            session.ensure_me();
            if let Some(me) = session.me.get() {
                moved.set(true);
                navigate(
                    &home_path(&me),
                    NavigateOptions {
                        replace: true,
                        ..Default::default()
                    },
                );
            }
        } else {
            moved.set(true);
            navigate(
                "/login",
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    view! { {move || session.config_error.get().map(|_| view! { <ServerUnavailable /> })} }
}

/// Unknown paths go back to `/` (`<Route path="*" element={<Navigate to="/" replace />} />`).
#[component]
fn NotFound() -> impl IntoView {
    let navigate = use_navigate();
    Effect::new(move |_| {
        navigate(
            "/",
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });
}
