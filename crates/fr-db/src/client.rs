//! The one database API the rest of the workspace compiles against.
//!
//! `fr_db::{Client, Row, Executor, DbError}` names the same things on both builds:
//!
//! | Build | `Client` | Driver |
//! |---|---|---|
//! | native (self-host, tests, tools) | [`crate::db::sqlite::SqliteClient`] | `rusqlite` |
//! | wasm32 (the production Worker) | [`crate::db::d1::D1Client`] | Cloudflare D1 |
//!
//! A statement is written once, `client.query(sql, &[&project_id])`, and runs on either backend.
//! `$n` placeholders stay in the SQL: the dialect layer rewrites them. Every module starts with
//! `use fr_db::{Client, Executor, Row};` and never names a driver.
//!
//! `connect(value)` opens the SQLite file the value names on native builds; on the Worker the D1
//! binding is installed once at startup and `connect` hands it out.

#[cfg(not(target_arch = "wasm32"))]
pub use crate::db::sqlite::{SqliteClient as Client, SqliteTransaction as Transaction};
// The production Worker: D1 is the database, and `connect` (a URL) is never called.
#[cfg(target_arch = "wasm32")]
pub use crate::db::d1::{D1Client as Client, D1Transaction as Transaction};

/// Why a database could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// The SQLite database file could not be opened.
    #[cfg(not(target_arch = "wasm32"))]
    #[error("cannot open the SQLite database: {0}")]
    Sqlite(crate::db::DbError),
    /// The Worker injects its D1 client from the binding: there is no URL to open.
    #[cfg(target_arch = "wasm32")]
    #[error("this Worker stores data in D1: inject the binding's client, do not connect by URL")]
    D1NeedsBinding,
    /// A server URL (Postgres or otherwise) where a SQLite file path was expected.
    #[cfg(not(target_arch = "wasm32"))]
    #[error(
        "FullRevenue stores data in SQLite (D1 on Cloudflare), so `{0}` is not a database to open; \
         point it at a file path"
    )]
    NotAFile(String),
}
pub use crate::db::{
    DbError, DbErrorKind, DbFuture, Executor, FromValue, IntoValue, Param, Row, RowIndex,
    Statement, Value,
};

/// Opens (or creates) a SQLite database file and returns the client every ported query runs on.
///
/// Cheap to clone: every clone shares one connection pool, so the database stays open as long as one
/// clone lives. Call it inside a Tokio runtime.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_sqlite(path: impl AsRef<std::path::Path>) -> Result<Client, DbError> {
    Client::open(path)
}

/// Opens an empty, private in-memory SQLite database: what every ported test uses.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_sqlite_memory() -> Result<Client, DbError> {
    Client::open_in_memory()
}

// The D1 client bound at Worker startup. A Worker isolate is single-threaded and every request
// shares the same binding, so a thread-local avoids threading the client through 50 call sites.
#[cfg(target_arch = "wasm32")]
thread_local! {
    static D1_CLIENT: std::cell::RefCell<Option<Client>> = const { std::cell::RefCell::new(None) };
}

/// Installs the Worker's D1 binding for every later `connect` on this isolate. Called once from
/// `state_for` before the router serves a request.
#[cfg(target_arch = "wasm32")]
pub fn install_d1(client: Client) {
    D1_CLIENT.with(|slot| *slot.borrow_mut() = Some(client));
}

/// The installed D1 client, when a Worker has bound one.
#[cfg(target_arch = "wasm32")]
pub fn d1_client() -> Option<Client> {
    D1_CLIENT.with(|slot| slot.borrow().clone())
}

/// D1 has no URL: the Worker installs its client from the binding at startup.
#[cfg(target_arch = "wasm32")]
pub async fn connect(_database: &str) -> Result<Client, ConnectError> {
    d1_client().ok_or(ConnectError::D1NeedsBinding)
}

/// Opens the SQLite database the value names: a file path, `sqlite:<path>` or a `file:` URI. A
/// server URL (`postgres://…`) is refused, so a misconfigured self-host fails at startup.
#[cfg(not(target_arch = "wasm32"))]
pub async fn connect(database: &str) -> Result<Client, ConnectError> {
    let path = database.trim();
    let path = path
        .strip_prefix("sqlite://")
        .or_else(|| path.strip_prefix("sqlite:"))
        .unwrap_or(path);
    if path.starts_with("postgres://") || path.starts_with("postgresql://") {
        return Err(ConnectError::NotAFile(path.to_owned()));
    }
    open_sqlite(path).map_err(ConnectError::Sqlite)
}
