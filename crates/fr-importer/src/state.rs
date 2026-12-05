//! State file shapes, ported from `packages/importer/src/state.ts` and the archive progress types
//! in `packages/db/src/schema.ts`.
//!
//! The import state file makes a run resumable and a re-run incremental: the catalog map (source
//! id → target id), the customer walk cursor and counters, and the problems worth reporting. It
//! is written to a temporary file and renamed, so a crash never leaves half a state file; that
//! write is the CLI's job, [`save_state_json`] only produces the bytes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::format::{FormatError, ZERO_SUM, add_sums};

/// The most problems a state file keeps (a huge import must not grow it without bound).
pub const MAX_PROBLEMS: usize = 1000;

/// Kinds of problem, in the order `formatReport` prints them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProblemKind {
    /// Store keys to re-enter in the target: they cannot be exported.
    Credentials,
    /// A Google purchase token is missing (looked up later with the service account).
    Token,
    /// Data that was not imported.
    Skipped,
    /// Worth knowing.
    Note,
    Error,
}

/// One problem worth showing at the end of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub kind: ProblemKind,
    pub message: String,
}

/// Adds a problem once (the same message twice is one problem), capped at [`MAX_PROBLEMS`].
pub fn add_problem(list: &mut Vec<Problem>, problem: Problem) {
    if list.len() >= MAX_PROBLEMS
        || list
            .iter()
            .any(|p| p.kind == problem.kind && p.message == problem.message)
    {
        return;
    }
    list.push(problem);
}

/// A RevenueCat app and the target app it maps to (`null` until created).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedApp {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub app_type: String,
    pub name: String,
    pub identifier: Option<String>,
}

/// A RevenueCat product and the target product it maps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedProduct {
    pub id: Option<String>,
    pub store_identifier: String,
    pub app_id: Option<String>,
    pub rc_app_id: String,
    #[serde(rename = "type")]
    pub product_type: String,
}

/// A RevenueCat object matched by its lookup key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedKey {
    pub id: Option<String>,
    pub lookup_key: String,
}

/// Source id → target object, for the four catalog kinds and their natural keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogMap {
    pub apps: BTreeMap<String, MappedApp>,
    pub products: BTreeMap<String, MappedProduct>,
    pub entitlements: BTreeMap<String, MappedKey>,
    pub offerings: BTreeMap<String, MappedKey>,
    pub packages: BTreeMap<String, MappedKey>,
}

impl CatalogMap {
    pub fn new() -> Self {
        Self::default()
    }
}

/// `state.catalog`: the map plus whether the catalog was fully synced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogState {
    #[serde(flatten)]
    pub map: CatalogMap,
    pub done: bool,
}

/// The customer walk's progress and counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerState {
    /// Full passes over the source's customer list; a re-run after a complete pass starts the next one.
    pub pass: u32,
    /// Last source customer id of the last imported page (the resume point).
    pub after: Option<String>,
    pub complete: bool,
    pub pages: u64,
    pub imported: u64,
    pub created: u64,
    pub merged: u64,
    pub subscriptions: u64,
    pub purchases: u64,
    pub needs_token_refresh: u64,
    /// The list walk of this pass is done; only the catch-up (RevenueCat ids FullRevenue lacks) is left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walked: Option<bool>,
    /// Customers the catch-up imported (RevenueCat's list order shifted them past the walk).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caught_up: Option<u64>,
}

impl CustomerState {
    /// A fresh pass. Counters start at zero; a new pass after a complete one resets them.
    pub fn new(pass: u32) -> Self {
        Self {
            pass,
            after: None,
            complete: false,
            pages: 0,
            imported: 0,
            created: 0,
            merged: 0,
            subscriptions: 0,
            purchases: 0,
            needs_token_refresh: 0,
            walked: None,
            caught_up: None,
        }
    }

    /// Starts the next pass, as `runImport` does when the previous one finished.
    pub fn next_pass(&self) -> Self {
        Self::new(self.pass + 1)
    }
}

/// Where the source and the target are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSource {
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateTarget {
    pub url: String,
    pub project: String,
}

/// `fullrevenue-import-<project>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportState {
    pub version: u32,
    pub source: StateSource,
    pub target: StateTarget,
    pub started_at: String,
    pub updated_at: String,
    pub catalog: CatalogState,
    pub customers: CustomerState,
    pub problems: Vec<Problem>,
}

/// The state file's version; another one is refused rather than half-read.
pub const STATE_VERSION: u32 = 1;

pub fn new_state(
    source: impl Into<String>,
    target: StateTarget,
    now: impl Into<String>,
) -> ImportState {
    let now = now.into();
    ImportState {
        version: STATE_VERSION,
        source: StateSource {
            project: source.into(),
        },
        target,
        started_at: now.clone(),
        updated_at: now,
        catalog: CatalogState::default(),
        customers: CustomerState::new(1),
        problems: Vec::new(),
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StateError {
    #[error("{0} was written by a different importer version; move it away or pass --restart.")]
    Version(String),
    #[error("{0} is not a valid state file: {1}")]
    Json(String, String),
}

/// Reads a state file. `path` is only used in the error message.
pub fn load_state(path: &str, text: &str) -> Result<ImportState, StateError> {
    let state: ImportState = serde_json::from_str(text)
        .map_err(|e| StateError::Json(path.to_string(), e.to_string()))?;
    if state.version != STATE_VERSION {
        return Err(StateError::Version(path.to_string()));
    }
    Ok(state)
}

/// The bytes of a state file (`JSON.stringify(s, null, 2)`): the CLI writes them to a temporary
/// file and renames it over the previous one.
pub fn save_state_json(state: &ImportState) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(state)
}

/// Where an export stopped inside a table (`project_exports.progress`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveProgress {
    /// Index into the archive's table list.
    pub table: usize,
    /// The last row read, by primary key (`null` at the start of a table).
    pub cursor: Option<Vec<Value>>,
    /// The part number written so far for this table.
    pub part: u32,
    /// Rows written for this table so far.
    pub rows: u64,
    /// The sum of those rows' hashes, modulo 2^256.
    pub sum: String,
}

impl ArchiveProgress {
    /// The progress of an export that has not read anything yet.
    pub fn start() -> Self {
        Self {
            table: 0,
            cursor: None,
            part: 0,
            rows: 0,
            sum: ZERO_SUM.to_string(),
        }
    }

    /// Moves to the next table, resetting the per-table part, rows and sum.
    pub fn next_table(&self) -> Self {
        Self {
            table: self.table + 1,
            cursor: None,
            part: 0,
            rows: 0,
            sum: ZERO_SUM.to_string(),
        }
    }
}

impl Default for ArchiveProgress {
    fn default() -> Self {
        Self::start()
    }
}

/// A file whose rows an import left out (their parent row is not in the archive: the source kept
/// serving while it was exported), with its count and checksum so verification still adds up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub table: String,
    pub rows: u64,
    pub sum: String,
}

/// Rows and their checksum for one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowsSum {
    pub rows: u64,
    pub sum: String,
}

/// `project_imports.files_done` and `report.skipped_files`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    /// File name → SHA-256 of the bytes applied, so a re-sent file is skipped.
    pub files_done: BTreeMap<String, String>,
    /// File name → the rows it left out.
    pub skipped_files: BTreeMap<String, SkippedFile>,
}

/// Adds up the rows each file left out, per table.
pub fn skipped_by_table(
    files: &BTreeMap<String, SkippedFile>,
) -> Result<BTreeMap<String, RowsSum>, FormatError> {
    let mut out: BTreeMap<String, RowsSum> = BTreeMap::new();
    for file in files.values() {
        let current = out.entry(file.table.clone()).or_insert_with(|| RowsSum {
            rows: 0,
            sum: ZERO_SUM.to_string(),
        });
        current.rows += file.rows;
        current.sum = add_sums(&current.sum, &file.sum)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_state_has_the_shape_the_cli_writes() {
        let state = new_state(
            "projRC1234",
            StateTarget {
                url: "https://fr.example.com".into(),
                project: "proj_1".into(),
            },
            "2026-11-30T00:00:00.000Z",
        );
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["source"]["project"], "projRC1234");
        assert_eq!(json["customers"]["pass"], 1);
        assert_eq!(json["customers"]["needsTokenRefresh"], 0);
        assert_eq!(json["catalog"]["done"], false);
        assert_eq!(json["catalog"]["apps"], json!({}));
        assert_eq!(json["problems"], json!([]));
    }

    #[test]
    fn a_state_file_round_trips_and_another_version_is_refused() {
        let mut state = new_state(
            "rc",
            StateTarget {
                url: "https://x".into(),
                project: "p".into(),
            },
            "2026-11-30T00:00:00.000Z",
        );
        state.customers.imported = 12;
        state.customers.after = Some("user_9".into());
        let text = save_state_json(&state).unwrap();
        assert!(text.contains("\n  \"version\": 1,"));
        assert_eq!(load_state("state.json", &text).unwrap(), state);
        let mut other = serde_json::to_value(&state).unwrap();
        other["version"] = json!(2);
        let err = load_state("state.json", &other.to_string()).unwrap_err();
        assert!(err.to_string().contains("move it away or pass --restart"));
    }

    #[test]
    fn a_new_pass_resets_the_counters_and_keeps_the_pass_number() {
        let mut c = CustomerState::new(3);
        c.imported = 9;
        c.complete = true;
        let next = c.next_pass();
        assert_eq!(next.pass, 4);
        assert_eq!(next.imported, 0);
        assert!(!next.complete);
    }

    #[test]
    fn problems_are_added_once_and_capped() {
        let mut list = Vec::new();
        add_problem(
            &mut list,
            Problem {
                kind: ProblemKind::Note,
                message: "same".into(),
            },
        );
        add_problem(
            &mut list,
            Problem {
                kind: ProblemKind::Note,
                message: "same".into(),
            },
        );
        add_problem(
            &mut list,
            Problem {
                kind: ProblemKind::Skipped,
                message: "same".into(),
            },
        );
        assert_eq!(list.len(), 2);
        let mut many = Vec::new();
        for i in 0..(MAX_PROBLEMS + 10) {
            add_problem(
                &mut many,
                Problem {
                    kind: ProblemKind::Note,
                    message: format!("m{i}"),
                },
            );
        }
        assert_eq!(many.len(), MAX_PROBLEMS);
    }

    #[test]
    fn archive_progress_starts_and_moves_on() {
        let p = ArchiveProgress::start();
        assert_eq!(p.table, 0);
        assert_eq!(p.cursor, None);
        assert_eq!(p.sum, ZERO_SUM);
        let next = p.next_table();
        assert_eq!(next.table, 1);
        assert_eq!(next.part, 0);
    }

    #[test]
    fn skipped_rows_add_up_per_table() {
        let mut files = BTreeMap::new();
        let a = crate::format::add_rows(ZERO_SUM, &["{\"id\":\"a\"}".to_string()]).unwrap();
        let b = crate::format::add_rows(ZERO_SUM, &["{\"id\":\"b\"}".to_string()]).unwrap();
        files.insert(
            "tables/customer_aliases/0001.jsonl.gz".into(),
            SkippedFile {
                table: "customer_aliases".into(),
                rows: 1,
                sum: a.clone(),
            },
        );
        files.insert(
            "tables/customer_aliases/0002.jsonl.gz".into(),
            SkippedFile {
                table: "customer_aliases".into(),
                rows: 1,
                sum: b.clone(),
            },
        );
        files.insert(
            "tables/events/0001.jsonl.gz".into(),
            SkippedFile {
                table: "events".into(),
                rows: 1,
                sum: b.clone(),
            },
        );
        let out = skipped_by_table(&files).unwrap();
        assert_eq!(
            out["customer_aliases"],
            RowsSum {
                rows: 2,
                sum: add_sums(&a, &b).unwrap()
            }
        );
        assert_eq!(out["events"].rows, 1);
    }
}
