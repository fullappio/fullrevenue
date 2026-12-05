//! The move's state file and reports, ported from `packages/importer/src/move/core.ts`.
//!
//! `runMove` itself is a step machine over two HTTP clients, which stays in the CLI. What is pure
//! is the state an interrupted move resumes from (`MoveState`), the files it has applied, and the
//! three reports a move prints: the dry run plan, the verification table and the finish report.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::{ArchiveFileEntry, Manifest};
use crate::plan::Plan;

/// Where a move is (`phase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Export,
    Plan,
    Copy,
    Members,
    Verify,
    Paused,
    Finish,
    Done,
}

/// `copy`: copy and verify (the source keeps serving). `finish`: pause, copy again, verify, go
/// live, forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MoveMode {
    Copy,
    Finish,
}

/// `project_moves.state`: what an interrupted move resumes from. No secret is kept here: the
/// passphrase lives in memory only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveState {
    pub version: u32,
    pub source: String,
    pub target: String,
    pub mode: MoveMode,
    pub dry_run: bool,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_at: Option<i64>,
    /// Files the target has applied, by name → SHA-256.
    pub done: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<Vec<MoveVerifyTable>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<FinishReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The move state's version.
pub const MOVE_STATE_VERSION: u32 = 1;

pub fn new_move_state(
    source: impl Into<String>,
    target: impl Into<String>,
    mode: MoveMode,
    dry_run: bool,
) -> MoveState {
    MoveState {
        version: MOVE_STATE_VERSION,
        source: source.into(),
        target: target.into(),
        mode,
        dry_run,
        phase: if mode == MoveMode::Finish {
            Phase::Paused
        } else {
            Phase::Export
        },
        project_id: None,
        export_id: None,
        import_id: None,
        paused_at: None,
        done: BTreeMap::new(),
        plan: None,
        verify: None,
        report: None,
        error: None,
    }
}

/// Every file of a manifest, table files and secrets, in manifest order.
pub fn manifest_files(manifest: &Manifest) -> Vec<&ArchiveFileEntry> {
    manifest.tables.iter().flat_map(|t| t.all_files()).collect()
}

/// One table's verification on the target (`verify` step).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveVerifyTable {
    pub name: String,
    pub source_rows: u64,
    pub target_rows: u64,
    /// Rows written on the source while it was exported whose parent row (a new customer) the
    /// archive lacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_rows: Option<u64>,
    pub source_checksum: String,
    pub target_checksum: String,
    #[serde(rename = "match")]
    pub matches: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookRef {
    pub id: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRef {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub app_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRef {
    pub email: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationUrl {
    pub app_id: String,
    pub app_name: String,
    pub store: String,
    pub url: String,
    #[serde(rename = "where")]
    pub where_: String,
}

/// What the target says when the project is live there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishReport {
    pub project_id: String,
    #[serde(default)]
    pub webhooks_with_new_secrets: Vec<WebhookRef>,
    #[serde(default)]
    pub apps_needing_credentials: Vec<AppRef>,
    #[serde(default)]
    pub members_added: Vec<MemberRef>,
    #[serde(default)]
    pub members_to_invite: Vec<MemberRef>,
    #[serde(default)]
    pub notification_urls: Vec<NotificationUrl>,
    /// Custom domains to verify again on the new server (a new TXT value, the CNAME pointing there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains_to_verify: Option<Vec<String>>,
}

impl NotificationUrl {
    /// The JSON field is `where`, which is a Rust keyword.
    fn where_text(&self) -> &str {
        &self.where_
    }
}

/// The verification table, as `formatVerify` in `move/core.ts` prints it.
pub fn format_verify(tables: &[MoveVerifyTable]) -> String {
    let bad = tables.iter().filter(|t| !t.matches).count();
    let mut lines = vec![format!(
        "{:<32} {:>10} {:>10}  Checksum",
        "Table", "Source", "Target"
    )];
    for t in tables
        .iter()
        .filter(|t| t.source_rows > 0 || t.target_rows > 0 || !t.matches)
    {
        let skipped = match t.skipped_rows.unwrap_or(0) {
            0 => String::new(),
            n => format!(" ({n} left out: created during the export)"),
        };
        lines.push(format!(
            "{:<32} {:>10} {:>10}  {}{skipped}",
            t.name,
            t.source_rows,
            t.target_rows,
            if t.matches { "match" } else { "DIFFERENT" }
        ));
    }
    lines.push(String::new());
    lines.push(if bad > 0 {
        format!("{bad} table(s) differ.")
    } else {
        format!("All {} tables match.", tables.len())
    });
    lines.join("\n")
}

/// The finish report, as `formatFinish` in `move/core.ts` prints it.
pub fn format_finish(report: &FinishReport, source: &str, target: &str) -> String {
    let mut out = vec![
        format!(
            "Moved. Project {} now lives on {target}; {source} forwards its traffic there.",
            report.project_id
        ),
        String::new(),
    ];
    out.push("Next steps:".into());
    out.push(format!(
        "  1. Point your app at the new server when you ship your next update: Purchases.proxyURL = \"{target}\" (until then the old server forwards)."
    ));
    if !report.notification_urls.is_empty() {
        out.push("  2. Change the store notification URLs (until then the old server forwards each notification):".into());
        for n in &report.notification_urls {
            out.push(format!(
                "     - {} ({}): {}\n       {}",
                n.app_name,
                n.store,
                n.url,
                n.where_text()
            ));
        }
    }
    if !report.apps_needing_credentials.is_empty() {
        out.push(format!(
            "  - Enter the store credentials again for: {}.",
            report
                .apps_needing_credentials
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !report.webhooks_with_new_secrets.is_empty() {
        out.push(format!(
            "  - These webhooks have new signing secrets (copy them from the dashboard): {}.",
            report
                .webhooks_with_new_secrets
                .iter()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !report.members_to_invite.is_empty() {
        out.push(format!(
            "  - Invite these collaborators on the new server: {}.",
            report
                .members_to_invite
                .iter()
                .map(|m| format!("{} ({})", m.email, m.role))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(domains) = &report.domains_to_verify
        && !domains.is_empty()
    {
        out.push(format!(
            "  - Verify your custom domain again on the new server (Project settings → Domains shows its TXT value; point the CNAME there): {}.",
            domains.join(", ")
        ));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_copy_starts_at_export_and_a_finish_at_paused() {
        let copy = new_move_state("http://old.test", "https://new.test", MoveMode::Copy, false);
        assert_eq!(copy.phase, Phase::Export);
        assert_eq!(copy.version, 1);
        assert_eq!(copy.done, BTreeMap::new());
        let finish = new_move_state(
            "http://old.test",
            "https://new.test",
            MoveMode::Finish,
            true,
        );
        assert_eq!(finish.phase, Phase::Paused);
        assert!(finish.dry_run);
        let json = serde_json::to_value(&finish).unwrap();
        assert_eq!(json["mode"], "finish");
        assert_eq!(json["phase"], "paused");
        assert_eq!(json["dryRun"], true);
        assert!(json.get("exportId").is_none());
    }

    #[test]
    fn the_verification_table_names_the_tables_that_differ() {
        let tables = vec![
            MoveVerifyTable {
                name: "customers".into(),
                source_rows: 14,
                target_rows: 14,
                skipped_rows: None,
                source_checksum: "a".repeat(64),
                target_checksum: "a".repeat(64),
                matches: true,
            },
            MoveVerifyTable {
                name: "events".into(),
                source_rows: 3,
                target_rows: 2,
                skipped_rows: Some(1),
                source_checksum: "b".repeat(64),
                target_checksum: "c".repeat(64),
                matches: false,
            },
        ];
        let text = format_verify(&tables);
        let header = text.lines().next().unwrap();
        assert!(header.starts_with("Table "));
        assert!(header.ends_with("Source     Target  Checksum"));
        assert!(
            text.lines()
                .any(|l| l.starts_with("customers ") && l.ends_with("14         14  match"))
        );
        assert!(text.lines().any(|l| l.starts_with("events ")
            && l.ends_with("3          2  DIFFERENT (1 left out: created during the export)")));
        assert!(text.ends_with("1 table(s) differ."));
        assert!(format_verify(&tables[..1]).ends_with("All 1 tables match."));
    }

    #[test]
    fn the_finish_report_lists_the_next_steps() {
        let report = FinishReport {
            project_id: "proj_1".into(),
            webhooks_with_new_secrets: vec![WebhookRef {
                id: "wh_1".into(),
                name: "Slack".into(),
                url: "https://example.com/hook".into(),
            }],
            apps_needing_credentials: vec![AppRef {
                id: "app_ios".into(),
                name: "Scanner iOS".into(),
                app_type: "app_store".into(),
            }],
            members_added: vec![],
            members_to_invite: vec![MemberRef {
                email: "owner@example.com".into(),
                role: "admin".into(),
            }],
            notification_urls: vec![NotificationUrl {
                app_id: "app_ios".into(),
                app_name: "Scanner iOS".into(),
                store: "app_store".into(),
                url: "https://new.test/v1/notifications/apple/app_ios".into(),
                where_: "App Store Connect → your app".into(),
            }],
            domains_to_verify: Some(vec!["scanner.example.com".into()]),
        };
        let text = format_finish(&report, "http://old.test", "https://new.test");
        assert!(text.starts_with("Moved. Project proj_1 now lives on https://new.test; http://old.test forwards its traffic there."));
        assert!(text.contains("Purchases.proxyURL = \"https://new.test\""));
        assert!(text.contains("App Store Connect → your app"));
        assert!(text.contains("Enter the store credentials again for: Scanner iOS."));
        assert!(text.contains("Slack."));
        assert!(text.contains("owner@example.com (admin)"));
        assert!(text.contains("scanner.example.com"));
    }
}
