//! The SQL dialect layer: rewrite every statement for SQLite before a driver executes it.
//!
//! The port keeps SQL in the code (no ORM), so the differences between Postgres and SQLite live in
//! this one pass over the string. It rewrites:
//!
//! - `$1`, `$10`, … → `?1`, `?10`, … — the numbering is kept, so a repeated `$1` stays `?1` and
//!   SQLite binds it once. `?n` is positional-but-numbered, which is exactly what the call sites
//!   already write.
//! - `now()` (any case, optional whitespace) → `strftime('%Y-%m-%dT%H:%M:%fZ','now')`, which yields
//!   the same RFC 3339 UTC text with milliseconds that [`super::format_timestamp`] writes. String
//!   order is then time order.
//! - `= any($n)` → `in (select value from json_each($n))`, and `<> all($n)` / `!= all($n)` →
//!   `not in (select value from json_each($n))`. Case and whitespace are free (`=ANY ( $1 )`), and a
//!   cast on the parameter is swallowed (`$2::text[]`). The parameter is bound as JSON text
//!   ([`super::Value::Json`]), which is what the `Vec<T>` encoders in [`super`] produce, so the call
//!   sites keep passing arrays. `json_each` yields one row per element; an empty array yields none,
//!   so `in` matches nothing and `not in` matches everything, as in Postgres. `not (id = any($1))`
//!   works as written because only the comparison is replaced.
//! - `unnest($n)` → `json_each($n)`, for the simple single-array form. SQLite has no table functions
//!   in the `SELECT` list and its table functions expose `value`/`key`, so a site that wrote
//!   `select unnest($1)` or `from unnest($1) as x(value)` still needs a call-site edit; the rewrite
//!   here only makes the function name legal.
//! - the casts that only spelled a type `crate::db::Value` already carries: `::jsonb`, `::text`,
//!   `::int`, `::integer`, `::bigint`, `::timestamptz`, `::timestamp`, `::double precision`,
//!   `::boolean` (with optional whitespace, so `$1 :: text` works). An array suffix is dropped with
//!   the cast (`$1::text[]` → `?1`, `$1::bigint[][]` too): arrays are JSON text. Other casts are left
//!   alone and fail loudly: SQLite has no `::` syntax.
//! - `ilike` → `like`. SQLite's `LIKE` is case-insensitive for ASCII only; a pattern with non-ASCII
//!   letters keeps Postgres behaviour only if the column is `COLLATE NOCASE` or the query is
//!   rewritten around `lower()`. The ported queries use ASCII emails and slugs.
//!
//! Everything below is **refused**, with a message that names the construct and quotes the SQL, so a
//! module port fails at its first test instead of silently matching nothing:
//!
//! - `= any(…)` and `<> all(…)` whose argument is not exactly one numbered parameter — a subquery, a
//!   column, `ARRAY[…]`, `unnest(…)`. Only the parameter form has a mechanical rewrite.
//! - `= all(…)` and `<> any(…)` — equality with every element and inequality with any element are not
//!   `in`/`not in` over the array, so they need a deliberate rewrite.
//! - `unnest(…)` with more than one array, a non-parameter argument, or `with ordinality` (SQLite's
//!   `json_each` numbers from 0 and Postgres from 1).
//! - `jsonb_set(…)` — SQLite has `json_set`/`json_patch`, with different path and null semantics;
//!   do the rewrite deliberately, not by name.
//! - `lateral` (and `left join lateral`) — SQLite has no lateral joins. Rewrite as a correlated
//!   subquery used in the `SELECT` list, or as two statements.
//! - `for update` — SQLite has no row locks; a transaction is the whole database. Port the locking
//!   intent (usually `BEGIN IMMEDIATE`) instead.
//!
//! Strings, quoted identifiers and comments are skipped, so `'for update'` inside a literal or a
//! `-- = any(` comment never trips the checks or gets rewritten. Dollar-quoted bodies (`$$…$$`) are
//! not supported: no ported query uses them (there are no SQL functions in the schema).
//!
//! Unknown SQL is not rejected here: a statement that is legal in neither dialect fails in the
//! driver with the driver's message, which names the token.

use super::DbError;

/// What `now()` is rewritten to. The shape matches [`super::format_timestamp`] exactly.
pub const NOW_SQL: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

/// The casts that are stripped: SQLite stores the value's own type and the driver binds/decodes it.
const STRIPPED_CASTS: [&[&str]; 11] = [
    &["double", "precision"],
    &["timestamptz"],
    &["timestamp"],
    // SQLite has no date/time type: the column stores ISO text and the driver binds the same text.
    &["date"],
    &["time"],
    &["boolean"],
    &["integer"],
    &["bigint"],
    &["jsonb"],
    &["text"],
    &["int"],
];

const MAX_SQL_IN_ERROR: usize = 240;

fn is_word_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn push_slice(out: &mut String, chars: &[char], start: usize, end: usize) {
    out.extend(chars[start..end].iter());
}

fn skip_whitespace(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

/// Index just past the closing `quote`, honouring the doubled-quote escape.
fn skip_quoted(chars: &[char], start: usize, quote: char) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        if chars[index] == quote {
            if chars.get(index + 1) == Some(&quote) {
                index += 2;
                continue;
            }
            return index + 1;
        }
        index += 1;
    }
    chars.len()
}

/// Index just past `*/`, or the end of the input when the comment is unterminated.
fn skip_block_comment(chars: &[char], start: usize) -> usize {
    let mut index = start + 2;
    while index + 1 < chars.len() {
        if chars[index] == '*' && chars[index + 1] == '/' {
            return index + 2;
        }
        index += 1;
    }
    chars.len()
}

fn word_at(chars: &[char], start: usize, len: usize) -> Option<String> {
    let end = start.checked_add(len)?;
    if end > chars.len() {
        return None;
    }
    Some(chars[start..end].iter().collect())
}

/// Matches `words` (case-insensitive) at `start`, allowing whitespace between words, and requires a
/// non-word character after the last one.
fn match_words(chars: &[char], start: usize, words: &[&str]) -> Option<usize> {
    let mut index = start;
    for (position, word) in words.iter().enumerate() {
        if position > 0 {
            index = skip_whitespace(chars, index);
        }
        let candidate = word_at(chars, index, word.len())?;
        if !candidate.eq_ignore_ascii_case(word) {
            return None;
        }
        index += word.len();
    }
    match chars.get(index) {
        Some(c) if is_word_char(*c) => None,
        _ => Some(index),
    }
}

/// If `index` points at `::<type>` where `<type>` is one of the stripped casts, returns the index
/// just past the type. Whitespace after `::` is allowed.
fn stripped_cast_end(chars: &[char], index: usize) -> Option<usize> {
    let start = skip_whitespace(chars, index + 2);
    STRIPPED_CASTS
        .iter()
        .find_map(|words| match_words(chars, start, words))
}

/// Index just past any `[]` suffixes that turn a type into an array (`text[]`, `int[][]`).
fn array_suffix_end(chars: &[char], index: usize) -> usize {
    let mut end = index;
    loop {
        let bracket = skip_whitespace(chars, end);
        if chars.get(bracket) == Some(&'[') && chars.get(bracket + 1) == Some(&']') {
            end = bracket + 2;
        } else {
            return end;
        }
    }
}

/// Like [`stripped_cast_end`], also consuming the `[]` of an array type: `::text[]` is one cast.
fn cast_end(chars: &[char], index: usize) -> Option<usize> {
    let end = stripped_cast_end(chars, index)?;
    Some(array_suffix_end(chars, end))
}

/// After the word `now`, matches optional whitespace then `()`; returns the end index of the call.
fn call_end(chars: &[char], index: usize) -> Option<usize> {
    let mut cursor = skip_whitespace(chars, index);
    if chars.get(cursor) != Some(&'(') {
        return None;
    }
    cursor = skip_whitespace(chars, cursor + 1);
    if chars.get(cursor) != Some(&')') {
        return None;
    }
    Some(cursor + 1)
}

/// Whether the next non-whitespace character is `(`.
fn followed_by_open_paren(chars: &[char], index: usize) -> bool {
    chars.get(skip_whitespace(chars, index)) == Some(&'(')
}

/// Whether `words` (case-insensitive, whitespace between them) follow at `index`.
fn followed_by_words(chars: &[char], index: usize, words: &[&str]) -> bool {
    match_words(chars, skip_whitespace(chars, index), words).is_some()
}

/// Index of the last non-whitespace character before `start`.
fn preceding_index(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    while index > 0 {
        index -= 1;
        if chars[index].is_whitespace() {
            continue;
        }
        return Some(index);
    }
    None
}

/// The comparison operator that ends just before `start`, when it is one (`=`, `<>`, `!=`, `>=`…).
fn comparison_prefix(chars: &[char], start: usize) -> Option<String> {
    let last = preceding_index(chars, start)?;
    if !matches!(chars[last], '<' | '>' | '=' | '!') {
        return None;
    }
    let mut begin = last;
    while begin > 0 && matches!(chars[begin - 1], '<' | '>' | '=' | '!') {
        begin -= 1;
    }
    Some(chars[begin..=last].iter().collect())
}

/// Whether the `=` at `start` is the tail of `>=`, `<=` or `!=` rather than a comparison of its own.
fn equals_is_part_of_longer_operator(chars: &[char], start: usize) -> bool {
    start > 0 && matches!(chars[start - 1], '<' | '>' | '!')
}

/// Parses `($<digits>` with an optional stripped cast (`::text`, `::text[]`, `::int[][]`), then
/// `)`. Returns the index just past the `)` and the parameter digits (`1` for `$1`).
fn parameter_call(chars: &[char], open: usize) -> Option<(usize, String)> {
    if chars.get(open) != Some(&'(') {
        return None;
    }
    let mut index = skip_whitespace(chars, open + 1);
    if chars.get(index) != Some(&'$') {
        return None;
    }
    let digits_start = index + 1;
    index = digits_start;
    while index < chars.len() && chars[index].is_ascii_digit() {
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    let digits: String = chars[digits_start..index].iter().collect();
    index = skip_whitespace(chars, index);
    if chars.get(index) == Some(&':') && chars.get(index + 1) == Some(&':') {
        index = cast_end(chars, index)?;
    }
    index = skip_whitespace(chars, index);
    if chars.get(index) != Some(&')') {
        return None;
    }
    Some((index + 1, digits))
}

/// `= any($n)` and `<> all($n)` (also `!= all`), with their `in`/`not in` rewrites.
///
/// Returns the index just past the closing `)` and the replacement SQL. `None` when the text at
/// `start` is not that shape (`= all`, `<> any`, a subquery, a column, an unknown cast), so the
/// caller refuses it by name later in the scan.
fn array_member(chars: &[char], start: usize) -> Option<(usize, String)> {
    let (operator_end, negated) = match (chars.get(start), chars.get(start + 1)) {
        (Some('='), _) if !equals_is_part_of_longer_operator(chars, start) => (start + 1, false),
        (Some('<'), Some('>')) | (Some('!'), Some('=')) => (start + 2, true),
        _ => return None,
    };
    let keyword_start = skip_whitespace(chars, operator_end);
    let (keyword_end, keyword_is_all) =
        if let Some(end) = match_words(chars, keyword_start, &["any"]) {
            (end, false)
        } else if let Some(end) = match_words(chars, keyword_start, &["all"]) {
            (end, true)
        } else {
            return None;
        };
    // `= any` (membership) and `<> all` (non-membership) are the two that map onto `in`/`not in`.
    if keyword_is_all != negated {
        return None;
    }
    let (end, digits) = parameter_call(chars, skip_whitespace(chars, keyword_end))?;
    let keyword = if negated { "not in" } else { "in" };
    Some((
        end,
        format!("{keyword} (select value from json_each(?{digits}))"),
    ))
}

fn refused(construct: &str, sql: &str) -> DbError {
    let mut excerpt: String = sql.chars().take(MAX_SQL_IN_ERROR).collect();
    if sql.chars().count() > MAX_SQL_IN_ERROR {
        excerpt.push('…');
    }
    DbError::unsupported(format!(
        "`{construct}` has no SQLite equivalent; port the statement before running it on this backend. SQL: {excerpt}"
    ))
}

/// Rewrites one statement for SQLite, or refuses it when it uses a construct SQLite cannot express.
pub fn translate(sql: &str) -> Result<String, DbError> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + NOW_SQL.len());
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        match c {
            '\'' | '"' | '`' => {
                let end = skip_quoted(&chars, index, c);
                push_slice(&mut out, &chars, index, end);
                index = end;
            }
            '-' if chars.get(index + 1) == Some(&'-') => {
                let end = chars[index..]
                    .iter()
                    .position(|c| *c == '\n')
                    .map_or(chars.len(), |offset| index + offset + 1);
                push_slice(&mut out, &chars, index, end);
                index = end;
            }
            '/' if chars.get(index + 1) == Some(&'*') => {
                let end = skip_block_comment(&chars, index);
                push_slice(&mut out, &chars, index, end);
                index = end;
            }
            '$' if chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_digit()) =>
            {
                out.push('?');
                index += 1;
                while index < chars.len() && chars[index].is_ascii_digit() {
                    out.push(chars[index]);
                    index += 1;
                }
            }
            ':' if chars.get(index + 1) == Some(&':') => {
                if let Some(end) = cast_end(&chars, index) {
                    index = end;
                } else {
                    out.push_str("::");
                    index += 2;
                }
            }
            '=' | '<' | '!' => match array_member(&chars, index) {
                Some((end, replacement)) => {
                    out.push_str(&replacement);
                    index = end;
                }
                None => {
                    out.push(c);
                    index += 1;
                }
            },
            _ if is_word_start(c) => {
                let start = index;
                while index < chars.len() && is_word_char(chars[index]) {
                    index += 1;
                }
                let word: String = chars[start..index]
                    .iter()
                    .collect::<String>()
                    .to_ascii_lowercase();
                match word.as_str() {
                    "now" => match call_end(&chars, index) {
                        Some(end) => {
                            out.push_str(NOW_SQL);
                            index = end;
                        }
                        None => push_slice(&mut out, &chars, start, index),
                    },
                    "ilike" => out.push_str("like"),
                    // Scalar two-argument `greatest`/`least`: SQLite's `max`/`min`. SQLite returns
                    // NULL when an argument is NULL where Postgres ignores NULL; a NULL-sensitive
                    // site spells the comparison out with CASE instead (see `import_v2`).
                    "greatest" => {
                        if followed_by_open_paren(&chars, index) {
                            out.push_str("max");
                        } else {
                            push_slice(&mut out, &chars, start, index);
                        }
                    }
                    "least" => {
                        if followed_by_open_paren(&chars, index) {
                            out.push_str("min");
                        } else {
                            push_slice(&mut out, &chars, start, index);
                        }
                    }
                    "lateral" => return Err(refused("lateral", sql)),
                    "unnest" => {
                        if followed_by_open_paren(&chars, index) {
                            let open = skip_whitespace(&chars, index);
                            match parameter_call(&chars, open) {
                                Some((end, digits))
                                    if !followed_by_words(&chars, end, &["with", "ordinality"]) =>
                                {
                                    out.push_str("json_each(?");
                                    out.push_str(&digits);
                                    out.push(')');
                                    index = end;
                                }
                                Some(_) => return Err(refused("unnest with ordinality", sql)),
                                None => return Err(refused("unnest", sql)),
                            }
                        } else {
                            push_slice(&mut out, &chars, start, index);
                        }
                    }
                    "jsonb_set" => {
                        if followed_by_open_paren(&chars, index) {
                            return Err(refused("jsonb_set", sql));
                        }
                        push_slice(&mut out, &chars, start, index);
                    }
                    "for" => {
                        if followed_by_words(&chars, index, &["update"]) {
                            return Err(refused("for update", sql));
                        }
                        push_slice(&mut out, &chars, start, index);
                    }
                    "any" | "all" => {
                        if followed_by_open_paren(&chars, index)
                            && let Some(prefix) = comparison_prefix(&chars, start)
                        {
                            return Err(refused(&format!("{prefix} {word}("), sql));
                        }
                        push_slice(&mut out, &chars, start, index);
                    }
                    _ => push_slice(&mut out, &chars, start, index),
                }
            }
            _ => {
                out.push(c);
                index += 1;
            }
        }
    }
    Ok(out)
}
