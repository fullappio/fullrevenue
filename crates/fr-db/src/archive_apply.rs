//! Applying an archive to this database: upsert rows by primary key in foreign-key order, skip a
//! row whose parent is not here, and reseal the secret columns.
//!
//! Sources, ported literally: `apps/server/src/services/archive/import.ts` (`applyRows`,
//! `applySecrets`, `BATCH`). The dynamic SQL uses `json_populate_recordset`, so every JSON value
//! becomes the column's real type, and the primary-key conflict only updates a row that belongs to
//! this project.
//!
//! SQLite has no `json_populate_recordset`/`LATERAL`: the rows come from `json_each($1)` and each
//! column is `json_extract(j.value, '$."col"')`, which yields the same text/number/1-0 value the
//! column stores. The primary-key conflict and the own-row guard are the same statements.
//!
//! Foreign keys are read from `pg_constraint`, not hard-coded: an archive can be older than a
//! migration and the target's live schema is the truth. FKs to `projects` and to tables an archive
//! does not carry are ignored, exactly like the TypeScript's `fks` filter; an FK that names a
//! column that stays on the source server is ignored too. On SQLite they come from
//! `pragma_foreign_key_list`, which is the same declaration the DDL created.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use fr_importer::{ArchiveTable, ImportError, Scope, SecretEntry};
use serde_json::Value;

use crate::archive::{TableShape, ident, parent_ids_sql, scope_where};
use crate::client::Client;
use crate::models::QueryError;

use crate::db::DbError;
use crate::db::Executor;
/// The rows are sent in batches this size (`BATCH` in `import.ts`).
pub const BATCH: usize = 500;

/// A refused archive step: a query, the archive's own error, or a secret that cannot be sealed.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error(transparent)]
    Import(#[from] ImportError),
    #[error(transparent)]
    Secret(#[from] fr_secrets::SecretError),
}

impl From<DbError> for ApplyError {
    fn from(error: DbError) -> Self {
        Self::Query(QueryError::Database(error))
    }
}

/// One foreign key from a table an archive carries to a parent an archive carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub parent: String,
    pub columns: Vec<String>,
    pub parent_columns: Vec<String>,
}

/// A constraint being built: `(child, parent, (column, parent column)…)`.
type ForeignKeyBuilder = (String, String, Vec<(String, String)>);

/// The live foreign keys, from `pragma_foreign_key_list` once per archive table.
///
/// SQLite reports one row per key column, with `id`/`seq` grouping and ordering the composite key;
/// the archivable parents are the same filter as the TypeScript's Postgres function.
pub async fn foreign_keys(
    client: &Client,
) -> Result<BTreeMap<String, Vec<ForeignKey>>, QueryError> {
    let mut builders: BTreeMap<(String, String, i64), ForeignKeyBuilder> = BTreeMap::new();
    for table in fr_importer::ARCHIVE_TABLES {
        let rows = client
            .query(
                "select \"id\" as id, \"seq\" as seq, \"table\" as parent, \
                        \"from\" as column, \"to\" as parent_column \
                 from pragma_foreign_key_list($1) order by \"id\", \"seq\"",
                &[&table.name],
            )
            .await?;
        for row in &rows {
            let id: i64 = row.get("id");
            let child: String = table.name.to_owned();
            let parent: String = row.get("parent");
            builders
                .entry((child.clone(), parent.clone(), id))
                .or_insert_with(|| (child, parent, Vec::new()))
                .2
                .push((row.get("column"), row.get("parent_column")));
        }
    }
    let mut out: BTreeMap<String, Vec<ForeignKey>> = BTreeMap::new();
    for (_, (child, parent, columns)) in builders {
        push_foreign_key(&mut out, &child, &parent, columns);
    }
    Ok(out)
}

/// Keeps a live foreign key when both ends are in the archive and the identifying column travels.
fn push_foreign_key(
    out: &mut BTreeMap<String, Vec<ForeignKey>>,
    child: &str,
    parent: &str,
    columns: Vec<(String, String)>,
) {
    let Some(child_table) = fr_importer::archive_table(child) else {
        return;
    };
    if fr_importer::archive_table(parent).is_none() || parent == "projects" {
        return;
    }
    // A column that stays on the source server cannot identify a parent on the target.
    if columns
        .iter()
        .any(|(column, _)| child_table.local.contains(&column.as_str()))
    {
        return;
    }
    out.entry(child.to_owned()).or_default().push(ForeignKey {
        parent: parent.to_owned(),
        columns: columns.iter().map(|(column, _)| column.clone()).collect(),
        parent_columns: columns.iter().map(|(_, parent)| parent.clone()).collect(),
    });
}

/// What one file's rows changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRows {
    pub rows: u64,
    /// The original JSON lines left out because a parent row is not here.
    pub skipped: Vec<String>,
}

/// A column of the archive row being applied: `json_extract(source, '$."col"')` (the `json_each`
/// alias, or the single row a secret update carries), where the TypeScript's Postgres reads
/// `r."col"` (the `json_populate_record` alias). Both name the value the column stores, so the
/// guards around them read the same.
fn incoming_json(source: &str, column: &str) -> String {
    format!(
        "json_extract({source}, '$.\"{}\"')",
        column.replace('"', "\"\"")
    )
}

/// [`incoming_json`] for the `json_each` row of [`apply_rows`].
fn incoming(column: &str) -> String {
    incoming_json("j.value", column)
}

/// The `FROM` clause the incoming rows come from.
fn incoming_from(_table: &ArchiveTable) -> String {
    "json_each($1) j".to_owned()
}

/// A `fill` expression from `fr-importer`, which is written against Postgres (`r.` references and
/// `gen_random_uuid()`). On SQLite the row reference and the UUID source are rewritten; nothing else
/// in the two expressions needs it.
fn fill_expression(expression: &str) -> String {
    let mut out = expression.replace("gen_random_uuid()::text", "lower(hex(randomblob(16)))");
    let chars: Vec<char> = out.chars().collect();
    let mut rewritten = String::with_capacity(out.len());
    let mut index = 0;
    while index < chars.len() {
        // `r.<ident>` → `json_extract(j.value, '$."<ident>"')`, but not `r.` inside another word.
        let starts_word =
            index == 0 || !(chars[index - 1].is_ascii_alphanumeric() || chars[index - 1] == '_');
        if starts_word
            && chars[index] == 'r'
            && chars.get(index + 1) == Some(&'.')
            && chars
                .get(index + 2)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == '_')
        {
            let mut end = index + 2;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let column: String = chars[index + 2..end].iter().collect();
            rewritten.push_str(&incoming(&column));
            index = end;
            continue;
        }
        rewritten.push(chars[index]);
        index += 1;
    }
    out = rewritten;
    out
}

/// The `WHERE` condition for an archive row `r` in this project.
fn row_in_scope(
    table: &ArchiveTable,
    project_parameter: &str,
    shapes: &BTreeMap<String, TableShape>,
) -> String {
    match table.scope {
        Scope::Project(column) => format!("{} = {project_parameter}", incoming(column)),
        Scope::Via { via, parent } => format!(
            "{} in ({})",
            incoming(via),
            parent_ids_sql(parent, project_parameter, shapes)
        ),
    }
}

/// The conflict target's own-row check: never update another project's row that shares a key.
fn own_row(
    table: &ArchiveTable,
    project_parameter: &str,
    shapes: &BTreeMap<String, TableShape>,
) -> String {
    match table.scope {
        Scope::Project(column) => format!(
            "{}.{} = {project_parameter}",
            ident(table.name),
            ident(column)
        ),
        Scope::Via { via, parent } => format!(
            "{}.{} in ({})",
            ident(table.name),
            ident(via),
            parent_ids_sql(parent, project_parameter, shapes)
        ),
    }
}

fn parent_there(fk: &ForeignKey) -> String {
    let is_null = fk
        .columns
        .iter()
        .map(|column| format!("{} IS NULL", incoming(column)))
        .collect::<Vec<_>>()
        .join(" OR ");
    let matches = fk
        .columns
        .iter()
        .zip(fk.parent_columns.iter())
        .map(|(column, parent_column)| format!("p.{} = {}", ident(parent_column), incoming(column)))
        .collect::<Vec<_>>()
        .join(" AND ");
    format!(
        "({is_null} OR EXISTS (SELECT 1 FROM {} p WHERE {matches}))",
        ident(&fk.parent)
    )
}

/// `applyRows`: upserts one table's JSON Lines, only for this project, skipping rows whose parent
/// is not on the target.
#[allow(clippy::too_many_arguments)]
pub async fn apply_rows(
    client: &Client,
    project_id: &str,
    table: &ArchiveTable,
    shape: &TableShape,
    shapes: &BTreeMap<String, TableShape>,
    fks: &[ForeignKey],
    columns: &[String],
    lines: &[String],
    owner_user_id: &str,
    now: DateTime<Utc>,
    from: Option<&str>,
) -> Result<ApplyRows, ApplyError> {
    if lines.is_empty() {
        return Ok(ApplyRows {
            rows: 0,
            skipped: Vec::new(),
        });
    }
    let known_columns = crate::archive::archive_columns(table, shape);
    let known: BTreeSet<&str> = known_columns.iter().map(String::as_str).collect();
    let columns: Vec<&String> = columns
        .iter()
        .filter(|column| known.contains(column.as_str()))
        .collect();
    if columns.is_empty() {
        return Err(ImportError::invalid(format!(
            "The archive's {} has no column this server knows.",
            table.name
        ))
        .into());
    }
    if table.name == "projects" {
        let first: Value = serde_json::from_str(&lines[0]).map_err(|error| {
            ImportError::invalid(format!("The projects file is not JSON: {error}"))
        })?;
        if lines.len() != 1 || first.get("id").and_then(Value::as_str) != Some(project_id) {
            return Err(ImportError::invalid(
                "The projects file must hold exactly the imported project.",
            )
            .into());
        }
    }
    let target = columns
        .iter()
        .map(|column| ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let source = columns
        .iter()
        .map(|column| incoming(column))
        .collect::<Vec<_>>()
        .join(", ");
    let pk = shape
        .pk
        .iter()
        .map(|column| ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let updatable: Vec<&String> = columns
        .iter()
        .copied()
        .filter(|column| !shape.pk.contains(*column))
        .collect();
    let on_conflict = if updatable.is_empty() {
        "DO NOTHING".to_owned()
    } else {
        format!(
            "DO UPDATE SET {} WHERE {}",
            updatable
                .iter()
                .map(|column| format!("{} = EXCLUDED.{}", ident(column), ident(column)))
                .collect::<Vec<_>>()
                .join(", "),
            own_row(table, "$2", shapes)
        )
    };
    let fill_columns = table
        .fill
        .iter()
        .map(|(column, _)| ident(column))
        .collect::<Vec<_>>();
    let fill_values: Vec<String> = table
        .fill
        .iter()
        .map(|(_, value)| fill_expression(value))
        .collect();
    let fill_target = if fill_columns.is_empty() {
        String::new()
    } else {
        format!(", {}", fill_columns.join(", "))
    };
    let fill_source = if fill_values.is_empty() {
        String::new()
    } else {
        format!(", {}", fill_values.join(", "))
    };
    let in_scope = row_in_scope(table, "$2", shapes);
    let parent_checks: Vec<String> = fks.iter().map(parent_there).collect();
    let orphan_filter = if parent_checks.is_empty() {
        None
    } else {
        Some(format!("NOT ({})", parent_checks.join(" AND ")))
    };
    let mut written = 0u64;
    let mut skipped = Vec::new();
    for start in (0..lines.len()).step_by(BATCH) {
        let end = (start + BATCH).min(lines.len());
        let mut batch = lines[start..end].to_vec();
        if let Some(orphan_filter) = &orphan_filter {
            let json = format!("[{}]", batch.join(","));
            let sql = format!("SELECT j.key AS i FROM json_each($1) j WHERE {orphan_filter}");
            let rows = client.query(&sql, &[&json]).await?;
            let orphaned: BTreeSet<usize> = rows
                .iter()
                .map(|row| row.get::<_, i32>("i") as usize)
                .collect();
            if !orphaned.is_empty() {
                skipped.extend(
                    batch
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| orphaned.contains(index))
                        .map(|(_, line)| line.clone()),
                );
                batch = batch
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| !orphaned.contains(index))
                    .map(|(_, line)| line.clone())
                    .collect();
                if batch.is_empty() {
                    continue;
                }
            }
        }
        let json = format!("[{}]", batch.join(","));
        let sql = format!(
            "INSERT INTO {} ({target}{fill_target}) SELECT {source}{fill_source} \
             FROM {} WHERE {in_scope} \
             ON CONFLICT ({pk}) {on_conflict}",
            ident(table.name),
            incoming_from(table)
        );
        written += client.execute(&sql, &[&json, &project_id]).await?;
    }
    if table.name == "projects" {
        // The project's own columns on this server: who owns it here, and that it is being copied in.
        client
            .execute(
                "update projects set owner_user_id = $2, move_state = 'incoming', moved_in_at = $3, \
                 moved_in_from = $4, move_updated_at = $3 where id = $1",
                &[&project_id, &owner_user_id, &now, &from],
            )
            .await?;
        client
            .execute(
                "insert into memberships (user_id, project_id, role) values ($2, $1, 'admin') \
                 on conflict (user_id, project_id) do update set role = 'admin'",
                &[&project_id, &owner_user_id],
            )
            .await?;
    }
    Ok(ApplyRows {
        rows: written,
        skipped,
    })
}

/// `applySecrets`: puts the open values back, sealing the sealed columns with this server's key.
pub async fn apply_secrets(
    client: &Client,
    project_id: &str,
    table: &ArchiveTable,
    shapes: &BTreeMap<String, TableShape>,
    entries: &[SecretEntry],
    server_key: Option<&fr_secrets::SecretKey>,
) -> Result<u64, ApplyError> {
    let Some(shape) = shapes.get(table.name) else {
        return Ok(0);
    };
    let mut applied = 0u64;
    for entry in entries {
        let mut row = serde_json::Map::new();
        for spec in table.secrets {
            let Some(value) = entry.values.get(spec.name) else {
                continue;
            };
            let value = if spec.sealed {
                match value {
                    Value::Object(object) => {
                        let mut map = fr_secrets::SecretMap::new();
                        for (key, value) in object {
                            if let Value::String(value) = value {
                                map.insert(key.clone(), value.clone());
                            }
                        }
                        fr_secrets::seal_secrets(&map, server_key)?
                            .map(Value::String)
                            .unwrap_or(Value::Null)
                    }
                    _ => Value::Null,
                }
            } else {
                value.clone()
            };
            row.insert(spec.name.to_owned(), value);
        }
        if row.is_empty() {
            continue;
        }
        for (index, column) in shape.pk.iter().enumerate() {
            row.insert(
                column.clone(),
                entry.pk.get(index).cloned().unwrap_or(Value::Null),
            );
        }
        let columns: Vec<&String> = row.keys().collect();
        let set = columns
            .iter()
            .map(|column| format!("{} = {}", ident(column), incoming_json("$1", column)))
            .collect::<Vec<_>>()
            .join(", ");
        let match_pk = shape
            .pk
            .iter()
            .map(|column| format!("t.{} = {}", ident(column), incoming_json("$1", column)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let json = Value::Object(row).to_string();
        let sql = format!(
            "UPDATE {} AS t SET {set} WHERE {match_pk} AND {}",
            ident(table.name),
            scope_where(table, "$2", shapes)
        );
        client.execute(&sql, &[&json, &project_id]).await?;
        applied += 1;
    }
    Ok(applied)
}
