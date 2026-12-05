//! `fr-importer`: migration archives and the RevenueCat importer, ported from
//! `apps/server/src/services/archive` and `packages/importer`.
//!
//! Everything here is pure and offline: bytes in, bytes out. There is no database, no HTTP
//! client and no filesystem access, so the same code runs in the Workers bundle, in the
//! self-host binary and in tests.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `services/archive/format.ts` | [`format`] |
//! | `services/archive/tables.ts` (metadata) | [`tables`] |
//! | `services/archive/export.ts` (manifest) | [`manifest`] |
//! | `services/archive/export.ts` + `import.ts` (files) | [`archive`] |
//! | `services/archive/import.ts` (`planImport`, `checkManifest`) | [`plan`] |
//! | `importer/src/revenuecat.ts` | [`revenuecat`] |
//! | `importer/src/convert.ts` | [`convert`] |
//! | `importer/src/catalog.ts` | [`catalog`] |
//! | `importer/src/state.ts` | [`state`] |
//! | `importer/src/run.ts` (`formatReport`) | [`report`] |
//! | `importer/src/plan.ts` (cutover steps) | [`cutover`] |
//! | `importer/src/move/core.ts` (state and reports) | [`move_state`] |
//!
//! What a load preserves: every row's primary key and values exactly as the archive holds them
//! (the SQL upsert keys on the primary key, so sending a file twice changes nothing), the project
//! id, the SDK keys, the web addresses, and — when the archive has them — store credentials and
//! webhook secrets once decrypted. Columns listed as `local` in [`tables`] (the owner, move state,
//! DNS proof, an OAuth grant) stay on each server. Conflicts (another project with the same id, a
//! taken SDK key or web address) are computed by [`plan_import`] before anything is written.
//!
//! Secrets: only the secret columns are encrypted (AES-256-GCM, key derived with PBKDF2-SHA256,
//! 100,000 rounds, 16-byte salt), in `secrets/<table>/0001.json.enc`. Table rows, the manifest,
//! `members.json` and file names are plaintext, exactly as in the TypeScript archive; there is no
//! archive-wide encryption. A missing or wrong passphrase is refused before a file is applied.
//!
//! What stays outside this crate: the SQL that reads pages of a table (the export side), the
//! SQL upsert that applies rows (the import side), the R2/disk stores, and the HTTP clients for
//! RevenueCat and the target server.

#![forbid(unsafe_code)]

pub mod archive;
pub mod catalog;
pub mod convert;
pub mod cutover;
pub mod error;
pub mod format;
pub mod manifest;
pub mod move_state;
pub mod plan;
pub mod report;
pub mod revenuecat;
pub mod state;
pub mod tables;

pub use archive::{
    Archive, ArchiveInput, ArchiveReader, ArchiveVerification, PART_BYTES, PART_ROWS, SecretEntry,
    SecretFile, TableInput, TableVerification, archive_key, build_archive, read_secret_file,
    split_secrets, write_secret_file,
};
pub use catalog::{
    CatalogAction, CatalogCounts, CatalogOptions, CatalogPlan, CatalogReport, CatalogSnapshot,
    PackageAttachment, TargetCatalog, app_identifier, credentials_configured, credentials_needed,
    plan_catalog,
};
pub use convert::{
    Conversion, ImportAttribute, ImportCustomer, ImportPrice, ImportPurchase, ImportSubscription,
    ImportTransaction, RcCustomerBundle, TokenBook, TokenCsvError, base_order_id, parse_token_csv,
    to_import_customer,
};
pub use cutover::{CutoverInput, CutoverProject, PlanStep, build_cutover_plan, format_plan};
pub use error::{ImportError, ImportErrorCode};
pub use format::{
    FormatError, KDF_ITERATIONS, Kdf, PassphraseError, TarEntry, ZERO_SUM, add_rows, add_sums,
    bytes_to_lines, decrypt_json, encrypt_json, gunzip, gzip, hex, lines_to_bytes, new_kdf,
    passphrase_key, random_passphrase, sha256, sha256_hex, tar, untar,
};
pub use manifest::{
    ArchiveFileEntry, ExcludedTable, Manifest, ManifestFileRef, ManifestProject, ManifestSecrets,
    ManifestSource, ManifestSummary, ManifestTable, Member, SummaryApp, check_manifest,
    schema_number,
};
pub use move_state::{
    AppRef, FinishReport, MemberRef, MoveMode, MoveState, MoveVerifyTable, NotificationUrl, Phase,
    WebhookRef, format_finish, format_verify, manifest_files, new_move_state,
};
pub use plan::{
    BeginOptions, ExistingProject, Plan, PlanProject, PlanTable, TargetState, check_begin,
    plan_import,
};
pub use report::{
    ImportReport, Mismatch, MismatchKind, ReadIdsError, VerifyCustomers, VerifyReport,
    VerifyTotals, format_report, format_verify as format_verify_report, read_ids,
};
pub use state::{
    ArchiveProgress, CatalogMap, ImportProgress, ImportState, Problem, ProblemKind, SkippedFile,
    add_problem, load_state, new_state, save_state_json, skipped_by_table,
};
pub use tables::{
    ARCHIVE_FORMAT, ARCHIVE_SCHEMA, ARCHIVE_TABLES, ARCHIVE_VERSION, ArchiveTable, NOT_EXPORTED,
    Scope, SecretColumn, SecretEmpty, archive_table, is_exported, is_local_column,
    not_exported_why, secret_columns,
};
