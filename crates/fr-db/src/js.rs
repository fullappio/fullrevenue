//! JavaScript-shaped JSON numbers: `JSON.stringify` writes an integral double as `3`, never `3.0`.

use serde_json::{Value, json};

/// A JSON number the way `JSON.stringify` writes it: an integral value has no `.0` (and `-0` is
/// `0`).
pub fn number(value: f64) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else if value == 0.0 {
        json!(0)
    } else {
        json!(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integral_doubles_lose_their_decimal() {
        assert_eq!(number(3.0), json!(3));
        assert_eq!(number(-0.0), json!(0));
        assert_eq!(number(3.25), json!(3.25));
        assert_eq!(number(f64::NAN), Value::Null);
    }
}
