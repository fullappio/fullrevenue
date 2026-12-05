//! Reading and writing the archive itself, ported from `export.ts` (`splitSecrets`, part files,
//! `members.json`, manifest) and `import.ts` (row loading, checksums, secrets).
//!
//! Files are gzip JSON Lines of at most 5,000 rows (or 8 MiB): `tables/<table>/0001.jsonl.gz`.
//! Secret columns are taken out of those rows, emptied with the table's placeholder, and written
//! to `secrets/<table>/0001.json.enc`, AES-256-GCM under the passphrase key. `members.json` lists
//! collaborators by email and role. `manifest.json` holds every table's columns, rows, checksum
//! and files.
//!
//! Checksums hash each row's exact JSON text (never a re-encoding), so a target that reads the
//! same rows from its own database arrives at the same sum.

use std::collections::BTreeMap;
use std::io::Read;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;

use crate::error::ImportError;
use crate::format::{
    FormatError, Kdf, PassphraseError, ZERO_SUM, add_rows, bytes_to_lines, decrypt_json,
    encrypt_json, gzip, lines_to_bytes, new_kdf, passphrase_key, sha256_hex, tar, untar,
};
use crate::manifest::{
    ArchiveFileEntry, ExcludedTable, Manifest, ManifestFileRef, ManifestProject, ManifestSecrets,
    ManifestSource, ManifestSummary, ManifestTable, Member,
};
use crate::tables::{
    ARCHIVE_FORMAT, ARCHIVE_SCHEMA, ARCHIVE_VERSION, ArchiveTable, SecretEmpty, archive_table,
    excluded_tables, secret_columns,
};

/// Rows per table file, as `export.ts` writes them.
pub const PART_ROWS: usize = 5_000;
/// Bytes a table file may reach before the next one starts.
pub const PART_BYTES: usize = 8 * 1024 * 1024;
/// The most a part may grow when decompressed. An archive is client input, so a gzip bomb is
/// refused instead of exhausting the worker's memory (a legitimate 8 MiB part stays under it).
pub const MAX_DECOMPRESSED_PART: usize = 256 * 1024 * 1024;

/// Decompresses one table part, refusing a member that grows past [`MAX_DECOMPRESSED_PART`].
fn gunzip_part(name: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_DECOMPRESSED_PART as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| ImportError::invalid(format!("{name} is not gzip: {e}")))?;
    if out.len() > MAX_DECOMPRESSED_PART {
        return Err(ImportError::invalid(format!(
            "{name} grows past {MAX_DECOMPRESSED_PART} bytes when decompressed; it is not a FullRevenue export part."
        )));
    }
    Ok(out)
}

/// One table to write: its rows as the exact JSON text the database returned, its columns and
/// primary key (needed to address secret rows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInput {
    pub name: String,
    pub columns: Vec<String>,
    pub pk: Vec<String>,
    pub rows: Vec<String>,
}

impl TableInput {
    pub fn new(
        name: impl Into<String>,
        columns: Vec<String>,
        pk: Vec<String>,
        rows: Vec<String>,
    ) -> Self {
        Self {
            name: name.into(),
            columns,
            pk,
            rows,
        }
    }
}

/// Everything about the archive except the tables.
#[derive(Debug, Clone)]
pub struct ArchiveInput {
    pub project: ManifestProject,
    /// ISO 8601 with milliseconds and `Z`, as the servers write it.
    pub created_at: String,
    pub export_id: Option<String>,
    pub source: Option<ManifestSource>,
    pub summary: Option<ManifestSummary>,
    pub members: Vec<Member>,
    /// The export passphrase: when set, secret columns go to encrypted secrets files.
    pub passphrase: Option<String>,
    pub part_rows: usize,
    pub part_bytes: usize,
}

impl ArchiveInput {
    pub fn new(project_id: impl Into<String>, created_at: impl Into<String>) -> Self {
        Self {
            project: ManifestProject {
                id: project_id.into(),
                name: None,
            },
            created_at: created_at.into(),
            export_id: None,
            source: None,
            summary: None,
            members: Vec::new(),
            passphrase: None,
            part_rows: PART_ROWS,
            part_bytes: PART_BYTES,
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.project.name = Some(name.into());
        self
    }

    pub fn with_passphrase(mut self, passphrase: impl Into<String>) -> Self {
        self.passphrase = Some(passphrase.into());
        self
    }

    pub fn with_summary(mut self, summary: ManifestSummary) -> Self {
        self.summary = Some(summary);
        self
    }

    pub fn with_source(mut self, source: ManifestSource) -> Self {
        self.source = Some(source);
        self
    }

    pub fn with_export_id(mut self, id: impl Into<String>) -> Self {
        self.export_id = Some(id.into());
        self
    }

    pub fn with_members(mut self, members: Vec<Member>) -> Self {
        self.members = members;
        self
    }
}

/// A row's secret values, addressed by primary key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretEntry {
    pub pk: Vec<serde_json::Value>,
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// The plaintext of a `secrets/<table>/0001.json.enc` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretFile {
    pub table: String,
    /// The table's primary-key column names.
    pub pk: Vec<String>,
    pub rows: Vec<SecretEntry>,
}

/// A finished archive, in memory: file name → bytes, plus its manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct Archive {
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: Manifest,
}

impl Archive {
    /// The archive as one tar: `manifest.json` first so a reader finds it at once, then every
    /// table's files and secrets in manifest order, then `members.json` (as `exportTar` builds it).
    pub fn to_tar(&self, mtime_ms: i64) -> Result<Vec<u8>, FormatError> {
        let mut entries = Vec::with_capacity(self.files.len());
        let push = |name: &str, entries: &mut Vec<crate::format::TarEntry>| {
            if let Some(bytes) = self.files.get(name) {
                entries.push(crate::format::TarEntry {
                    name: name.to_string(),
                    bytes: bytes.clone(),
                });
            }
        };
        push("manifest.json", &mut entries);
        for table in &self.manifest.tables {
            for file in table.all_files() {
                push(&file.name, &mut entries);
            }
        }
        push("members.json", &mut entries);
        tar(&entries, mtime_ms)
    }
}

/// Writes an archive. Sealed secret values are opened with `unseal`; when it answers `None` the
/// value is written as null, as the TypeScript does when its server key cannot open a column.
pub fn build_archive(
    input: &ArchiveInput,
    tables: &[TableInput],
    unseal: &dyn Fn(&str) -> Option<serde_json::Value>,
) -> Result<Archive, FormatError> {
    let (raw_key, kdf) = match &input.passphrase {
        Some(passphrase) => {
            let kdf = new_kdf()?;
            (Some(passphrase_key(passphrase, &kdf)?), Some(kdf))
        }
        None => (None, None),
    };
    let mut files = BTreeMap::new();
    let mut manifest_tables = Vec::with_capacity(tables.len());
    for table in tables {
        let info = archive_table(&table.name)
            .ok_or_else(|| FormatError::UnknownTable(table.name.clone()))?;
        let mut entry = ManifestTable {
            name: table.name.clone(),
            columns: table.columns.clone(),
            rows: 0,
            checksum: ZERO_SUM.to_string(),
            files: Vec::new(),
            secret_files: None,
        };
        let mut sum = ZERO_SUM.to_string();
        let mut part = 0usize;
        let mut start = 0usize;
        // Every table has at least one file, even empty (the manifest and the loader rely on it).
        while start < table.rows.len() || part == 0 {
            let mut end = start;
            let mut bytes = 0usize;
            while end < table.rows.len()
                && end - start < input.part_rows.max(1)
                && bytes < input.part_bytes.max(1)
            {
                bytes += table.rows[end].len();
                end += 1;
            }
            part += 1;
            if part > 9999 {
                return Err(FormatError::TooManyParts(table.name.clone()));
            }
            let chunk = &table.rows[start..end];
            let (lines, secrets) = split_secrets(info, &table.columns, &table.pk, chunk, unseal)?;
            let gz = gzip(&lines_to_bytes(&lines))?;
            let name = format!("tables/{}/{:04}.jsonl.gz", table.name, part);
            entry.files.push(ArchiveFileEntry {
                name: name.clone(),
                rows: lines.len() as u64,
                bytes: gz.len() as u64,
                sha256: sha256_hex(&gz),
            });
            files.insert(name, gz);
            if let Some(key) = &raw_key
                && !secrets.is_empty()
            {
                let secret_name = format!("secrets/{}/{:04}.json.enc", table.name, part);
                let secret_file = SecretFile {
                    table: table.name.clone(),
                    pk: table.pk.clone(),
                    rows: secrets,
                };
                let boxed = encrypt_json(key, &secret_file)?;
                let secret_entry = ArchiveFileEntry {
                    name: secret_name.clone(),
                    rows: secret_file.rows.len() as u64,
                    bytes: boxed.len() as u64,
                    sha256: sha256_hex(&boxed),
                };
                entry
                    .secret_files
                    .get_or_insert_with(Vec::new)
                    .push(secret_entry);
                files.insert(secret_name, boxed);
            }
            sum = add_rows(&sum, &lines)?;
            entry.rows += lines.len() as u64;
            start = end;
        }
        entry.checksum = sum;
        manifest_tables.push(entry);
    }
    let manifest = Manifest {
        format: ARCHIVE_FORMAT.to_string(),
        version: ARCHIVE_VERSION,
        schema: ARCHIVE_SCHEMA.to_string(),
        created_at: input.created_at.clone(),
        export_id: input.export_id.clone(),
        source: input.source.clone(),
        project: input.project.clone(),
        summary: input.summary.clone(),
        tables: manifest_tables,
        secrets: ManifestSecrets {
            included: raw_key.is_some(),
            kdf,
            columns: secret_columns(),
        },
        members: Some("members.json".into()),
        excluded: excluded_tables()
            .into_iter()
            .map(|(table, why)| ExcludedTable {
                table: table.into(),
                why: why.into(),
            })
            .collect(),
    };
    files.insert(
        "members.json".into(),
        serde_json::to_vec_pretty(&input.members)?,
    );
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec_pretty(&manifest)?,
    );
    Ok(Archive { files, manifest })
}

/// Takes the secret columns out of rows: each line comes back with its placeholder, and the
/// entries carry the open values for the encrypted file. Row order and every other key keep their
/// place and their exact JSON text.
pub fn split_secrets(
    table: &ArchiveTable,
    columns: &[String],
    pk: &[String],
    lines: &[String],
    unseal: &dyn Fn(&str) -> Option<serde_json::Value>,
) -> Result<(Vec<String>, Vec<SecretEntry>), FormatError> {
    if table.secrets.is_empty() {
        return Ok((lines.to_vec(), Vec::new()));
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut secrets = Vec::new();
    for line in lines {
        let mut row: OrderedObject = serde_json::from_str(line)?;
        let mut values = serde_json::Map::new();
        let mut any = false;
        for spec in table.secrets {
            if !columns.iter().any(|c| c.as_str() == spec.name) {
                continue;
            }
            if let Some(raw) = row.get(spec.name) {
                let value: serde_json::Value = serde_json::from_str(raw.get())?;
                if !is_empty(&value) {
                    // Sealed columns travel open (inside the encrypted file) and are sealed again with the target's key.
                    values.insert(
                        spec.name.to_string(),
                        if spec.sealed {
                            match value {
                                serde_json::Value::String(s) => {
                                    unseal(&s).unwrap_or(serde_json::Value::Null)
                                }
                                _ => serde_json::Value::Null,
                            }
                        } else {
                            value
                        },
                    );
                    any = any || matches!(values.get(spec.name), Some(v) if !v.is_null());
                }
            }
            row.set(spec.name, placeholder(spec.empty)?);
        }
        let text = serde_json::to_string(&row)?;
        if any {
            let parsed: serde_json::Value = serde_json::from_str(&text)?;
            let keys = pk
                .iter()
                .map(|c| parsed.get(c).cloned().unwrap_or(serde_json::Value::Null))
                .collect();
            secrets.push(SecretEntry { pk: keys, values });
        }
        out.push(text);
    }
    Ok((out, secrets))
}

/// `null`, `""` or `{}`, as the table's file holds it in place of the secret.
fn placeholder(empty: SecretEmpty) -> Result<Box<RawValue>, FormatError> {
    let text = match empty {
        SecretEmpty::Null => "null",
        SecretEmpty::EmptyString => "\"\"",
        SecretEmpty::EmptyObject => "{}",
    };
    RawValue::from_string(text.to_string()).map_err(FormatError::from)
}

/// `null`, an empty string or an empty object: what the export leaves out of a secrets file.
fn is_empty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(s) => s.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// A JSON object whose keys keep their order and whose values keep their exact text, unlike
/// `serde_json::Map` (a sorted map without the `preserve_order` feature).
#[derive(Debug, Clone, Default)]
struct OrderedObject(Vec<(String, Box<RawValue>)>);

impl OrderedObject {
    fn get(&self, key: &str) -> Option<&RawValue> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_ref())
    }

    fn set(&mut self, key: &str, value: Box<RawValue>) {
        if let Some(slot) = self.0.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            self.0.push((key.to_string(), value));
        }
    }
}

impl<'de> Deserialize<'de> for OrderedObject {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedObject;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedObject, A::Error> {
                let mut out: Vec<(String, Box<RawValue>)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                        slot.1 = value;
                    } else {
                        out.push((key, value));
                    }
                }
                Ok(OrderedObject(out))
            }
        }
        d.deserialize_map(V)
    }
}

impl Serialize for OrderedObject {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value.as_ref())?;
        }
        map.end()
    }
}

/* ---- reading ---- */

/// One table checked against its manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableVerification {
    pub name: String,
    pub manifest_rows: u64,
    pub actual_rows: u64,
    pub manifest_checksum: String,
    pub actual_checksum: String,
    /// Rows written on the source during the export that its archive leaves out (a target's count).
    pub skipped_rows: u64,
    pub matches: bool,
}

/// Every table of an archive, recomputed from its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveVerification {
    pub tables: Vec<TableVerification>,
    pub rows: u64,
    pub ok: bool,
}

/// An archive opened for reading: its files and its manifest, already checked for shape.
#[derive(Debug, Clone)]
pub struct ArchiveReader {
    files: BTreeMap<String, Vec<u8>>,
    manifest: Manifest,
}

impl ArchiveReader {
    /// Opens files by name. `manifest.json` must be there; every file it names must be too.
    pub fn new(files: BTreeMap<String, Vec<u8>>) -> Result<Self, ImportError> {
        let raw = files.get("manifest.json").ok_or_else(|| {
            ImportError::invalid("This tar has no manifest.json: it is not a FullRevenue export.")
        })?;
        let manifest = Manifest::parse(raw)?;
        crate::manifest::check_manifest(&manifest)?;
        for file in manifest.files() {
            if !files.contains_key(&file.name) {
                return Err(ImportError::invalid(format!(
                    "{} is in the manifest but not in the archive.",
                    file.name
                )));
            }
        }
        if let Some(members) = &manifest.members
            && !files.contains_key(members)
        {
            return Err(ImportError::invalid(format!(
                "{members} is in the manifest but not in the archive."
            )));
        }
        Ok(Self { files, manifest })
    }

    /// Opens a tar (`fullrevenue-cli export` writes one).
    pub fn from_tar(bytes: &[u8]) -> Result<Self, ImportError> {
        let entries = untar(bytes)
            .map_err(|e| ImportError::invalid(format!("This tar cannot be read: {e}")))?;
        let files = entries.into_iter().map(|e| (e.name, e.bytes)).collect();
        Self::new(files)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }

    /// The manifest entry for a file, or an error naming it.
    pub fn manifest_file(&self, name: &str) -> Result<ManifestFileRef<'_>, ImportError> {
        self.manifest
            .file(name)
            .ok_or_else(|| ImportError::invalid(format!("{name} is not in the manifest.")))
    }

    /// Checks a file's whole-file SHA-256 against the manifest (what `applyFile` does first).
    pub fn check_file(&self, entry: &ArchiveFileEntry) -> Result<&[u8], ImportError> {
        let bytes = self.files.get(&entry.name).ok_or_else(|| {
            ImportError::invalid(format!(
                "{} is in the manifest but not in the archive.",
                entry.name
            ))
        })?;
        if sha256_hex(bytes) != entry.sha256 {
            return Err(ImportError::checksum(format!(
                "{} does not match the manifest's checksum (damaged or from another export).",
                entry.name
            )));
        }
        Ok(bytes)
    }

    /// The rows of a table, in file order, after checking every file, the row count and the table
    /// checksum. The lines are the exact text the manifest's checksum covers.
    pub fn rows(&self, table: &str) -> Result<Vec<String>, ImportError> {
        let entry = self
            .manifest
            .table(table)
            .ok_or_else(|| ImportError::invalid(format!("The manifest has no table {table}.")))?;
        let mut lines = Vec::new();
        for file in &entry.files {
            let bytes = self.check_file(file)?;
            let raw = gunzip_part(&file.name, bytes)?;
            let part = bytes_to_lines(&raw);
            if part.len() as u64 != file.rows {
                return Err(ImportError::checksum(format!(
                    "{} holds {} rows, the manifest says {}.",
                    file.name,
                    part.len(),
                    file.rows
                )));
            }
            lines.extend(part);
        }
        if lines.len() as u64 != entry.rows {
            return Err(ImportError::checksum(format!(
                "The archive's {table} file holds {} rows, the manifest says {}.",
                lines.len(),
                entry.rows
            )));
        }
        let sum = add_rows(ZERO_SUM, &lines).map_err(|e| ImportError::invalid(e.to_string()))?;
        if sum != entry.checksum {
            return Err(ImportError::checksum(format!(
                "The archive's {table} rows do not match its checksum (damaged or edited)."
            )));
        }
        Ok(lines)
    }

    /// The secrets of a table from its encrypted files, opened with the export passphrase.
    pub fn secrets(&self, table: &str, passphrase: &str) -> Result<Vec<SecretEntry>, ImportError> {
        let entry = self
            .manifest
            .table(table)
            .ok_or_else(|| ImportError::invalid(format!("The manifest has no table {table}.")))?;
        let Some(kdf) = self
            .manifest
            .secrets
            .kdf
            .as_ref()
            .filter(|_| self.manifest.secrets.included)
        else {
            return Err(ImportError::passphrase(
                "The archive has no encrypted secrets.",
            ));
        };
        let key =
            passphrase_key(passphrase, kdf).map_err(|e| ImportError::passphrase(e.to_string()))?;
        let mut rows = Vec::new();
        for file in entry.secret_files.iter().flatten() {
            let bytes = self.check_file(file)?;
            let opened: SecretFile =
                decrypt_json(&key, bytes).map_err(|e| ImportError::passphrase(e.to_string()))?;
            if opened.table != table {
                return Err(ImportError::invalid(format!(
                    "{} holds secrets for {}, not {table}.",
                    file.name, opened.table
                )));
            }
            rows.extend(opened.rows);
        }
        Ok(rows)
    }

    /// `members.json` (empty when the archive has none).
    pub fn members(&self) -> Result<Vec<Member>, ImportError> {
        let Some(name) = &self.manifest.members else {
            return Ok(Vec::new());
        };
        let bytes = self.files.get(name).ok_or_else(|| {
            ImportError::invalid(format!("{name} is in the manifest but not in the archive."))
        })?;
        serde_json::from_slice(bytes)
            .map_err(|e| ImportError::invalid(format!("{name} is not a list of members: {e}")))
    }

    /// Recomputes every table's row count and checksum and every file's digest. A difference is
    /// reported in [`TableVerification::matches`], not as an error: a move's verification lists it.
    pub fn verify(&self) -> Result<ArchiveVerification, ImportError> {
        let mut tables = Vec::with_capacity(self.manifest.tables.len());
        let mut rows = 0;
        for entry in &self.manifest.tables {
            for file in entry.all_files() {
                self.check_file(file)?;
            }
            let mut lines = Vec::new();
            for file in &entry.files {
                let bytes = self.check_file(file)?;
                let raw = gunzip_part(&file.name, bytes)?;
                lines.extend(bytes_to_lines(&raw));
            }
            let actual_checksum =
                add_rows(ZERO_SUM, &lines).map_err(|e| ImportError::invalid(e.to_string()))?;
            let actual_rows = lines.len() as u64;
            rows += actual_rows;
            tables.push(TableVerification {
                name: entry.name.clone(),
                manifest_rows: entry.rows,
                actual_rows,
                manifest_checksum: entry.checksum.clone(),
                actual_checksum: actual_checksum.clone(),
                skipped_rows: 0,
                matches: actual_rows == entry.rows && actual_checksum == entry.checksum,
            });
        }
        let ok = tables.iter().all(|t| t.matches);
        Ok(ArchiveVerification { tables, rows, ok })
    }
}

/// Encrypts one secrets file (the API's per-file upload path).
pub fn write_secret_file(key: &[u8; 32], file: &SecretFile) -> Result<Vec<u8>, FormatError> {
    encrypt_json(key, file)
}

/// Opens one secrets file.
pub fn read_secret_file(key: &[u8; 32], bytes: &[u8]) -> Result<SecretFile, PassphraseError> {
    decrypt_json(key, bytes)
}

/// The KDF and key of an archive's secrets, or `None` when it has none.
pub fn archive_key(
    passphrase: Option<&str>,
    manifest: &Manifest,
) -> Result<Option<(Kdf, [u8; 32])>, ImportError> {
    if !manifest.secrets.included {
        return Ok(None);
    }
    let Some(passphrase) = passphrase else {
        return Err(ImportError::passphrase(
            "The archive has encrypted secrets: send the export passphrase.",
        ));
    };
    let Some(kdf) = manifest.secrets.kdf.clone() else {
        return Err(ImportError::passphrase(
            "The archive says its secrets are included but names no key derivation; it is damaged.",
        ));
    };
    let key =
        passphrase_key(passphrase, &kdf).map_err(|e| ImportError::passphrase(e.to_string()))?;
    Ok(Some((kdf, key)))
}
