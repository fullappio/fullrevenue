import assert from 'node:assert/strict';
import test from 'node:test';
import { DatabaseSync } from 'node:sqlite';
import { readFileSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

import {
  HELP,
  MAX_SAFE_INTEGER,
  applySchema,
  buildSelectQuery,
  columnsOf,
  convertValue,
  copyDatabase,
  createRowDigest,
  digestRows,
  main,
  minifyJson,
  normalizePgType,
  openSqlTarget,
  openSqliteTarget,
  parseArgs,
  parseForeignKeys,
  parsePgArrayLiteral,
  pgTypeFromInformationSchema,
  planImportOrder,
  primaryKeyOf,
  quoteIdent,
  sqlLiteral,
  tableNames,
  toIsoUtc,
  toInteger,
  typeKind,
  verifyDatabase,
} from './import.mjs';

// ---------------------------------------------------------------------------------------------
// Type conversion
// ---------------------------------------------------------------------------------------------

test('text: unicode, quotes, newlines, embedded NUL-free payloads, NULL', () => {
  const text = 'Ünïcødé ✓ \'quoted\' "double"\nline 2\t— \\ backslash';
  assert.equal(convertValue('text', text, 't.c'), text);
  assert.equal(convertValue('text', null, 't.c'), null);
  assert.equal(convertValue('text', undefined, 't.c'), null);
  assert.equal(convertValue('uuid', '6F1C1B9E-0000-4000-8000-000000000001', 't.c'), '6F1C1B9E-0000-4000-8000-000000000001');
});

test('jsonb/json: compact JSON, unicode preserved, numbers not rounded', () => {
  assert.equal(minifyJson('{ "b" : 1, "a" : "é" }'), '{"b":1,"a":"é"}');
  assert.equal(
    convertValue('jsonb', '{ "k" : ["é", "✓"], "n" : 12345678901234567890 }', 't.c'),
    '{"k":["é","✓"],"n":12345678901234567890}',
  );
  assert.equal(convertValue('json', '[ ]', 't.c'), '[]');
  assert.equal(convertValue('jsonb', { a: 'é' }, 't.c'), '{"a":"é"}');
  assert.equal(convertValue('jsonb', null, 't.c'), null);
  assert.throws(() => convertValue('jsonb', '{oops}', 'users.data (id=1)'), /users\.data \(id=1\): invalid JSON/);
  assert.throws(() => minifyJson('{"unterminated'), /JSON/);
});

test('timestamptz/timestamp: RFC 3339 UTC, milliseconds, offsets applied, fraction truncated', () => {
  assert.equal(convertValue('timestamp with time zone', '2026-01-02 03:04:05.6789+00', 't.c'), '2026-01-02T03:04:05.678Z');
  assert.equal(convertValue('timestamp with time zone', '2026-01-02 03:04:05+02', 't.c'), '2026-01-02T01:04:05.000Z');
  assert.equal(convertValue('timestamp with time zone', '2026-01-02 03:04:05-05:30', 't.c'), '2026-01-02T08:34:05.000Z');
  assert.equal(convertValue('timestamp with time zone', '2026-01-02T03:04:05.1Z', 't.c'), '2026-01-02T03:04:05.100Z');
  assert.equal(convertValue('timestamp without time zone', '2026-01-02 03:04:05', 't.c'), '2026-01-02T03:04:05.000Z');
  assert.equal(convertValue('timestamptz', '2024-02-29 23:59:59.999999+00', 't.c'), '2024-02-29T23:59:59.999Z');
  assert.equal(toIsoUtc(new Date('2026-01-02T03:04:05.678Z'), 't.c'), '2026-01-02T03:04:05.678Z');
  assert.equal(convertValue('timestamp with time zone', null, 't.c'), null);
  assert.throws(() => toIsoUtc('yesterday', 't.c'), /cannot parse timestamp/);
  assert.throws(() => toIsoUtc('26-01-02 03:04:05', 't.c'), /cannot parse timestamp/);
  assert.throws(() => toIsoUtc('0026-01-02 03:04:05', 't.c'), /two-digit year/);
});

test('boolean -> 0/1', () => {
  assert.equal(convertValue('boolean', 't', 't.c'), 1);
  assert.equal(convertValue('boolean', 'f', 't.c'), 0);
  assert.equal(convertValue('boolean', 'true', 't.c'), 1);
  assert.equal(convertValue('boolean', 'FALSE', 't.c'), 0);
  assert.equal(convertValue('boolean', true, 't.c'), 1);
  assert.equal(convertValue('boolean', false, 't.c'), 0);
  assert.equal(convertValue('boolean', null, 't.c'), null);
  assert.throws(() => convertValue('boolean', 'yes', 't.c'), /expected a boolean/);
});

test('integer/bigint: numbers, boundary at 2^53, refusal with table/column/id', () => {
  assert.equal(convertValue('integer', '42', 't.c'), 42);
  assert.equal(convertValue('bigint', '-7', 't.c'), -7);
  assert.equal(toInteger(MAX_SAFE_INTEGER, 't.c'), 9007199254740992);
  assert.equal(toInteger('9007199254740992', 't.c'), 9007199254740992);
  assert.equal(toInteger('-9007199254740992', 't.c'), -9007199254740992);
  assert.throws(
    () => convertValue('bigint', '9007199254740993', 'chart_rollups.count (id=p1,2026-01-01)'),
    /chart_rollups\.count \(id=p1,2026-01-01\): 9007199254740993 is outside the ±2\^53 range/,
  );
  assert.throws(() => toInteger('-9007199254740993', 't.c'), /outside the ±2\^53 range/);
  assert.throws(() => toInteger('1.5', 't.c'), /expected an integer/);
});

test('double precision/numeric -> REAL, non-finite refused', () => {
  assert.equal(convertValue('double precision', '0.1', 't.c'), 0.1);
  assert.equal(convertValue('numeric', '-12.500', 't.c'), -12.5);
  assert.equal(convertValue('float8', '3', 't.c'), 3);
  assert.throws(() => convertValue('numeric', 'NaN', 't.c'), /not a finite SQLite REAL/);
  assert.throws(() => convertValue('double precision', '1e400', 't.c'), /not a finite SQLite REAL/);
  assert.throws(() => convertValue('numeric', '', 't.c'), /empty numeric value/);
});

test('bytea -> BLOB from Buffer and from \\x hex', () => {
  const fromHex = convertValue('bytea', '\\x00ff10', 't.c');
  assert.ok(Buffer.isBuffer(fromHex));
  assert.deepEqual([...fromHex], [0x00, 0xff, 0x10]);
  const fromBuffer = convertValue('bytea', Buffer.from([1, 2]), 't.c');
  assert.deepEqual([...fromBuffer], [1, 2]);
  assert.equal(convertValue('bytea', null, 't.c'), null);
  assert.throws(() => convertValue('bytea', 'not hex', 't.c'), /expected a .x-hex bytea/);
});

test('text[] -> JSON array text: empty, quotes, commas, NULL, empty string, escapes', () => {
  assert.equal(convertValue('text[]', '{}', 't.c'), '[]');
  assert.equal(convertValue('text[]', '{"a","b,c","NULL",""}', 't.c'), '["a","b,c","NULL",""]');
  assert.equal(convertValue('text[]', '{"a\\"b"}', 't.c'), '["a\\"b"]');
  assert.equal(convertValue('text[]', '{"a\\\\b"}', 't.c'), '["a\\\\b"]');
  assert.equal(convertValue('text[]', '{NULL,a}', 't.c'), '[null,"a"]');
  assert.equal(convertValue('text[]', '{"é","✓"}', 't.c'), '["é","✓"]');
  assert.equal(convertValue('text[]', '["already","json"]', 't.c'), '["already","json"]');
  assert.equal(convertValue('text[]', ['x', null], 't.c'), '["x",null]');
  assert.equal(convertValue('text[]', null, 't.c'), null);
  assert.deepEqual(parsePgArrayLiteral('{{1,2},{3,4}}'), [['1', '2'], ['3', '4']]);
  assert.throws(() => convertValue('text[]', '{unterminated', 't.c'), /invalid Postgres array literal/);
});

test('type normalisation from information_schema rows', () => {
  assert.equal(pgTypeFromInformationSchema({ data_type: 'ARRAY', udt_name: '_text' }), 'text[]');
  assert.equal(pgTypeFromInformationSchema({ data_type: 'timestamp with time zone', udt_name: 'timestamptz' }), 'timestamp with time zone');
  assert.equal(pgTypeFromInformationSchema({ data_type: 'character varying', udt_name: 'varchar' }), 'character varying');
  assert.equal(typeKind('text[]'), 'array');
  assert.equal(typeKind('timestamp with time zone'), 'timestamp');
  assert.equal(typeKind('character varying'), 'text');
  assert.equal(typeKind('double precision'), 'float');
  assert.equal(typeKind('uuid'), 'text');
  assert.equal(normalizePgType('Timestamp  With Time Zone'), 'timestamp with time zone');
  assert.throws(() => typeKind('interval'), /unsupported Postgres type/);
});

// ---------------------------------------------------------------------------------------------
// Foreign-key planner
// ---------------------------------------------------------------------------------------------

test('FK planner: parents before children, alphabetical tie-break', () => {
  const edges = new Map([
    ['apps', new Set(['projects'])],
    ['projects', new Set(['users'])],
    ['zeta', new Set()],
  ]);
  const { order, cycles, missing } = planImportOrder(edges, ['apps', 'projects', 'users', 'zeta']);
  assert.deepEqual(order, ['users', 'projects', 'apps', 'zeta']);
  assert.deepEqual(cycles, []);
  assert.equal(missing.size, 0);
});

test('FK planner: cycles are reported with the path, not silently ordered', () => {
  const edges = new Map([
    ['a', new Set(['b'])],
    ['b', new Set(['c'])],
    ['c', new Set(['a'])],
  ]);
  assert.throws(() => planImportOrder(edges, ['a', 'b', 'c']), /foreign-key cycle between tables: (a|b|c) -> /);
});

test('FK planner: self-reference is not a cycle; missing parents are reported for a subset', () => {
  const edges = new Map([
    ['nodes', new Set(['nodes'])],
    ['apps', new Set(['projects'])],
  ]);
  assert.deepEqual(planImportOrder(edges, ['nodes', 'apps']).order, ['apps', 'nodes']);
  const subset = planImportOrder(edges, ['apps']);
  assert.deepEqual([...subset.missing.get('apps')], ['projects']);
  assert.deepEqual(subset.order, ['apps']);
});

test('parseForeignKeys reads both inline and table constraints', () => {
  const sql = `
    CREATE TABLE "users" (
      "id" TEXT NOT NULL,
      "note" TEXT DEFAULT 'a ) b',
      PRIMARY KEY ("id")
    );
    CREATE TABLE "projects" (
      "id" TEXT NOT NULL,
      "owner" TEXT,
      CONSTRAINT "p_owner" FOREIGN KEY ("owner") REFERENCES "users" ("id") ON DELETE SET NULL
    );
    CREATE TABLE "apps" ("id" TEXT, "project_id" TEXT REFERENCES "projects" ("id"));
  `;
  const edges = parseForeignKeys(sql);
  assert.deepEqual([...edges.get('projects')], ['users']);
  assert.deepEqual([...edges.get('apps')], ['projects']);
  assert.equal(edges.get('users'), undefined);
});

test('paged SELECT: cast per key column, COLLATE only on text, deterministic order', () => {
  const columns = [
    { name: 'project_id', pg: 'text' },
    { name: 'count', pg: 'bigint' },
    { name: 'at', pg: 'timestamp with time zone' },
  ];
  const first = buildSelectQuery({ table: 'rollups', columns, pk: ['project_id', 'count'], limit: 50 });
  assert.equal(
    first.text,
    'SELECT "project_id","count","at" FROM "public"."rollups" ORDER BY "project_id" COLLATE "C", "count" LIMIT $1',
  );
  assert.deepEqual(first.values, [50]);
  const next = buildSelectQuery({
    table: 'rollups',
    columns,
    pk: ['project_id', 'count'],
    limit: 50,
    after: ['p1', '7'],
    where: 'count > 0',
  });
  assert.equal(
    next.text,
    'SELECT "project_id","count","at" FROM "public"."rollups" WHERE (count > 0) AND ' +
      '(("project_id" COLLATE "C" > $1::text) OR ' +
      '("project_id" COLLATE "C" = $2::text AND "count" > $3::bigint)) ' +
      'ORDER BY "project_id" COLLATE "C", "count" LIMIT $4',
  );
  assert.deepEqual(next.values, ['p1', 'p1', '7', 50]);
});

// ---------------------------------------------------------------------------------------------
// Digest and SQL rendering
// ---------------------------------------------------------------------------------------------

test('digest: stable, order-sensitive, and type/NULL sensitive', () => {
  const rows = [
    [1, 'a', 'é'],
    [2, null, ''],
    [3, '0', 0],
  ];
  assert.equal(digestRows(rows), digestRows(rows.map((row) => [...row])));
  assert.notEqual(digestRows(rows), digestRows([...rows].reverse()));
  assert.notEqual(digestRows([[null]]), digestRows([['']]));
  assert.notEqual(digestRows([[0]]), digestRows([['0']]));
  assert.notEqual(digestRows([[Buffer.from([1])]]), digestRows([[Buffer.from([2])]]));
  const digest = createRowDigest();
  digest.update([1, 'é']);
  assert.match(digest.digest(), /^[0-9a-f]{64}$/);
});

test('SQL literals quote strings, blobs, numbers and NULL', () => {
  assert.equal(sqlLiteral("O'Brien\nline"), "'O''Brien\nline'");
  assert.equal(sqlLiteral('é ✓'), "'é ✓'");
  assert.equal(sqlLiteral(null), 'NULL');
  assert.equal(sqlLiteral(1.5), '1.5');
  assert.equal(sqlLiteral(Buffer.from([0, 255])), "X'00ff'");
  assert.equal(quoteIdent('a"b'), '"a""b"');
});

// ---------------------------------------------------------------------------------------------
// End-to-end: real schema, in-memory SQLite, injected source rows
// ---------------------------------------------------------------------------------------------

function rawForType(pg, seed) {
  const kind = typeKind(pg);
  switch (kind) {
    case 'boolean':
      return 't';
    case 'integer':
    case 'bigint':
      return String(seed);
    case 'float':
    case 'numeric':
      return '1.25';
    case 'timestamp':
      return '2026-01-02 03:04:05.6789+00';
    case 'json':
      return '{ "v" : 1 }';
    case 'array':
      return '{"x","y z"}';
    case 'bytea':
      return '\\x00ff';
    case 'date':
      return '2026-01-02';
    case 'time':
      return '03:04:05';
    default:
      return `v_${seed}`;
  }
}

function makeRow(table, overrides, seed) {
  const row = {};
  for (const column of columnsOf(table)) {
    row[column.name] = rawForType(column.pg, seed);
  }
  return { ...row, ...overrides };
}

/** A source reader over in-memory rows; behaves like the Postgres text protocol (strings/null). */
class FakeSource {
  constructor(rowsByTable = {}, filters = {}) {
    this.rows = rowsByTable;
    this.filters = filters;
  }

  async tables() {
    return tableNames().map((name) => ({
      name,
      columns: columnsOf(name).map((column) => ({ name: column.name, pg: column.pg })),
      primaryKey: primaryKeyOf(name),
    }));
  }

  rowsFor(table, where) {
    const rows = this.rows[table] ?? [];
    const filter = where ? this.filters[table] : undefined;
    return filter ? rows.filter(filter) : rows;
  }

  async count(table, { where } = {}) {
    return this.rowsFor(table, where).length;
  }

  async fetchRows(table, { columns, pk, limit, after, where }) {
    const rows = this.rowsFor(table, where)
      .slice()
      .sort((a, b) => {
        for (const key of pk) {
          const column = columnsOf(table).find((c) => c.name === key);
          const cmp = compareRaw(column.pg, a[key], b[key]);
          if (cmp !== 0) return cmp;
        }
        return 0;
      });
    let start = 0;
    if (after) {
      start = rows.findIndex((row) => pk.every((key, index) => compareRaw(pkType(table, key), row[key], after[index]) > 0));
      if (start === -1) return [];
    }
    return rows.slice(start, start + limit).map((row) => columns.map((column) => row[column.name] ?? null));
  }
}

function pkType(table, column) {
  return columnsOf(table).find((c) => c.name === column).pg;
}

function compareRaw(pg, a, b) {
  const kind = typeKind(pg);
  if (kind === 'integer' || kind === 'bigint' || kind === 'float' || kind === 'numeric') {
    return Number(a) - Number(b);
  }
  if (kind === 'timestamp') return toIsoUtc(a).localeCompare(toIsoUtc(b));
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

function fixtureRows() {
  const users = [
    makeRow('users', {
      id: 'u1',
      email: 'a@example.com',
      name: "O'Brien\nsecond line",
      alert_emails: 't',
      created_at: '2026-01-02 03:04:05.6789+00',
    }, 1),
    makeRow('users', { id: 'u2', email: 'b@example.com', name: 'üñî', alert_emails: 'f' }, 2),
  ];
  const projects = [
    makeRow('projects', {
      id: 'p1',
      owner_user_id: 'u1',
      sandbox_testers: '{"a","b,c","NULL",""}',
      refund_settings: '{ "auto" : true }',
    }, 1),
    makeRow('projects', { id: 'p2', owner_user_id: 'u2', sandbox_testers: '{}', refund_settings: null }, 2),
  ];
  const apps = [
    makeRow('apps', { id: 'a1', project_id: 'p1', credentials: '{ "k" : "é" }', secret_hints: '{}' }, 1),
    makeRow('apps', { id: 'a2', project_id: 'p2', credentials: '{}', secret_hints: '{"s":"v"}' }, 2),
  ];
  return { users, projects, apps };
}

function openDatabase() {
  const db = new DatabaseSync(':memory:');
  applySchema(db);
  return db;
}

test('end-to-end: real schema, FK order, conversions, batch transactions, verification', async () => {
  const db = openDatabase();
  const source = new FakeSource(fixtureRows());
  const result = await copyDatabase({
    source,
    target: openSqliteTarget(db),
    batchSize: 1, // one transaction per row, exercising keyset pagination
    log: () => {},
  });

  assert.equal(result.copied, 6);
  const order = result.order;
  assert.ok(order.indexOf('users') < order.indexOf('projects'), 'users before projects');
  assert.ok(order.indexOf('projects') < order.indexOf('apps'), 'projects before apps');
  assert.equal(order.length, 133);

  const app = db.prepare('SELECT * FROM apps WHERE id = ?').get('a1');
  assert.equal(app.credentials, '{"k":"é"}');
  assert.equal(app.project_id, 'p1');

  const project = db.prepare('SELECT * FROM projects WHERE id = ?').get('p1');
  assert.equal(project.sandbox_testers, '["a","b,c","NULL",""]');
  assert.equal(project.refund_settings, '{"auto":true}');
  assert.equal(project.created_at, '2026-01-02T03:04:05.678Z');

  const user = db.prepare('SELECT * FROM users WHERE id = ?').get('u1');
  assert.equal(user.alert_emails, 1);
  assert.equal(user.name, "O'Brien\nsecond line");
  assert.equal(db.prepare('SELECT alert_emails FROM users WHERE id = ?').get('u2').alert_emails, 0);

  const report = await verifyDatabase({ source, db, batchSize: 7, log: () => {} });
  assert.equal(report.length, 133);
  assert.deepEqual(
    report.filter((row) => !row.ok).map((row) => row.table),
    [],
  );
  assert.equal(report.find((row) => row.table === 'apps').sourceRows, 2);

  db.prepare("UPDATE users SET name = 'tampered' WHERE id = 'u1'").run();
  const tampered = await verifyDatabase({ source, db, tables: ['users'], log: () => {} });
  assert.equal(tampered[0].ok, false);
  assert.match(tampered[0].problem, /digest differs/);
  assert.notEqual(tampered[0].sourceDigest, tampered[0].targetDigest);
  db.close();
});

test('end-to-end: target foreign keys are enforced', async () => {
  const db = openDatabase();
  const source = new FakeSource({
    apps: [makeRow('apps', { id: 'a1', project_id: 'missing', credentials: '{}', secret_hints: '{}' }, 1)],
  });
  await assert.rejects(
    copyDatabase({
      source,
      target: openSqliteTarget(db),
      tables: ['apps'],
      skipSchemaCheck: true,
      log: () => {},
    }),
    /FOREIGN KEY constraint failed/,
  );
  // The failed batch was rolled back, so the table is still empty.
  assert.equal(db.prepare('SELECT count(*) AS n FROM apps').get().n, 0);
  db.close();
});

test('end-to-end: --where filters only the tables that have the column', async () => {
  const db = openDatabase();
  const source = new FakeSource(fixtureRows(), { apps: (row) => row.project_id === 'p1' });
  const result = await copyDatabase({
    source,
    target: openSqliteTarget(db),
    tables: ['users', 'projects', 'apps'],
    where: "project_id in ('p1')",
    skipSchemaCheck: true,
    log: () => {},
  });
  assert.deepEqual(result.order, ['users', 'projects', 'apps']);
  assert.equal(result.copied, 5, '2 users + 2 projects (unfiltered) + 1 app (filtered)');
  assert.equal(db.prepare('SELECT count(*) AS n FROM apps').get().n, 1);
  assert.equal(db.prepare('SELECT project_id FROM apps').get().project_id, 'p1');
  db.close();
});

test('SQL text target: escapes values and reloads into SQLite', async () => {
  const file = join(tmpdir(), `fullrevenue-import-${process.pid}.sql`);
  try {
    const source = new FakeSource(fixtureRows());
    const sqlTarget = openSqlTarget(file);
    await copyDatabase({
      source,
      target: sqlTarget,
      tables: ['users', 'projects', 'apps'],
      batchSize: 2,
      skipSchemaCheck: true,
      log: () => {},
    });
    assert.equal(sqlTarget.rowCount, 6);
    const sql = readFileSync(file, 'utf8');
    assert.match(sql, /^INSERT INTO "users" \("alert_emails",/);
    assert.ok(sql.includes("'O''Brien\nsecond line'"), 'quotes and newlines escaped');
    assert.ok(sql.includes('é'), 'unicode kept as UTF-8');

    const db = openDatabase();
    db.exec(sql);
    const report = await verifyDatabase({ source, db, tables: ['users', 'projects', 'apps'], log: () => {} });
    assert.deepEqual(report.filter((row) => !row.ok).map((row) => row.table), []);
    db.close();
  } finally {
    unlinkSync(file);
  }
});

test('dry run writes nothing and still counts rows', async () => {
  const source = new FakeSource(fixtureRows());
  const result = await copyDatabase({
    source,
    target: {
      kind: 'sqlite',
      writeBatch() {
        throw new Error('dry run must not write');
      },
    },
    dryRun: true,
    log: () => {},
  });
  assert.equal(result.dryRun, true);
  assert.equal(result.copied, 0);
  assert.equal(result.tables.find((row) => row.table === 'apps').total, 2);
});

test('source schema drift is refused before writing', async () => {
  const source = new FakeSource({});
  source.tables = async () =>
    (await FakeSource.prototype.tables.call(source)).filter((table) => table.name !== 'users');
  const db = openDatabase();
  await assert.rejects(
    copyDatabase({ source, target: openSqliteTarget(db), log: () => {} }),
    /source schema does not match[\s\S]*table users is missing in the source/,
  );
  assert.equal(db.prepare("SELECT count(*) AS n FROM sqlite_master WHERE type='table'").get().n, 133);
  db.close();
});

test('schema application refuses a non-empty database (protects --keep-schema users)', () => {
  const db = new DatabaseSync(':memory:');
  db.exec('CREATE TABLE "x" ("id" TEXT)');
  assert.throws(() => applySchema(db), /already contains 1 table/);
  db.close();
});

test('--help documents every flag', async () => {
  for (const flag of [
    '--sql',
    '--keep-schema',
    '--skip-schema-check',
    '--tables',
    '--exclude',
    '--where',
    '--from-table',
    '--batch',
    '--dry-run',
    '--verify',
    '--verify-only',
    '--help',
    'SOURCE_DATABASE_URL',
    'TARGET_SQLITE',
  ]) {
    assert.ok(HELP.includes(flag), `help mentions ${flag}`);
  }
  const chunks = [];
  const code = await main(['--help'], { log: (line) => chunks.push(line) });
  assert.equal(code, 0);
  assert.equal(chunks.length, 0, 'help goes to stdout, not the progress log');
});

test('argument parsing: defaults, lists, unknown flag', async () => {
  const options = parseArgs(['--tables', 'users, projects', '--exclude', 'ee_org_members', '--batch', '25']);
  assert.deepEqual(options.tables, ['users', 'projects']);
  assert.deepEqual(options.exclude, ['ee_org_members']);
  assert.equal(options.batchSize, 25);
  assert.equal(options.verify, false);
  const verifyOnly = parseArgs(['--verify-only']);
  assert.equal(verifyOnly.verify, true);
  assert.equal(verifyOnly.verifyOnly, true);
  assert.equal(await main(['--nope'], { log: () => {} }), 2);
});