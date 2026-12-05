//! The archive import's state file: which tables have been verified against their manifest, so a
//! run that stopped (a damaged part, a wrong passphrase on a later secrets file) resumes instead of
//! reading everything again.
//!
//! This is the CLI's own shape, versioned like the RevenueCat import state file. It holds no
//! secret: only file names, SHA-256 digests, row counts and the ids a re-import asked for. The
//! file is written to `<path>.tmp` and renamed, so a crash never leaves half a state file.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use fr_importer::ManifestTable;

/// The state file's version; another one is refused rather than half-read.
pub const STATE_VERSION: u32 = 1;

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// Reading and checking table files.
    Verifying,
    /// Every table, file and secret checked.
    Verified,
    /// Verified, and loading into the database is next (not ported yet).
    ApplyPending,
    /// A dry run finished.
    Done,
}

/// The archive this state belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveRef {
    pub path: String,
    pub sha256: String,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_id: Option<String>,
    pub schema: String,
    pub created_at: String,
}

/// One table checked against its manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableState {
    pub rows: u64,
    pub checksum: String,
    /// File name → SHA-256, exactly what the manifest says and what was read.
    pub files: BTreeMap<String, String>,
}

impl TableState {
    pub fn from_manifest(table: &ManifestTable) -> Self {
        Self {
            rows: table.rows,
            checksum: table.checksum.clone(),
            files: table
                .all_files()
                .map(|f| (f.name.clone(), f.sha256.clone()))
                .collect(),
        }
    }

    /// Whether this state was recorded for the manifest entry in front of us (same rows, same
    /// checksum, same files and digests), so its content need not be checked again.
    pub fn is_current(&self, table: &ManifestTable) -> bool {
        self.rows == table.rows
            && self.checksum == table.checksum
            && table.all_files().count() == self.files.len()
            && table
                .all_files()
                .all(|f| self.files.get(&f.name) == Some(&f.sha256))
    }
}

/// A re-import request from `import verify --json` (or a plain list): what was asked and what the
/// archive has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestedIds {
    pub requested: usize,
    pub matched: usize,
    #[serde(default)]
    pub missing: Vec<String>,
}

/// `fullrevenue-import-<project id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportState {
    pub version: u32,
    pub archive: ArchiveRef,
    pub dry_run: bool,
    pub phase: Phase,
    #[serde(default)]
    pub tables: BTreeMap<String, TableState>,
    #[serde(default)]
    pub secrets_opened: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_ids: Option<RequestedIds>,
    pub updated_at: String,
}

impl ImportState {
    pub fn new(archive: ArchiveRef, dry_run: bool) -> Self {
        Self {
            version: STATE_VERSION,
            archive,
            dry_run,
            phase: Phase::Verifying,
            tables: BTreeMap::new(),
            secrets_opened: Vec::new(),
            requested_ids: None,
            updated_at: now(),
        }
    }

    /// Records a table that was just read and checked.
    pub fn remember(&mut self, table: &ManifestTable) {
        self.tables
            .insert(table.name.clone(), TableState::from_manifest(table));
    }
}

/// `2026-11-30T00:00:00.000Z`, the format every FullRevenue timestamp uses.
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[derive(Debug, Error)]
pub enum StateError {
    #[error("{0} was written by a different importer version; move it away or pass --restart.")]
    Version(String),
    #[error("{0} is not a valid state file: {1}")]
    Json(String, String),
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("cannot write {path}: {source}")]
    Write {
        path: String,
        source: std::io::Error,
    },
}

/// Reads a state file; `None` when there is none.
pub fn load(path: &Path) -> Result<Option<ImportState>, StateError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StateError::Read {
                path: path.display().to_string(),
                source,
            });
        }
    };
    let state: ImportState = serde_json::from_str(&text)
        .map_err(|e| StateError::Json(path.display().to_string(), e.to_string()))?;
    if state.version != STATE_VERSION {
        return Err(StateError::Version(path.display().to_string()));
    }
    Ok(Some(state))
}

/// Writes the state atomically: a temporary file next to it, then a rename.
pub fn save(path: &Path, state: &mut ImportState) -> Result<(), StateError> {
    state.updated_at = now();
    let text = serde_json::to_string_pretty(state).map_err(|e| StateError::Write {
        path: path.display().to_string(),
        source: std::io::Error::other(e),
    })?;
    let tmp = temporary_path(path);
    fs::write(&tmp, text).map_err(|source| StateError::Write {
        path: tmp.display().to_string(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|source| StateError::Write {
        path: path.display().to_string(),
        source,
    })?;
    Ok(())
}

/// `${path}.tmp`, as the TypeScript CLI writes it.
fn temporary_path(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    std::path::PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_importer::ArchiveFileEntry;

    fn table() -> ManifestTable {
        ManifestTable {
            name: "customers".into(),
            columns: vec!["id".into()],
            rows: 2,
            checksum: "a".repeat(64),
            files: vec![ArchiveFileEntry {
                name: "tables/customers/0001.jsonl.gz".into(),
                rows: 2,
                bytes: 10,
                sha256: "b".repeat(64),
            }],
            secret_files: None,
        }
    }

    fn reference() -> ArchiveRef {
        ArchiveRef {
            path: "archive.tar".into(),
            sha256: "c".repeat(64),
            project_id: "proj_1".into(),
            project_name: Some("Scanner".into()),
            export_id: Some("exp_1".into()),
            schema: "0048_pro_live_gate".into(),
            created_at: "2026-11-30T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn a_table_state_matches_only_the_manifest_it_was_recorded_from() {
        let t = table();
        let state = TableState::from_manifest(&t);
        assert!(state.is_current(&t));
        let mut other = t.clone();
        other.rows = 3;
        assert!(!state.is_current(&other));
        let mut other = t.clone();
        other.checksum = "d".repeat(64);
        assert!(!state.is_current(&other));
        let mut other = t.clone();
        other.files[0].sha256 = "e".repeat(64);
        assert!(!state.is_current(&other));
    }

    #[test]
    fn the_state_round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("fr-cli-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        assert!(load(&path).unwrap().is_none());
        let mut state = ImportState::new(reference(), true);
        state.remember(&table());
        state.phase = Phase::Done;
        save(&path, &mut state).unwrap();
        assert!(!dir.join("state.json.tmp").exists());
        let read = load(&path).unwrap().unwrap();
        assert_eq!(read, state);
        assert_eq!(read.tables["customers"].rows, 2);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"phase\": \"done\""));
        assert!(text.contains("\"projectId\": \"proj_1\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_version_is_refused() {
        let dir = std::env::temp_dir().join(format!("fr-cli-state-old-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut state = ImportState::new(reference(), true);
        state.version = 2;
        fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let err = load(&path).unwrap_err().to_string();
        assert!(err.contains("different importer version"));
        assert!(err.contains("--restart"));
        let _ = fs::remove_dir_all(&dir);
    }
}
