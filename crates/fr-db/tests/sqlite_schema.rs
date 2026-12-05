//! The SQLite schema is the same schema `packages/db/src/schema.ts` and `ee/server/schema.ts`
//! declare.
//!
//! `tools/d1/schema.mjs` generates `packages/db/migrations-sqlite/0000_init.sql` (116 core tables)
//! and `0001_ee.sql` (17 Enterprise tables) from the Postgres Drizzle migrations, and
//! `tools/d1/tables.json` from both schema files; this test proves the checked-in pair still agree,
//! then creates every table in a real SQLite database and round-trips one row through every mapped
//! type.
//!
//! Run it with:
//!
//! ```text
//! cargo test -p fr-db --test sqlite_schema
//! ```

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value as Json;

/// The generated core DDL, byte for byte what D1 and self-host apply first.
const DDL: &str = include_str!("../../../packages/db/migrations-sqlite/0000_init.sql");
/// The generated Enterprise DDL, applied after [`DDL`].
const DDL_EE: &str = include_str!("../../../packages/db/migrations-sqlite/0001_ee.sql");
/// `tools/d1/tables.json`: table -> { schema, columns -> { pg, sqlite, notNull, primaryKey, default } }.
const MANIFEST: &str = include_str!("../../../tools/d1/tables.json");

/// A column as both the DDL and the manifest describe it.
#[derive(Debug, PartialEq, Eq)]
struct Column {
    name: String,
    sqlite_type: String,
    not_null: bool,
}

struct Ddl {
    /// table -> columns in declaration order
    tables: BTreeMap<String, Vec<Column>>,
    /// table -> primary key columns
    primary_keys: BTreeMap<String, Vec<String>>,
    /// (index name, table, unique)
    indexes: Vec<(String, String, bool)>,
    /// (constraint name, referencing table, referenced table)
    foreign_keys: Vec<(String, String, String)>,
}

/// Parse the one-statement-per-line-per-column formatting the generator emits.
fn parse_ddl(text: &str) -> Ddl {
    let mut ddl = Ddl {
        tables: BTreeMap::new(),
        primary_keys: BTreeMap::new(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    };
    let mut current: Option<String> = None;

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("CREATE TABLE \"") {
            let name = rest.split('"').next().expect("table name").to_string();
            assert!(current.is_none(), "nested CREATE TABLE at {name}");
            assert!(
                ddl.tables.insert(name.clone(), Vec::new()).is_none(),
                "duplicate table {name}"
            );
            current = Some(name);
            continue;
        }
        if line == ");" {
            current = None;
            continue;
        }
        let Some(table) = current.as_ref() else {
            continue;
        };

        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('"') {
            let name = rest.split('"').next().expect("column name").to_string();
            let (_, after) = rest.split_once('"').expect("after column name");
            let declaration = after.trim_start();
            let sqlite_type = declaration
                .split_whitespace()
                .next()
                .expect("column type")
                .trim_end_matches(',')
                .to_string();
            let not_null = declaration.contains(" NOT NULL");
            ddl.tables.get_mut(table).expect("table").push(Column {
                name,
                sqlite_type,
                not_null,
            });
            continue;
        }
        if let Some(at) = trimmed.find("PRIMARY KEY (") {
            let rest = &trimmed[at + "PRIMARY KEY (".len()..];
            let columns = rest
                .trim_end_matches("),")
                .trim_end_matches(')')
                .split(',')
                .map(|c| c.trim().trim_matches('"').to_string())
                .collect();
            ddl.primary_keys.insert(table.clone(), columns);
            continue;
        }
        if let Some(stripped) = trimmed.strip_prefix("CONSTRAINT \"") {
            let name = stripped.split('"').next().expect("constraint name");
            if let Some(rest) = trimmed.split("FOREIGN KEY").nth(1) {
                let referenced = rest
                    .split("REFERENCES \"")
                    .nth(1)
                    .expect("REFERENCES")
                    .split('"')
                    .next()
                    .expect("referenced table");
                ddl.foreign_keys
                    .push((name.to_string(), table.clone(), referenced.to_string()));
            }
            continue;
        }
        assert!(
            trimmed.starts_with("UNIQUE (") || trimmed.starts_with("CHECK ("),
            "unexpected line inside {table}: {trimmed}"
        );
    }

    for line in text.lines() {
        let Some(rest) = line.strip_prefix("CREATE ") else {
            continue;
        };
        let (unique, rest) = match rest.strip_prefix("UNIQUE INDEX \"") {
            Some(rest) => (true, rest),
            None => match rest.strip_prefix("INDEX \"") {
                Some(rest) => (false, rest),
                None => continue,
            },
        };
        let name = rest.split('"').next().expect("index name");
        let table = rest
            .split(" ON \"")
            .nth(1)
            .expect("ON table")
            .split('"')
            .next()
            .expect("index table");
        ddl.indexes
            .push((name.to_string(), table.to_string(), unique));
    }

    ddl
}

struct TableEntry {
    schema: String,
    columns: BTreeMap<String, Json>,
}

fn manifest() -> BTreeMap<String, TableEntry> {
    let doc: Json = serde_json::from_str(MANIFEST).expect("tables.json is valid JSON");
    assert_eq!(doc["generatedBy"], "tools/d1/schema.mjs");
    assert_eq!(doc["counts"]["core"]["tables"], 116);
    assert_eq!(doc["counts"]["ee"]["tables"], 17);
    let tables = doc["tables"].as_object().expect("tables object");
    tables
        .iter()
        .map(|(table, entry)| {
            let columns = entry["columns"].as_object().expect("columns object");
            (
                table.clone(),
                TableEntry {
                    schema: entry["schema"].as_str().expect("schema").to_string(),
                    columns: columns
                        .iter()
                        .map(|(name, meta)| (name.clone(), meta.clone()))
                        .collect(),
                },
            )
        })
        .collect()
}

#[test]
fn table_lists_agree() {
    let core = parse_ddl(DDL);
    let ee = parse_ddl(DDL_EE);
    let manifest = manifest();

    let ddl_names: BTreeSet<&String> = core.tables.keys().chain(ee.tables.keys()).collect();
    let manifest_names: BTreeSet<&String> = manifest.keys().collect();
    assert_eq!(
        core.tables.len(),
        116,
        "0000_init.sql must create 116 tables"
    );
    assert_eq!(ee.tables.len(), 17, "0001_ee.sql must create 17 tables");
    assert_eq!(ddl_names.len(), 133, "the schema must create 133 tables");
    assert_eq!(
        ddl_names, manifest_names,
        "DDL tables differ from tools/d1/tables.json"
    );

    // `schema.rs` is the hand-kept list of core `pgTable`s; the SQLite lists are generated mirrors.
    let typescript: BTreeSet<&str> = fr_db::schema::TABLES.iter().copied().collect();
    let sqlite: BTreeSet<&str> = fr_db::schema_sqlite::table_names().into_iter().collect();
    let sqlite_ee: BTreeSet<&str> = fr_db::schema_sqlite::table_names_ee().into_iter().collect();
    assert_eq!(typescript.len(), 116);
    assert_eq!(sqlite_ee.len(), 17);
    assert_eq!(
        sqlite, typescript,
        "schema_sqlite::TABLE_NAMES is out of sync with schema::TABLES"
    );
    let core_ddl: BTreeSet<&str> = core.tables.keys().map(String::as_str).collect();
    let ee_ddl: BTreeSet<&str> = ee.tables.keys().map(String::as_str).collect();
    assert_eq!(
        core_ddl, sqlite,
        "0000_init.sql is out of sync with TABLE_NAMES"
    );
    assert_eq!(
        ee_ddl, sqlite_ee,
        "0001_ee.sql is out of sync with TABLE_NAMES_EE"
    );
    assert!(
        ee_ddl.iter().all(|n| n.starts_with("ee_")),
        "every table in 0001_ee.sql must be an ee_* table"
    );
    assert!(
        manifest
            .iter()
            .all(|(name, entry)| (entry.schema == "ee") == name.starts_with("ee_")),
        "tables.json schema markers must match the ee_ prefix"
    );

    for names in [&core.tables, &ee.tables] {
        let sorted: Vec<&String> = names.keys().collect();
        let mut expected = sorted.clone();
        expected.sort();
        assert_eq!(
            sorted, expected,
            "generated table order must stay deterministic"
        );
    }
}

#[test]
fn columns_and_types_match_the_manifest() {
    let core = parse_ddl(DDL);
    let ee = parse_ddl(DDL_EE);
    let manifest = manifest();

    for (table, entry) in &manifest {
        let columns = &entry.columns;
        let declared = core
            .tables
            .get(table)
            .or_else(|| ee.tables.get(table))
            .unwrap_or_else(|| panic!("{table} missing from DDL"));
        let declared_names: BTreeSet<&str> = declared.iter().map(|c| c.name.as_str()).collect();
        let manifest_names: BTreeSet<&str> = columns.keys().map(String::as_str).collect();
        assert_eq!(
            declared_names, manifest_names,
            "{table}: column names differ"
        );

        for column in declared {
            let meta = &columns[&column.name];
            assert_eq!(
                column.sqlite_type,
                meta["sqlite"].as_str().expect("sqlite type"),
                "{table}.{}: SQLite type differs from the manifest",
                column.name
            );
            assert_eq!(
                column.not_null,
                meta["notNull"].as_bool().expect("notNull"),
                "{table}.{}: NOT NULL differs from the manifest",
                column.name
            );
        }

        let generated_pk: BTreeSet<&String> = columns
            .iter()
            .filter(|(_, meta)| meta["primaryKey"].as_bool().unwrap_or(false))
            .map(|(name, _)| name)
            .collect();
        let declared_pk: BTreeSet<&String> = core
            .primary_keys
            .get(table)
            .or_else(|| ee.primary_keys.get(table))
            .map(|pk| pk.iter().collect())
            .unwrap_or_default();
        assert_eq!(declared_pk, generated_pk, "{table}: primary key differs");
    }
}

#[test]
fn indexes_and_foreign_keys_reference_real_tables() {
    let core = parse_ddl(DDL);
    let ee = parse_ddl(DDL_EE);
    let manifest = manifest();

    assert_eq!(core.indexes.len(), 147, "expected 147 core indexes");
    assert_eq!(ee.indexes.len(), 16, "expected 16 EE indexes");
    let mut indexes = core.indexes.clone();
    indexes.extend(ee.indexes.clone());
    let ddl = Ddl {
        tables: BTreeMap::new(),
        primary_keys: BTreeMap::new(),
        indexes,
        foreign_keys: [core.foreign_keys, ee.foreign_keys].concat(),
    };
    let names: BTreeSet<&String> = ddl.indexes.iter().map(|(name, _, _)| name).collect();
    assert_eq!(names.len(), 163, "expected 163 index names");
    assert_eq!(names.len(), ddl.indexes.len(), "duplicate index name");
    for (name, table, _) in &ddl.indexes {
        assert!(
            manifest.contains_key(table),
            "index {name} is on unknown table {table}"
        );
    }

    assert_eq!(
        ddl.foreign_keys.len(),
        193,
        "expected 166 core + 27 EE foreign keys"
    );
    for (name, from, to) in &ddl.foreign_keys {
        assert!(
            manifest.contains_key(from),
            "FK {name}: unknown table {from}"
        );
        assert!(
            manifest.contains_key(to),
            "FK {name}: references unknown table {to}"
        );
    }

    // The partial indexes are the ones whose predicate SQLite cannot parse with a table qualifier
    // or a Postgres cast; make the rewrite visible if one ever regresses.
    assert!(DDL.contains("WHERE \"status\" = 'verified'"));
    assert!(DDL.contains("AND NOT \"is_sandbox\""));
    assert!(!DDL.contains("USING btree"));
    assert!(!DDL_EE.contains("USING btree"));
}

#[test]
fn applies_to_sqlite_and_round_trips_every_mapped_type() {
    use rusqlite::params;

    let mut conn = rusqlite::Connection::open_in_memory().expect("in-memory database");
    fr_db::schema_sqlite::apply(&mut conn).expect("core schema applies cleanly");
    fr_db::schema_sqlite::apply_ee(&mut conn).expect("EE schema applies cleanly on top");

    let foreign_keys: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(foreign_keys, 1, "apply() must enable foreign keys");

    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 133);

    let indexes: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexes, 163);

    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");

    // text, timestamptz (default now()), boolean and text[] (JSON text) on one row.
    conn.execute(
        "INSERT INTO projects (id, name) VALUES (?1, ?2)",
        params!["p1", "P"],
    )
    .unwrap();
    let (created_at, share, testers): (String, bool, String) = conn
        .query_row(
            "SELECT created_at, benchmarks_share, sandbox_testers FROM projects WHERE id = 'p1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(!share, "boolean default false must read back as false");
    assert_eq!(testers, "[]");
    assert_eq!(created_at.len(), 24, "timestamp default: {created_at}");
    assert!(created_at.ends_with('Z') && created_at.as_bytes()[10] == b'T');
    chrono::DateTime::parse_from_rfc3339(&created_at).expect("ISO-8601 with milliseconds");

    // jsonb (object default) and integer default.
    conn.execute(
        "INSERT INTO apps (id, project_id, name, type, public_key) VALUES (?1, ?2, ?3, ?4, ?5)",
        params!["a1", "p1", "App", "ios", "pk1"],
    )
    .unwrap();
    let credentials: String = conn
        .query_row("SELECT credentials FROM apps WHERE id = 'a1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(credentials, "{}");

    conn.execute(
        "INSERT INTO api_keys (id, project_id, name, hash, prefix) VALUES (?1, ?2, ?3, ?4, ?5)",
        params!["k1", "p1", "Key", "h", "rd_"],
    )
    .unwrap();
    let (permissions, version): (String, i64) = conn
        .query_row(
            "SELECT permissions, version FROM api_keys WHERE id = 'k1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(permissions, "[]");
    assert_eq!(version, 2);

    // double precision, integer and a boolean default true.
    conn.execute(
        "INSERT INTO ad_reward_rules (id, project_id, name, kind, position, multiplier) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params!["r1", "p1", "Reward", "coins", 3, 1.5],
    )
    .unwrap();
    let (multiplier, enabled): (f64, bool) = conn
        .query_row(
            "SELECT multiplier, enabled FROM ad_reward_rules WHERE id = 'r1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(multiplier, 1.5);
    assert!(enabled);

    // bigint, jsonb and timestamptz on the same row.
    conn.execute(
        "INSERT INTO events (id, project_id, type, environment, payload, event_timestamp_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params!["e1", "p1", "purchase", "production", "{\"a\":1}", 1_700_000_000_123_i64],
    )
    .unwrap();
    let (payload, ts): (String, i64) = conn
        .query_row(
            "SELECT payload, event_timestamp_ms FROM events WHERE id = 'e1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(payload, "{\"a\":1}");
    assert_eq!(ts, 1_700_000_000_123);

    // EE tables: jsonb and text[] defaults, an integer, and a foreign key into the core schema.
    conn.execute(
        "INSERT INTO users (id, email) VALUES (?1, ?2)",
        params!["u1", "u@example.test"],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ee_organizations (id, name, seats) VALUES (?1, ?2, ?3)",
        params!["o1", "Org", 5],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ee_org_members (org_id, user_id) VALUES (?1, ?2)",
        params!["o1", "u1"],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ee_custom_roles (id, org_id, name) VALUES (?1, ?2, ?3)",
        params!["cr1", "o1", "Role"],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ee_org_projects (project_id, org_id) VALUES (?1, ?2)",
        params!["p1", "o1"],
    )
    .unwrap();
    let (sso_groups, active): (String, bool) = conn
        .query_row(
            "SELECT sso_groups, active FROM ee_org_members WHERE org_id = 'o1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sso_groups, "[]");
    assert!(active);
    let scopes: String = conn
        .query_row(
            "SELECT scopes FROM ee_custom_roles WHERE id = 'cr1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(scopes, "[]");
    let org_projects: i64 = conn
        .query_row("SELECT count(*) FROM ee_org_projects", [], |r| r.get(0))
        .unwrap();
    assert_eq!(org_projects, 1);
    assert!(
        conn.execute(
            "INSERT INTO ee_org_projects (project_id, org_id) VALUES ('missing', 'o1')",
            [],
        )
        .is_err(),
        "an EE foreign key into projects must be enforced"
    );
    assert!(
        conn.execute(
            "INSERT INTO ee_org_members (org_id, user_id) VALUES ('missing', 'u1')",
            [],
        )
        .is_err(),
        "an EE foreign key into ee_organizations must be enforced"
    );

    // Foreign keys are enforced, including ON DELETE CASCADE.
    assert!(
        conn.execute(
            "INSERT INTO apps (id, project_id, name, type, public_key) VALUES ('a2', 'missing', 'X', 'ios', 'pk2')",
            [],
        )
        .is_err(),
        "a dangling project_id must fail"
    );
    conn.execute("DELETE FROM projects WHERE id = 'p1'", [])
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM apps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "ON DELETE CASCADE must remove the app");
    let left_ee: i64 = conn
        .query_row("SELECT count(*) FROM ee_org_projects", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        left_ee, 0,
        "ON DELETE CASCADE must remove the EE organization-project row"
    );

    // The partial unique index only constrains verified domains.
    for project in ["p2", "p3", "p4"] {
        conn.execute(
            "INSERT INTO projects (id, name) VALUES (?1, ?1)",
            params![project],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO web_domains (project_id, slug, custom_domain, verification_token, status) VALUES ('p2', 's2', 'same.test', 't', 'verified')",
        [],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO web_domains (project_id, slug, custom_domain, verification_token, status) VALUES ('p3', 's3', 'same.test', 't', 'verified')",
            [],
        )
        .is_err(),
        "two verified domains with the same name must violate web_domains_custom"
    );
    conn.execute(
        "INSERT INTO web_domains (project_id, slug, custom_domain, verification_token, status) VALUES ('p4', 's4', 'same.test', 't', 'pending')",
        [],
    )
    .unwrap();

    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
}
