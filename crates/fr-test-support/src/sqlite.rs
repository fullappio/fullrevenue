//! The test fixture: one unique temp SQLite file per suite, migrated with the generated schema
//! (core plus `0001_ee.sql`) and seeded with the suite's seed.
//!
//! A file (not `:memory:`) is deliberate: `AppState` opens its own pool from the URL, and the suite
//! opens more connections with [`connect_ready`], so every connection must see the same database.
//! WAL, foreign keys and a five-second busy timeout come from the driver (`fr_db::db::sqlite`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fr_db::Client;
use fr_db::Executor;

static NEXT_DATABASE: AtomicU64 = AtomicU64::new(0);

fn unique_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before the epoch")
        .as_nanos();
    let sequence = NEXT_DATABASE.fetch_add(1, Ordering::Relaxed);
    let folder = std::env::temp_dir().join("fr-test-support");
    std::fs::create_dir_all(&folder).expect("create the SQLite temp folder");
    folder.join(format!("fr-{}-{sequence}-{nanos}.db", std::process::id()))
}

/// A throwaway SQLite file with the schema applied and `seed` inserted.
pub struct TestDb {
    path: PathBuf,
    url: String,
    client: Option<Client>,
}

impl TestDb {
    /// Opens a temp file, applies the schema and runs `seed`.
    ///
    /// The schema is the core one plus `0001_ee.sql`: a suite that builds a Cloud
    /// [`fr_api::AppState`] exercises the enterprise middleware even when it seeds no organization,
    /// so the `ee_*` tables must exist.
    pub async fn start(seed: &str) -> Self {
        Self::start_with(seed).await
    }

    /// The enterprise suites' entry point: the same fixture, named for the tables it needs.
    pub async fn start_enterprise(seed: &str) -> Self {
        Self::start_with(seed).await
    }

    async fn start_with(seed: &str) -> Self {
        let path = unique_path();
        let client = fr_db::open_sqlite(&path)
            .unwrap_or_else(|error| panic!("open {}: {error}", path.display()));
        fr_db::migrations_sqlite::apply(&client, true)
            .await
            .unwrap_or_else(|error| panic!("apply the SQLite schema: {error}"));
        if !seed.trim().is_empty() {
            client
                .batch_execute(seed)
                .await
                .unwrap_or_else(|error| panic!("seed the SQLite fixture: {error}"));
        }
        let url = format!("sqlite://{}", path.display());
        Self {
            path,
            url,
            client: Some(client),
        }
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// A handle on the same database, for a suite that inspects rows directly.
    pub fn client(&self) -> Client {
        self.client.as_ref().expect("the fixture is open").clone()
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        // Close every pool handle before unlinking, so no connection recreates the WAL files.
        drop(self.client.take());
        let _ = std::fs::remove_file(&self.path);
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

/// Opens the fixture's URL for a suite's own queries.
pub async fn connect_ready(url: &str) -> Client {
    fr_db::connect(url)
        .await
        .unwrap_or_else(|error| panic!("connect {url}: {error}"))
}
