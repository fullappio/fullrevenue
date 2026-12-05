//! JavaScript semantics the TypeScript core depends on, reimplemented exactly.
//!
//! The two that matter for wire compatibility are `Math.round` (it rounds halves toward +∞ and keeps
//! negative zero) and `String.prototype.slice` on UTF-16 code units. Number parsing mirrors
//! `Number(string)` for the plain decimal forms the store payloads use.

/// `Math.round(x)`: the integral number closest to `x`, ties toward +∞.
///
/// Rust's `f64::round` rounds halves away from zero, so `round(-2.5)` is `-3` there and `-2` in
/// JavaScript. Negative zero is preserved for `-0.5 <= x < 0`, like `Math.round(-0.4) === -0`.
pub fn js_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    // Compare the fractional part instead of adding 0.5: `0.49999999999999994 + 0.5` rounds to
    // `1.0` in IEEE 754, which would round up a value JavaScript rounds down.
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    if rounded == 0.0 && (x < 0.0 || (x == 0.0 && x.is_sign_negative())) {
        -0.0
    } else {
        rounded
    }
}

/// `s.slice(0, max_units)` where `max_units` counts UTF-16 code units.
///
/// Rust strings cannot hold a lone surrogate, so a truncation that would split an astral character
/// stops before it instead of producing half a pair: the result is at most `max_units` units long.
pub fn truncate_utf16(s: &str, max_units: usize) -> String {
    // UTF-16 units never outnumber UTF-8 bytes, so this shortcut is safe.
    if s.len() <= max_units {
        return s.to_owned();
    }
    let mut used = 0;
    let mut out = String::new();
    for ch in s.chars() {
        let width = ch.len_utf16();
        if used + width > max_units {
            break;
        }
        used += width;
        out.push(ch);
    }
    out
}

/// `Number(s)` for a decimal string, or `None` when `Number.isFinite(Number(s))` is false.
///
/// The caller is expected to have applied the TypeScript guard that the string is non-blank. Hex,
/// binary and octal literals are not accepted (store payloads never use them).
pub fn parse_js_number(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: f64 = trimmed.parse().ok()?;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_halves_toward_positive_infinity() {
        assert_eq!(js_round(0.5), 1.0);
        assert_eq!(js_round(1.5), 2.0);
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-0.5), 0.0);
        assert!(js_round(-0.5).is_sign_negative());
        assert_eq!(js_round(-1.5), -1.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(3.5), 4.0);
        assert_eq!(js_round(-3.5), -3.0);
    }

    #[test]
    fn rounds_other_values_and_keeps_special_values() {
        assert_eq!(js_round(0.49999999999999994), 0.0);
        assert_eq!(js_round(-0.49999999999999994), 0.0);
        assert_eq!(js_round(1.2), 1.0);
        assert_eq!(js_round(-1.2), -1.0);
        assert!(js_round(f64::NAN).is_nan());
        assert_eq!(js_round(f64::INFINITY), f64::INFINITY);
        assert_eq!(js_round(f64::NEG_INFINITY), f64::NEG_INFINITY);
    }

    #[test]
    fn preserves_negative_zero() {
        assert!(js_round(-0.4).is_sign_negative());
        assert!(js_round(-0.0).is_sign_negative());
        assert!(!js_round(0.4).is_sign_negative());
        assert!(!js_round(0.0).is_sign_negative());
    }

    #[test]
    fn truncates_to_utf16_units() {
        assert_eq!(truncate_utf16("abcdef", 3), "abc");
        assert_eq!(truncate_utf16("abc", 10), "abc");
        // é is one UTF-16 unit, two UTF-8 bytes.
        assert_eq!(truncate_utf16("ééé", 2), "éé");
        // An emoji is two UTF-16 units; max 3 keeps the first emoji and stops before the second.
        assert_eq!(truncate_utf16("😀😀", 3), "😀");
        assert_eq!(truncate_utf16("😀", 1), "");
    }

    #[test]
    fn parses_decimal_numbers_like_number() {
        assert_eq!(parse_js_number(" 9.99 "), Some(9.99));
        assert_eq!(parse_js_number("1e3"), Some(1000.0));
        assert_eq!(parse_js_number(".5"), Some(0.5));
        assert_eq!(parse_js_number(""), None);
        assert_eq!(parse_js_number("   "), None);
        assert_eq!(parse_js_number("abc"), None);
        assert_eq!(parse_js_number("Infinity"), None);
        assert_eq!(parse_js_number("NaN"), None);
    }
}
