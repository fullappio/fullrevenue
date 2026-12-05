//! What loading an archive would do, ported from `planImport` and the first half of `beginImport`
//! in `apps/server/src/services/archive/import.ts`.
//!
//! The database lookups stay in the adapter: it hands this module a [`TargetState`] (the existing
//! project, the SDK keys and web addresses already taken, the row counts it may show) and gets
//! back the conflicts, the dry run table and whether loading may start.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::ImportError;
use crate::manifest::Manifest;

/// The project with the archive's id that the target already has, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingProject {
    pub id: String,
    pub name: Option<String>,
    /// `None` (live), `paused`, `forwarded` or `incoming`.
    pub move_state: Option<String>,
    /// This import created it (its import token loaded the rows), so loading resumes over it.
    pub created_by_import: bool,
    /// The importing user is an admin of it, so counts and its move state may be shown.
    pub user_is_admin: bool,
}

/// What the target looks like right now, as the adapter found it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetState {
    pub existing: Option<ExistingProject>,
    /// SDK public keys another project on this server already uses.
    pub taken_public_keys: Vec<String>,
    pub web_slug_taken: bool,
    pub verified_slug_taken: bool,
    /// Rows per table now (filled only when the caller may see the project).
    pub target_rows: BTreeMap<String, u64>,
}

impl TargetState {
    /// Whether this import may see the existing project's rows and state.
    pub fn visible(&self) -> bool {
        self.existing
            .as_ref()
            .is_some_and(|e| e.created_by_import || e.user_is_admin)
    }
}

/// One row of the dry run table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTable {
    pub name: String,
    pub archive_rows: u64,
    pub target_rows: u64,
}

/// The project the plan is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanProject {
    pub id: String,
    pub name: Option<String>,
    pub exists: bool,
    pub state: Option<String>,
}

/// What loading this archive would do (`POST /v2/imports` with `dry_run`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub project: PlanProject,
    pub conflicts: Vec<String>,
    pub needs_replace: bool,
    pub tables: Vec<PlanTable>,
    pub secrets_included: bool,
}

/// Builds the plan. A conflict with another project on this server is reported, never resolved;
/// a moved-away copy is replaceable (`needs_replace`).
pub fn plan_import(manifest: &Manifest, target: &TargetState) -> Result<Plan, ImportError> {
    crate::manifest::check_manifest(manifest)?;
    let project_id = &manifest.project.id;
    let existing = target.existing.as_ref();
    let mine = existing.is_some_and(|e| e.created_by_import);
    let visible = target.visible();
    let mut conflicts = Vec::new();
    if let Some(e) = existing
        && !mine
        && e.move_state.as_deref() != Some("forwarded")
    {
        conflicts.push(format!(
            "A project with id {project_id} already exists on this server and is not a moved-away copy. Delete it first, or move into another server."
        ));
    }
    for key in manifest.public_keys() {
        if target.taken_public_keys.iter().any(|k| k == key) {
            let shown: String = key.chars().take(12).collect();
            conflicts.push(format!(
                "The SDK key {shown}… is used by another project on this server."
            ));
        }
    }
    if let Some(slug) = manifest
        .summary
        .as_ref()
        .and_then(|s| s.web_slug.as_deref())
        && target.web_slug_taken
    {
        conflicts.push(format!(
            "The web address /{slug} is taken by another project on this server."
        ));
    }
    if let Some(slug) = manifest
        .summary
        .as_ref()
        .and_then(|s| s.verified_slug.as_deref())
        && target.verified_slug_taken
    {
        conflicts.push(format!(
            "The Verified Metrics address {slug} is taken by another project on this server."
        ));
    }
    let needs_replace = existing.is_some()
        && !mine
        && existing.is_some_and(|e| e.move_state.as_deref() == Some("forwarded"));
    let tables = manifest
        .tables
        .iter()
        .map(|t| PlanTable {
            name: t.name.clone(),
            archive_rows: t.rows,
            target_rows: if existing.is_some() && visible {
                target.target_rows.get(&t.name).copied().unwrap_or(0)
            } else {
                0
            },
        })
        .collect();
    Ok(Plan {
        project: PlanProject {
            id: project_id.clone(),
            name: manifest.project.name.clone(),
            exists: existing.is_some(),
            state: if visible {
                existing.and_then(|e| e.move_state.clone())
            } else {
                None
            },
        },
        conflicts,
        needs_replace,
        tables,
        secrets_included: manifest.secrets.included,
    })
}

/// What the caller asked `begin` to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BeginOptions<'a> {
    /// Replace the moved-away copy the target still has.
    pub replace: bool,
    /// The export passphrase, when the archive has encrypted secrets.
    pub passphrase: Option<&'a str>,
}

/// The preconditions of `beginImport`: the archive may not start loading until these hold.
pub fn check_begin(
    manifest: &Manifest,
    plan: &Plan,
    options: BeginOptions<'_>,
) -> Result<(), ImportError> {
    let project_id = &manifest.project.id;
    if plan.needs_replace && !options.replace {
        return Err(ImportError::conflict(format!(
            "This server still has the copy of {project_id} that moved away from here. Send replace: true (the CLI asks) to replace it with the archive."
        )));
    }
    let blocking: Vec<&String> = plan
        .conflicts
        .iter()
        .filter(|c| !(plan.needs_replace && options.replace && c.contains("already exists")))
        .collect();
    if !blocking.is_empty() {
        return Err(ImportError::conflict(
            blocking
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        ));
    }
    if manifest.secrets.included && options.passphrase.is_none() {
        return Err(ImportError::passphrase(
            "The archive has encrypted secrets: send the export passphrase.",
        ));
    }
    Ok(())
}

impl Plan {
    /// The dry run's report, as `formatPlan` in `packages/importer/src/move/core.ts` prints it.
    pub fn format(&self) -> String {
        let mut lines = vec![
            format!(
                "Project {} ({}): {}.",
                self.project.name.clone().unwrap_or_default(),
                self.project.id,
                if self.project.exists {
                    format!(
                        "already on the target ({})",
                        self.project.state.clone().unwrap_or_else(|| "live".into())
                    )
                } else {
                    "new on the target".into()
                }
            ),
            if self.secrets_included {
                "Secrets (store credentials, webhook signing secrets, integration keys) are included, encrypted.".into()
            } else {
                "Secrets are not included.".into()
            },
        ];
        if !self.conflicts.is_empty() {
            lines.push(String::new());
            lines.push("Conflicts:".into());
            lines.extend(self.conflicts.iter().map(|c| format!("  - {c}")));
        }
        let changed: Vec<&PlanTable> = self
            .tables
            .iter()
            .filter(|t| t.archive_rows != t.target_rows)
            .collect();
        lines.push(String::new());
        lines.push(format!(
            "{:<32} {:>10} {:>12} {:>10}",
            "Table", "Source", "Target now", "Change"
        ));
        for t in self
            .tables
            .iter()
            .filter(|t| t.archive_rows > 0 || t.target_rows > 0)
        {
            let d = t.archive_rows as i128 - t.target_rows as i128;
            let change = if d == 0 {
                "=".to_string()
            } else if d > 0 {
                format!("+{d}")
            } else {
                d.to_string()
            };
            lines.push(format!(
                "{:<32} {:>10} {:>12} {:>10}",
                t.name, t.archive_rows, t.target_rows, change
            ));
        }
        lines.push(String::new());
        lines.push(if changed.is_empty() {
            "The target already has the same row counts. Nothing was written.".into()
        } else {
            format!(
                "{} table(s) would change. Nothing was written.",
                changed.len()
            )
        });
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{
        ArchiveFileEntry, ManifestProject, ManifestSecrets, ManifestSummary, ManifestTable,
        SummaryApp,
    };
    use crate::tables::{ARCHIVE_FORMAT, ARCHIVE_SCHEMA};

    fn manifest() -> Manifest {
        Manifest {
            format: ARCHIVE_FORMAT.into(),
            version: 1,
            schema: ARCHIVE_SCHEMA.into(),
            created_at: "2026-11-30T00:00:00.000Z".into(),
            export_id: None,
            source: None,
            project: ManifestProject {
                id: "proj1".into(),
                name: Some("Scanner".into()),
            },
            summary: Some(ManifestSummary {
                apps: vec![SummaryApp {
                    id: "app_1".into(),
                    name: "iOS".into(),
                    app_type: "app_store".into(),
                    public_key: "appl_1234567890abc".into(),
                }],
                web_slug: Some("scanner".into()),
                custom_domain: None,
                verified_slug: Some("scanner-metrics".into()),
            }),
            tables: vec![ManifestTable {
                name: "customers".into(),
                columns: vec!["id".into()],
                rows: 10,
                checksum: "0".repeat(64),
                files: vec![ArchiveFileEntry {
                    name: "tables/customers/0001.jsonl.gz".into(),
                    rows: 10,
                    bytes: 1,
                    sha256: "0".repeat(64),
                }],
                secret_files: None,
            }],
            secrets: ManifestSecrets {
                included: false,
                kdf: None,
                columns: vec![],
            },
            members: Some("members.json".into()),
            excluded: vec![],
        }
    }

    fn existing(state: Option<&str>) -> ExistingProject {
        ExistingProject {
            id: "proj1".into(),
            name: Some("Scanner".into()),
            move_state: state.map(str::to_string),
            created_by_import: false,
            user_is_admin: false,
        }
    }

    #[test]
    fn a_new_project_plans_without_conflicts() {
        let plan = plan_import(&manifest(), &TargetState::default()).unwrap();
        assert_eq!(
            plan.project,
            PlanProject {
                id: "proj1".into(),
                name: Some("Scanner".into()),
                exists: false,
                state: None
            }
        );
        assert!(plan.conflicts.is_empty());
        assert!(!plan.needs_replace);
        assert_eq!(
            plan.tables,
            vec![PlanTable {
                name: "customers".into(),
                archive_rows: 10,
                target_rows: 0
            }]
        );
        assert!(plan.format().contains("new on the target"));
        assert!(plan.format().contains("Nothing was written"));
    }

    #[test]
    fn another_project_with_the_same_id_is_a_conflict() {
        let target = TargetState {
            existing: Some(existing(None)),
            ..TargetState::default()
        };
        let plan = plan_import(&manifest(), &target).unwrap();
        assert_eq!(plan.conflicts.len(), 1);
        assert!(plan.conflicts[0].contains("already exists on this server"));
        assert!(!plan.needs_replace);
        assert_eq!(
            check_begin(&manifest(), &plan, BeginOptions::default())
                .unwrap_err()
                .code,
            crate::ImportErrorCode::Conflict
        );
    }

    #[test]
    fn the_same_import_resuming_sees_its_own_rows_and_no_conflict() {
        let mut target = TargetState {
            existing: Some(ExistingProject {
                created_by_import: true,
                move_state: Some("incoming".into()),
                ..existing(None)
            }),
            ..TargetState::default()
        };
        target.target_rows.insert("customers".into(), 4);
        let plan = plan_import(&manifest(), &target).unwrap();
        assert!(plan.conflicts.is_empty());
        assert!(plan.project.exists);
        assert_eq!(plan.project.state.as_deref(), Some("incoming"));
        assert_eq!(plan.tables[0].target_rows, 4);
        check_begin(&manifest(), &plan, BeginOptions::default()).unwrap();
    }

    #[test]
    fn an_admin_sees_counts_but_a_stranger_sees_none() {
        let mut target = TargetState {
            existing: Some(ExistingProject {
                user_is_admin: true,
                ..existing(None)
            }),
            ..TargetState::default()
        };
        target.target_rows.insert("customers".into(), 7);
        let plan = plan_import(&manifest(), &target).unwrap();
        assert_eq!(plan.tables[0].target_rows, 7);
        let mut hidden = TargetState {
            existing: Some(existing(None)),
            ..TargetState::default()
        };
        hidden.target_rows.insert("customers".into(), 7);
        let plan = plan_import(&manifest(), &hidden).unwrap();
        assert_eq!(plan.tables[0].target_rows, 0);
        assert_eq!(plan.project.state, None);
    }

    #[test]
    fn a_moved_away_copy_needs_replace() {
        let target = TargetState {
            existing: Some(existing(Some("forwarded"))),
            ..TargetState::default()
        };
        let plan = plan_import(&manifest(), &target).unwrap();
        assert!(plan.needs_replace);
        // A moved-away copy is replaceable, so it is not itself a conflict.
        assert!(plan.conflicts.is_empty());
        let e = check_begin(&manifest(), &plan, BeginOptions::default()).unwrap_err();
        assert_eq!(e.code, crate::ImportErrorCode::Conflict);
        assert!(e.message.contains("Send replace: true"));
        check_begin(
            &manifest(),
            &plan,
            BeginOptions {
                replace: true,
                passphrase: None,
            },
        )
        .unwrap();
        // A stranger is not shown the copy's move state; the CLI, as an admin, sees it.
        assert!(plan.format().contains("already on the target (live)"));
    }

    #[test]
    fn taken_keys_and_addresses_are_named() {
        let target = TargetState {
            taken_public_keys: vec!["appl_1234567890abc".into()],
            web_slug_taken: true,
            verified_slug_taken: true,
            ..TargetState::default()
        };
        let plan = plan_import(&manifest(), &target).unwrap();
        assert_eq!(plan.conflicts.len(), 3);
        assert!(plan.conflicts[0].contains("The SDK key appl_1234567…"));
        assert!(plan.conflicts[1].contains("The web address /scanner"));
        assert!(plan.conflicts[2].contains("The Verified Metrics address scanner-metrics"));
    }

    #[test]
    fn encrypted_secrets_need_the_passphrase() {
        let mut m = manifest();
        m.secrets.included = true;
        m.secrets.kdf = Some(crate::format::new_kdf().unwrap());
        let plan = plan_import(&m, &TargetState::default()).unwrap();
        let e = check_begin(&m, &plan, BeginOptions::default()).unwrap_err();
        assert_eq!(e.code, crate::ImportErrorCode::Passphrase);
        check_begin(
            &m,
            &plan,
            BeginOptions {
                replace: false,
                passphrase: Some("correct horse battery staple"),
            },
        )
        .unwrap();
    }
}
