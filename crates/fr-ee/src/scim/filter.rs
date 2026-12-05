//! SCIM filter and PATCH path parser and in-memory evaluator (`ee/server/scim/filter.ts`,
//! RFC 7644 §3.4.2.2 and §3.5.2).
//!
//! ```text
//!   FILTER    = attrExp / logExp / valuePath / "not" "(" FILTER ")" / "(" FILTER ")"
//!   valuePath = attrPath "[" valFilter "]" ["." subAttr [SP compareOp SP compValue | SP "pr"]]
//!   attrExp   = attrPath SP "pr" / attrPath SP compareOp SP compValue
//!   attrPath  = [URI ":"] ATTRNAME ["." subAttr]
//! ```
//!
//! Precedence is `not`, then `and`, then `or`. Keywords, operators and attribute names are
//! case-insensitive. Filters are evaluated in memory, the same as the TypeScript: an organization
//! has tens of thousands of users at most, not millions.

use chrono::{DateTime, NaiveDateTime};
use serde_json::Value;

/// A filter longer than this is refused instead of parsed (400 `invalidFilter`).
pub const MAX_LENGTH: usize = 4000;
/// How deeply parentheses and value filters may nest.
pub const MAX_DEPTH: usize = 32;

/// Attributes whose values compare case-sensitively unless [`EvalOptions::case_exact`] says
/// otherwise.
pub const DEFAULT_CASE_EXACT: &[&str] = &[
    "id",
    "externalid",
    "members.value",
    "groups.value",
    "meta.version",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompareOp {
    Eq,
    Ne,
    Co,
    Sw,
    Ew,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CompareOp {
    pub fn parse(word: &str) -> Option<Self> {
        Some(if word.eq_ignore_ascii_case("eq") {
            Self::Eq
        } else if word.eq_ignore_ascii_case("ne") {
            Self::Ne
        } else if word.eq_ignore_ascii_case("co") {
            Self::Co
        } else if word.eq_ignore_ascii_case("sw") {
            Self::Sw
        } else if word.eq_ignore_ascii_case("ew") {
            Self::Ew
        } else if word.eq_ignore_ascii_case("gt") {
            Self::Gt
        } else if word.eq_ignore_ascii_case("ge") {
            Self::Ge
        } else if word.eq_ignore_ascii_case("lt") {
            Self::Lt
        } else if word.eq_ignore_ascii_case("le") {
            Self::Le
        } else {
            return None;
        })
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Co => "co",
            Self::Sw => "sw",
            Self::Ew => "ew",
            Self::Gt => "gt",
            Self::Ge => "ge",
            Self::Lt => "lt",
            Self::Le => "le",
        }
    }
}

/// A literal on the right of a comparison. JSON `null` is distinct from the string `"null"`.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterValue {
    String(String),
    Number(f64),
    Bool(bool),
    Null,
}

impl FilterValue {
    /// The JSON value the literal came from (used to seed a PATCH target).
    pub fn to_json(&self) -> Value {
        match self {
            Self::String(value) => Value::String(value.clone()),
            Self::Number(value) => {
                serde_json::Number::from_f64(*value).map_or(Value::Null, Value::Number)
            }
            Self::Bool(value) => Value::Bool(*value),
            Self::Null => Value::Null,
        }
    }
}

/// An attribute path: `attr`, `attr.sub` or `urn:...:schema:attr[.sub]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttrPath {
    /// The URN prefix when one was given, exactly as the client wrote it.
    pub schema: Option<String>,
    /// Lower case.
    pub attr: String,
    /// Lower case.
    pub sub: Option<String>,
}

impl AttrPath {
    pub fn attr(attr: &str) -> Self {
        Self {
            schema: None,
            attr: attr.to_ascii_lowercase(),
            sub: None,
        }
    }

    pub fn with_sub(attr: &str, sub: &str) -> Self {
        Self {
            schema: None,
            attr: attr.to_ascii_lowercase(),
            sub: Some(sub.to_ascii_lowercase()),
        }
    }
}

/// The comparison that follows a value filter's sub-attribute (`emails[type eq "work"].value eq …`).
#[derive(Debug, Clone, PartialEq)]
pub enum SubCompare {
    Present,
    Compare { op: CompareOp, value: FilterValue },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Filter {
    And(Box<Filter>, Box<Filter>),
    Or(Box<Filter>, Box<Filter>),
    Not(Box<Filter>),
    Present(AttrPath),
    Compare {
        path: AttrPath,
        op: CompareOp,
        value: FilterValue,
    },
    /// `attr[filter]`, optionally followed by `.sub` and a comparison on that sub-attribute of the
    /// matching elements.
    ValuePath {
        path: AttrPath,
        filter: Box<Filter>,
        sub: Option<String>,
        then: Option<SubCompare>,
    },
}

impl Filter {
    /// The attribute this expression addresses, for `mentions`.
    pub fn path(&self) -> Option<&AttrPath> {
        match self {
            Self::Present(path) | Self::Compare { path, .. } | Self::ValuePath { path, .. } => {
                Some(path)
            }
            Self::And(_, _) | Self::Or(_, _) | Self::Not(_) => None,
        }
    }
}

/// A malformed or unsupported filter. The API answers 400 with `scimType: "invalidFilter"`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ScimFilterError {
    pub message: String,
}

impl ScimFilterError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Str(String),
    Word(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delim {
    RParen,
    RBracket,
}

impl Delim {
    const fn as_str(self) -> &'static str {
        match self {
            Self::RParen => ")",
            Self::RBracket => "]",
        }
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | ':' | '.' | '+' | '/' | '-')
}

fn tokenize(input: &str) -> Result<Vec<Token>, ScimFilterError> {
    if input.chars().count() > MAX_LENGTH {
        return Err(ScimFilterError::new(format!(
            "The filter is longer than {MAX_LENGTH} characters."
        )));
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            '[' => {
                out.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                out.push(Token::RBracket);
                i += 1;
            }
            // A sub-attribute after a value filter: `emails[type eq "work"].value`.
            '.' if matches!(out.last(), Some(Token::RBracket)) => {
                out.push(Token::Dot);
                i += 1;
            }
            '"' => {
                let mut j = i + 1;
                let mut raw = String::from("\"");
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' {
                        raw.push('\\');
                        if let Some(next) = chars.get(j + 1) {
                            raw.push(*next);
                        }
                        j += 2;
                        continue;
                    }
                    raw.push(chars[j]);
                    j += 1;
                }
                if j >= chars.len() {
                    return Err(ScimFilterError::new(
                        "A string in the filter is missing its closing quote.",
                    ));
                }
                raw.push('"');
                let value: String = serde_json::from_str(&raw).map_err(|_| {
                    ScimFilterError::new("A string in the filter has an invalid escape.")
                })?;
                out.push(Token::Str(value));
                i = j + 1;
            }
            _ => {
                let start = i;
                while i < chars.len() && is_word_char(chars[i]) {
                    i += 1;
                }
                if i == start {
                    return Err(ScimFilterError::new(format!(
                        "Unexpected character \"{ch}\" in the filter."
                    )));
                }
                out.push(Token::Word(chars[start..i].iter().collect()));
            }
        }
    }
    Ok(out)
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '$')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | '-'))
}

/// Parses `name.givenName` or `urn:...:enterprise:2.0:User:manager.value` into its parts.
pub fn parse_attr_path(raw: &str) -> Result<AttrPath, ScimFilterError> {
    let (schema, rest) = if raw
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("urn:"))
    {
        match raw.rfind(':') {
            Some(at) => (Some(raw[..at].to_owned()), &raw[at + 1..]),
            None => (None, raw),
        }
    } else {
        (None, raw)
    };
    let (attr, sub) = match rest.split_once('.') {
        Some((attr, sub)) => (attr, Some(sub)),
        None => (rest, None),
    };
    if !is_name(attr) || sub.is_some_and(|sub| !is_name(sub)) {
        return Err(ScimFilterError::new(format!(
            "\"{raw}\" is not a valid attribute path."
        )));
    }
    Ok(AttrPath {
        schema,
        attr: attr.to_ascii_lowercase(),
        sub: sub.map(str::to_ascii_lowercase),
    })
}

fn is_number_literal(word: &str) -> bool {
    let bytes = word.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    let start_digits = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i == start_digits {
        return false;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let start_fraction = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start_fraction {
            return false;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start_exponent = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start_exponent {
            return false;
        }
    }
    i == bytes.len()
}

fn parse_value(token: Option<&Token>) -> Result<FilterValue, ScimFilterError> {
    let Some(token) = token else {
        return Err(ScimFilterError::new(
            "The filter ends where a value was expected.",
        ));
    };
    match token {
        Token::Str(value) => Ok(FilterValue::String(value.clone())),
        Token::Word(word) => {
            if word.eq_ignore_ascii_case("true") {
                Ok(FilterValue::Bool(true))
            } else if word.eq_ignore_ascii_case("false") {
                Ok(FilterValue::Bool(false))
            } else if word.eq_ignore_ascii_case("null") {
                Ok(FilterValue::Null)
            } else if is_number_literal(word) {
                word.parse::<f64>()
                    .map(FilterValue::Number)
                    .map_err(|_| ScimFilterError::new(format!("\"{word}\" is not a valid number.")))
            } else {
                Err(ScimFilterError::new(format!(
                    "\"{word}\" is not a valid value; quote strings with double quotes."
                )))
            }
        }
        _ => Err(ScimFilterError::new(
            "A comparison needs a value: a quoted string, a number, true, false or null.",
        )),
    }
}

fn check_operand(op: CompareOp, value: &FilterValue) -> Result<(), ScimFilterError> {
    if matches!(op, CompareOp::Co | CompareOp::Sw | CompareOp::Ew)
        && !matches!(value, FilterValue::String(_))
    {
        return Err(ScimFilterError::new(format!(
            "\"{}\" compares strings only.",
            op.as_str()
        )));
    }
    if matches!(
        op,
        CompareOp::Gt | CompareOp::Ge | CompareOp::Lt | CompareOp::Le
    ) && matches!(value, FilterValue::Bool(_) | FilterValue::Null)
    {
        return Err(ScimFilterError::new(format!(
            "\"{}\" cannot compare booleans or null.",
            op.as_str()
        )));
    }
    Ok(())
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
    depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            i: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.i)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.i).cloned();
        self.i += 1;
        token
    }

    /// The next token as a lower-case word, without consuming it.
    fn word(&self) -> Option<String> {
        match self.peek() {
            Some(Token::Word(word)) => Some(word.to_ascii_lowercase()),
            _ => None,
        }
    }

    fn expect(&mut self, delim: Delim) -> Result<(), ScimFilterError> {
        let matches = matches!(
            (self.next(), delim),
            (Some(Token::RParen), Delim::RParen) | (Some(Token::RBracket), Delim::RBracket)
        );
        if matches {
            Ok(())
        } else {
            Err(ScimFilterError::new(format!(
                "Expected \"{}\" in the filter.",
                delim.as_str()
            )))
        }
    }

    fn parse_or(&mut self) -> Result<Filter, ScimFilterError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ScimFilterError::new("The filter is nested too deeply."));
        }
        let mut left = self.parse_and()?;
        while self.word().as_deref() == Some("or") {
            self.i += 1;
            let right = self.parse_and()?;
            left = Filter::Or(Box::new(left), Box::new(right));
        }
        self.depth -= 1;
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Filter, ScimFilterError> {
        let mut left = self.parse_unary()?;
        while self.word().as_deref() == Some("and") {
            self.i += 1;
            let right = self.parse_unary()?;
            left = Filter::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Filter, ScimFilterError> {
        let Some(token) = self.peek().cloned() else {
            return Err(ScimFilterError::new(
                "The filter ends where an expression was expected.",
            ));
        };
        match token {
            Token::LParen => {
                self.i += 1;
                let filter = self.parse_or()?;
                self.expect(Delim::RParen)?;
                Ok(filter)
            }
            Token::Word(word)
                if word.eq_ignore_ascii_case("not")
                    && matches!(self.tokens.get(self.i + 1), Some(Token::LParen)) =>
            {
                self.i += 2;
                let filter = self.parse_or()?;
                self.expect(Delim::RParen)?;
                Ok(Filter::Not(Box::new(filter)))
            }
            Token::Word(word) => {
                self.i += 1;
                let path = parse_attr_path(&word)?;
                if matches!(self.peek(), Some(Token::LBracket)) {
                    if path.sub.is_some() {
                        return Err(ScimFilterError::new(format!(
                            "\"{word}\" cannot take a value filter."
                        )));
                    }
                    self.i += 1;
                    let inner = self.parse_or()?;
                    self.expect(Delim::RBracket)?;
                    let mut node = Filter::ValuePath {
                        path,
                        filter: Box::new(inner),
                        sub: None,
                        then: None,
                    };
                    if matches!(self.peek(), Some(Token::Dot)) {
                        self.i += 1;
                        let sub = match self.next() {
                            Some(Token::Word(sub)) if is_name(&sub) => sub.to_ascii_lowercase(),
                            _ => {
                                return Err(ScimFilterError::new(
                                    "Expected a sub-attribute after \"].\".",
                                ));
                            }
                        };
                        let op = self.word();
                        let then = if op.as_deref() == Some("pr") {
                            self.i += 1;
                            SubCompare::Present
                        } else if let Some(op) = op.as_deref().and_then(CompareOp::parse) {
                            self.i += 1;
                            let value = parse_value(self.next().as_ref())?;
                            check_operand(op, &value)?;
                            SubCompare::Compare { op, value }
                        } else {
                            return Err(ScimFilterError::new(
                                "Expected an operator after the sub-attribute.",
                            ));
                        };
                        if let Filter::ValuePath {
                            sub: slot,
                            then: slot_then,
                            ..
                        } = &mut node
                        {
                            *slot = Some(sub);
                            *slot_then = Some(then);
                        }
                    }
                    Ok(node)
                } else {
                    let op = self.word();
                    if op.as_deref() == Some("pr") {
                        self.i += 1;
                        return Ok(Filter::Present(path));
                    }
                    let Some(op) = op.as_deref().and_then(CompareOp::parse) else {
                        return Err(match op {
                            Some(unsupported) => ScimFilterError::new(format!(
                                "Unsupported operator \"{unsupported}\"."
                            )),
                            None => ScimFilterError::new(format!(
                                "Expected an operator after \"{word}\"."
                            )),
                        });
                    };
                    self.i += 1;
                    let value = parse_value(self.next().as_ref())?;
                    check_operand(op, &value)?;
                    Ok(Filter::Compare { path, op, value })
                }
            }
            _ => Err(ScimFilterError::new(
                "Expected an attribute name in the filter.",
            )),
        }
    }
}

/// Parses a filter expression. Fails with [`ScimFilterError`] when it is malformed or unsupported,
/// which the API answers as 400 `invalidFilter`.
pub fn parse_filter(input: &str) -> Result<Filter, ScimFilterError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(ScimFilterError::new("The filter is empty."));
    }
    let mut parser = Parser::new(tokens);
    let filter = parser.parse_or()?;
    if parser.i < parser.tokens.len() {
        return Err(ScimFilterError::new(
            "Unexpected text after the end of the filter.",
        ));
    }
    Ok(filter)
}

/// A PATCH path: an attribute path, or `attr[filter]` with an optional `.sub`
/// (RFC 7644 §3.5.2).
#[derive(Debug, Clone, PartialEq)]
pub struct PatchPath {
    pub path: AttrPath,
    pub filter: Option<Filter>,
    pub sub: Option<String>,
}

pub fn parse_patch_path(input: &str) -> Result<PatchPath, ScimFilterError> {
    let tokens = tokenize(input)?;
    let Some(Token::Word(first)) = tokens.first() else {
        return Err(ScimFilterError::new(format!(
            "\"{input}\" is not a valid path."
        )));
    };
    let path = parse_attr_path(first)?;
    if tokens.len() == 1 {
        return Ok(PatchPath {
            path,
            filter: None,
            sub: None,
        });
    }
    if !matches!(tokens.get(1), Some(Token::LBracket)) || path.sub.is_some() {
        return Err(ScimFilterError::new(format!(
            "\"{input}\" is not a valid path."
        )));
    }
    let mut parser = Parser::new(tokens);
    parser.i = 2;
    let filter = parser.parse_or()?;
    parser.expect(Delim::RBracket)?;
    let mut sub = None;
    if matches!(parser.peek(), Some(Token::Dot)) {
        parser.i += 1;
        match parser.next() {
            Some(Token::Word(word)) if is_name(&word) => sub = Some(word.to_ascii_lowercase()),
            _ => {
                return Err(ScimFilterError::new(format!(
                    "\"{input}\" is not a valid path."
                )));
            }
        }
    }
    if parser.i < parser.tokens.len() {
        return Err(ScimFilterError::new(format!(
            "\"{input}\" is not a valid path."
        )));
    }
    Ok(PatchPath {
        path,
        filter: Some(filter),
        sub,
    })
}

// ---- Evaluation ----

/// How attributes compare. The defaults reproduce RFC 7643's `caseExact` for the attributes this
/// API exposes.
#[derive(Debug, Clone, Copy, Default)]
pub struct EvalOptions<'a> {
    /// Whether a key (`"id"`, `"members.value"`, …) compares case-sensitively.
    pub case_exact: Option<fn(&str) -> bool>,
    /// The resource's core schema URN; paths qualified with it address top-level attributes.
    pub core_schema: Option<&'a str>,
}

/// Reads a key from an object case-insensitively.
pub fn get_ci<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .as_object()?
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

/// The object holding a path's attribute: the resource itself, or the extension object for an
/// extension URN.
fn container<'a>(
    resource: &'a Value,
    path: &AttrPath,
    options: EvalOptions<'_>,
) -> Option<&'a Value> {
    let Some(schema) = &path.schema else {
        return Some(resource);
    };
    if options
        .core_schema
        .is_some_and(|core| core.eq_ignore_ascii_case(schema))
    {
        return Some(resource);
    }
    get_ci(resource, schema)
}

fn flat(value: Option<&Value>) -> Vec<&Value> {
    match value {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(value) => vec![value],
    }
}

/// Every leaf value the path addresses. `None` is JavaScript `undefined` (a complex value without
/// a `value` sub-attribute): it is absent for presence checks and compares like `null`.
fn values_at<'a>(
    resource: &'a Value,
    path: &AttrPath,
    options: EvalOptions<'_>,
) -> Vec<Option<&'a Value>> {
    let base = flat(container(resource, path, options).and_then(|c| get_ci(c, &path.attr)));
    if let Some(sub) = &path.sub {
        return base
            .into_iter()
            .flat_map(|element| {
                flat(get_ci(element, sub))
                    .into_iter()
                    .map(Some)
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    base.into_iter()
        .map(|element| {
            if element.is_object() {
                get_ci(element, "value")
            } else {
                Some(element)
            }
        })
        .collect()
}

fn present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(items)) => !items.is_empty(),
        Some(Value::Bool(_) | Value::Number(_)) => true,
    }
}

fn js_bool(value: bool) -> String {
    if value {
        "true".to_owned()
    } else {
        "false".to_owned()
    }
}

fn js_number(value: &serde_json::Number) -> String {
    if let Some(value) = value.as_i64() {
        return value.to_string();
    }
    if let Some(value) = value.as_u64() {
        return value.to_string();
    }
    value
        .as_f64()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn cmp_str(left: &str, right: &str, op: CompareOp) -> bool {
    match op {
        CompareOp::Eq => left == right,
        CompareOp::Ne => left != right,
        CompareOp::Gt => left > right,
        CompareOp::Ge => left >= right,
        CompareOp::Lt => left < right,
        CompareOp::Le => left <= right,
        CompareOp::Co | CompareOp::Sw | CompareOp::Ew => false,
    }
}

fn cmp_num(left: f64, right: f64, op: CompareOp) -> bool {
    match op {
        CompareOp::Eq => left == right,
        CompareOp::Ne => left != right,
        CompareOp::Gt => left > right,
        CompareOp::Ge => left >= right,
        CompareOp::Lt => left < right,
        CompareOp::Le => left <= right,
        CompareOp::Co | CompareOp::Sw | CompareOp::Ew => false,
    }
}

/// `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}` without a regex.
fn looks_iso(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 16
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && bytes[10] == b'T'
        && bytes[11..13].iter().all(u8::is_ascii_digit)
        && bytes[13] == b':'
        && bytes[14..16].iter().all(u8::is_ascii_digit)
}

fn parse_timestamp(value: &str) -> Option<i64> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Some(parsed.timestamp_millis());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Some(parsed.and_utc().timestamp_millis());
        }
    }
    None
}

fn compare(actual: Option<&Value>, op: CompareOp, expected: &FilterValue, exact: bool) -> bool {
    let actual = actual.filter(|value| !value.is_null());
    match expected {
        FilterValue::Null => {
            let has = present(actual);
            if op == CompareOp::Eq {
                !has
            } else if op == CompareOp::Ne {
                has
            } else {
                false
            }
        }
        FilterValue::Bool(expected) => {
            let actual = match actual {
                Some(Value::Bool(value)) => Some(*value),
                Some(Value::String(value)) if value.eq_ignore_ascii_case("true") => Some(true),
                Some(Value::String(value)) if value.eq_ignore_ascii_case("false") => Some(false),
                _ => None,
            };
            match actual {
                None => op == CompareOp::Ne,
                Some(actual) => {
                    if op == CompareOp::Eq {
                        actual == *expected
                    } else if op == CompareOp::Ne {
                        actual != *expected
                    } else {
                        false
                    }
                }
            }
        }
        FilterValue::Number(expected) => {
            let actual = match actual {
                Some(Value::Number(value)) => value.as_f64(),
                Some(Value::String(value)) if !value.trim().is_empty() => {
                    value.trim().parse::<f64>().ok()
                }
                _ => None,
            };
            let Some(actual) = actual else {
                return op == CompareOp::Ne;
            };
            cmp_num(actual, *expected, op)
        }
        FilterValue::String(expected) => {
            let mut actual = match actual {
                Some(Value::String(value)) => value.clone(),
                Some(Value::Number(value)) => js_number(value),
                Some(Value::Bool(value)) => js_bool(*value),
                _ => return op == CompareOp::Ne,
            };
            if !matches!(op, CompareOp::Co | CompareOp::Sw | CompareOp::Ew)
                && looks_iso(&actual)
                && looks_iso(expected)
                && let (Some(actual), Some(expected)) =
                    (parse_timestamp(&actual), parse_timestamp(expected))
            {
                return cmp_num(actual as f64, expected as f64, op);
            }
            let expected = if exact {
                expected.clone()
            } else {
                actual = actual.to_lowercase();
                expected.to_lowercase()
            };
            match op {
                CompareOp::Co => actual.contains(&expected),
                CompareOp::Sw => actual.starts_with(&expected),
                CompareOp::Ew => actual.ends_with(&expected),
                _ => cmp_str(&actual, &expected, op),
            }
        }
    }
}

fn key_of(path: &AttrPath, prefix: Option<&str>) -> String {
    let mut parts = Vec::with_capacity(3);
    if let Some(prefix) = prefix {
        parts.push(prefix);
    }
    parts.push(&path.attr);
    if let Some(sub) = &path.sub {
        parts.push(sub);
    }
    parts.join(".")
}

/// Whether a resource (a plain SCIM JSON object) matches the filter.
pub fn matches(
    resource: &Value,
    filter: &Filter,
    options: EvalOptions<'_>,
    prefix: Option<&str>,
) -> bool {
    let exact = |key: &str| {
        options.case_exact.map_or_else(
            || DEFAULT_CASE_EXACT.contains(&key),
            |callback| callback(key),
        )
    };
    match filter {
        Filter::And(left, right) => {
            matches(resource, left, options, prefix) && matches(resource, right, options, prefix)
        }
        Filter::Or(left, right) => {
            matches(resource, left, options, prefix) || matches(resource, right, options, prefix)
        }
        Filter::Not(inner) => !matches(resource, inner, options, prefix),
        Filter::Present(path) => values_at(resource, path, options).into_iter().any(present),
        Filter::Compare { path, op, value } => {
            let values = values_at(resource, path, options);
            let case_sensitive = exact(&key_of(path, prefix));
            // `ne` on a multi-valued attribute is true only when no value equals: RFC 7644
            // compares each value, and "any value differs" would be surprising.
            if *op == CompareOp::Ne {
                return !values
                    .into_iter()
                    .any(|actual| compare(actual, CompareOp::Eq, value, case_sensitive));
            }
            if values.is_empty() {
                return compare(None, *op, value, case_sensitive);
            }
            values
                .into_iter()
                .any(|actual| compare(actual, *op, value, case_sensitive))
        }
        Filter::ValuePath {
            path,
            filter,
            sub,
            then,
        } => {
            let elements =
                flat(container(resource, path, options).and_then(|c| get_ci(c, &path.attr)));
            let inner = EvalOptions {
                case_exact: options.case_exact,
                core_schema: None,
            };
            let hits: Vec<&Value> = elements
                .into_iter()
                .filter(|element| matches(element, filter, inner, Some(&path.attr)))
                .collect();
            let Some(sub) = sub else {
                return !hits.is_empty();
            };
            let values: Vec<Option<&Value>> = hits
                .into_iter()
                .flat_map(|element| {
                    flat(get_ci(element, sub))
                        .into_iter()
                        .map(Some)
                        .collect::<Vec<_>>()
                })
                .collect();
            let Some(then) = then else {
                return values.into_iter().any(present);
            };
            match then {
                SubCompare::Present => values.into_iter().any(present),
                SubCompare::Compare { op, value } => {
                    let case_sensitive = exact(&format!("{}.{sub}", path.attr));
                    if *op == CompareOp::Ne {
                        return !values
                            .into_iter()
                            .any(|actual| compare(actual, CompareOp::Eq, value, case_sensitive));
                    }
                    values
                        .into_iter()
                        .any(|actual| compare(actual, *op, value, case_sensitive))
                }
            }
        }
    }
}

/// Convenience for the common case: no schema, no custom case rules.
pub fn matches_default(resource: &Value, filter: &Filter) -> bool {
    matches(resource, filter, EvalOptions::default(), None)
}

/// The single `attr eq "value"` a filter is, if it is only that. Lets the routes answer the common
/// lookups Okta and Entra make before every create from an index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimpleEq<'a> {
    pub attr: &'a str,
    pub value: &'a FilterValue,
}

pub fn simple_eq(filter: &Filter) -> Option<SimpleEq<'_>> {
    if let Filter::Compare {
        path,
        op: CompareOp::Eq,
        value,
    } = filter
        && path.sub.is_none()
    {
        return Some(SimpleEq {
            attr: &path.attr,
            value,
        });
    }
    None
}

/// Whether a filter mentions an attribute (to skip loading, for example, group members when it
/// does not).
pub fn mentions(filter: &Filter, attr: &str) -> bool {
    match filter {
        Filter::And(left, right) | Filter::Or(left, right) => {
            mentions(left, attr) || mentions(right, attr)
        }
        Filter::Not(inner) => mentions(inner, attr),
        other => other.path().is_some_and(|path| path.attr == attr),
    }
}
