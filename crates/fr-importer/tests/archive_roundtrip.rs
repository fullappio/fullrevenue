//! Export → archive → import round trips, and what a damaged archive is refused for.
//!
//! The TypeScript archive is gzip JSON Lines per table, a manifest with row counts and checksums,
//! `members.json`, and passphrase-encrypted secrets. These tests build small archives, read them
//! back, and break them in the ways a real target must catch.

use std::collections::BTreeMap;

use fr_importer::{
    Archive, ArchiveInput, ArchiveReader, ImportErrorCode, Manifest, ManifestSource,
    ManifestSummary, Member, SummaryApp, TableInput, ZERO_SUM, build_archive,
};
use serde_json::{Value, json};

const PASS: &str = "correct horse battery staple";

fn member() -> Member {
    Member {
        email: "owner@example.com".into(),
        name: Some("Owner".into()),
        role: "admin".into(),
        owner: true,
    }
}

fn tables(rows: usize) -> Vec<TableInput> {
    let customers: Vec<String> = (1..=rows)
        .map(|i| format!(r#"{{"id":"cus_{i}","first_seen_at":{i}}}"#))
        .collect();
    vec![
        TableInput::new("customers", vec!["id".into(), "first_seen_at".into()], vec!["id".into()], customers),
        TableInput::new(
            "apps",
            vec!["id".into(), "name".into(), "credentials".into(), "secrets".into(), "secret_hints".into(), "extra".into()],
            vec!["id".into()],
            vec![
                r#"{"id":"app_1","name":"iOS","credentials":{"k":"v"},"secrets":"cipher","secret_hints":{"h":"x"},"extra":{"nested":[1,2]}}"#.to_string(),
                r#"{"id":"app_2","name":"Android","credentials":{},"secrets":null,"secret_hints":{},"extra":null}"#.to_string(),
            ],
        ),
    ]
}

fn input(passphrase: Option<&str>) -> ArchiveInput {
    let mut input = ArchiveInput::new("proj_1", "2026-11-30T00:00:00.000Z")
        .with_name("Scanner")
        .with_export_id("exp_1")
        .with_source(ManifestSource {
            url: Some("http://source.test".into()),
            edition: Some("self-hosted".into()),
        })
        .with_summary(ManifestSummary {
            apps: vec![SummaryApp {
                id: "app_1".into(),
                name: "iOS".into(),
                app_type: "app_store".into(),
                public_key: "appl_key".into(),
            }],
            web_slug: Some("scanner".into()),
            custom_domain: None,
            verified_slug: None,
        })
        .with_members(vec![member()]);
    if let Some(passphrase) = passphrase {
        input = input.with_passphrase(passphrase);
    }
    input
}

fn unseal(value: &str) -> Option<Value> {
    (value == "cipher").then(|| json!({"stripe_secret_key": "sk_live_1"}))
}

fn build(passphrase: Option<&str>) -> Archive {
    build_archive(&input(passphrase), &tables(5), &unseal).unwrap()
}

fn edit_manifest(files: &mut BTreeMap<String, Vec<u8>>, edit: impl FnOnce(&mut Value)) {
    let mut manifest: Value = serde_json::from_slice(files.get("manifest.json").unwrap()).unwrap();
    edit(&mut manifest);
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
}

fn reader(archive: &Archive) -> ArchiveReader {
    ArchiveReader::new(archive.files.clone()).unwrap()
}

#[test]
fn an_archive_round_trips_with_its_manifest_files_and_members() {
    let archive = build(Some(PASS));
    let manifest = &archive.manifest;
    assert_eq!(manifest.format, "fullrevenue-export");
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.schema, "0048_pro_live_gate");
    assert_eq!(manifest.project.name.as_deref(), Some("Scanner"));
    assert_eq!(manifest.members.as_deref(), Some("members.json"));
    assert!(manifest.secrets.included);
    assert!(manifest.secrets.kdf.is_some());
    assert!(
        manifest
            .secrets
            .columns
            .contains(&"apps.secrets".to_string())
    );
    assert!(
        manifest
            .excluded
            .iter()
            .any(|e| e.table == "users" && e.why.contains("members.json"))
    );
    assert!(
        !manifest
            .excluded
            .iter()
            .any(|e| e.table == "billing_accounts")
    );

    let customers = manifest.table("customers").unwrap();
    assert_eq!((customers.rows, customers.files.len()), (5, 1));
    assert_eq!(customers.files[0].name, "tables/customers/0001.jsonl.gz");
    assert_eq!(customers.files[0].rows, 5);
    assert_eq!(
        customers.checksum,
        fr_importer::add_rows(ZERO_SUM, &tables(5)[0].rows).unwrap()
    );

    let apps = manifest.table("apps").unwrap();
    assert_eq!(apps.rows, 2);
    assert_eq!(apps.secret_files.as_ref().unwrap().len(), 1);
    assert_eq!(
        apps.secret_files.as_ref().unwrap()[0].name,
        "secrets/apps/0001.json.enc"
    );

    let opened = reader(&archive);
    assert_eq!(opened.rows("customers").unwrap(), tables(5)[0].rows);
    let app_rows = opened.rows("apps").unwrap();
    // Secret columns are emptied in place, every other key keeps its place and its exact text.
    assert_eq!(
        app_rows[0],
        r#"{"id":"app_1","name":"iOS","credentials":{},"secrets":null,"secret_hints":{},"extra":{"nested":[1,2]}}"#
    );
    assert_eq!(
        app_rows[1],
        r#"{"id":"app_2","name":"Android","credentials":{},"secrets":null,"secret_hints":{},"extra":null}"#
    );
    assert_eq!(opened.members().unwrap(), vec![member()]);

    let secrets = opened.secrets("apps", PASS).unwrap();
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].pk, vec![json!("app_1")]);
    assert_eq!(secrets[0].values["credentials"], json!({"k": "v"}));
    assert_eq!(
        secrets[0].values["secrets"],
        json!({"stripe_secret_key": "sk_live_1"})
    );
    assert_eq!(secrets[0].values["secret_hints"], json!({"h": "x"}));

    let verification = opened.verify().unwrap();
    assert!(verification.ok);
    assert_eq!(verification.tables.len(), 2);
    assert_eq!(verification.rows, 7);
    assert!(
        verification
            .tables
            .iter()
            .all(|t| t.matches && t.manifest_checksum == t.actual_checksum)
    );
}

#[test]
fn the_tar_holds_the_same_archive_with_the_manifest_first() {
    let archive = build(Some(PASS));
    let tar = archive.to_tar(1_700_000_000_000).unwrap();
    let opened = ArchiveReader::from_tar(&tar).unwrap();
    assert_eq!(opened.rows("customers").unwrap().len(), 5);
    assert_eq!(opened.secrets("apps", PASS).unwrap().len(), 1);
    let entries = fr_importer::untar(&tar).unwrap();
    assert_eq!(entries[0].name, "manifest.json");
    assert_eq!(entries.last().unwrap().name, "members.json");
}

#[test]
fn without_a_passphrase_secrets_stay_out_of_the_archive() {
    let archive = build(None);
    assert!(!archive.manifest.secrets.included);
    assert!(archive.manifest.secrets.kdf.is_none());
    assert!(
        archive
            .manifest
            .table("apps")
            .unwrap()
            .secret_files
            .is_none()
    );
    assert!(!archive.files.keys().any(|k| k.starts_with("secrets/")));
    let opened = reader(&archive);
    assert_eq!(
        opened.rows("apps").unwrap()[0],
        r#"{"id":"app_1","name":"iOS","credentials":{},"secrets":null,"secret_hints":{},"extra":{"nested":[1,2]}}"#
    );
    let e = opened.secrets("apps", PASS).unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Passphrase);
    assert!(e.message.contains("no encrypted secrets"));
}

#[test]
fn a_wrong_passphrase_is_reported_as_such() {
    let archive = build(Some(PASS));
    let opened = reader(&archive);
    let e = opened.secrets("apps", "not the passphrase").unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Passphrase);
    assert!(e.message.contains("passphrase is wrong"));
}

#[test]
fn a_file_that_does_not_match_its_checksum_is_refused() {
    let mut archive = build(Some(PASS));
    let bytes = archive
        .files
        .get_mut("tables/customers/0001.jsonl.gz")
        .unwrap();
    bytes[0] ^= 0xff;
    let opened = reader(&archive);
    let e = opened.rows("customers").unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
    assert!(e.message.contains("does not match the manifest's checksum"));
    let e = opened.verify().unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
}

#[test]
fn a_row_count_that_does_not_match_is_refused() {
    let archive = build(Some(PASS));
    let mut files = archive.files.clone();
    edit_manifest(&mut files, |m| m["tables"][0]["rows"] = json!(6));
    let opened = ArchiveReader::new(files).unwrap();
    let e = opened.rows("customers").unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
    assert_eq!(
        e.message,
        "The archive's customers file holds 5 rows, the manifest says 6."
    );

    let mut files = archive.files.clone();
    edit_manifest(&mut files, |m| {
        m["tables"][0]["files"][0]["rows"] = json!(4)
    });
    let opened = ArchiveReader::new(files).unwrap();
    let e = opened.rows("customers").unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
    assert!(
        e.message
            .contains("tables/customers/0001.jsonl.gz holds 5 rows, the manifest says 4")
    );
}

#[test]
fn a_table_checksum_that_does_not_match_is_refused_but_verify_reports_it() {
    let archive = build(Some(PASS));
    let mut files = archive.files.clone();
    edit_manifest(&mut files, |m| {
        m["tables"][0]["checksum"] = json!("1".repeat(64))
    });
    let opened = ArchiveReader::new(files).unwrap();
    let e = opened.rows("customers").unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
    assert!(e.message.contains("do not match its checksum"));
    let verification = opened.verify().unwrap();
    assert!(!verification.ok);
    assert!(!verification.tables[0].matches);
    assert_eq!(verification.tables[0].manifest_checksum, "1".repeat(64));
    assert_eq!(verification.tables[0].actual_rows, 5);
}

#[test]
fn a_missing_file_is_named_and_a_tampered_secrets_file_is_refused() {
    let mut archive = build(Some(PASS));
    archive.files.remove("tables/customers/0001.jsonl.gz");
    let e = ArchiveReader::new(archive.files.clone()).unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Invalid);
    assert!(
        e.message
            .contains("tables/customers/0001.jsonl.gz is in the manifest but not in the archive")
    );

    let mut archive = build(Some(PASS));
    let bytes = archive.files.get_mut("secrets/apps/0001.json.enc").unwrap();
    bytes[10] ^= 0xff;
    let opened = reader(&archive);
    let e = opened.secrets("apps", PASS).unwrap_err();
    assert_eq!(e.code, ImportErrorCode::Checksum);
}

#[test]
fn parts_split_at_the_row_limit_and_an_empty_table_still_has_a_file() {
    let rows: Vec<String> = (1..=5).map(|i| format!(r#"{{"id":"cus_{i}"}}"#)).collect();
    let table = TableInput::new("customers", vec!["id".into()], vec!["id".into()], rows);
    let mut input = ArchiveInput::new("proj_1", "2026-11-30T00:00:00.000Z");
    input.part_rows = 2;
    let archive = build_archive(&input, std::slice::from_ref(&table), &|_| None).unwrap();
    let entry = archive.manifest.table("customers").unwrap();
    assert_eq!(entry.files.len(), 3);
    assert_eq!(
        entry.files.iter().map(|f| f.rows).collect::<Vec<_>>(),
        vec![2, 2, 1]
    );
    assert_eq!(entry.files[2].name, "tables/customers/0003.jsonl.gz");
    assert_eq!(entry.rows, 5);
    let opened = reader(&archive);
    assert_eq!(opened.rows("customers").unwrap(), table.rows);

    let empty = TableInput::new("customers", vec!["id".into()], vec!["id".into()], vec![]);
    let archive = build_archive(&input, &[empty], &|_| None).unwrap();
    let entry = archive.manifest.table("customers").unwrap();
    assert_eq!((entry.rows, entry.files.len()), (0, 1));
    assert_eq!(entry.checksum, ZERO_SUM);
    assert_eq!(entry.files[0].rows, 0);
    assert_eq!(
        reader(&archive).rows("customers").unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_sealed_value_that_cannot_be_opened_travels_as_null() {
    let table = TableInput::new(
        "apps",
        vec!["id".into(), "secrets".into()],
        vec!["id".into()],
        vec![r#"{"id":"app_1","secrets":"not-openable"}"#.to_string()],
    );
    let archive = build_archive(&input(Some(PASS)), &[table], &|_| None).unwrap();
    let opened = reader(&archive);
    assert_eq!(
        opened.rows("apps").unwrap(),
        vec![r#"{"id":"app_1","secrets":null}"#]
    );
    // The entry is left out: every value is null.
    assert!(opened.secrets("apps", PASS).unwrap().is_empty());
}

#[test]
fn the_manifest_is_json_and_matches_the_ported_shape() {
    let archive = build(Some(PASS));
    let manifest: Manifest =
        serde_json::from_slice(archive.files.get("manifest.json").unwrap()).unwrap();
    assert_eq!(manifest, archive.manifest);
    let json: Value = serde_json::from_slice(archive.files.get("manifest.json").unwrap()).unwrap();
    assert!(json["created_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(json["project"]["id"], "proj_1");
    assert_eq!(json["summary"]["web_slug"], "scanner");
    assert_eq!(json["source"]["edition"], "self-hosted");
    assert_eq!(json["secrets"]["included"], true);
    assert!(json["secrets"]["kdf"]["salt"].as_str().unwrap().len() > 10);
    assert_eq!(
        json["tables"][0]["files"][0]["name"],
        "tables/customers/0001.jsonl.gz"
    );
    let members: Value =
        serde_json::from_slice(archive.files.get("members.json").unwrap()).unwrap();
    assert_eq!(members[0]["email"], "owner@example.com");
    assert_eq!(members[0]["owner"], true);
}
