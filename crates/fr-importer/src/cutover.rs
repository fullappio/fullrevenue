//! `fullrevenue-cli import plan`, ported from `packages/importer/src/plan.ts`: the cutover steps for
//! one project, with its real app ids and URLs.
//!
//! The plan is pure: the caller passes the target's project, its apps and the import status, and
//! gets the steps. No command it prints carries a key, so a key never lands in shell history.

use serde::{Deserialize, Serialize};

use crate::catalog::{app_identifier, credentials_configured, credentials_needed};
use crate::revenuecat::{ImportStatus, RcApp};

/// The project the plan is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutoverProject {
    pub id: String,
}

/// What the plan needs to know about the target.
#[derive(Debug, Clone, PartialEq)]
pub struct CutoverInput<'a> {
    /// The target server's URL; a trailing slash is dropped.
    pub to: String,
    pub project: CutoverProject,
    pub apps: &'a [RcApp],
    pub rc_project: Option<String>,
    pub status: Option<&'a ImportStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub title: String,
    pub lines: Vec<String>,
}

/// Every URL and id in the plan is the project's own.
pub fn build_cutover_plan(input: &CutoverInput<'_>) -> Vec<PlanStep> {
    let to = input.to.trim_end_matches('/').to_string();
    let project_id = &input.project.id;
    let apple: Vec<&RcApp> = input
        .apps
        .iter()
        .filter(|a| a.app_type == "app_store" || a.app_type == "mac_app_store")
        .collect();
    let google: Vec<&RcApp> = input
        .apps
        .iter()
        .filter(|a| a.app_type == "play_store")
        .collect();
    let rc_project = input
        .rc_project
        .clone()
        .unwrap_or_else(|| "<RevenueCat project id>".into());
    // No keys in printed commands: the CLI asks for them, so they never land in shell history.
    let import_cmd =
        format!("fullrevenue-cli import --from-revenuecat --rc-project {rc_project} --to {to}");
    let mut steps = Vec::new();

    let status = input.status;
    steps.push(PlanStep {
        title: "Import the catalog and customers".into(),
        lines: vec![
            match status {
                Some(s) if s.customers > 0 => {
                    format!("Done: {} customers and {} subscriptions are in FullRevenue project {project_id}.", s.customers, s.subscriptions)
                }
                _ => format!("Run: {import_cmd} (it asks for both secret keys)"),
            },
            "Re-running the same command is safe: it updates what changed and creates nothing twice.".into(),
        ],
    });

    let missing: Vec<String> = input
        .apps
        .iter()
        .flat_map(|app| {
            let Some(need) = credentials_needed(&app.app_type) else {
                return Vec::new();
            };
            if credentials_configured(app) {
                return Vec::new();
            }
            let identifier = app_identifier(app)
                .map(|i| format!(", {i}"))
                .unwrap_or_default();
            vec![format!(
                "{} ({}{identifier}, app id {}): {need}.",
                app.name, app.app_type, app.id
            )]
        })
        .collect();
    let lines = if missing.is_empty() {
        vec!["Every app already has its store credentials.".to_string()]
    } else {
        let mut l = vec![format!("Open {to}, go to Apps, and add:")];
        l.extend(missing.iter().map(|m| format!("- {m}")));
        l
    };
    steps.push(PlanStep {
        title: "Enter the store credentials in FullRevenue".into(),
        lines,
    });

    if let Some(status) = status
        && status.needs_token_refresh > 0
    {
        steps.push(PlanStep {
            title: "Run the import again to look up Google purchase tokens".into(),
            lines: vec![
                format!(
                    "{} Google Play subscriptions have no purchase token yet. With the service account in place, run the import again: FullRevenue looks the tokens up by order id (orders.batchGet).",
                    status.needs_token_refresh
                ),
                "Any left over get their token from the next renewal notification, or when the updated app calls syncPurchases() once.".into(),
            ],
        });
    }

    let mut side = Vec::new();
    for app in &apple {
        side.push(format!(
            "App Store ({}): in App Store Connect > App Information > App Store Server Notifications, set the Production and Sandbox URLs to {to}/v1/notifications/apple/{}",
            app.name, app.id
        ));
        side.push("  Then forward to RevenueCat, so it keeps working for app versions that still call it (copy the Apple notification URL from RevenueCat's app settings):".into());
        side.push(format!(
            "  curl -X POST {to}/v2/projects/{project_id}/apps/{} -H \"Authorization: Bearer <FullRevenue secret key>\" -H \"content-type: application/json\" -d '{{\"app_store\":{{\"notification_forward_url\":\"<RevenueCat Apple notification URL>\"}}}}'",
            app.id
        ));
    }
    for app in &google {
        side.push(format!(
            "Google Play ({}): in Google Cloud > Pub/Sub, open the topic set in Play Console > Monetization setup and add a push subscription to {to}/v1/notifications/google/{}",
            app.name, app.id
        ));
        side.push("  RevenueCat's own subscription on the same topic keeps receiving every notification, so nothing needs forwarding.".into());
    }
    if apple.is_empty() && google.is_empty() {
        side.push("No App Store or Google Play apps in this project.".into());
    }
    side.push("Do not add webhooks in FullRevenue yet: RevenueCat still sends yours, and both would fire for the same purchase.".into());
    steps.push(PlanStep {
        title: "Run side by side: store notifications to FullRevenue, forwarded to RevenueCat"
            .into(),
        lines: side,
    });

    steps.push(PlanStep {
        title: "Ship an app update that talks to FullRevenue".into(),
        lines: vec![
            "Set the proxy URL before configuring the SDK. The API keys stay the same (the import kept them).".into(),
            format!("- iOS (Swift): Purchases.proxyURL = URL(string: \"{to}\")!"),
            format!("- Android (Kotlin): Purchases.proxyURL = URL(\"{to}\")"),
            format!("- React Native: await Purchases.setProxyURL(\"{to}\")"),
            format!("- Flutter: await Purchases.setProxyURL(\"{to}\");"),
            format!(
                "- Web (purchases-js): Purchases.configure({{ apiKey, appUserId, httpConfig: {{ proxyURL: \"{to}\" }}, flags: {{ collectAnalyticsEvents: false }} }})"
            ),
            format!("- Capacitor: await Purchases.setProxyURL({{ url: \"{to}\" }});"),
            format!("- Kotlin Multiplatform: Purchases.proxyURL = \"{to}\""),
            format!("- Unity: on the Purchases component, set Proxy URL (under Advanced) to {to}"),
            format!("- Cordova: Purchases.setProxyURL(\"{to}\");"),
            "Do not turn on enforced entitlement verification with the stock SDKs: FullRevenue cannot sign with RevenueCat's key, so checks report FAILED (informational mode, the iOS and Android default, still grants access). Our SDK forks carry FullRevenue's key and verify normally.".into(),
            "On Android, call Purchases.sharedInstance.syncPurchases() once after the update, so any missing Google purchase token arrives.".into(),
        ],
    });

    steps.push(PlanStep {
        title: "Keep FullRevenue current while old app versions still call RevenueCat".into(),
        lines: vec![
            format!("Re-run the import daily until old versions fade out: {import_cmd}"),
            format!(
                "Check the result: fullrevenue-cli import verify --rc-project {rc_project} --to {to}"
            ),
        ],
    });

    let mut finish =
        vec!["When verify shows no differences and old app versions are negligible:".to_string()];
    finish.extend(apple.iter().map(|a| {
        format!(
            "- Remove the forwarding URL of {} (set notification_forward_url to null).",
            a.name
        )
    }));
    finish.push(
        "- Create your webhooks in FullRevenue, then turn off the webhooks in RevenueCat.".into(),
    );
    finish.push(
        "- Switch dashboards, alerts and internal tools to FullRevenue's REST API (same v2 shapes)."
            .into(),
    );
    steps.push(PlanStep {
        title: "Finish the cutover".into(),
        lines: finish,
    });
    steps
}

/// Numbered steps, three-space indented lines, blank line between steps (`formatPlan`).
pub fn format_plan(steps: &[PlanStep]) -> String {
    steps
        .iter()
        .enumerate()
        .map(|(i, step)| {
            std::iter::once(format!("{}. {}", i + 1, step.title))
                .chain(step.lines.iter().map(|l| format!("   {l}")))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revenuecat::{AppStoreBlock, StorePackageBlock};

    fn apps() -> Vec<RcApp> {
        vec![
            RcApp {
                id: "app_ios".into(),
                name: "Scanner iOS".into(),
                app_type: "app_store".into(),
                app_store: Some(AppStoreBlock {
                    bundle_id: Some("com.example.scanner".into()),
                    subscription_key_configured: Some(true),
                    ..AppStoreBlock::default()
                }),
                ..RcApp::default()
            },
            RcApp {
                id: "app_play".into(),
                name: "Scanner Android".into(),
                app_type: "play_store".into(),
                play_store: Some(StorePackageBlock {
                    package_name: Some("com.example.scanner".into()),
                    play_service_account_credentials_configured: Some(false),
                }),
                ..RcApp::default()
            },
            RcApp {
                id: "app_new".into(),
                name: "Scanner Pro iOS".into(),
                app_type: "app_store".into(),
                app_store: Some(AppStoreBlock {
                    bundle_id: Some("com.example.scannerpro".into()),
                    subscription_key_configured: Some(false),
                    ..AppStoreBlock::default()
                }),
                ..RcApp::default()
            },
        ]
    }

    #[test]
    fn the_plan_names_notification_urls_and_missing_credentials() {
        let apps = apps();
        let status = ImportStatus {
            customers: 14,
            subscriptions: 9,
            needs_token_refresh: 1,
            ..ImportStatus::default()
        };
        let input = CutoverInput {
            to: "https://fr.example.com".into(),
            project: CutoverProject {
                id: "proj_1".into(),
            },
            apps: &apps,
            rc_project: Some("projRC1234".into()),
            status: Some(&status),
        };
        let text = format_plan(&build_cutover_plan(&input));
        assert!(text.contains("https://fr.example.com/v1/notifications/apple/app_ios"));
        assert!(text.contains("https://fr.example.com/v1/notifications/google/app_play"));
        assert!(text.contains("notification_forward_url"));
        assert!(text.contains("1 Google Play subscriptions have no purchase token yet"));
        assert!(text.contains("Scanner Pro iOS (app_store, com.example.scannerpro, app id app_new): the App Store In-App Purchase key"));
        assert!(
            text.contains(
                "Done: 14 customers and 9 subscriptions are in FullRevenue project proj_1."
            )
        );
        assert!(!text.contains("--rc-key"));
        assert!(!text.contains("--to-key"));
    }

    #[test]
    fn every_sdk_gets_its_proxy_line_and_a_trailing_slash_is_dropped() {
        let apps = apps();
        let input = CutoverInput {
            to: "https://fr.example.com/".into(),
            project: CutoverProject {
                id: "proj_1".into(),
            },
            apps: &apps,
            rc_project: Some("p".into()),
            status: None,
        };
        let text = format_plan(&build_cutover_plan(&input));
        for line in [
            "- iOS (Swift): Purchases.proxyURL = URL(string: \"https://fr.example.com\")!",
            "- Android (Kotlin): Purchases.proxyURL = URL(\"https://fr.example.com\")",
            "- React Native: await Purchases.setProxyURL(\"https://fr.example.com\")",
            "- Flutter: await Purchases.setProxyURL(\"https://fr.example.com\");",
            "- Web (purchases-js): Purchases.configure({ apiKey, appUserId, httpConfig: { proxyURL: \"https://fr.example.com\" }, flags: { collectAnalyticsEvents: false } })",
            "- Capacitor: await Purchases.setProxyURL({ url: \"https://fr.example.com\" });",
            "- Kotlin Multiplatform: Purchases.proxyURL = \"https://fr.example.com\"",
            "- Unity: on the Purchases component, set Proxy URL (under Advanced) to https://fr.example.com",
            "- Cordova: Purchases.setProxyURL(\"https://fr.example.com\");",
        ] {
            assert!(text.contains(line), "missing {line}");
        }
        assert!(!text.contains("https://fr.example.com/\""));
        assert!(text.contains("Run: fullrevenue-cli import --from-revenuecat --rc-project p --to https://fr.example.com (it asks for both secret keys)"));
        assert!(
            text.contains(
                "fullrevenue-cli import verify --rc-project p --to https://fr.example.com"
            )
        );
        assert!(!text.contains("--rc-key"));
        assert!(!text.contains("--to-key"));
    }

    #[test]
    fn a_project_without_store_apps_says_so() {
        let input = CutoverInput {
            to: "https://fr.example.com".into(),
            project: CutoverProject { id: "p".into() },
            apps: &[],
            rc_project: None,
            status: None,
        };
        let steps = build_cutover_plan(&input);
        assert!(steps.iter().any(|s| {
            s.lines
                .iter()
                .any(|l| l == "No App Store or Google Play apps in this project.")
        }));
        assert!(steps.iter().any(|s| {
            s.lines
                .iter()
                .any(|l| l.contains("--rc-project <RevenueCat project id>"))
        }));
    }
}
