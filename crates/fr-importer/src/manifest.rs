//! The archive manifest, ported from `finishManifest` in
//! `apps/server/src/services/archive/export.ts` and `checkManifest` in `import.ts`.
//!
//! The manifest is the contract between the server that writes an archive and the one that reads
//! it: format and version, the schema tag, the project, every table with its files, row counts and
//! checksums, whether secrets are included and how their key is derived, and the `members.json`
//! file that lists collaborators.

use crate::error::{ImportError, ImportErrorCode};
use crate::format::{Kdf, is_sum};
use crate::tables::{ARCHIVE_FORMAT, ARCHIVE_SCHEMA, ARCHIVE_VERSION, archive_table};
use serde::{Deserialize, Serialize};

/// One archive file: a gzip JSON Lines part or an encrypted secrets part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveFileEntry {
    pub name: String,
    pub rows: u64,
    pub bytes: u64,
    pub sha256: String,
}

/// One table of the manifest: its columns, its total rows and checksum, its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestTable {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: u64,
    pub checksum: String,
    pub files: Vec<ArchiveFileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_files: Option<Vec<ArchiveFileEntry>>,
}

impl ManifestTable {
    /// Every file of the table, table files first then secrets.
    pub fn all_files(&self) -> impl Iterator<Item = &ArchiveFileEntry> {
        self.files.iter().chain(self.secret_files.iter().flatten())
    }

    /// The files whose rows the table's checksum counts (secrets are an overlay, not rows).
    pub fn rows_in_files(&self) -> u64 {
        self.files.iter().map(|f| f.rows).sum()
    }
}

/// Where the archive came from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSource {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
}

/// The project the archive holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestProject {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// An app, as the manifest's summary names it (enough to spot a taken SDK key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryApp {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type")]
    pub app_type: String,
    #[serde(default)]
    pub public_key: String,
}

/// What the target shows about the archive before loading it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSummary {
    #[serde(default)]
    pub apps: Vec<SummaryApp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_slug: Option<String>,
}

/// Whether the secrets files are in the archive, and the key derivation to open them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSecrets {
    pub included: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<Kdf>,
    #[serde(default)]
    pub columns: Vec<String>,
}

/// A table that is not in the archive, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcludedTable {
    pub table: String,
    pub why: String,
}

/// `members.json`: a collaborator, by email and role, never by account id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    pub role: String,
    #[serde(default)]
    pub owner: bool,
}

/// `manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    pub schema: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_id: Option<String>,
    #[serde(default)]
    pub source: Option<ManifestSource>,
    pub project: ManifestProject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ManifestSummary>,
    pub tables: Vec<ManifestTable>,
    pub secrets: ManifestSecrets,
    #[serde(default)]
    pub members: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<ExcludedTable>,
}

/// Which table and file a manifest entry names, and whether it is a secrets file.
#[derive(Debug, Clone, Copy)]
pub struct ManifestFileRef<'a> {
    pub table: &'a ManifestTable,
    pub file: &'a ArchiveFileEntry,
    pub secret: bool,
}

impl Manifest {
    /// Parses `manifest.json` bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, ImportError> {
        serde_json::from_slice(bytes).map_err(|e| {
            ImportError::invalid(format!("The archive's manifest.json is not valid: {e}"))
        })
    }

    pub fn table(&self, name: &str) -> Option<&ManifestTable> {
        self.tables.iter().find(|t| t.name == name)
    }

    /// Finds the file a target was asked to apply.
    pub fn file(&self, name: &str) -> Option<ManifestFileRef<'_>> {
        for table in &self.tables {
            if let Some(file) = table.files.iter().find(|f| f.name == name) {
                return Some(ManifestFileRef {
                    table,
                    file,
                    secret: false,
                });
            }
            if let Some(file) = table.secret_files.iter().flatten().find(|f| f.name == name) {
                return Some(ManifestFileRef {
                    table,
                    file,
                    secret: true,
                });
            }
        }
        None
    }

    /// Every file of every table, in manifest order.
    pub fn files(&self) -> impl Iterator<Item = &ArchiveFileEntry> {
        self.tables.iter().flat_map(ManifestTable::all_files)
    }

    /// Every app of the summary carries an SDK key (what the SDK shipped with).
    pub fn public_keys(&self) -> impl Iterator<Item = &str> {
        self.summary
            .iter()
            .flat_map(|s| s.apps.iter())
            .map(|a| a.public_key.as_str())
            .filter(|k| !k.is_empty())
    }
}

/// The migration number a schema tag starts with (`0048_pro_live_gate` → 48).
pub fn schema_number(tag: &str) -> Option<u32> {
    let (number, _) = tag.split_once('_')?;
    number.parse().ok()
}

/// Checks that this server can load the archive: format, version, schema tag, tables and file
/// names.
///
/// The TypeScript version also refuses a column the target does not know. That check needs the
/// database's column list, which lives in `fr-db`; the adapter that knows the schema calls
/// [`is_local_column`](crate::tables::is_local_column) for secrets and `local` columns on its own.
pub fn check_manifest(m: &Manifest) -> Result<(), ImportError> {
    if m.format != ARCHIVE_FORMAT || m.version != ARCHIVE_VERSION {
        return Err(ImportError::invalid(format!(
            "This is not a FullRevenue export (manifest.json format {ARCHIVE_FORMAT}, version {ARCHIVE_VERSION})."
        )));
    }
    if m.project.id.is_empty() {
        return Err(ImportError::invalid(
            "The manifest has no project or tables.",
        ));
    }
    match (schema_number(&m.schema), schema_number(ARCHIVE_SCHEMA)) {
        (Some(theirs), Some(ours)) if theirs <= ours => {}
        _ => {
            return Err(ImportError::new(
                ImportErrorCode::Schema,
                format!(
                    "The archive was written by a newer FullRevenue (schema {}); this server is at {ARCHIVE_SCHEMA}. Upgrade this server first.",
                    m.schema
                ),
            ));
        }
    }
    for t in &m.tables {
        if archive_table(&t.name).is_none() {
            return Err(ImportError::schema(format!(
                "The archive has a table this server does not know: {}. Upgrade this server first.",
                t.name
            )));
        }
        for f in t.files.iter().chain(t.secret_files.iter().flatten()) {
            if !valid_file_name(&f.name) {
                return Err(ImportError::invalid(format!(
                    "Bad file name in the manifest: {}",
                    f.name
                )));
            }
            if !is_sum(&f.sha256) {
                return Err(ImportError::invalid(format!(
                    "Bad file checksum in the manifest: {}",
                    f.name
                )));
            }
        }
        if !is_sum(&t.checksum) {
            return Err(ImportError::invalid(format!(
                "Bad table checksum in the manifest: {}",
                t.name
            )));
        }
    }
    if m.secrets.included && m.secrets.kdf.is_none() {
        return Err(ImportError::passphrase(
            "The archive says its secrets are included but names no key derivation; it is damaged.",
        ));
    }
    Ok(())
}

/// `tables/<table>/0001.jsonl.gz` or `secrets/<table>/0001.json.enc`.
pub fn valid_file_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("tables/")
        .or_else(|| name.strip_prefix("secrets/"))
    else {
        return false;
    };
    let Some((table, file)) = rest.split_once('/') else {
        return false;
    };
    if table.is_empty() || !table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
        return false;
    }
    let Some((number, ext)) = file.split_once('.') else {
        return false;
    };
    number.len() == 4
        && number.bytes().all(|b| b.is_ascii_digit())
        && matches!(ext, "jsonl.gz" | "json.enc")
        && (ext != "json.enc" || name.starts_with("secrets/"))
        && (ext != "jsonl.gz" || name.starts_with("tables/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            format: ARCHIVE_FORMAT.into(),
            version: 1,
            schema: ARCHIVE_SCHEMA.into(),
            created_at: "2026-11-30T00:00:00.000Z".into(),
            export_id: Some("exp_1".into()),
            source: None,
            project: ManifestProject {
                id: "proj_1".into(),
                name: Some("Scanner".into()),
            },
            summary: None,
            tables: vec![ManifestTable {
                name: "customers".into(),
                columns: vec!["id".into()],
                rows: 1,
                checksum: "0".repeat(64),
                files: vec![ArchiveFileEntry {
                    name: "tables/customers/0001.jsonl.gz".into(),
                    rows: 1,
                    bytes: 10,
                    sha256: "0".repeat(64),
                }],
                secret_files: None,
            }],
            secrets: ManifestSecrets {
                included: false,
                kdf: None,
                columns: vec![],
            },
            members: None,
            excluded: vec![],
        }
    }

    #[test]
    fn a_well_formed_manifest_passes() {
        check_manifest(&manifest()).unwrap();
        assert_eq!(schema_number("0048_pro_live_gate"), Some(48));
        assert_eq!(schema_number("nonsense"), None);
    }

    #[test]
    fn another_format_and_a_missing_project_are_refused() {
        let mut m = manifest();
        m.format = "other".into();
        assert_eq!(
            check_manifest(&m).unwrap_err().code,
            ImportErrorCode::Invalid
        );
        let mut m = manifest();
        m.project.id.clear();
        assert!(
            check_manifest(&m)
                .unwrap_err()
                .message
                .contains("no project or tables")
        );
    }

    #[test]
    fn a_newer_schema_tag_is_a_schema_error() {
        let mut m = manifest();
        m.schema = "0049_one_more".into();
        let e = check_manifest(&m).unwrap_err();
        assert_eq!(e.code, ImportErrorCode::Schema);
        assert!(e.message.contains("newer FullRevenue"));
        let mut m = manifest();
        m.schema = "not_a_migration".into();
        assert_eq!(
            check_manifest(&m).unwrap_err().code,
            ImportErrorCode::Schema
        );
    }

    #[test]
    fn unknown_tables_and_bad_file_names_are_refused() {
        let mut m = manifest();
        m.tables[0].name = "unicorns".into();
        assert_eq!(
            check_manifest(&m).unwrap_err().code,
            ImportErrorCode::Schema
        );
        let mut m = manifest();
        m.tables[0].files[0].name = "../../etc/passwd".into();
        assert!(
            check_manifest(&m)
                .unwrap_err()
                .message
                .contains("Bad file name")
        );
        assert!(valid_file_name("tables/customers/0001.jsonl.gz"));
        assert!(valid_file_name("secrets/apps/0012.json.enc"));
        assert!(!valid_file_name("secrets/customers/0001.jsonl.gz"));
        assert!(!valid_file_name("tables/customers/1.jsonl.gz"));
        assert!(!valid_file_name("tables/Customers/0001.jsonl.gz"));
    }

    #[test]
    fn included_secrets_need_a_key_derivation() {
        let mut m = manifest();
        m.secrets.included = true;
        assert_eq!(
            check_manifest(&m).unwrap_err().code,
            ImportErrorCode::Passphrase
        );
    }

    #[test]
    fn file_lookup_tells_secrets_from_table_files() {
        let mut m = manifest();
        m.tables[0].secret_files = Some(vec![ArchiveFileEntry {
            name: "secrets/customers/0001.json.enc".into(),
            rows: 1,
            bytes: 10,
            sha256: "0".repeat(64),
        }]);
        let hit = m.file("secrets/customers/0001.json.enc").unwrap();
        assert!(hit.secret);
        assert_eq!(hit.table.name, "customers");
        assert!(m.file("tables/customers/0002.jsonl.gz").is_none());
        assert_eq!(m.files().count(), 2);
    }
}
