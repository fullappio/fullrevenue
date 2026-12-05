//! The native SQLite backend, over `rusqlite` with the bundled amalgamation.
//!
//! This is the backend self-host runs and every ported test runs on: no server, one file
//! (or an in-memory database). The production Worker uses [`super::d1`], which speaks the same
//! [`Executor`] surface.
//!
//! # Threading
//!
//! `rusqlite::Connection` is `Send` but not `Sync`, and blocking the async reactor is not allowed, so
//! every call goes through [`tokio::task::spawn_blocking`] with a small connection pool behind it
//! (file databases: [`DEFAULT_POOL_SIZE`] connections, in-memory databases: one, so the shared-cache
//! database is never written from two connections at once). Call these methods from inside a Tokio
//! runtime; the tests use a multi-thread one.
//!
//! # Transactions
//!
//! [`SqliteClient::transaction`] issues `BEGIN IMMEDIATE`, which takes SQLite's write lock up front,
//! so a transaction that reads then writes cannot deadlock upward and fails fast under contention.
//! Dropping a transaction without committing rolls it back. D1 rejects interactive transactions
//! outright; [`SqliteClient::with_d1_mode`] makes this backend refuse them the same way, so a test
//! suite can prove a module never starts one.
//!
//! # Pragmas
//!
//! Every connection sets `foreign_keys = ON`, a busy timeout (five seconds), and, for a file database,
//! `journal_mode = WAL` and `synchronous = NORMAL`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params_from_iter};
use tokio::task::spawn_blocking;

use super::dialect;
use super::{DbError, DbFuture, Executor, Param, Row, Statement, Value};

/// Connections kept for a file database. WAL allows many readers beside one writer, and the pool caps
/// how many OS-level connections a busy server opens.
pub const DEFAULT_POOL_SIZE: usize = 8;

/// How long a connection waits for SQLite's own lock before returning `SQLITE_BUSY`.
pub const DEFAULT_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a caller waits for a pooled connection before [`DbError::pool_timeout`]. Longer than the
/// SQLite busy timeout so a busy writer reports `SQLITE_BUSY`, not a pool timeout.
pub const DEFAULT_POOL_WAIT: Duration = Duration::from_secs(30);

/// In-memory databases share one connection: `cache=shared` makes locks table-level, and two
/// connections writing the same table would return `SQLITE_LOCKED`, which the busy handler does not
/// retry. A test that needs real concurrency uses a file.
const MEMORY_POOL_SIZE: usize = 1;

static NEXT_MEMORY_DATABASE: AtomicU64 = AtomicU64::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where a [`SqliteClient`]'s connections point.
#[derive(Clone, Debug)]
enum Target {
    File(PathBuf),
    /// A `file:…?mode=memory&cache=shared` URI, kept alive by an anchor connection.
    Memory(String),
}

impl Target {
    fn describe(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Memory(uri) => uri.clone(),
        }
    }

    fn is_file(&self) -> bool {
        matches!(self, Self::File(_))
    }
}

fn open_connection(target: &Target, busy_timeout: Duration) -> Result<Connection, DbError> {
    let opened = match target {
        Target::File(path) => Connection::open_with_flags(path, OpenFlags::default()),
        Target::Memory(uri) => Connection::open_with_flags(uri, OpenFlags::default()),
    };
    let connection = opened.map_err(|error| {
        DbError::backend(format!(
            "sqlite: cannot open {}: {error}",
            target.describe()
        ))
    })?;
    connection.busy_timeout(busy_timeout).map_err(|error| {
        DbError::backend(format!(
            "sqlite: cannot set the busy timeout on {}: {error}",
            target.describe()
        ))
    })?;
    connection
        .execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|error| {
            DbError::backend(format!(
                "sqlite: cannot enable foreign keys on {}: {error}",
                target.describe()
            ))
        })?;
    if target.is_file() {
        // WAL survives in the file; setting it per connection is idempotent.
        connection
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(|error| {
                DbError::backend(format!(
                    "sqlite: cannot enable WAL on {}: {error}",
                    target.describe()
                ))
            })?;
    }
    Ok(connection)
}

/// The idle connections and the accounting needed to wait for one.
struct Pool {
    target: Target,
    max: usize,
    state: Mutex<PoolState>,
    available: Condvar,
    busy_timeout: Duration,
    wait: Duration,
    /// An in-memory database disappears when its last connection closes. This one is never handed
    /// out, so the database survives a discarded pooled connection.
    _anchor: Option<Mutex<Connection>>,
}

struct PoolState {
    idle: Vec<Connection>,
    live: usize,
}

impl Pool {
    /// Takes a connection, opening one when the pool has room and waiting when it does not.
    fn acquire(self: &Arc<Self>) -> Result<ConnGuard, DbError> {
        let deadline = Instant::now() + self.wait;
        let mut state = lock(&self.state);
        loop {
            if let Some(connection) = state.idle.pop() {
                drop(state);
                return Ok(ConnGuard {
                    pool: Arc::clone(self),
                    connection: Some(connection),
                });
            }
            if state.live < self.max {
                state.live += 1;
                drop(state);
                return match open_connection(&self.target, self.busy_timeout) {
                    Ok(connection) => Ok(ConnGuard {
                        pool: Arc::clone(self),
                        connection: Some(connection),
                    }),
                    Err(error) => {
                        let mut state = lock(&self.state);
                        state.live -= 1;
                        drop(state);
                        self.available.notify_one();
                        Err(error)
                    }
                };
            }
            let now = Instant::now();
            let Some(remaining) = deadline.checked_duration_since(now) else {
                return Err(DbError::pool_timeout());
            };
            let (guard, _) = self
                .available
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
    }
}

/// A checked-out connection that returns to its pool when dropped.
struct ConnGuard {
    pool: Arc<Pool>,
    connection: Option<Connection>,
}

impl ConnGuard {
    fn connection(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("sqlite connection used after it was released")
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.connection
            .as_mut()
            .expect("sqlite connection used after it was released")
    }

    /// Drops the connection instead of returning it: it carries an open transaction or a fatal error.
    fn discard(&mut self) {
        self.connection = None;
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        let mut state = lock(&self.pool.state);
        match self.connection.take() {
            Some(connection) => state.idle.push(connection),
            None => state.live -= 1,
        }
        drop(state);
        self.pool.available.notify_one();
    }
}

/// A client over one SQLite database (a file or an in-memory database).
///
/// Cloning is cheap: every clone shares the pool, so the database stays open as long as one clone
/// lives.
#[derive(Clone)]
pub struct SqliteClient {
    pool: Arc<Pool>,
    d1_mode: bool,
}

impl std::fmt::Debug for SqliteClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteClient")
            .field("target", &self.pool.target.describe())
            .field("max", &self.pool.max)
            .field("d1_mode", &self.d1_mode)
            .finish()
    }
}

impl SqliteClient {
    /// Opens (or creates) a database file and enables WAL.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let target = Target::File(path.as_ref().to_path_buf());
        let first = open_connection(&target, DEFAULT_BUSY_TIMEOUT)?;
        Ok(Self {
            pool: Arc::new(Pool {
                target,
                max: DEFAULT_POOL_SIZE,
                state: Mutex::new(PoolState {
                    idle: vec![first],
                    live: 1,
                }),
                available: Condvar::new(),
                busy_timeout: DEFAULT_BUSY_TIMEOUT,
                wait: DEFAULT_POOL_WAIT,
                _anchor: None,
            }),
            d1_mode: false,
        })
    }

    /// Opens a private in-memory database. It lives as long as any connection in the pool.
    pub fn open_in_memory() -> Result<Self, DbError> {
        let uri = format!(
            "file:fr-db-memory-{}-{}?mode=memory&cache=shared",
            std::process::id(),
            NEXT_MEMORY_DATABASE.fetch_add(1, Ordering::Relaxed)
        );
        let target = Target::Memory(uri);
        let first = open_connection(&target, DEFAULT_BUSY_TIMEOUT)?;
        let anchor = open_connection(&target, DEFAULT_BUSY_TIMEOUT)?;
        Ok(Self {
            pool: Arc::new(Pool {
                target,
                max: MEMORY_POOL_SIZE,
                state: Mutex::new(PoolState {
                    idle: vec![first],
                    live: 1,
                }),
                available: Condvar::new(),
                busy_timeout: DEFAULT_BUSY_TIMEOUT,
                wait: DEFAULT_POOL_WAIT,
                _anchor: Some(Mutex::new(anchor)),
            }),
            d1_mode: false,
        })
    }

    /// Marks this client as the D1 stand-in: [`Self::transaction`] then returns
    /// [`DbErrorKind::Unsupported`](super::DbErrorKind) instead of starting one, exactly as D1 refuses
    /// `BEGIN`. `batch` keeps working because D1 runs it atomically.
    ///
    /// This is for the port, not for production SQLite: a self-host client leaves it off.
    pub fn with_d1_mode(mut self, d1_mode: bool) -> Self {
        self.d1_mode = d1_mode;
        self
    }

    /// Whether this client refuses interactive transactions (see [`Self::with_d1_mode`]).
    pub fn d1_mode(&self) -> bool {
        self.d1_mode
    }

    /// Runs `work` with a pooled connection on a blocking thread.
    async fn run<T, F>(&self, work: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DbError> + Send + 'static,
    {
        let pool = Arc::clone(&self.pool);
        spawn_blocking(move || {
            let mut guard = pool.acquire()?;
            work(guard.connection_mut())
        })
        .await
        .map_err(|error| DbError::backend(format!("sqlite: worker task failed: {error}")))?
    }

    /// Starts a write transaction (`BEGIN IMMEDIATE`). Dropping it without [`SqliteTransaction::commit`]
    /// rolls it back.
    ///
    /// Returns [`DbError::unsupported`] when the client is in D1 mode: D1 has no interactive
    /// transactions, only atomic `batch` calls.
    pub async fn transaction(&mut self) -> Result<SqliteTransaction<'_>, DbError> {
        if self.d1_mode {
            return Err(DbError::unsupported(
                "interactive transactions are not supported by D1; run the statements through batch()",
            ));
        }
        let pool = Arc::clone(&self.pool);
        let guard = spawn_blocking(move || {
            let guard = pool.acquire()?;
            guard
                .connection()
                .execute_batch("BEGIN IMMEDIATE")
                .map_err(|error| {
                    DbError::backend(format!("sqlite: cannot begin a transaction: {error}"))
                })?;
            Ok::<ConnGuard, DbError>(guard)
        })
        .await
        .map_err(|error| DbError::backend(format!("sqlite: worker task failed: {error}")))??;
        Ok(SqliteTransaction {
            slot: Arc::new(Mutex::new(Some(guard))),
            _borrow: std::marker::PhantomData,
        })
    }
}

/// Rewrites `sql` for SQLite and converts the parameters.
fn prepare_sql(sql: &str, params: &[&dyn Param]) -> Result<(String, Vec<SqlValue>), DbError> {
    Ok((
        dialect::translate(sql)?,
        params
            .iter()
            .map(|param| to_sql_value(&param.to_value()))
            .collect(),
    ))
}

fn prepare_batch(statements: &[Statement]) -> Result<Vec<(String, Vec<SqlValue>)>, DbError> {
    statements
        .iter()
        .map(|statement| {
            let params: Vec<&dyn Param> = statement
                .params
                .iter()
                .map(|value| value as &dyn Param)
                .collect();
            prepare_sql(&statement.sql, &params)
        })
        .collect()
}

fn to_sql_value(value: &Value) -> SqlValue {
    match value {
        Value::Null => SqlValue::Null,
        Value::Bool(flag) => SqlValue::Integer(i64::from(*flag)),
        Value::Int(int) => SqlValue::Integer(*int),
        Value::Int32(int) => SqlValue::Integer(i64::from(*int)),
        Value::TextArray(items) => {
            SqlValue::Text(serde_json::to_string(items).unwrap_or_else(|_| "[]".to_owned()))
        }
        Value::Real(real) => SqlValue::Real(*real),
        Value::Text(text) => SqlValue::Text(text.clone()),
        Value::Bytes(bytes) => SqlValue::Blob(bytes.clone()),
        Value::Timestamp(timestamp) => SqlValue::Text(super::format_timestamp(timestamp)),
        Value::Json(json) => SqlValue::Text(json.to_string()),
    }
}

fn from_value_ref(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(int) => Value::Int(int),
        ValueRef::Real(real) => Value::Real(real),
        ValueRef::Text(text) => Value::Text(String::from_utf8_lossy(text).into_owned()),
        ValueRef::Blob(bytes) => Value::Bytes(bytes.to_vec()),
    }
}

fn query_sqlite(
    connection: &mut Connection,
    sql: &str,
    params: &[SqlValue],
) -> Result<Vec<Row>, DbError> {
    let mut statement = connection.prepare_cached(sql)?;
    let columns: Arc<[String]> = statement
        .column_names()
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>()
        .into();
    let mut rows = statement.query(params_from_iter(params.iter()))?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let mut values = Vec::with_capacity(columns.len());
        for index in 0..columns.len() {
            values.push(from_value_ref(row.get_ref(index)?));
        }
        result.push(Row::from_shared(Arc::clone(&columns), values));
    }
    Ok(result)
}

fn execute_batch_sqlite(connection: &Connection, sql: &str) -> Result<(), DbError> {
    connection.execute_batch(sql)?;
    Ok(())
}

fn execute_sqlite(connection: &Connection, sql: &str, params: &[SqlValue]) -> Result<u64, DbError> {
    let mut statement = connection.prepare_cached(sql)?;
    let affected = statement.execute(params_from_iter(params.iter()))?;
    Ok(affected as u64)
}

impl Executor for SqliteClient {
    fn query<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, Vec<Row>> {
        let prepared = prepare_sql(sql, params);
        Box::pin(async move {
            let (sql, params) = prepared?;
            self.run(move |connection| query_sqlite(connection, &sql, &params))
                .await
        })
    }

    fn execute<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, u64> {
        let prepared = prepare_sql(sql, params);
        Box::pin(async move {
            let (sql, params) = prepared?;
            self.run(move |connection| execute_sqlite(connection, &sql, &params))
                .await
        })
    }

    fn batch_execute<'a>(&'a self, sql: &'a str) -> DbFuture<'a, ()> {
        let prepared = dialect::translate(sql);
        Box::pin(async move {
            let sql = prepared?;
            self.run(move |connection| execute_batch_sqlite(connection, &sql))
                .await
        })
    }

    fn batch<'a>(&'a self, statements: &'a [Statement]) -> DbFuture<'a, Vec<u64>> {
        let prepared = prepare_batch(statements);
        Box::pin(async move {
            let prepared = prepared?;
            self.run(move |connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let mut counts = Vec::with_capacity(prepared.len());
                for (sql, params) in &prepared {
                    counts.push(execute_sqlite(&transaction, sql, params)?);
                }
                transaction.commit()?;
                Ok(counts)
            })
            .await
        })
    }
}

/// A transaction pinned to one connection: every statement runs on it, and `commit`/`rollback` end it.
///
/// Implements [`Executor`], so ported code can take `&dyn Executor` and not care whether it is inside
/// a transaction. Dropping an unfinished transaction rolls it back on the spot.
pub struct SqliteTransaction<'a> {
    slot: Arc<Mutex<Option<ConnGuard>>>,
    /// The transaction belongs to the client it started on, like `Transaction<'_>`.
    /// Nothing borrows from the client (the connection lives in the slot), so the phantom is only
    /// the lifetime the shared call sites already write: `&Transaction<'_>`.
    _borrow: std::marker::PhantomData<&'a ()>,
}

impl std::fmt::Debug for SqliteTransaction<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteTransaction")
            .field("open", &lock(&self.slot).is_some())
            .finish()
    }
}

impl SqliteTransaction<'_> {
    async fn run<T, F>(&self, work: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DbError> + Send + 'static,
    {
        let slot = Arc::clone(&self.slot);
        spawn_blocking(move || {
            let mut guard = lock(&slot);
            let guard = guard.as_mut().ok_or_else(DbError::transaction_closed)?;
            work(guard.connection_mut())
        })
        .await
        .map_err(|error| DbError::backend(format!("sqlite: worker task failed: {error}")))?
    }

    /// Commits the transaction.
    pub async fn commit(self) -> Result<(), DbError> {
        self.finish("COMMIT").await
    }

    /// Rolls the transaction back.
    pub async fn rollback(self) -> Result<(), DbError> {
        self.finish("ROLLBACK").await
    }

    async fn finish(self, statement: &'static str) -> Result<(), DbError> {
        let slot = Arc::clone(&self.slot);
        spawn_blocking(move || {
            let mut guard = lock(&slot);
            let mut connection = guard.take().ok_or_else(DbError::transaction_closed)?;
            let result = connection.connection().execute_batch(statement);
            if result.is_err() {
                connection.discard();
            }
            result.map_err(DbError::from)
        })
        .await
        .map_err(|error| DbError::backend(format!("sqlite: worker task failed: {error}")))?
    }
}

impl Drop for SqliteTransaction<'_> {
    fn drop(&mut self) {
        let mut guard = lock(&self.slot);
        if let Some(mut connection) = guard.take()
            && connection.connection().execute_batch("ROLLBACK").is_err()
        {
            connection.discard();
        }
    }
}

impl Executor for SqliteTransaction<'_> {
    fn query<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, Vec<Row>> {
        let prepared = prepare_sql(sql, params);
        Box::pin(async move {
            let (sql, params) = prepared?;
            self.run(move |connection| query_sqlite(connection, &sql, &params))
                .await
        })
    }

    fn execute<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, u64> {
        let prepared = prepare_sql(sql, params);
        Box::pin(async move {
            let (sql, params) = prepared?;
            self.run(move |connection| execute_sqlite(connection, &sql, &params))
                .await
        })
    }

    fn batch_execute<'a>(&'a self, sql: &'a str) -> DbFuture<'a, ()> {
        let prepared = dialect::translate(sql);
        Box::pin(async move {
            let sql = prepared?;
            self.run(move |connection| execute_batch_sqlite(connection, &sql))
                .await
        })
    }

    fn batch<'a>(&'a self, statements: &'a [Statement]) -> DbFuture<'a, Vec<u64>> {
        let prepared = prepare_batch(statements);
        Box::pin(async move {
            let prepared = prepared?;
            self.run(move |connection| {
                let mut counts = Vec::with_capacity(prepared.len());
                for (sql, params) in &prepared {
                    counts.push(execute_sqlite(connection, sql, params)?);
                }
                Ok(counts)
            })
            .await
        })
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(code, message) => {
                let message = message.unwrap_or_else(|| format!("{code:?}"));
                Self::sqlite(code.extended_code, message)
            }
            other => Self::backend(format!("sqlite: {other}")),
        }
    }
}
