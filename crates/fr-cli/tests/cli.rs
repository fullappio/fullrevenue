//! The CLI's tests: flags and help, an offline dry run against an archive `fr-importer` built,
//! state resume, and the exit codes a bad archive or passphrase gets. Nothing here uses a
//! database or a network.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use fr_cli::{Output, execute};
use fr_importer::{
    ArchiveInput, ManifestSummary, Member, SummaryApp, TableInput, build_archive, gzip,
};
use serde_json::{Value, json};

const PASS: &str = "correct horse battery staple";

static NEXT: AtomicU32 = AtomicU32::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fr-cli-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str]) -> Output {
    run_env(args, BTreeMap::new())
}

fn run_env(args: &[&str], env: BTreeMap<String, String>) -> Output {
    let mut all = vec!["fullrevenue-cli".to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    execute(all, env)
}

fn unseal(value: &str) -> Option<Value> {
    (value == "cipher").then(|| json!({"stripe_secret_key": "sk_live_1"}))
}

/// A small archive with three tables, one secret column and one alias.
fn archive_at(path: &Path, project: &str, passphrase: Option<&str>) {
    let tables = vec![
        TableInput::new(
            "customers",
            vec!["id".into(), "first_seen_at".into()],
            vec!["id".into()],
            vec![
                r#"{"id":"cus_1","first_seen_at":1}"#.to_string(),
                r#"{"id":"cus_2","first_seen_at":2}"#.to_string(),
            ],
        ),
        TableInput::new(
            "customer_aliases",
            vec!["app_user_id".into(), "customer_id".into()],
            vec!["app_user_id".into()],
            vec![r#"{"app_user_id":"alias_2","customer_id":"cus_2"}"#.to_string()],
        ),
        TableInput::new(
            "apps",
            vec!["id".into(), "name".into(), "secrets".into()],
            vec!["id".into()],
            vec![r#"{"id":"app_1","name":"iOS","secrets":"cipher"}"#.to_string()],
        ),
    ];
    let mut input = ArchiveInput::new(project, "2026-11-30T00:00:00.000Z")
        .with_name("Scanner")
        .with_export_id("exp_1")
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
        .with_members(vec![Member {
            email: "owner@example.com".into(),
            name: Some("Owner".into()),
            role: "admin".into(),
            owner: true,
        }]);
    if let Some(passphrase) = passphrase {
        input = input.with_passphrase(passphrase);
    }
    let archive = build_archive(&input, &tables, &unseal).unwrap();
    let tar = archive.to_tar(1_700_000_000_000).unwrap();
    let bytes = if path.extension().is_some_and(|e| e == "gz") {
        gzip(&tar).unwrap()
    } else {
        tar
    };
    fs::write(path, bytes).unwrap();
}

fn state_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn wrote(path: &Path) -> bool {
    path.is_file()
}

#[test]
fn version_and_help_are_the_usual_clap_output() {
    let out = run(&["--version"]);
    assert_eq!(out.code, 0);
    assert_eq!(
        out.out,
        format!("fullrevenue-cli {}\n", env!("CARGO_PKG_VERSION"))
    );

    let out = run(&["--help"]);
    assert_eq!(out.code, 0);
    assert!(out.out.contains("Usage: fullrevenue-cli <COMMAND>"));
    for command in ["import", "export", "move", "admin"] {
        assert!(out.out.contains(command), "help misses {command}");
    }

    let out = run(&["import", "--help"]);
    assert_eq!(out.code, 0);
    for flag in [
        "--from <ARCHIVE>",
        "--from-revenuecat",
        "--passphrase",
        "--dry-run",
        "--state <FILE>",
        "--ids <FILE>",
        "--json",
        "--restart",
    ] {
        assert!(out.out.contains(flag), "import help misses {flag}");
    }
    assert!(out.out.contains("verify") && out.out.contains("plan"));

    let out = run(&["move", "--help"]);
    assert_eq!(out.code, 0);
    for flag in [
        "--from <URL>",
        "--from-key",
        "--from-archive",
        "--to <URL>",
        "--to-token",
        "--finish",
        "--replace",
    ] {
        assert!(out.out.contains(flag), "move help misses {flag}");
    }

    let out = run(&["export", "--help"]);
    assert_eq!(out.code, 0);
    for flag in [
        "--from <URL>",
        "--from-key",
        "--out <FILE>",
        "--include-secrets",
    ] {
        assert!(out.out.contains(flag), "export help misses {flag}");
    }

    let out = run(&["admin", "reset-password", "--help"]);
    assert_eq!(out.code, 0);
    assert!(out.out.contains("--password <PASSWORD>") && out.out.contains("--database-url <URL>"));
}

#[test]
fn no_arguments_and_unknown_commands_are_usage_errors() {
    let out = run(&[]);
    assert_eq!(out.code, 2);
    assert!(out.err.contains("Usage: fullrevenue-cli <COMMAND>"));
    let out = run(&["frobnicate"]);
    assert_eq!(out.code, 2);
    assert!(out.err.contains("unrecognized subcommand"));
}

#[test]
fn a_dry_run_verifies_the_archive_and_writes_the_state_file() {
    let dir = temp_dir("dry-run");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let state = dir.join("state.json");

    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert!(out.err.is_empty());
    assert!(
        out.out.starts_with("Dry run: nothing was written."),
        "{}",
        out.out
    );
    assert!(out.out.contains("Project Scanner (proj_1)."));
    assert!(out.out.contains("Secrets are not included."));
    assert!(out.out.contains("customers"));
    assert!(
        out.out
            .contains("3 table(s), 4 rows, every file matches its manifest.")
    );
    assert!(
        out.out
            .contains("Members: owner@example.com (admin, owner).")
    );
    assert!(out.out.contains(&format!("State: {}", state.display())));
    assert!(wrote(&state));

    let state = state_json(&state);
    assert_eq!(state["version"], 1);
    assert_eq!(state["phase"], "done");
    assert_eq!(state["archive"]["projectId"], "proj_1");
    assert_eq!(state["archive"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(state["tables"]["customers"]["rows"], 2);
    assert_eq!(state["tables"].as_object().unwrap().len(), 3);
}

#[test]
fn a_raw_tar_works_too() {
    let dir = temp_dir("raw-tar");
    let archive = dir.join("scanner.tar");
    archive_at(&archive, "proj_1", None);
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        dir.join("s.json").to_str().unwrap(),
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert!(out.out.contains("every file matches its manifest"));
}

#[test]
fn a_resume_uses_the_tables_already_in_the_state_file() {
    let dir = temp_dir("resume");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let state_path = dir.join("state.json");
    let args = [
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state_path.to_str().unwrap(),
    ];
    assert_eq!(run(&args).code, 0);

    // Pretend the run stopped after the customers table.
    let mut state = state_json(&state_path);
    let mut tables = state["tables"].as_object().unwrap().clone();
    tables.retain(|name, _| name == "customers");
    state["tables"] = Value::Object(tables);
    state["phase"] = json!("verifying");
    fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

    let out = run(&args);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert!(
        out.out
            .contains("1 table(s) verified earlier are in the state file."),
        "{}",
        out.out
    );
    assert!(out.out.contains("customers") && out.out.contains("(from state)"));
    let state = state_json(&state_path);
    assert_eq!(state["tables"].as_object().unwrap().len(), 3);
    assert_eq!(state["phase"], "done");
}

#[test]
fn a_state_from_another_archive_is_refused_and_restart_ignores_it() {
    let dir = temp_dir("other-archive");
    let first = dir.join("first.tar.gz");
    let second = dir.join("second.tar.gz");
    archive_at(&first, "proj_1", None);
    archive_at(&second, "proj_2", None);
    let state = dir.join("state.json");
    let base = [
        "import",
        "--from",
        first.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ];
    assert_eq!(run(&base).code, 0);

    let out = run(&[
        "import",
        "--from",
        second.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 1);
    assert!(
        out.err.contains("belongs to another archive"),
        "{}",
        out.err
    );
    assert!(out.err.contains("--restart"));

    let out = run(&[
        "import",
        "--from",
        second.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--restart",
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert_eq!(state_json(&state)["archive"]["projectId"], "proj_2");
}

#[test]
fn a_state_file_from_another_version_is_refused() {
    let dir = temp_dir("old-state");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let state = dir.join("state.json");
    fs::write(
        &state,
        r#"{"version":2,"archive":{"path":"a","sha256":"x","projectId":"p","schema":"s","createdAt":"c"},"dryRun":true,"phase":"done","tables":{},"secretsOpened":[],"updatedAt":"t"}"#,
    )
    .unwrap();
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 1);
    assert!(
        out.err.contains("different importer version"),
        "{}",
        out.err
    );
    assert!(out.err.contains("--restart"));
}

#[test]
fn a_file_that_is_not_an_archive_exits_1() {
    let dir = temp_dir("bad-archive");
    let path = dir.join("notes.txt");
    fs::write(&path, "this is not a tar").unwrap();
    let out = run(&[
        "import",
        "--from",
        path.to_str().unwrap(),
        "--dry-run",
        "--state",
        dir.join("s.json").to_str().unwrap(),
    ]);
    assert_eq!(out.code, 1);
    assert!(out.err.starts_with("Failed: "), "{}", out.err);
    assert!(
        out.err.contains("is not a FullRevenue export"),
        "{}",
        out.err
    );
    assert!(out.out.is_empty());
    assert!(!wrote(&dir.join("s.json")));
}

#[test]
fn encrypted_secrets_need_the_passphrase_and_a_wrong_one_exits_1() {
    let dir = temp_dir("secrets");
    let archive = dir.join("secrets.tar.gz");
    archive_at(&archive, "proj_1", Some(PASS));
    let state = dir.join("state.json");
    let base = [
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ];

    let out = run(&base);
    assert_eq!(out.code, 1);
    assert!(
        out.err
            .contains("encrypted secrets: send the export passphrase"),
        "{}",
        out.err
    );

    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--passphrase",
        "wrong",
    ]);
    assert_eq!(out.code, 1);
    assert!(out.err.contains("passphrase is wrong"), "{}", out.err);
    assert!(!wrote(&state));

    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--passphrase",
        PASS,
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert!(
        out.out.contains("the passphrase opened 1 table(s)"),
        "{}",
        out.out
    );

    // A bare --passphrase reads FULLREVENUE_EXPORT_PASSPHRASE.
    let mut env = BTreeMap::new();
    env.insert(
        "FULLREVENUE_EXPORT_PASSPHRASE".to_string(),
        PASS.to_string(),
    );
    let out = run_env(
        &[
            "import",
            "--from",
            archive.to_str().unwrap(),
            "--dry-run",
            "--state",
            state.to_str().unwrap(),
            "--passphrase",
        ],
        env,
    );
    assert_eq!(out.code, 0, "stderr: {}", out.err);
}

#[test]
fn ids_from_a_verify_report_select_the_customers_a_reimport_would_fix() {
    let dir = temp_dir("ids");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let state = dir.join("state.json");
    let ids = dir.join("verify.json");
    fs::write(
        &ids,
        serde_json::to_vec_pretty(&json!({
            "mismatches": [
                {"customer": "cus_1", "kind": "missing_customer", "detail": "not found"},
                {"customer": "alias_2", "kind": "entitlement_expiry", "detail": "expiry differs"},
                {"customer": "nobody", "kind": "missing_customer", "detail": "not found"},
                {"customer": "cus_2", "kind": "entitlement_only_in_fullrevenue", "detail": "never removed"},
                {"customer": "cus_1", "kind": "missing_customer", "detail": "repeated"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--ids",
        ids.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    assert!(
        out.out
            .contains("Re-import ids: 3 requested, 2 matched in this archive; not found: nobody."),
        "{}",
        out.out
    );
    let saved = state_json(&state);
    assert_eq!(
        saved["requestedIds"],
        json!({"requested": 3, "matched": 2, "missing": ["nobody"]})
    );

    let empty = dir.join("empty.json");
    fs::write(&empty, "[]").unwrap();
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--ids",
        empty.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 0);
    assert!(
        out.out.contains("lists no customers to import"),
        "{}",
        out.out
    );

    let broken = dir.join("broken.json");
    fs::write(&broken, "[\n  \"a\",\n").unwrap();
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
        "--ids",
        broken.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 2);
    assert!(out.err.contains("not valid JSON"), "{}", out.err);
}

#[test]
fn a_non_dry_run_prints_the_report_then_refuses_with_exit_1() {
    let dir = temp_dir("apply");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let state = dir.join("state.json");
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--state",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.code, 1);
    assert!(
        out.out.contains("Verified: nothing was loaded"),
        "{}",
        out.out
    );
    assert!(out.out.contains("customers"));
    assert!(
        out.err
            .starts_with("Failed: loading rows into a database is not ported"),
        "{}",
        out.err
    );
    assert_eq!(state_json(&state)["phase"], "apply-pending");
}

#[test]
fn json_reports_the_same_verification() {
    let dir = temp_dir("json");
    let archive = dir.join("scanner.tar.gz");
    archive_at(&archive, "proj_1", None);
    let out = run(&[
        "import",
        "--from",
        archive.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--state",
        dir.join("s.json").to_str().unwrap(),
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.err);
    let report: Value = serde_json::from_str(out.out.trim()).unwrap();
    assert_eq!(report["command"], "import");
    assert_eq!(report["dryRun"], true);
    assert_eq!(report["archive"]["projectId"], "proj_1");
    assert_eq!(report["archive"]["format"], "fullrevenue-export");
    assert_eq!(report["secrets"]["included"], false);
    assert_eq!(
        report["totals"],
        json!({"tables": 3, "rows": 4, "files": 3, "fromState": 0})
    );
    assert_eq!(report["members"][0]["email"], "owner@example.com");
    assert_eq!(report["applied"], false);
    let names: BTreeSet<&str> = report["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["apps", "customer_aliases", "customers"])
    );
}

#[test]
fn the_revenuecat_import_is_a_stub_but_checks_its_flags() {
    let out = run(&[
        "import",
        "--from-revenuecat",
        "--rc-key",
        "appl_public",
        "--rc-project",
        "p",
        "--to",
        "https://x",
        "--to-key",
        "sk_x",
    ]);
    assert_eq!(out.code, 2);
    assert!(
        out.err.contains("--rc-key must be a RevenueCat secret key"),
        "{}",
        out.err
    );

    let out = run(&["import", "--from", "a.tar", "--from-revenuecat"]);
    assert_eq!(out.code, 2);
    assert!(out.err.contains("cannot be used with"), "{}", out.err);

    let out = run(&["import", "--from-revenuecat", "--page-size", "101"]);
    assert_eq!(out.code, 1);
    assert!(
        out.err.contains("--page-size must be 100 or less"),
        "{}",
        out.err
    );

    let out = run(&[
        "import",
        "--from-revenuecat",
        "--rc-key",
        "sk_x",
        "--rc-project",
        "p",
        "--to",
        "https://x",
        "--to-key",
        "sk_y",
    ]);
    assert_eq!(out.code, 1);
    assert!(
        out.err
            .starts_with("Failed: Importing from RevenueCat is not ported"),
        "{}",
        out.err
    );
}

#[test]
fn import_verify_and_plan_are_stubs() {
    let out = run(&["import", "verify", "--rc-project", "p", "--to", "https://x"]);
    assert_eq!(out.code, 1);
    assert!(
        out.err.contains("`import verify` is not ported"),
        "{}",
        out.err
    );
    let out = run(&["import", "plan", "--to", "https://x"]);
    assert_eq!(out.code, 1);
    assert!(
        out.err.contains("`import plan` is not ported"),
        "{}",
        out.err
    );
}

#[test]
fn help_snapshots_are_stable() {
    // Generated from the binary once and checked in; a change to a flag or its help is a visible diff.
    for (args, fixture) in [
        (vec!["--help"], include_str!("fixtures/help.txt")),
        (
            vec!["import", "--help"],
            include_str!("fixtures/help-import.txt"),
        ),
        (
            vec!["export", "--help"],
            include_str!("fixtures/help-export.txt"),
        ),
        (
            vec!["move", "--help"],
            include_str!("fixtures/help-move.txt"),
        ),
        (
            vec!["admin", "reset-password", "--help"],
            include_str!("fixtures/help-admin-reset-password.txt"),
        ),
    ] {
        let out = run(&args);
        assert_eq!(out.code, 0);
        assert_eq!(out.out, fixture, "help changed for {:?}", args);
    }
}
