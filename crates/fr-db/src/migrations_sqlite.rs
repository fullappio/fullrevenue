//! The SQLite migrator: every file in `packages/db/migrations-sqlite/`, in order, exactly once.
//!
//! On Cloudflare, `wrangler d1 migrations apply` runs the files and records each one in the
//! `d1_migrations` table (`id`, `name` = the file name, `applied_at`). The self-hosted binary runs the
//! same files through [`apply`] and records them in the same table with the same layout, so a
//! database moved between the two (a D1 export opened natively, or the reverse) agrees on what was
//! applied.
//!
//! `0000_init.sql` (core) and `0001_ee.sql` (Enterprise) are generated from the TypeScript server's
//! Drizzle migrations by `tools/d1/schema.mjs`; every later file is written by hand. A native server
//! applies `0001_ee.sql` only when it runs the Enterprise edition (D1 always has it): a later start
//! with Enterprise enabled applies it then.
//!
//! A database created before this table existed (the tables are there, `d1_migrations` is not) is
//! treated as having `0000` (and `0001` when its tables are there) applied, then gets every later file.
//!
//! **Adding a migration**: write `packages/db/migrations-sqlite/NNNN_name.sql` and add one line to
//! [`MIGRATIONS`]. Each file runs in one transaction with its `d1_migrations` row, so a failure leaves
//! neither.

use crate::client::Client;
use crate::db::{DbError, Executor};
use crate::schema_sqlite;

/// One schema file.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// The file name, as `wrangler d1 migrations apply` records it in `d1_migrations.name`.
    pub name: &'static str,
    /// The file's SQL.
    pub sql: &'static str,
    /// Only for the Enterprise edition (natively; D1 applies every file).
    pub enterprise: bool,
}

/// Every file in `packages/db/migrations-sqlite/`, in name order. A new file is one more line here.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        name: "0000_init.sql",
        sql: schema_sqlite::SCHEMA,
        enterprise: false,
    },
    Migration {
        name: "0001_ee.sql",
        sql: schema_sqlite::SCHEMA_EE,
        enterprise: true,
    },
    Migration {
        name: "0002_chart_rollup_batches.sql",
        sql: include_str!("../../../packages/db/migrations-sqlite/0002_chart_rollup_batches.sql"),
        enterprise: false,
    },
    Migration {
        name: "0003_onboardings_and_deep_links.sql",
        sql: include_str!(
            "../../../packages/db/migrations-sqlite/0003_onboardings_and_deep_links.sql"
        ),
        enterprise: false,
    },
];

/// The table wrangler creates for D1 migrations, verbatim.
const D1_MIGRATIONS_TABLE: &str = "CREATE TABLE IF NOT EXISTS d1_migrations(\
     id INTEGER PRIMARY KEY AUTOINCREMENT, \
     name TEXT UNIQUE, \
     applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL)";

/// Applies every migration not yet recorded, in order; `0001_ee.sql` only when `enterprise` is set.
///
/// Returns the names applied by this call. A second call on an up-to-date database applies nothing,
/// so a restart runs no DDL. Fails with the [`DbError`] of the first file that fails; that file and
/// its record are rolled back, and the files before it stay applied.
pub async fn apply(client: &Client, enterprise: bool) -> Result<Vec<&'static str>, DbError> {
    let tracked = table_exists(client, "d1_migrations").await?;
    client.batch_execute(D1_MIGRATIONS_TABLE).await?;
    if !tracked {
        // A database initialised before migrations were tracked.
        if schema_present(client, schema_sqlite::TABLE_NAMES).await? {
            record(client, "0000_init.sql").await?;
        }
        if schema_present(client, schema_sqlite::TABLE_NAMES_EE).await? {
            record(client, "0001_ee.sql").await?;
        }
    }
    let applied: Vec<String> = client
        .query("select name from d1_migrations", &[])
        .await?
        .iter()
        .map(|row| row.get("name"))
        .collect();
    let mut ran = Vec::new();
    for migration in MIGRATIONS {
        if (migration.enterprise && !enterprise) || applied.iter().any(|n| n == migration.name) {
            continue;
        }
        // One transaction per file with its record: dropping it on an error rolls both back.
        // A client that refuses interactive transactions (D1, or SQLite in D1 mode for tests)
        // runs the file, then records it.
        #[allow(unused_mut)]
        let mut connection = client.clone();
        match connection.transaction().await {
            Ok(transaction) => {
                transaction.batch_execute(migration.sql).await?;
                transaction
                    .execute(
                        "insert into d1_migrations (name) values ($1)",
                        &[&migration.name],
                    )
                    .await?;
                transaction.commit().await?;
            }
            Err(error) if error.is_unsupported() => {
                client.batch_execute(migration.sql).await?;
                record(client, migration.name).await?;
            }
            Err(error) => return Err(error),
        }
        ran.push(migration.name);
    }
    Ok(ran)
}

async fn record(client: &Client, name: &str) -> Result<(), DbError> {
    client
        .execute(
            "insert into d1_migrations (name) values ($1) on conflict (name) do nothing",
            &[&name],
        )
        .await?;
    Ok(())
}

async fn table_exists(client: &Client, name: &str) -> Result<bool, DbError> {
    let row = client
        .query_one(
            "select count(*) as n from sqlite_master where type = 'table' and name = $1",
            &[&name],
        )
        .await?;
    Ok(row.get::<_, i64>("n") > 0)
}

/// Whether every table in `tables` already exists in this database.
async fn schema_present(client: &Client, tables: &[&str]) -> Result<bool, DbError> {
    let names: Vec<String> = tables.iter().map(|table| (*table).to_owned()).collect();
    let row = client
        .query_one(
            "select count(*) as n from sqlite_master \
             where type = 'table' and name = any($1)",
            &[&names],
        )
        .await?;
    let present: i64 = row.get("n");
    Ok(present as usize == names.len())
}

/// [`apply`] with the enterprise tables: the shape a Cloud deployment runs.
pub async fn apply_enterprise(client: &Client) -> Result<Vec<&'static str>, DbError> {
    apply(client, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn names(client: &Client) -> Vec<String> {
        client
            .query("select name from d1_migrations order by id", &[])
            .await
            .expect("d1_migrations reads")
            .iter()
            .map(|row| row.get("name"))
            .collect()
    }

    async fn columns(client: &Client, table: &str) -> Vec<String> {
        client
            .query(
                &format!("select name from pragma_table_info('{table}')"),
                &[],
            )
            .await
            .expect("table info reads")
            .iter()
            .map(|row| row.get("name"))
            .collect()
    }

    /// Every table the generated schema names exists after `apply`, and applying twice is harmless.
    #[tokio::test]
    async fn applies_the_core_and_enterprise_schema_twice() {
        let client = crate::client::open_sqlite_memory().expect("an in-memory database");
        let first = apply(&client, true).await.expect("the schema applies");
        assert_eq!(first.len(), MIGRATIONS.len());
        let second = apply(&client, true)
            .await
            .expect("the schema is idempotent");
        assert!(second.is_empty(), "nothing runs twice: {second:?}");

        let rows = client
            .query(
                "select name from sqlite_master where type = 'table' and name not like 'sqlite_%'",
                &[],
            )
            .await
            .expect("the catalog reads");
        let names: Vec<String> = rows.iter().map(|row| row.get("name")).collect();
        for table in schema_sqlite::table_names()
            .into_iter()
            .chain(schema_sqlite::table_names_ee())
        {
            assert!(names.iter().any(|name| name == table), "missing {table}");
        }
        assert!(
            columns(&client, "chart_rollup_state")
                .await
                .contains(&"build_partial".to_owned())
        );
    }

    /// The files are listed in name order and every `.sql` file of the directory is listed.
    #[test]
    fn every_file_is_listed_in_order() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/db/migrations-sqlite"
        );
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .expect("the migrations directory")
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".sql"))
            .collect();
        files.sort();
        let listed: Vec<&str> = MIGRATIONS.iter().map(|m| m.name).collect();
        assert_eq!(files, listed);
    }

    /// The core edition skips 0001 and applies it on a later Enterprise start; later files run once.
    #[tokio::test]
    async fn enterprise_is_applied_when_turned_on_later() {
        let client = crate::client::open_sqlite_memory().expect("an in-memory database");
        let ran = apply(&client, false).await.expect("core applies");
        assert_eq!(
            ran,
            vec![
                "0000_init.sql",
                "0002_chart_rollup_batches.sql",
                "0003_onboardings_and_deep_links.sql"
            ]
        );
        assert!(
            !schema_present(&client, schema_sqlite::TABLE_NAMES_EE)
                .await
                .unwrap()
        );
        let ran = apply(&client, true).await.expect("enterprise applies");
        assert_eq!(ran, vec!["0001_ee.sql"]);
        assert!(
            schema_present(&client, schema_sqlite::TABLE_NAMES_EE)
                .await
                .unwrap()
        );
        assert_eq!(
            names(&client).await,
            vec![
                "0000_init.sql",
                "0002_chart_rollup_batches.sql",
                "0003_onboardings_and_deep_links.sql",
                "0001_ee.sql"
            ]
        );
    }

    /// A database initialised before `d1_migrations` (tables present, no record) gets only the
    /// later files.
    #[tokio::test]
    async fn an_untracked_database_is_treated_as_initialised() {
        let client = crate::client::open_sqlite_memory().expect("an in-memory database");
        client.batch_execute(schema_sqlite::SCHEMA).await.unwrap();
        client
            .batch_execute(schema_sqlite::SCHEMA_EE)
            .await
            .unwrap();
        let ran = apply(&client, true).await.expect("later files apply");
        assert_eq!(
            ran,
            vec![
                "0002_chart_rollup_batches.sql",
                "0003_onboardings_and_deep_links.sql"
            ]
        );
        assert_eq!(
            names(&client).await,
            vec![
                "0000_init.sql",
                "0001_ee.sql",
                "0002_chart_rollup_batches.sql",
                "0003_onboardings_and_deep_links.sql"
            ]
        );
        assert!(
            columns(&client, "chart_rollup_state")
                .await
                .contains(&"build_cursor".to_owned())
        );
    }

    /// A failing file leaves neither its changes nor its record, and the next start retries it.
    #[tokio::test]
    async fn a_failing_file_is_rolled_back() {
        let client = crate::client::open_sqlite_memory().expect("an in-memory database");
        apply(&client, false).await.unwrap();
        // Pretend 0002 never ran, but leave one of its columns: re-running it fails part way.
        client
            .execute(
                "delete from d1_migrations where name = '0002_chart_rollup_batches.sql'",
                &[],
            )
            .await
            .unwrap();
        client
            .batch_execute("ALTER TABLE chart_rollup_state DROP COLUMN build_partial")
            .await
            .unwrap();
        let error = apply(&client, false).await.expect_err("duplicate column");
        assert!(
            error.message().contains("build_cursor"),
            "{}",
            error.message()
        );
        assert!(
            !columns(&client, "chart_rollup_state")
                .await
                .contains(&"build_partial".to_owned())
        );
        assert_eq!(
            names(&client).await,
            vec!["0000_init.sql", "0003_onboardings_and_deep_links.sql"]
        );
    }
}
