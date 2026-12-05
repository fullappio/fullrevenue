//! A small Parquet writer for data exports (`toParquet` in `services/exports/files.ts`, which uses
//! `hyparquet-writer`). Pure Rust with no dependency, so it builds for the Worker within its size
//! budget; the full `parquet` crate is only a test dependency, used to read the files back.
//!
//! What it writes, for the export catalog's six column types:
//! - one row group per file (an export file holds at most 10,000 rows), one data page (v1) per
//!   column, PLAIN values, RLE/bit-packed definition levels, every column `OPTIONAL`;
//! - `string` as `BYTE_ARRAY` + `STRING`, `json` as `BYTE_ARRAY` + `JSON`, `bool` as `BOOLEAN`,
//!   `int` as `INT64`, `float` as `DOUBLE`, `timestamp` as `INT64` + `TIMESTAMP(MILLIS, UTC)`;
//! - no compression (the TypeScript uses Snappy; every reader takes `UNCOMPRESSED`), no statistics,
//!   and a `writer` key in the file metadata like the TypeScript's.
//!
//! The file layout and the Thrift compact encoding follow the Apache Parquet format specification
//! (`parquet-format`'s `parquet.thrift`).

use fr_db::data_exports::{ColumnType, ExportRow, ExportValue};

const MAGIC: &[u8; 4] = b"PAR1";
/// `created_by` and the `writer` metadata value.
const CREATED_BY: &str = "FullRevenue data export";

// Thrift compact protocol type ids.
const T_BOOL_TRUE: u8 = 1;
const T_BOOL_FALSE: u8 = 2;
const T_I32: u8 = 5;
const T_I64: u8 = 6;
const T_BINARY: u8 = 8;
const T_LIST: u8 = 9;
const T_STRUCT: u8 = 12;

// `parquet.thrift` enums.
const TYPE_BOOLEAN: i32 = 0;
const TYPE_INT64: i32 = 2;
const TYPE_DOUBLE: i32 = 5;
const TYPE_BYTE_ARRAY: i32 = 6;
const REPETITION_OPTIONAL: i32 = 1;
const CONVERTED_UTF8: i32 = 0;
const CONVERTED_TIMESTAMP_MILLIS: i32 = 9;
const CONVERTED_JSON: i32 = 19;
const ENCODING_PLAIN: i32 = 0;
const ENCODING_RLE: i32 = 3;
const CODEC_UNCOMPRESSED: i32 = 0;
const PAGE_DATA: i32 = 0;

/// A Thrift compact-protocol writer: just what the Parquet metadata needs.
struct Thrift {
    out: Vec<u8>,
    last: Vec<i16>,
}

impl Thrift {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            last: vec![0],
        }
    }

    fn varint(&mut self, mut value: u64) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.out.push(byte);
                return;
            }
            self.out.push(byte | 0x80);
        }
    }

    fn zigzag(&mut self, value: i64) {
        self.varint(((value << 1) ^ (value >> 63)) as u64);
    }

    fn field(&mut self, id: i16, kind: u8) {
        let last = self.last.last_mut().expect("a struct is open");
        let delta = id - *last;
        *last = id;
        if (1..=15).contains(&delta) {
            self.out.push(((delta as u8) << 4) | kind);
        } else {
            self.out.push(kind);
            self.zigzag(i64::from(id));
        }
    }

    fn i32(&mut self, id: i16, value: i32) {
        self.field(id, T_I32);
        self.zigzag(i64::from(value));
    }

    fn i64(&mut self, id: i16, value: i64) {
        self.field(id, T_I64);
        self.zigzag(value);
    }

    fn bool(&mut self, id: i16, value: bool) {
        self.field(id, if value { T_BOOL_TRUE } else { T_BOOL_FALSE });
    }

    fn bytes(&mut self, value: &[u8]) {
        self.varint(value.len() as u64);
        self.out.extend_from_slice(value);
    }

    fn string(&mut self, id: i16, value: &str) {
        self.field(id, T_BINARY);
        self.bytes(value.as_bytes());
    }

    fn list_header(&mut self, id: i16, kind: u8, size: usize) {
        self.field(id, T_LIST);
        if size < 15 {
            self.out.push(((size as u8) << 4) | kind);
        } else {
            self.out.push(0xf0 | kind);
            self.varint(size as u64);
        }
    }

    /// Opens a struct field (`id`), or a struct element of a list (`None`).
    fn begin(&mut self, id: Option<i16>) {
        if let Some(id) = id {
            self.field(id, T_STRUCT);
        }
        self.last.push(0);
    }

    fn end(&mut self) {
        self.out.push(0);
        self.last.pop();
    }
}

fn physical(kind: ColumnType) -> i32 {
    match kind {
        ColumnType::Bool => TYPE_BOOLEAN,
        ColumnType::Int | ColumnType::Timestamp => TYPE_INT64,
        ColumnType::Float => TYPE_DOUBLE,
        ColumnType::String | ColumnType::Json => TYPE_BYTE_ARRAY,
    }
}

/// The value as the column's type stores it (`toParquet`'s coercions), or `None` for null.
enum Cell<'a> {
    Bool(bool),
    Int(i64),
    Float(f64),
    Bytes(std::borrow::Cow<'a, str>),
}

/// `String(v)` for a value written to a text column.
fn as_text(value: &ExportValue) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    Some(match value {
        ExportValue::Null => return None,
        ExportValue::Text(text) | ExportValue::Json(text) => Cow::Borrowed(text.as_str()),
        ExportValue::Bool(value) => Cow::Owned(value.to_string()),
        ExportValue::Int(value) => Cow::Owned(value.to_string()),
        ExportValue::Float(value) => Cow::Owned(value.to_string()),
        ExportValue::Timestamp(at) => {
            Cow::Owned(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        }
    })
}

fn cell(kind: ColumnType, value: &ExportValue) -> Option<Cell<'_>> {
    let text = as_text;
    match (kind, value) {
        (_, ExportValue::Null) => None,
        (ColumnType::Bool, ExportValue::Bool(value)) => Some(Cell::Bool(*value)),
        (ColumnType::Bool, other) => text(other).map(|text| Cell::Bool(!text.is_empty())),
        (ColumnType::Int, ExportValue::Int(value)) => Some(Cell::Int(*value)),
        (ColumnType::Int, ExportValue::Float(value)) => Some(Cell::Int(value.trunc() as i64)),
        (ColumnType::Int, other) => text(other)
            .and_then(|text| text.trim().parse::<f64>().ok())
            .map(|value| Cell::Int(value.trunc() as i64)),
        (ColumnType::Float, ExportValue::Float(value)) => Some(Cell::Float(*value)),
        (ColumnType::Float, ExportValue::Int(value)) => Some(Cell::Float(*value as f64)),
        (ColumnType::Float, other) => text(other)
            .and_then(|text| text.trim().parse::<f64>().ok())
            .map(Cell::Float),
        (ColumnType::Timestamp, ExportValue::Timestamp(at)) => {
            Some(Cell::Int(at.timestamp_millis()))
        }
        (ColumnType::Timestamp, other) => text(other)
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(&text).ok())
            .map(|at| Cell::Int(at.timestamp_millis())),
        (ColumnType::String | ColumnType::Json, other) => text(other).map(Cell::Bytes),
    }
}

/// Definition levels (0 null, 1 present) as one bit-packed run of the RLE/bit-packed hybrid,
/// prefixed with its length (data page v1).
fn definition_levels(present: &[bool]) -> Vec<u8> {
    let groups = present.len().div_ceil(8);
    let mut run = Thrift::new();
    run.varint(((groups as u64) << 1) | 1);
    let mut body = run.out;
    for group in present.chunks(8) {
        let mut byte = 0u8;
        for (bit, set) in group.iter().enumerate() {
            if *set {
                byte |= 1 << bit;
            }
        }
        body.push(byte);
    }
    let mut out = (body.len() as u32).to_le_bytes().to_vec();
    out.extend(body);
    out
}

/// One column chunk: the page header and the page, plus what the metadata needs.
struct ColumnChunk {
    bytes: Vec<u8>,
}

fn column_chunk(name: &str, kind: ColumnType, rows: &[ExportRow]) -> ColumnChunk {
    let mut present = Vec::with_capacity(rows.len());
    let mut values = Vec::new();
    let mut bools: Vec<bool> = Vec::new();
    for row in rows {
        let value = row.values.get(name).unwrap_or(&ExportValue::Null);
        match cell(kind, value) {
            None => present.push(false),
            Some(cell) => {
                present.push(true);
                match cell {
                    Cell::Bool(value) => bools.push(value),
                    Cell::Int(value) => values.extend_from_slice(&value.to_le_bytes()),
                    Cell::Float(value) => values.extend_from_slice(&value.to_le_bytes()),
                    Cell::Bytes(text) => {
                        values.extend_from_slice(&(text.len() as u32).to_le_bytes());
                        values.extend_from_slice(text.as_bytes());
                    }
                }
            }
        }
    }
    if kind == ColumnType::Bool {
        // PLAIN booleans are bit-packed, least significant bit first.
        for group in bools.chunks(8) {
            let mut byte = 0u8;
            for (bit, set) in group.iter().enumerate() {
                if *set {
                    byte |= 1 << bit;
                }
            }
            values.push(byte);
        }
    }
    let mut page = definition_levels(&present);
    page.extend(values);

    let mut header = Thrift::new();
    header.i32(1, PAGE_DATA);
    header.i32(2, page.len() as i32);
    header.i32(3, page.len() as i32);
    header.begin(Some(5));
    header.i32(1, rows.len() as i32);
    header.i32(2, ENCODING_PLAIN);
    header.i32(3, ENCODING_RLE);
    header.i32(4, ENCODING_RLE);
    header.end();
    header.out.push(0);
    let mut bytes = header.out;
    bytes.extend(page);
    ColumnChunk { bytes }
}

/// `toParquet`: the rows as one Parquet file with the given columns, in order.
pub(crate) fn to_parquet(columns: &[(&'static str, ColumnType)], rows: &[ExportRow]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    // (offset, size) of each column chunk, in column order.
    let mut chunks = Vec::with_capacity(columns.len());
    if !rows.is_empty() {
        for (name, kind) in columns {
            let chunk = column_chunk(name, *kind, rows);
            chunks.push((out.len() as i64, chunk.bytes.len() as i64));
            out.extend(chunk.bytes);
        }
    }

    let mut meta = Thrift::new();
    meta.i32(1, 1);
    // The schema: a root group, then one leaf per column.
    meta.list_header(2, T_STRUCT, columns.len() + 1);
    meta.begin(None);
    meta.string(4, "root");
    meta.i32(5, columns.len() as i32);
    meta.end();
    for (name, kind) in columns {
        meta.begin(None);
        meta.i32(1, physical(*kind));
        meta.i32(3, REPETITION_OPTIONAL);
        meta.string(4, name);
        let converted = match kind {
            ColumnType::String => Some(CONVERTED_UTF8),
            ColumnType::Json => Some(CONVERTED_JSON),
            ColumnType::Timestamp => Some(CONVERTED_TIMESTAMP_MILLIS),
            _ => None,
        };
        if let Some(converted) = converted {
            meta.i32(6, converted);
        }
        // LogicalType (field 10), a union.
        match kind {
            ColumnType::String => {
                meta.begin(Some(10));
                meta.begin(Some(1));
                meta.end();
                meta.end();
            }
            ColumnType::Json => {
                meta.begin(Some(10));
                meta.begin(Some(12));
                meta.end();
                meta.end();
            }
            ColumnType::Timestamp => {
                meta.begin(Some(10));
                meta.begin(Some(8));
                meta.bool(1, true);
                meta.begin(Some(2));
                meta.begin(Some(1));
                meta.end();
                meta.end();
                meta.end();
                meta.end();
            }
            _ => {}
        }
        meta.end();
    }
    meta.i64(3, rows.len() as i64);
    if rows.is_empty() {
        meta.list_header(4, T_STRUCT, 0);
    } else {
        meta.list_header(4, T_STRUCT, 1);
        meta.begin(None);
        meta.list_header(1, T_STRUCT, columns.len());
        let mut total = 0i64;
        for ((name, kind), (offset, size)) in columns.iter().zip(&chunks) {
            total += size;
            meta.begin(None);
            meta.i64(2, *offset);
            meta.begin(Some(3));
            meta.i32(1, physical(*kind));
            meta.list_header(2, T_I32, 2);
            meta.zigzag(i64::from(ENCODING_PLAIN));
            meta.zigzag(i64::from(ENCODING_RLE));
            meta.list_header(3, T_BINARY, 1);
            meta.bytes(name.as_bytes());
            meta.i32(4, CODEC_UNCOMPRESSED);
            meta.i64(5, rows.len() as i64);
            meta.i64(6, *size);
            meta.i64(7, *size);
            meta.i64(9, *offset);
            meta.end();
            meta.end();
        }
        meta.i64(2, total);
        meta.i64(3, rows.len() as i64);
        meta.end();
    }
    meta.list_header(5, T_STRUCT, 1);
    meta.begin(None);
    meta.string(1, "writer");
    meta.string(2, CREATED_BY);
    meta.end();
    meta.string(6, CREATED_BY);
    meta.out.push(0);

    let footer = meta.out;
    out.extend_from_slice(&footer);
    out.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    out.extend_from_slice(MAGIC);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;

    fn columns() -> Vec<(&'static str, ColumnType)> {
        vec![
            ("id", ColumnType::String),
            ("is_sandbox", ColumnType::Bool),
            ("renewal_number", ColumnType::Int),
            ("price_in_usd", ColumnType::Float),
            ("start_time", ColumnType::Timestamp),
            ("entitlement_identifiers", ColumnType::Json),
        ]
    }

    fn row(index: usize) -> ExportRow {
        let mut row = ExportRow::new();
        let at = DateTime::<Utc>::from_timestamp_millis(1_788_264_000_123 + index as i64).unwrap();
        row.set("id", ExportValue::Text(format!("tx_{index}, \"é\"")));
        row.set(
            "is_sandbox",
            if index.is_multiple_of(3) {
                ExportValue::Null
            } else {
                ExportValue::Bool(index.is_multiple_of(2))
            },
        );
        row.set("renewal_number", ExportValue::Int(index as i64 - 5));
        row.set(
            "price_in_usd",
            if index.is_multiple_of(4) {
                ExportValue::Null
            } else {
                ExportValue::Float(index as f64 * 1.25)
            },
        );
        row.set("start_time", ExportValue::Timestamp(at));
        row.set(
            "entitlement_identifiers",
            ExportValue::Json(format!("[\"pro_{index}\"]")),
        );
        row
    }

    fn read(
        bytes: Vec<u8>,
    ) -> (
        SerializedFileReader<axum::body::Bytes>,
        Vec<parquet::record::Row>,
    ) {
        let reader =
            SerializedFileReader::new(axum::body::Bytes::from(bytes)).expect("a Parquet file");
        let rows = reader
            .get_row_iter(None)
            .expect("rows")
            .map(|row| row.expect("a row"))
            .collect();
        (reader, rows)
    }

    #[test]
    fn a_reader_gets_back_every_value_type_and_null() {
        let rows: Vec<ExportRow> = (0..1_234).map(row).collect();
        let (reader, read_rows) = read(to_parquet(&columns(), &rows));
        let meta = reader.metadata().file_metadata();
        assert_eq!(meta.num_rows(), 1_234);
        assert_eq!(meta.created_by(), Some(CREATED_BY));
        let writer = meta
            .key_value_metadata()
            .and_then(|pairs| pairs.iter().find(|pair| pair.key == "writer"))
            .and_then(|pair| pair.value.clone());
        assert_eq!(writer.as_deref(), Some(CREATED_BY));
        let schema = meta.schema_descr();
        assert_eq!(schema.num_columns(), 6);
        assert_eq!(
            schema.column(4).logical_type(),
            Some(parquet::basic::LogicalType::Timestamp {
                is_adjusted_to_u_t_c: true,
                unit: parquet::basic::TimeUnit::MILLIS(Default::default()),
            })
        );
        assert_eq!(
            schema.column(5).logical_type(),
            Some(parquet::basic::LogicalType::Json)
        );
        assert_eq!(read_rows.len(), 1_234);
        for (index, read_row) in read_rows.iter().enumerate() {
            let fields: Vec<(&String, &Field)> = read_row.get_column_iter().collect();
            assert_eq!(fields[0].1, &Field::Str(format!("tx_{index}, \"é\"")));
            let sandbox = if index.is_multiple_of(3) {
                Field::Null
            } else {
                Field::Bool(index.is_multiple_of(2))
            };
            assert_eq!(fields[1].1, &sandbox, "row {index}");
            assert_eq!(fields[2].1, &Field::Long(index as i64 - 5));
            let price = if index.is_multiple_of(4) {
                Field::Null
            } else {
                Field::Double(index as f64 * 1.25)
            };
            assert_eq!(fields[3].1, &price);
            assert_eq!(
                fields[4].1,
                &Field::TimestampMillis(1_788_264_000_123 + index as i64)
            );
            assert_eq!(fields[5].1, &Field::Str(format!("[\"pro_{index}\"]")));
        }
    }

    #[test]
    fn an_empty_table_is_a_valid_file_with_its_columns() {
        let (reader, rows) = read(to_parquet(&columns(), &[]));
        assert_eq!(reader.metadata().file_metadata().num_rows(), 0);
        assert_eq!(reader.metadata().num_row_groups(), 0);
        assert_eq!(
            reader
                .metadata()
                .file_metadata()
                .schema_descr()
                .num_columns(),
            6
        );
        assert!(rows.is_empty());
    }

    #[test]
    fn values_of_another_type_are_coerced_like_the_typescript() {
        let mut odd = ExportRow::new();
        odd.set("renewal_number", ExportValue::Float(3.9));
        odd.set("price_in_usd", ExportValue::Int(7));
        odd.set("id", ExportValue::Int(42));
        let (_, rows) = read(to_parquet(&columns(), &[odd]));
        let fields: Vec<&Field> = rows[0].get_column_iter().map(|(_, field)| field).collect();
        assert_eq!(fields[0], &Field::Str("42".to_owned()));
        assert_eq!(fields[2], &Field::Long(3));
        assert_eq!(fields[3], &Field::Double(7.0));
        assert_eq!(fields[4], &Field::Null);
    }
}
