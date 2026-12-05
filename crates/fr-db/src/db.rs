//! The backend-neutral database API: [`Value`], [`Row`], [`DbError`], [`Statement`] and
//! [`Executor`].
//!
//! Every module talks to this surface and never names a driver (`rusqlite` or `worker::d1`).
//! Two drivers implement [`Executor`]:
//!
//! - [`sqlite`] (`rusqlite`, native): self-host and every test.
//! - [`d1`] (`worker::d1`, wasm32): the production Worker.
//!
//! Types follow the mapping in `prd/rust-migration/D1.md`: text stays text, integers are `i64`,
//! `boolean` is `INTEGER` 0/1, `timestamptz` is ISO-8601 UTC text with milliseconds, `jsonb` is JSON
//! text, `bytea` is a blob and an array is JSON text. [`FromValue`] and [`IntoValue`] absorb exactly
//! the coercions SQLite needs (0/1 ↔ bool, integral real ↔ integer, ISO text ↔ `DateTime<Utc>`,
//! JSON text ↔ `serde_json::Value`, JSON text ↔ `Vec<T>`) and refuse everything else instead of
//! guessing.
//!
//! Placeholders and the few Postgres-only functions are rewritten by [`dialect::translate`] before
//! a driver sees the SQL. Constructs the layer refuses fail here, loudly, rather than misbehaving.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat, Utc};
use serde_json::Value as JsonValue;

/// A database value on the wire, independent of the driver.
///
/// [`Value::Timestamp`] and [`Value::Json`] are distinct variants even though both are stored as
/// `TEXT`: the variant says how the value is encoded (RFC 3339 with milliseconds / JSON), which is
/// what makes a round trip lossless.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// A 32-bit integer, for columns the schema declares `integer`; reads always decode to
    /// [`Value::Int`].
    Int32(i32),
    Int(i64),
    Real(f64),
    Text(String),
    Bytes(Vec<u8>),
    Timestamp(DateTime<Utc>),
    Json(JsonValue),
    /// A text array (`text[]` in the SQL), for `= any($n)` in a `batch` statement. It is bound as
    /// JSON text, which the dialect hands to `json_each`.
    TextArray(Vec<String>),
}

impl Value {
    /// Whether this is SQL `NULL`.
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The value's name for error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Int32(_) => "integer",
            Self::TextArray(_) => "text[]",
            Self::Bool(_) => "bool",
            Self::Int(_) => "integer",
            Self::Real(_) => "real",
            Self::Text(_) => "text",
            Self::Bytes(_) => "blob",
            Self::Timestamp(_) => "timestamp",
            Self::Json(_) => "json",
        }
    }
}

/// Encodes a timestamp the way the schema stores it: RFC 3339, UTC, milliseconds, `Z`.
///
/// `2026-12-01T10:11:12.345Z`. The SQL `now()` rewrite in [`dialect`] produces the same shape with
/// `strftime('%Y-%m-%dT%H:%M:%fZ','now')`, so a value written by Rust and one written by SQL sort and
/// compare as strings.
pub fn format_timestamp(value: &DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Parses the timestamp shapes SQLite can hold: RFC 3339 with or without a zone, a space instead of
/// the `T`, and a bare date.
fn parse_timestamp(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(value) = DateTime::parse_from_rfc3339(text) {
        return Some(value.with_timezone(&Utc));
    }
    const SHAPES: [&str; 4] = [
        "%Y-%m-%dT%H:%M:%S%.fZ",
        "%Y-%m-%d %H:%M:%S%.fZ",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
    ];
    for shape in SHAPES {
        if let Ok(value) = NaiveDateTime::parse_from_str(text, shape) {
            return Some(DateTime::from_naive_utc_and_offset(value, Utc));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Some(DateTime::from_naive_utc_and_offset(
            date.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }
    None
}

fn type_mismatch<T>(expected: &str, found: &Value) -> Result<T, DbError> {
    Err(DbError::decode(format!(
        "cannot read a {} value as {expected}",
        found.type_name()
    )))
}

/// Reads a [`Value`] into a Rust type, with the coercions SQLite requires.
pub trait FromValue: Sized {
    fn from_value(value: &Value) -> Result<Self, DbError>;
}

impl FromValue for Value {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        Ok(value.clone())
    }
}

impl FromValue for String {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Text(text) => Ok(text.clone()),
            Value::Timestamp(timestamp) => Ok(format_timestamp(timestamp)),
            Value::Json(json) => Ok(json.to_string()),
            other => type_mismatch("text", other),
        }
    }
}

impl FromValue for i64 {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Int(int) => Ok(*int),
            Value::Int32(int) => Ok(i64::from(*int)),
            Value::Bool(flag) => Ok(i64::from(*flag)),
            // SQLite has one numeric storage class; a REAL that is exactly integral is that integer.
            Value::Real(real)
                if real.fract() == 0.0 && *real >= i64::MIN as f64 && *real <= i64::MAX as f64 =>
            {
                Ok(*real as i64)
            }
            other => type_mismatch("integer", other),
        }
    }
}

impl FromValue for i32 {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        let int = i64::from_value(value)?;
        i32::try_from(int)
            .map_err(|_| DbError::decode(format!("integer {int} does not fit in an i32 column")))
    }
}

impl FromValue for f64 {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Real(real) => Ok(*real),
            Value::Int(int) => Ok(*int as f64),
            Value::Int32(int) => Ok(f64::from(*int)),
            other => type_mismatch("real", other),
        }
    }
}

impl FromValue for bool {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Bool(flag) => Ok(*flag),
            Value::Int(0) | Value::Int32(0) => Ok(false),
            Value::Int(_) | Value::Int32(_) => Ok(true),
            Value::Real(real) if *real == 0.0 => Ok(false),
            Value::Real(real) if *real == 1.0 => Ok(true),
            Value::Text(text) => match text.to_ascii_lowercase().as_str() {
                "t" | "true" | "1" | "y" | "yes" | "on" => Ok(true),
                "f" | "false" | "0" | "n" | "no" | "off" => Ok(false),
                _ => type_mismatch("bool", value),
            },
            other => type_mismatch("bool", other),
        }
    }
}

impl FromValue for DateTime<Utc> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Timestamp(timestamp) => Ok(*timestamp),
            Value::Text(text) => parse_timestamp(text)
                .ok_or_else(|| DbError::decode(format!("`{text}` is not an ISO-8601 timestamp"))),
            other => type_mismatch("timestamp", other),
        }
    }
}

impl FromValue for JsonValue {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Json(json) => Ok(json.clone()),
            Value::Text(text) => serde_json::from_str(text)
                .map_err(|error| DbError::decode(format!("`{text}` is not JSON: {error}"))),
            Value::Int(int) => Ok(JsonValue::from(*int)),
            Value::Int32(int) => Ok(JsonValue::from(*int)),
            Value::Real(real) => Ok(JsonValue::from(*real)),
            Value::Bool(flag) => Ok(JsonValue::from(*flag)),
            Value::Null => Ok(JsonValue::Null),
            other => type_mismatch("json", other),
        }
    }
}

impl FromValue for Vec<u8> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Bytes(bytes) => Ok(bytes.clone()),
            Value::Text(text) => Ok(text.as_bytes().to_vec()),
            other => type_mismatch("blob", other),
        }
    }
}

/// The JSON type of a value, for decode errors that must not echo a whole document.
fn json_kind(value: &JsonValue) -> &'static str {
    match value {
        JsonValue::Null => "null",
        JsonValue::Bool(_) => "boolean",
        JsonValue::Number(_) => "number",
        JsonValue::String(_) => "string",
        JsonValue::Array(_) => "array",
        JsonValue::Object(_) => "object",
    }
}

/// Reads a `TEXT` column ("JSON text") as a JSON array, for the `Vec<T>` decoders.
///
/// Arrays are stored as JSON text because SQLite has no array type; the dialect layer feeds the
/// same text to `json_each` for `= any($n)`. A value that is JSON but not an array is a decode
/// error that names what was found, never an empty vector.
fn json_array_items(value: &Value, target: &str) -> Result<Vec<JsonValue>, DbError> {
    match JsonValue::from_value(value)? {
        JsonValue::Array(items) => Ok(items),
        other => Err(DbError::decode(format!(
            "cannot read a JSON {} as an array of {target}",
            json_kind(&other)
        ))),
    }
}

/// Decodes a JSON array element as `T`, naming the index and the type found.
fn array_element_error(index: usize, item: &JsonValue, expected: &str) -> DbError {
    DbError::decode(format!(
        "array element {index} is a {}, not {expected}",
        json_kind(item)
    ))
}

impl FromValue for Vec<String> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        json_array_items(value, "strings")?
            .into_iter()
            .enumerate()
            .map(|(index, item)| match item {
                JsonValue::String(text) => Ok(text),
                other => Err(array_element_error(index, &other, "a string")),
            })
            .collect()
    }
}

impl FromValue for Vec<i64> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        json_array_items(value, "integers")?
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                item.as_i64()
                    .ok_or_else(|| array_element_error(index, &item, "an integer"))
            })
            .collect()
    }
}

impl FromValue for Vec<f64> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        json_array_items(value, "numbers")?
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                item.as_f64()
                    .ok_or_else(|| array_element_error(index, &item, "a number"))
            })
            .collect()
    }
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(value: &Value) -> Result<Self, DbError> {
        match value {
            Value::Null => Ok(None),
            other => T::from_value(other).map(Some),
        }
    }
}

/// Encodes a Rust value as a [`Value`] a driver can bind.
pub trait IntoValue {
    fn into_value(self) -> Value;
}

impl IntoValue for Value {
    fn into_value(self) -> Value {
        self
    }
}

impl IntoValue for &Value {
    fn into_value(self) -> Value {
        self.clone()
    }
}

impl IntoValue for String {
    fn into_value(self) -> Value {
        Value::Text(self)
    }
}

impl IntoValue for &str {
    fn into_value(self) -> Value {
        Value::Text(self.to_owned())
    }
}

impl IntoValue for &String {
    fn into_value(self) -> Value {
        Value::Text(self.clone())
    }
}

impl IntoValue for i64 {
    fn into_value(self) -> Value {
        Value::Int(self)
    }
}

impl IntoValue for i32 {
    fn into_value(self) -> Value {
        Value::Int(i64::from(self))
    }
}

impl IntoValue for u32 {
    fn into_value(self) -> Value {
        Value::Int(i64::from(self))
    }
}

impl IntoValue for usize {
    fn into_value(self) -> Value {
        Value::Int(self as i64)
    }
}

impl IntoValue for f64 {
    fn into_value(self) -> Value {
        Value::Real(self)
    }
}

impl IntoValue for f32 {
    fn into_value(self) -> Value {
        Value::Real(f64::from(self))
    }
}

impl IntoValue for bool {
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}

impl IntoValue for DateTime<Utc> {
    fn into_value(self) -> Value {
        Value::Timestamp(self)
    }
}

impl IntoValue for &DateTime<Utc> {
    fn into_value(self) -> Value {
        Value::Timestamp(*self)
    }
}

impl IntoValue for JsonValue {
    fn into_value(self) -> Value {
        Value::Json(self)
    }
}

impl IntoValue for &JsonValue {
    fn into_value(self) -> Value {
        Value::Json(self.clone())
    }
}

impl IntoValue for Vec<u8> {
    fn into_value(self) -> Value {
        Value::Bytes(self)
    }
}

impl IntoValue for &[u8] {
    fn into_value(self) -> Value {
        Value::Bytes(self.to_vec())
    }
}

/// Arrays bind as JSON text: SQLite has no array type, and the dialect layer's `json_each` reads
/// exactly this encoding for `= any($n)` / `unnest($n)`.
fn json_array(items: impl IntoIterator<Item = JsonValue>) -> Value {
    Value::Json(JsonValue::Array(items.into_iter().collect()))
}

impl IntoValue for Vec<String> {
    fn into_value(self) -> Value {
        json_array(self.into_iter().map(JsonValue::String))
    }
}

impl IntoValue for &[String] {
    fn into_value(self) -> Value {
        json_array(self.iter().cloned().map(JsonValue::String))
    }
}

impl IntoValue for Vec<i64> {
    fn into_value(self) -> Value {
        json_array(self.into_iter().map(JsonValue::from))
    }
}

impl IntoValue for &[i64] {
    fn into_value(self) -> Value {
        json_array(self.iter().copied().map(JsonValue::from))
    }
}

impl IntoValue for Vec<f64> {
    fn into_value(self) -> Value {
        json_array(self.into_iter().map(JsonValue::from))
    }
}

impl IntoValue for &[f64] {
    fn into_value(self) -> Value {
        json_array(self.iter().copied().map(JsonValue::from))
    }
}

impl<T: IntoValue> IntoValue for Option<T> {
    fn into_value(self) -> Value {
        match self {
            Some(value) => value.into_value(),
            None => Value::Null,
        }
    }
}

/// One bound statement parameter: anything a call site may write as `&[&a, &b]`.
///
/// The SQLite and D1 drivers both bind [`Self::to_value`], so a statement has one signature on both:
/// `client.query(sql, &[&project_id])`.
///
/// It is implemented for the types the call sites pass: `&str`, `String`, the integer and float
/// types, `bool`, `DateTime<Utc>`, `NaiveDate`, `serde_json::Value`, `Vec<u8>`, the array types
/// (`Vec<String>`, `&[i64]`, …), `Value` and `Option<T>` of each. Reference impls are provided too,
/// because a call site writes `&x`: the array element is `&&str` when `x: &str`. A boxed
/// `Box<dyn Param>` works, which is how a builder collects heterogeneous parameters.
pub trait Param: Send + Sync {
    /// The neutral encoding the SQLite and D1 drivers bind.
    fn to_value(&self) -> Value;
}

macro_rules! value_param {
    ($ty:ty, $to_value:expr) => {
        impl Param for $ty {
            fn to_value(&self) -> Value {
                let convert: fn(&$ty) -> Value = $to_value;
                convert(self)
            }
        }

        impl Param for &$ty {
            fn to_value(&self) -> Value {
                <$ty as Param>::to_value(*self)
            }
        }
    };
}

value_param!(String, |value| Value::Text(value.clone()));
value_param!(&str, |value| Value::Text((*value).to_owned()));
value_param!(i64, |value| Value::Int(*value));
value_param!(i32, |value| Value::Int(i64::from(*value)));
value_param!(u32, |value| Value::Int(i64::from(*value)));
value_param!(f64, |value| Value::Real(*value));
value_param!(bool, |value| Value::Bool(*value));
value_param!(DateTime<Utc>, |value| Value::Timestamp(*value));
value_param!(NaiveDate, |value| Value::Text(value.to_string()));
value_param!(JsonValue, |value| Value::Json(value.clone()));
value_param!(Vec<u8>, |value| Value::Bytes(value.clone()));
value_param!(Vec<i32>, |value| json_array(
    value.iter().map(|item| JsonValue::from(*item))
));
value_param!(Vec<&str>, |value| json_array(
    value
        .iter()
        .map(|item| JsonValue::String((*item).to_owned()))
));
value_param!(Vec<String>, |value| json_array(
    value.iter().cloned().map(JsonValue::String)
));
value_param!(Vec<i64>, |value| json_array(
    value.iter().copied().map(JsonValue::from)
));
value_param!(Vec<f64>, |value| json_array(
    value.iter().copied().map(JsonValue::from)
));
value_param!(&[u8], |value| Value::Bytes((*value).to_vec()));
value_param!(&[&str], |value| json_array(
    value
        .iter()
        .map(|item| JsonValue::String((*item).to_owned()))
));
value_param!(&[String], |value| json_array(
    value.iter().cloned().map(JsonValue::String)
));
value_param!(&[i64], |value| json_array(
    value.iter().copied().map(JsonValue::from)
));
value_param!(&[f64], |value| json_array(
    value.iter().copied().map(JsonValue::from)
));

impl<T: Param> Param for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(value) => value.to_value(),
            None => Value::Null,
        }
    }
}

impl<T: Param> Param for &Option<T> {
    fn to_value(&self) -> Value {
        <Option<T> as Param>::to_value(*self)
    }
}

impl Param for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl Param for &Value {
    fn to_value(&self) -> Value {
        (*self).clone()
    }
}

/// A builder that collected heterogeneous parameters can pass each boxed parameter on unchanged.
impl Param for Box<dyn Param> {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

/// One row of a result set: shared column names and one [`Value`] per column, in order.
#[derive(Clone, Debug)]
pub struct Row {
    columns: Arc<[String]>,
    values: Vec<Value>,
}

impl Row {
    /// A row whose column names are owned by this row.
    pub fn new(columns: Vec<String>, values: Vec<Value>) -> Self {
        Self {
            columns: columns.into(),
            values,
        }
    }

    /// A row that shares its column names with the rest of the result set. Drivers use this; the
    /// names are usually the same for every row of a query.
    pub fn from_shared(columns: Arc<[String]>, values: Vec<Value>) -> Self {
        Self { columns, values }
    }

    /// The column names, in result order.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// The values, in result order.
    pub fn values(&self) -> &[Value] {
        &self.values
    }

    /// Consumes the row, returning its values.
    pub fn into_values(self) -> Vec<Value> {
        self.values
    }

    /// The number of columns.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the row has no columns (it never does from a real query).
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The position of `name`, if the row has it.
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|column| column == name)
    }

    /// Reads a column as `T`, by name or by position, like `row.get` on a `Row`:
    /// `row.get::<_, String>("id")` keeps working, and so does `row.get("id")` with the type
    /// inferred from the binding.
    ///
    /// Panics when the column is missing or has an incompatible type: a query that decodes into the
    /// wrong shape is a bug in the query, not a recoverable condition. Use [`Self::try_get`] when
    /// the column is genuinely optional or dynamic.
    pub fn get<I, T>(&self, index: I) -> T
    where
        I: RowIndex + fmt::Display,
        T: FromValue,
    {
        match self.try_get(index) {
            Ok(value) => value,
            Err(error) => panic!("error retrieving column: {error}"),
        }
    }

    /// Fallible [`Self::get`].
    pub fn try_get<I, T>(&self, index: I) -> Result<T, DbError>
    where
        I: RowIndex + fmt::Display,
        T: FromValue,
    {
        let position = index.index(self)?;
        T::from_value(&self.values[position])
    }

    /// Reads column `index` as `T`; panics like [`Self::get`].
    pub fn get_index<T: FromValue>(&self, index: usize) -> T {
        match self.try_get_index(index) {
            Ok(value) => value,
            Err(error) => panic!("error retrieving column {index}: {error}"),
        }
    }

    /// Fallible [`Self::get_index`].
    pub fn try_get_index<T: FromValue>(&self, index: usize) -> Result<T, DbError> {
        let value = self.values.get(index).ok_or_else(|| {
            DbError::decode(format!(
                "column index {index} is out of range ({} columns)",
                self.values.len()
            ))
        })?;
        T::from_value(value)
    }
}

/// A column reference: a name (`"id"`), its own `String`, or a position.
///
/// [`Row::get`] takes this instead of a bare `&str` so a query can address a column either way, as
/// `Row` does.
pub trait RowIndex {
    /// The column's position in `row`.
    fn index(self, row: &Row) -> Result<usize, DbError>;
}

impl RowIndex for usize {
    fn index(self, row: &Row) -> Result<usize, DbError> {
        if self < row.len() {
            Ok(self)
        } else {
            Err(DbError::decode(format!(
                "column index {self} is out of range ({} columns)",
                row.len()
            )))
        }
    }
}

impl RowIndex for &str {
    fn index(self, row: &Row) -> Result<usize, DbError> {
        row.column_index(self).ok_or_else(|| {
            DbError::decode(format!(
                "column `{self}` does not exist (columns: {})",
                row.columns().join(", ")
            ))
        })
    }
}

impl RowIndex for &String {
    fn index(self, row: &Row) -> Result<usize, DbError> {
        RowIndex::index(self.as_str(), row)
    }
}

impl RowIndex for String {
    fn index(self, row: &Row) -> Result<usize, DbError> {
        RowIndex::index(self.as_str(), row)
    }
}

/// The broad category of a [`DbError`], mapped from the driver's error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbErrorKind {
    /// Any other driver failure: bad SQL, a closed connection, an I/O error.
    Backend,
    /// A unique or primary-key constraint (SQLSTATE `23505`).
    UniqueViolation,
    /// A foreign-key constraint (SQLSTATE `23503`).
    ForeignKeyViolation,
    /// A `NOT NULL` constraint (SQLSTATE `23502`).
    NotNullViolation,
    /// A `CHECK` constraint (SQLSTATE `23514`).
    CheckViolation,
    /// `query_one` found no row.
    RowNotFound,
    /// `query_one`/`query_opt` found more than one row.
    TooManyRows,
    /// The SQL uses something the SQLite dialect cannot express: port the statement, do not retry.
    Unsupported,
    /// A Rust value cannot be represented in the database.
    Encode,
    /// A database value cannot be decoded into the requested Rust type.
    Decode,
    /// Every pooled connection stayed busy for the whole wait.
    PoolTimeout,
    /// The transaction was already committed, rolled back, or poisoned by a panic.
    TransactionClosed,
}

/// A database error, carrying the Postgres-style SQLSTATE the call sites already branch on.
///
/// SQLite reports extended result codes (`SQLITE_CONSTRAINT_UNIQUE` and friends); this type maps them
/// to the SQLSTATE strings the ported code checks, so `error.code() == Some("23505")` and
/// `error.is_unique_violation()` keep working without a `DbError`.
#[derive(Clone, Debug)]
pub struct DbError {
    kind: DbErrorKind,
    message: String,
    code: Option<&'static str>,
    constraint: Option<String>,
}

impl DbError {
    /// The same error with the failing statement appended: "error serializing parameter 4" alone
    /// names neither the table nor the column, and a batch can hold dozens of statements.
    pub fn with_sql(mut self, sql: &str) -> Self {
        let first = sql.split('\n').next().unwrap_or(sql).trim();
        let short: String = first.chars().take(220).collect();
        self.message = format!("{} [{}]", self.message, short);
        self
    }

    /// A plain backend failure.
    pub fn backend(message: impl Into<String>) -> Self {
        Self {
            kind: DbErrorKind::Backend,
            message: message.into(),
            code: None,
            constraint: None,
        }
    }

    /// A construct the SQLite dialect refuses. The message names the construct and quotes the SQL.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            kind: DbErrorKind::Unsupported,
            message: message.into(),
            code: None,
            constraint: None,
        }
    }

    /// A Rust value that cannot be encoded for the database.
    pub fn encode(message: impl Into<String>) -> Self {
        Self {
            kind: DbErrorKind::Encode,
            message: message.into(),
            code: None,
            constraint: None,
        }
    }

    /// A database value that cannot be decoded into the requested type.
    pub fn decode(message: impl Into<String>) -> Self {
        Self {
            kind: DbErrorKind::Decode,
            message: message.into(),
            code: None,
            constraint: None,
        }
    }

    /// `query_one` matched no row.
    pub fn row_not_found() -> Self {
        Self {
            kind: DbErrorKind::RowNotFound,
            message: "query returned no rows".to_owned(),
            code: None,
            constraint: None,
        }
    }

    /// `query_one`/`query_opt` matched more than one row.
    pub fn too_many_rows(found: usize) -> Self {
        Self {
            kind: DbErrorKind::TooManyRows,
            message: format!("query returned {found} rows, expected at most one"),
            code: None,
            constraint: None,
        }
    }

    /// The pool had no free connection before the wait expired.
    pub fn pool_timeout() -> Self {
        Self {
            kind: DbErrorKind::PoolTimeout,
            message: "timed out waiting for a free SQLite connection".to_owned(),
            code: None,
            constraint: None,
        }
    }

    /// The transaction was already finished.
    pub fn transaction_closed() -> Self {
        Self {
            kind: DbErrorKind::TransactionClosed,
            message: "the transaction is already committed, rolled back or closed".to_owned(),
            code: None,
            constraint: None,
        }
    }

    /// Builds an error from a SQLite failure: the extended result code decides the SQLSTATE, and the
    /// message supplies the constraint name when SQLite included one.
    pub fn sqlite(extended_code: i32, message: impl Into<String>) -> Self {
        let message = message.into();
        let (kind, code) = match extended_code {
            // SQLITE_CONSTRAINT_UNIQUE, SQLITE_CONSTRAINT_PRIMARYKEY
            2067 | 1555 => (DbErrorKind::UniqueViolation, Some("23505")),
            // SQLITE_CONSTRAINT_FOREIGNKEY
            787 => (DbErrorKind::ForeignKeyViolation, Some("23503")),
            // SQLITE_CONSTRAINT_NOTNULL
            1299 => (DbErrorKind::NotNullViolation, Some("23502")),
            // SQLITE_CONSTRAINT_CHECK
            275 => (DbErrorKind::CheckViolation, Some("23514")),
            _ => (DbErrorKind::Backend, None),
        };
        Self {
            kind,
            constraint: constraint_name(&message),
            message,
            code,
        }
    }

    /// Builds an error from a driver message alone. D1 reports SQLite's text, not its extended codes.
    pub fn sqlite_message(message: impl Into<String>) -> Self {
        let message = message.into();
        let (kind, code) = if message.contains("UNIQUE constraint failed") {
            (DbErrorKind::UniqueViolation, Some("23505"))
        } else if message.contains("FOREIGN KEY constraint failed") {
            (DbErrorKind::ForeignKeyViolation, Some("23503"))
        } else if message.contains("NOT NULL constraint failed") {
            (DbErrorKind::NotNullViolation, Some("23502"))
        } else if message.contains("CHECK constraint failed") {
            (DbErrorKind::CheckViolation, Some("23514"))
        } else {
            (DbErrorKind::Backend, None)
        };
        Self {
            kind,
            constraint: constraint_name(&message),
            message,
            code,
        }
    }

    /// The category of the failure.
    pub fn kind(&self) -> DbErrorKind {
        self.kind
    }

    /// The Postgres-style SQLSTATE, when there is one (`23505`, `23503`, `23502`, `23514`).
    pub fn code(&self) -> Option<&str> {
        self.code
    }

    /// The constraint SQLite blamed, when it said which (`users_email_unique`, `users.email`).
    pub fn constraint(&self) -> Option<&str> {
        self.constraint.as_deref()
    }

    /// Whether this is a unique or primary-key violation.
    pub fn is_unique_violation(&self) -> bool {
        self.kind == DbErrorKind::UniqueViolation
    }

    /// Whether this is a foreign-key violation.
    pub fn is_foreign_key_violation(&self) -> bool {
        self.kind == DbErrorKind::ForeignKeyViolation
    }

    /// Whether this is a `NOT NULL` violation.
    pub fn is_not_null_violation(&self) -> bool {
        self.kind == DbErrorKind::NotNullViolation
    }

    /// Whether this is a `CHECK` violation.
    pub fn is_check_violation(&self) -> bool {
        self.kind == DbErrorKind::CheckViolation
    }

    /// Whether any constraint was violated.
    pub fn is_constraint_violation(&self) -> bool {
        self.code.is_some()
    }

    /// Whether the SQL was refused by the dialect layer (port the statement; retrying cannot help).
    pub fn is_unsupported(&self) -> bool {
        self.kind == DbErrorKind::Unsupported
    }

    /// Whether `query_one`/`query_opt` matched an unexpected number of rows.
    pub fn is_row_count_mismatch(&self) -> bool {
        matches!(
            self.kind,
            DbErrorKind::RowNotFound | DbErrorKind::TooManyRows
        )
    }

    /// The raw driver message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// `UNIQUE constraint failed: users.email` → `Some("users.email")`.
fn constraint_name(message: &str) -> Option<String> {
    let (_, tail) = message.split_once("constraint failed: ")?;
    let name = tail.split(&[',', ':', '('][..]).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

impl fmt::Display for DbError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            DbErrorKind::Unsupported => write!(formatter, "unsupported SQL: {}", self.message),
            DbErrorKind::RowNotFound => {
                write!(formatter, "no rows returned by a query that expected one")
            }
            DbErrorKind::Decode => write!(formatter, "cannot decode column: {}", self.message),
            DbErrorKind::Encode => write!(formatter, "cannot encode parameter: {}", self.message),
            _ => write!(formatter, "database error: {}", self.message),
        }
    }
}

impl std::error::Error for DbError {}

/// One statement of a [`Executor::batch`], with its bound parameters.
#[derive(Clone, Debug)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Value>,
}

impl Statement {
    /// A statement and its parameters.
    pub fn new(sql: impl Into<String>, params: impl IntoIterator<Item = Value>) -> Self {
        Self {
            sql: sql.into(),
            params: params.into_iter().collect(),
        }
    }

    /// A statement without parameters.
    pub fn sql(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            params: Vec::new(),
        }
    }
}

/// A boxed future: the trait must stay object-safe, so every method returns this instead of an
/// `impl Future`.
///
/// The future is `Send` on every target because axum handlers require it. A native driver satisfies
/// it directly (the rusqlite driver runs on blocking threads); the D1 driver's JavaScript promises
/// are `!Send` in `wasm-bindgen`'s types, so it asserts the single-threaded Worker with
/// `worker::send::SendFuture`.
pub type DbFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, DbError>> + Send + 'a>>;

/// Anything a ported query runs on: a client, a transaction, or `&dyn Executor`.
///
/// `batch` is atomic on both backends. `query_one` and `query_opt` are provided here so every
/// backend shares one row-count policy: exactly one row, at most one row, and a typed error
/// otherwise (no panic, no silent truncation).
///
/// Parameters are `&[&b]` where `b: [Param]`, so a call site keeps writing `"… where id = $1", &[&id]`
/// on both backends and `$n` placeholders stay as written. SQL text is never rewritten here.
pub trait Executor: Send + Sync {
    /// Runs `sql` and returns every row.
    fn query<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, Vec<Row>>;

    /// Runs `sql` and returns the number of affected rows.
    fn execute<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, u64>;

    /// Runs every statement in `sql` (no parameters), in order.
    fn batch_execute<'a>(&'a self, sql: &'a str) -> DbFuture<'a, ()>;

    /// Runs every statement atomically and returns the affected row count of each, in order.
    fn batch<'a>(&'a self, statements: &'a [Statement]) -> DbFuture<'a, Vec<u64>>;

    /// Exactly one row: [`DbError::row_not_found`] for none, [`DbError::too_many_rows`] for several.
    fn query_one<'a>(&'a self, sql: &'a str, params: &'a [&'a dyn Param]) -> DbFuture<'a, Row> {
        Box::pin(async move {
            match self.query_opt(sql, params).await? {
                Some(row) => Ok(row),
                None => Err(DbError::row_not_found()),
            }
        })
    }

    /// At most one row; an error when the statement returns several.
    fn query_opt<'a>(
        &'a self,
        sql: &'a str,
        params: &'a [&'a dyn Param],
    ) -> DbFuture<'a, Option<Row>> {
        Box::pin(async move {
            let mut rows = self.query(sql, params).await?;
            match rows.len() {
                0 => Ok(None),
                1 => Ok(rows.pop()),
                found => Err(DbError::too_many_rows(found)),
            }
        })
    }
}

#[cfg(target_arch = "wasm32")]
pub mod d1;
pub mod dialect;
#[cfg(not(target_arch = "wasm32"))]
pub mod sqlite;
