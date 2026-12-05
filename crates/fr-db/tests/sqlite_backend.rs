//! The SQLite backend and the shared DB API, end to end: every value type, the dialect rewrites and
//! its refusals, the constraint error codes, transactions (including the D1 mode that refuses them)
//! and concurrent readers.
//!
//! In-memory databases are used unless the test needs a second OS connection; the concurrency test
//! uses a temporary file because an in-memory cache is shared and serialised on purpose.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use fr_db::db::dialect::{self, NOW_SQL};
use fr_db::db::sqlite::SqliteClient;
use fr_db::db::{DbError, DbErrorKind, Executor, FromValue, IntoValue, Row, Statement, Value};
use serde_json::json;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// A database file that is deleted (with its WAL side files) on drop.
struct TempDatabase {
    path: PathBuf,
}

impl TempDatabase {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "fr-db-sqlite-{}-{}.sqlite",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        Self { path }
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(self.path.with_extension("sqlite-shm"));
    }
}

fn memory() -> SqliteClient {
    SqliteClient::open_in_memory().expect("open an in-memory database")
}

/// One text column of every row, for order-sensitive assertions.
fn strings(rows: &[Row], column: &str) -> Vec<String> {
    rows.iter()
        .map(|row| row.get::<_, String>(column))
        .collect()
}

fn millisecond_timestamp() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 10, 11, 12)
        .single()
        .expect("a valid timestamp")
        + chrono::Duration::milliseconds(345)
}

#[tokio::test]
async fn every_value_type_round_trips() {
    let client = memory();
    client
        .execute(
            "create table shapes (
                id integer primary key,
                text_col text,
                int_col integer,
                real_col real,
                bool_col integer,
                ts_col text,
                json_col text,
                blob_col blob,
                null_col text
            )",
            &[],
        )
        .await
        .expect("create");

    let timestamp = millisecond_timestamp();
    let document = json!({"plan": "pro", "seats": 3, "beta": true, "ratio": 1.5, "none": null});
    let blob = vec![0u8, 159, 146, 150, 255];

    client
        .execute(
            "insert into shapes
                (text_col, int_col, real_col, bool_col, ts_col, json_col, blob_col, null_col)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &"hello".into_value(),
                &42i64.into_value(),
                &1.5f64.into_value(),
                &true.into_value(),
                &timestamp.into_value(),
                &document.clone().into_value(),
                &blob.clone().into_value(),
                &Value::Null,
            ],
        )
        .await
        .expect("insert");

    let row = client
        .query_one("select * from shapes where id = 1", &[])
        .await
        .expect("select");

    assert_eq!(row.get::<_, String>("text_col"), "hello");
    assert_eq!(row.get::<_, i64>("int_col"), 42);
    assert_eq!(row.get::<_, i32>("int_col"), 42);
    assert_eq!(row.get::<_, f64>("real_col"), 1.5);
    assert!(row.get::<_, bool>("bool_col"));
    assert_eq!(row.get::<_, DateTime<Utc>>("ts_col"), timestamp);
    assert_eq!(row.get::<_, serde_json::Value>("json_col"), document);
    assert_eq!(row.get::<_, Vec<u8>>("blob_col"), blob);
    assert_eq!(row.get::<_, Option<String>>("null_col"), None);
    assert!(row.get::<_, Value>("null_col").is_null());
    assert_eq!(row.get::<_, Value>("int_col"), Value::Int(42));

    // The timestamp is stored as the documented ISO-8601 text, milliseconds included.
    let stored = client
        .query_one("select ts_col as stored from shapes where id = 1", &[])
        .await
        .expect("select the timestamp text");
    assert_eq!(
        stored.get::<_, String>("stored"),
        "2026-12-01T10:11:12.345Z"
    );

    // Column metadata survives the round trip.
    assert_eq!(
        row.columns().iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "id", "text_col", "int_col", "real_col", "bool_col", "ts_col", "json_col", "blob_col",
            "null_col"
        ]
    );
    assert_eq!(row.len(), 9);
}

#[tokio::test]
async fn numbers_coerce_between_integer_and_real() {
    let client = memory();
    client
        .execute(
            "create table numbers (whole real, fraction real, exact integer)",
            &[],
        )
        .await
        .expect("create");
    client
        .execute(
            "insert into numbers values ($1, $2, $3)",
            &[
                &2.0f64.into_value(),
                &2.25f64.into_value(),
                &7i64.into_value(),
            ],
        )
        .await
        .expect("insert");

    let row = client
        .query_one("select * from numbers", &[])
        .await
        .expect("select");
    assert_eq!(row.get::<_, i64>("whole"), 2);
    assert_eq!(row.get::<_, i32>("whole"), 2);
    assert_eq!(row.get::<_, f64>("exact"), 7.0);
    assert!(row.try_get::<_, i64>("fraction").is_err());

    // 64-bit amounts survive unchanged; an i32 reader refuses rather than truncating.
    client
        .execute("create table big (amount integer)", &[])
        .await
        .expect("create");
    client
        .execute(
            "insert into big values ($1)",
            &[&3_000_000_000i64.into_value()],
        )
        .await
        .expect("insert");
    let row = client
        .query_one("select amount from big", &[])
        .await
        .expect("select");
    assert_eq!(row.get::<_, i64>("amount"), 3_000_000_000);
    let error = row
        .try_get::<_, i32>("amount")
        .expect_err("must not truncate");
    assert_eq!(error.kind(), DbErrorKind::Decode);
}

#[tokio::test]
async fn booleans_are_zero_and_one() {
    let client = memory();
    client
        .execute(
            "create table flags (id integer primary key, enabled integer)",
            &[],
        )
        .await
        .expect("create");
    client
        .execute(
            "insert into flags (id, enabled) values (1, $1), (2, $2), (3, 1), (4, 0), (5, 'true')",
            &[&true.into_value(), &false.into_value()],
        )
        .await
        .expect("insert");

    let rows = client
        .query("select id, enabled from flags order by id", &[])
        .await
        .expect("select");
    assert!(rows[0].get::<_, bool>("enabled"));
    assert_eq!(rows[0].get::<_, i64>("enabled"), 1);
    assert!(!rows[1].get::<_, bool>("enabled"));
    assert_eq!(rows[1].get::<_, i64>("enabled"), 0);
    assert!(rows[2].get::<_, bool>("enabled"));
    assert!(!rows[3].get::<_, bool>("enabled"));
    assert!(rows[4].get::<_, bool>("enabled"));

    // The column really holds integers, not the strings "true"/"false".
    let stored = client
        .query_one(
            "select enabled, typeof(enabled) as kind from flags where id = 1",
            &[],
        )
        .await
        .expect("select");
    assert_eq!(stored.get::<_, String>("kind"), "integer");
}

#[tokio::test]
async fn nulls_are_optionals() {
    let client = memory();
    client
        .execute(
            "create table nullable (id integer primary key, value text)",
            &[],
        )
        .await
        .expect("create");
    client
        .execute(
            "insert into nullable (id, value) values (1, null), (2, $1)",
            &[&Value::Null],
        )
        .await
        .expect("insert");

    for id in [1, 2] {
        let row = client
            .query_opt(
                "select value from nullable where id = $1",
                &[&id.into_value()],
            )
            .await
            .expect("select")
            .expect("one row");
        assert_eq!(row.get::<_, Option<String>>("value"), None);
        assert_eq!(row.get::<_, Option<i64>>("value"), None);
        assert_eq!(row.get::<_, Option<serde_json::Value>>("value"), None);
        assert_eq!(
            row.get::<_, serde_json::Value>("value"),
            serde_json::Value::Null
        );
    }
}

#[tokio::test]
async fn timestamps_parse_every_shape_sqlite_can_hold() {
    assert_eq!(
        fr_db::db::format_timestamp(&millisecond_timestamp()),
        "2026-12-01T10:11:12.345Z"
    );

    let client = memory();
    client
        .execute(
            "create table moments (id integer primary key, at text)",
            &[],
        )
        .await
        .expect("create");
    let expected = Utc
        .with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
        .single()
        .expect("a valid timestamp");

    for (id, text) in [
        (1, "2026-01-02T03:04:05.678Z"),
        (2, "2026-01-02 03:04:05.678+00:00"),
        (3, "2026-01-02T03:04:05Z"),
        (4, "2026-01-02 03:04:05"),
    ] {
        client
            .execute(
                "insert into moments (id, at) values ($1, $2)",
                &[&id.into_value(), &text.into_value()],
            )
            .await
            .expect("insert");
    }

    let row = client
        .query_one("select at from moments where id = 1", &[])
        .await
        .expect("select");
    let parsed = row.get::<_, DateTime<Utc>>("at");
    let expected_with_millis = expected + chrono::Duration::milliseconds(678);
    assert_eq!(parsed, expected_with_millis);
    assert_eq!(parsed.timestamp_subsec_millis(), 678);

    for (id, wanted) in [
        (2, expected + chrono::Duration::milliseconds(678)),
        (3, expected),
        (4, expected),
    ] {
        let row = client
            .query_one("select at from moments where id = $1", &[&id.into_value()])
            .await
            .expect("select");
        assert_eq!(row.get::<_, DateTime<Utc>>("at"), wanted);
    }

    // A bare date is midnight UTC; garbage is a decode error, not a panic.
    client
        .execute(
            "insert into moments (id, at) values (5, '2026-01-02'), (6, 'not a date')",
            &[],
        )
        .await
        .expect("insert");
    let row = client
        .query_one("select at from moments where id = 5", &[])
        .await
        .expect("select");
    assert_eq!(
        row.get::<_, DateTime<Utc>>("at"),
        Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0)
            .single()
            .expect("midnight")
    );
    let row = client
        .query_one("select at from moments where id = 6", &[])
        .await
        .expect("select");
    assert_eq!(
        row.try_get::<_, DateTime<Utc>>("at")
            .expect_err("garbage")
            .kind(),
        DbErrorKind::Decode
    );
}

#[tokio::test]
async fn now_is_rewritten_to_the_iso_utc_shape() {
    assert_eq!(
        dialect::translate("select now() as at").expect("translate"),
        format!("select {NOW_SQL} as at")
    );
    assert_eq!(
        dialect::translate("SELECT NOW () as at").expect("translate"),
        format!("SELECT {NOW_SQL} as at")
    );
    // A column called `now` is not a call and stays untouched.
    assert_eq!(
        dialect::translate("select now from clocks").expect("translate"),
        "select now from clocks"
    );

    let client = memory();
    let row = client
        .query_one("select now() as at", &[])
        .await
        .expect("select now()");
    let text = row.get::<_, String>("at");
    assert_eq!(text.len(), 24, "RFC 3339 with milliseconds: {text}");
    assert_eq!(&text[10..11], "T");
    assert_eq!(&text[19..20], ".");
    assert!(text.ends_with('Z'), "{text}");
    let parsed = row.get::<_, DateTime<Utc>>("at");
    assert!((Utc::now() - parsed).num_seconds().abs() < 60);
}

#[tokio::test]
async fn json_is_text() {
    let client = memory();
    let document = json!({"items": [1, 2, 3], "nested": {"ok": true}});

    let row = client
        .query_one("select $1::jsonb as doc", &[&document.clone().into_value()])
        .await
        .expect("select a bound json value");
    assert_eq!(row.get::<_, serde_json::Value>("doc"), document);

    let row = client
        .query_one("select '{\"a\": 1}'::jsonb as doc", &[])
        .await
        .expect("select a json literal");
    assert_eq!(row.get::<_, serde_json::Value>("doc"), json!({"a": 1}));

    let row = client
        .query_one("select 'not json' as doc", &[])
        .await
        .expect("select");
    assert_eq!(
        row.try_get::<_, serde_json::Value>("doc")
            .expect_err("invalid json")
            .kind(),
        DbErrorKind::Decode
    );
}

#[tokio::test]
async fn placeholders_are_renumbered_without_collision() {
    assert_eq!(
        dialect::translate("select $1, $2, $1").expect("translate"),
        "select ?1, ?2, ?1"
    );
    assert_eq!(
        dialect::translate("select $1, $10, $100 from t where a = $10").expect("translate"),
        "select ?1, ?10, ?100 from t where a = ?10"
    );
    // Placeholders inside literals and comments are not parameters.
    assert_eq!(
        dialect::translate("select '$1' as literal -- $2\n, $3").expect("translate"),
        "select '$1' as literal -- $2\n, ?3"
    );

    let client = memory();
    client
        .execute(
            "create table tens (a integer, b integer, c integer, d integer, e integer,
                                f integer, g integer, h integer, i integer, j integer)",
            &[],
        )
        .await
        .expect("create");
    let params: Vec<Value> = (1..=10).map(Value::Int).collect();
    let params: Vec<&dyn fr_db::Param> = params
        .iter()
        .map(|value| value as &dyn fr_db::Param)
        .collect();
    client
        .execute(
            "insert into tens values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &params,
        )
        .await
        .expect("insert ten parameters");
    let row = client
        .query_one("select a, j, $10 + 0 as last from tens", &params)
        .await
        .expect("select");
    assert_eq!(row.get::<_, i64>("a"), 1);
    assert_eq!(row.get::<_, i64>("j"), 10);
    assert_eq!(row.get::<_, i64>("last"), 10);
}

#[tokio::test]
async fn casts_are_stripped() {
    let sql = "select $1::jsonb, $2::text, $3::int, $4::integer, $5::bigint, \
               $6::timestamptz, $7::timestamp, $8::double precision, $9::boolean";
    let translated = dialect::translate(sql).expect("translate");
    assert!(!translated.contains("::"), "{translated}");
    assert!(!translated.to_ascii_lowercase().contains("jsonb"));
    assert_eq!(translated.matches('?').count(), 9);

    // Whitespace around the cast is fine, and an unknown cast is left to fail loudly.
    assert_eq!(
        dialect::translate("select $1 ::  text").expect("translate"),
        "select ?1 "
    );
    assert_eq!(
        dialect::translate("select $1::uuid").expect("translate"),
        "select ?1::uuid"
    );

    let client = memory();
    let row = client
        .query_one(
            "select $1::text as label, $2::integer as count, $3::boolean as flag, $4::timestamptz as at",
            &[
                &"paid".into_value(),
                &3i64.into_value(),
                &true.into_value(),
                &millisecond_timestamp().into_value(),
            ],
        )
        .await
        .expect("select through the dialect");
    assert_eq!(row.get::<_, String>("label"), "paid");
    assert_eq!(row.get::<_, i64>("count"), 3);
    assert!(row.get::<_, bool>("flag"));
    assert_eq!(row.get::<_, DateTime<Utc>>("at"), millisecond_timestamp());
}

#[tokio::test]
async fn ilike_becomes_like() {
    assert_eq!(
        dialect::translate("select * from users where email ilike $1").expect("translate"),
        "select * from users where email like ?1"
    );
    assert_eq!(
        dialect::translate("select 'ilike' as word").expect("translate"),
        "select 'ilike' as word"
    );

    let client = memory();
    client
        .execute("create table people (email text)", &[])
        .await
        .expect("create");
    client
        .execute("insert into people values ('Alice@Example.com')", &[])
        .await
        .expect("insert");
    let row = client
        .query_one(
            "select email from people where email ilike $1",
            &[&"%example%".into_value()],
        )
        .await
        .expect("select with ilike");
    assert_eq!(row.get::<_, String>("email"), "Alice@Example.com");
}

#[tokio::test]
async fn array_membership_is_rewritten_to_json_each() {
    for (sql, wanted) in [
        (
            "select * from t where id = any($1)",
            "select * from t where id in (select value from json_each(?1))",
        ),
        (
            "select * from t where id =ANY ( $1 )",
            "select * from t where id in (select value from json_each(?1))",
        ),
        (
            "select * from t where id = any($1::text[])",
            "select * from t where id in (select value from json_each(?1))",
        ),
        (
            "select * from t where id = Any ($2 :: TEXT [])",
            "select * from t where id in (select value from json_each(?2))",
        ),
        (
            "select * from t where score = any($1::int[])",
            "select * from t where score in (select value from json_each(?1))",
        ),
        (
            "select * from t where id <> all($1)",
            "select * from t where id not in (select value from json_each(?1))",
        ),
        (
            "select * from t where id != all($2::bigint[])",
            "select * from t where id not in (select value from json_each(?2))",
        ),
        (
            "select * from t where not (id = any($1))",
            "select * from t where not (id in (select value from json_each(?1)))",
        ),
        (
            "select value from unnest($1) as v",
            "select value from json_each(?1) as v",
        ),
        (
            "select e.value from unnest($2 :: text[]) as e",
            "select e.value from json_each(?2) as e",
        ),
        (
            "select * from t where project_id = $1 and id = any($10)",
            "select * from t where project_id = ?1 and id in (select value from json_each(?10))",
        ),
    ] {
        assert_eq!(dialect::translate(sql).expect(sql), wanted, "{sql}");
    }

    // The words inside literals, quoted identifiers and comments are data, not SQL.
    let untouched = "select 'id = any($1)', \"= any($2)\", `unnest($3)` as note \
                     /* id <> all($4) */ -- id = any($5)\n";
    assert_eq!(dialect::translate(untouched).expect("translate"), untouched);
    // A greater-or-equal comparison is not `= any`: the `=` is not an operator of its own.
    assert_eq!(
        dialect::translate("select * from t where n >= $1").expect("translate"),
        "select * from t where n >= ?1"
    );
}

#[tokio::test]
async fn array_membership_queries_match_rows_in_sqlite() {
    let client = memory();
    client
        .execute(
            "create table items (id text primary key, name text, score integer, ratio real)",
            &[],
        )
        .await
        .expect("create");
    for (id, name, score, ratio) in [
        ("a", "alpha", 1i64, 0.5f64),
        ("b", "beta", 2, 1.5),
        ("c", "gamma", 3, 2.5),
    ] {
        client
            .execute(
                "insert into items (id, name, score, ratio) values ($1, $2, $3, $4)",
                &[
                    &id.into_value(),
                    &name.into_value(),
                    &score.into_value(),
                    &ratio.into_value(),
                ],
            )
            .await
            .expect("insert");
    }

    let selected = vec!["c".to_owned(), "a".to_owned()];
    let rows = client
        .query(
            "select id from items where id = any($1) order by id",
            &[&selected.into_value()],
        )
        .await
        .expect("= any");
    assert_eq!(strings(&rows, "id"), ["a", "c"]);

    let missing = vec!["zzz".to_owned()];
    assert!(
        client
            .query(
                "select id from items where id = any($1)",
                &[&missing.into_value()]
            )
            .await
            .expect("no match")
            .is_empty(),
        "a list with no member matches no row"
    );

    // An empty array matches nothing under `in` and everything under `not in`.
    let empty: Vec<String> = Vec::new();
    assert!(
        client
            .query(
                "select id from items where id = any($1)",
                &[&empty.clone().into_value()]
            )
            .await
            .expect("empty = any")
            .is_empty()
    );
    let all = client
        .query(
            "select id from items where id <> all($1) order by id",
            &[&empty.into_value()],
        )
        .await
        .expect("empty <> all");
    assert_eq!(strings(&all, "id"), ["a", "b", "c"]);

    let excluded = client
        .query(
            "select id from items where id <> all($1) order by id",
            &[&vec!["b".to_owned()].into_value()],
        )
        .await
        .expect("<> all");
    assert_eq!(strings(&excluded, "id"), ["a", "c"]);

    let negated = client
        .query(
            "select id from items where not (id = any($1)) order by id",
            &[&vec!["a".to_owned(), "b".to_owned()].into_value()],
        )
        .await
        .expect("not ( = any )");
    assert_eq!(strings(&negated, "id"), ["c"]);

    // `not in` with the same subquery over `json_each` is equivalent, and needs no rewrite.
    let not_in = client
        .query(
            "select id from items where id not in (select value from json_each($1)) order by id",
            &[&vec!["a".to_owned()].into_value()],
        )
        .await
        .expect("not in (select ... from json_each)");
    assert_eq!(strings(&not_in, "id"), ["b", "c"]);

    // JSON numbers come back from `json_each` as numbers, so integers and reals compare too.
    let ints = client
        .query(
            "select id from items where score = any($1) order by id",
            &[&vec![1i64, 3].into_value()],
        )
        .await
        .expect("integer = any");
    assert_eq!(strings(&ints, "id"), ["a", "c"]);
    let reals = client
        .query(
            "select id from items where ratio = any($1) order by id",
            &[&vec![1.5f64].into_value()],
        )
        .await
        .expect("real = any");
    assert_eq!(strings(&reals, "id"), ["b"]);

    // Array membership also works in a delete and an update, the shapes most call sites use.
    let deleted = client
        .execute(
            "delete from items where id = any($1)",
            &[&vec!["c".to_owned()].into_value()],
        )
        .await
        .expect("delete = any");
    assert_eq!(deleted, 1);
    let updated = client
        .execute(
            "update items set name = $2 where id = any($1)",
            &[&vec!["a".to_owned()].into_value(), &"renamed".into_value()],
        )
        .await
        .expect("update = any");
    assert_eq!(updated, 1);
    let rows = client
        .query("select id, name from items order by id", &[])
        .await
        .expect("select");
    assert_eq!(strings(&rows, "id"), ["a", "b"]);
    assert_eq!(strings(&rows, "name"), ["renamed", "beta"]);
}

#[tokio::test]
async fn numbered_parameters_survive_array_rewrites() {
    let client = memory();
    client
        .execute("create table tagged (id text, name text)", &[])
        .await
        .expect("create");
    for (id, name) in [("a", "target"), ("b", "target"), ("a", "other")] {
        client
            .execute(
                "insert into tagged (id, name) values ($1, $2)",
                &[&id.into_value(), &name.into_value()],
            )
            .await
            .expect("insert");
    }

    // `$1` and `$10` keep their numbers across the rewrite; the slots in between stay unused.
    let mut values = vec!["target".into_value()];
    for index in 2..=9 {
        values.push(format!("unused-{index}").into_value());
    }
    values.push(vec!["a".to_owned()].into_value());
    let params: Vec<&dyn fr_db::Param> = values
        .iter()
        .map(|value| value as &dyn fr_db::Param)
        .collect();
    let rows = client
        .query(
            "select id from tagged where name = $1 and id = any($10) order by id",
            &params,
        )
        .await
        .expect("select with $10 inside any()");
    assert_eq!(strings(&rows, "id"), ["a"]);
}

#[tokio::test]
async fn arrays_round_trip_as_json_text() {
    let client = memory();
    client
        .execute(
            "create table array_rows (id integer primary key, tags text, scores text, ratios text, empty text)",
            &[],
        )
        .await
        .expect("create");

    let tags = vec!["zeta".to_owned(), "alpha".to_owned(), "mu".to_owned()];
    let scores = vec![3i64, 1, 2];
    let ratios = vec![0.5f64, 1.25, 2.0];
    assert_eq!(
        tags.clone().into_value(),
        Value::Json(json!(["zeta", "alpha", "mu"]))
    );
    assert_eq!((&tags[..]).into_value(), tags.clone().into_value());
    assert_eq!((&scores[..]).into_value(), scores.clone().into_value());
    assert_eq!((&ratios[..]).into_value(), ratios.clone().into_value());

    client
        .execute(
            "insert into array_rows (id, tags, scores, ratios, empty) values (1, $1, $2, $3, $4)",
            &[
                &(&tags[..]).into_value(),
                &(&scores[..]).into_value(),
                &ratios.clone().into_value(),
                &Value::Null,
            ],
        )
        .await
        .expect("insert arrays");

    let row = client
        .query_one("select * from array_rows where id = 1", &[])
        .await
        .expect("select");
    // The column holds JSON text, and that is what an array is on SQLite.
    assert_eq!(row.get::<_, String>("tags"), r#"["zeta","alpha","mu"]"#);
    // Decoding keeps the array's order, not a sorted or set order.
    assert_eq!(row.get::<_, Vec<String>>("tags"), tags);
    assert_eq!(row.get::<_, Vec<i64>>("scores"), scores);
    assert_eq!(row.get::<_, Vec<f64>>("ratios"), ratios);
    assert_eq!(row.get::<_, Option<Vec<String>>>("empty"), None);

    // A `Value::Json` array decodes the same way as JSON text.
    assert_eq!(
        Vec::<String>::from_value(&Value::Json(json!(["x", "y"]))).expect("json array value"),
        ["x", "y"]
    );

    // `json_each` yields the elements in array order, which is what `unnest` call sites expect.
    let rows = client
        .query(
            "select value from json_each($1)",
            &[&tags.clone().into_value()],
        )
        .await
        .expect("json_each");
    assert_eq!(strings(&rows, "value"), tags);
}

#[tokio::test]
async fn array_decoding_names_the_wrong_element() {
    let client = memory();
    let row = client
        .query_one("select '[1, \"two\", 3]' as mixed", &[])
        .await
        .expect("select");
    let error = row
        .try_get::<_, Vec<i64>>("mixed")
        .expect_err("the second element is a string");
    assert_eq!(error.kind(), DbErrorKind::Decode);
    assert!(error.message().contains("element 1"), "{}", error.message());
    assert!(error.message().contains("a string"), "{}", error.message());

    let row = client
        .query_one("select '{\"a\": 1}' as object", &[])
        .await
        .expect("select");
    let error = row
        .try_get::<_, Vec<String>>("object")
        .expect_err("not an array");
    assert_eq!(error.kind(), DbErrorKind::Decode);
    assert!(
        error.message().contains("array of strings"),
        "{}",
        error.message()
    );
    assert!(error.message().contains("object"), "{}", error.message());

    let row = client
        .query_one("select 'not json' as garbage", &[])
        .await
        .expect("select");
    assert_eq!(
        row.try_get::<_, Vec<String>>("garbage")
            .expect_err("invalid json")
            .kind(),
        DbErrorKind::Decode
    );
}

#[tokio::test]
async fn unsupported_constructs_are_refused_by_name() {
    for (sql, construct) in [
        (
            "select * from t where id = any(select id from other)",
            "= any(",
        ),
        ("select * from t where id =ANY(select 1)", "= any("),
        ("select * from t where id = any($1::uuid[])", "= any("),
        ("select * from t where id = all($1)", "= all("),
        ("select * from t where id <> any($1)", "<> any("),
        ("select * from t where id >= any($1)", ">= any("),
        ("select * from unnest($1, $2) as x", "unnest"),
        (
            "select * from unnest($1) with ordinality",
            "unnest with ordinality",
        ),
        ("update t set doc = jsonb_set(doc, '{a}', '1')", "jsonb_set"),
        ("select * from a, lateral (select 1) b", "lateral"),
        ("select * from t where id = $1 for update", "for update"),
    ] {
        let error = dialect::translate(sql).expect_err(sql);
        assert_eq!(error.kind(), DbErrorKind::Unsupported, "{sql}");
        assert!(error.is_unsupported());
        assert!(
            error.message().contains(construct),
            "{sql}: {}",
            error.message()
        );
    }

    // Literals and comments are not SQL constructs.
    assert!(dialect::translate("select 'for update' as note").is_ok());
    assert!(dialect::translate("select '= any(', 'jsonb_set('").is_ok());
    assert!(dialect::translate("-- lateral\nselect 1").is_ok());
    assert!(dialect::translate("select * from t /* for update */").is_ok());
    assert!(dialect::translate("select * from updates where for_id = 1").is_ok());
    // The driver surfaces the refusal too, before sending anything to SQLite.
    let client = memory();
    let error = client
        .query(
            "select * from t where id = any(select id from other)",
            &[&Value::Null],
        )
        .await
        .expect_err("refused");
    assert!(error.is_unsupported());
}

#[tokio::test]
async fn constraint_violations_carry_postgres_sqlstates() {
    let client = memory();
    client
        .execute("create table projects (id integer primary key)", &[])
        .await
        .expect("create projects");
    client
        .execute(
            "create table users (
                id integer primary key,
                email text not null unique,
                project_id integer references projects(id),
                kind text check (kind in ('app', 'web'))
            )",
            &[],
        )
        .await
        .expect("create users");
    client
        .execute("insert into projects values (1)", &[])
        .await
        .expect("insert project");

    client
        .execute(
            "insert into users (id, email, project_id, kind) values (1, 'a@example.com', 1, 'app')",
            &[],
        )
        .await
        .expect("first insert");

    let unique = client
        .execute(
            "insert into users (email, kind) values ('a@example.com', 'app')",
            &[],
        )
        .await
        .expect_err("duplicate email");
    assert!(unique.is_unique_violation());
    assert_eq!(unique.code(), Some("23505"));
    assert_eq!(unique.constraint(), Some("users.email"));
    assert!(unique.to_string().contains("database error"));

    let primary_key = client
        .execute(
            "insert into users (id, email) values (1, 'b@example.com')",
            &[],
        )
        .await
        .expect_err("duplicate id");
    assert_eq!(primary_key.code(), Some("23505"));

    let foreign_key = client
        .execute(
            "insert into users (email, project_id) values ('c@example.com', 999)",
            &[],
        )
        .await
        .expect_err("missing project");
    assert!(foreign_key.is_foreign_key_violation());
    assert_eq!(foreign_key.code(), Some("23503"));
    assert_eq!(foreign_key.kind(), DbErrorKind::ForeignKeyViolation);

    let not_null = client
        .execute("insert into users (email) values (null)", &[])
        .await
        .expect_err("null email");
    assert!(not_null.is_not_null_violation());
    assert_eq!(not_null.code(), Some("23502"));

    let check = client
        .execute(
            "insert into users (email, kind) values ('d@example.com', 'tv')",
            &[],
        )
        .await
        .expect_err("bad kind");
    assert!(check.is_check_violation());
    assert_eq!(check.code(), Some("23514"));
}

#[tokio::test]
async fn transactions_commit_and_roll_back() {
    let mut client = memory();
    client
        .execute("create table txs (id integer primary key, note text)", &[])
        .await
        .expect("create");

    let transaction = client.transaction().await.expect("begin");
    transaction
        .execute(
            "insert into txs (id, note) values (1, $1)",
            &[&"committed".into_value()],
        )
        .await
        .expect("insert inside the transaction");
    // The transaction sees its own write.
    let inside = transaction
        .query_one("select note from txs where id = 1", &[])
        .await
        .expect("read inside the transaction");
    assert_eq!(inside.get::<_, String>("note"), "committed");
    transaction.commit().await.expect("commit");

    let committed = client
        .query_one("select note from txs where id = 1", &[])
        .await
        .expect("after commit");
    assert_eq!(committed.get::<_, String>("note"), "committed");

    let transaction = client.transaction().await.expect("begin");
    transaction
        .execute("insert into txs (id, note) values (2, 'rolled back')", &[])
        .await
        .expect("insert");
    transaction.rollback().await.expect("rollback");
    assert!(
        client
            .query_opt("select note from txs where id = 2", &[])
            .await
            .expect("after rollback")
            .is_none()
    );

    // Dropping an unfinished transaction rolls it back.
    {
        let transaction = client.transaction().await.expect("begin");
        transaction
            .execute("insert into txs (id, note) values (3, 'dropped')", &[])
            .await
            .expect("insert");
    }
    assert!(
        client
            .query_opt("select note from txs where id = 3", &[])
            .await
            .expect("after drop")
            .is_none()
    );
}

#[tokio::test]
async fn batch_is_atomic() {
    let client = memory();
    client
        .execute(
            "create table batch_t (id integer primary key, note text)",
            &[],
        )
        .await
        .expect("create");

    let counts = client
        .batch(&[
            Statement::new(
                "insert into batch_t (id, note) values ($1, $2)",
                [1i64.into_value(), "one".into_value()],
            ),
            Statement::sql("insert into batch_t (id, note) values (2, 'two')"),
        ])
        .await
        .expect("batch");
    assert_eq!(counts, vec![1, 1]);

    let error = client
        .batch(&[
            Statement::new(
                "insert into batch_t (id, note) values ($1, $2)",
                [3i64.into_value(), "three".into_value()],
            ),
            Statement::new(
                "insert into batch_t (id, note) values ($1, $2)",
                [1i64.into_value(), "duplicate".into_value()],
            ),
        ])
        .await
        .expect_err("the second statement violates the primary key");
    assert!(error.is_unique_violation());
    assert!(
        client
            .query_opt("select note from batch_t where id = 3", &[])
            .await
            .expect("after the failed batch")
            .is_none(),
        "the whole batch rolled back"
    );
}

#[tokio::test]
async fn d1_mode_refuses_interactive_transactions() {
    let mut client = memory().with_d1_mode(true);
    assert!(client.d1_mode());
    let error = client.transaction().await.expect_err("D1 has no BEGIN");
    assert_eq!(error.kind(), DbErrorKind::Unsupported);
    assert!(error.message().contains("batch()"), "{}", error.message());

    // batch() is how D1 stays atomic, and it keeps working in this mode.
    client
        .execute("create table d1_t (id integer primary key)", &[])
        .await
        .expect("create");
    let counts = client
        .batch(&[Statement::sql("insert into d1_t values (1)")])
        .await
        .expect("batch");
    assert_eq!(counts, vec![1]);
}

#[tokio::test]
async fn query_one_and_query_opt_enforce_row_counts() {
    let mut client = memory();
    client
        .execute("create table counts (id integer primary key)", &[])
        .await
        .expect("create");
    client
        .execute("insert into counts values (1), (2)", &[])
        .await
        .expect("insert");

    let missing = client
        .query_one("select id from counts where id = 99", &[])
        .await
        .expect_err("no rows");
    assert_eq!(missing.kind(), DbErrorKind::RowNotFound);
    assert!(missing.is_row_count_mismatch());

    let several = client
        .query_one("select id from counts", &[])
        .await
        .expect_err("two rows");
    assert_eq!(several.kind(), DbErrorKind::TooManyRows);

    assert!(
        client
            .query_opt("select id from counts where id = 99", &[])
            .await
            .expect("no rows is fine")
            .is_none()
    );
    assert!(
        client
            .query_opt("select id from counts where id = 1", &[])
            .await
            .expect("one row")
            .is_some()
    );
    assert!(
        client
            .query_opt("select id from counts", &[])
            .await
            .expect_err("two rows is a bug")
            .is_row_count_mismatch()
    );

    // The same policy applies through a trait object and inside a transaction.
    let executor: &dyn Executor = &client;
    assert!(
        executor
            .query_one("select id from counts where id = 1", &[])
            .await
            .is_ok()
    );
    let transaction = client.transaction().await.expect("begin");
    let executor: &dyn Executor = &transaction;
    assert!(
        executor
            .query_one("select id from counts where id = 1", &[])
            .await
            .is_ok()
    );
    transaction.rollback().await.expect("rollback");
}

#[tokio::test]
async fn row_accessors_name_their_errors() {
    let client = memory();
    let row = client
        .query_one("select $1 as present", &[&1i64.into_value()])
        .await
        .expect("select");

    assert_eq!(row.column_index("present"), Some(0));
    assert_eq!(row.column_index("absent"), None);
    let error = row.try_get::<_, i64>("absent").expect_err("missing column");
    assert_eq!(error.kind(), DbErrorKind::Decode);
    assert!(error.message().contains("absent"), "{}", error.message());
    let error = row.try_get::<_, i64>("present").expect("the column exists");
    assert_eq!(error, 1);

    let error = row.try_get_index::<i64>(9).expect_err("out of range");
    assert!(
        error.message().contains("out of range"),
        "{}",
        error.message()
    );

    // A missing column panics, like `Row::get` everywhere.
    let panic = std::panic::catch_unwind(|| row.get::<_, i64>("absent")).expect_err("must panic");
    let message = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default();
    assert!(message.contains("absent"), "{message}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_readers_see_committed_writes() {
    let database = TempDatabase::new();
    let client = SqliteClient::open(&database.path).expect("open the file");
    client
        .execute(
            "create table events (id integer primary key, note text)",
            &[],
        )
        .await
        .expect("create");
    let seed = (1..=100i64)
        .map(|id| {
            Statement::new(
                "insert into events (id, note) values ($1, 'seed')",
                [id.into_value()],
            )
        })
        .collect::<Vec<_>>();
    let seeded = client.batch(&seed).await.expect("seed 100 rows");
    assert_eq!(seeded.len(), 100);

    let writer = {
        let client = client.clone();
        tokio::spawn(async move {
            for id in 101..=140i64 {
                client
                    .execute(
                        "insert into events (id, note) values ($1, 'writer')",
                        &[&id.into_value()],
                    )
                    .await
                    .expect("writer insert");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            client
                .query_one("select count(*) as total from events", &[])
                .await
                .expect("writer count")
                .get::<_, i64>("total")
        })
    };

    let readers = (0..6).map(|_| {
        let client = client.clone();
        tokio::spawn(async move {
            for _ in 0..25 {
                let row = client
                    .query_one("select count(*) as total from events", &[])
                    .await
                    .expect("reader count");
                assert!(row.get::<_, i64>("total") >= 100);
                let rows = client
                    .query(
                        "select id, note from events where id <= 100 order by id",
                        &[],
                    )
                    .await
                    .expect("reader scan");
                assert_eq!(rows.len(), 100);
                assert_eq!(rows[0].get::<_, i64>("id"), 1);
                assert_eq!(rows[99].get::<_, i64>("id"), 100);
            }
        })
    });

    let (total, reader_results) =
        tokio::join!(writer, futures_join_all(readers.collect::<Vec<_>>()));
    assert_eq!(total.expect("writer task"), 140);
    for result in reader_results {
        result.expect("reader task");
    }
}

/// Joins every task without pulling in `futures`: the tests only ever await a fixed set.
async fn futures_join_all(
    handles: Vec<tokio::task::JoinHandle<()>>,
) -> Vec<Result<(), tokio::task::JoinError>> {
    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        results.push(handle.await);
    }
    results
}

#[tokio::test]
async fn opening_a_file_creates_it_and_reopens() {
    let database = TempDatabase::new();
    {
        let client = SqliteClient::open(&database.path).expect("open");
        client
            .execute(
                "create table persisted (id integer primary key, note text)",
                &[],
            )
            .await
            .expect("create");
        client
            .execute("insert into persisted values (1, 'kept')", &[])
            .await
            .expect("insert");
    }
    assert!(database.path.exists());
    let client = SqliteClient::open(&database.path).expect("reopen");
    let row = client
        .query_one("select note from persisted where id = 1", &[])
        .await
        .expect("the row survived the reopen");
    assert_eq!(row.get::<_, String>("note"), "kept");

    // WAL and foreign keys are on for a file database.
    let journal = client
        .query_one("pragma journal_mode", &[])
        .await
        .expect("journal mode");
    assert_eq!(journal.get::<_, String>("journal_mode"), "wal");
    let foreign_keys = client
        .query_one("pragma foreign_keys", &[])
        .await
        .expect("foreign keys");
    assert_eq!(foreign_keys.get::<_, i64>("foreign_keys"), 1);
}

#[tokio::test]
async fn blocked_queries_report_unsupported_before_binding() {
    let client = memory();
    client
        .execute("create table t (id integer)", &[])
        .await
        .expect("create");
    let error = client
        .batch(&[
            Statement::sql("insert into t values (1)"),
            Statement::sql("select * from unnest($1, $2)"),
        ])
        .await
        .expect_err("the second statement is refused");
    assert!(error.is_unsupported());
    assert!(
        client
            .query_one("select count(*) as total from t", &[])
            .await
            .expect("count")
            .get::<_, i64>("total")
            == 0,
        "nothing ran"
    );
}

#[test]
fn db_error_display_and_kinds() {
    let error = DbError::unsupported("`lateral` is not SQLite");
    assert!(error.to_string().contains("unsupported SQL"));
    assert!(error.is_unsupported());

    let error = DbError::sqlite_message("UNIQUE constraint failed: users.email");
    assert_eq!(error.code(), Some("23505"));
    assert_eq!(error.kind(), DbErrorKind::UniqueViolation);
    assert!(error.is_constraint_violation());

    let error = DbError::backend("disk I/O error");
    assert_eq!(error.code(), None);
    assert!(!error.is_constraint_violation());
    assert!(error.to_string().contains("disk I/O error"));
}
