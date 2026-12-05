#!/usr/bin/env node
// Postgres -> SQLite/D1 data importer.
//
// Copies an existing FullRevenue Postgres database (133 tables) into the SQLite schema emitted by
// `tools/d1/schema.mjs`, either into a local SQLite file (`node:sqlite`) or as SQL text for
// `wrangler d1 execute --file`.
//
// The copy is driven by the declared Postgres types (`information_schema.columns`), never by
// JavaScript coercion: values are read as raw Postgres text output and converted column by column.
// See `tools/d1/README.md` ("Importing Postgres data") for the flip procedure and the type table.
//
// Tests: `node --test tools/d1/import.test.mjs` (no database, no network).

import { createHash } from 'node:crypto';
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '..', '..');

export const SCHEMA_FILES = [
  resolve(ROOT, 'packages/db/migrations-sqlite/0000_init.sql'),
  resolve(ROOT, 'packages/db/migrations-sqlite/0001_ee.sql'),
];
export const MANIFEST_FILE = resolve(HERE, 'tables.json');

export const MAX_SAFE_INTEGER = 9007199254740992n; // 2^53, the last exactly representable integer

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

let manifestCache = null;

export function loadManifest() {
  if (!manifestCache) manifestCache = JSON.parse(readFileSync(MANIFEST_FILE, 'utf8'));
  return manifestCache;
}

/** Column names of a table, in manifest (= schema) order. */
export function columnsOf(table, manifest = loadManifest()) {
  const t = manifest.tables[table];
  if (!t) throw new Error(`unknown table "${table}"`);
  return Object.entries(t.columns).map(([name, col]) => ({ name, ...col }));
}

/** Primary-key column names, in key order. Every table in this schema has one. */
export function primaryKeyOf(table, manifest = loadManifest()) {
  return columnsOf(table, manifest)
    .filter((c) => c.primaryKey)
    .map((c) => c.name);
}

export function tableNames(manifest = loadManifest()) {
  return Object.keys(manifest.tables);
}

// ---------------------------------------------------------------------------------------------
// Postgres type classification
// ---------------------------------------------------------------------------------------------

const UDT_KIND = {
  text: 'text',
  varchar: 'text',
  bpchar: 'text',
  citext: 'text',
  name: 'text',
  int2: 'integer',
  int4: 'integer',
  int8: 'bigint',
  float4: 'float',
  float8: 'float',
  numeric: 'numeric',
  money: 'numeric',
  bool: 'boolean',
  timestamptz: 'timestamp',
  timestamp: 'timestamp',
  jsonb: 'json',
  json: 'json',
  bytea: 'bytea',
  uuid: 'text',
  date: 'date',
  time: 'time',
  timetz: 'time',
};

/**
 * Normalise a declared Postgres type to one of the kinds this importer understands.
 * Accepts either an `information_schema.columns` row or a plain type name ("text", "text[]",
 * "timestamp with time zone", ...).
 */
export function normalizePgType(type) {
  let name;
  if (type && typeof type === 'object') {
    if (type.data_type === 'ARRAY') {
      name = `${type.udt_name.replace(/^_/, '')}[]`;
    } else {
      name = UDT_KIND[type.udt_name] ? type.udt_name : type.data_type;
    }
  } else {
    name = String(type);
  }
  return String(name).trim().toLowerCase().replace(/\s+/g, ' ');
}

/** Base kind for a declared type: text, integer, bigint, float, numeric, boolean, timestamp,
 *  json, bytea, date, time or array. Throws for anything else. */
export function typeKind(pgType) {
  const name = normalizePgType(pgType);
  if (name.endsWith('[]')) return 'array';
  if (UDT_KIND[name]) return UDT_KIND[name];
  const aliases = {
    'character varying': 'text',
    character: 'text',
    varchar: 'text',
    text: 'text',
    integer: 'integer',
    smallint: 'integer',
    bigint: 'bigint',
    boolean: 'boolean',
    'double precision': 'float',
    real: 'float',
    'timestamp with time zone': 'timestamp',
    'timestamp without time zone': 'timestamp',
    'time with time zone': 'time',
    'time without time zone': 'time',
    decimal: 'numeric',
    jsonb: 'json',
    json: 'json',
  };
  if (aliases[name]) return aliases[name];
  if (name === 'array') return 'array';
  throw new Error(`unsupported Postgres type "${pgType}"`);
}

/** Element kind of an array type ("text[]" -> text). */
export function arrayElementType(pgType) {
  const name = normalizePgType(pgType);
  if (!name.endsWith('[]')) throw new Error(`not an array type: "${pgType}"`);
  return name.slice(0, -2);
}

// ---------------------------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------------------------

/**
 * Validate JSON text and remove insignificant whitespace without re-serialising it.
 * Number tokens are preserved byte for byte: `JSON.parse`/`JSON.stringify` would round a
 * `jsonb` number above 2^53 (or a high-precision numeric) to the nearest double.
 */
export function minifyJson(text) {
  JSON.parse(text); // validates; the parsed value is deliberately not used
  let out = '';
  let i = 0;
  let inString = false;
  while (i < text.length) {
    const ch = text[i];
    if (inString) {
      out += ch;
      if (ch === '\\') {
        if (i + 1 >= text.length) throw new Error('unterminated escape in JSON string');
        out += text[i + 1];
        i += 2;
        continue;
      }
      if (ch === '"') inString = false;
      i += 1;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === ' ' || ch === '\n' || ch === '\r' || ch === '\t') {
      i += 1;
      continue;
    }
    out += ch;
    i += 1;
  }
  if (inString) throw new Error('unterminated JSON string');
  return out;
}

// ---------------------------------------------------------------------------------------------
// Postgres array literals
// ---------------------------------------------------------------------------------------------

/**
 * Parse a Postgres array literal (`{a,"b,c",NULL}`, `{}`, `{{1,2},{3,4}}`) into a JS array.
 * Quoted elements are always strings ("NULL" in quotes stays the string "NULL"); unquoted NULL is
 * null; backslash escapes the next character.
 */
export function parsePgArrayLiteral(text) {
  let i = 0;
  const fail = (why) => {
    throw new Error(`invalid Postgres array literal (${why} at offset ${i}): ${JSON.stringify(text)}`);
  };
  const parseArray = () => {
    if (text[i] !== '{') return fail('expected {');
    i += 1;
    const out = [];
    if (text[i] === '}') {
      i += 1;
      return out;
    }
    for (;;) {
      if (i >= text.length) fail('unterminated array');
      if (text[i] === '{') {
        out.push(parseArray());
      } else if (text[i] === '"') {
        i += 1;
        let value = '';
        for (;;) {
          if (i >= text.length) fail('unterminated quoted element');
          const ch = text[i];
          if (ch === '\\') {
            if (i + 1 >= text.length) fail('dangling backslash');
            value += text[i + 1];
            i += 2;
            continue;
          }
          if (ch === '"') {
            i += 1;
            break;
          }
          value += ch;
          i += 1;
        }
        out.push(value);
      } else {
        let value = '';
        while (i < text.length && text[i] !== ',' && text[i] !== '}') {
          if (text[i] === '\\') {
            if (i + 1 >= text.length) fail('dangling backslash');
            value += text[i + 1];
            i += 2;
            continue;
          }
          value += text[i];
          i += 1;
        }
        out.push(value.toUpperCase() === 'NULL' ? null : value);
      }
      if (text[i] === ',') {
        i += 1;
        continue;
      }
      if (text[i] === '}') {
        i += 1;
        return out;
      }
      fail('expected , or }');
    }
  };
  const value = parseArray();
  if (i !== text.length) fail('trailing characters');
  return value;
}

/** Convert an array value (Postgres literal, JSON text or JS array) to JSON array text. */
export function toJsonArray(value, path = 'value') {
  if (Array.isArray(value)) {
    const clean = value.map((v) => (v === null || v === undefined ? null : String(v)));
    return JSON.stringify(clean);
  }
  if (typeof value !== 'string') {
    throw new Error(`${path}: expected an array, got ${typeof value}`);
  }
  const text = value.trim();
  if (text.startsWith('[')) return minifyJson(text);
  if (text.startsWith('{')) return JSON.stringify(parsePgArrayLiteral(text));
  throw new Error(`${path}: expected a Postgres array literal, got ${JSON.stringify(value)}`);
}

// ---------------------------------------------------------------------------------------------
// Scalars
// ---------------------------------------------------------------------------------------------

const TIMESTAMP_RE =
  /^(\d{4,})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|[+-]\d{2}(?::?\d{2})?)?$/;

/**
 * Convert a timestamp to RFC 3339 UTC with exactly three fractional digits and a trailing Z.
 * - a `Date` uses `toISOString()`;
 * - text from Postgres (`2026-01-01 00:00:00.123456+02`) is parsed and the offset applied;
 * - `timestamp without time zone` has no offset and is taken as UTC (that is how fr-db writes it);
 * - fractional digits beyond milliseconds are truncated, never rounded.
 */
export function toIsoUtc(value, path = 'value') {
  if (value instanceof Date) {
    if (Number.isNaN(value.getTime())) throw new Error(`${path}: invalid Date`);
    return value.toISOString();
  }
  if (typeof value !== 'string') {
    throw new Error(`${path}: expected a timestamp string, got ${typeof value}`);
  }
  const text = value.trim();
  const m = TIMESTAMP_RE.exec(text);
  if (!m) throw new Error(`${path}: cannot parse timestamp ${JSON.stringify(value)}`);
  const [, yearText, month, day, hour, minute, second, fraction, zone] = m;
  const year = Number(yearText);
  if (year < 100) throw new Error(`${path}: refusing two-digit year in ${JSON.stringify(value)}`);
  const ms = fraction ? Number(`${fraction}000`.slice(0, 3)) : 0;
  let epoch = Date.UTC(year, Number(month) - 1, Number(day), Number(hour), Number(minute), Number(second), ms);
  if (zone && zone !== 'Z') {
    const sign = zone[0] === '-' ? -1 : 1;
    const digits = zone.slice(1).replace(':', '');
    const offsetHours = Number(digits.slice(0, 2));
    const offsetMinutes = digits.length > 2 ? Number(digits.slice(2, 4)) : 0;
    epoch -= sign * (offsetHours * 60 + offsetMinutes) * 60000;
  }
  const date = new Date(epoch);
  if (Number.isNaN(date.getTime())) throw new Error(`${path}: timestamp out of range ${JSON.stringify(value)}`);
  return date.toISOString();
}

/** Convert to a SQLite INTEGER (a JS number), refusing anything outside ±2^53. */
export function toInteger(value, path = 'value') {
  let text;
  if (typeof value === 'bigint') text = value.toString();
  else if (typeof value === 'number') {
    if (!Number.isInteger(value)) throw new Error(`${path}: expected an integer, got ${value}`);
    if (!Number.isSafeInteger(value)) {
      throw new Error(
        `${path}: ${value} is outside the ±2^53 range SQLite can store exactly; ` +
          'refusing to import a silently rounded value',
      );
    }
    return value;
  } else if (typeof value === 'string') text = value.trim();
  else throw new Error(`${path}: expected an integer, got ${typeof value}`);
  if (!/^-?\d+$/.test(text)) throw new Error(`${path}: expected an integer, got ${JSON.stringify(value)}`);
  const parsed = BigInt(text);
  if (parsed > MAX_SAFE_INTEGER || parsed < -MAX_SAFE_INTEGER) {
    throw new Error(
      `${path}: ${text} is outside the ±2^53 range SQLite can store exactly; ` +
        'refusing to import a silently rounded value',
    );
  }
  return Number(parsed);
}

/**
 * Convert a floating-point or numeric value to a SQLite REAL (a JS number). SQLite has no decimal
 * type, so `numeric` digits beyond IEEE-754 double precision are lost; a value that becomes
 * NaN/Infinity is refused instead of being stored as a string.
 */
export function toReal(value, path = 'value') {
  let number;
  if (typeof value === 'number') number = value;
  else if (typeof value === 'string') {
    const text = value.trim();
    if (text === '') throw new Error(`${path}: empty numeric value`);
    number = Number(text);
  } else if (typeof value === 'bigint') number = Number(value);
  else throw new Error(`${path}: expected a number, got ${typeof value}`);
  if (!Number.isFinite(number)) {
    throw new Error(`${path}: ${JSON.stringify(value)} is not a finite SQLite REAL (numeric precision loss)`);
  }
  return number;
}

/** Convert a boolean (Postgres text `t`/`f`, a JS boolean, or 0/1) to 0/1. */
export function toBoolean(value, path = 'value') {
  if (typeof value === 'boolean') return value ? 1 : 0;
  if (typeof value === 'number') {
    if (value === 0) return 0;
    if (value === 1) return 1;
  }
  const text = String(value).trim().toLowerCase();
  if (text === 't' || text === 'true' || text === '1') return 1;
  if (text === 'f' || text === 'false' || text === '0') return 0;
  throw new Error(`${path}: expected a boolean, got ${JSON.stringify(value)}`);
}

/** Convert `bytea` (Buffer from pg, or Postgres `\x…` hex text) to a Buffer. */
export function toBlob(value, path = 'value') {
  if (value instanceof Uint8Array) return Buffer.from(value);
  if (typeof value === 'string') {
    if (!/^\\x(?:[0-9a-fA-F]{2})*$/.test(value)) {
      throw new Error(`${path}: expected a \\x-hex bytea value, got ${JSON.stringify(value.slice(0, 40))}`);
    }
    return Buffer.from(value.slice(2), 'hex');
  }
  throw new Error(`${path}: expected bytes, got ${typeof value}`);
}

/**
 * Convert one raw Postgres value to the value SQLite/D1 stores for that column.
 * `null`/`undefined` stay null (SQL NULL).
 * @param {string} pgType declared Postgres type
 * @param {*} value raw value
 * @param {string} path `table.column` or `table.column (id=…)` for error messages
 */
export function convertValue(pgType, value, path = 'value') {
  if (value === null || value === undefined) return null;
  const kind = typeKind(pgType);
  switch (kind) {
    case 'text':
    case 'date':
    case 'time':
      if (typeof value === 'string') return value;
      if (value instanceof Date) {
        // node-postgres builds a `date` from local calendar fields, so use the same fields.
        if (kind === 'date') {
          const pad = (n) => String(n).padStart(2, '0');
          return `${value.getFullYear()}-${pad(value.getMonth() + 1)}-${pad(value.getDate())}`;
        }
        return toIsoUtc(value, path);
      }
      return String(value);
    case 'integer':
      return toInteger(value, path);
    case 'bigint':
      return toInteger(value, path);
    case 'float':
    case 'numeric':
      return toReal(value, path);
    case 'boolean':
      return toBoolean(value, path);
    case 'timestamp':
      return toIsoUtc(value, path);
    case 'json': {
      if (typeof value === 'string') {
        try {
          return minifyJson(value);
        } catch (error) {
          throw new Error(`${path}: invalid JSON: ${error.message}`);
        }
      }
      if (typeof value === 'object') return JSON.stringify(value);
      if (typeof value === 'number' || typeof value === 'boolean') return JSON.stringify(value);
      throw new Error(`${path}: expected JSON, got ${typeof value}`);
    }
    case 'bytea':
      return toBlob(value, path);
    case 'array': {
      try {
        return toJsonArray(value, path);
      } catch (error) {
        throw new Error(`${path}: ${error.message}`);
      }
    }
    default:
      throw new Error(`${path}: unsupported Postgres type "${pgType}"`);
  }
}

/** Convert a raw row (array, in column order) and label errors with the table and primary key. */
export function convertRow(table, columns, rawValues, pkIndexes) {
  const id =
    pkIndexes.length === 0
      ? '?'
      : pkIndexes
          .map((index) => (rawValues[index] === null ? 'null' : String(rawValues[index])))
          .join(',');
  return columns.map((column, index) =>
    convertValue(column.pg, rawValues[index], `${table}.${column.name} (id=${id})`),
  );
}

// ---------------------------------------------------------------------------------------------
// Foreign-key graph and import order
// ---------------------------------------------------------------------------------------------

/** Extract table -> referenced tables from SQL DDL. Self-references are kept (they are not cycles). */
export function parseForeignKeys(sql) {
  const edges = new Map();
  const createRe = /CREATE TABLE\s+"((?:[^"]|"")+)"\s*\(/g;
  let match;
  while ((match = createRe.exec(sql))) {
    const table = match[1];
    let depth = 1;
    let i = createRe.lastIndex;
    let quote = null;
    while (i < sql.length && depth > 0) {
      const ch = sql[i];
      if (quote) {
        if (ch === quote) {
          if (quote === "'" && sql[i + 1] === "'") {
            i += 2;
            continue;
          }
          quote = null;
        } else if (ch === '\\' && quote === "'") {
          i += 2;
          continue;
        }
        i += 1;
        continue;
      }
      if (ch === "'") quote = "'";
      else if (ch === '"') quote = '"';
      else if (ch === '(') depth += 1;
      else if (ch === ')') depth -= 1;
      i += 1;
    }
    const block = sql.slice(createRe.lastIndex, i);
    const refs = edges.get(table) ?? new Set();
    for (const ref of block.matchAll(/REFERENCES\s+"((?:[^"]|"")+)"\s*\(/g)) refs.add(ref[1].replace(/""/g, '"'));
    if (refs.size > 0) edges.set(table, refs);
  }
  return edges;
}

/**
 * Order tables so a referenced table comes before its referrers (alphabetical tie-break).
 * Returns { order, cycles, missing }: `cycles` lists tables that could not be ordered, and
 * `missing` lists dependencies that are outside `tables` (a partial selection).
 */
export function planImportOrder(edges, tables, { allowCycles = false } = {}) {
  const names = [...new Set(tables)].sort();
  const selected = new Set(names);
  const deps = new Map(names.map((name) => [name, new Set()]));
  const missing = new Map();
  for (const name of names) {
    for (const dep of edges.get(name) ?? []) {
      if (dep === name) continue;
      if (selected.has(dep)) deps.get(name).add(dep);
      else {
        if (!missing.has(name)) missing.set(name, new Set());
        missing.get(name).add(dep);
      }
    }
  }

  const order = [];
  const ready = names.filter((name) => deps.get(name).size === 0);
  while (ready.length > 0) {
    ready.sort();
    const name = ready.shift();
    order.push(name);
    for (const [other, otherDeps] of deps) {
      if (otherDeps.delete(name) && otherDeps.size === 0) ready.push(other);
    }
  }

  const cycles = names.filter((name) => !order.includes(name));
  if (cycles.length > 0 && !allowCycles) {
    const cycle = findCycle(deps, cycles[0]);
    throw new Error(`foreign-key cycle between tables: ${cycle.join(' -> ')}`);
  }
  return { order, cycles, missing };
}

function findCycle(deps, start) {
  const path = [];
  const seen = new Map();
  const walk = (node) => {
    if (seen.has(node)) {
      const at = seen.get(node);
      return [...path.slice(at), node];
    }
    seen.set(node, path.length);
    path.push(node);
    for (const dep of deps.get(node) ?? []) {
      if (!deps.has(dep)) continue;
      const found = walk(dep);
      if (found) return found;
    }
    path.pop();
    return null;
  };
  return walk(start) ?? [start, start];
}

// ---------------------------------------------------------------------------------------------
// Deterministic row digest (verification)
// ---------------------------------------------------------------------------------------------

function encodeForDigest(value) {
  if (value === null || value === undefined) return 'n;';
  if (typeof value === 'string') return `s${value.length}:${value};`;
  if (typeof value === 'number') return `d${String(value)};`;
  if (typeof value === 'bigint') return `d${value.toString()};`;
  if (value instanceof Uint8Array) return `b${Buffer.from(value).toString('hex')};`;
  if (typeof value === 'boolean') return `d${value ? 1 : 0};`;
  throw new Error(`cannot digest value of type ${typeof value}`);
}

/** Incremental sha256 over length-tagged values, so NULL, "", 0 and "0" stay distinct. */
export function createRowDigest() {
  const hash = createHash('sha256');
  hash.update('fullrevenue-import-digest-v1\n');
  return {
    update(values) {
      for (const value of values) hash.update(encodeForDigest(value));
      hash.update('\n');
    },
    digest() {
      return hash.digest('hex');
    },
  };
}

/** Digest of a complete table given rows as arrays in column order. */
export function digestRows(rows) {
  const digest = createRowDigest();
  for (const row of rows) digest.update(row);
  return digest.digest();
}

// ---------------------------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------------------------

/**
 * Local SQLite target (`node:sqlite`). One transaction per batch: a failure rolls the batch back
 * and leaves the earlier batches in place (restart the table with --from-table).
 */
export function openSqliteTarget(db) {
  const statements = new Map();
  return {
    kind: 'sqlite',
    db,
    writeBatch(table, columns, rows) {
      if (rows.length === 0) return;
      let statement = statements.get(table);
      if (!statement) {
        const list = columns.map((c) => quoteIdent(c.name)).join(',');
        const params = columns.map(() => '?').join(',');
        statement = db.prepare(`INSERT INTO ${quoteIdent(table)} (${list}) VALUES (${params})`);
        statements.set(table, statement);
      }
      db.exec('BEGIN');
      try {
        for (const row of rows) statement.run(...row);
        db.exec('COMMIT');
      } catch (error) {
        try {
          db.exec('ROLLBACK');
        } catch {
          /* the transaction may already be gone */
        }
        throw error;
      }
    },
    finish() {
      statements.clear();
    },
  };
}

/**
 * SQL text target for `wrangler d1 execute --file` / `d1 import`. No BEGIN/COMMIT is emitted:
 * D1 runs each `--file` in one batch, and a failed file must be retried from a clean database
 * (the tool prints that in the header). Writes through in 1 MiB chunks.
 */
export function openSqlTarget(file) {
  if (file !== '-') {
    mkdirSync(dirname(resolve(file)), { recursive: true });
    rmSync(file, { force: true });
  }
  let buffer = '';
  const flush = (force = false) => {
    if (buffer.length === 0) return;
    if (file !== '-' && !force && buffer.length < 1024 * 1024) return;
    if (file === '-') process.stdout.write(buffer);
    else appendFileSync(file, buffer);
    buffer = '';
  };
  let rowCount = 0;
  return {
    kind: 'sql',
    writeBatch(table, columns, rowsIn) {
      if (rowsIn.length === 0) return;
      const list = columns.map((c) => quoteIdent(c.name)).join(',');
      for (const row of rowsIn) {
        const values = row.map(sqlLiteral).join(',');
        buffer += `INSERT INTO ${quoteIdent(table)} (${list}) VALUES (${values});\n`;
        rowCount += 1;
      }
      flush();
    },
    finish() {
      flush(true);
      if (file !== '-' && !existsSync(file)) {
        // An import with every table empty still produces a valid, empty file.
        mkdirSync(dirname(resolve(file)), { recursive: true });
        appendFileSync(file, '');
      }
    },
    get rowCount() {
      return rowCount;
    },
  };
}

export function sqlLiteral(value) {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error(`cannot render ${value} as a SQL literal`);
    return String(value);
  }
  if (typeof value === 'boolean') return value ? '1' : '0';
  if (typeof value === 'bigint') return value.toString();
  if (value instanceof Uint8Array) return `X'${Buffer.from(value).toString('hex')}'`;
  if (typeof value === 'string') return `'${value.replace(/'/g, "''")}'`;
  throw new Error(`cannot render a value of type ${typeof value} as a SQL literal`);
}

export function quoteIdent(name) {
  return `"${String(name).replace(/"/g, '""')}"`;
}

/** Apply both generated DDL files in order. Refuses to run on a non-empty database. */
export function applySchema(db, { log = () => {} } = {}) {
  const existing = db
    .prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'")
    .all();
  if (existing.length > 0) {
    throw new Error(
      `target already contains ${existing.length} table(s); use --keep-schema to import into it, ` +
        'or start from an empty file',
    );
  }
  for (const file of SCHEMA_FILES) {
    if (!existsSync(file)) throw new Error(`missing schema file ${file}; run: node tools/d1/schema.mjs`);
    db.exec(readFileSync(file, 'utf8'));
  }
  db.exec('PRAGMA foreign_keys = ON');
  log(`schema: applied ${SCHEMA_FILES.map((f) => f.split('/').pop()).join(' + ')}`);
}

// ---------------------------------------------------------------------------------------------
// Postgres source
// ---------------------------------------------------------------------------------------------

/**
 * The source reader is a plain interface so tests inject rows without a database:
 *   tables()                              -> [{ name, columns: [{name, pg}], primaryKey: [..] }]
 *   count(table, { where })               -> number
 *   fetchRows(table, { columns, pk, limit, after, where }) -> [[raw, ...], ...]
 * All raw values are strings or null (the Postgres text representation).
 */
export async function openPostgresSource(connectionString, { log = () => {} } = {}) {
  if (!connectionString) throw new Error('SOURCE_DATABASE_URL is not set');
  let pg;
  try {
    pg = await import('pg');
  } catch (error) {
    throw new Error(
      'cannot load the "pg" package; install it with `pnpm add -D -w pg` (or `npm i -g pg`) and run ' +
        `this tool from the repository root (${error.message})`,
    );
  }
  const Client = pg.default?.Client ?? pg.Client;
  const client = new Client({
    connectionString,
    // Every value arrives as the exact Postgres text representation; conversion happens here,
    // by declared type, so no driver parser can round a timestamp or a numeric early.
    types: { getTypeParser: () => (value) => value },
  });
  await client.connect();
  await client.query("SET TIME ZONE 'UTC'");
  await client.query("SET DateStyle TO 'ISO, MDY'");

  let schema = null;
  const loadSchema = async () => {
    if (schema) return schema;
    const columns = await client.query({
      text: `SELECT table_name, column_name, ordinal_position, data_type, udt_name
             FROM information_schema.columns
             WHERE table_schema = 'public'
             ORDER BY table_name, ordinal_position`,
    });
    const keys = await client.query({
      text: `SELECT tc.table_name, kcu.column_name, kcu.ordinal_position
             FROM information_schema.table_constraints tc
             JOIN information_schema.key_column_usage kcu
               ON kcu.constraint_name = tc.constraint_name
              AND kcu.constraint_schema = tc.constraint_schema
             WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = 'public'
             ORDER BY tc.table_name, kcu.ordinal_position`,
    });
    const pks = new Map();
    for (const row of keys.rows) {
      if (!pks.has(row.table_name)) pks.set(row.table_name, []);
      pks.get(row.table_name).push(row.column_name);
    }
    const byTable = new Map();
    for (const row of columns.rows) {
      if (!byTable.has(row.table_name)) byTable.set(row.table_name, []);
      byTable.get(row.table_name).push({
        name: row.column_name,
        pg: pgTypeFromInformationSchema(row),
      });
    }
    schema = [...byTable].map(([name, cols]) => ({ name, columns: cols, primaryKey: pks.get(name) ?? [] }));
    return schema;
  };

  return {
    kind: 'postgres',
    async tables() {
      return loadSchema();
    },
    async count(table, { where } = {}) {
      const sql =
        `SELECT count(*)::text AS n FROM ${quoteIdent('public')}.${quoteIdent(table)}` +
        (where ? ` WHERE (${where})` : '');
      const result = await client.query(sql);
      return Number(result.rows[0].n);
    },
    async fetchRows(table, { columns, pk, limit, after, where }) {
      const { text, values } = buildSelectQuery({ table, columns, pk, limit, after, where });
      const result = await client.query({ text, values, rowMode: 'array' });
      return result.rows;
    },
    async close() {
      await client.end();
    },
  };
}

/**
 * Build the paged SELECT used to read a table in primary-key order.
 * `after` holds the raw (Postgres text) primary-key values of the last row of the previous page;
 * the predicate is a lexicographic OR-chain with an explicit cast per key column, so pagination
 * stays correct for integer, text and timestamp keys without a row-value comparison.
 */
export function buildSelectQuery({ table, columns, pk, limit, after, where }) {
  const params = [];
  const predicates = [];
  if (where) predicates.push(`(${where})`);
  if (after) {
    const terms = [];
    for (let i = 0; i < pk.length; i += 1) {
      const equalities = [];
      for (let j = 0; j < i; j += 1) {
        const column = columns.find((c) => c.name === pk[j]);
        const expr = orderExpression(pk[j], column?.pg);
        params.push(after[j]);
        equalities.push(`${expr} = $${params.length}::${pgCastType(column?.pg)}`);
      }
      const column = columns.find((c) => c.name === pk[i]);
      const expr = orderExpression(pk[i], column?.pg);
      params.push(after[i]);
      terms.push([...equalities, `${expr} > $${params.length}::${pgCastType(column?.pg)}`].join(' AND '));
    }
    predicates.push(`(${terms.map((term) => `(${term})`).join(' OR ')})`);
  }
  params.push(limit);
  const order = pk.map((name) => orderExpression(name, columns.find((c) => c.name === name)?.pg)).join(', ');
  const text =
    `SELECT ${columns.map((c) => quoteIdent(c.name)).join(',')} FROM ` +
    `${quoteIdent('public')}.${quoteIdent(table)}` +
    (predicates.length > 0 ? ` WHERE ${predicates.join(' AND ')}` : '') +
    (order ? ` ORDER BY ${order}` : '') +
    ` LIMIT $${params.length}`;
  return { text, values: params };
}

export function pgTypeFromInformationSchema(row) {
  if (row.data_type === 'ARRAY') return `${String(row.udt_name).replace(/^_/, '')}[]`;
  const udt = String(row.udt_name);
  const map = {
    int2: 'smallint',
    int4: 'integer',
    int8: 'bigint',
    float4: 'real',
    float8: 'double precision',
    bool: 'boolean',
    timestamptz: 'timestamp with time zone',
    timestamp: 'timestamp without time zone',
    timetz: 'time with time zone',
    time: 'time without time zone',
    bpchar: 'text',
    varchar: 'character varying',
    numeric: 'numeric',
    jsonb: 'jsonb',
    json: 'json',
    bytea: 'bytea',
    uuid: 'uuid',
    text: 'text',
    date: 'date',
  };
  return map[udt] ?? row.data_type;
}

const PG_CASTS = {
  text: 'text',
  integer: 'integer',
  bigint: 'bigint',
  float: 'double precision',
  numeric: 'numeric',
  boolean: 'boolean',
  timestamp: 'timestamptz',
  json: 'jsonb',
  bytea: 'bytea',
  date: 'date',
  time: 'time',
  array: 'text[]',
};

function pgCastType(pgType) {
  return PG_CASTS[typeKind(pgType)] ?? 'text';
}

function orderExpression(columnName, pgType) {
  const quoted = quoteIdent(columnName);
  return typeKind(pgType) === 'text' ? `${quoted} COLLATE "C"` : quoted;
}

// ---------------------------------------------------------------------------------------------
// Copy
// ---------------------------------------------------------------------------------------------

/**
 * Copy tables in foreign-key order, one transaction per batch.
 *
 * @param {object} options
 * @param {object} options.source       source reader (see openPostgresSource)
 * @param {object} options.target       openSqliteTarget(...) or openSqlTarget(...)
 * @param {string[]} [options.tables]   only these tables
 * @param {string[]} [options.exclude]  skip these tables
 * @param {string} [options.where]      SQL predicate applied to every table that has its columns
 * @param {number} [options.batchSize]  rows per transaction (default 500)
 * @param {string} [options.fromTable]  resume at this table in the import order
 * @param {boolean} [options.dryRun]    print the plan, copy nothing
 * @param {boolean} [options.skipSchemaCheck] do not refuse a source/manifest mismatch
 * @param {(line: string) => void} [options.log]
 */
export async function copyDatabase({
  source,
  target,
  tables,
  exclude = [],
  where,
  batchSize = 500,
  fromTable,
  dryRun = false,
  skipSchemaCheck = false,
  log = () => {},
}) {
  if (!Number.isInteger(batchSize) || batchSize < 1) throw new Error('--batch must be a positive integer');
  const manifest = loadManifest();
  const allTables = tableNames(manifest);
  const sourceTables = await source.tables();
  const fkEdges = loadForeignKeys();

  const selection = selectTables({ manifest, allTables, tables, exclude });
  const plan = planImportOrder(fkEdges, selection);
  if (plan.missing.size > 0) {
    for (const [child, parents] of plan.missing) {
      log(`warning: ${child} references ${[...parents].join(', ')}, which is not in the selection`);
    }
  }

  let order = plan.order;
  if (fromTable) {
    const at = order.indexOf(fromTable);
    if (at === -1) throw new Error(`--from-table "${fromTable}" is not in the selected import order`);
    order = order.slice(at);
  }

  const schemaProblems = skipSchemaCheck ? [] : checkSourceSchema(sourceTables, manifest);
  if (schemaProblems.length > 0) {
    const preview = schemaProblems.slice(0, 20).map((p) => `  - ${p}`).join('\n');
    throw new Error(
      `source schema does not match packages/db/schema.ts (${schemaProblems.length} problem(s)); ` +
        `run the Postgres migrations first, or pass --skip-schema-check:\n${preview}`,
    );
  }

  const whereColumns = referencedColumns(where, manifest);
  const planRows = [];
  let filtered = 0;
  for (const table of order) {
    const tableWhere = whereForTable(where, whereColumns, table);
    if (tableWhere) filtered += 1;
    const total = await source.count(table, { where: tableWhere });
    planRows.push({ table, total, where: tableWhere });
  }
  if (where) {
    log(
      `where: applied to ${filtered} of ${order.length} table(s); tables without ` +
        `${whereColumns.join(', ')} are copied in full`,
    );
  }
  const totalRows = planRows.reduce((sum, row) => sum + row.total, 0);

  log(
    `plan: ${order.length} table(s), ${totalRows.toLocaleString('en-US')} row(s), ` +
      `batch ${batchSize}${where ? `, where ${JSON.stringify(where)}` : ''}`,
  );
  if (dryRun) {
    for (const [index, row] of planRows.entries()) {
      log(`  ${String(index + 1).padStart(3)} ${row.table} ${row.total.toLocaleString('en-US')}`);
    }
    log(`dry run: nothing written (${target?.kind === 'sql' ? 'sql' : 'sqlite'} target untouched)`);
    return { order, tables: planRows, copied: 0, dryRun: true };
  }

  if (fromTable && target.kind === 'sqlite' && order.length > 0) {
    // A batch is transactional, but the table that failed is left partially copied. Resuming it
    // would collide on the primary key, so say exactly what to clear instead of failing halfway.
    const existing = countSqlite(target.db, order[0]);
    if (existing > 0) {
      throw new Error(
        `--from-table ${order[0]}: the target table already has ${existing} row(s) from the ` +
          `interrupted run; clear it first: DELETE FROM ${quoteIdent(order[0])};`,
      );
    }
  }

  const started = Date.now();
  let copied = 0;
  for (const [index, row] of planRows.entries()) {
    const table = row.table;
    const columns = columnsOf(table, manifest);
    const pk = primaryKeyOf(table, manifest);
    const pkIndexes = pk.map((name) => columns.findIndex((c) => c.name === name));
    const tableStart = Date.now();
    let after = null;
    let done = 0;
    let batches = 0;
    for (;;) {
      const rawRows = await source.fetchRows(table, {
        columns,
        pk,
        limit: batchSize,
        after,
        where: row.where,
      });
      if (rawRows.length === 0) break;
      const converted = rawRows.map((rawValues) => convertRow(table, columns, rawValues, pkIndexes));
      target.writeBatch(table, columns, converted);
      done += rawRows.length;
      batches += 1;
      const last = rawRows[rawRows.length - 1];
      after = pkIndexes.map((i) => last[i]);
      if (rawRows.length < batchSize) break;
      if (done < row.total) {
        log(`  ${table}: ${done.toLocaleString('en-US')}/${row.total.toLocaleString('en-US')} rows`);
      }
    }
    if (done !== row.total) {
      throw new Error(
        `${table}: read ${done} row(s) but the source counted ${row.total}; ` +
          'was the table modified during the import?',
      );
    }
    copied += done;
    const seconds = (Date.now() - tableStart) / 1000;
    log(
      `[${String(index + 1).padStart(3)}/${planRows.length}] ${table}: ` +
        `${done.toLocaleString('en-US')} row(s), ${batches} batch(es), ${seconds.toFixed(1)}s`,
    );
  }
  target.finish();
  log(
    `copied ${copied.toLocaleString('en-US')} row(s) across ${planRows.length} table(s) in ` +
      `${((Date.now() - started) / 1000).toFixed(1)}s`,
  );
  return { order, tables: planRows, copied, dryRun: false };
}

function selectTables({ manifest, allTables, tables, exclude }) {
  let selected = allTables;
  if (tables && tables.length > 0) {
    for (const table of tables) {
      if (!manifest.tables[table]) throw new Error(`--tables: unknown table "${table}"`);
    }
    selected = tables;
  }
  const excluded = new Set(exclude ?? []);
  for (const table of excluded) {
    if (!manifest.tables[table]) throw new Error(`--exclude: unknown table "${table}"`);
  }
  selected = selected.filter((table) => !excluded.has(table));
  if (selected.length === 0) throw new Error('no tables selected');
  return selected;
}

function checkSourceSchema(sourceTables, manifest) {
  const problems = [];
  const seen = new Set();
  for (const table of sourceTables) {
    seen.add(table.name);
    const expected = manifest.tables[table.name];
    if (!expected) {
      problems.push(`table ${table.name} is not in the SQLite schema (was a migration not translated?)`);
      continue;
    }
    const expectedColumns = new Map(
      Object.entries(expected.columns).map(([name, col]) => [name, normalizePgType(col.pg)]),
    );
    const actual = new Set();
    for (const column of table.columns) {
      actual.add(column.name);
      if (!expectedColumns.has(column.name)) {
        problems.push(`${table.name}.${column.name} has no column in the SQLite schema`);
        continue;
      }
      let expectedKind;
      let actualKind;
      try {
        expectedKind = typeKind(expectedColumns.get(column.name));
        actualKind = typeKind(column.pg);
      } catch (error) {
        problems.push(`${table.name}.${column.name}: ${error.message}`);
        continue;
      }
      if (expectedKind !== actualKind) {
        problems.push(
          `${table.name}.${column.name}: declared ${column.pg} (${actualKind}) but the schema expects ` +
            `${expectedColumns.get(column.name)} (${expectedKind})`,
        );
      }
    }
    for (const name of expectedColumns.keys()) {
      if (!actual.has(name)) problems.push(`${table.name}.${name} is missing in the source`);
    }
  }
  for (const name of tableNames(manifest)) {
    if (!seen.has(name)) problems.push(`table ${name} is missing in the source`);
  }
  return problems;
}

function referencedColumns(where, manifest) {
  if (!where) return [];
  const allColumns = new Set();
  for (const table of Object.values(manifest.tables)) {
    for (const name of Object.keys(table.columns)) allColumns.add(name);
  }
  // Column names inside SQL string literals are data, not references.
  const cleaned = where.replace(/'([^']|'')*'/g, "''");
  const found = [];
  for (const name of allColumns) {
    if (new RegExp(`(^|[^A-Za-z0-9_])${name}([^A-Za-z0-9_]|$)`).test(cleaned)) found.push(name);
  }
  if (found.length === 0) {
    throw new Error(`--where does not reference any column of the schema: ${JSON.stringify(where)}`);
  }
  return found;
}

function whereForTable(where, whereColumns, table) {
  if (!where) return undefined;
  const columns = new Set(Object.keys(loadManifest().tables[table].columns));
  return whereColumns.every((name) => columns.has(name)) ? where : undefined;
}

function loadForeignKeys() {
  const edges = new Map();
  for (const file of SCHEMA_FILES) {
    for (const [table, refs] of parseForeignKeys(readFileSync(file, 'utf8'))) {
      if (!edges.has(table)) edges.set(table, new Set());
      for (const ref of refs) edges.get(table).add(ref);
    }
  }
  return edges;
}

// ---------------------------------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------------------------------

function countSqlite(db, table) {
  return Number(db.prepare(`SELECT count(*) AS n FROM ${quoteIdent(table)}`).get().n);
}

function sqliteColumns(db, table) {
  return db.prepare(`PRAGMA table_info(${quoteIdent(table)})`).all().map((row) => row.name);
}

/**
 * Compare every selected table between source and target: row count, then a sha256 over the
 * converted rows ordered by primary key (all columns, so a wrong value fails, not just a missing
 * row). Returns [{ table, sourceRows, targetRows, sourceDigest, targetDigest, ok, problem }].
 */
export async function verifyDatabase({ source, db, tables, exclude = [], batchSize = 500, log = () => {} }) {
  const manifest = loadManifest();
  const allTables = tableNames(manifest);
  const selection = selectTables({ manifest, allTables, tables, exclude });
  const sourceTables = await source.tables();
  const sourceByName = new Map(sourceTables.map((t) => [t.name, t]));

  const report = [];
  for (const table of selection) {
    const columns = columnsOf(table, manifest);
    const pk = primaryKeyOf(table, manifest);
    const pkIndexes = pk.map((name) => columns.findIndex((c) => c.name === name));
    const sourceTable = sourceByName.get(table);
    let problem = null;
    if (!sourceTable) problem = 'missing in source';
    else if (sourceTable.columns.length !== columns.length) {
      problem = `source has ${sourceTable.columns.length} columns, schema has ${columns.length}`;
    }
    const targetColumns = sqliteColumns(db, table);
    if (!problem && targetColumns.length === 0) problem = 'missing in target';
    if (!problem && targetColumns.length !== columns.length) {
      problem = `target has ${targetColumns.length} columns, schema has ${columns.length}`;
    }
    if (!problem) {
      const present = new Set(targetColumns);
      const missing = columns.filter((column) => !present.has(column.name)).map((column) => column.name);
      if (missing.length > 0) problem = `missing in target: ${missing.slice(0, 5).join(', ')}`;
    }

    const sourceRows = problem ? 0 : await source.count(table);
    const targetRows = targetColumns.length > 0 ? countSqlite(db, table) : 0;
    const sourceDigest = problem ? '' : await digestSource(source, table, columns, pk, batchSize);
    const targetDigest = problem ? '' : digestSqlite(db, table, columns, pk);
    const ok = !problem && sourceRows === targetRows && sourceDigest === targetDigest;
    if (!problem && sourceRows !== targetRows) problem = 'row count differs';
    else if (!problem && sourceDigest !== targetDigest) problem = 'row digest differs';
    report.push({ table, sourceRows, targetRows, sourceDigest, targetDigest, ok, problem });
    log(
      `${ok ? 'ok  ' : 'FAIL'} ${table.padEnd(32)} ${String(sourceRows).padStart(10)} source ` +
        `${String(targetRows).padStart(10)} target${ok ? '' : `  ${problem}`}`,
    );
  }
  return report;
}

async function digestSource(source, table, columns, pk, batchSize) {
  const digest = createRowDigest();
  const pkIndexes = pk.map((name) => columns.findIndex((c) => c.name === name));
  let after = null;
  for (;;) {
    const rawRows = await source.fetchRows(table, { columns, pk, limit: batchSize, after });
    if (rawRows.length === 0) break;
    for (const raw of rawRows) digest.update(convertRow(table, columns, raw, pkIndexes));
    after = pkIndexes.map((i) => rawRows[rawRows.length - 1][i]);
    if (rawRows.length < batchSize) break;
  }
  return digest.digest();
}

function digestSqlite(db, table, columns, pk) {
  const digest = createRowDigest();
  const list = columns.map((c) => quoteIdent(c.name)).join(',');
  const order = pk.length > 0 ? ` ORDER BY ${pk.map(quoteIdent).join(',')}` : '';
  const statement = db.prepare(`SELECT ${list} FROM ${quoteIdent(table)}${order}`);
  for (const row of statement.iterate()) {
    digest.update(columns.map((c) => row[c.name]));
  }
  return digest.digest();
}

export function foreignKeyViolations(db) {
  return db.prepare('PRAGMA foreign_key_check').all();
}

// ---------------------------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------------------------

export const HELP = `Usage: node tools/d1/import.mjs [options]

Copy a Postgres FullRevenue database into the SQLite/D1 schema (133 tables, foreign-key order,
one transaction per batch). Reads the declared Postgres types from information_schema and converts
values exactly as the SQLite schema expects (see tools/d1/README.md).

Environment:
  SOURCE_DATABASE_URL   Postgres connection string (required for a copy or --verify).
                        Never printed; pass it in the environment, not in argv.
  TARGET_SQLITE         Output SQLite file (required unless --sql is given).

Target:
  TARGET_SQLITE                    open/create that SQLite file with node:sqlite
  --sql <file>                     write SQL text for \`wrangler d1 execute --file\` instead (or "-" for stdout)
  --keep-schema                    do not apply packages/db/migrations-sqlite/*.sql first
  --skip-schema-check              do not refuse on a source/manifest table or column mismatch

Selection and ordering:
  --tables <a,b>                   import only these tables (their parents must be included too)
  --exclude <a,b>                  skip these tables
  --where "<sql>"                  partial import: predicate used only on tables that have all the
                                   columns it references, unfiltered on the others (combine with --tables)
  --from-table <name>              resume at this table in the foreign-key order (earlier tables are
                                   left as they are; useful after a failure on a big table)
  --batch <n>                      rows per transaction and per source query (default 500)

Execution:
  --dry-run                        print the plan and row counts, write nothing
  --verify                         after the copy, compare per-table row counts and a sha256 over
                                   all rows ordered by primary key; exit 1 on mismatch
  --verify-only                    verify an existing TARGET_SQLITE without copying (implies --verify)
  --help                           print this help

Exit codes: 0 ok, 1 mismatch or failure, 2 usage error.

Examples:
  # production flip (after a Railway snapshot)
  export SOURCE_DATABASE_URL="$(...)" TARGET_SQLITE=/tmp/fullrevenue.db
  node tools/d1/import.mjs --verify

  # SQL text for D1, one file per table group
  node tools/d1/import.mjs --tables users,projects,apps --sql /tmp/import-01.sql

  # resume a large table after a failure (the target already has the earlier tables)
  node tools/d1/import.mjs --keep-schema --from-table customer_activity

Verify compares the whole table, ignoring --where (a partial import can only be verified per table
it fully copied: select those tables and pass --verify with the same --tables).
`;

export function parseArgs(argv) {
  const options = {
    tables: undefined,
    exclude: [],
    where: undefined,
    batchSize: 500,
    fromTable: undefined,
    dryRun: false,
    verify: false,
    verifyOnly: false,
    help: false,
    keepSchema: false,
    skipSchemaCheck: false,
    sql: undefined,
    target: process.env.TARGET_SQLITE,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = (name) => {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith('--')) throw new UsageError(`${name} needs a value`);
      i += 1;
      return value;
    };
    const list = (name) =>
      take(name)
        .split(',')
        .map((item) => item.trim())
        .filter(Boolean);
    switch (arg) {
      case '--help':
      case '-h':
        options.help = true;
        break;
      case '--sql':
        options.sql = take('--sql');
        break;
      case '--tables':
        options.tables = list('--tables');
        break;
      case '--exclude':
        options.exclude = list('--exclude');
        break;
      case '--where':
        options.where = take('--where');
        break;
      case '--batch':
        options.batchSize = Number(take('--batch'));
        if (!Number.isInteger(options.batchSize) || options.batchSize < 1) {
          throw new UsageError('--batch must be a positive integer');
        }
        break;
      case '--from-table':
        options.fromTable = take('--from-table');
        break;
      case '--dry-run':
        options.dryRun = true;
        break;
      case '--verify':
        options.verify = true;
        break;
      case '--verify-only':
        options.verifyOnly = true;
        options.verify = true;
        break;
      case '--keep-schema':
        options.keepSchema = true;
        break;
      case '--skip-schema-check':
        options.skipSchemaCheck = true;
        break;
      default:
        throw new UsageError(`unknown option ${arg}`);
    }
  }
  return options;
}

export class UsageError extends Error {}

/** Keep the connection string out of logs even if a driver error quotes it. */
function redactSecrets(text) {
  const url = process.env.SOURCE_DATABASE_URL;
  return url ? String(text).split(url).join('[redacted]') : String(text);
}

export async function main(argv = process.argv.slice(2), { log = (line) => process.stderr.write(`${line}\n`) } = {}) {
  let options;
  try {
    options = parseArgs(argv);
  } catch (error) {
    if (error instanceof UsageError) {
      process.stderr.write(`error: ${error.message}\n\n${HELP}`);
      return 2;
    }
    throw error;
  }
  if (options.help) {
    process.stdout.write(HELP);
    return 0;
  }
  if (options.verifyOnly && (options.sql || !options.target)) {
    process.stderr.write('error: --verify-only needs an existing TARGET_SQLITE and no --sql\n');
    return 2;
  }
  if (options.sql && options.verify) {
    process.stderr.write('error: --verify needs a SQLite target; it cannot read SQL text back\n');
    return 2;
  }
  if (options.where && options.verify) {
    process.stderr.write(
      'error: --verify compares whole tables and cannot verify a --where import; ' +
        'drop --verify, or import the tables in full\n',
    );
    return 2;
  }
  if (!options.sql && !options.target && !options.dryRun) {
    process.stderr.write('error: set TARGET_SQLITE or pass --sql <file>\n\n' + HELP);
    return 2;
  }
  if (!process.env.SOURCE_DATABASE_URL) {
    process.stderr.write('error: SOURCE_DATABASE_URL is not set\n');
    return 2;
  }

  let source;
  let db;
  let target;
  try {
    source = await openPostgresSource(process.env.SOURCE_DATABASE_URL, { log });
    log(`source: postgres (connection string redacted)`);

    if (options.verifyOnly) {
      db = new DatabaseSync(options.target);
      db.exec('PRAGMA foreign_keys = ON');
      log(`target: sqlite -> ${options.target} (--verify-only)`);
    } else if (options.sql) {
      target = openSqlTarget(options.sql, { log });
      log(`target: sql text -> ${options.sql === '-' ? 'stdout' : options.sql}`);
    } else if (!options.dryRun) {
      db = new DatabaseSync(options.target);
      log(`target: sqlite -> ${options.target}`);
      if (!options.keepSchema) applySchema(db, { log });
      else {
        db.exec('PRAGMA foreign_keys = ON');
        log('schema: kept existing tables (--keep-schema)');
      }
      target = openSqliteTarget(db);
    }

    const fullSelection =
      !options.tables && options.exclude.length === 0 && !options.where && !options.fromTable;

    let result = { copied: 0 };
    if (!options.verifyOnly) {
      result = await copyDatabase({
        source,
        target,
        tables: options.tables,
        exclude: options.exclude,
        where: options.where,
        batchSize: options.batchSize,
        fromTable: options.fromTable,
        dryRun: options.dryRun,
        skipSchemaCheck: options.skipSchemaCheck,
        log,
      });
    }

    if (db && !options.dryRun && !options.skipSchemaCheck && !options.verifyOnly) {
      // The schema preflight already compared the source with the manifest; this compares the
      // rows that actually landed.
      if (fullSelection) {
        const violations = foreignKeyViolations(db);
        if (violations.length > 0) {
          process.stderr.write(
            `error: ${violations.length} foreign-key violation(s) after the copy, e.g. ` +
              `${JSON.stringify(violations.slice(0, 5))}\n`,
          );
          return 1;
        }
        log('foreign keys: ok');
      }
    }

    if (db && options.verify) {
      log('');
      log('verify: row counts and row digests, ordered by primary key');
      const report = await verifyDatabase({
        source,
        db,
        tables: options.tables,
        exclude: options.exclude,
        batchSize: options.batchSize,
        log,
      });
      const failed = report.filter((row) => !row.ok);
      if (failed.length > 0) {
        process.stderr.write(`verify: FAILED (${failed.length} of ${report.length} table(s) differ)\n`);
        return 1;
      }
      const rows = report.reduce((sum, row) => sum + row.sourceRows, 0);
      log(`verify: ok (${report.length} table(s), ${rows.toLocaleString('en-US')} row(s))`);
    }

    if (options.dryRun) return 0;
    log(`done${result.copied === 0 ? ' (no rows)' : ''}`);
    return 0;
  } catch (error) {
    process.stderr.write(`error: ${redactSecrets(error.message)}\n`);
    if (process.env.IMPORT_DEBUG) process.stderr.write(`${redactSecrets(error.stack ?? '')}\n`);
    return 1;
  } finally {
    if (source?.close) await source.close().catch(() => {});
    if (db) db.close();
  }
}

const isEntryPoint = process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href;
if (isEntryPoint) {
  const code = await main();
  process.exitCode = code;
}