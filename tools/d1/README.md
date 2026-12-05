# SQLite / D1 schema and Postgres data importer

`packages/db/migrations-sqlite/` holds the SQLite / Cloudflare D1 DDL files that both Cloudflare D1
and the self-hosted SQLite database apply, in order. `tools/d1/` holds the frozen table manifest
(`tables.json`) and the Postgres → SQLite/D1 data importer (`import.mjs`).

| File | Role | Checked in |
|---|---|---|
| `tools/d1/import.mjs` | the Postgres → SQLite/D1 data importer | yes |
| `tools/d1/import.test.mjs` | its `node --test` suite (no database, no network) | yes |
| `packages/db/migrations-sqlite/0000_init.sql` | the core DDL (116 tables) | yes |
| `packages/db/migrations-sqlite/0001_ee.sql` | the Enterprise DDL (17 `ee_*` tables) | yes |
| `tools/d1/tables.json` | table → schema → column → Postgres/SQLite type, nullability, PK, default | yes |
| `crates/fr-db/src/schema_sqlite.rs` | `include_str!` of both base files, `TABLE_NAMES`/`TABLE_NAMES_EE`, `apply`/`apply_ee` | yes |
| `crates/fr-db/tests/sqlite_schema.rs` | proves the DDL matches `tables.json` and applies to SQLite | yes |

```sh
cargo test -p fr-db --test sqlite_schema
node --test tools/d1/import.test.mjs
```

## Later migrations (hand-written)

`0000_init.sql` and `0001_ee.sql` are the base schema (originally translated from the retired
Postgres migrations and frozen when the TypeScript tree was removed). Every later schema change is a
new, hand-written file `packages/db/migrations-sqlite/NNNN_name.sql` (never an edit of `0000`/`0001`,
and `tools/d1/tables.json` keeps describing `0000`/`0001`). Both paths apply each file once and
record it in `d1_migrations` (`id`, `name` = the file name, `applied_at`): on D1,
`wrangler d1 migrations apply` (`scripts/rust/deploy-cloudflare.sh --schema`); natively,
`fr_db::migrations_sqlite::apply` at startup, which runs each file in one transaction with its record.
Adding a file is one line in `MIGRATIONS` (`crates/fr-db/src/migrations_sqlite.rs`); a test fails
when the directory and that list disagree. A native database created before `d1_migrations` existed
is treated as having `0000` (and `0001` when its tables exist) applied.

| File | What |
|---|---|
| `0002_chart_rollup_batches.sql` | `chart_rollup_state.build_cursor` / `build_partial`: rollups built in customer batches |

`0001_ee.sql` must be applied after `0000_init.sql`: the EE tables have foreign keys into core
tables (`users`, `projects`, `sessions`).

## Scope: 116 core + 17 Enterprise tables

`0000_init.sql` holds the 116 core tables; `0001_ee.sql` holds the 17 `ee_*` tables (organizations,
SCIM, SSO, custom roles). The split keeps the separately licensed Enterprise schema in its own file,
applied last. `tables.json` covers all 133 base tables and marks each table `"schema": "core"` or
`"schema": "ee"`.

## Type mapping

| Postgres (in the migrations) | SQLite | Notes |
|---|---|---|
| `text`, `varchar` | `TEXT` | |
| `bigint`, `integer` | `INTEGER` | `bigint` values stay below 2^53 in practice; JSON numbers are not used for them |
| `double precision`, `numeric` | `REAL` | no decimal type in SQLite |
| `boolean` | `INTEGER` | stored 0/1 so `i64` and `bool` reads both work |
| `timestamptz`, `timestamp` | `TEXT` | ISO-8601 UTC with milliseconds (`2026-01-01T00:00:00.000Z`), the format written by `fr-db::db` |
| `jsonb`, `json` | `TEXT` | JSON text exactly as the API stores it |
| `bytea` | `BLOB` | no core column uses it today |
| `uuid` | `TEXT` | no core column uses it today |
| `text[]` | `TEXT` | JSON array text; the only array type in the schema |

## Defaults

| Postgres | SQLite |
|---|---|
| `now()` / `CURRENT_TIMESTAMP` | `(strftime('%Y-%m-%dT%H:%M:%fZ','now'))` (138 rewrites; 120 in the final file) |
| `true` / `false` | `1` / `0` (15 / 27 rewrites) |
| `'[]'::jsonb`, `'{}'::jsonb` | `'[]'`, `'{}'` (15 / 29 rewrites) |
| `'{}'::text[]` | `'[]'` (2 rewrites) |
| `replace(gen_random_uuid()::text \|\| gen_random_uuid()::text, '-', '')` | `(lower(hex(randomblob(16)) \|\| hex(randomblob(16))))` (1 column, `connect_recovery_cases.center_token`) |
| `'literal'`, `123`, `'literal'::text` | the same literal (casts dropped) |

The generated file lists the exact rewrite counts in its header. The counts are per DDL definition
replayed: `chart_rollups` and `chart_rollup_state` are dropped and recreated, so their `now()`
defaults are counted twice while only the final definition is emitted. A default that could not
be expressed would be dropped and annotated inline (none are: every default in the schema falls in
the table above).

## Translation decisions

- **Identifiers keep their Postgres spelling**, including case-free snake_case names, quoted with
  `"…"`. The API reads columns by name.
- **Primary keys are table constraints** (`PRIMARY KEY ("a","b")`), never inline `INTEGER PRIMARY
  KEY`. Every key here is `TEXT`, so this keeps SQLite from ever treating one as a rowid alias and
  keeps composite keys and the `fx_rates` PK added by `ALTER TABLE` uniform. Constraint names are
  preserved where Postgres had one.
- **Foreign keys keep their `ON DELETE` action** (`CASCADE` 149, `SET NULL` 15, `RESTRICT` 2);
  `ON UPDATE NO ACTION` is SQLite's default and is omitted. 166 FKs survive the folding.
- **Indexes preserve name, uniqueness and column order**; `USING btree` is dropped. 147 indexes,
  including 10 partial ones. Partial predicates lose table qualifiers (`"t"."c"` → `"c"`) and
  Postgres casts (`'[]'::jsonb` → `'[]'`), which SQLite rejects inside `CREATE INDEX`.
- **`ALTER TABLE` is folded**: `ADD/DROP COLUMN`, `SET/DROP DEFAULT`, `SET/DROP NOT NULL`,
  `ADD/DROP CONSTRAINT` are replayed in journal order before anything is emitted. The target is a
  fresh database, so a literal replay of 46 migrations is not needed (and SQLite's `ALTER TABLE`
  cannot express most of them anyway).
- **Only surviving indexes are emitted**: `events_customer` and `customers_project` (both dropped by
  later migrations) are gone, exactly as in Postgres.
- **Tables are emitted in dependency order** (a referenced table first, alphabetical ties). A cycle
  would be broken deterministically and noted; the current schema has none. SQLite resolves FKs at
  DML time, so the order is for readability, not correctness.
- **No `PRAGMA` statements in the file.** D1 runs migrations with foreign keys on; the rusqlite
  driver sets `PRAGMA foreign_keys = ON` per connection, and `schema_sqlite::apply` does the same.
  This also keeps `wrangler d1 migrations apply` to plain `CREATE` statements.
- **No `STRICT` tables and no `WITHOUT ROWID`**: neither is used by D1, and `STRICT` would reject
  values the Postgres era accepted (for example a numeric string written into an `INTEGER` column).
- **`CHECK` constraints are supported by the emitter but none exist** in the migrations, so the
  file has none. Same for table-level `UNIQUE` constraints: all uniqueness is enforced by 46 unique
  indexes.

## Not translated

- **Data statements** (the SQLite database starts empty; the Postgres → SQLite copy is a separate
  step):
  - `0012` `INSERT INTO customer_activity` (backfill of chart activity),
  - `0021` `UPDATE projects SET owner_user_id …` (owner from memberships),
  - `0028` `WITH … INSERT INTO customer_attribution` (attribution backfill),
  - `0031` two `UPDATE experiments` (variants and priority backfill),
  - `0033` `UPDATE store_notifications SET rejected …`,
  - `0040` `UPDATE export_jobs SET split_files …`,
  - `0042` `INSERT INTO product_prices` (test-store prices),
  - `0043` `UPDATE billing_accounts SET standard_started_at …`,
  - `0048` four `UPDATE`s (`standard` → `pro`, `free` → `none` for accounts and users).

  These describe one-time conversions of rows that existed before those migrations. A database
  migrated fresh from this DDL has no rows to convert. The importer must apply the same conversions
  to imported Postgres data or preserve the already-converted values; that is a data-migration
  concern, not a schema one.
- **`COMMENT ON COLUMN`** (2 in `0041`): SQLite has no column comments.
- **Postgres-only features that do not occur** in this schema: enums, domains, extensions,
  generated columns, sequences/serial, exclusion constraints, deferrable constraints, `COLLATE`,
  `GIN`/trigram indexes, expression indexes, `NULLS LAST` in indexes, array operators.

## Data importer (`tools/d1/import.mjs`)

Copies a live Postgres database into the SQLite/D1 schema. Node only, independent of the Rust port,
driven by the declared Postgres types (`information_schema.columns`), so no value is converted by
guessing from its JavaScript type.

```sh
pnpm add -D -w pg              # once per machine; the importer's only dependency
node --test tools/d1/import.test.mjs

export SOURCE_DATABASE_URL='postgres://user:pass@host:port/railway?sslmode=require'
export TARGET_SQLITE=/tmp/fullrevenue.db
node tools/d1/import.mjs --dry-run    # plan, foreign-key order and row counts; writes nothing
node tools/d1/import.mjs --verify     # applies both DDL files, copies, verifies
node tools/d1/import.mjs --keep-schema --from-table customer_activity   # resume
```

`pg` is not a dependency of the application (the Cloud Worker never speaks Postgres again); install
it on the machine that performs the flip. The connection string is read from the environment and is
never printed. For D1, `--sql <file>` writes SQL text instead of a SQLite file:

```sh
node tools/d1/import.mjs --sql /tmp/fullrevenue.sql
# apply the DDL first (0000 then 0001), then the data, with any D1 client:
npx wrangler d1 execute fullrevenue --remote --file=packages/db/migrations-sqlite/0000_init.sql
npx wrangler d1 execute fullrevenue --remote --file=packages/db/migrations-sqlite/0001_ee.sql
npx wrangler d1 execute fullrevenue --remote --file=/tmp/fullrevenue.sql
```

Each `INSERT` is one line, so a file larger than what one upload accepts can be split with
`split -l 50000 /tmp/fullrevenue.sql /tmp/part-` and the parts applied in name order; nothing depends
on a transaction spanning two files.

### Production flip

1. **Freeze writes.** Put the API behind maintenance, wait for in-flight requests, record the UTC
   cutover time. The importer reads a consistent snapshot, not a moving database.
2. **Snapshot Railway** (service → Deployments → ⋯ → Create snapshot) and note its timestamp. This
   snapshot is the rollback, and it must not be deleted until the D1 era has served traffic and a
   second `--verify` against a fresh snapshot has passed.
3. **Import into a local SQLite file** from the snapshot's connection string:
   `node tools/d1/import.mjs --verify`. The run fails on any count or digest mismatch.
4. **Load D1** with the three `wrangler d1 execute` commands above (DDL, DDL, data). Check the DDL
   step reports 133 tables and 163 indexes.
5. **Smoke** `GET /v1/config`, an SDK `POST /v1/receipts`, the dashboard list and one export, then
   drop maintenance and point DNS/traffic at the Worker that reads the D1 binding.
6. **Rollback** is the snapshot: redeploy the previous Worker release and restore (or keep) its
   Postgres connection. The D1 database is disposable — delete it and re-import after the fix. A
   failed import batch rolls back on its own (one transaction per batch); the SQL text can be
   regenerated from the same snapshot at any time.

Do not run steps 1–4 without the snapshot: `pg_dump` alone is a backup, not a point-in-time
rollback for a database that is still taking writes.

### Guarantees

- **Order**: the importer parses every foreign key in the checked-in DDL (166 core + 27 EE, 191
  distinct table→parent links), sorts tables topologically with an alphabetical tie-break, and applies `0000_init.sql` before
  `0001_ee.sql`. A cycle is refused with the table path, not silently ordered. Rows inside a table
  are read in primary-key order (text keys `COLLATE "C"`, matching SQLite's BINARY order), paged by
  keyset, so every batch is deterministic.
- **Atomicity**: one `BEGIN`/`COMMIT` per batch in SQLite mode, so a failure loses at most one
  batch. SQL text mode emits no transaction statements (so it is equally valid for `d1 execute` and
  `d1 import`); if a file fails halfway, clear the tables it touched before retrying it on an
  otherwise empty database.
- **Foreign keys**: `PRAGMA foreign_keys = ON` on the target. A full import ends with
  `PRAGMA foreign_key_check` and fails on any dangling reference. Partial imports (`--tables`,
  `--exclude`, `--where`, `--from-table`) skip that check, since they intentionally leave parents
  or children out.
- **Resume**: `--from-table <name>` restarts at that table in the printed order; it is used with
  `--keep-schema`, since the earlier tables are already in the target. The interrupted table is
  left partially copied by design; the importer refuses to resume it and prints the `DELETE FROM`
  needed to clear it, so a duplicate primary key cannot hide a half-copied table.
- **Verification** (`--verify`): per table, the source and target row counts plus a sha256 over
  every converted row (all columns, length-tagged, ordered by primary key). The digest is the same
  computation on both sides, so a wrong value, a lost row or a changed NULL fails, not only a
  missing id. Exit code 1 on any mismatch; the report lists the table, both counts and which check
  failed. `--verify` always reads whole tables and ignores `--where`; run it with the same
  `--tables` selection used for the copy.

### Type conversion

Read as Postgres text output (`SELECT` with an identity type parser), converted by the declared
type. `NULL` is always SQL `NULL`.

| Postgres | SQLite | Conversion |
|---|---|---|
| `text`, `varchar`, `uuid`, `date`, `time` | `TEXT` | unchanged, UTF-8 |
| `integer`, `bigint` | `INTEGER` | base-10 integer; `bigint` outside ±2^53 is **refused** with table, column and primary key |
| `double precision`, `numeric` | `REAL` | IEEE-754 double; a non-finite value is refused. `numeric` precision beyond a double is lost — see Limits |
| `boolean` | `INTEGER` | `t`/`true`/`1` → 1, `f`/`false`/`0` → 0, anything else refused |
| `timestamptz` | `TEXT` | RFC 3339 UTC, exactly three fractional digits and `Z`; offsets applied; digits beyond milliseconds truncated |
| `timestamp` (no zone) | `TEXT` | taken as UTC and written with `Z` (the format `fr-db` writes) |
| `jsonb`, `json` | `TEXT` | validated and whitespace-compacted **without re-serialising numbers**, so a `jsonb` number above 2^53 keeps its digits |
| `text[]` | `TEXT` | JSON array; Postgres `{a,"b,c",NULL}` literals, `{}` → `[]`, quoted `"NULL"` stays a string |
| `bytea` | `BLOB` | `\x…` hex or a Buffer |

### Flags

| Flag | Effect |
|---|---|
| `--sql <file>` | write SQL text (`-` for stdout) instead of opening `TARGET_SQLITE` |
| `--keep-schema` | do not apply `0000_init.sql` + `0001_ee.sql` first |
| `--skip-schema-check` | do not refuse when the source table/column set differs from `tables.json` |
| `--tables a,b` | import only these tables |
| `--exclude a,b` | skip these tables |
| `--where "<sql>"` | partial import: the predicate is applied to every selected table that has all the columns it names; tables without them are copied in full |
| `--from-table <name>` | resume at this table in foreign-key order (with `--keep-schema`) |
| `--batch <n>` | rows per transaction and per source query (default 500) |
| `--dry-run` | print the plan and counts, write nothing |
| `--verify` | compare counts and digests after the copy (not with `--where`) |
| `--verify-only` | compare an existing `TARGET_SQLITE` without copying |
| `--help` | every flag and environment variable |

### Limits

- One table at a time, one connection: a whole import of a multi-GB database is sequential by
  design (correct order beats speed). `--batch` trades transaction size for memory.
- `numeric` beyond double precision loses digits (SQLite has no decimal type). The schema's numeric
  columns are money and ratios; the DDL decision is recorded above. A value that becomes
  `NaN`/`Infinity` is refused rather than stored as a string.
- SQL text mode cannot verify: it never reads the target back. Use the SQLite file for the
  verified copy and generate SQL from the same snapshot.
- `--where` cannot filter a parent table by a child column (for example `projects` has `id`, not
  `project_id`): the predicate only applies to tables that have the named columns, and the rest of
  the selection is copied in full. Use `--tables` to keep the subset consistent.
- The Postgres reader is exercised by unit tests on the generated SQL, not against a live server in
  CI (no network in tests). Run `--dry-run` against the snapshot before the real import.

## Verification

- `node --test tools/d1/import.test.mjs`: 25 tests, no database or network. Every converted type
  (NULL, unicode, quotes and newlines, JSON with unicode and an unrounded 20-digit number,
  timestamps with offsets, `text[]` literals, `bytea`, the 2^53 bigint boundary), the foreign-key
  planner (order, cycles, missing parents), digest stability and discrimination, the SQL text
  round-trip, and an end-to-end copy into an in-memory SQLite built from the real 133-table DDL
  with an injected source reader, followed by `--verify`.
- `cargo test -p fr-db --test sqlite_schema`: 4 tests (table/column/type parity
  with `tables.json` and both schema files, index/FK references, full apply of both files plus
  insert/select per type, EE defaults, cross-file FK enforcement and partial-unique-index
  behaviour).

## Seeds

The integration-test fixtures live in `crates/fr-api/tests/sqlite/*.sql` and are written directly
in SQLite: timestamps are RFC 3339 UTC with milliseconds (the shape `format_timestamp` writes, so
string order stays time order), booleans are `0`/`1`, and JSON and arrays are JSON text. They were
first translated from the Postgres-era fixtures by a one-off generator, which was retired with the
Postgres test backend; they are edited by hand now. Each suite applies `0000_init.sql`, then
`0001_ee.sql`, then its seed, with foreign keys on.
