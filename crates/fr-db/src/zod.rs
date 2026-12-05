//! The slice of zod the v2 routes reproduce on the wire.
//!
//! Sources: zod 3.25 as `body(c, schema)` in `apps/server/src/routes/v2/common.ts` turns a failure
//! into an answer: `err.issues[0]`, `param = issue.path.join(".")` and the message, joined as
//! `${param}: ${message}`. Only the first issue is shown, and strict objects report unknown keys
//! after their members, in the object's own key order.
//!
//! Two classes of issue exist. A member that is missing or has the wrong type aborts that branch;
//! a constraint (a length, an unknown key, an enum value) is "dirty": zod still collects it, which
//! is what a `z.union` surfaces when no option parses. [`Issue::dirty`] records the difference.

/// One zod issue: the path inside the object (`groups.0.conditions.1.value`) and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub path: String,
    pub message: String,
    /// Zod keeps a "dirty" issue and goes on parsing; a missing or mistyped member aborts.
    pub dirty: bool,
}

impl Issue {
    pub fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            message: message.into(),
            dirty: false,
        }
    }

    pub fn dirty(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            message: message.into(),
            dirty: true,
        }
    }

    /// The issue with `prefix` in front of its path, for a nested member.
    pub fn nested(&self, prefix: &str) -> Self {
        Self {
            path: if self.path.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}.{}", self.path)
            },
            message: self.message.clone(),
            dirty: self.dirty,
        }
    }
}

pub fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

pub fn index(path: &str, index: usize) -> String {
    if path.is_empty() {
        index.to_string()
    } else {
        format!("{path}.{index}")
    }
}

pub fn zod_type(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// `invalid_type`'s message. A missing member is handled by the callers ("Required"); a member sent
/// as `null` reads `Expected string, received null`, like zod.
pub fn expected(value: &serde_json::Value, wanted: &str, path: &str) -> Issue {
    Issue::new(
        path,
        format!("Expected {wanted}, received {}", zod_type(value)),
    )
}

/// `s.length`: UTF-16 code units, what zod's `min`/`max` count.
pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

pub fn unknown_keys(
    object: &serde_json::Map<String, serde_json::Value>,
    known: &[&str],
    path: &str,
) -> Option<Issue> {
    let extra: Vec<&str> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if extra.is_empty() {
        return None;
    }
    let listed = extra
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(Issue::dirty(
        path,
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

pub fn string_field(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    path: &str,
    max: Option<usize>,
    min: Option<usize>,
    required: bool,
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return if required {
            Err(Issue::new(&at, "Required"))
        } else {
            Ok(None)
        };
    };
    let serde_json::Value::String(text) = value else {
        return Err(expected(value, "string", &at));
    };
    if let Some(min) = min
        && utf16_len(text) < min
    {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if let Some(max) = max
        && utf16_len(text) > max
    {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_and_mistyped_members_read_like_zod() {
        let object = json!({ "name": 3 });
        let object = object.as_object().unwrap();
        assert_eq!(
            string_field(object, "name", "", None, None, true)
                .expect_err("a number is not a string")
                .message,
            "Expected string, received number"
        );
        assert_eq!(
            string_field(object, "missing", "", None, None, true)
                .expect_err("required")
                .message,
            "Required"
        );
        assert_eq!(
            string_field(object, "missing", "", None, None, false),
            Ok(None)
        );
    }

    #[test]
    fn unknown_keys_are_dirty_and_listed_in_order() {
        let object = json!({ "b": 1, "a": 2, "known": 3 });
        let object = object.as_object().unwrap();
        let issue = unknown_keys(object, &["known"], "").expect("unknown keys");
        assert!(issue.dirty);
        assert_eq!(issue.message, "Unrecognized key(s) in object: 'a', 'b'");
        assert_eq!(child("rules.groups", "0"), "rules.groups.0");
        assert_eq!(child("", "name"), "name");
        assert_eq!(index("", 0), "0");
    }
}
