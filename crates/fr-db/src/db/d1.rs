//! The Cloudflare D1 backend, over the `worker::d1` binding. Compiled for `wasm32` with the `d1`
//! feature; native builds use [`super::sqlite`] and never see this module.
//!
//! D1 is SQLite, so [`super::dialect`] and [`super::Value`] are the same here: placeholders, `now()`,
//! cast stripping and the value mapping all apply unchanged. What differs is the execution model:
//!
//! - **No interactive transactions.** D1 rejects `BEGIN`/`COMMIT`; only [`Executor::batch`] is atomic.
//!   [`D1Client::transaction`] therefore returns [`DbError::unsupported`] immediately, so a module
//!   that still opens one fails at its first test in D1 mode instead of at runtime.
//! - **Numbers cross the JS boundary as doubles.** Integers are exact up to 2^53, which covers every
//!   id, count and cent amount in the schema; a value outside that range is an encode error, not a
//!   silent truncation. Reading collapses an integral double back to [`Value::Int`], which is why
//!   [`FromValue`](super::FromValue) accepts integer ↔ real both ways.
//! - **Blobs come back as typed arrays**, decoded into [`Value::Bytes`].
//!
//! Rows are read through D1's `raw()` with column names, so a [`Row`] keeps the names the SQL used and
//! `row.get("email")` works exactly as it does on the native driver.

use std::sync::Arc;

use worker::d1::{D1Database, D1PreparedStatement};
use worker::js_sys;
use worker::send::SendFuture;
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::worker_sys::D1PreparedStatementRawOptions;

use super::dialect;
use super::{DbError, DbFuture, Executor, Param, Row, Statement, Value};

/// The largest integer a JS number represents exactly (2^53).
const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

/// A client over one D1 binding.
#[derive(Clone)]
pub struct D1Client {
    database: Arc<D1Database>,
}

impl std::fmt::Debug for D1Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("D1Client").finish_non_exhaustive()
    }
}

impl D1Client {
    /// Wraps a bound D1 database.
    pub fn new(database: D1Database) -> Self {
        Self {
            database: Arc::new(database),
        }
    }

    /// Reads the binding named `binding` from the Worker environment.
    pub fn from_env(env: &worker::Env, binding: &str) -> Result<Self, DbError> {
        let database = env
            .d1(binding)
            .map_err(|error| DbError::backend(format!("D1 binding `{binding}`: {error}")))?;
        Ok(Self::new(database))
    }

    /// Always [`DbError::unsupported`]: D1 rejects `BEGIN`/`COMMIT`, and a ported module must express
    /// its atomicity as one [`Executor::batch`] call.
    pub async fn transaction(&self) -> Result<D1Transaction, DbError> {
        Err(DbError::unsupported(
            "interactive transactions are not supported by D1; run the statements through batch()",
        ))
    }
}

fn map_worker(error: worker::Error) -> DbError {
    match error {
        worker::Error::D1(error) => DbError::sqlite_message(error.cause()),
        other => DbError::sqlite_message(other.to_string()),
    }
}

fn map_js(value: JsValue) -> DbError {
    let message = value
        .as_string()
        .or_else(|| {
            value
                .dyn_ref::<js_sys::Error>()
                .map(|error| String::from(error.message()))
        })
        .unwrap_or_else(|| format!("{value:?}"));
    DbError::sqlite_message(message)
}

fn encode(value: &Value) -> Result<JsValue, DbError> {
    Ok(match value {
        Value::Null => JsValue::NULL,
        // SQLite has no boolean storage class; the schema stores 0/1 as INTEGER.
        Value::Bool(flag) => JsValue::from_f64(if *flag { 1.0 } else { 0.0 }),
        Value::Int32(int) => JsValue::from_f64(f64::from(*int)),
        Value::TextArray(items) => {
            JsValue::from_str(&serde_json::to_string(items).unwrap_or_else(|_| "[]".to_owned()))
        }
        Value::Int(int) => {
            let number = *int as f64;
            if number.abs() > MAX_EXACT_INTEGER {
                return Err(DbError::encode(format!(
                    "integer {int} is outside the 2^53 range D1 can represent"
                )));
            }
            JsValue::from_f64(number)
        }
        Value::Real(real) => JsValue::from_f64(*real),
        Value::Text(text) => JsValue::from_str(text),
        Value::Bytes(bytes) => js_sys::Uint8Array::from(bytes.as_slice()).into(),
        Value::Timestamp(timestamp) => JsValue::from_str(&super::format_timestamp(timestamp)),
        Value::Json(json) => JsValue::from_str(&json.to_string()),
    })
}

fn decode(value: &JsValue) -> Result<Value, DbError> {
    if value.is_null() || value.is_undefined() {
        return Ok(Value::Null);
    }
    if let Some(flag) = value.as_bool() {
        return Ok(Value::Bool(flag));
    }
    if let Some(number) = value.as_f64() {
        // D1 returns every SQLite number as a JS number; an integral one is an INTEGER column.
        if number.fract() == 0.0 && number.abs() <= MAX_EXACT_INTEGER {
            return Ok(Value::Int(number as i64));
        }
        return Ok(Value::Real(number));
    }
    if let Some(text) = value.as_string() {
        return Ok(Value::Text(text));
    }
    if value.is_instance_of::<js_sys::Uint8Array>() {
        let bytes = js_sys::Uint8Array::from(value.clone()).to_vec();
        return Ok(Value::Bytes(bytes));
    }
    if value.is_instance_of::<js_sys::ArrayBuffer>() {
        return Ok(Value::Bytes(js_sys::Uint8Array::new(value).to_vec()));
    }
    Err(DbError::decode(format!(
        "D1 returned a JS value of an unknown type: {value:?}"
    )))
}

fn prepare(
    database: &D1Database,
    sql: &str,
    params: &[&dyn Param],
) -> Result<D1PreparedStatement, DbError> {
    let statement = database.prepare(dialect::translate(sql)?);
    if params.is_empty() {
        return Ok(statement);
    }
    let values = params
        .iter()
        .map(|param| encode(&param.to_value()))
        .collect::<Result<Vec<_>, _>>()?;
    statement.bind(&values).map_err(map_worker)
}

fn parse_raw_rows(rows: &js_sys::Array) -> Result<Vec<Row>, DbError> {
    let mut iterator = rows.iter();
    let Some(header) = iterator.next() else {
        return Ok(Vec::new());
    };
    let header = header
        .dyn_into::<js_sys::Array>()
        .map_err(|value| DbError::backend(format!("D1 raw() header is not an array: {value:?}")))?;
    let columns: Arc<[String]> = header
        .iter()
        .map(|name| name.as_string().unwrap_or_default())
        .collect::<Vec<_>>()
        .into();
    let mut result = Vec::new();
    for row in iterator {
        let row = row.dyn_into::<js_sys::Array>().map_err(|value| {
            DbError::backend(format!("D1 raw() row is not an array: {value:?}"))
        })?;
        let mut values = Vec::with_capacity(row.length() as usize);
        for index in 0..row.length() {
            values.push(decode(&row.get(index))?);
        }
        result.push(Row::from_shared(Arc::clone(&columns), values));
    }
    Ok(result)
}

async fn run_query(statement: &D1PreparedStatement) -> Result<Vec<Row>, DbError> {
    let options = D1PreparedStatementRawOptions::new();
    options.set_column_names(true);
    let promise = statement
        .inner()
        .raw_with_options(&options)
        .map_err(map_js)?;
    // A Worker is single-threaded: `SendFuture` is the assertion `worker` provides for its
    // `wasm-bindgen` types, which are `!Send` by construction.
    let value = SendFuture::new(JsFuture::from(promise))
        .await
        .map_err(map_js)?;
    let rows = value.dyn_into::<js_sys::Array>().map_err(|value| {
        DbError::backend(format!("D1 raw() did not return an array: {value:?}"))
    })?;
    parse_raw_rows(&rows)
}

async fn run_execute(statement: &D1PreparedStatement) -> Result<u64, DbError> {
    let result = SendFuture::new(statement.all()).await.map_err(map_worker)?;
    let changes = result
        .meta()
        .map_err(map_worker)?
        .and_then(|meta| meta.changes)
        .unwrap_or(0);
    Ok(changes as u64)
}

impl Executor for D1Client {
    fn batch_execute<'a>(&'a self, sql: &'a str) -> DbFuture<'a, ()> {
        // `D1Database::exec` is the one call that runs several statements (newline separated: the
        // schema generator writes one per line) and stops at the first failure. It cannot bind
        // parameters, which is what `batch_execute` promises.
        let translated = dialect::translate(sql);
        let database = Arc::clone(&self.database);
        Box::pin(SendFuture::new(async move {
            let sql = translated?;
            database.exec(&sql).await.map_err(map_worker)?;
            Ok(())
        }))
    }

    fn query<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, Vec<Row>> {
        let prepared = prepare(&self.database, sql, params);
        Box::pin(async move {
            let statement = prepared?;
            SendFuture::new(run_query(&statement)).await
        })
    }

    fn execute<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, u64> {
        let prepared = prepare(&self.database, sql, params);
        Box::pin(async move {
            let statement = prepared?;
            run_execute(&statement).await
        })
    }

    fn batch<'a>(&'a self, statements: &'a [Statement]) -> DbFuture<'a, Vec<u64>> {
        let prepared = statements
            .iter()
            .map(|statement| {
                let params = statement
                    .params
                    .iter()
                    .map(|value| value as &dyn Param)
                    .collect::<Vec<_>>();
                prepare(&self.database, &statement.sql, &params)
            })
            .collect::<Result<Vec<_>, _>>();
        let database = Arc::clone(&self.database);
        Box::pin(SendFuture::new(async move {
            let statements = prepared?;
            // D1 executes a batch as one atomic transaction and stops at the first failure.
            let results = database.batch(statements).await.map_err(map_worker)?;
            results
                .iter()
                .map(|result| {
                    result
                        .meta()
                        .map_err(map_worker)
                        .map(|meta| meta.and_then(|meta| meta.changes).unwrap_or(0) as u64)
                })
                .collect()
        }))
    }
}

/// The transaction D1 cannot offer: every method answers [`DbError::unsupported`], so a module that
/// still starts one fails at its first test in D1 mode instead of silently losing atomicity.
///
/// The type exists so call sites (`let tx = client.transaction().await?;`) type-check; the call
/// itself already returns the error.
pub struct D1Transaction;

impl D1Transaction {
    /// Always [`DbError::unsupported`]: D1 rejects `BEGIN`/`COMMIT`.
    pub async fn commit(self) -> Result<(), DbError> {
        Err(DbError::unsupported("D1 has no interactive transactions"))
    }

    /// Always [`DbError::unsupported`].
    pub async fn rollback(self) -> Result<(), DbError> {
        Err(DbError::unsupported("D1 has no interactive transactions"))
    }
}

impl Executor for D1Transaction {
    fn query<'a>(&'a self, _sql: &'a str, _params: &'a [&'a dyn Param]) -> DbFuture<'a, Vec<Row>> {
        Box::pin(async move { Err(DbError::unsupported("D1 has no interactive transactions")) })
    }

    fn execute<'a>(&'a self, _sql: &'a str, _params: &'a [&'a dyn Param]) -> DbFuture<'a, u64> {
        Box::pin(async move { Err(DbError::unsupported("D1 has no interactive transactions")) })
    }

    fn batch<'a>(&'a self, _statements: &'a [Statement]) -> DbFuture<'a, Vec<u64>> {
        Box::pin(async move { Err(DbError::unsupported("D1 has no interactive transactions")) })
    }

    fn batch_execute<'a>(&'a self, _sql: &'a str) -> DbFuture<'a, ()> {
        Box::pin(async move { Err(DbError::unsupported("D1 has no interactive transactions")) })
    }
}
