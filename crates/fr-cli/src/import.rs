//! `fullrevenue-cli import`: verify an export archive offline, print its plan, and keep a resumable
//! state file. Applying rows needs the database executor (`fr-db`) and the import endpoints
//! (`fr-api`), which this CLI does not wire yet: a run without `--dry-run` verifies everything,
//! prints the report, and then says so with exit code 1.
//!
//! `--ids` takes what `import verify --json` writes: for each customer the report says a re-import
//! can fix, this run says whether the archive has that customer (by id or alias) or not.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use fr_importer::{
    ArchiveReader, Manifest, ManifestTable, Member, archive_key, gunzip, read_ids, sha256_hex,
};

use crate::cli::{ImportArgs, ImportCommand, revenuecat_key_ok};
use crate::state::{ArchiveRef, ImportState, Phase, RequestedIds, StateError};
use crate::{CliError, Writer};

/// The message a verified archive gets when its rows cannot be loaded yet.
pub const APPLY_NOT_PORTED: &str = "loading rows into a database is not ported to the Rust CLI yet: it needs the database executor (fr-db) and the import endpoints (fr-api). The archive was verified and nothing was written.";

pub fn run(
    args: ImportArgs,
    env: &BTreeMap<String, String>,
    io: &mut Writer,
) -> Result<(), CliError> {
    if let Some(command) = &args.command {
        return match command {
            ImportCommand::Verify(_) => Err(CliError::failed(
                "`import verify` is not ported to the Rust CLI yet: it needs the RevenueCat and FullRevenue HTTP clients.",
            )),
            ImportCommand::Plan(_) => Err(CliError::failed(
                "`import plan` is not ported to the Rust CLI yet: it needs the target server's HTTP API.",
            )),
        };
    }
    if args.from_revenuecat {
        return revenuecat_stub(&args);
    }
    let Some(archive_path) = args.from.clone() else {
        return Err(CliError::usage(
            "Missing --from <archive.tar.gz>.\nRun `fullrevenue-cli import --help` for the flags.",
        ));
    };
    let requested = match &args.ids {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|e| {
                CliError::failed(format!("--ids: cannot read {}: {e}", path.display()))
            })?;
            let ids = read_ids(&text).map_err(|e| CliError::usage(e.to_string()))?;
            if ids.is_empty() {
                io.line(format!(
                    "--ids: {} lists no customers to import.",
                    path.display()
                ));
                return Ok(());
            }
            Some(ids)
        }
        None => None,
    };

    let bytes = fs::read(&archive_path)
        .map_err(|e| CliError::failed(format!("cannot read {}: {e}", archive_path.display())))?;
    let archive_sha = sha256_hex(&bytes);
    let tar = if bytes.starts_with(&[0x1f, 0x8b]) {
        gunzip(&bytes).map_err(|e| {
            CliError::failed(format!(
                "{} is not readable gzip: {e}",
                archive_path.display()
            ))
        })?
    } else {
        bytes.clone()
    };
    let reader = ArchiveReader::from_tar(&tar).map_err(|e| {
        CliError::failed(format!(
            "{} is not a FullRevenue export: {}",
            archive_path.display(),
            e.message
        ))
    })?;
    let manifest = reader.manifest().clone();

    // The passphrase is checked before any table is read, as the server checks it before a file is applied.
    let passphrase = resolve_passphrase(args.passphrase.as_deref(), env);
    let mut secrets_opened = Vec::new();
    if manifest.secrets.included {
        let Some(passphrase) = passphrase.as_deref() else {
            return Err(CliError::failed(
                "The archive has encrypted secrets: send the export passphrase (--passphrase, or FULLREVENUE_EXPORT_PASSPHRASE).",
            ));
        };
        // `archive_key` also refuses a manifest with no KDF and a hostile iteration count.
        archive_key(Some(passphrase), &manifest).map_err(|e| CliError::failed(e.message))?;
        for table in &manifest.tables {
            if table
                .secret_files
                .as_ref()
                .is_some_and(|files| !files.is_empty())
            {
                reader
                    .secrets(&table.name, passphrase)
                    .map_err(|e| CliError::failed(e.message))?;
                secrets_opened.push(table.name.clone());
            }
        }
    }

    let default_state = PathBuf::from(format!(
        "fullrevenue-import-{}.json",
        sanitize(&manifest.project.id)
    ));
    let state_path = args.state.clone().unwrap_or(default_state);
    let archive_ref = archive_reference(&archive_path, archive_sha, &manifest);
    let state = if args.restart {
        None
    } else {
        crate::state::load(&state_path).map_err(state_error)?
    };
    if let Some(existing) = &state
        && existing.archive.sha256 != archive_ref.sha256
    {
        return Err(CliError::failed(format!(
            "{} belongs to another archive ({}). Pass --restart, or --state with another file.",
            state_path.display(),
            existing.archive.sha256
        )));
    }
    let resumed = state.is_some();
    let mut state = state.unwrap_or_else(|| ImportState::new(archive_ref.clone(), args.dry_run));
    state.archive = archive_ref;
    state.dry_run = args.dry_run;
    state.phase = Phase::Verifying;

    let mut from_state = BTreeSet::new();
    for table in &manifest.tables {
        let current = state
            .tables
            .get(&table.name)
            .is_some_and(|s| s.is_current(table));
        if current {
            from_state.insert(table.name.clone());
            continue;
        }
        reader
            .rows(&table.name)
            .map_err(|e| CliError::failed(e.message))?;
        state.remember(table);
        crate::state::save(&state_path, &mut state).map_err(state_error)?;
    }
    state.secrets_opened = secrets_opened;
    state.requested_ids = match &requested {
        Some(ids) => Some(match_ids(&reader, ids).map_err(|e| CliError::failed(e.message))?),
        None => None,
    };
    state.phase = if args.dry_run {
        Phase::Done
    } else {
        Phase::ApplyPending
    };
    crate::state::save(&state_path, &mut state).map_err(state_error)?;

    let members = reader.members().map_err(|e| CliError::failed(e.message))?;
    let report = ImportReport::new(
        &archive_path,
        &manifest,
        &state,
        &state_path,
        members,
        &from_state,
        resumed,
    );
    if args.json {
        let text =
            serde_json::to_string_pretty(&report).map_err(|e| CliError::failed(e.to_string()))?;
        io.line(text);
    } else {
        io.line(format_plan(&report));
    }
    if args.dry_run {
        Ok(())
    } else {
        Err(CliError::failed(APPLY_NOT_PORTED))
    }
}

fn state_error(error: StateError) -> CliError {
    CliError::failed(error.to_string())
}

/// `--passphrase VALUE`, a bare `--passphrase` (then the environment), or the environment alone.
fn resolve_passphrase(raw: Option<&str>, env: &BTreeMap<String, String>) -> Option<String> {
    match raw {
        Some("") | None => env
            .get("FULLREVENUE_EXPORT_PASSPHRASE")
            .filter(|p| !p.is_empty())
            .cloned(),
        Some(passphrase) => Some(passphrase.to_string()),
    }
}

fn archive_reference(path: &Path, sha256: String, manifest: &Manifest) -> ArchiveRef {
    ArchiveRef {
        path: path.display().to_string(),
        sha256,
        project_id: manifest.project.id.clone(),
        project_name: manifest.project.name.clone(),
        export_id: manifest.export_id.clone(),
        schema: manifest.schema.clone(),
        created_at: manifest.created_at.clone(),
    }
}

/// `[^\w-]` → `_`, as the TypeScript CLI names its default state file.
fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Finds which requested customers the archive holds, by customer id or by alias.
fn match_ids(
    reader: &ArchiveReader,
    requested: &[String],
) -> Result<RequestedIds, fr_importer::ImportError> {
    let customer_ids = match reader.manifest().table("customers") {
        Some(_) => row_strings(reader, "customers", "id")?,
        None => BTreeSet::new(),
    };
    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    if reader.manifest().table("customer_aliases").is_some() {
        for line in reader.rows("customer_aliases")? {
            let row: Value = match serde_json::from_str(&line) {
                Ok(row) => row,
                Err(_) => continue,
            };
            if let (Some(alias), Some(customer)) = (
                row.get("app_user_id").and_then(Value::as_str),
                row.get("customer_id").and_then(Value::as_str),
            ) {
                aliases.insert(alias.to_string(), customer.to_string());
            }
        }
    }
    let mut matched: BTreeSet<String> = BTreeSet::new();
    let mut missing = Vec::new();
    for id in requested {
        if customer_ids.contains(id) {
            matched.insert(id.clone());
        } else if let Some(customer) = aliases.get(id).filter(|c| customer_ids.contains(*c)) {
            matched.insert(customer.clone());
        } else {
            missing.push(id.clone());
        }
    }
    Ok(RequestedIds {
        requested: requested.len(),
        matched: matched.len(),
        missing,
    })
}

fn row_strings(
    reader: &ArchiveReader,
    table: &str,
    column: &str,
) -> Result<BTreeSet<String>, fr_importer::ImportError> {
    let mut out = BTreeSet::new();
    for line in reader.rows(table)? {
        if let Ok(row) = serde_json::from_str::<Value>(&line)
            && let Some(value) = row.get(column).and_then(Value::as_str)
        {
            out.insert(value.to_string());
        }
    }
    Ok(out)
}

/// The JSON `--json` prints and the shape the text report is made from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub command: &'static str,
    pub dry_run: bool,
    pub archive: ArchiveReport,
    pub secrets: SecretsReport,
    pub members: Vec<Member>,
    pub tables: Vec<TableReport>,
    pub totals: TotalsReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_ids: Option<RequestedIds>,
    pub state_path: String,
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveReport {
    pub path: String,
    pub sha256: String,
    pub format: String,
    pub version: u32,
    pub schema: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_id: Option<String>,
    pub project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// True when the state file already had every table and this run read nothing again.
    pub resumed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsReport {
    pub included: bool,
    pub opened: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableReport {
    pub name: String,
    pub rows: u64,
    pub files: usize,
    pub columns: usize,
    pub checksum: String,
    pub from_state: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotalsReport {
    pub tables: usize,
    pub rows: u64,
    pub files: usize,
    pub from_state: u64,
}

impl ImportReport {
    fn new(
        path: &Path,
        manifest: &Manifest,
        state: &ImportState,
        state_path: &Path,
        members: Vec<Member>,
        from_state: &BTreeSet<String>,
        resumed: bool,
    ) -> Self {
        let tables: Vec<TableReport> = manifest
            .tables
            .iter()
            .map(|table: &ManifestTable| TableReport {
                name: table.name.clone(),
                rows: table.rows,
                files: table.all_files().count(),
                columns: table.columns.len(),
                checksum: table.checksum.clone(),
                from_state: from_state.contains(&table.name),
            })
            .collect();
        Self {
            command: "import",
            dry_run: state.dry_run,
            archive: ArchiveReport {
                path: path.display().to_string(),
                sha256: state.archive.sha256.clone(),
                format: manifest.format.clone(),
                version: manifest.version,
                schema: manifest.schema.clone(),
                created_at: manifest.created_at.clone(),
                export_id: manifest.export_id.clone(),
                project_id: manifest.project.id.clone(),
                project_name: manifest.project.name.clone(),
                resumed,
            },
            secrets: SecretsReport {
                included: manifest.secrets.included,
                opened: state.secrets_opened.len(),
            },
            members,
            totals: TotalsReport {
                tables: tables.len(),
                rows: tables.iter().map(|t| t.rows).sum(),
                files: tables.iter().map(|t| t.files).sum(),
                from_state: from_state.len() as u64,
            },
            tables,
            requested_ids: state.requested_ids.clone(),
            state_path: state_path.display().to_string(),
            applied: false,
            pending: (!state.dry_run).then(|| APPLY_NOT_PORTED.to_string()),
        }
    }
}

/// The text report, in the shape the move/plan reports use: a header, a table, then the totals.
pub fn format_plan(report: &ImportReport) -> String {
    let mut out = Vec::new();
    out.push(if report.dry_run {
        "Dry run: nothing was written.".to_string()
    } else {
        "Verified: nothing was loaded (the database executor is not ported yet).".to_string()
    });
    out.push(String::new());
    out.push(match &report.archive.project_name {
        Some(name) => format!("Project {} ({}).", name, report.archive.project_id),
        None => format!("Project {}.", report.archive.project_id),
    });
    out.push(format!(
        "Archive: {} (fullrevenue-export v{}, schema {}, created {}).",
        report.archive.path,
        report.archive.version,
        report.archive.schema,
        report.archive.created_at
    ));
    if report.secrets.included {
        out.push(format!(
            "Secrets (store credentials, webhook signing secrets, integration keys) are included, encrypted, and the passphrase opened {} table(s).",
            report.secrets.opened
        ));
    } else {
        out.push("Secrets are not included.".into());
    }
    if let Some(ids) = &report.requested_ids {
        let missing = if ids.missing.is_empty() {
            String::new()
        } else {
            format!("; not found: {}", ids.missing.join(", "))
        };
        out.push(format!(
            "Re-import ids: {} requested, {} matched in this archive{missing}.",
            ids.requested, ids.matched
        ));
    }
    if report.members.is_empty() {
        out.push("Members: none.".into());
    } else {
        let list: Vec<String> = report
            .members
            .iter()
            .map(|m| {
                format!(
                    "{} ({}{})",
                    m.email,
                    m.role,
                    if m.owner { ", owner" } else { "" }
                )
            })
            .collect();
        out.push(format!("Members: {}.", list.join(", ")));
    }
    out.push(String::new());
    out.push(format!(
        "{:<32} {:>10} {:>7}  Checksum",
        "Table", "Rows", "Files"
    ));
    for table in &report.tables {
        out.push(format!(
            "{:<32} {:>10} {:>7}  {}{}",
            table.name,
            table.rows,
            table.files,
            "match",
            if table.from_state {
                " (from state)"
            } else {
                ""
            }
        ));
    }
    out.push(String::new());
    let mut totals = format!(
        "{} table(s), {} rows, every file matches its manifest.",
        report.totals.tables, report.totals.rows
    );
    if report.totals.from_state > 0 {
        totals.push_str(&format!(
            " {} table(s) verified earlier are in the state file.",
            report.totals.from_state
        ));
    }
    out.push(totals);
    out.push(format!("State: {}", report.state_path));
    if let Some(pending) = &report.pending {
        out.push(String::new());
        out.push(format!("Next: {pending}"));
    }
    out.join("\n")
}

/// The TypeScript `import --from-revenuecat` surface, kept so its flags parse; the API client is
/// not ported. Its pure usage checks still run.
fn revenuecat_stub(args: &ImportArgs) -> Result<(), CliError> {
    if let Some(key) = &args.rc_key
        && !revenuecat_key_ok(key)
    {
        return Err(CliError::usage(
            "--rc-key must be a RevenueCat secret key (sk_...) or OAuth token (atk_...), not a public SDK key.",
        ));
    }
    if let Some(size) = args.page_size
        && size > 100
    {
        return Err(CliError::failed(
            "--page-size must be 100 or less (the import endpoint takes up to 100 customers per call).",
        ));
    }
    Err(CliError::failed(
        "Importing from RevenueCat is not ported to the Rust CLI yet: it needs RevenueCat's API v2 and the target server's import endpoints.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_names_are_sanitized_like_the_typescript_cli() {
        assert_eq!(sanitize("projRC1234"), "projRC1234");
        assert_eq!(sanitize("proj/1 with:odd*chars"), "proj_1_with_odd_chars");
    }

    #[test]
    fn a_passphrase_comes_from_the_flag_or_the_environment() {
        let mut env = BTreeMap::new();
        env.insert(
            "FULLREVENUE_EXPORT_PASSPHRASE".to_string(),
            "from-env".to_string(),
        );
        assert_eq!(resolve_passphrase(None, &env).as_deref(), Some("from-env"));
        assert_eq!(
            resolve_passphrase(Some("from-flag"), &env).as_deref(),
            Some("from-flag")
        );
        assert_eq!(
            resolve_passphrase(Some(""), &env).as_deref(),
            Some("from-env")
        );
        env.clear();
        assert_eq!(resolve_passphrase(Some(""), &env), None);
    }
}
